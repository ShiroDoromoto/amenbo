//! **Reading an automation's definition, saying whether it could be started, and running one** — the
//! doors behind the automations screen, its build screen, the "running" tab and the pane a run is
//! drawn in.
//!
//! Core owns the eleven definition tables, the writes that build them
//! ([`amenbo_core::ops::automation`]) and the read that resolves them
//! ([`amenbo_core::ops::automation_view`]) — a spot's ways out, its inputs and its settings come
//! already read off the library action standing on it. Nothing is built or resolved here. What this
//! side does is name: the same rows under the names a screen draws them by.
//!
//! **Three layers, and this side names the one the picture is drawn in** (`AMB-D-949`). A box on the
//! build screen is a placement; what it declares is the action's, and what it runs on is that
//! action's step. A door here takes whichever of the three the write belongs to, so a screen never
//! has to walk from one to another to find out where a field lives.
//!
//! **The launch check is core's, and is asked here rather than repeated**
//! ([`amenbo_core::ops::automation_run::check`]). It was written twice once, and the two lists
//! disagreed on five points — so a screen could say an automation was ready and the press then refuse
//! it (`AMB-T-5272`). What this door does is ask that one list and name each answer in a shape a
//! screen can draw beside the step it is about.
//!
//! **What this machine can start is passed in rather than asked here.** Whether an agent is
//! installed is a question about a login shell and the reader's own profile, and the face already
//! holds the answer it asked for the empty frame ([`crate::wake`]). Nothing having been asked is
//! `null` and not an empty list: an unanswered probe drawn as an answer would tell a reader with
//! four agents installed that they have none (`AMB-D-792`).
//!
//! **Which models it can start on is read here rather than passed in**, because that answer is kept on
//! this side ([`crate::agent_models`]) and the face never holds it. Read and never asked: a provider
//! nobody has put the question to says nothing, which leaves that step's model unjudged — the same
//! silence, drawn from the same rule.
//!
//! **A step that is ready to run is told to the window rather than answered back**, as an event.
//! The press that starts a run is on the ledger and the pane it opens is in the workspace — the same
//! window in one shape of the app and the other window in the other (`AMB-D-753`) — so an answer
//! handed back to whoever pressed would reach a screen with no pane to stand it in.
//!
//! **No door here carries a run forward.** A press starts one, pauses it, picks it up or stops it,
//! and that is the whole of what it does; what opens the step after is the thread that keeps runs
//! going (`crate::automation_watch`, `AMB-D-945`). A press leaves the run `running` with nothing
//! open, which is exactly the shape the watch is looking for. Every entrance doing its own "and then
//! open the next one" is what the watch was stood up to end, and the two that were left are gone
//! with this (`AMB-T-5289`).

use amenbo_core::model::{
    ActorKind, AutomationCfg, AutomationCfgKind, AutomationCfgOwner, AutomationEdge,
    AutomationOwner, AutomationPictureOwner, AutomationPort, AutomationPortDirection,
    AutomationPortKind, AutomationPortOwner, AutomationRewrite, AutomationRole, AutomationRunStatus,
    AutomationStepFile, AutomationStepMcp, AutomationWire, RoleStart,
};
use amenbo_core::ops::automation::{
    ActionShelf, EdgeTarget, NewAutomation, NewRole, NewScript, NewStep, RoleChange,
};
use amenbo_core::ops::automation_builtin;
use amenbo_core::ops::automation_builtin_split::SPLIT_BY_VALUE;
use amenbo_core::ops::automation_rehearse::Cut;
use amenbo_core::ops::automation_run::{self, Carrier, ReadsFrom, Unmet, WaitingWork};
use amenbo_core::ops::automation_stop::Ending;
use amenbo_core::ops::automation_stop::Ended;
use amenbo_core::ops::automation_step::Opened;
use amenbo_core::ops::automation_view;
use amenbo_core::store_engine::read;

use crate::commands::{open_store_read, with_store_mut};
use crate::dto::{
    AutomationActionCardDto, AutomationActionDetailDto, AutomationAwaitsPersonDto, AutomationBuiltinDto,
    AutomationBuiltinExitDto, AutomationBuiltinRunDto, AutomationCardDto, AutomationCfgDto,
    AutomationDetailDto, AutomationEdgeDto, AutomationExitDto, AutomationFailuresToDto, AutomationHeldBackDto,
    AutomationHeldByRecordDto, AutomationHeldByValueDto, AutomationHistoryDto, AutomationLaunchAsksDto,
    AutomationCarrierDto, AutomationLaunchBlockDto,
    AutomationLaunchAttentionDto, AutomationLaunchCheckDto, AutomationLaunchIncidentDto, AutomationLaunchRoleStateDto,
    AutomationLaunchStateDto, AutomationLiveLaunchDto,
    AutomationPlacedOnDto, AutomationPlacementDto,
    AutomationPlacementStepDto, AutomationPortDto, AutomationRewriteDto, AutomationRoleDto, AutomationRolePassDto, AutomationRunCardDto,
    AutomationRunEndingsDto,
    AutomationRunHistoryDto, AutomationRunIncidentDto, AutomationRunPassDto, AutomationRunStartedDto,
    AutomationRunTaskDto,
    AutomationSavedDto, AutomationStepDto, AutomationStepFileDto, AutomationStepMcpDto,
    AutomationTriggerConditionDto, AutomationTriggerDto, AutomationTriggerHoldForDto,
    AutomationTriggerInputDto,
    AutomationTriggerListDto, AutomationTriggerProjectDto, AutomationTriggerRowDto,
    AutomationTriggerTriedDto,
    AutomationStepOpenDto, AutomationStepRunDto, AutomationTestRunDto, AutomationTestStepDto,
    AutomationWaitingTaskDto, AutomationWireDto, EveryAutomationActionCardDto, EveryAutomationCardDto,
    RunStopAck, ScheduleDto, WriteAck,
};
use crate::error::CmdError;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{Emitter, Manager};

/// The automations of one project, in the order they were placed in.
///
/// Archived ones come too: what an archived automation is, is one that is kept out of the way rather
/// than gone, and which of the two lists shows it is the screen's to decide.
#[tauri::command]
pub fn automation_page(project_id: i64) -> Result<Vec<AutomationCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_page");
    let store = open_store_read()?;
    let cards = automation_view::cards(store.read_model().conn(), project_id)?;
    Ok(cards
        .into_iter()
        .map(|card| AutomationCardDto {
            id: card.automation.id,
            name: card.automation.name,
            notes: card.automation.notes,
            placements: card.placements,
            archived: card.automation.archived,
            saved: card.saved.map(saved_dto),
            unsaved: card.unsaved,
        })
        .collect())
}

/// **The automations of every project**, project by project in the sidebar's order — the list the
/// sidebar's "automations" tab draws ([`automation_view::every_card`]).
///
/// It is the one read the screen has that crosses projects on the definition side, so each row
/// carries its project. The window holds every project, so nothing narrows the walk.
#[tauri::command]
pub fn automation_page_everywhere() -> Result<Vec<EveryAutomationCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_page_everywhere");
    let store = open_store_read()?;
    let cards = automation_view::every_card(store.read_model().conn(), None)?;
    Ok(cards
        .into_iter()
        .map(|one| EveryAutomationCardDto {
            project_id: one.card.automation.project_id,
            project_name: one.project_name,
            card: AutomationCardDto {
                id: one.card.automation.id,
                name: one.card.automation.name,
                notes: one.card.automation.notes,
                placements: one.card.placements,
                archived: one.card.automation.archived,
                saved: one.card.saved.map(saved_dto),
                unsaved: one.card.unsaved,
            },
        })
        .collect())
}

/// **Make an automation**, born with no steps and no entry
/// ([`amenbo_core::ops::automation::add`]).
///
/// A name is all it takes. The notes are written on the build screen, once there is a picture to
/// write them about — asking for them at the press would put a form in front of the one road into
/// the screen where the work actually happens. The preamble is written nowhere: it is Amenbo's own
/// fixed sentences at the head of every launch ([`amenbo_core::agents::preamble`]).
///
/// The ack names the new automation, which is what the screen opens the build screen on: a creation
/// that answered with the scope alone would leave the press having to go and find the row that was
/// not there a moment ago.
#[tauri::command]
pub fn automation_add(project_id: i64, name: String) -> Result<WriteAck, CmdError> {
    let made = with_store_mut(|store| {
        Ok(store.automation_add(project_id, NewAutomation { name, ..Default::default() })?)
    })?;
    Ok(WriteAck::new(&["automations"]).automation(made.id))
}

/// **Take an automation in from a file, as a new one** in `project_id`
/// ([`amenbo_core::ops::automation_import::import`]) — the file the terminal's `automation export` and
/// the build screen's "Export" write. Nothing in it is matched against what is already here: the
/// automation and every action it places are made anew, the device's library actions in the library
/// and the project's in `project_id`. `src` comes through the OS file picker.
///
/// The ack names the new automation, as [`automation_add`]'s does, so the list opens the build screen
/// on it; the actions are named too, since the ones the file carries are made anew.
#[tauri::command]
pub fn automation_import(project_id: i64, src: String) -> Result<WriteAck, CmdError> {
    let text = std::fs::read_to_string(&src).map_err(|e| CmdError::from(format!("cannot read '{src}': {e}")))?;
    let file = amenbo_core::ops::automation_import::parse(&text)?;
    let made = with_store_mut(|store| Ok(store.automation_import(project_id, &file)?))?;
    Ok(WriteAck::new(&["automations", "automationActions"]).automation(made.id))
}

/// **Rename an automation, rewrite its notes, put it out of the way, or choose who a failed round is
/// filed to and what it is classified under.** Only what is `Some` is written. How many of its runs may
/// be going at once is its roles' headcount ([`automation_role_edit`]) and its run limit
/// ([`automation_run_limit_set`]), not one of these.
///
/// `failures_to` chooses a person or a role of this automation; core refuses a role of another one.
/// There is no taking it back to nobody from here: a launch is refused without one, so the screen only
/// ever moves it from one to another.
///
/// `failure_values` is the whole classification a failed round's task is filed with, by value ids —
/// `Some(vec![])` for none ([`amenbo_core::ops::automation::update`]). A value of another project, two
/// on one axis and a closed value the automation does not already hold are core's refusals. A required
/// axis left empty is written all the same, and the save and the launch check refuse it.
///
/// Archiving takes nothing away, and like every rewrite it goes through while a run of the automation
/// is going — the run reads the saved version it points at ([`amenbo_core::ops::automation::update`]). It
/// is what keeps a definition nobody launches any more out of a reader's way, so the row stays in the
/// list carrying the mark rather than leaving it — which is why `automation_page` goes on answering
/// with archived ones in it.
///
/// The preamble is not one of the three. It is what Amenbo puts at the head of every launch rather
/// than anything this automation holds ([`amenbo_core::agents::preamble`]).
#[tauri::command]
pub fn automation_edit(
    id: i64,
    name: Option<String>,
    notes: Option<String>,
    archived: Option<bool>,
    failures_to: Option<AutomationFailuresToDto>,
    failure_values: Option<Vec<i64>>,
) -> Result<WriteAck, CmdError> {
    let failures_to = failures_to.map(|to| Some(to.into()));
    with_store_mut(|store| {
        store.automation_update(
            id,
            name.as_deref(),
            notes.as_deref(),
            archived,
            failures_to,
            failure_values.as_deref(),
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Write the most runs that go at once across an automation's roles** — from 1 up to the cap, or
/// `None` for no limit ([`amenbo_core::ops::automation::run_limit_set`], `AMB-D-1145`). Like a role's
/// headcount it is part of the draft, and the next launch goes with it once it is saved. Core refuses a
/// limit outside 1 to the cap.
#[tauri::command]
pub fn automation_run_limit_set(id: i64, limit: Option<u32>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_run_limit_set(id, limit)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Turn the ranking of an automation's roles on or off** ([`amenbo_core::ops::automation::prioritized_set`],
/// `AMB-D-1267`). Turned on with no role numbered yet, core numbers them in the order they are defined in;
/// turned off, the numbers stay. Part of the draft, like the run limit.
#[tauri::command]
pub fn automation_prioritized_set(id: i64, on: bool) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_prioritized_set(id, on)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Rank an automation's roles in the order `role_ids` names them**, the first the top
/// ([`amenbo_core::ops::automation::priority_order_set`]). The build screen sends the whole order,
/// whether a role was dragged or moved one place. Core refuses a role left out, named twice or of
/// another automation, writing nothing.
#[tauri::command]
pub fn automation_priority_order_set(id: i64, role_ids: Vec<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_priority_order_set(id, &role_ids)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Add a trigger to an automation**, after the ones it already has and enabled — what files a task on
/// its own and starts a run of this automation with it ([`amenbo_core::ops::automation::trigger_add`]).
///
/// When it is next asked is not the screen's to say: core counts it from the write. What is refused
/// — a wait under a minute, a task with no title, a role of another automation and the rest — is
/// core's refusal, passed on as it is.
#[tauri::command]
pub fn automation_trigger_add(automation_id: i64, trigger: AutomationTriggerInputDto) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_trigger_add(automation_id, trigger.into())?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Write one trigger afresh**, named by its id ([`amenbo_core::ops::automation::trigger_update`]). It
/// keeps its place among the automation's triggers, whether it is enabled and when it last filed a
/// task; when it is next asked is counted afresh from the write. Core's refusals pass on as they are.
#[tauri::command]
pub fn automation_trigger_update(trigger_id: i64, trigger: AutomationTriggerInputDto) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_trigger_update(trigger_id, trigger.into())?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Take one trigger away from its automation** ([`amenbo_core::ops::automation::trigger_delete`]).
/// The others stay as they are, and so do the tasks it filed.
#[tauri::command]
pub fn automation_trigger_delete(trigger_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_trigger_delete(trigger_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Have one trigger be asked, or not** ([`amenbo_core::ops::automation::trigger_set_enabled`]). One
/// that is not files nothing; its `nextAt` stays where it was either way.
#[tauri::command]
pub fn automation_trigger_set_enabled(trigger_id: i64, enabled: bool) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_trigger_set_enabled(trigger_id, enabled)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Skip a trigger's next start, once** ([`amenbo_core::ops::automation::trigger_skip_next`]) — what
/// the notice a minute before it starts offers. Its `nextAt` moves on by one interval, so the start it
/// was about to make is not made and the one after it is. Core refuses one that does not start on time
/// or is switched off, and the refusal reaches the caller as it is (`AMB-D-1276`).
#[tauri::command]
pub fn automation_trigger_skip_next(trigger_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_trigger_skip_next(trigger_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Every trigger, listed** — those of every project where `project_id` is absent, of that project
/// alone otherwise — as the "triggers" tab draws them (`AMB-D-1275`): on or off, what holds each back,
/// and the count of them ([`amenbo_core::ops::automation_run::trigger_list`]). It is the same answer
/// the CLI reads, so the tab and the terminal cannot disagree on what starts next. It writes nothing.
#[tauri::command]
pub fn automation_trigger_list(project_id: Option<i64>) -> Result<AutomationTriggerListDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_trigger_list");
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let list = automation_run::trigger_list(conn, project_id, amenbo_core::time::Timestamp::now())?;
    // Each row carries the name of the role its condition counts the tasks of: what the condition
    // column names.
    let mut rows = Vec::with_capacity(list.rows.len());
    for row in list.rows {
        let condition_role_name = match row.trigger.condition.as_ref().and_then(|c| c.role_id) {
            Some(id) => read::automation_role(conn, id)?.map(|role| role.name),
            None => None,
        };
        rows.push(AutomationTriggerRowDto {
            project_id: row.project_id,
            project_name: row.project_name,
            automation_id: row.automation_id,
            automation_name: row.automation_name,
            role_id: row.role_id,
            role_name: row.role_name,
            condition_role_name,
            trigger: row.trigger.into(),
            starts_on_time: row.starts_on_time,
            held: row.held.map(Into::into),
            pending: row.pending,
            at_run_limit: row.at_run_limit,
            run_limit: row.run_limit,
            met_while_held: row.met_while_held,
        });
    }
    Ok(AutomationTriggerListDto {
        rows,
        all_projects_hold: list.all_projects_hold.map(Into::into),
        projects: list
            .projects
            .into_iter()
            .map(|p| AutomationTriggerProjectDto {
                project_id: p.project_id,
                project_name: p.project_name,
                hold: p.hold.map(Into::into),
                tally: p.tally.into(),
            })
            .collect(),
        tally: list.tally.into(),
    })
}

/// **Hold the triggers** of one project, or of every project where `project_id` is absent, for `span`
/// ([`amenbo_core::ops::automation::triggers_hold`], `AMB-D-1275`). While it holds, none of them starts
/// a run; the runs already under way go on. It is kept in the store, so the CLI reads it too.
#[tauri::command]
pub fn automation_triggers_hold(project_id: Option<i64>, span: AutomationTriggerHoldForDto) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_triggers_hold(project_id, span.into(), ActorKind::Human)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Resume the triggers** of one project, or of every project where `project_id` is absent
/// ([`amenbo_core::ops::automation::triggers_resume`]). A trigger whose time came while they were held
/// starts once, so the look is woken rather than left to its next turn.
#[tauri::command]
pub fn automation_triggers_resume(project_id: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_triggers_resume(project_id)?;
        Ok(())
    })?;
    crate::automation_watch::wake();
    Ok(WriteAck::new(&["automations"]))
}

/// **How many tasks a trigger's condition counts now, as it is typed** — before it is saved, so the
/// card can say beside it how many match ([`amenbo_core::ops::automation_run::condition_count_of`]).
/// The tasks are the automation's project's, matching `condition`'s filter and, where it names one,
/// worked under its role. It writes nothing; what writing the condition would refuse is refused here,
/// as core's refusal.
#[tauri::command]
pub fn automation_trigger_count(automation_id: i64, condition: AutomationTriggerConditionDto) -> Result<usize, CmdError> {
    let condition: amenbo_core::model::TriggerCondition = condition.into();
    let store = open_store_read()?;
    let counted = automation_run::condition_count_of(store.read_model().conn(), automation_id, &condition)?;
    Ok(counted.matched)
}

/// **The axes the task a trigger would file carries no value on, which its project requires** — with
/// `values`, its classification as it is typed, before it is saved, so the card can name them under
/// the classification and hold the save back until each has one
/// ([`amenbo_core::ops::automation::trigger_axes_empty_of`]). By name, in the project's order of axes;
/// the time axis counts as given where today has a value on it, as the save counts it. It writes
/// nothing.
#[tauri::command]
pub fn automation_trigger_axes_empty(automation_id: i64, values: Vec<i64>) -> Result<Vec<String>, CmdError> {
    let store = open_store_read()?;
    Ok(amenbo_core::ops::automation::trigger_axes_empty_of(store.read_model().conn(), automation_id, &values)?)
}

/// The tries of a trigger as it is typed that are running ([`automation_trigger_try`]), each by the tag
/// the card gave it, with what stops it.
fn trigger_tries() -> std::sync::MutexGuard<'static, HashMap<u64, Arc<AtomicBool>>> {
    static TRIES: OnceLock<Mutex<HashMap<u64, Arc<AtomicBool>>>> = OnceLock::new();
    // A poisoned lock guards a map still whole, so it is taken as it is.
    TRIES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// **Try a trigger as it is typed, before it is saved** — whether its condition holds now, what the
/// program it asks first says, and what the task it would file says
/// ([`amenbo_core::ops::automation_run::trigger_draft`]). Nothing is written: no trigger, no task, no
/// run, and its `nextAt` is not moved. What writing it would refuse is refused here, as core's refusal.
///
/// Its programs may run for hours, so it is `async` and runs off the store thread, the store closed
/// before they start. `tag` is the card's name for this try: [`automation_trigger_try_stop`] with it
/// stops the programs, which then say nothing.
#[tauri::command]
pub async fn automation_trigger_try(
    automation_id: i64,
    trigger: AutomationTriggerInputDto,
    tag: u64,
) -> Result<AutomationTriggerTriedDto, CmdError> {
    let stop = Arc::new(AtomicBool::new(false));
    trigger_tries().insert(tag, stop.clone());
    let new: amenbo_core::ops::automation::NewTrigger = trigger.into();
    let ran = tauri::async_runtime::spawn_blocking(move || -> Result<AutomationTriggerTriedDto, CmdError> {
        let draft = {
            let store = open_store_read()?;
            automation_run::trigger_draft(store.read_model().conn(), automation_id, new)?
        };
        Ok(draft.try_now(|| stop.load(Ordering::Relaxed)).into())
    })
    .await;
    trigger_tries().remove(&tag);
    ran.map_err(|e| -> CmdError { format!("trying the trigger did not run: {e}").into() })?
}

/// **Stop the try the card named `tag`** ([`automation_trigger_try`]) — its programs are stopped and say
/// nothing. A try already over is left as it is.
#[tauri::command]
pub fn automation_trigger_try_stop(tag: u64) {
    if let Some(stop) = trigger_tries().get(&tag) {
        stop.store(true, Ordering::Relaxed);
    }
}

/// **Delete an automation and everything built into it** — its steps with their declarations and
/// the edges and wires between them ([`amenbo_core::ops::automation::delete`]).
///
/// **An archived one takes its runs with it** — their steps, rounds, launches and files
/// (`AMB-D-1143`); [`automation_history`] counts them for the confirm. Core refuses the delete while
/// one of those runs is running or paused, or a launch has not ended, and refuses one not archived
/// while any run stands behind it. A refusal reaches the screen as the sentence core wrote.
#[tauri::command]
pub fn automation_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **How many runs, and rounds of them, the automation `id` has behind it**
/// ([`amenbo_core::store::Store::automation_history`]) — what deleting it, once archived, takes away.
/// Read before the delete, since afterwards there is nothing left to count.
#[tauri::command]
pub fn automation_history(id: i64) -> Result<AutomationHistoryDto, CmdError> {
    let store = open_store_read()?;
    Ok(store.automation_history(id)?.into())
}

/// **The library this project reaches** — the device's own actions first, then the project's own.
///
/// The two libraries answer as one list because they are one list on screen: what a reader is
/// choosing between is every action this automation could place, and which of the two holds one is a
/// column of that list rather than a second list to go and look in.
///
/// `project_id` `None` is the device's library alone — what the sidebar's "actions" tab lists, since a
/// project's own actions are made and changed from that project (`AMB-D-954`).
#[tauri::command]
pub fn automation_action_page(
    project_id: Option<i64>,
) -> Result<Vec<AutomationActionCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_action_page");
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let cards = automation_view::action_cards(conn, project_id)?;
    let mut out = Vec::with_capacity(cards.len());
    // A built-in's library action is kept on the device's shelf, but it is not one of the device's
    // actions: it is listed under its own head, from the definition (`automation_builtin_page`). The
    // split by its input is the exception: one is made per list of values, under a name of its own, in
    // the project's library (`AMB-D-1234`), so each is listed there like an action a person wrote.
    for card in cards.into_iter().filter(|card| listed(&card.action)) {
        out.push(AutomationActionCardDto {
            id: card.action.id,
            name: card.action.name,
            note: card.action.note,
            steps: card.steps,
            // The shelf travels as the fact the screen draws rather than as the project id: a screen
            // inside one project would only ever read an id back as "mine" or "the device's".
            global: card.action.project_id.is_none(),
            used_by: card.used_by,
            saved: card.saved.map(saved_dto),
            unsaved: card.unsaved,
        });
    }
    Ok(out)
}

/// **The library of every project** — the device's own actions first, then each project's own,
/// project by project in the sidebar's order ([`automation_view::every_action_card`]).
///
/// What the sidebar's "actions" tab lists with "every project" chosen (`AMB-D-992`), so each row
/// carries whose shelf holds it. The window holds every project, so nothing narrows the walk. Built-ins
/// are left out for the reason [`automation_action_page`] gives.
#[tauri::command]
pub fn automation_action_page_everywhere() -> Result<Vec<EveryAutomationActionCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_action_page_everywhere");
    let store = open_store_read()?;
    let cards = automation_view::every_action_card(store.read_model().conn(), None)?;
    Ok(cards
        .into_iter()
        .filter(|one| listed(&one.card.action))
        .map(|one| EveryAutomationActionCardDto {
            project_id: one.card.action.project_id,
            project_name: one.project_name,
            card: AutomationActionCardDto {
                id: one.card.action.id,
                name: one.card.action.name,
                note: one.card.action.note,
                steps: one.card.steps,
                global: one.card.action.project_id.is_none(),
                used_by: one.card.used_by,
                saved: one.card.saved.map(saved_dto),
                unsaved: one.card.unsaved,
            },
        })
        .collect())
}

/// **Whether a library action is listed among the library's actions** — every one a person wrote, and
/// each action of the built-in that splits by its input, which a person names and writes the ways out of.
/// Any other built-in is listed from its definition ([`automation_builtin_page`]).
fn listed(action: &amenbo_core::model::AutomationAction) -> bool {
    match action.builtin.as_deref() {
        None => true,
        Some(key) => key == SPLIT_BY_VALUE.key,
    }
}

/// **Make an action of the built-in that splits by its input** (`AMB-D-1234`) in `project`'s library,
/// called `name` — born with the way out for a value that matches none, and saved. Its values are written
/// on it as ways out afterwards ([`automation_exit_declare`]), and saved as its next version.
#[tauri::command]
pub fn automation_value_split_add(project: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_builtin_action_add(project, SPLIT_BY_VALUE.key, &name)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automationActions"]))
}

/// **The built-ins** (`AMB-D-964`), in the order the library lists them — read off Amenbo's own
/// definition ([`amenbo_core::ops::automation_builtin::all`]), which is what the library draws under its
/// own head and what opening one reads.
///
/// A built-in's library action is only written the first time one is placed, so the definition is
/// what is listed; the action, where one was written, only says how many automations place it.
#[tauri::command]
pub fn automation_builtin_page() -> Result<Vec<AutomationBuiltinDto>, CmdError> {
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let mut out = Vec::new();
    for one in automation_builtin::all() {
        // One action per version of it, and per axis for the one that splits by an axis — an automation
        // placing two of them is still one automation.
        let mut placing = std::collections::BTreeSet::new();
        for action in read::automation_actions_builtin(conn, one.key)? {
            placing.extend(automation_view::automations_placing(conn, action.id)?);
        }
        let used_by = placing.len();
        out.push(AutomationBuiltinDto {
            key: one.key.to_string(),
            name: one.name.to_string(),
            does: one.does.to_string(),
            steps: one.steps.iter().map(|line| line.to_string()).collect(),
            halts: one.halts.iter().map(|line| line.to_string()).collect(),
            settings: one
                .settings
                .iter()
                .map(|s| AutomationCfgDto {
                    name: s.name.to_string(),
                    kind: s.kind.as_str(),
                    required: s.required,
                    options: s.options.map(str::to_string),
                    value: None,
                })
                .collect(),
            inputs: one.ins.iter().map(builtin_port_dto).collect(),
            exits: one
                .exits
                .iter()
                .map(|e| AutomationBuiltinExitDto {
                    name: e.name.to_string(),
                    outputs: e.outs.iter().map(builtin_port_dto).collect(),
                })
                .collect(),
            used_by,
            starts_a_role_only: one.starts_a_role_only(),
        });
    }
    Ok(out)
}

fn builtin_port_dto(port: &automation_builtin::BuiltinPort) -> AutomationPortDto {
    AutomationPortDto {
        name: port.name.to_string(),
        kind: port.kind.as_str(),
        required: port.required,
        place_at: None,
        ext: None,
        fills: None,
        room_path: None,
        rewrites: None,
    }
}

/// **Put a built-in in on a line** ([`automation_step_insert`] for a built-in) — the way out that was
/// pressed comes to point at the new placement, in one transaction with the library action written
/// where none was yet. `axis` is the axis the one that splits by an axis splits by, and nothing for any
/// other (`AMB-D-973`).
#[tauri::command]
pub fn automation_builtin_insert(edge_id: i64, key: String, axis: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_builtin_insert(edge_id, &key, axis)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Put a built-in on after a way out that says nothing yet** — [`automation_builtin_insert`] for a
/// way out with no line to press. `axis` as for [`automation_builtin_insert`].
#[tauri::command]
pub fn automation_builtin_insert_at_exit(
    from_id: i64,
    exit_name: Option<String>,
    key: String,
    axis: Option<i64>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_builtin_insert_at_exit(from_id, exit_name.as_deref(), &key, axis)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Make a library action** — a name, and which library it lands in.
///
/// **It is born empty**, which is what an action born from a name is: no steps, no entry, and the two
/// ways out every declarer carries ([`amenbo_core::ops::automation::action_add`]). The first step is
/// written in the build screen the press lands in ([`automation_step_add`], `AMB-T-5315`), which is
/// where its prompt is given — asking for one here would be asking before there is a step to write it
/// on.
///
/// `project` is which library it lands in — the project's own, or the device's where every project
/// on this machine reaches it.
#[tauri::command]
pub fn automation_action_add(project: Option<i64>, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_add(project, &name, "")?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automationActions"]))
}

/// **Rename a library action, rewrite what it is for, or say whether it takes one run at a time.**
/// Only what is `Some` is written. These are all that is the action's own to write: the prompt and the
/// flags belong to its steps ([`automation_step_edit`]), who carries each step out to where the action
/// is placed ([`automation_placement_step_set`]), and what it declares has its own doors.
///
/// The note is the automation's notes one layer down: drawn where it is built and on the library's
/// row, never carried into a launch (`AMB-D-952`).
///
/// **One run at a time is kept in a version**, so writing it goes into the draft and reaches a
/// placement only once the action is saved ([`amenbo_core::ops::automation::action_set_one_at_a_time`]).
/// It is written after the name and the note, as two writes.
///
/// **Renaming parts nothing.** A placement points at the action by key, so every picture standing on
/// it reads the new name at once. So does renaming one of its ways out, which edges and wires key by
/// its id (`AMB-D-961`); renaming a port parts every wire that named the old one
/// ([`amenbo_core::ops::automation::action_update`]).
#[tauri::command]
pub fn automation_action_edit(
    id: i64,
    name: Option<String>,
    note: Option<String>,
    one_at_a_time: Option<bool>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        if name.is_some() || note.is_some() {
            store.automation_action_update(id, name.as_deref(), note.as_deref())?;
        }
        if let Some(on) = one_at_a_time {
            store.automation_action_set_one_at_a_time(id, on)?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Move a library action to another reach** — `null` to the device's library, a project's id to that
/// project's ([`amenbo_core::ops::automation::action_set_scope`]).
///
/// Into the device's library it always goes. Into a project it goes only while no automation of any
/// other project places it; otherwise core refuses and names each of those automations with its
/// project, which is the sentence the screen puts under the row. **Nothing is copied**: two actions of
/// the same words would part the moment one was rewritten (`AMB-D-954`).
///
/// Every picture standing on the action draws its reach, so the ack moves the automations as well as
/// the library.
#[tauri::command]
pub fn automation_action_set_scope(id: i64, project_id: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_set_scope(id, project_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Delete a library action with everything inside it** — its steps, their declarations and the
/// picture they are drawn into ([`amenbo_core::ops::automation::action_delete`]).
///
/// **Core refuses it while a placement stands on it**, saying how many: the placement would be left
/// standing on nothing, and what should stand there instead is not the list's to guess. The refusal
/// reaches the screen as core's sentence, the way a refused move does.
#[tauri::command]
pub fn automation_action_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automationActions"]))
}

/// **Save the automation as its next version** ([`amenbo_core::ops::automation::save`]). Refused with
/// the reasons the build screen lists (`save_blocks`); not refused while a run of it goes on
/// (`AMB-D-1015`).
#[tauri::command]
pub fn automation_save(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_save(id)?;
        Ok(())
    })?;
    // A run of it standing at its entry takes the new version up on the watch's next look, so that
    // look is taken now (`AMB-D-1015`).
    crate::automation_watch::wake();
    Ok(WriteAck::new(&["automations"]))
}

/// **Throw away what is written on the automation since its newest version**
/// ([`amenbo_core::ops::automation::discard`]). Every row goes back under the id it was saved with
/// (`AMB-D-961`); a placement only the draft held is gone.
#[tauri::command]
pub fn automation_discard(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_discard(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Write the automation out as one file** at the path the user picked
/// ([`amenbo_core::ops::automation_export::export`]) — its newest saved version with the actions it
/// places, never what is being written on it. The same body the terminal's `automation export` writes.
/// `dest` comes through the OS save dialog, which is where overwrite confirmation happens.
#[tauri::command]
pub fn automation_export(id: i64, dest: String) -> Result<(), CmdError> {
    let store = open_store_read()?;
    let file = store.automation_export(id)?;
    let body = serde_json::to_string_pretty(&file).map_err(|e| CmdError::from(e.to_string()))?;
    std::fs::write(&dest, body + "\n").map_err(|e| format!("cannot write to '{dest}': {e}").into())
}

/// **Save what is inside the action as its next version** ([`amenbo_core::ops::automation::action_save`]).
/// Refused with the reasons the action build screen lists (`save_blocks`); not refused while a run of an
/// automation placing it goes on (`AMB-D-1015`). The first save of an action made on the spot finishes
/// its creation and points the placements standing on it at version 1 (`AMB-D-1005`). The automations
/// placing it read which version each stands on, so their list is told too.
#[tauri::command]
pub fn automation_action_save(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_save(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Throw away what is written inside the action since its newest version**
/// ([`amenbo_core::ops::automation::action_discard`]). Every row goes back under the id it was saved
/// with (`AMB-D-961`).
#[tauri::command]
pub fn automation_action_discard(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_discard(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Give up an action made on the spot** (`AMB-D-1005`,
/// [`amenbo_core::ops::automation::action_abandon`]): the action and the placement standing on it go
/// in one act, and the lines into the placement go back to how they were before it was placed.
#[tauri::command]
pub fn automation_action_abandon(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_abandon(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change the step one library action opens.** Only what is `Some` is written.
///
/// The fields are the step's, not the placement's: a prompt and the flags belong to the terminal
/// that is stood up, and an action holds the steps. Writing one reaches every placement of that action,
/// which is what the library is for. Who carries the step out is not among them — that is chosen where
/// the action is placed ([`automation_placement_step_set`], `AMB-D-960`).
///
/// `work_dir` is a field with a third answer: written, cleared, or left alone. The pair of arguments
/// says which — `clear_work_dir` beats a `work_dir` beside it — rather than a single
/// `Option<Option<..>>`, which does not cross the IPC boundary as a shape a screen can write.
///
/// The script is the same (`AMB-D-1016`): `clear_script` makes the step one an AI carries out again,
/// and a `program` writes the script whole, with the arguments and the timeout beside it.
///
/// `clean_room` switches the step into a clean room or out of one. Core refuses it beside a script, and
/// on a step that holds a task port.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_step_edit(
    id: i64,
    name: Option<String>,
    prompt: Option<String>,
    interactive: Option<bool>,
    work_dir: Option<String>,
    clear_work_dir: Option<bool>,
    report_to_task: Option<bool>,
    history: Option<bool>,
    task_notes: Option<bool>,
    task_decisions: Option<bool>,
    task_comments: Option<bool>,
    program: Option<String>,
    args: Option<Vec<String>>,
    timeout_minutes: Option<i64>,
    clear_script: Option<bool>,
    clean_room: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let work_dir = match (clear_work_dir, work_dir.as_deref()) {
        (Some(true), _) => Some(None),
        (_, Some(name)) => Some(Some(name)),
        _ => None,
    };
    let script = match clear_script {
        Some(true) => Some(None),
        _ => new_script(program, args, timeout_minutes).map(Some),
    };
    with_store_mut(|store| {
        store.automation_step_update(
            id,
            name.as_deref(),
            prompt.as_deref(),
            interactive,
            work_dir,
            report_to_task,
            history,
            task_notes,
            task_decisions,
            task_comments,
            script,
            None,
            clean_room,
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Hand a step one more file to read**, at the bottom of its list.
///
/// The path is relative to the step's working folder; core refuses an empty one, an absolute one and
/// one that climbs out with `..`, and a name another file of the step already has.
#[tauri::command]
pub fn automation_step_file_add(step_id: i64, name: String, path: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_file_add(step_id, &name, &path, None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change a file a step reads**: its name, its path, or where it goes inside a clean room's temporary
/// folder. Only what is `Some` is written, and `clear_room_path` is how that last one is taken away.
/// Core refuses a room path that is empty, absolute, climbs out with `..` or runs into another of the
/// step's.
#[tauri::command]
pub fn automation_step_file_edit(
    id: i64,
    name: Option<String>,
    path: Option<String>,
    room_path: Option<String>,
    clear_room_path: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let room_path = written_or_cleared(room_path.as_deref(), clear_room_path);
    with_store_mut(|store| {
        store.automation_step_file_update(id, name.as_deref(), path.as_deref(), room_path)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Stop handing a step a file to read.**
#[tauri::command]
pub fn automation_step_file_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_file_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Add a step to an action**, with the ways out and inputs it is written with.
///
/// It is the one road into an action whose picture is still empty — every other way in is a line to
/// put a step on ([`automation_action_step_insert`]), and an action with no steps has none.
///
/// **A picture with nothing in it takes this step as its entry**, which is the step a placement of
/// the action opens first: the first box of an empty picture is the only one a run could open, and
/// leaving it unnamed would make the press half a press. Naming it is a second write, so an action
/// that gains the step and not the entry is what a refusal there leaves behind — visible on the
/// screen, where the entry is chosen.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_step_add(
    action_id: i64,
    name: String,
    prompt: String,
    interactive: bool,
    program: Option<String>,
    args: Option<Vec<String>>,
    timeout_minutes: Option<i64>,
    exits: Vec<String>,
    inputs: Vec<(String, String, bool)>,
) -> Result<WriteAck, CmdError> {
    let mut ports = Vec::with_capacity(inputs.len());
    for (name, kind, required) in inputs {
        ports.push((name, port_kind(&kind)?, required));
    }
    let new = NewStep {
        name,
        prompt,
        interactive,
        work_dir_ref: None,
        report_to_task: false,
        show_history: true,
        show_notes: true,
        show_decisions: true,
        show_comments: true,
        expected_minutes: None,
        script: new_script(program, args, timeout_minutes),
        clean_room: false,
    };
    with_store_mut(|store| {
        let first = read::automation_action_step_ids(store.read_model().conn(), action_id)?.is_empty();
        let step = store.automation_step_add(action_id, new)?;
        for name in &exits {
            store.automation_exit_add(AutomationOwner::Step, step.id, Some(name))?;
        }
        for (name, kind, required) in &ports {
            store.automation_port_add(
                AutomationPortOwner::Step,
                step.id,
                AutomationPortDirection::In,
                name,
                *kind,
                *required,
                None,
                None,
            )?;
        }
        if first {
            store.automation_action_set_entry(action_id, Some(step.id))?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Make an empty action and put it in on a line** ([`amenbo_core::ops::automation::placement_insert_new`])
/// — the one road a new action comes onto a picture by. The way out that was pressed comes to point at the new
/// placement, and the new placement goes on to where that way out used to, in one transaction; the
/// ack names the action it made, for the screen to go and build it.
#[tauri::command]
pub fn automation_placement_insert_new(
    edge_id: i64,
    name: String,
    shelf: String,
) -> Result<WriteAck, CmdError> {
    let shelf = action_shelf(&shelf)?;
    let placed =
        with_store_mut(|store| Ok(store.automation_placement_insert_new(edge_id, shelf, &name)?))?;
    Ok(WriteAck::new(&["automations", "automationActions"])
        .action(placed.placement.action_id)
        .placed(placed.closer.as_ref()))
}

/// **Make an empty action and put it on after a way out that says nothing yet**
/// ([`amenbo_core::ops::automation::placement_insert_new_at_exit`]) — [`automation_placement_insert_new`]
/// for a way out with no line to press. The way out comes to point at the new placement, whose own
/// ways out are left saying nothing; the ack names the action it made, as that one's does.
#[tauri::command]
pub fn automation_placement_insert_new_at_exit(
    from_id: i64,
    exit_name: Option<String>,
    name: String,
    shelf: String,
) -> Result<WriteAck, CmdError> {
    let shelf = action_shelf(&shelf)?;
    let placed = with_store_mut(|store| {
        Ok(store.automation_placement_insert_new_at_exit(from_id, exit_name.as_deref(), shelf, &name)?)
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"])
        .action(placed.placement.action_id)
        .placed(placed.closer.as_ref()))
}

/// Which library an action written at a picture lands in, as the screen sends it. An unknown word is
/// refused here rather than guessed at: the two are what core knows
/// ([`amenbo_core::ops::automation::ActionShelf`]).
fn action_shelf(word: &str) -> Result<ActionShelf, CmdError> {
    match word {
        "device" => Ok(ActionShelf::Device),
        "project" => Ok(ActionShelf::Project),
        _ => Err(amenbo_core::Error::invalid(format!(
            "'{word}' is no library — say 'device' or 'project'"
        ))
        .into()),
    }
}

/// The script a step is written with, as the screen sends it: a step with a `program` runs it, and one
/// without is carried out by an AI. Whether the program is a full path and the timeout is in range is
/// core's to say ([`amenbo_core::ops::automation::step_add`]).
fn new_script(
    program: Option<String>,
    args: Option<Vec<String>>,
    timeout_minutes: Option<i64>,
) -> Option<NewScript> {
    program.map(|program| NewScript { program, args: args.unwrap_or_default(), timeout_minutes })
}

/// **Put a step in on a line inside an action** — the one road by which a step joins a picture
/// already drawn: the way out that was pressed comes to point at the new step, and the new step goes
/// on to whatever that way out used to reach ([`amenbo_core::ops::automation::step_insert`]).
///
/// **A step inside an action always carries its own prompt.** An action does not place actions
/// (`AMB-D-949`), so there is nothing to pick out of the library here — which is what tells this door
/// apart from [`automation_step_insert`], the one that puts an action in on an automation's line.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_action_step_insert(
    edge_id: i64,
    name: String,
    prompt: String,
    interactive: bool,
    program: Option<String>,
    args: Option<Vec<String>>,
    timeout_minutes: Option<i64>,
    exits: Vec<String>,
    inputs: Vec<(String, String, bool)>,
) -> Result<WriteAck, CmdError> {
    let mut ports = Vec::with_capacity(inputs.len());
    for (name, kind, required) in inputs {
        ports.push((name, port_kind(&kind)?, required));
    }
    let new = NewStep {
        name,
        prompt,
        interactive,
        work_dir_ref: None,
        report_to_task: false,
        show_history: true,
        show_notes: true,
        show_decisions: true,
        show_comments: true,
        expected_minutes: None,
        script: new_script(program, args, timeout_minutes),
        clean_room: false,
    };
    with_store_mut(|store| {
        store.automation_step_insert(edge_id, new, &exits, &ports)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Put a step on after a way out that says nothing yet, inside an action**
/// ([`amenbo_core::ops::automation::step_insert_at_exit`]) — [`automation_action_step_insert`] for a
/// way out with no line to press. The way out comes to point at the new step, whose own ways out are
/// left saying nothing.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_action_step_insert_at_exit(
    from_id: i64,
    exit_name: Option<String>,
    name: String,
    prompt: String,
    interactive: bool,
    program: Option<String>,
    args: Option<Vec<String>>,
    timeout_minutes: Option<i64>,
    exits: Vec<String>,
    inputs: Vec<(String, String, bool)>,
) -> Result<WriteAck, CmdError> {
    let mut ports = Vec::with_capacity(inputs.len());
    for (name, kind, required) in inputs {
        ports.push((name, port_kind(&kind)?, required));
    }
    let mut new = NewStep::new(&name, &prompt);
    new.interactive = interactive;
    new.script = new_script(program, args, timeout_minutes);
    with_store_mut(|store| {
        store.automation_step_insert_at_exit(from_id, exit_name.as_deref(), new, &exits, &ports)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take a step out of its action**, with what it declared and every line naming it at either end.
///
/// **Losing the entry clears it** rather than being refused: an action under construction has to be
/// able to lose any step, and what an action left without an entry is, is one the launch check names
/// ([`amenbo_core::ops::automation::step_delete`]).
#[tauri::command]
pub fn automation_step_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Name the step a placement of this action opens first**, or clear it with no `step`.
///
/// It is the action's own row and not a line on the picture: where a run enters is not something the
/// edges can say, the entry being the one box nothing points at.
#[tauri::command]
pub fn automation_action_entry_set(
    action_id: i64,
    step: Option<i64>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_action_set_entry(action_id, step)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// One library action's whole definition, or nothing where that id names none — the action build
/// screen's one read (`AMB-T-5315`).
#[tauri::command]
pub fn automation_action_detail(id: i64) -> Result<Option<AutomationActionDetailDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_action_detail");
    let store = open_store_read()?;
    let Some(view) = automation_view::action_detail(store.read_model().conn(), id)? else {
        return Ok(None);
    };
    let conn = store.read_model().conn();
    let held_by = run_cards(&store, automation_view::run_ids_holding_action(conn, id)?)?;
    let mut placed_on = Vec::new();
    for automation_id in automation_view::automations_placing(conn, id)? {
        if let Some(one) = read::automation(conn, automation_id)? {
            // Each version once, oldest first: an automation may place the action more than once, each
            // placement on a version of its own, and one that stands on none adds nothing.
            let mut versions: Vec<i64> = view
                .placed_at
                .iter()
                .filter(|p| p.automation_id == automation_id)
                .filter_map(|p| p.version)
                .collect();
            versions.sort_unstable();
            versions.dedup();
            placed_on.push(AutomationPlacedOnDto {
                id: one.id,
                name: one.name,
                project: one.project_id,
                versions,
            });
        }
    }
    // Asked the way the save asks it (`amenbo_core::ops::automation::action_save`): only what the action
    // answers for on its own.
    let save_blocks = automation_run::check_action(conn, id)?;
    Ok(Some(action_detail_dto(view, held_by, placed_on, &save_blocks)))
}

/// **Take one action off a picture**, with the answers written on it and every line naming it. The
/// action itself is untouched: the library outlives any one picture.
#[tauri::command]
pub fn automation_placement_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_placement_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

// ───────────────────────── what an action and its steps declare ─────────────────────────
//
// **Two declarers, one set of doors** (`AMB-D-949`). A way out and an input are declared either by a
// library action — which is what every placement of it is read and wired by — or by one step inside
// it, which is what the picture drawn inside the action is wired by. The row is the same shape
// whichever of the two says it (`amenbo_core::model::AutomationOwner`), so each door below takes
// `owner` and the id of that owner rather than being written twice.
//
// **A setting has one declarer and no second door.** It is the action's, and each placement answers
// it on a row of its own (`automation_cfg_answer`); a step declares none.
//
// There is no id on a setting or an input for a screen to send: the two rows a setting has — the
// action's declaration and each placement's answer — are folded into the one row a screen draws
// (cfg_dto), so a name is what turns into a row here.

/// Which of the two is declaring, as the screens spell it. Refused here rather than guessed: a door
/// that fell back to the action would write the outside contract where a step was meant.
fn declarer(word: &str) -> Result<AutomationOwner, CmdError> {
    AutomationOwner::parse(word).ok_or_else(|| {
        amenbo_core::Error::invalid(format!(
            "'{word}' is neither of the two that declare a way out or an input (step, action)"
        ))
        .into()
    })
}

/// A declaration the owner was expected to carry and does not — the panel naming a row that has
/// since gone, which is what a definition re-read after somebody else's write looks like.
fn undeclared(what: &str, owner: AutomationOwner, owner_id: i64, name: &str) -> CmdError {
    let who = owner.as_str();
    amenbo_core::Error::not_found(format!("{who} '{owner_id}' declares no {what} called '{name}'"))
        .into()
}

/// One of this owner's ways out, by the name the panel holds it under. `None` is the done one
/// ([`amenbo_core::model::DONE_EXIT`]).
fn exit_row(
    store: &amenbo_core::Store,
    owner: AutomationOwner,
    owner_id: i64,
    name: Option<&str>,
) -> Result<i64, CmdError> {
    let found =
        read::automation_exit_by_name(store.read_model().conn(), owner, owner_id, name)?;
    found.map(|one| one.id).ok_or_else(|| {
        undeclared("way out", owner, owner_id, name.unwrap_or(amenbo_core::model::DONE_EXIT))
    })
}

/// One of this action's settings, by name.
fn cfg_row(store: &amenbo_core::Store, action_id: i64, name: &str) -> Result<i64, CmdError> {
    let found = read::automation_cfg_by_name(
        store.read_model().conn(),
        AutomationCfgOwner::Action,
        action_id,
        name,
    )?;
    found
        .map(|one| one.id)
        .ok_or_else(|| undeclared("setting", AutomationOwner::Action, action_id, name))
}

/// One of this owner's inputs, by name.
fn input_row(
    store: &amenbo_core::Store,
    owner: AutomationOwner,
    owner_id: i64,
    name: &str,
) -> Result<i64, CmdError> {
    let found = read::automation_port_by_name(
        store.read_model().conn(),
        port_owner(owner),
        owner_id,
        AutomationPortDirection::In,
        name,
    )?;
    found.map(|one| one.id).ok_or_else(|| undeclared("input", owner, owner_id, name))
}

/// The port owner a declarer is, for the doors that write one.
fn port_owner(owner: AutomationOwner) -> AutomationPortOwner {
    match owner {
        AutomationOwner::Step => AutomationPortOwner::Step,
        AutomationOwner::Action => AutomationPortOwner::Action,
    }
}

/// The kind a setting takes its answer as, refused here rather than stored: no row may exist whose
/// kind no control knows how to draw.
fn cfg_kind(word: &str) -> Result<AutomationCfgKind, CmdError> {
    AutomationCfgKind::parse(word).ok_or_else(|| {
        amenbo_core::Error::invalid(format!(
            "'{word}' is not a kind a setting can be (taskfilter, folder, choice, number, text)"
        ))
        .into()
    })
}

/// What a port carries, refused here for [`cfg_kind`]'s reason. Asked by every door that takes one
/// from a screen — an input declared on a step, an output declared on a way out, and the inputs a
/// step arrives with — so all three refuse in the same words.
fn port_kind(word: &str) -> Result<AutomationPortKind, CmdError> {
    AutomationPortKind::parse(word).ok_or_else(|| {
        amenbo_core::Error::invalid(format!(
            "'{word}' is not something a port carries — value, file, task_take or task_make"
        ))
        .into()
    })
}

/// **Declare another way out of this action, or of one step inside it.** Both are born carrying the
/// done one and the error one, so this is the second and every one after it — and `*` is refused
/// as a name, that one being carried already ([`amenbo_core::ops::automation::exit_add`]).
#[tauri::command]
pub fn automation_exit_declare(
    owner: String,
    owner_id: i64,
    name: String,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    with_store_mut(|store| {
        store.automation_exit_add(owner, owner_id, Some(&name))?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Rename one way out.** A way out keeps a name, so a `null` `to` is refused
/// ([`amenbo_core::ops::automation::exit_rename`]). Every edge and every wire on it stays on it: core
/// keys them by the way out's row, not its name.
#[tauri::command]
pub fn automation_exit_rename(
    owner: String,
    owner_id: i64,
    from: Option<String>,
    to: Option<String>,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    with_store_mut(|store| {
        let id = exit_row(store, owner, owner_id, from.as_deref())?;
        store.automation_exit_rename(id, to.as_deref())?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take one way out away**, with the outputs declared on it. The error one is refused by core:
/// every declarer carries it whether or not a row says so.
#[tauri::command]
pub fn automation_exit_remove(
    owner: String,
    owner_id: i64,
    name: Option<String>,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    with_store_mut(|store| {
        let id = exit_row(store, owner, owner_id, name.as_deref())?;
        store.automation_exit_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Declare a setting on this action** — the name it is answered under, the kind of answer it takes,
/// and whether it has to be answered. `options` is the choice list, as JSON, and belongs to
/// `choice` alone. Each placement of the action answers it on a row of its own.
#[tauri::command]
pub fn automation_cfg_declare(
    action_id: i64,
    name: String,
    kind: String,
    required: bool,
    options: Option<String>,
) -> Result<WriteAck, CmdError> {
    let kind = cfg_kind(&kind)?;
    with_store_mut(|store| {
        store.automation_cfg_add(action_id, &name, kind, required, options.as_deref())?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change a setting's declaration.** Only what is `Some` is written, and `name` names the row
/// while `rename` is what it becomes.
///
/// `options` is a field with a third answer — written, cleared, or left alone — carried as the pair
/// `options` / `clear_options` for the reason [`automation_step_edit`]'s model is
/// (`Option<Option<..>>` does not cross the IPC boundary as a shape a screen can write).
/// **Moving a `choice` to another kind has to clear the list in the same call**: core refuses a
/// choice list on a kind that would never show it.
#[tauri::command]
pub fn automation_cfg_edit(
    action_id: i64,
    name: String,
    rename: Option<String>,
    kind: Option<String>,
    required: Option<bool>,
    options: Option<String>,
    clear_options: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let kind = kind.as_deref().map(cfg_kind).transpose()?;
    let options = match (clear_options, options.as_deref()) {
        (Some(true), _) => Some(None),
        (_, Some(options)) => Some(Some(options)),
        _ => None,
    };
    with_store_mut(|store| {
        let id = cfg_row(store, action_id, &name)?;
        store.automation_cfg_update(id, rename.as_deref(), kind, required, options)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take a setting away**, leaving the answers written for it on the placements it was declared to.
#[tauri::command]
pub fn automation_cfg_remove(action_id: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let id = cfg_row(store, action_id, &name)?;
        store.automation_cfg_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Declare an input on this action** — what it takes in, and whether a run may open a placement of
/// it with nothing reaching that input. An output belongs to the way out that produced it and is not
/// sayable here ([`amenbo_core::ops::automation::port_add`]).
#[tauri::command]
pub fn automation_input_declare(
    owner: String,
    owner_id: i64,
    name: String,
    kind: String,
    required: bool,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    let kind = port_kind(&kind)?;
    with_store_mut(|store| {
        store.automation_port_add(
            port_owner(owner),
            owner_id,
            AutomationPortDirection::In,
            &name,
            kind,
            required,
            None,
            None,
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change an input's declaration.** Only what is `Some` is written; renaming parts every wire that
/// named the old name, for [`automation_exit_rename`]'s reason. Where a clean room step's input is
/// put inside the room's temporary folder is written, or taken away by `clear_room_path`, for
/// [`automation_step_edit`]'s reason.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_input_edit(
    owner: String,
    owner_id: i64,
    name: String,
    rename: Option<String>,
    kind: Option<String>,
    required: Option<bool>,
    room_path: Option<String>,
    clear_room_path: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    let kind = kind.as_deref().map(port_kind).transpose()?;
    let room_path = written_or_cleared(room_path.as_deref(), clear_room_path);
    with_store_mut(|store| {
        let id = input_row(store, owner, owner_id, &name)?;
        store.automation_port_update(id, rename.as_deref(), kind, required, None, None, room_path, None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take an input away**, with the wires inside its action that fed it. An automation's wires into it
/// stay: the version a placement points at still declares it.
#[tauri::command]
pub fn automation_input_remove(
    owner: String,
    owner_id: i64,
    name: String,
) -> Result<WriteAck, CmdError> {
    let owner = declarer(&owner)?;
    with_store_mut(|store| {
        let id = input_row(store, owner, owner_id, &name)?;
        store.automation_port_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Answer one setting on one placement**, or leave it unanswered with no `value`.
///
/// The answer travels as the JSON its kind takes — a string for a folder, a choice and a text, a
/// number for a number, and an object naming each part of a task filter. The shape is the screen's to
/// build, because the control that took it is the screen's too
/// (`app/src/screens/automationCfg.ts`); core refuses an answer its kind does not take and keeps the
/// rest as it is handed ([`amenbo_core::ops::automation::cfg_set`]).
///
/// Each placement answers on a row of its own under the declared name, so one action placed twice is
/// not answered for both at once. That split is core's, and this door does not have to know which of
/// the two rows it is writing.
#[tauri::command]
pub fn automation_cfg_answer(
    placement_id: i64,
    name: String,
    value: Option<String>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_cfg_set(placement_id, &name, value.as_deref())?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Choose who carries one step out at one placement** — the agent, and the model where one is
/// named — or, with no `agent`, leave nobody chosen (`AMB-D-960`). `model` absent is the agent's own
/// default.
///
/// It is the placement's to say because the same action placed on two pictures may be run by two
/// different models, and an action holds several steps, so the choice is made step by step
/// ([`amenbo_core::ops::automation::placement_step_set`]).
#[tauri::command]
pub fn automation_placement_step_set(
    placement_id: i64,
    step_id: i64,
    agent: Option<String>,
    model: Option<String>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        match agent.as_deref() {
            Some(agent) => {
                store.automation_placement_step_set(placement_id, step_id, agent, model.as_deref())?;
            }
            None => store.automation_placement_step_clear(placement_id, step_id)?,
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Move a placement onto another saved version of its action** (`AMB-D-1000`) — Amenbo never moves
/// it by itself. A built-in's placement is refused
/// ([`amenbo_core::ops::automation::placement_version_set`]).
#[tauri::command]
pub fn automation_placement_version_set(placement_id: i64, version: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_placement_version_set(placement_id, version)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Define a role in an automation**, after the roles already there
/// ([`amenbo_core::ops::automation::role_add`]). Only the name is required. `headcount` is how many are
/// in it, 1 unless given; core refuses one outside 1 to [`amenbo_core::model::MAX_ROLE_HEADCOUNT`].
/// `model` is named beside `agent` and with no agent is refused by core: the model is the agent's model.
#[tauri::command]
pub fn automation_role_add(
    automation_id: i64,
    name: String,
    headcount: Option<u32>,
    icon: Option<String>,
    entry_placement_id: Option<i64>,
    agent: Option<String>,
    model: Option<String>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_role_add(
            automation_id,
            NewRole { name, headcount, take_order: None, starts_by: None, icon, entry_placement_id, agent, model },
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Change a role's name, how many are in it, how its round starts, icon, the placement its round
/// starts at, or its default agent and model** ([`amenbo_core::ops::automation::role_update`]). Only the
/// fields named are written. A headcount outside 1 to [`amenbo_core::model::MAX_ROLE_HEADCOUNT`] is
/// refused by core.
///
/// `starts_by` is `task` or `trigger` ([`RoleStart`], `AMB-D-1127`); any other word is refused here.
/// Changing it takes away where the round starts, and a role failed rounds are filed to is not made to
/// start by a trigger — both core's (`AMB-D-1142`).
///
/// Each of the four taken-away fields has a third answer — written, cleared, or left alone — and is
/// carried as the pair `x` / `clear_x` for the reason [`automation_step_edit`]'s `work_dir` is: the
/// clear beats a value beside it. Clearing the agent clears the model with it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_role_edit(
    id: i64,
    name: Option<String>,
    headcount: Option<u32>,
    starts_by: Option<String>,
    icon: Option<String>,
    clear_icon: Option<bool>,
    entry_placement_id: Option<i64>,
    clear_entry: Option<bool>,
    agent: Option<String>,
    clear_agent: Option<bool>,
    model: Option<String>,
    clear_model: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let starts_by = starts_by
        .map(|word| {
            RoleStart::parse(&word).ok_or_else(|| {
                amenbo_core::Error::invalid(format!("'{word}' is no way a role starts — say 'task' or 'trigger'"))
            })
        })
        .transpose()?;
    let change = RoleChange {
        name,
        headcount,
        take_order: None,
        starts_by,
        icon: write_or_clear(icon, clear_icon),
        entry_placement_id: write_or_clear(entry_placement_id, clear_entry),
        agent: write_or_clear(agent, clear_agent),
        model: write_or_clear(model, clear_model),
    };
    with_store_mut(|store| {
        store.automation_role_update(id, change)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// A field with three answers, from the pair a screen writes it with: cleared where `clear` says so,
/// written where a value came, left alone otherwise.
fn write_or_clear<T>(value: Option<T>, clear: Option<bool>) -> Option<Option<T>> {
    match (clear, value) {
        (Some(true), _) => Some(None),
        (_, Some(value)) => Some(Some(value)),
        _ => None,
    }
}

/// **Give a role that starts nowhere its start: the built-in that takes a task**
/// ([`amenbo_core::ops::automation::role_start_take_task`], `AMB-D-1123`). Each role takes from its
/// own waiting tasks, so that one built-in is the only start a role has. It is put on the picture and
/// made the role's start in one transaction, and its id comes back for the picture to mark. A role
/// that already starts somewhere is core's refusal, passed on.
#[tauri::command]
pub fn automation_role_start_take_task(id: i64) -> Result<WriteAck, CmdError> {
    let started = with_store_mut(|store| Ok(store.automation_role_start_take_task(id)?))?;
    Ok(WriteAck::new(&["automations", "automationActions"]).placed(Some(&started.placement)))
}

/// **Give a role started by a trigger its start: an action off the shelf**
/// ([`amenbo_core::ops::automation::role_start_at`], `AMB-D-1127`). It is put on the picture and made
/// the role's start in one transaction. The reader picked it, so the ack names no placement put on for
/// them. The built-in that takes a task, a role started by a task, and one that already starts somewhere
/// are core's refusals, passed on.
#[tauri::command]
pub fn automation_role_start_at(id: i64, action: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_role_start_at(id, action)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// [`automation_role_start_at`] for a built-in, named by its key — its library action written on the
/// way where none was yet. `axis` as for [`automation_builtin_insert`].
#[tauri::command]
pub fn automation_role_start_at_builtin(id: i64, key: String, axis: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_role_start_at_builtin(id, &key, axis)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Make an empty action and give a role started by a trigger its start there**
/// ([`amenbo_core::ops::automation::role_start_new`]) — [`automation_role_start_at`] for an action made
/// on the spot. The ack names the action made, for the screen to go and build it, as
/// [`automation_placement_insert_new`]'s does.
#[tauri::command]
pub fn automation_role_start_new(id: i64, name: String, shelf: String) -> Result<WriteAck, CmdError> {
    let shelf = action_shelf(&shelf)?;
    let started = with_store_mut(|store| Ok(store.automation_role_start_new(id, shelf, &name)?))?;
    Ok(WriteAck::new(&["automations", "automationActions"]).action(started.placement.action_id))
}

/// **Take a role out of its automation** ([`amenbo_core::ops::automation::role_delete`]). The
/// placement its round started at stays on the picture, and the tasks worked under it are left with
/// no role. The last role is not taken out — core's refusal, passed on.
#[tauri::command]
pub fn automation_role_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_role_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations"]))
}

/// **Put a library action in on a line** — the one road by which an action already on the shelf joins
/// a picture already drawn. The way out that was pressed comes to point at the new placement, and the
/// new placement goes on to where that way out used to reach.
///
/// An action made on the spot comes in by [`automation_placement_insert_new`] instead: that one makes
/// the action as well, and hands its id back.
///
/// The whole press is one transaction, edges and all: a box left behind with the line still running
/// past it is a picture nobody asked for.
#[tauri::command]
pub fn automation_step_insert(edge_id: i64, action: i64) -> Result<WriteAck, CmdError> {
    let placed = with_store_mut(|store| Ok(store.automation_placement_insert(edge_id, action)?))?;
    Ok(WriteAck::new(&["automations", "automationActions"]).placed(placed.closer.as_ref()))
}

/// **Put a library action on after a way out that says nothing yet**
/// ([`amenbo_core::ops::automation::placement_insert_at_exit`]) — [`automation_step_insert`] for a way
/// out with no line to press. The way out comes to point at the new placement, whose own ways out are
/// left saying nothing.
#[tauri::command]
pub fn automation_step_insert_at_exit(
    from_id: i64,
    exit_name: Option<String>,
    action: i64,
) -> Result<WriteAck, CmdError> {
    let placed = with_store_mut(|store| {
        Ok(store.automation_placement_insert_at_exit(from_id, exit_name.as_deref(), action)?)
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]).placed(placed.closer.as_ref()))
}

// ───────────────────────── what happens after a way out ─────────────────────────
//
// An edge belongs to the picture, so these doors name the placement it leaves and the placement it
// opens — never the action, whose ways out are declared elsewhere on this file. One way out decides
// one thing, and core refuses a second edge on the same one.

/// What a way out is said to do, as the screen sends it: the word, the box a `go` opens, and the way
/// out of the action an `exit` returns to (`None` there being the done one).
fn edge_target(
    ends: &str,
    to_id: Option<i64>,
    exit_to: Option<String>,
) -> Result<EdgeTarget, CmdError> {
    match (ends, to_id) {
        ("go", Some(to)) => Ok(EdgeTarget::Go(to)),
        ("go", None) => {
            Err(amenbo_core::Error::invalid("say which box this way out opens").into())
        }
        ("exit", _) => Ok(EdgeTarget::Exit(exit_to)),
        ("done", _) => Ok(EdgeTarget::Done),
        ("halt", _) => Ok(EdgeTarget::Halt),
        _ => Err(amenbo_core::Error::invalid(format!(
            "'{ends}' is not one of the things a way out does — open another box, leave the action, \
             close the task, or stop the run"
        ))
        .into()),
    }
}

/// **Say what happens after one box leaves through one way out**
/// ([`amenbo_core::ops::automation::edge_add`]) — a placement on an automation, a step inside an
/// action, as `picture` says.
///
/// **A new `go` edge is born capped**, at [`amenbo_core::model::DEFAULT_MAX_TIMES`], which is the
/// answer the command line gives the same silence: what a limit guards against is a loop that never
/// converges, and a builder who never thought about one is who that loop happens to. The limit is
/// then a field like any other (`automation_edge_edit`), and a picture that wants no limit says so
/// there. An edge that closes the task or stops the run is taken once and carries none — core
/// refuses one.
#[tauri::command]
pub fn automation_edge_add(
    picture: String,
    from_id: i64,
    exit_name: Option<String>,
    ends: String,
    to_id: Option<i64>,
    exit_to: Option<String>,
) -> Result<WriteAck, CmdError> {
    let picture = picture_owner(&picture)?;
    let target = edge_target(&ends, to_id, exit_to)?;
    let max_times = match target {
        EdgeTarget::Go(_) => Some(amenbo_core::model::DEFAULT_MAX_TIMES),
        _ => None,
    };
    with_store_mut(|store| {
        store.automation_edge_add(picture, from_id, exit_name.as_deref(), target, max_times)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change where an edge goes, or how often it may be taken.** Only what is `Some` is written, and
/// `clear_max_times` is how the limit is taken away — an absent `max_times` leaves it alone
/// ([`amenbo_core::ops::automation::edge_update`]).
///
/// The way out it hangs on is not among the fields: that pair is what the edge *is*, so moving it to
/// another way out is a remove and an add.
#[tauri::command]
pub fn automation_edge_edit(
    id: i64,
    ends: Option<String>,
    to_id: Option<i64>,
    exit_to: Option<String>,
    max_times: Option<i64>,
    clear_max_times: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let target = match ends {
        Some(ends) => Some(edge_target(&ends, to_id, exit_to)?),
        None => None,
    };
    let max_times = match (clear_max_times, max_times) {
        (Some(true), _) => Some(None),
        (_, Some(n)) => Some(Some(n)),
        _ => None,
    };
    with_store_mut(|store| {
        store.automation_edge_update(id, target, max_times)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take away what a way out said it did.** The way out is then read as saying nothing, which for
/// the error one means stopping the run and calling a person, and for any other means a run that
/// leaves through it has nowhere to go — which the launch check names
/// ([`amenbo_core::ops::automation::edge_delete`]).
#[tauri::command]
pub fn automation_edge_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_edge_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Declare what a way out hands on.**
///
/// It belongs to the way out and not to the step, because what is handed on is produced by leaving
/// through that particular way out — a step with three ways out hands on three different things
/// ([`amenbo_core::ops::automation::port_add`]).
#[tauri::command]
pub fn automation_output_add(
    exit_id: i64,
    name: String,
    kind: String,
    required: bool,
) -> Result<WriteAck, CmdError> {
    let kind = port_kind(&kind)?;
    with_store_mut(|store| {
        store.automation_port_add(
            AutomationPortOwner::Exit,
            exit_id,
            AutomationPortDirection::Out,
            &name,
            kind,
            required,
            None,
            None,
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change where a file output is copied to, the extension it is named with, and where it is written
/// inside the room's temporary folder** — a clean room step's file output alone
/// ([`amenbo_core::ops::automation::port_update`]). Core refuses a path that is absolute or climbs out
/// with `..`, an extension without its dot, and a room path that is empty or runs into another of the
/// step's.
///
/// `rewrites` names the input of the step carrying a file, and `rewrites_file` the file the step is
/// handed, that the output rewrites in place (`AMB-D-1245`); the input wins where both are given. An
/// output that rewrites one says no room path of its own, so whoever names one clears the room path in
/// the same call. Whether the output may rewrite it is core's to say.
///
/// Each is written, or taken away by its `clear_*`, for [`automation_step_edit`]'s reason; what
/// neither names is left as it is.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn automation_output_edit(
    exit_id: i64,
    name: String,
    place_at: Option<String>,
    clear_place_at: Option<bool>,
    ext: Option<String>,
    clear_ext: Option<bool>,
    room_path: Option<String>,
    clear_room_path: Option<bool>,
    rewrites: Option<String>,
    rewrites_file: Option<String>,
    clear_rewrites: Option<bool>,
) -> Result<WriteAck, CmdError> {
    let place_at = written_or_cleared(place_at.as_deref(), clear_place_at);
    let ext = written_or_cleared(ext.as_deref(), clear_ext);
    let room_path = written_or_cleared(room_path.as_deref(), clear_room_path);
    with_store_mut(|store| {
        let rewrites = match (clear_rewrites, rewrites.as_deref(), rewrites_file.as_deref()) {
            (Some(true), _, _) => Some(None),
            (_, None, None) => None,
            (_, input, file) => Some(Some(rewrite_named(store, exit_id, input, file)?)),
        };
        let found = read::automation_port_by_name(
            store.read_model().conn(),
            AutomationPortOwner::Exit,
            exit_id,
            AutomationPortDirection::Out,
            &name,
        )?;
        let id = found.map(|one| one.id).ok_or_else(|| {
            amenbo_core::Error::not_found(format!("way out {exit_id} hands on no output '{name}'"))
        })?;
        store.automation_port_update(id, None, None, None, place_at, ext, room_path, rewrites)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **The file of the clean room an output of way out `exit_id` rewrites**, from the name of an input of
/// the step (`input`) or of a file the step is handed (`file`) — the input where both are given.
fn rewrite_named(
    store: &amenbo_core::Store,
    exit_id: i64,
    input: Option<&str>,
    file: Option<&str>,
) -> Result<AutomationRewrite, CmdError> {
    let conn = store.read_model().conn();
    let exit = read::automation_exit(conn, exit_id)?
        .ok_or_else(|| amenbo_core::Error::not_found(format!("way out {exit_id} not found")))?;
    if exit.owner_kind != AutomationOwner::Step {
        return Err(amenbo_core::Error::invalid(
            "only a file output of a step's way out rewrites a file inside the clean room.",
        )
        .into());
    }
    let step = exit.owner_id;
    if let Some(name) = input {
        let port = read::automation_port_by_name(
            conn,
            AutomationPortOwner::Step,
            step,
            AutomationPortDirection::In,
            name,
        )?
        .ok_or_else(|| amenbo_core::Error::not_found(format!("step {step} has no input named '{name}'")))?;
        return Ok(AutomationRewrite::Input(port.id));
    }
    let name = file.unwrap_or_default();
    let found = read::automation_step_files_of(conn, step)?
        .into_iter()
        .find(|f| f.name == name)
        .ok_or_else(|| amenbo_core::Error::not_found(format!("step {step} has no file to read named '{name}'")))?;
    Ok(AutomationRewrite::File(found.id))
}

/// A value written, or taken away by its clear — the clear beats a value beside it.
fn written_or_cleared(value: Option<&str>, clear: Option<bool>) -> Option<Option<&str>> {
    match (clear, value) {
        (Some(true), _) => Some(None),
        (_, Some(value)) => Some(Some(value)),
        _ => None,
    }
}

/// **Hand a clean room step an MCP server** ([`amenbo_core::ops::automation::step_mcp_add`]). Core
/// refuses it on a step that is not in a clean room, a name the step already hands, and `amenbo`.
#[tauri::command]
pub fn automation_step_mcp_add(
    step_id: i64,
    name: String,
    command: String,
    args: Vec<String>,
    tools: Vec<String>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_mcp_add(step_id, &name, &command, &args, &tools)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Change an MCP server a step is handed.** Only what is `Some` is written, and `args` and `tools`
/// are written whole.
#[tauri::command]
pub fn automation_step_mcp_edit(
    id: i64,
    name: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
    tools: Option<Vec<String>>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_mcp_update(
            id,
            name.as_deref(),
            command.as_deref(),
            args.as_deref(),
            tools.as_deref(),
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Stop handing a step an MCP server.**
#[tauri::command]
pub fn automation_step_mcp_remove(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_step_mcp_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

// ───────────────────────── the two pictures ─────────────────────────
//
// **One set of doors, two pictures** (`AMB-D-949`): the boxes on an automation are placements, the
// boxes inside an action are steps, and a line is the same row on either
// (`amenbo_core::model::AutomationPictureOwner`). So each door below takes `picture` and the ids of
// that picture's boxes.

/// Which picture a line is drawn on, as the screens spell it. Refused here rather than guessed, for
/// [`declarer`]'s reason.
fn picture_owner(word: &str) -> Result<AutomationPictureOwner, CmdError> {
    AutomationPictureOwner::parse(word).ok_or_else(|| {
        amenbo_core::Error::invalid(format!(
            "'{word}' is neither of the two pictures a line is drawn on (automation, action)"
        ))
        .into()
    })
}

/// **Say what fills one of a box's inputs**, by naming the way out and the output it comes from.
///
/// Drawing the same wire twice answers the one already drawn rather than writing a second row
/// ([`amenbo_core::ops::automation::wire_add`]), so the screen's control can send what the reader
/// picked without first working out whether anything was there.
#[tauri::command]
pub fn automation_wire_set(
    picture: String,
    from_id: i64,
    from_exit_name: Option<String>,
    from_port_name: String,
    to_id: i64,
    to_port_name: String,
) -> Result<WriteAck, CmdError> {
    let picture = picture_owner(&picture)?;
    with_store_mut(|store| {
        store.automation_wire_add(
            picture,
            from_id,
            from_exit_name.as_deref(),
            &from_port_name,
            to_id,
            &to_port_name,
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// **Take a wire away**, leaving the input it fed with nothing reaching it.
#[tauri::command]
pub fn automation_wire_clear(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.automation_wire_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["automations", "automationActions"]))
}

/// One automation's whole definition, or nothing where that id names none.
#[tauri::command]
pub fn automation_detail(id: i64) -> Result<Option<AutomationDetailDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_detail");
    let store = open_store_read()?;
    let Some(view) = automation_view::detail(store.read_model().conn(), id)? else { return Ok(None) };
    let held_by =
        run_cards(&store, automation_view::run_ids_holding_automation(store.read_model().conn(), id)?)?;
    // Asked the way the save asks it (`amenbo_core::ops::automation::save`): without the agents and
    // models of this machine, which are the launch's to judge and not the definition's, and with
    // Amenbo's own default agent, which a step nobody chose for falls back to.
    let default_agent = store.automation_default_agent(id)?;
    let conn = store.read_model().conn();
    let save_blocks =
        automation_run::check(conn, id, None, automation_run::nothing_asked(), default_agent.as_deref())?;
    // Read off the draft, as `view` is.
    let mut who = Who {
        carriers: automation_run::carriers(conn, id, ReadsFrom::Draft, default_agent.as_deref())?,
        rounds: automation_run::rounds_by_placement(conn, id, ReadsFrom::Draft)?,
        passes: automation_run::passes_by_role(conn, id, ReadsFrom::Draft)?,
        passed_titles: BTreeMap::new(),
    };
    for task in who.passes.iter().filter_map(|pass| pass.last_task_id) {
        if let Some(title) = read::task_title(conn, task)? {
            who.passed_titles.insert(task, title);
        }
    }
    Ok(Some(detail_dto(view, held_by, &save_blocks, who, default_agent)))
}

/// Whether this automation could be started, and what is in the way — core's launch check, named for
/// a screen ([`amenbo_core::ops::automation_run::check_launch`]). One nobody has saved is not, and says
/// so first: a run stands on a saved version.
///
/// `agents` is what this machine can start ([`crate::wake::wake_choices`]). `null` is "the face could
/// not ask", and then no step is judged on its agent: a reason drawn off an answer nobody got would
/// tell a reader to install what they already have.
///
/// **The models are not passed in — they are read here**, off what each provider has already been asked
/// ([`crate::agent_models::offered_here`]). It is the same silence that `agents` takes and for the same
/// reason: an agent nobody has asked leaves its steps' models unjudged, rather than judged and failed.
/// The face has no part in it because the answers are kept on this side, and putting the question would
/// mean a login shell and a provider starting up behind every draw of a build screen.
///
/// **The workspace is not asked about here.** A closed one refuses the launch rather than the
/// definition, and it stops being true the moment a window opens — so it belongs to the press
/// ([`amenbo_core::ops::automation_run::launch`]) and not to the list a build screen draws.
#[tauri::command]
pub fn automation_launch_check(
    id: i64,
    agents: Option<Vec<String>>,
) -> Result<AutomationLaunchCheckDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launch_check");
    let store = open_store_read()?;
    let default_agent = store.automation_default_agent(id)?;
    let unmet = automation_run::check_launch(
        store.read_model().conn(),
        id,
        agents.as_deref(),
        &crate::agent_models::offered_here(),
        default_agent.as_deref(),
    )?;
    Ok(AutomationLaunchCheckDto {
        ready: unmet.is_empty(),
        blocks: unmet.iter().map(block_dto).collect(),
    })
}

/// One of core's reasons, in the shape a refusal's own parts travel in: the code naming the sentence,
/// the values it is built from, and core's English underneath ([`crate::dto::AutomationLaunchBlockDto`]
/// says why the two are one shape). The words are the front end's.
fn block_dto(unmet: &Unmet) -> AutomationLaunchBlockDto {
    // Built from the very message the refusal would carry, rather than from a second reading of the
    // reason: the code, the values and the English are one answer, and asking `Unmet` twice is how the
    // two came apart before.
    let msg = unmet.msg();
    AutomationLaunchBlockDto {
        code: msg.code().map_or_else(String::new, |code| code.as_str().to_string()),
        message_en: msg.en().to_string(),
        fields: msg.fields().iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(),
    }
}

/// **What a launch of this automation asks for** — nothing (`AMB-D-1123`). Work is handed to an
/// automation as a task with a role, filed before a run rather than read by its entry at launch, so the
/// dialog every press opens asks for nothing; a task to hand over is filed as any other is.
#[tauri::command]
pub fn automation_launch_asks(id: i64) -> Result<AutomationLaunchAsksDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launch_asks");
    let store = open_store_read()?;
    read::automation(store.read_model().conn(), id)?
        .ok_or_else(|| amenbo_core::Error::not_found(format!("automation '{id}' not found")))?;
    Ok(AutomationLaunchAsksDto { reads: "nothing".to_string(), axes: Vec::new() })
}

/// **Start a run of this automation** — the press behind the build screen's "start".
///
/// What the store cannot answer is handed in, each from the side that holds it
/// ([`amenbo_core::ops::automation_run::Launcher`]). `agents` is what this machine can start, asked
/// by the face for the empty frame and passed on here rather than probed again; `null` is "nobody
/// asked", and then no step is judged on its agent (`AMB-D-792`). `workspace_open` is the screen's
/// to answer: the workspace is a face of this window in one shape of the app and a window of its own
/// in the other (`AMB-D-753`), and which of those is standing is not a thing the store or this door
/// can see. It is always answered from here, never left unsaid: core takes `None` from a caller that
/// cannot see a window at all, and a press made on a screen is not one of those.
///
/// **A refusal comes back as a refusal.** Core raises the archived automation, the launch check and
/// the closed workspace in that order, each with a sentence the screen can put in front of a person
/// ([`amenbo_core::ops::automation_run::launch`]) — so nothing is judged twice here.
///
/// **The run is opened by the watch, not here.** What opens a step is the one thread looking at what
/// is running (`AMB-D-945`), so no entrance into a run carries its own copy of "and then open the
/// next one". This press only nudges that thread ([`crate::automation_watch::wake`]), so the pane is
/// stood at once rather than at the end of its wait.
///
/// **One press runs side by side.** The run is started in a launch — the one standing for the
/// automation, or a new one — and the watch starts more in it up to the automation's roles' headcount
/// (`amenbo_core::ops::automation_run::seats`) while there are tasks to take
/// (`amenbo_core::ops::automation_run::top_up`). The answer names that launch.
///
/// **The press hands the run nothing.** Work reaches an automation as a task filed with one of its
/// roles, its files attached to that task (`AMB-D-1123`).
#[tauri::command]
pub fn automation_launch(
    id: i64,
    agents: Option<Vec<String>>,
    workspace_open: bool,
) -> Result<AutomationRunStartedDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launch");
    // The models are read here, as the check reads them (`automation_launch_check`): the press is
    // inside the process that keeps the answers, so a step naming a model its agent does not have is
    // refused at the press rather than met inside the pane the run just opened.
    let offered = crate::agent_models::offered_here();
    let by = automation_run::Launcher {
        default_agent: None,
        startable: agents.as_deref(),
        models: &offered,
        workspace_open: Some(workspace_open),
        by: Some(ActorKind::Human),
    };
    let started = with_store_mut(|store| {
        let started = store.automation_launch(id, &by)?;
        // A start that made no run still opened the launch the run started once a task turns up joins.
        let launch = match &started {
            automation_run::Started::Run(run) => run.launch_id,
            automation_run::Started::Waits(_) => {
                read::automation_launch_standing(store.read_model().conn(), id)?.map(|launch| launch.id)
            }
        };
        Ok((started, launch))
    })?;
    let (started, launch) = started;
    crate::automation_watch::wake();
    Ok(AutomationRunStartedDto {
        run: match started {
            automation_run::Started::Run(run) => Some(run.id),
            automation_run::Started::Waits(_) => None,
        },
        launch,
    })
}

/// **Walk this automation through as a test run** — the build screen's "test run"
/// ([`amenbo_core::ops::automation_rehearse`]). The launch's own check refuses it where it would refuse
/// a launch, and every step is opened on the road a run takes, with no agent started, no built-in
/// carried out and nothing kept.
///
/// **It is handed a title, notes and a classification**, filed as a task under the first role before
/// the walk. Nothing is kept, so there is no task for a file to go onto; no pane is opened, so whether
/// the workspace stands is nobody's concern. `agents` and the models are asked as the launch asks them,
/// so a step the press would be refused over is one the test run stops at.
#[tauri::command]
pub fn automation_test_run(
    id: i64,
    agents: Option<Vec<String>>,
    title: Option<String>,
    notes: Option<String>,
    classification: Option<Vec<(String, String)>>,
) -> Result<AutomationTestRunDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_test_run");
    let offered = crate::agent_models::offered_here();
    let by = automation_run::Launcher {
        default_agent: None,
        startable: agents.as_deref(),
        models: &offered,
        workspace_open: None,
        by: Some(ActorKind::Human),
    };
    let handed = automation_run::HandedAtLaunch {
        title,
        notes,
        classification: classification.unwrap_or_default(),
        ..Default::default()
    };
    let walked = with_store_mut(|store| Ok(store.automation_rehearse(id, &by, &handed)?))?;
    Ok(AutomationTestRunDto {
        steps: walked
            .steps
            .into_iter()
            .map(|step| AutomationTestStepDto {
                placement: step.placement_id,
                name: step.name,
                builtin: step.builtin,
                agent: step.agent,
                model: step.model,
                prompt: step.prompt,
                folder: step.folder,
                exit: step.exit,
            })
            .collect(),
        status: walked.status.as_str(),
        stopped_reason: walked.stopped_reason.map(|one| one.as_str()),
        missing: walked.missing,
        no_agent: walked.no_agent,
        cut: walked.cut.map(|cut| match cut {
            Cut::Looped => "looped",
            Cut::TooLong => "too_long",
        }),
    })
}

/// **What is under way right now**, across every project — the rows of the "running" tab.
///
/// It crosses projects because a terminal does — what a run holds is a terminal on this machine, and
/// this machine is not divided up per project. What is going comes first, then every failure nobody
/// has acknowledged ([`read::automation_runs_live`]). What is over and needs nobody is the "history"
/// tab's ([`automation_history_page`], `AMB-D-955`).
#[tauri::command]
pub fn automation_running_page() -> Result<Vec<AutomationRunCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_running_page");
    let store = open_store_read()?;
    let mut out = Vec::new();
    for run in read::automation_runs_live(store.read_model().conn())? {
        out.push(run_card(&store, run)?);
    }
    Ok(out)
}

/// **How many runs a page of the "history" tab holds.**
const HISTORY_PAGE: usize = 20;

/// **One page of the "history" tab** — completed, canceled, and acknowledged failures, newest first,
/// across every project (`AMB-D-955`).
///
/// A page at a time because the history only grows: the screen holds one page of it and no more.
/// `only` narrows it to one ending (`"completed"`, `"failed"`, `"canceled"`) and absent is all three;
/// `project_id` narrows it to one project's runs — the tab opened from that project — and absent is
/// every project's, the sidebar's (`AMB-D-954`); `page` counts from 0.
#[tauri::command]
pub fn automation_history_page(
    only: Option<String>,
    project_id: Option<i64>,
    page: usize,
) -> Result<AutomationRunHistoryDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_history_page");
    let only = match only.as_deref() {
        None => None,
        Some("completed") => Some(read::RunOutcome::Completed),
        Some("failed") => Some(read::RunOutcome::Failed),
        Some("canceled") => Some(read::RunOutcome::Canceled),
        // Uncoded: the screen offers the three and nothing else, so another word is a caller's
        // mistake rather than something a reader is shown.
        Some(other) => {
            return Err(CmdError::from(amenbo_core::error::Error::invalid(format!(
                "'{other}' is not an ending the history is narrowed to"
            ))))
        }
    };
    let store = open_store_read()?;
    let found = read::automation_runs_history(
        store.read_model().conn(),
        project_id,
        only,
        page * HISTORY_PAGE,
        HISTORY_PAGE,
    )?;
    let mut runs = Vec::with_capacity(found.runs.len());
    for run in found.runs {
        runs.push(history_card(&store, run)?);
    }
    let by_ending = AutomationRunEndingsDto {
        completed: found.by_ending.completed,
        failed: found.by_ending.failed,
        canceled: found.by_ending.canceled,
    };
    Ok(AutomationRunHistoryDto { runs, total: found.total, page_size: HISTORY_PAGE, by_ending })
}

/// **Say a failed run has been seen** ([`amenbo_core::ops::automation_stop::acknowledge`]) — pressed on
/// its row of the "running" tab, which it then leaves for the "history" tab (`AMB-D-955`).
///
/// Acks [`RUNS_MOVED`], for the reason [`automation_run_stop`] gives.
#[tauri::command]
pub fn automation_run_acknowledge(run_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_acknowledge(run_id, ActorKind::Human)?;
    crate::delivery::drive(&store);
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **The action a spot on the picture stands on**, named — the half a step's own name stopped saying
/// when a launch began opening a placement into a column of steps (`AMB-D-949`).
///
/// It is walked from the live picture rather than read off the version the run points at, the same way
/// the row reads the automation's name: what a reader is being told is which spot of the automation in
/// front of them this is, and a name the picture no longer holds would point at nothing. `None` where
/// the spot or its action has gone, and then what is drawn is the step alone.
fn placed_action_name(
    store: &amenbo_core::Store,
    placement_id: Option<i64>,
) -> Result<Option<String>, CmdError> {
    let Some(placement_id) = placement_id else { return Ok(None) };
    let conn = store.read_model().conn();
    let Some(placement) = read::automation_placement(conn, placement_id)? else { return Ok(None) };
    Ok(read::automation_action(conn, placement.action_id)?.map(|one| one.name))
}

/// The rows of the runs named, in the order named — a run gone from under an id is left out.
fn run_cards(store: &amenbo_core::Store, ids: Vec<i64>) -> Result<Vec<AutomationRunCardDto>, CmdError> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(run) = read::automation_run(store.read_model().conn(), id)? {
            out.push(run_card(store, run)?);
        }
    }
    Ok(out)
}

/// One run as the tab draws it: what it is, how far in, and what it is on.
fn run_card(
    store: &amenbo_core::Store,
    run: amenbo_core::model::AutomationRun,
) -> Result<AutomationRunCardDto, CmdError> {
    let conn = store.read_model().conn();
    let steps = read::automation_run_steps_of(conn, run.id)?;
    // The step it is on, or the last one it ran — read off the saved version that step ran on, which is
    // what says what was asked rather than what the automation says now.
    let last_def = match steps.last() {
        Some(last) => automation_run::def_of(conn, last)?,
        None => None,
    };
    let action_name = placed_action_name(store, steps.last().and_then(|last| last.placement_id))?;
    let exit_name = last_def.as_ref().and_then(|def| left_by(def, steps.last()?.exit_id));
    let builtin = last_def.as_ref().and_then(|def| def.builtin.clone());
    // Who carries the step out, as its version says — what the seat's row badges it with.
    let step_by = last_def.as_ref().map(|def| match (&def.script, &def.builtin) {
        (Some(_), _) => "script",
        (None, Some(_)) => "builtin",
        (None, None) => "ai",
    });
    let clean_room = last_def.as_ref().is_some_and(|def| def.clean_room);
    // The spot is named by the step itself, so it is said even where its version cannot be read now.
    let placement = steps.last().and_then(|last| last.placement_id);
    // Whether the step under way may wait for a person: read only of a step still open on a run still
    // going, for a step that has left or a run that has stopped waits for nobody.
    let interactive = amenbo_core::ops::automation_run::waits_for_person(&run, steps.last(), last_def.as_ref());
    let step_name = last_def.map(|def| def.name);
    // The stretch it is in now. A run walks one per task, and a run between tasks is on none.
    let stretch = read::automation_run_task_last(conn, run.id)?;
    // The steps that owed the task their report and could not leave it, the task being closed.
    let mut report_withheld = Vec::new();
    for step in steps.iter().filter(|one| one.report_withheld) {
        if let Some(def) = automation_run::def_of(conn, step)? {
            report_withheld.push(def.name);
        }
    }
    Ok(AutomationRunCardDto {
        run: run.id,
        project: run.project_id,
        project_name: read::project(conn, run.project_id)?.map(|p| p.name).unwrap_or_default(),
        automation: run.automation_id,
        launch: run.launch_id,
        automation_name: read::automation(conn, run.automation_id)?
            .map(|one| one.name)
            .unwrap_or_default(),
        status: run.status.as_str(),
        started_at: run.started_at.map(|at| at.to_rfc3339_z()),
        ended_at: run.ended_at.map(|at| at.to_rfc3339_z()),
        pause_requested: run.pause_requested,
        pause_before_next_task: run.pause_before_next_task,
        pausable_before_next_task: amenbo_core::ops::automation_stop::pauses_before_next_task(&run),
        waiting: run.status == amenbo_core::model::AutomationRunStatus::Running
            && amenbo_core::ops::automation_run::is_waiting(conn, run.id)?,
        waits_for_room: run.status == amenbo_core::model::AutomationRunStatus::Running
            && amenbo_core::ops::automation_run::waits_for_room(conn, run.id)?.is_some(),
        stopped_reason: run.stopped_reason.map(|one| one.as_str()),
        // The version it goes on from: the one it points at, which a run back at its entry has moved to
        // the newest saved one before its first step is opened (`take_up_newer`). The step it is on
        // may still be on the one before, and is named from that (`automation_run::def_of`).
        version: run.automation_version,
        step_name,
        interactive,
        step_by,
        clean_room,
        builtin,
        action_name,
        placement,
        steps_done: steps.len(),
        exit_name,
        task: worked_task(store, stretch.as_ref().map(|one| one.id))?,
        role: stretch.as_ref().and_then(|one| one.role_id),
        role_started_at: stretch.as_ref().and_then(|one| one.started_at).map(|at| at.to_rfc3339_z()),
        incident: incident_of(store, stretch.as_ref())?,
        passes: passes_of(store, run.id, stretch.as_ref().map(|one| one.id))?,
        report_withheld,
        acknowledged: run.acknowledged_at.is_some(),
        acknowledged_by: run.acknowledged_by_kind.map(|by| by.as_str()),
        output_tail: None,
        exit_code: None,
    })
}

/// **One ended run as the "history" tab draws it** — read off the run's row and its rounds' rows
/// alone: what it is, which saved version it ended on, how it ended, who saw it fail, and the task it
/// was on.
///
/// It reads no step, and assembles no step of that version. What a run did step by step is let go of
/// from the store once it has ended, and lives on in its log (`automation run-show`); a card that read
/// the steps would name them for a run that ended lately and say nothing for one that ended before, so
/// the history says neither. The step, the action, how far in, and the steps that kept their report
/// off a closed task are left empty here, and stay on the "running" tab's card ([`run_card`]).
fn history_card(
    store: &amenbo_core::Store,
    run: amenbo_core::model::AutomationRun,
) -> Result<AutomationRunCardDto, CmdError> {
    let conn = store.read_model().conn();
    let stretch = read::automation_run_task_last(conn, run.id)?;
    Ok(AutomationRunCardDto {
        run: run.id,
        project: run.project_id,
        project_name: read::project(conn, run.project_id)?.map(|p| p.name).unwrap_or_default(),
        automation: run.automation_id,
        launch: run.launch_id,
        automation_name: read::automation(conn, run.automation_id)?
            .map(|one| one.name)
            .unwrap_or_default(),
        status: run.status.as_str(),
        started_at: run.started_at.map(|at| at.to_rfc3339_z()),
        ended_at: run.ended_at.map(|at| at.to_rfc3339_z()),
        pause_requested: run.pause_requested,
        pause_before_next_task: run.pause_before_next_task,
        pausable_before_next_task: amenbo_core::ops::automation_stop::pauses_before_next_task(&run),
        // Read only of a run still going, which no run in the history is.
        waiting: false,
        waits_for_room: false,
        stopped_reason: run.stopped_reason.map(|one| one.as_str()),
        version: run.automation_version,
        step_name: None,
        interactive: false,
        step_by: None,
        clean_room: false,
        builtin: None,
        action_name: None,
        placement: None,
        steps_done: 0,
        exit_name: None,
        task: worked_task(store, stretch.as_ref().map(|one| one.id))?,
        role: stretch.as_ref().and_then(|one| one.role_id),
        role_started_at: stretch.as_ref().and_then(|one| one.started_at).map(|at| at.to_rfc3339_z()),
        incident: incident_of(store, stretch.as_ref())?,
        passes: passes_of(store, run.id, stretch.as_ref().map(|one| one.id))?,
        report_withheld: Vec::new(),
        acknowledged: run.acknowledged_at.is_some(),
        acknowledged_by: run.acknowledged_by_kind.map(|by| by.as_str()),
        output_tail: None,
        exit_code: None,
    })
}

/// **The way out one execution left through**, by the name the step it ran declared it under, in the
/// version it ran on. `None` while it has not left, and where that step holds no way out of that id.
///
/// Read off that version rather than the live step, for the reason the step's own name is: what a reader
/// is told is the way out as it stood when the run took it, and a way out renamed or taken off since
/// is still the one it left by.
fn left_by(def: &amenbo_core::model::AutomationRunDef, exit_id: Option<i64>) -> Option<String> {
    let exit_id = exit_id?;
    let exits: Vec<amenbo_core::model::RunDefExit> = serde_json::from_str(&def.exits).ok()?;
    exits.into_iter().find(|one| one.id == exit_id).map(|one| one.name)
}

/// **The runs a workspace's panes are drawing**, by id — what the row over each pane says the run's
/// state with (`app/src/talk/nameplate.ts`).
///
/// It is read by id rather than off the "running" tab's list, because a pane outlives the run it
/// draws: a run that has completed or been canceled leaves that list, and its pane is still up saying
/// how it ended. A run gone from under an id is left out.
#[tauri::command]
pub fn automation_run_cards(run_ids: Vec<i64>) -> Result<Vec<AutomationRunCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_run_cards");
    let store = open_store_read()?;
    let mut cards = run_cards(&store, run_ids)?;
    for card in &mut cards {
        (card.output_tail, card.exit_code) = last_tail(&store, card.run)?;
    }
    Ok(cards)
}

/// **The run whose failed round the task `task_id` was filed as**
/// ([`read::automation_run_task_of_incident`]) — what the task's pane opens the round's terminal by.
/// `None` for a task no failed round was filed as, and where the run is gone.
///
/// Read whatever the run stands at, an acknowledged failure on the "history" tab included
/// (`AMB-D-955`): the task is the way back to the round that fell for as long as it stands.
#[tauri::command]
pub fn automation_run_of_incident(task_id: i64) -> Result<Option<AutomationRunCardDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_run_of_incident");
    let store = open_store_read()?;
    let Some(round) = read::automation_run_task_of_incident(store.read_model().conn(), task_id)? else {
        return Ok(None);
    };
    Ok(run_cards(&store, vec![round.run_id])?.into_iter().next())
}

/// **The failed rounds' tasks waiting in one launch for the role each was filed to**, in the order they
/// were filed ([`automation_run::incidents_waiting_in_launch`]) — what the run's pane draws a role
/// that an incident has reached by, whether or not a round of that role is under way. A task deleted
/// on the way is left out.
#[tauri::command]
pub fn automation_launch_incidents(launch_id: i64) -> Result<Vec<AutomationLaunchIncidentDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launch_incidents");
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let mut out = Vec::new();
    for incident in automation_run::incidents_waiting_in_launch(conn, launch_id)? {
        let Some(title) = read::task_title(conn, incident.task_id)? else { continue };
        out.push(AutomationLaunchIncidentDto {
            task: incident.task_id,
            task_ref: amenbo_core::idref::task(incident.task_id),
            title,
            role: incident.role_id,
            from_role: incident.from_role_id,
            run: incident.run_id,
            run_task: incident.run_task_id,
            filed_at: incident.filed_at.map(|at| at.to_rfc3339_z()),
        });
    }
    Ok(out)
}

/// **One launch as its pane draws it, read at once** ([`automation_run::launch_state`]) — where the launch
/// stands, and for every role, in the order they are defined in, its headcount beside the definition's,
/// how many are under way and still to go, whether it is held, the runs in its seats, its tasks
/// waiting to be taken with the first three of them, what keeps them from being taken where none
/// is (`AMB-D-999`), whether it waits for the run limit, and what needs a person's hand now — the tasks
/// stopped by a failure and the runs waiting for a person — beside the run limit for the launch and its
/// definition, and how many runs are under way (`AMB-D-1145`). The pane draws one launch from this one
/// read, and
/// reads it again when the store changes.
#[tauri::command]
pub fn automation_launch_state(launch_id: i64) -> Result<AutomationLaunchStateDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launch_state");
    let store = open_store_read()?;
    let state = store.automation_launch_state(launch_id)?;
    let mut roles = Vec::with_capacity(state.roles.len());
    for role in state.roles {
        let counted = role.headcount;
        roles.push(AutomationLaunchRoleStateDto {
            role: counted.role_id,
            name: role.name,
            icon: role.icon,
            defined: counted.defined,
            headcount: counted.headcount,
            under_way: counted.under_way.len(),
            to_let_go: counted.to_let_go,
            held: counted.held,
            runs: run_cards(&store, counted.under_way)?,
            waiting: role.waiting,
            first_waiting: role
                .first_waiting
                .into_iter()
                .map(|work| match work {
                    WaitingWork::Task { task_id, title, from_role_id } => AutomationWaitingTaskDto {
                        task: Some(task_id),
                        task_ref: Some(amenbo_core::idref::task(task_id)),
                        pending_start: None,
                        trigger: None,
                        title,
                        from_role: from_role_id,
                    },
                    WaitingWork::PendingStart { pending_start_id, trigger_name, title } => AutomationWaitingTaskDto {
                        task: None,
                        task_ref: None,
                        pending_start: Some(pending_start_id),
                        trigger: Some(trigger_name),
                        title: title.unwrap_or_default(),
                        from_role: None,
                    },
                })
                .collect(),
            held_back: role.held_back.map(|held| held_back_dto(state.launch.project_id, held)),
            awaits_person: role.awaits_person.map(|awaits| AutomationAwaitsPersonDto { tasks: awaits.tasks }),
            at_run_limit: role.at_run_limit,
            priority: role.priority,
        });
    }
    Ok(AutomationLaunchStateDto {
        launch: state.launch.id,
        project: state.launch.project_id,
        automation: state.launch.automation_id,
        automation_name: state.automation_name,
        version: state.version,
        status: state.launch.status.as_str(),
        max_headcount: amenbo_core::model::MAX_ROLE_HEADCOUNT,
        run_limit: state.limit.limit,
        defined_run_limit: state.limit.defined,
        max_run_limit: amenbo_core::model::MAX_RUN_LIMIT,
        prioritized: state.ranking.launch.on,
        defined_prioritized: state.ranking.defined.on,
        defined_priority_order: state.ranking.defined.order,
        under_way: state.under_way,
        roles,
        attention: state.attention.into_iter().map(attention_dto).collect(),
    })
}

/// **The launches that have not ended** — running or paused — across every project, oldest first
/// ([`amenbo_core::store_engine::read::automation_launches_not_ended`]). Each stands a pane in the
/// workspace, a launch waiting for a task with no run among them, and the app coming up stands them
/// again (`AMB-D-1154`).
#[tauri::command]
pub fn automation_launches_live() -> Result<Vec<AutomationLiveLaunchDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_launches_live");
    let store = open_store_read()?;
    Ok(store
        .automation_launches_not_ended()?
        .into_iter()
        .map(|launch| AutomationLiveLaunchDto { launch: launch.id, project: launch.project_id })
        .collect())
}

/// **One line of what needs a person's hand in a launch**, as its pane draws it.
fn attention_dto(line: automation_run::LaunchAttention) -> AutomationLaunchAttentionDto {
    AutomationLaunchAttentionDto {
        kind: match line.kind {
            automation_run::AttentionKind::Stopped => "stopped",
            automation_run::AttentionKind::AwaitsPerson => "awaits_person",
        },
        task: line.task_id,
        task_ref: line.task_id.map(amenbo_core::idref::task),
        title: line.title,
        role: line.role_id,
        run: line.run_id,
        run_task: line.run_task_id,
        incident: line.incident_task_id,
        incident_ref: line.incident_task_id.map(amenbo_core::idref::task),
        step_name: line.step_name,
        since: line.since.map(|at| at.to_rfc3339_z()),
    }
}

/// **What a run's last step left to be read** — what a script printed, once its program has ended
/// (`AMB-D-1016`), or the screen an agent's step had as it failed its run
/// ([`amenbo_core::ops::automation_stop::keep_failed_screen`]). An empty one is every other step — a
/// script still running among them, and a step failed as a crash on the way back up (`AMB-D-961`).
///
/// Beside it, what the agent's program exited with, where that was kept with its screen.
fn last_tail(store: &amenbo_core::Store, run_id: i64) -> Result<(Option<String>, Option<i64>), CmdError> {
    let steps = read::automation_run_steps_of(store.read_model().conn(), run_id)?;
    Ok(steps
        .into_iter()
        .last()
        .filter(|last| !last.output_tail.is_empty())
        .map_or((None, None), |last| (Some(last.output_tail), last.exit_code)))
}

/// **What is keeping a run waiting** (`AMB-D-999`) — the tasks the built-in it waits on could take but
/// for what stops them, counted by that. `None` for a run that is not waiting on a built-in.
///
/// Asked by the pane as the wait begins and again when the store changes; the watch never asks it,
/// since every task its filter matches is read.
#[tauri::command]
pub fn automation_run_held_back(run_id: i64) -> Result<Option<AutomationHeldBackDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_run_held_back");
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let Some(held) = automation_run::held_back(conn, run_id)? else {
        return Ok(None);
    };
    let Some(run) = read::automation_run(conn, run_id)? else {
        return Ok(None);
    };
    Ok(Some(held_back_dto(run.project_id, held)))
}

/// **What is keeping tasks waiting, as the GUI reads it** ([`automation_builtin::HeldBack`]) — for a run
/// ([`automation_run_held_back`]) and for each role of a launch ([`automation_launch_state`]) alike.
fn held_back_dto(project: i64, held: automation_builtin::HeldBack) -> AutomationHeldBackDto {
    let record = |r: automation_builtin::HeldByRecord| AutomationHeldByRecordDto {
        id: r.id,
        title: r.title,
        count: r.count,
    };
    AutomationHeldBackDto {
        project,
        tasks: held.tasks,
        values: held
            .values
            .into_iter()
            .map(|v| AutomationHeldByValueDto {
                dimension_id: v.dimension_id,
                axis: v.axis,
                value: v.value,
                count: v.count,
            })
            .collect(),
        blockers: held.blockers.into_iter().map(record).collect(),
        decisions: held.decisions.into_iter().map(record).collect(),
        not_started: held.not_started,
        first_start: held.first_start.map(ScheduleDto::from),
        drafts: held.drafts,
    }
}

/// The event the workspace hears when a step of a run is ready to be drawn.
///
/// It travels as an event rather than as an answer because of where the two ends are: the press that
/// starts a run is on the ledger, and the pane it opens is in the workspace — which is the same
/// window in one shape of the app and the other window in the other (`AMB-D-753`). An answer handed
/// back to the presser would reach a screen that has no pane to stand it in.
const STEP_EVENT: &str = "automation-step";

/// **Open one step of a run**: write the execution down, build the text its terminal is started on,
/// and tell the workspace to stand a terminal on it.
///
/// `at` names which step, and **`None` is the first one** — the step the round of the run's role starts
/// at, on the version the run points at ([`amenbo_core::ops::automation_run::entry_def`]). That is the whole of what a launch knows to
/// ask for; which step comes after which is read from the way out the one before it took, and is the
/// job of the op that receives a report (`AMB-T-5246`).
///
/// The answer and the event carry the same thing. The event is what the workspace acts on, and the
/// answer is for the caller to know what happened — a run stopped for a missing input opens no
/// terminal, and the press that started it is owed that sentence.
#[tauri::command]
pub fn automation_step_open(
    app: tauri::AppHandle,
    run_id: i64,
    at: Option<amenbo_core::model::RunDefKey>,
) -> Result<AutomationStepOpenDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("automation_step_open");
    let mut store = crate::commands::open_store()?;
    let at = match at {
        Some(at) => at,
        // Uncoded on purpose. An automation where a run has nowhere to start is refused at the launch
        // check (`amenbo_core::ops::automation_run::Unmet::RoleStartsNowhere`), so the only way to
        // reach this is where it starts being taken off while a run of it is under way — which no
        // screen puts in front of anybody, and a code is split off a family where one does.
        None => {
            automation_run::entry_def(store.read_model().conn(), run_id)?
                .ok_or_else(|| {
                    CmdError::from(amenbo_core::error::Error::invalid(format!(
                        "run '{run_id}' has no step to start at — its automation lost its entry"
                    )))
                })?
                .key()
        }
    };
    let opened = open_one(&app, &mut store, run_id, at);
    if opened.is_ok() {
        crate::delivery::drive(&store);
    }
    opened
}

/// **Pause a run** — it settles at the end of the action under way
/// ([`amenbo_core::ops::automation_stop::pause`]). Pressed on a row of the "running" tab.
///
/// Acks [`RUNS_MOVED`], for the reason [`automation_run_stop`] gives.
#[tauri::command]
pub fn automation_run_pause(run_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_pause(run_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Pause a run before it takes its next task**
/// ([`amenbo_core::ops::automation_stop::pause_run_before_next_task`], `AMB-D-1019`). Acks
/// [`RUNS_MOVED`], as [`automation_run_pause`] does.
#[tauri::command]
pub fn automation_pause_before_next_task(run_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_pause_run_before_next_task(run_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Pick a paused run up again** ([`amenbo_core::ops::automation_stop::resume`]).
///
/// **The step it picks up at is not opened here** (`AMB-D-945`). `resume` writes `running` and the
/// run then looks exactly like every other run standing between two steps — which the watch reads off
/// what the run has already done ([`amenbo_core::ops::automation_run::next_def`]), the same answer
/// `resume` worked out to decide whether it could go on at all. Opening it here would be that answer
/// arrived at twice.
///
/// The agents and the models are asked here as a launch asks them ([`automation_launch`]): a run
/// paused before its next task moves to the newest saved version and is checked as a launch is.
#[tauri::command]
pub fn automation_run_resume(run_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    let startable = amenbo_core::wake::startable_ids(&store.config);
    let offered = crate::agent_models::offered_here();
    store.automation_resume(run_id, startable.as_deref(), &offered)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **The step each run last opened**, as it was told to the window — kept for a workspace that was
/// not there to hear it.
///
/// The event reaches only a face that is up. The workspace is put up the first time it is asked for
/// (`app/src/shell/AppShell.tsx`), and a run started from the command line before then opened its
/// step with nobody listening: the terminal runs (`crate::pty::open_step`), and without this the
/// run's pane would never stand. A face coming up reads these ([`automation_steps_standing`]).
#[derive(Default)]
pub struct StepsStanding(Mutex<HashMap<i64, AutomationStepOpenDto>>);

/// **The steps whose terminal is still running**, one per run — what a workspace coming up stands
/// the runs' panes on. A step whose terminal has ended is left out: there is nothing for a pane to
/// take up, and the run's next step, if it has one, arrives by the event like any other. A built-in
/// Amenbo is still carrying out is kept, for the card its pane stands on ([`tell`]).
///
/// **Only for a run that is running or paused** ([`runs_still_standing`]): a run stopped — from its
/// pane or from the command line — is not told again, so the pane closed on it stays closed.
#[tauri::command]
pub fn automation_steps_standing(
    app: tauri::AppHandle,
) -> Result<Vec<AutomationStepOpenDto>, CmdError> {
    let kept: Vec<AutomationStepOpenDto> = {
        let standing = app.state::<StepsStanding>();
        let standing = standing.0.lock().expect("steps standing lock");
        standing
            .values()
            .filter(|one| {
                one.builtin.is_some()
                    || one
                        .step
                        .as_ref()
                        .is_some_and(|step| crate::pty::is_open(&app, &step.session))
            })
            .cloned()
            .collect()
    };
    if kept.is_empty() {
        return Ok(kept);
    }
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let live = runs_still_standing(kept.iter().map(|one| one.run), |run| {
        Ok(read::automation_run(conn, run)?.map(|it| it.status))
    })?;
    let mut open: Vec<AutomationStepOpenDto> =
        kept.into_iter().filter(|one| live.contains(&one.run)).collect();
    open.sort_by_key(|one| one.run);
    Ok(open)
}

/// **The runs whose pane still has something to stand on** — those running or paused. A paused run
/// may be taken up again (`AMB-D-1015`), and a run gone from the store, or over, has nothing left.
pub(crate) fn runs_still_standing(
    runs: impl IntoIterator<Item = i64>,
    mut status_of: impl FnMut(i64) -> Result<Option<AutomationRunStatus>, CmdError>,
) -> Result<HashSet<i64>, CmdError> {
    let mut live = HashSet::new();
    for run in runs {
        let status = status_of(run)?;
        if matches!(status, Some(AutomationRunStatus::Running | AutomationRunStatus::Paused)) {
            live.insert(run);
        }
    }
    Ok(live)
}

/// The runs that have something kept for a face coming up ([`StepsStanding`]).
pub(crate) fn runs_standing(app: &tauri::AppHandle) -> Vec<i64> {
    let standing = app.state::<StepsStanding>();
    let standing = standing.0.lock().expect("steps standing lock");
    standing.keys().copied().collect()
}

/// **Forget what was kept for a run that is over**, so a face coming up later does not stand its pane
/// again ([`StepsStanding`]).
pub(crate) fn forget_standing(app: &tauri::AppHandle, run: i64) {
    let standing = app.state::<StepsStanding>();
    standing.0.lock().expect("steps standing lock").remove(&run);
}

/// One step opened and told to the window.
///
/// The answer and the event carry the same thing. The event is what the workspace acts on, and the
/// answer is for the caller to know what happened — a run stopped for a missing input opens no
/// terminal, and whoever asked for it is owed that sentence.
fn open_one(
    app: &tauri::AppHandle,
    store: &mut amenbo_core::Store,
    run_id: i64,
    at: amenbo_core::model::RunDefKey,
) -> Result<AutomationStepOpenDto, CmdError> {
    // What this machine can start, as the device's settings last had it from a probe
    // (`crate::wake`). Taken before the write because the store is borrowed for it, and `None` where
    // nothing has ever probed — which is nobody asked, not "nothing is installed" (`AMB-D-792`).
    //
    // **Through the catalog, because the two ends speak different words**: the probe remembers
    // commands (`claude`) and a step names an agent id (`claude-code`). Handing the remembered list
    // straight down stopped every run `no_agent` on its first step, on a launch the check had just
    // called ready (`amenbo_core::wake::startable_ids`).
    let startable: Option<Vec<String>> = amenbo_core::wake::startable_ids(&store.config);
    // **A built-in is told before it is carried out**, so the run's pane says what Amenbo is doing
    // for as long as it takes — a worktree cut from a fetch is not instant (`AMB-D-964`). Carried out,
    // it is told again below, in the same place.
    //
    // **Not where it would wait for a task** (`AMB-D-969`): nothing is carried out — the run ends there
    // and its seat is left for the launch to fill once a task turns up (`AMB-D-1126`).
    //
    // **Nor while it waits for room** in an action that takes one run at a time: nothing is carried
    // out until the action is free, and the watch opens it again on every look.
    let mut about_to = automation_run::def_at(store.read_model().conn(), run_id, at)?
        .filter(|def| def.builtin.is_some());
    if about_to.is_some()
        && (amenbo_core::ops::automation_run::is_waiting(store.read_model().conn(), run_id)?
            || amenbo_core::ops::automation_run::waits_for_room(store.read_model().conn(), run_id)?.is_some())
    {
        about_to = None;
    }
    if let Some(def) = about_to {
        let (run, builtin) = builtin_about_to(store, run_id, &def)?;
        // The card takes the pane over from the step before, whose program would otherwise go on with
        // no pane left to draw it.
        crate::pty::end_steps_of(app, run_id);
        tell(app, AutomationStepOpenDto {
            run: run_id,
            project: run.project_id,
            launch: run.launch_id,
            step: None,
            builtin: Some(builtin),
            session: None,
            missing: Vec::new(),
        });
    }
    let opened = store.automation_step_open(run_id, at, startable.as_deref())?;
    let mut script_to_run = None;
    let mut room_to_run = None;
    let mut session = None;
    let (run, step, builtin, missing) = match opened {
        // A step run in a clean room (`AMB-D-1226`): its agent is started once in a room of its own,
        // on a line its provider's row spells, and nobody types at it unless the step may wait for a
        // person (`AMB-D-1227`). It is waited for on a thread of its own (`run_clean_room`), as a
        // script is, and its card is a script's: the program and the line it was started on. What it
        // prints is drawn on a terminal of its own, whose session goes out with the step for the pane
        // to take up (`crate::pty::open_piped`).
        Opened::Ready(ready) if ready.room.is_some() => {
            let run_step_id = ready.run_step.id;
            log::info!("run {run_id} opened clean-room step {run_step_id} ({})", ready.run_def.agent);
            crate::pty::end_steps_of(app, run_id);
            let run = read::automation_run(store.read_model().conn(), run_id)?
                .ok_or_else(|| CmdError::from(amenbo_core::error::Error::not_found(
                    format!("run '{run_id}' not found"),
                )))?;
            let folder = ready.folder.clone().or_else(|| project_folder(store, run.project_id));
            let started = start_clean_room(app, run_id, store, &ready, folder.as_deref());
            if let RoomStart::Started(_, terminal) = &started {
                session = Some(terminal.session.clone());
            }
            let line = clean_room_line(&ready.run_def, std::path::Path::new(&ready.run_step.room));
            let (run, builtin) = builtin_of_step(store, run_id, run_step_id)?;
            let builtin = on_the_line(builtin, line.clone());
            let left = LeftIn {
                room: std::path::PathBuf::from(&ready.run_step.room),
                names: ready.room_names.clone().unwrap_or_default(),
                folder: folder.map(std::path::PathBuf::from),
            };
            room_to_run = Some((run_step_id, line, session.clone(), started, left));
            (run, None, Some(builtin), Vec::new())
        }
        Opened::Ready(ready) => {
            let def = &ready.run_def;
            let run = read::automation_run(store.read_model().conn(), run_id)?
                .ok_or_else(|| CmdError::from(amenbo_core::error::Error::not_found(
                    format!("run '{run_id}' not found"),
                )))?;
            let folder = ready.folder.clone().or_else(|| project_folder(store, run.project_id));
            // Started here and not by the run's pane, which is drawn only where the reader is looking
            // (`crate::pty::open_step`).
            let session = crate::pty::open_step(
                app,
                run_id,
                ready.run_step.id,
                folder.clone(),
                def.agent.clone(),
                def.model.clone(),
                ready.text.clone(),
            )?;
            let automation = run.automation_id;
            (
                run,
                Some(AutomationStepRunDto {
                    run_step: ready.run_step.id,
                    automation,
                    placement: def.placement_id,
                    automation_name: automation_name(store, automation)?,
                    name: def.name.clone(),
                    action_name: placed_action_name(store, def.placement_id)?,
                    task: worked_task(store, ready.run_step.run_task_id)?,
                    session,
                    agent: def.agent.clone(),
                    model: def.model.clone(),
                    folder,
                    interactive: def.interactive,
                    expected_minutes: def.expected_minutes_or_default(),
                    started_at: ready.run_step.started_at.map(|at| at.to_rfc3339_z()),
                }),
                None,
                Vec::new(),
            )
        }
        // What a step's pane is told about is its own step. No other run is in the event and none is
        // opened here: what the watch looks for is a run `running` with nothing open (`AMB-D-945`).
        Opened::Stopped { run, missing, .. } => (run, None, None, missing),
        // Nothing is named in the event for this one. `missing` is about inputs, and what a reader is
        // owed here is on the run's own row — the running tab says which ending it was, and the line
        // core left on the task says how far it got (`amenbo_core::ops::automation_stop`).
        Opened::NoAgent { run, agent } => {
            log::info!("run {run_id} asked for {agent}, which this machine cannot start");
            (run, None, None, Vec::new())
        }
        // Nothing to name here either: the run failed before this step opened, and its row says why
        // (`AMB-D-967`). The task before is back in `todo`, with the line core left on it.
        Opened::LeftTaskOpen { run } => {
            log::warn!("run {run_id} went for its next task with the last one still in progress");
            (run, None, None, Vec::new())
        }
        // The run was paused before this step, which was not opened: before its next task
        // (`AMB-D-1009`), or where a pause asked for met a built-in that would wait. The paused run has
        // no pane to stand on until it is picked up again.
        Opened::Waiting { run } => (run, None, None, Vec::new()),
        // The built-in that takes a task found none to take (`AMB-D-969`): the run ended there with
        // nothing written, and its seat is filled once a task turns up (`AMB-D-1126`). Its pane is
        // taken down.
        Opened::LeftToWait { run } => {
            log::info!("run {run_id} found no task to take, and its seat is left for the next one");
            (run, None, None, Vec::new())
        }
        // The run's seat was one still to go — the headcount of its role lowered on the launch, or the
        // role stopped taking tasks for it — so it ended where it came to take its next task, with none
        // taken. Its pane is taken down.
        Opened::LetGo { run } => {
            log::info!("run {run_id} let its seat go before taking its next task");
            (run, None, None, Vec::new())
        }
        // The action this step goes into takes one run at a time, and another run is in it or came to
        // it first. Nothing was written and nothing moved, so the pane is left as it stands and the
        // watch is not woken: it opens the step again on its next look. A pause asked for while it
        // waited took hold here instead, and the paused run has no pane to stand on.
        Opened::WaitsForRoom { run, .. } => match run.status {
            amenbo_core::model::AutomationRunStatus::Running => {
                return Ok(AutomationStepOpenDto {
                    run: run_id,
                    project: run.project_id,
                    launch: run.launch_id,
                    step: None,
                    builtin: None,
                    session: None,
                    missing: Vec::new(),
                });
            }
            _ => (run, None, None, Vec::new()),
        },
        // A built-in that holds its step open — the one that waits (`AMB-D-983`). Nothing was carried
        // out and no terminal is opened: the step stands under way until its time has come, and the
        // pane stands on its card, saying when that is.
        Opened::Holding { run_step_id } => {
            log::info!("run {run_id} holds built-in step {run_step_id} open");
            let (run, builtin) = builtin_of_step(store, run_id, run_step_id)?;
            (run, None, Some(builtin), Vec::new())
        }
        // A built-in has already been carried out and has reported (`AMB-D-964`), so there is no
        // terminal to stand a pane on. The run is now standing between two steps — or has ended — and
        // the watch woken below reads which, the same as after an agent's report. What the pane is
        // told is the same card, now carried out, with the task it may have taken.
        Opened::Carried { run_step_id, .. } => {
            log::info!("run {run_id} carried out built-in step {run_step_id}");
            let (run, builtin) = builtin_of_step(store, run_id, run_step_id)?;
            (run, None, Some(builtin), Vec::new())
        }
        // A script step (`AMB-D-1016`): its execution stands under way, and its program is started
        // here on a terminal nobody writes into, whose session goes out with the step for the pane to
        // take up. It is waited for on a thread of its own (`run_script`) — it may take hours, and
        // nothing here waits for it. That a thread waits for it is said first thing (`WaitedFor`), so
        // the watch does not take it for one nobody waits for.
        Opened::Script(script) => {
            let run_step_id = script.run_step.id;
            let waited = WaitedFor::start(run_step_id);
            log::info!("run {run_id} opened script step {run_step_id} ({})", script.script.program);
            let (run, builtin) = builtin_of_step(store, run_id, run_step_id)?;
            // The script takes the pane over from the step before, as a built-in's card does.
            crate::pty::end_steps_of(app, run_id);
            let started = start_script(app, store, run_id, &script);
            session = started.as_ref().ok().map(|started| started.terminal.session.clone());
            script_to_run = Some((run_step_id, started, waited));
            (run, None, Some(builtin), Vec::new())
        }
    };
    // The run has just moved, so the thread that keeps it going looks again now rather than sleeping
    // out the interval it was on (`crate::automation_watch`). Called from the watch's own path too,
    // where it costs nothing: that loop is about to come round anyway.
    crate::automation_watch::wake();
    let dto = AutomationStepOpenDto {
        run: run_id,
        project: run.project_id,
        launch: run.launch_id,
        step,
        builtin,
        session,
        missing,
    };
    tell(app, dto.clone());
    // Waited for only once its card has been told under way, so a program that ends at once is not
    // told ended before it.
    if let Some((run_step_id, started, waited)) = script_to_run {
        let app = app.clone();
        std::thread::spawn(move || {
            let _waited = waited;
            run_script(&app, run_id, run_step_id, started)
        });
    }
    if let Some((run_step_id, line, session, started, left)) = room_to_run {
        let app = app.clone();
        std::thread::spawn(move || run_clean_room(&app, run_id, run_step_id, line, session, started, &left));
    }
    Ok(dto)
}

/// **Tell the window what a run's pane stands on now**, and keep it for a face that is not up to hear
/// it ([`StepsStanding`]). A step's terminal and a built-in still being carried out are kept; anything
/// else — a run stopped, a built-in done — has nothing a face coming up later would stand a pane on.
fn tell(app: &tauri::AppHandle, dto: AutomationStepOpenDto) {
    {
        let standing = app.state::<StepsStanding>();
        let mut standing = standing.0.lock().expect("steps standing lock");
        let stands = dto.step.is_some() || dto.builtin.as_ref().is_some_and(|b| !b.finished);
        match stands {
            true => standing.insert(dto.run, dto.clone()),
            false => standing.remove(&dto.run),
        };
    }
    if let Err(e) = app.emit(STEP_EVENT, dto) {
        log::warn!("failed to emit {STEP_EVENT}: {e}");
    }
}

/// **Whether there is a newer saved version for this run to take up before it opens `def`**
/// (`AMB-D-1015`) — `def` being where its round starts ([`automation_run::entry_def`]), and a version
/// saved since the one the run points at. Only read, never written: the watch asks it through the
/// connection it keeps, and asks again only where something was committed since
/// (`crate::automation_watch`), so a run that stands before a step look after look does not assemble its
/// definition every time.
pub(crate) fn newer_to_take_up(
    store: &amenbo_core::Store,
    run_id: i64,
    def: &amenbo_core::model::AutomationRunDef,
) -> Result<bool, CmdError> {
    let conn = store.read_model().conn();
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(false) };
    if !matches!(automation_run::entry_def(conn, run_id)?, Some(start) if start.key() == def.key()) {
        return Ok(false);
    }
    Ok(read::automation_version_latest_number(conn, run.automation_id)?
        .is_some_and(|saved| !matches!(run.automation_version, Some(current) if current >= saved)))
}

/// **Take up what has been saved since the version a run points at, before the step its round starts at
/// is opened** (`AMB-D-1015`, [`automation_run::take_up_newer`]) — and answer the step to open now, or
/// `None` where the newer version did not pass and the run failed.
///
/// **Called only where there is something newer** ([`newer_to_take_up`]): the watch asks that of every
/// run standing before a step on every look, and nearly always nothing has been saved since, so the
/// write is opened only here.
///
/// **The card the run stood on is dropped**: opening the new entry tells its own card, rather than
/// handing back the old one ([`open_one`]). A run that failed is told
/// with nothing to stand on, which takes its pane down.
pub(crate) fn take_up_newer(
    app: &tauri::AppHandle,
    run_id: i64,
    def: amenbo_core::model::AutomationRunDef,
) -> Result<Option<amenbo_core::model::AutomationRunDef>, CmdError> {
    let mut store = crate::commands::open_store()?;
    let startable = amenbo_core::wake::startable_ids(&store.config);
    let offered = crate::agent_models::offered_here();
    let taken = store.automation_take_up_newer(run_id, startable.as_deref(), &offered)?;
    crate::delivery::drive(&store);
    match taken {
        automation_run::TakenUp::Same => Ok(Some(def)),
        automation_run::TakenUp::Moved(entry) => {
            log::info!("run {run_id} took up the newer saved version of its automation");
            let standing = app.state::<StepsStanding>();
            standing.0.lock().expect("steps standing lock").remove(&run_id);
            Ok(Some(*entry))
        }
        automation_run::TakenUp::Failed(run) => {
            log::info!("run {run_id} failed the check of the newer saved version of its automation");
            tell(app, AutomationStepOpenDto {
                run: run_id,
                project: run.project_id,
                launch: run.launch_id,
                step: None,
                builtin: None,
                session: None,
                missing: Vec::new(),
            });
            Ok(None)
        }
    }
}

/// **A built-in about to be carried out**, as its pane is told before Amenbo starts on it — with the
/// run, whose project and launch say which pane that is.
///
/// Nothing is written for it yet, so the task is the one the stretch under way is on. A built-in that takes a task opens a stretch of its
/// own (`amenbo_core::ops::automation_step::open`), so it is on none until it has taken one.
fn builtin_about_to(
    store: &amenbo_core::Store,
    run_id: i64,
    def: &amenbo_core::model::AutomationRunDef,
) -> Result<(amenbo_core::model::AutomationRun, AutomationBuiltinRunDto), CmdError> {
    let conn = store.read_model().conn();
    let run = read::automation_run(conn, run_id)?.ok_or_else(|| {
        CmdError::from(amenbo_core::error::Error::not_found(format!("run '{run_id}' not found")))
    })?;
    let exits: Vec<amenbo_core::model::RunDefExit> =
        serde_json::from_str(&def.exits).map_err(amenbo_core::error::Error::from)?;
    let takes = exits.iter().any(|e| e.outs.iter().any(|p| p.kind == AutomationPortKind::TaskTake));
    let stretch = match takes {
        true => None,
        false => read::automation_run_task_last(conn, run_id)?.map(|s| s.id),
    };
    let builtin = AutomationBuiltinRunDto {
        automation: run.automation_id,
        run_step: None,
        placement: def.placement_id,
        automation_name: automation_name(store, run.automation_id)?,
        name: def.name.clone(),
        key: def.builtin.clone().unwrap_or_default(),
        action_name: placed_action_name(store, def.placement_id)?,
        task: worked_task(store, stretch)?,
        finished: false,
        waiting: false,
        looks_for: None,
        exit_name: None,
        held_until: None,
        program: def.script.as_ref().map(|s| s.program.clone()),
        args: def.script.as_ref().map(|s| s.args.clone()),
        typed: false,
        clean_room: def.clean_room,
        expected_minutes: def.script.as_ref().map(|_| def.expected_minutes_or_default()),
        started_at: None,
    };
    Ok((run, builtin))
}

/// **A built-in's step as its card draws it**, read off the execution — carried out, or held open
/// until its time comes (`AMB-D-983`). A held step is not finished and says when it ends; one that
/// has ended says the way out it left by. A script step's card is drawn by this too (`AMB-D-1016`),
/// with no key and the program it runs: under way while that runs, and finished once it has ended.
fn builtin_of_step(
    store: &amenbo_core::Store,
    run_id: i64,
    run_step_id: i64,
) -> Result<(amenbo_core::model::AutomationRun, AutomationBuiltinRunDto), CmdError> {
    let conn = store.read_model().conn();
    let run = read::automation_run(conn, run_id)?
        .ok_or_else(|| CmdError::from(amenbo_core::error::Error::not_found(
            format!("run '{run_id}' not found"),
        )))?;
    let run_step = read::automation_run_step(conn, run_step_id)?.ok_or_else(|| {
        CmdError::from(amenbo_core::error::Error::not_found(format!(
            "step '{run_step_id}' of run '{run_id}' not found"
        )))
    })?;
    let def = automation_run::def_of(conn, &run_step)?.ok_or_else(|| {
        CmdError::from(amenbo_core::error::Error::not_found(format!(
            "the step that execution '{run_step_id}' of run '{run_id}' ran is not found"
        )))
    })?;
    let held = run_step.status == amenbo_core::model::AutomationRunStepStatus::Running;
    let held_until = match held {
        true => automation_builtin::held_until(conn, &run_step)?.map(|at| at.to_rfc3339_z()),
        false => None,
    };
    let builtin = AutomationBuiltinRunDto {
        automation: run.automation_id,
        run_step: Some(run_step_id),
        placement: def.placement_id,
        automation_name: automation_name(store, run.automation_id)?,
        name: def.name.clone(),
        key: def.builtin.clone().unwrap_or_default(),
        action_name: placed_action_name(store, def.placement_id)?,
        task: worked_task(store, run_step.run_task_id)?,
        finished: !held,
        waiting: false,
        looks_for: None,
        exit_name: left_by(&def, run_step.exit_id),
        held_until,
        program: def.script.as_ref().map(|s| s.program.clone()),
        args: def.script.as_ref().map(|s| s.args.clone()),
        typed: held && def.clean_room && def.interactive,
        clean_room: def.clean_room,
        expected_minutes: def.script.as_ref().map(|_| def.expected_minutes_or_default()),
        started_at: run_step.started_at.map(|at| at.to_rfc3339_z()),
    };
    Ok((run, builtin))
}

/// The automation a run was launched from, by the name it holds now — empty where it has gone.
fn automation_name(store: &amenbo_core::Store, automation_id: i64) -> Result<String, CmdError> {
    Ok(read::automation(store.read_model().conn(), automation_id)?.map(|one| one.name).unwrap_or_default())
}

/// **Tell the window again about a step whose task was taken after it was opened** (`AMB-T-5427`).
///
/// The task a stretch holds can change after its step was opened — deleted out from under it, say — by
/// another process, so nothing reaches here when it happens. (A step's own agent takes no task: a
/// built-in does, without a terminal, `AMB-D-964`.) What the watch does see is the run with its step
/// under way, once a second (`crate::automation_watch`), and this is where it compares what the window
/// was told with what the stretch holds now.
///
/// **The same event and the same step**, with only its task changed. The workspace reads a step it is
/// already standing on as the same terminal told again, so nothing is closed or opened for it and only
/// the row above the pane moves (`app/src/shell/WorkspaceFace.tsx`). What is kept for a face coming up
/// later ([`StepsStanding`]) is updated with it, so that face is not handed the empty one.
///
/// The lock is held across the read so a step opened meanwhile is not overwritten with the one before
/// it; nothing that takes it reads the store while holding it, so there is no order to go wrong.
pub(crate) fn retell_task(
    app: &tauri::AppHandle,
    store: &amenbo_core::Store,
    run_id: i64,
) -> Result<(), CmdError> {
    let dto = {
        let standing = app.state::<StepsStanding>();
        let mut standing = standing.0.lock().expect("steps standing lock");
        let Some(dto) = standing.get_mut(&run_id) else { return Ok(()) };
        let Some(step) = dto.step.as_mut() else { return Ok(()) };
        let Some(run_step) = read::automation_run_step(store.read_model().conn(), step.run_step)? else {
            return Ok(());
        };
        let task = worked_task(store, run_step.run_task_id)?;
        if task == step.task {
            return Ok(());
        }
        step.task = task;
        dto.clone()
    };
    if let Err(e) = app.emit(STEP_EVENT, dto) {
        log::warn!("failed to emit {STEP_EVENT}: {e}");
    }
    Ok(())
}

/// **Tell the window about a wait a run was left in when the app last closed** — answering whether it
/// did.
///
/// A run waiting in the built-in that waits outlives the app (`amenbo_core::ops::automation_stop::sweep`),
/// but what was told of its card did not: the steps kept for a face coming up ([`StepsStanding`]) start
/// empty. The watch asks this on the look it takes at a run with a step under way, after the time has
/// been checked, so a wait whose time passed while the app was closed is ended rather than drawn. Once
/// a run has something kept it is left alone, so this reads the store only on the first look after a
/// start.
pub(crate) fn tell_held(
    app: &tauri::AppHandle,
    store: &amenbo_core::Store,
    run_id: i64,
    step: Option<&UnderWay>,
) -> Result<bool, CmdError> {
    let Some(step) = step.filter(|step| step.standing.held_until.is_some()) else {
        return Ok(false);
    };
    if app.state::<StepsStanding>().0.lock().expect("steps standing lock").contains_key(&run_id) {
        return Ok(false);
    }
    let (run, builtin) = builtin_of_step(store, run_id, step.run_step)?;
    tell(app, AutomationStepOpenDto {
        run: run_id,
        project: run.project_id,
        launch: run.launch_id,
        step: None,
        builtin: Some(builtin),
        session: None,
        missing: Vec::new(),
    });
    Ok(true)
}

/// **A step under way, as the watch keeps it from one look to the next** (`AMB-D-1282`) — the
/// execution, when it started, and what it is ([`automation_builtin::standing`]), which does not change
/// while it stands. Read once a step rather than every look, so a look at a run waiting on its step
/// looks no definition up and opens no store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnderWay {
    pub(crate) run_step: i64,
    pub(crate) started_at: Option<amenbo_core::time::Timestamp>,
    pub(crate) standing: automation_builtin::Standing,
}

/// **Whether the time of this held step has come**, answered from what the watch kept of it
/// ([`UnderWay`]) with no store read. A step that is not held never has.
pub(crate) fn time_has_come(step: &UnderWay) -> bool {
    step.standing.held_until.is_some_and(|until| until.0 <= amenbo_core::time::Timestamp::now().0)
}

/// **End a held step of this run whose time has come**, and tell its pane (`AMB-D-983`) — answering
/// whether one did. Nothing else ends it: no timer is started when it opens, and the watch asks on the
/// look it already takes at a run with a step under way (`crate::automation_watch`).
///
/// **Whether its time has come is answered from what the watch kept of the step** ([`time_has_come`]),
/// and the store is opened only to end it — where the write asks again ([`automation_builtin::due`]).
///
/// From the report on it is the road an agent's report takes: the watch opens the next step on its next
/// look, and a pause asked for while it waited takes hold here. The card is told once more, carried out,
/// with the way out it left by — as a built-in carried out at once is ([`open_one`]).
pub(crate) fn time_up(app: &tauri::AppHandle, run_id: i64, step: &UnderWay) -> Result<bool, CmdError> {
    if !time_has_come(step) {
        return Ok(false);
    }
    let run_step_id = step.run_step;
    let mut store = crate::commands::open_store()?;
    store.automation_time_up(run_step_id)?;
    crate::delivery::drive(&store);
    log::info!("run {run_id} waited out built-in step {run_step_id}");
    let (run, builtin) = builtin_of_step(&store, run_id, run_step_id)?;
    tell(app, AutomationStepOpenDto {
        run: run_id,
        project: run.project_id,
        launch: run.launch_id,
        step: None,
        builtin: Some(builtin),
        session: None,
        missing: Vec::new(),
    });
    crate::automation_watch::wake();
    Ok(true)
}

/// **A script step's program, started on its terminal** — what [`open_one`] leaves for [`run_script`].
struct StartedScript {
    prepared: amenbo_core::ops::automation_script::Prepared,
    terminal: crate::pty::ScriptTerminal,
    group: amenbo_core::sys::ProcessGroup,
}

/// **Start a script step's program** on a terminal nobody writes into (`crate::pty::open_script`),
/// with its folder written and its group taken, so stopping it stops every process it started
/// (`AMB-D-1016`) — or why it could not be, in the words the run's step is failed with.
///
/// An input whose file — or a file its trigger handed on — cannot be read out of the blob store is a
/// program that could not be started, and leaves by the error way out like one — rather than leaving
/// the step under way with nothing running it. A program whose group cannot be taken is ended again,
/// for the same reason: one that could not be stopped is not one to leave running.
fn start_script(
    app: &tauri::AppHandle,
    store: &amenbo_core::Store,
    run_id: i64,
    script: &amenbo_core::ops::automation_step::ScriptOpening,
) -> Result<StartedScript, String> {
    let given = script
        .given(&store.blobs())
        .map_err(|e| format!("its inputs could not be read: {}", CmdError::from(e).message_en))?;
    let start = script
        .start(&store.blobs())
        .map_err(|e| format!("what its trigger handed on could not be read: {}", CmdError::from(e).message_en))?;
    let prepared = amenbo_core::ops::automation_script::prepare(
        &script.script,
        &given,
        start.as_ref(),
        Some((run_id, script.run_step.id)),
    )?;
    let terminal = crate::pty::open_script(app, run_id, &prepared).map_err(|e| e.message_en)?;
    let group = terminal
        .pid
        .ok_or_else(|| "the OS did not say which process it is".to_string())
        .and_then(|pid| amenbo_core::sys::ProcessGroup::adopt(pid).map_err(|e| e.to_string()));
    match group {
        Ok(group) => Ok(StartedScript { prepared, terminal, group }),
        Err(why) => {
            crate::pty::end_steps_of(app, run_id);
            Err(format!("it could not be held to be stopped: {why}"))
        }
    }
}

/// **Wait for a script step's program and write down what it came to** (`AMB-D-1016`), on the thread
/// [`open_one`] started for it.
///
/// What it printed is read off its terminal, where stdout and stderr were one stream, and its end is
/// kept with the escape sequences taken out ([`amenbo_core::ops::automation_script::tail_of`]). The
/// card is told again, ended, with the way out it left by, and the watch is woken to open the next
/// step — the road [`time_up`] takes. Where the step stops being under way while the program runs —
/// the run was force-cancelled, or ended some other way — the program is stopped with every process
/// it started, once the watch finds it so (`crate::automation_watch::StepWaitedOn`), core refuses the
/// write, and only the log says so.
///
/// Its result is the one write tried again while the store answers `store_busy`
/// ([`amenbo_core::ops::automation_script::retry_while_busy`], `AMB-D-1237`): nobody is there to be told
/// it failed, and the step would stay `running` with its program already ended. Where the store stays
/// busy through every try, the result is kept in the run's folder for the watch to record
/// ([`keep_unrecorded`], [`script_left`]). A step it gives up on writing down for any other reason is
/// ended by the watch too, by the error way out.
///
/// Its terminal is left to the next step, as an agent's is, and not ended here: it ending by itself is
/// not a crash, since what it came to is written down here (`crate::pty::open_script`). Once the program
/// has ended the terminal stays for the run's pane to read what it wrote, until the next step takes it
/// away (`crate::pty::end_steps_of`) — the run being over does not (`crate::pty::runs_with_steps`).
///
/// Nothing here outlives the app: a step whose program was running when it went down is failed as a
/// crash on the way back up (`crate::automation_watch`).
fn run_script(
    app: &tauri::AppHandle,
    run_id: i64,
    run_step_id: i64,
    started: Result<StartedScript, String>,
) {
    use amenbo_core::ops::automation_script::{self, Ended, Ran};
    let (ran, session) = match started {
        Err(why) => {
            let ran = Ran { ended: Ended::NotStarted(why), output_tail: String::new() };
            (ran, None)
        }
        Ok(StartedScript { prepared, terminal, group }) => {
            let deadline = std::time::Instant::now() + prepared.timeout;
            let waited_on = crate::automation_watch::StepWaitedOn::new(run_step_id);
            let waited =
                automation_script::wait(&group, prepared.timeout, || terminal.exited(), || waited_on.ended());
            drop(waited_on);
            let output_tail = automation_script::tail_of(&terminal.output_until(deadline));
            let ran = Ran { ended: prepared.finish(waited), output_tail };
            (ran, Some(terminal.session))
        }
    };
    let recorded = automation_script::retry_while_busy(
        &automation_script::RECORD_WAITS,
        |e: &CmdError| e.code == "store_busy",
        || {
            let mut store = crate::commands::open_store()?;
            store.automation_script_ran(run_step_id, &ran)?;
            Ok(store)
        },
    );
    let store = match recorded {
        Ok(store) => store,
        Err(e) if e.code == "store_busy" => return keep_unrecorded(run_id, run_step_id, &ran),
        Err(e) => {
            log::warn!("script step {run_step_id} of run {run_id} ended and was not written down: {e:?}");
            return;
        }
    };
    crate::delivery::drive(&store);
    match builtin_of_step(&store, run_id, run_step_id) {
        Ok((run, builtin)) => {
            log::info!("run {run_id} ran script step {run_step_id}");
            tell(app, AutomationStepOpenDto {
                run: run_id,
                project: run.project_id,
                launch: run.launch_id,
                step: None,
                builtin: Some(builtin),
                session,
                missing: Vec::new(),
            });
            crate::automation_watch::wake();
        }
        Err(e) => log::warn!("script step {run_step_id} of run {run_id} was written down and not shown: {e:?}"),
    }
}

/// **Keep a script step's result in its run's folder**, the store having stayed busy through every try
/// at recording it ([`run_script`], `AMB-D-1237`), for the watch to record later
/// ([`amenbo_core::run_log::keep_unrecorded`]). The run row it is kept under is read, not written, so
/// the store being busy does not stop it.
fn keep_unrecorded(run_id: i64, run_step_id: i64, ran: &amenbo_core::ops::automation_script::Ran) {
    let kept = open_store_read().and_then(|store| {
        let run_dir = run_dir_of(&store, run_id)?;
        amenbo_core::run_log::keep_unrecorded(&run_dir, run_step_id, ran).map_err(|e| CmdError::from(e.to_string()))
    });
    match kept {
        Ok(()) => log::warn!("script step {run_step_id} of run {run_id} ended while the store stayed busy, and was kept in its run's folder"),
        Err(e) => log::error!("script step {run_step_id} of run {run_id} ended and was neither written down nor kept: {e:?}"),
    }
}

/// **The folder a run's files are kept in** ([`amenbo_core::run_log::dir_of`]), the run read from `store`.
fn run_dir_of(store: &amenbo_core::Store, run_id: i64) -> Result<std::path::PathBuf, CmdError> {
    let run = read::automation_run(store.read_model().conn(), run_id)?
        .ok_or_else(|| CmdError::from(format!("run {run_id} is not in the store")))?;
    let runs = amenbo_core::config::Paths::resolve()?.runs_dir();
    Ok(amenbo_core::run_log::dir_of(&runs, &run))
}

/// **The script steps a thread is waiting for** ([`run_script`]), by run step id — what the watch tells
/// a step whose program is looked after from one nobody is left to write down ([`script_left`]).
///
/// The terminal cannot say it: once the program has ended, its thread may still be trying to write
/// down what it came to for a while ([`amenbo_core::ops::automation_script::retry_while_busy`]).
static WAITED_FOR: Mutex<std::collections::BTreeSet<i64>> = Mutex::new(std::collections::BTreeSet::new());

fn waited_for() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<i64>> {
    // Nothing is left half-done in a set by a panic: an id is in it or it is not.
    WAITED_FOR.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// **A thread waits for this script step's program** for as long as this is held ([`WAITED_FOR`]). Let
/// go of when the thread ends, a panic included, so a step whose thread is gone is never taken for
/// one still waited for.
pub(crate) struct WaitedFor(i64);

impl WaitedFor {
    pub(crate) fn start(run_step_id: i64) -> Self {
        waited_for().insert(run_step_id);
        Self(run_step_id)
    }
}

impl Drop for WaitedFor {
    fn drop(&mut self) {
        waited_for().remove(&self.0);
    }
}

/// **How long a script step stands under way before the watch may take it for one nobody waits for**
/// ([`script_left`]). Its row is committed a moment before its thread is said to wait for it
/// ([`WaitedFor`]), and a look that came between the two would end a program that is running.
const UNWAITED_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether a script step started `at` is too new, `now`, to be taken for one nobody waits for
/// ([`UNWAITED_AFTER`]). One started after now, by a clock that went back, is too new.
fn unwaited_too_soon(at: amenbo_core::time::Timestamp, now: amenbo_core::time::Timestamp) -> bool {
    !(now.0 - at.0).to_std().is_ok_and(|since| since >= UNWAITED_AFTER)
}

/// **The folder of this run's script step that nobody waits for any more** ([`script_left`]), or `None`
/// where its step under way is not one.
///
/// **Only a script step is looked at** ([`UnderWay`], [`automation_builtin::standing`]): the built-in
/// that waits stands under way with nothing running it, and that is its right shape (`AMB-D-983`). A
/// test run is never in the store to be found.
///
/// **The store is read only for a step nobody waits for**, through the watch's connection
/// (`crate::automation_watch::read`): a script step whose thread still waits for it, nearly every one on
/// nearly every look, is answered from what the watch kept of it.
pub(crate) fn nobody_waits_for(run_id: i64, step: &UnderWay) -> Result<Option<std::path::PathBuf>, CmdError> {
    if !step.standing.script {
        return Ok(None);
    }
    let run_step_id = step.run_step;
    let young = step.started_at.is_some_and(|at| unwaited_too_soon(at, amenbo_core::time::Timestamp::now()));
    // Who is waited for is read before the store: a thread lets go only once what it came to is
    // written, so a step not waited for here and still under way there has nobody left to write it.
    // What the watch kept was read before this, so whether the step still stands is asked after it.
    if young || waited_for().contains(&run_step_id) {
        return Ok(None);
    }
    crate::automation_watch::read(|store| {
        let still = automation_builtin::under_way(store.read_model().conn(), run_id)?
            .is_some_and(|under_way| under_way.id == run_step_id);
        still.then(|| run_dir_of(store, run_id)).transpose()
    })
}

/// **Write down a script step of this run that nobody waits for any more** (`AMB-D-1237`) — answering
/// whether there was one. Its thread is gone, its program with it, and the step would otherwise stand
/// under way until the app is opened again (`crate::automation_watch`'s sweep).
///
/// What its program came to, kept in the run's folder where the store stayed busy ([`keep_unrecorded`]),
/// is recorded as its thread would have recorded it, and let go of. Where nothing is kept, or what is
/// kept does not read, the step leaves by the error way out saying nobody was waiting for it
/// ([`amenbo_core::ops::automation_report::script_lost`]). A store still busy is an error, and the next
/// look tries again.
///
/// **Whether there is one is asked first** ([`nobody_waits_for`]), and the store is opened only to write
/// it down.
///
/// The card is told once more, ended, as [`run_script`] tells it, with no terminal: none is known here.
pub(crate) fn script_left(app: &tauri::AppHandle, run_id: i64, step: &UnderWay) -> Result<bool, CmdError> {
    let Some(run_dir) = nobody_waits_for(run_id, step)? else { return Ok(false) };
    let run_step_id = step.run_step;
    let mut store = crate::commands::open_store()?;
    match amenbo_core::run_log::read_unrecorded(&run_dir, run_step_id) {
        Ok(Some(ran)) => {
            store.automation_script_ran(run_step_id, &ran)?;
            log::info!("run {run_id} recorded script step {run_step_id} from what was kept in its run's folder");
        }
        Ok(None) => {
            store.automation_script_lost(run_step_id)?;
            log::warn!("script step {run_step_id} of run {run_id} had nobody waiting for it and nothing kept, and left by the error way out");
        }
        Err(e) => {
            store.automation_script_lost(run_step_id)?;
            log::warn!("script step {run_step_id} of run {run_id} had nobody waiting for it and what was kept does not read ({e}), and left by the error way out");
        }
    }
    if let Err(e) = amenbo_core::run_log::forget_unrecorded(&run_dir, run_step_id) {
        log::warn!("what was kept of script step {run_step_id} of run {run_id} could not be let go of: {e}");
    }
    crate::delivery::drive(&store);
    let (run, builtin) = builtin_of_step(&store, run_id, run_step_id)?;
    tell(app, AutomationStepOpenDto {
        run: run_id,
        project: run.project_id,
        launch: run.launch_id,
        step: None,
        builtin: Some(builtin),
        session: None,
        missing: Vec::new(),
    });
    crate::automation_watch::wake();
    Ok(true)
}

/// **The program a clean-room step's agent is started as, and the line after it**
/// ([`amenbo_core::ops::automation_clean_room::line`]), with the MCP servers the step is handed in the
/// file beside its room at `room` — `None` where its provider has no clean-room line, which the launch
/// check refuses before a run starts, or no way to take those servers.
fn clean_room_line(def: &amenbo_core::model::AutomationRunDef, room: &std::path::Path) -> Option<(String, Vec<String>)> {
    let launch = amenbo_core::harness::find_launch(&def.agent)?;
    amenbo_core::ops::automation_clean_room::line(launch, def.model.as_deref(), def.interactive, &def.read_mcp(), room)
}

/// A clean-room step's card, naming the program its agent is started as and the line after it where
/// there is one — the two a script's card names.
fn on_the_line(mut card: AutomationBuiltinRunDto, line: Option<(String, Vec<String>)>) -> AutomationBuiltinRunDto {
    if let Some((program, args)) = line {
        card.program = Some(program);
        card.args = Some(args);
    }
    card
}

/// **Where a clean-room step's agent leaves what it wrote**, for [`run_clean_room`] to read once it
/// has ended: its room, the names its files go by there, and the step's working folder, which a file
/// output is put back in.
struct LeftIn {
    room: std::path::PathBuf,
    names: amenbo_core::ops::automation_step::RoomNames,
    folder: Option<std::path::PathBuf>,
}

/// What starting a clean-room step's agent came to.
enum RoomStart {
    /// Its agent is running in its room, what it prints drawn in the terminal beside it.
    Started(amenbo_core::ops::automation_clean_room::Started, Box<crate::pty::PipedTerminal>),
    /// The step has already ended — a file it reads was not there, and it left by the error way out
    /// ([`amenbo_core::ops::automation_report::room_placed`]). Nothing was started.
    Ended,
    /// Its agent could not be started. Why, in words the run's step is failed with.
    NotStarted(String),
}

/// **Start a clean-room step's agent** (`AMB-D-1226`): make its room, put its files down in it and write
/// down what came of that, then start the agent in it on its provider's line, handing it what it is
/// told on its standard input. What it prints is drawn in a terminal of its own, put into the lines a
/// person reads (`crate::pty::open_piped`), whose session goes out with the step for the run's pane to
/// take up, as a script's does.
///
/// **A step that may wait for a person keeps its agent's standard input open** (`AMB-D-1227`,
/// [`amenbo_core::ops::automation_clean_room::Talk::Turns`]): what the person sends from the pane goes
/// to the agent as its next message (`crate::pty::PipedTerminal::typed_into`), the pane's press that
/// stops the reply stops the turn it is in, and the input is closed at the end of a turn with the
/// way-out file written. A step that does not is handed its prompt, and nobody writes into its
/// terminal.
fn start_clean_room(
    app: &tauri::AppHandle,
    run_id: i64,
    store: &mut amenbo_core::Store,
    ready: &amenbo_core::ops::automation_step::Opening,
    folder: Option<&str>,
) -> RoomStart {
    use amenbo_core::ops::automation_clean_room as clean_room;
    let Some(room) = ready.room.as_ref() else { return RoomStart::NotStarted("it has no room".to_string()) };
    // The room is made where the step was given it as it was opened, and goes when the step is closed
    // (`amenbo_core::tmpdir::make_room`, `AMB-T-18001`).
    let dir = std::path::PathBuf::from(&ready.run_step.room);
    let Some((program, args)) = clean_room_line(&ready.run_def, &dir) else {
        return RoomStart::NotStarted(format!(
            "'{}' cannot be run in a clean room, or cannot take the MCP servers it is handed there",
            ready.run_def.agent
        ));
    };
    if let Err(e) = amenbo_core::tmpdir::make_room(&dir) {
        return RoomStart::NotStarted(format!("its room could not be made: {e}"));
    }
    // The MCP servers it is handed go in a file beside the room and not in it, which goes with the
    // room (`AMB-D-1225`). Each is told the step's folder, the run and the step in its `env`, which the
    // agent is started without.
    let env = amenbo_core::harness::McpEnv { folder, run: run_id, run_step: ready.run_step.id };
    if let Err(e) = clean_room::write_mcp_config(&ready.run_def.read_mcp(), &env, &dir) {
        return RoomStart::NotStarted(format!("the file of its MCP servers could not be written: {e}"));
    }
    let placing = match room.place(&dir, folder.map(std::path::Path::new), &store.blobs()) {
        Ok(placing) => placing,
        Err(e) => {
            return RoomStart::NotStarted(format!(
                "its files could not be put down in its room: {}",
                CmdError::from(e).message_en
            ))
        }
    };
    let placed = store.automation_room_placed(ready.run_step.id, &placing);
    crate::delivery::drive(store);
    match placed {
        Ok(Some(_)) => return RoomStart::Ended,
        Ok(None) => {}
        Err(e) => {
            return RoomStart::NotStarted(format!(
                "what was put down in its room could not be written down: {}",
                CmdError::from(e).message_en
            ))
        }
    }
    let exit_file = ready.room_names.as_ref().map(|names| names.exit.as_str()).unwrap_or_default();
    let talk = match ready.run_def.interactive {
        true => clean_room::Talk::Turns { exit_file },
        false => clean_room::Talk::Once,
    };
    // What the agent prints is drawn in the words of the language the settings name as it starts.
    let terminal = crate::pty::open_piped(app, run_id, store.config.language.as_deref().unwrap_or("en"));
    match clean_room::start(&program, &args, &dir, &ready.text, talk, terminal.echo()) {
        Ok(started) => {
            if let Some(input) = started.input() {
                terminal.typed_into(input);
            }
            RoomStart::Started(started, Box::new(terminal))
        }
        Err(why) => {
            terminal.discard();
            RoomStart::NotStarted(format!("'{program}' could not be started: {why}"))
        }
    }
}

/// **Wait for a clean-room step's agent to end** (`AMB-D-1226`), on the thread [`open_one`] started for
/// it, stopping it with every process it started where the step stops being under way while it runs
/// (`crate::automation_watch::StepWaitedOn`) or its terminal is ended (`crate::pty::open_piped`).
/// There is no time limit. Its terminal is kept, ended, for the run's pane to read what it printed, as
/// a script's is.
///
/// **On a step that may wait for a person, the person ends it from the pane** (`AMB-D-1227`): the
/// pane's press that ends the conversation closes the agent's standard input
/// (`crate::pty::PipedTerminal::typed_into`), and so does its terminal being ended. The agent is not
/// stopped: it ends by itself once the turn it is in is over — with 0, and with no way-out file where
/// it wrote none, which is the done way out. The step stopping being under way — the run's pane
/// closed among the ways — still stops it (`AMB-D-1154`).
///
/// **Once it has ended by itself, what it wrote in its room is read** — the way-out file and each
/// output's — **and written down as what it came to** (`Store::automation_room_left`), as is why it
/// could not be started. An agent that was stopped is taken as any step's program ending
/// ([`step_program_ended`]): a step that never reported fails its run, keeping the end of what it
/// printed. The card is told again, ended, and the watch is woken.
fn run_clean_room(
    app: &tauri::AppHandle,
    run_id: i64,
    run_step_id: i64,
    line: Option<(String, Vec<String>)>,
    session: Option<String>,
    started: RoomStart,
    left: &LeftIn,
) {
    use amenbo_core::ops::automation_report::AgentEnded;
    // How its agent ended — `None` where it was stopped — the end of what it printed, and what it
    // exited with. `None` as a whole where the step ended before an agent was to be started.
    let came = match started {
        RoomStart::Ended => None,
        RoomStart::NotStarted(why) => Some((Some(AgentEnded::NotStarted(why.clone())), why, None)),
        RoomStart::Started(started, terminal) => {
            let input = started.input();
            let waited_on = crate::automation_watch::StepWaitedOn::new(run_step_id);
            let waited = started.wait(|| match (&input, terminal.stop_asked()) {
                (Some(input), true) => {
                    input.close();
                    waited_on.ended()
                }
                (None, true) => true,
                (_, false) => waited_on.ended(),
            });
            drop(waited_on);
            let code = waited.ended.as_ref().ok().and_then(std::process::ExitStatus::code);
            terminal.ended(code);
            Some((waited.ended.ok().map(AgentEnded::Exited), waited.output_tail, code))
        }
    };
    match came {
        None => {}
        Some((None, screen, code)) => step_program_ended(run_step_id, &screen, code),
        Some((Some(agent), output_tail, code)) => {
            if let Err(e) = room_left(run_step_id, agent, output_tail.clone(), left) {
                log::warn!("clean-room step {run_step_id} of run {run_id} ended and what it left was not read: {e:?}");
                step_program_ended(run_step_id, &output_tail, code);
            }
        }
    }
    let told = crate::commands::open_store_read().and_then(|store| builtin_of_step(&store, run_id, run_step_id));
    match told {
        Ok((run, builtin)) => {
            log::info!("run {run_id} ran clean-room step {run_step_id}");
            tell(app, AutomationStepOpenDto {
                run: run_id,
                project: run.project_id,
                launch: run.launch_id,
                step: None,
                builtin: Some(on_the_line(builtin, line)),
                session,
                missing: Vec::new(),
            });
            crate::automation_watch::wake();
        }
        Err(e) => log::warn!("clean-room step {run_step_id} of run {run_id} ended and was not told: {e:?}"),
    }
}

/// **Read what a clean-room step's agent left in its room, and write down what it came to**
/// ([`amenbo_core::Store::automation_room_left`]) — the way out its way-out file names, the outputs
/// of that way out handed on, and its last message as the report. Nothing is read out of the room of
/// one that could not be started.
fn room_left(
    run_step_id: i64,
    ended: amenbo_core::ops::automation_report::AgentEnded,
    output_tail: String,
    left: &LeftIn,
) -> Result<(), CmdError> {
    use amenbo_core::ops::automation_report::{AgentEnded, RoomLeft};
    use amenbo_core::ops::automation_room::{exit_written, outs_written};
    let read = || -> std::io::Result<_> {
        Ok(match &ended {
            AgentEnded::NotStarted(_) => (None, Vec::new()),
            AgentEnded::Exited(_) => (
                exit_written(&left.room, &left.names.exit)?,
                outs_written(&left.room, &left.names.outs)?,
            ),
        })
    };
    let (written, outs) = read().map_err(amenbo_core::error::Error::from)?;
    let came = RoomLeft {
        ended,
        exit_written: written,
        output_tail,
        exit_file: left.names.exit.clone(),
        outs,
        folder: left.folder.clone(),
    };
    let mut store = crate::commands::open_store()?;
    store.automation_room_left(run_step_id, &came)?;
    crate::delivery::drive(&store);
    Ok(())
}

/// **Where a step that names no folder is carried out, when its run is on no task with a working folder
/// on the disk**: the folder its project is bound to. The step's own folder and the task's are core's
/// answer ([`amenbo_core::ops::automation_step::Opening::folder`]), and this is asked only after both.
///
/// A pane opened by a person asks which one where the project has several (`app/src/talk/agent.ts`),
/// but nobody is there to be asked when a run opens a step, so it is the first of them that is still
/// on the disk. `None` where the project has none, and the terminal then starts in the user's home.
fn project_folder(store: &amenbo_core::Store, project: i64) -> Option<String> {
    store
        .bindings()
        .dirs_for_project(project)
        .into_iter()
        .find(|dir| std::path::Path::new(dir).is_dir())
        .map(|dir| dir.to_string())
}

/// **The program carrying out a step ended by itself** (`crate::pty`). Where the step never
/// reported, its run fails as a crash ([`amenbo_core::ops::automation_stop::step_ended`]); where it
/// did, or the run is over, nothing moves. The screens drawing the run follow the change feed.
///
/// `screen` is what its terminal had on it as it ended, and `code` what its program exited with where
/// that could be asked. Where the run has failed — here, or by the step's own error way out before its
/// program ended — both are kept on the step ([`keep_failed_screen`]): the terminal leaves with its
/// program, and the task the round was filed as is read long after.
pub fn step_program_ended(run_step: i64, screen: &str, code: Option<i32>) {
    let ended = crate::commands::open_store().and_then(|mut store| {
        let ended = store.automation_step_ended(run_step)?;
        crate::delivery::drive(&store);
        Ok(ended)
    });
    match ended {
        Ok(Some(ended)) => log::info!("run {} failed: step {run_step} ended without reporting", ended.run.id),
        Ok(None) => {}
        Err(e) => log::warn!("could not settle step {run_step} whose program ended: {e:?}"),
    }
    keep_failed_screen(run_step, screen, code);
}

/// **Keep the screen an agent's step had on its terminal, where the step failed its run**
/// ([`amenbo_core::ops::automation_stop::keep_failed_screen`]) — asked as the terminal goes, by its
/// program ending ([`step_program_ended`]) or by the app ending it for a run that is over
/// (`crate::automation_watch`). `code` is what the program exited with where it ended by itself, and
/// `None` where the app is ending it. A step whose run did not fail keeps nothing, and only the log
/// hears of a write that did not go through: the terminal is going either way.
pub(crate) fn keep_failed_screen(run_step: i64, screen: &str, code: Option<i32>) {
    let kept = crate::commands::open_store().and_then(|mut store| {
        let kept = store.automation_keep_failed_screen(run_step, screen, code.map(i64::from))?;
        crate::delivery::drive(&store);
        Ok(kept)
    });
    match kept {
        Ok(true) => log::info!("kept the screen of step {run_step}, which failed its run"),
        Ok(false) => {}
        Err(e) => log::warn!("could not keep the screen of step {run_step}: {e:?}"),
    }
}

/// **The task one stretch of a run is working**, read off the ledger for the pane's header.
///
/// `None` where the execution belongs to no stretch — a run whose steps take no task at all — and
/// where the task itself has been deleted since the stretch opened, the column being nulled rather
/// than the row going with it (`automation_run_task.task_id`).
fn worked_task(
    store: &amenbo_core::Store,
    run_task_id: Option<i64>,
) -> Result<Option<AutomationRunTaskDto>, CmdError> {
    let Some(stretch_id) = run_task_id else { return Ok(None) };
    let conn = store.read_model().conn();
    let Some(stretch) = read::automation_run_task(conn, stretch_id)? else { return Ok(None) };
    let Some(task_id) = stretch.task_id else { return Ok(None) };
    Ok(read::task_title(conn, task_id)?.map(|title| AutomationRunTaskDto {
        id: task_id,
        r#ref: amenbo_core::idref::task(task_id),
        title,
        seq: stretch.seq,
    }))
}

/// **The task the round `stretch` was filed as when it failed**, with when it failed — the end the
/// stretch was closed with as the task was filed — and the seat it failed in, as written on it
/// ([`amenbo_core::model::AutomationRunTask::seat`]). Nothing where the round filed none, or the task
/// has since been deleted.
fn incident_of(
    store: &amenbo_core::Store,
    stretch: Option<&amenbo_core::model::AutomationRunTask>,
) -> Result<Option<AutomationRunIncidentDto>, CmdError> {
    let Some(round) = stretch else { return Ok(None) };
    let Some(id) = round.incident_task_id else { return Ok(None) };
    filed_as(store, id, round.ended_at, round.seat.and_then(|n| u32::try_from(n).ok()))
}

/// **The task `id` a failed round was filed as**, with when the round failed and the seat it failed in,
/// as each failed round names it. Nothing where the task has since been deleted.
fn filed_as(
    store: &amenbo_core::Store,
    id: i64,
    ended: Option<amenbo_core::time::Timestamp>,
    seat: Option<u32>,
) -> Result<Option<AutomationRunIncidentDto>, CmdError> {
    let conn = store.read_model().conn();
    let Some(task) = read::task(conn, id)? else { return Ok(None) };
    Ok(Some(AutomationRunIncidentDto {
        id,
        r#ref: amenbo_core::idref::task(id),
        title: task.title,
        role: task.role_id,
        person: task.role_id.is_none()
            && task.assignee_kind == Some(ActorKind::Human),
        at: ended.map(|at| at.to_rfc3339_z()),
        seat,
    }))
}

/// **The tasks one run's rounds passed to another role**, each with its task's reference and title, and
/// whether the round `now` — the one the run is in now — passed it.
fn passes_of(
    store: &amenbo_core::Store,
    run_id: i64,
    now: Option<i64>,
) -> Result<Vec<AutomationRunPassDto>, CmdError> {
    let conn = store.read_model().conn();
    let mut out = Vec::new();
    for pass in automation_run::passes_of_run(conn, run_id)? {
        let title = match pass.task_id {
            Some(id) => read::task_title(conn, id)?,
            None => None,
        };
        let task = pass.task_id.filter(|_| title.is_some());
        out.push(AutomationRunPassDto {
            from_role: pass.from_role_id,
            to_role: pass.to_role_id,
            task,
            task_ref: task.map(amenbo_core::idref::task),
            task_title: title,
            current: now == Some(pass.run_task_id),
        });
    }
    Ok(out)
}

/// **Force-cancel a run** — stop it now, whatever it is in the middle of (`AMB-D-1002`). What the
/// force-cancel of a running run presses, once the person has said yes to what it may leave behind.
/// Closing the pane a run is drawn in does not stop it: that press is offered only once the run is
/// over (`app/src/shell/TerminalPane.tsx`).
///
/// The cleanup is core's and is the same one every other stop goes through
/// ([`amenbo_core::ops::automation_stop::stop`]): the task the run was working goes to `todo`, and
/// a line on that task says the run is not coming back. The terminal
/// standing in the pane is this side's to end — it is a process this side started, and core has
/// no window to end one from. The look the press wakes ends it (`crate::automation_watch`).
///
/// **A run that is over already is not an error here.** The press is a person's, and between
/// the last step reporting and the press there is a window in which the run has finished on its own;
/// a refusal then would put a red sentence in front of somebody who did nothing wrong. What comes
/// back says whether this press was the one that stopped it.
///
/// **It acks [`RUNS_AND_TASKS_MOVED`]**, as every press on a run or a launch does: the screen that
/// pressed redraws on the ack rather than waiting for the change feed, which can arrive tens of
/// seconds late (`store-changed` rides on the file watcher). A press that stopped nothing acks all
/// the same — the picture it was pressed on is the one that is behind.
#[tauri::command]
pub fn automation_run_stop(run_id: i64) -> Result<RunStopAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    let stopped = stop_if_going(&mut store, run_id)?.is_some();
    crate::delivery::drive(&store);
    if stopped {
        crate::automation_watch::wake();
    }
    Ok(RunStopAck { stopped, ack: WriteAck::new(RUNS_AND_TASKS_MOVED) })
}

/// What a press on a run or a launch leaves stale: the run's rows, and the panes and launch state
/// drawn from them.
const RUNS_MOVED: &[&str] = &["automationRuns"];

/// What a press that ends a run leaves stale: [`RUNS_MOVED`], and the tasks — the task the run had
/// reserved goes back to `todo` and gains a line saying the run is not coming back.
const RUNS_AND_TASKS_MOVED: &[&str] = &["automationRuns", "tasks"];

/// **Cancel a paused run** ([`amenbo_core::ops::automation_stop::cancel`], `AMB-D-1002`). Nothing is
/// under way in a paused run, so it is `canceled` on the spot and there is no terminal to end.
/// Refused for a run that is not paused: a running one is paused first, or force-cancelled
/// ([`automation_run_stop`]).
///
/// Acks [`RUNS_AND_TASKS_MOVED`], for the reason [`automation_run_stop`] gives.
#[tauri::command]
pub fn automation_run_cancel(run_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_cancel(run_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_AND_TASKS_MOVED))
}

/// **Pause a launch** — every run of it still going settles at the end of the action under way, and the
/// watch starts no run in it until it is picked up again
/// ([`amenbo_core::ops::automation_stop::pause_launch`]). Acks [`RUNS_MOVED`], as
/// [`automation_run_pause`] does.
#[tauri::command]
pub fn automation_launch_pause(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_pause(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Pause a launch before each of its runs takes its next task**
/// ([`amenbo_core::ops::automation_stop::pause_launch_before_next_task`], `AMB-D-1019`).
#[tauri::command]
pub fn automation_launch_pause_before_next_task(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_pause_before_next_task(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Pick a paused launch up again** ([`amenbo_core::ops::automation_stop::resume_launch`]). Each run
/// is picked up as [`automation_run_resume`] picks one up, and the agents and models are asked the
/// same way; the steps are opened by the watch.
#[tauri::command]
pub fn automation_launch_resume(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    let startable = amenbo_core::wake::startable_ids(&store.config);
    let offered = crate::agent_models::offered_here();
    store.automation_launch_resume(launch_id, startable.as_deref(), &offered)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Cancel a paused launch** ([`amenbo_core::ops::automation_stop::cancel_launch`], `AMB-D-1002`).
/// Refused while a run of it is running: the launch is paused first, or stopped
/// ([`automation_launch_stop`]).
#[tauri::command]
pub fn automation_launch_cancel(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_cancel(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_AND_TASKS_MOVED))
}

/// **Stop a launch now** — the force-cancel of every run of it still going
/// ([`amenbo_core::ops::automation_stop::stop_launch`]). The terminals standing in their panes are ended
/// by the look the press wakes, as [`automation_run_stop`]'s are.
#[tauri::command]
pub fn automation_launch_stop(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_stop(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_AND_TASKS_MOVED))
}

/// **Stop a launch now, and switch off the triggers that lead to it**
/// ([`amenbo_core::ops::automation_stop::stop_launch_and_its_triggers`], `AMB-D-1275`) — "Stop" on the
/// question a launch's pane asks before it goes, with "Stop the triggers too" ticked. The launch stops
/// as [`automation_launch_stop`] stops it, and in the same write its automation's enabled triggers are
/// switched off, so the next one does not open a new launch and a new pane. The look the press wakes
/// reads the triggers afresh. Acks [`RUNS_AND_TASKS_MOVED`] and the automations, which the triggers
/// are a part of.
#[tauri::command]
pub fn automation_launch_stop_with_triggers(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_stop_with_triggers(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_TASKS_AND_TRIGGERS_MOVED))
}

/// What stopping a launch with its triggers leaves stale: [`RUNS_AND_TASKS_MOVED`], and the
/// automation whose triggers were switched off.
const RUNS_TASKS_AND_TRIGGERS_MOVED: &[&str] = &["automationRuns", "tasks", "automations"];

/// **The enabled triggers that lead to a launch** — those of the launch's automation
/// ([`amenbo_core::ops::automation_run::launch_triggers`]). What "Stop the triggers too (n)" counts on
/// the question a launch's pane asks before it goes, and what
/// [`automation_launch_stop_with_triggers`] switches off.
#[tauri::command]
pub fn automation_launch_triggers(launch_id: i64) -> Result<Vec<AutomationTriggerDto>, CmdError> {
    let store = open_store_read()?;
    Ok(store.automation_launch_triggers(launch_id)?.into_iter().map(AutomationTriggerDto::from).collect())
}

/// **Change how many are in one role for this launch alone**
/// ([`amenbo_core::ops::automation_run::launch_headcount_set`], `AMB-D-1123`). The definition is left
/// as it is. Core refuses a headcount outside 1 to the cap (`AMB-D-1124`) and a role the launch's
/// definition does not have. A raise is taken up by the watch's top-up, so the press wakes it; a cut
/// lets seats go as their tasks end. Acks [`RUNS_MOVED`], as [`automation_run_pause`] does.
#[tauri::command]
pub fn automation_launch_headcount_set(launch_id: i64, role_id: i64, headcount: u32) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_headcount_set(launch_id, role_id, headcount)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Put one role of this launch back at its definition's headcount**
/// ([`amenbo_core::ops::automation_run::launch_headcount_reset`]). The watch is woken for the seats a
/// return to a larger headcount opens.
#[tauri::command]
pub fn automation_launch_headcount_reset(launch_id: i64, role_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_headcount_reset(launch_id, role_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Change the most runs that go at once in this launch alone**, across its roles — `None` for no
/// limit ([`amenbo_core::ops::automation_run::launch_limit_set`], `AMB-D-1145`). The definition is left
/// as it is. Core refuses a limit outside 1 to the cap and a launch that has ended. A raise is taken up
/// by the watch's top-up, so the press wakes it; a cut lets runs go as their tasks end.
#[tauri::command]
pub fn automation_launch_limit_set(launch_id: i64, limit: Option<u32>) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_limit_set(launch_id, limit)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Put this launch back at its definition's run limit**
/// ([`amenbo_core::ops::automation_run::launch_limit_reset`]). The watch is woken for the room a return
/// to a larger limit opens.
#[tauri::command]
pub fn automation_launch_limit_reset(launch_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_limit_reset(launch_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Change the ranking of this launch's roles alone** — whether it is on, the order (every role of the
/// newest saved version by id, the top first), or both in one transaction, as the pane's "Apply" writes
/// what its menu was set to ([`amenbo_core::ops::automation_run::launch_priority_set`], `AMB-D-1267`).
/// `None` leaves that part as the launch holds it. The definition is left as it is: the menu's "Back to
/// the default" puts the definition's in the menu, and "Apply" writes it here like any other. Core
/// refuses an order that leaves a role out or names one twice, and a launch that has ended. The watch
/// is woken, as the role ranked higher takes the next seat.
#[tauri::command]
pub fn automation_launch_priority_set(
    launch_id: i64,
    on: Option<bool>,
    role_ids: Option<Vec<i64>>,
) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_priority_set(launch_id, on, role_ids.as_deref())?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Stop one role of a launch taking tasks once the task under way is done**
/// ([`amenbo_core::ops::automation_stop::hold_launch_role`]). Its runs waiting to take a task end on the
/// spot; the watch is woken to settle them. A role is held apart from the whole launch's pause before
/// the next task (`AMB-D-1019`), so core refuses it while the whole launch is paused, and for a launch
/// that has ended.
#[tauri::command]
pub fn automation_launch_role_hold(launch_id: i64, role_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_role_hold(launch_id, role_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// **Take one held role of a launch up again** ([`amenbo_core::ops::automation_stop::release_launch_role`]).
/// Its empty seats are filled by the watch's top-up, so the press wakes it. Refused as
/// [`automation_launch_role_hold`] is.
#[tauri::command]
pub fn automation_launch_role_release(launch_id: i64, role_id: i64) -> Result<WriteAck, CmdError> {
    let mut store = crate::commands::open_store()?;
    store.automation_launch_role_release(launch_id, role_id)?;
    crate::delivery::drive(&store);
    crate::automation_watch::wake();
    Ok(WriteAck::new(RUNS_MOVED))
}

/// The half of the stop that has no window in it: stop the run where it is still going, and answer
/// `None` where there was nothing to stop. Split out so the "already over" arm can be tested without
/// an app to hand ([`automation_run_stop`] is the whole of it).
fn stop_if_going(
    store: &mut amenbo_core::Store,
    run_id: i64,
) -> Result<Option<Ended>, CmdError> {
    let going = match read::automation_run(store.read_model().conn(), run_id)? {
        Some(run) => {
            matches!(run.status, AutomationRunStatus::Running | AutomationRunStatus::Paused)
        }
        // A run nobody can find is one nothing can be stopped about, and the pane is going either
        // way. Saying so is the whole of what is left to do.
        None => false,
    };
    if !going {
        return Ok(None);
    }
    Ok(Some(store.automation_stop(run_id, Ending::Canceled)?))
}

// ───────────────────────────── shaping ─────────────────────────────
//
// Core resolves (amenbo_core::ops::automation_view); what is left here is naming. Nothing below
// reads the store — a DTO is the same rows under the names a screen draws them by.

/// **Who works each placement and carries out each step** — core's answers, read beside the view and
/// handed to [`detail_dto`] so the shaping below reads no store.
struct Who {
    /// Keyed by (placement, step) ([`automation_run::carriers`]).
    carriers: BTreeMap<(i64, i64), Carrier>,
    /// Placement id → the role whose round reaches it ([`automation_run::rounds_by_placement`]).
    rounds: BTreeMap<i64, i64>,
    /// What each role's round files for another role ([`automation_run::passes_by_role`]).
    passes: Vec<automation_run::RolePass>,
    /// Task id → title, for the task each of `passes` last passed on that is still there.
    passed_titles: BTreeMap<i64, String>,
}

/// One automation's whole definition, under the names the build screen draws it by.
fn detail_dto(
    view: automation_view::AutomationView,
    held_by: Vec<AutomationRunCardDto>,
    save_blocks: &[Unmet],
    mut who: Who,
    default_agent: Option<String>,
) -> AutomationDetailDto {
    let names = exit_names(view.placements.iter().flat_map(|p| p.exits.iter()));
    let wires = view.wires.iter().map(|w| wire_dto(w, &names, |id| view.port_name(id))).collect();
    let a = view.automation;
    // What the build screen labels a task a role passes on by before a run has passed one from there:
    // the action standing on the spot that files it.
    let spot_names: BTreeMap<i64, String> = view
        .placements
        .iter()
        .map(|p| (p.placement.id, p.action.as_ref().map(|one| one.name.clone()).unwrap_or_default()))
        .collect();
    let roles = view
        .roles
        .into_iter()
        .map(|role| {
            let saved_headcount = view.saved_headcounts.get(&role.id).copied();
            role_dto(role, saved_headcount, &who.passes, &spot_names, &who.passed_titles)
        })
        .collect();
    AutomationDetailDto {
        id: a.id,
        project_id: a.project_id,
        name: a.name,
        notes: a.notes,
        archived: a.archived,
        triggers: a.triggers.into_iter().map(Into::into).collect(),
        failures_to: a.failures_to.map(Into::into),
        failure_values: a.failure_values.iter().map(|value| value.value_id).collect(),
        edges: view.edges.into_iter().map(|e| edge_dto(e, &names)).collect(),
        wires,
        roles,
        max_headcount: amenbo_core::model::MAX_ROLE_HEADCOUNT,
        run_limit: a.run_limit,
        saved_run_limit: view.saved_run_limit,
        max_run_limit: amenbo_core::model::MAX_RUN_LIMIT,
        prioritized: a.prioritized,
        placements: view.placements.into_iter().map(|p| placement_dto(p, &mut who)).collect(),
        held_by,
        saved: view.saved.map(saved_dto),
        unsaved: view.unsaved,
        unsaved_roles: view.unsaved_parts.roles,
        unsaved_whole: view.unsaved_parts.whole,
        save_blocks: save_blocks.iter().map(block_dto).collect(),
        default_agent,
    }
}

/// The newest saved version, as the build screen's head names it.
fn saved_dto(saved: automation_view::SavedVersion) -> AutomationSavedDto {
    AutomationSavedDto { version: saved.version, saved_at: saved.saved_at.to_rfc3339_z() }
}

/// One library action's whole definition, under the names the action build screen draws it by.
fn action_detail_dto(
    view: automation_view::ActionView,
    held_by: Vec<AutomationRunCardDto>,
    placed_on: Vec<AutomationPlacedOnDto>,
    save_blocks: &[Unmet],
) -> AutomationActionDetailDto {
    let names = exit_names(view.steps.iter().flat_map(|s| s.exits.iter()).chain(view.exits.iter()));
    let wires = view.wires.iter().map(|w| wire_dto(w, &names, |id| view.port_name(id))).collect();
    let action = view.action;
    AutomationActionDetailDto {
        id: action.id,
        name: action.name,
        note: action.note,
        global: action.project_id.is_none(),
        builtin: action.builtin,
        draft: action.draft,
        one_at_a_time: action.one_at_a_time,
        used_by: view.used_by,
        entry_step_id: action.entry_step_id,
        steps: view.steps.into_iter().map(step_dto).collect(),
        edges: view.edges.into_iter().map(|e| edge_dto(e, &names)).collect(),
        wires,
        exits: view.exits.into_iter().map(exit_dto).collect(),
        inputs: view.inputs.into_iter().map(port_dto).collect(),
        settings: view.settings.into_iter().map(cfg_dto).collect(),
        held_by,
        placed_on,
        saved: view.saved.map(saved_dto),
        unsaved: view.unsaved,
        save_blocks: save_blocks.iter().map(block_dto).collect(),
    }
}

/// One step of an action: the terminal it stands up, and what it declares inside the picture.
fn step_dto(view: automation_view::StepView) -> AutomationStepDto {
    let step = view.step;
    AutomationStepDto {
        id: step.id,
        name: step.name,
        prompt: step.prompt,
        interactive: step.interactive,
        work_dir_ref: step.work_dir_ref,
        script: step.script.map(Into::into),
        report_to_task: step.report_to_task,
        show_history: step.show_history,
        show_notes: step.show_notes,
        show_decisions: step.show_decisions,
        show_comments: step.show_comments,
        clean_room: step.clean_room,
        exits: view.exits.into_iter().map(|e| step_exit_dto(e, &view.inputs, &view.files)).collect(),
        inputs: view.inputs.into_iter().map(port_dto).collect(),
        files: view
            .files
            .into_iter()
            .map(|file| AutomationStepFileDto {
                id: file.id,
                name: file.name,
                path: file.path,
                room_path: file.room_path,
            })
            .collect(),
        mcp: view.mcp.into_iter().map(step_mcp_dto).collect(),
    }
}

/// **The name of every way out a picture's lines can be keyed to**, by the row's id. A line keys its way
/// out (`AMB-D-961`), and a screen draws it by the name the way out carries now — which is what keeps
/// a renamed way out's lines on it on screen as in the store.
fn exit_names<'a>(
    exits: impl Iterator<Item = &'a automation_view::ExitView>,
) -> std::collections::HashMap<i64, String> {
    exits.map(|e| (e.exit.id, e.exit.name.clone())).collect()
}

/// The name a line's way out carries, `None` where the line keys none, or one no longer there.
fn exit_name(names: &std::collections::HashMap<i64, String>, id: Option<i64>) -> Option<String> {
    id.and_then(|id| names.get(&id).cloned())
}

/// One line of either picture. Which boxes its two ends name is the picture it came in.
fn edge_dto(edge: AutomationEdge, names: &std::collections::HashMap<i64, String>) -> AutomationEdgeDto {
    AutomationEdgeDto {
        id: edge.id,
        from_id: edge.from_id,
        // A line is taken off with the way out it keys, so the name is always there to read.
        exit_name: exit_name(names, Some(edge.exit_id)).unwrap_or_default(),
        to_id: edge.to_id,
        ends: edge.ends.as_str(),
        exit_to: exit_name(names, edge.exit_to_id),
        max_times: edge.max_times,
    }
}

/// One wire of either picture, read the way [`edge_dto`] reads a line.
///
/// Its two ports are keyed as its way out is (`AMB-D-961`), and drawn by the names they carry now — which
/// is what keeps a renamed port's wires on it on screen as in the store.
fn wire_dto<'a>(
    wire: &AutomationWire,
    names: &std::collections::HashMap<i64, String>,
    port_name: impl Fn(i64) -> Option<&'a str>,
) -> AutomationWireDto {
    AutomationWireDto {
        id: wire.id,
        from_id: wire.from_id,
        from_exit_name: exit_name(names, wire.from_exit_id),
        from_port_name: port_name(wire.from_port_id).unwrap_or_default().to_string(),
        to_id: wire.to_id,
        to_port_name: port_name(wire.to_port_id).unwrap_or_default().to_string(),
    }
}

/// One spot on the picture: the action standing there, and the step it opens first flattened onto it
/// so the panel writes through one shape.
///
/// **Flattened because an action opens one step today.** Drawing the whole column inside an action is
/// its own screen's (`AMB-T-5315`); until there is one, a spot reads exactly as the step it was folded
/// out of did.
fn placement_dto(view: automation_view::PlacementView, who: &mut Who) -> AutomationPlacementDto {
    let placement = view.placement;
    let action = view.action;
    let opens = view.entry_step;
    let never_leaves_by = action.as_ref().and_then(|one| one.builtin.as_deref()).and_then(|key| {
        automation_builtin::never_leaves_by(key, |setting| {
            view.settings.iter().find(|cfg| cfg.name == setting).and_then(|cfg| cfg.value.as_deref())
        })
    });
    AutomationPlacementDto {
        id: placement.id,
        name: action.as_ref().map(|one| one.name.clone()).unwrap_or_default(),
        action_id: placement.action_id,
        role_id: who.rounds.get(&placement.id).copied(),
        global: action.as_ref().is_some_and(|one| one.project_id.is_none()),
        builtin: action.as_ref().and_then(|one| one.builtin.clone()),
        draft: action.as_ref().is_some_and(|one| one.draft),
        version: view.version,
        latest_version: view.latest_version,
        never_leaves_by: never_leaves_by.map(str::to_string),
        step_id: opens.as_ref().map(|s| s.id),
        prompt: opens.as_ref().map(|s| s.prompt.clone()).unwrap_or_default(),
        interactive: opens.as_ref().is_some_and(|s| s.interactive),
        work_dir_ref: opens.as_ref().and_then(|s| s.work_dir_ref.clone()),
        report_to_task: opens.as_ref().is_some_and(|s| s.report_to_task),
        show_history: opens.as_ref().map_or(true, |s| s.show_history),
        show_notes: opens.as_ref().map_or(true, |s| s.show_notes),
        show_decisions: opens.as_ref().map_or(true, |s| s.show_decisions),
        show_comments: opens.as_ref().map_or(true, |s| s.show_comments),
        exits: view.exits.into_iter().map(exit_dto).collect(),
        inputs: view.inputs.into_iter().map(port_dto).collect(),
        settings: view.settings.into_iter().map(cfg_dto).collect(),
        steps: view
            .steps
            .into_iter()
            .map(|one| AutomationPlacementStepDto {
                carrier: who.carriers.remove(&(placement.id, one.step.id)).map(carrier_dto),
                step_id: one.step.id,
                name: one.step.name,
                interactive: one.step.interactive,
                script: one.step.script.is_some(),
                builtin: one.step.builtin.is_some(),
                clean_room: one.step.clean_room,
                agent: one.chosen.as_ref().map(|c| c.agent.clone()),
                model: one.chosen.and_then(|c| c.model),
            })
            .collect(),
    }
}

fn role_dto(
    role: AutomationRole,
    saved_headcount: Option<u32>,
    passes: &[automation_run::RolePass],
    spot_names: &BTreeMap<i64, String>,
    passed_titles: &BTreeMap<i64, String>,
) -> AutomationRoleDto {
    let passes = passes
        .iter()
        .filter(|pass| pass.from_role_id == role.id)
        .map(|pass| {
            let last = pass.last_task_id.and_then(|task| passed_titles.get(&task).map(|title| (task, title)));
            AutomationRolePassDto {
                to_role: pass.to_role_id,
                placement: pass.placement_id,
                name: spot_names.get(&pass.placement_id).cloned().unwrap_or_default(),
                depends: pass.depends,
                task_ref: last.map(|(task, _)| amenbo_core::idref::task(task)),
                task_title: last.map(|(_, title)| title.clone()),
            }
        })
        .collect();
    AutomationRoleDto {
        id: role.id,
        name: role.name,
        headcount: role.headcount,
        saved_headcount,
        starts_by: role.starts_by.as_str().to_string(),
        icon: role.icon,
        entry_placement_id: role.entry_placement_id,
        agent: role.agent,
        model: role.model,
        priority: role.priority,
        passes,
    }
}

fn carrier_dto(carrier: Carrier) -> AutomationCarrierDto {
    AutomationCarrierDto {
        agent: carrier.agent,
        model: carrier.model,
        chosen_at: carrier.at.into(),
        agent_by_step: carrier.agent_by_step,
        model_by_step: carrier.model_by_step,
    }
}

fn exit_dto(view: automation_view::ExitView) -> AutomationExitDto {
    AutomationExitDto {
        id: view.exit.id,
        name: view.exit.name,
        outputs: view.outputs.into_iter().map(port_dto).collect(),
    }
}

/// A way out of a step, its outputs telling which file of the clean room each rewrites by the name of
/// the step's input or of the file the step is handed.
fn step_exit_dto(
    view: automation_view::ExitView,
    inputs: &[AutomationPort],
    files: &[AutomationStepFile],
) -> AutomationExitDto {
    AutomationExitDto {
        id: view.exit.id,
        name: view.exit.name,
        outputs: view
            .outputs
            .into_iter()
            .map(|port| {
                let rewrites = port.rewrites.and_then(|r| rewrite_dto(r, inputs, files));
                AutomationPortDto { rewrites, ..port_dto(port) }
            })
            .collect(),
    }
}

/// The name of the input or of the file a [`AutomationRewrite`] names, `None` where the step has
/// neither by its id.
fn rewrite_dto(
    rewrite: AutomationRewrite,
    inputs: &[AutomationPort],
    files: &[AutomationStepFile],
) -> Option<AutomationRewriteDto> {
    let name = match rewrite {
        AutomationRewrite::Input(id) => inputs.iter().find(|p| p.id == id).map(|p| p.name.clone()),
        AutomationRewrite::File(id) => files.iter().find(|f| f.id == id).map(|f| f.name.clone()),
    }?;
    Some(AutomationRewriteDto { kind: rewrite.kind_str(), name })
}

fn port_dto(port: AutomationPort) -> AutomationPortDto {
    AutomationPortDto {
        name: port.name,
        kind: port.kind.as_str(),
        required: port.required,
        place_at: port.place_at,
        ext: port.ext,
        fills: port.fills.map(|fill| fill.as_str()),
        room_path: port.room_path,
        rewrites: None,
    }
}

fn step_mcp_dto(server: AutomationStepMcp) -> AutomationStepMcpDto {
    AutomationStepMcpDto {
        id: server.id,
        name: server.name,
        command: server.command,
        args: server.args,
        tools: server.tools,
    }
}

fn cfg_dto(cfg: AutomationCfg) -> AutomationCfgDto {
    AutomationCfgDto {
        name: cfg.name,
        kind: cfg.kind.as_str(),
        required: cfg.required,
        options: cfg.options,
        value: cfg.value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::env_guard;
    use crate::dto::{AutomationTriggerDto, AutomationTriggerWhenDto};

    /// **A script step is waited for while its thread holds it, and not once the thread is gone** — a
    /// panic on it included — so the watch can tell one nobody waits for (`script_left`).
    #[test]
    fn a_script_step_is_waited_for_until_its_thread_ends() {
        let id = -4_242;
        let waited = WaitedFor::start(id);
        assert!(waited_for().contains(&id));
        drop(waited);
        assert!(!waited_for().contains(&id));

        let waited = WaitedFor::start(id);
        let ended = std::thread::spawn(move || {
            let _waited = waited;
            if id < 0 {
                panic!("the thread fell over");
            }
        })
        .join();
        assert!(ended.is_err());
        assert!(!waited_for().contains(&id), "a panic lets go too");
    }

    /// **A script step just opened is not taken for one nobody waits for** (`UNWAITED_AFTER`): its row is
    /// committed a moment before its thread says it waits for it. One opened after now — a clock gone
    /// back — is not taken either.
    #[test]
    fn a_script_step_just_opened_is_not_taken_for_one_nobody_waits_for() {
        use amenbo_core::time::Timestamp;
        let now = Timestamp::now();
        let before = |secs: i64| Timestamp(now.0 - chrono::Duration::seconds(secs));
        assert!(unwaited_too_soon(now, now));
        assert!(unwaited_too_soon(before(9), now));
        assert!(!unwaited_too_soon(before(10), now));
        assert!(!unwaited_too_soon(before(3_600), now));
        assert!(unwaited_too_soon(Timestamp(now.0 + chrono::Duration::seconds(5)), now));
    }

    /// **A press on a pane is never a refusal.** Closing a run's pane is a person being rid of the
    /// pane, and between the last step reporting and the press there is a window in which the run
    /// ended on its own — so a run that is over, or one whose rows are gone entirely, answers `false`
    /// rather than putting a red sentence in front of somebody who did nothing wrong.
    ///
    /// Both facts come out of the same door: what is refused by core is the stop
    /// ([`amenbo_core::ops::automation_stop::stop`], whose own cases cover the states), and what is
    /// answered here is whether this press was the one that stopped it.
    #[test]
    fn stopping_a_run_that_is_not_there_is_answered_rather_than_refused() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-stop-gone");
        std::env::set_var("AMENBO_HOME", &tmp);
        amenbo_core::Store::open().unwrap();

        let mut store = crate::commands::open_store().expect("the store");
        assert!(stop_if_going(&mut store, 404)
            .expect("a run nobody can find is not an error")
            .is_none());
    }

    /// **A press that writes through its own open store still carries the write out** — these commands
    /// do not come through `commands::with_store_mut`, so without their own drive what committed would
    /// wait for the next write to reach the Viewer and the senders.
    #[test]
    fn a_run_press_drives_what_committed() {
        use amenbo_core::outbox_drive::persisted_cursor;
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-stop-drives");
        std::env::set_var("AMENBO_HOME", &tmp);
        let mut store = amenbo_core::Store::open().unwrap();
        let task = store
            .add_task(amenbo_core::ops::task::NewTask {
                title: "Fix the build".into(),
                project_id: None,
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: Some(ActorKind::Human),
                at_binding_id: None,
                role_id: None,
                made_in_run_step_id: None,
                made_in: None,
            })
            .unwrap();
        store.finish_task_creation(task.id, ActorKind::Human).unwrap();
        let before = persisted_cursor(store.read_model()).unwrap();
        drop(store);

        let answer = automation_run_stop(404).expect("a run nobody can find is not an error");
        assert!(!answer.stopped);
        assert_eq!(answer.ack.scopes, RUNS_AND_TASKS_MOVED, "the press acks all the same");

        let store = crate::commands::open_store().expect("the store");
        assert!(
            persisted_cursor(store.read_model()).unwrap() > before,
            "the press walked the cursor past what was waiting"
        );
    }

    /// **A store with no launch answers no launch to stand a pane for**, rather than refusing: the
    /// workspace reads this on every way in, before anything has ever been launched.
    #[test]
    fn a_store_with_no_launch_has_no_live_launch() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-launches-live");
        std::env::set_var("AMENBO_HOME", &tmp);
        amenbo_core::Store::open().unwrap();

        assert!(automation_launches_live().expect("read").is_empty());
    }

    /// **A run stopped has nothing for a face coming up to stand on**, however it was stopped; a
    /// paused one does, since it may be taken up again. A run the store no longer has is left out
    /// with the ones that are over.
    #[test]
    fn only_runs_running_or_paused_still_stand() {
        let statuses: HashMap<i64, AutomationRunStatus> = HashMap::from([
            (1, AutomationRunStatus::Running),
            (2, AutomationRunStatus::Paused),
            (3, AutomationRunStatus::Completed),
            (4, AutomationRunStatus::Failed),
            (5, AutomationRunStatus::Canceled),
        ]);
        let live = runs_still_standing(1..=6, |run| Ok(statuses.get(&run).copied()))
            .expect("nothing to fail");
        assert_eq!(live, HashSet::from([1, 2]));
    }

    /// **What holds tasks back reaches the GUI as core counted it** (`AMB-D-999`): the value with its
    /// axis's id and how many it holds, the count of tasks, and the first start day as `YYYY-MM-DD`. A
    /// role of a launch with nothing held back leaves it out.
    #[test]
    fn what_holds_tasks_back_is_handed_on_as_counted() {
        let held = automation_builtin::HeldBack {
            tasks: 3,
            values: vec![automation_builtin::HeldByValue {
                dimension_id: 4,
                axis: "Release".into(),
                value: "v1".into(),
                count: 2,
            }],
            blockers: vec![automation_builtin::HeldByRecord { id: 9, title: "the part before".into(), count: 1 }],
            decisions: Vec::new(),
            not_started: 1,
            first_start: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).map(amenbo_core::model::Schedule::Day),
            drafts: 0,
            awaits_person: 2,
        };
        assert_eq!(
            serde_json::to_value(held_back_dto(2, held)).expect("json"),
            serde_json::json!({
                "project": 2,
                "tasks": 3,
                "values": [{ "dimensionId": 4, "axis": "Release", "value": "v1", "count": 2 }],
                "blockers": [{ "id": 9, "title": "the part before", "count": 1 }],
                "decisions": [],
                "notStarted": 1,
                "firstStart": { "kind": "day", "day": "2026-12-01" },
                "drafts": 0,
            }),
        );
        // A first start at an instant is handed on to the instant, not rounded to the day it falls on.
        let at = amenbo_core::time::Timestamp::parse_rfc3339("2026-12-01T05:00:00Z").expect("instant");
        let held = automation_builtin::HeldBack {
            tasks: 1,
            not_started: 1,
            first_start: Some(amenbo_core::model::Schedule::At(at)),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(held_back_dto(2, held)).expect("json")["firstStart"],
            serde_json::json!({ "kind": "at", "at": "2026-12-01T05:00:00Z" }),
        );

        let role = |held_back: Option<AutomationHeldBackDto>| {
            let dto = AutomationLaunchRoleStateDto {
                role: 1,
                name: "Build".into(),
                icon: None,
                defined: 1,
                headcount: 1,
                under_way: 0,
                to_let_go: 0,
                held: false,
                runs: Vec::new(),
                waiting: 0,
                first_waiting: Vec::new(),
                held_back,
                awaits_person: None,
                at_run_limit: false,
                priority: 1,
            };
            serde_json::to_value(dto).expect("json")
        };
        assert!(role(None).get("heldBack").is_none(), "nothing held back is left out");
        let named = role(Some(held_back_dto(2, automation_builtin::HeldBack { tasks: 1, ..Default::default() })));
        assert_eq!(named["heldBack"]["tasks"], 1);
    }

    /// **A step's event names the launch its run belongs to**, for the window to find that launch's
    /// pane by it. A run that belongs to none — written before launches were kept — leaves it out.
    #[test]
    fn a_step_event_names_the_launch_of_its_run() {
        let json = |launch: Option<i64>| {
            let run =
                amenbo_core::model::AutomationRun { id: 7, project_id: 1, launch_id: launch, ..Default::default() };
            let dto = AutomationStepOpenDto {
                run: run.id,
                project: run.project_id,
                launch: run.launch_id,
                step: None,
                builtin: None,
                session: None,
                missing: Vec::new(),
            };
            serde_json::to_value(dto).expect("json")
        };
        assert_eq!(json(Some(3)), serde_json::json!({ "run": 7, "project": 1, "launch": 3, "missing": [] }));
        assert_eq!(json(None), serde_json::json!({ "run": 7, "project": 1, "missing": [] }));
    }

    /// **Where a step's agent was chosen goes out as a bare value** (`AMB-D-396`): its kind, and the
    /// role's id where a role was fallen back to — the words are the GUI's to put on it.
    #[test]
    fn where_a_carrier_was_chosen_goes_out_as_its_kind_and_role() {
        use amenbo_core::ops::automation_run::ChosenAt;
        let json = |at: ChosenAt| {
            let carrier =
                Carrier { agent: "claude".into(), model: None, at, agent_by_step: false, model_by_step: false };
            serde_json::to_value(carrier_dto(carrier)).expect("json")
        };
        assert_eq!(
            json(ChosenAt::Step),
            serde_json::json!({
                "agent": "claude",
                "chosenAt": { "kind": "step" },
                "agentByStep": false,
                "modelByStep": false,
            }),
        );
        assert_eq!(
            json(ChosenAt::Role { role_id: 7 }),
            serde_json::json!({
                "agent": "claude",
                "chosenAt": { "kind": "role", "roleId": 7 },
                "agentByStep": false,
                "modelByStep": false,
            }),
        );
        assert_eq!(json(ChosenAt::Amenbo)["chosenAt"], serde_json::json!({ "kind": "amenbo" }));
    }

    /// **A row of the history is read off the run's row alone** — how it ended, why, and who saw it
    /// fail go out as the row says them, and the step, its action and spot, how far in, and the steps
    /// that kept their report off a closed task go out empty: what an ended run did step by step is
    /// read in its log.
    #[test]
    fn a_history_card_is_read_off_the_runs_row_alone() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-history-card");
        std::env::set_var("AMENBO_HOME", &tmp);
        let store = amenbo_core::Store::open().unwrap();
        let at = |s: &str| amenbo_core::time::Timestamp::parse_rfc3339(s).expect("a time");
        let run = amenbo_core::model::AutomationRun {
            id: 404,
            automation_id: 7,
            project_id: 1,
            launch_id: Some(3),
            status: AutomationRunStatus::Failed,
            stopped_reason: Some(amenbo_core::model::AutomationStoppedReason::Crashed),
            started_at: Some(at("2026-11-08T05:00:00Z")),
            ended_at: Some(at("2026-11-08T05:05:00Z")),
            acknowledged_at: Some(at("2026-11-08T06:00:00Z")),
            acknowledged_by_kind: Some(ActorKind::Ai),
            automation_version: Some(4),
            ..Default::default()
        };

        let card = history_card(&store, run).expect("the card");
        assert_eq!(card.version, Some(4), "the version it ended on, off the run's row");
        assert_eq!(card.run, 404);
        assert_eq!(card.launch, Some(3));
        assert_eq!(card.status, "failed");
        assert_eq!(card.stopped_reason, Some("crashed"));
        assert_eq!(card.ended_at.as_deref(), Some("2026-11-08T05:05:00Z"));
        assert!(card.acknowledged);
        assert_eq!(card.acknowledged_by, Some("ai"));
        assert!(card.step_name.is_none() && card.action_name.is_none() && card.builtin.is_none());
        assert!(card.placement.is_none() && card.exit_name.is_none());
        assert_eq!(card.steps_done, 0);
        assert!(card.report_withheld.is_empty());
        assert!(!card.interactive && !card.waiting && !card.waits_for_room);
    }

    /// **A run's card names the version off the run, and its step off the step** (`AMB-D-1219`) —
    /// the run has moved on to version 3 at its entry while its last step still names version 2. The
    /// card says 3, which no step of it has run yet, and still numbers the step by the spot the step
    /// names, though version 2 can no longer be read to name the step.
    #[test]
    fn a_run_card_reads_its_version_off_the_run_and_its_spot_off_the_step() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-run-card-version");
        std::env::set_var("AMENBO_HOME", &tmp);
        drop(amenbo_core::Store::open().unwrap());
        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let conn = rusqlite::Connection::open(&paths.store_file).unwrap();
        conn.execute_batch(
            "BEGIN;
             INSERT INTO project (id, name, default_view) VALUES (911, 'Alice', 'list');
             INSERT INTO automation (id, project_id, name) VALUES (911, 911, 'Build');
             INSERT INTO automation_run
                 (id, automation_id, project_id, status, stopped_reason, started_at, ended_at, automation_version)
                 VALUES (911, 911, 911, 'failed', 'crashed', '2026-11-08T05:00:00Z', '2026-11-08T05:05:00Z', 3);
             INSERT INTO automation_run_step
                 (id, run_id, seq, status, started_at, ended_at, automation_version, placement_id, step_id)
                 VALUES (9110, 911, 1, 'failed', '2026-11-08T05:01:00Z', '2026-11-08T05:05:00Z', 2, 77, 5);
             UPDATE project SET created_at = '2026-11-08T04:00:00Z', updated_at = '2026-11-08T04:00:00Z';
             UPDATE automation SET created_at = '2026-11-08T04:00:00Z', updated_at = '2026-11-08T04:00:00Z';
             UPDATE automation_run SET created_at = started_at, updated_at = started_at;
             UPDATE automation_run_step SET created_at = started_at, updated_at = started_at;
             COMMIT;",
        )
        .unwrap();
        drop(conn);

        let store = amenbo_core::Store::open().unwrap();
        let card = run_cards(&store, vec![911]).expect("the card").pop().expect("run 911 is read");
        assert_eq!(card.version, Some(3), "the version the run points at, not the one its step ran");
        assert_eq!(card.placement, Some(77), "the spot the step names");
        assert_eq!(card.steps_done, 1);
        assert!(card.step_name.is_none(), "version 2 is not saved here, so the step has no name to give");
        assert_eq!(card.automation_name, "Build");
    }

    /// **The history tab reads a store whose ended runs have let go of their steps** — the shape v148
    /// leaves: the run's row, its rounds and what they passed on, and no step and no value. Each card
    /// still says how the run ended, who saw it fail, the task it was on, the task its failed round was
    /// filed as and what it passed on, newest first; a failure nobody has seen and a run still going stay
    /// off it (`AMB-D-955`).
    #[test]
    fn the_history_tab_reads_runs_that_have_let_go_of_their_steps() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-history-after-v148");
        std::env::set_var("AMENBO_HOME", &tmp);
        drop(amenbo_core::Store::open().unwrap());
        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let conn = rusqlite::Connection::open(&paths.store_file).unwrap();
        conn.execute_batch(
            "BEGIN;
             INSERT INTO project (id, name, default_view) VALUES (901, 'Alice', 'list');
             INSERT INTO automation (id, project_id, name) VALUES (901, 901, 'Build');
             INSERT INTO task (id, title, subtype, status, project_id) VALUES
                 (901, 'Fix the build', 'default', 'todo', 901),
                 (902, 'The build fell', 'default', 'todo', 901),
                 (903, 'Write the notes', 'default', 'todo', 901);
             INSERT INTO automation_run
                 (id, automation_id, project_id, status, stopped_reason, started_at, ended_at,
                  acknowledged_at, acknowledged_by_kind) VALUES
                 (901, 901, 901, 'completed', NULL, '2026-11-08T05:00:00Z', '2026-11-08T05:05:00Z', NULL, NULL),
                 (902, 901, 901, 'failed', 'crashed', '2026-11-08T06:00:00Z', '2026-11-08T06:05:00Z',
                  '2026-11-08T07:00:00Z', 'human'),
                 (903, 901, 901, 'canceled', NULL, '2026-11-08T08:00:00Z', '2026-11-08T08:05:00Z', NULL, NULL),
                 (904, 901, 901, 'failed', 'crashed', '2026-11-08T09:00:00Z', '2026-11-08T09:05:00Z', NULL, NULL),
                 (905, 901, 901, 'running', NULL, '2026-11-08T10:00:00Z', NULL, NULL, NULL);
             INSERT INTO automation_run_task (id, run_id, seq, task_id, ended_at, incident_task_id) VALUES
                 (9010, 901, 1, 903, '2026-11-08T05:02:00Z', NULL),
                 (9011, 901, 2, 901, '2026-11-08T05:05:00Z', NULL),
                 (9020, 902, 1, 901, '2026-11-08T06:05:00Z', 902);
             INSERT INTO automation_run_pass (id, run_id, run_task_id, task_id) VALUES
                 (1, 901, 9010, 903), (2, 901, 9011, 902);
             UPDATE project SET created_at = '2026-11-08T04:00:00Z', updated_at = '2026-11-08T04:00:00Z';
             UPDATE automation SET created_at = '2026-11-08T04:00:00Z', updated_at = '2026-11-08T04:00:00Z';
             UPDATE task SET created_at = '2026-11-08T04:00:00Z', updated_at = '2026-11-08T04:00:00Z';
             UPDATE automation_run SET created_at = started_at, updated_at = started_at;
             UPDATE automation_run_task SET created_at = ended_at, updated_at = ended_at;
             UPDATE automation_run_pass SET created_at = '2026-11-08T05:05:00Z', updated_at = '2026-11-08T05:05:00Z';
             COMMIT;",
        )
        .unwrap();
        let none_of = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
        };
        for table in ["automation_run_step", "automation_run_value"] {
            assert_eq!(none_of(table), 0, "{table} holds nothing, as after v148");
        }

        let page = automation_history_page(None, None, 0).expect("the history reads");
        assert_eq!(page.total, 3, "the unseen failure and the run going are not history");
        assert_eq!(
            (page.by_ending.completed, page.by_ending.failed, page.by_ending.canceled),
            (1, 1, 1),
        );
        assert_eq!(page.runs.iter().map(|card| card.run).collect::<Vec<_>>(), [903, 902, 901], "newest first");
        for card in &page.runs {
            assert_eq!(card.project_name, "Alice");
            assert_eq!(card.automation_name, "Build");
            assert!(card.step_name.is_none() && card.action_name.is_none() && card.builtin.is_none());
            assert!(card.placement.is_none() && card.exit_name.is_none() && card.version.is_none());
            assert_eq!(card.steps_done, 0);
            assert!(card.report_withheld.is_empty());
        }

        let canceled = &page.runs[0];
        assert_eq!(canceled.status, "canceled");
        assert!(canceled.task.is_none(), "a run that took no task is on none");
        assert!(canceled.passes.is_empty());

        let failed = &page.runs[1];
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.stopped_reason, Some("crashed"));
        assert_eq!(failed.ended_at.as_deref(), Some("2026-11-08T06:05:00Z"));
        assert!(failed.acknowledged);
        assert_eq!(failed.acknowledged_by, Some("human"));
        let task = failed.task.as_ref().expect("the task it was on");
        assert_eq!((task.id, task.title.as_str(), task.seq), (901, "Fix the build", 1));
        assert_eq!(task.r#ref, amenbo_core::idref::task(901));
        let incident = failed.incident.as_ref().expect("the task its failed round was filed as");
        assert_eq!((incident.id, incident.title.as_str()), (902, "The build fell"));
        assert_eq!(incident.at.as_deref(), Some("2026-11-08T06:05:00Z"));

        let completed = &page.runs[2];
        assert_eq!(completed.status, "completed");
        assert!(!completed.acknowledged && completed.acknowledged_by.is_none());
        let task = completed.task.as_ref().expect("the task of its last round");
        assert_eq!((task.id, task.seq), (901, 2));
        assert!(completed.incident.is_none());
        let passed: Vec<_> =
            completed.passes.iter().map(|pass| (pass.task, pass.task_title.as_deref(), pass.current)).collect();
        assert_eq!(passed, [(Some(903), Some("Write the notes"), false), (Some(902), Some("The build fell"), true)]);

        let only_failed = automation_history_page(Some("failed".into()), None, 0).expect("narrowed");
        assert_eq!(only_failed.total, 1);
        assert_eq!(only_failed.runs.iter().map(|card| card.run).collect::<Vec<_>>(), [902]);
        let in_project = automation_history_page(None, Some(901), 0).expect("one project's");
        assert_eq!(in_project.total, 3);
        let elsewhere = automation_history_page(None, Some(902), 0).expect("another project's");
        assert_eq!(elsewhere.total, 0);
        assert!(elsewhere.runs.is_empty());
    }

    /// **A failed round's task goes out with when the round failed** — the end its stretch was closed
    /// with — for the line under the pane to say the time; a stretch with no end leaves it out.
    #[test]
    fn a_failed_rounds_task_goes_out_with_when_it_failed() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-incident-at");
        std::env::set_var("AMENBO_HOME", &tmp);
        let mut store = amenbo_core::Store::open().unwrap();
        let task = store
            .add_task(amenbo_core::ops::task::NewTask {
                title: "Fix the build".into(),
                project_id: None,
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: Some(ActorKind::Ai),
                at_binding_id: None,
                role_id: None,
                made_in_run_step_id: None,
                made_in: None,
            })
            .unwrap();
        let ended = amenbo_core::time::Timestamp::parse_rfc3339("2026-11-08T05:05:00Z").expect("a time");
        let round = amenbo_core::model::AutomationRunTask {
            ended_at: Some(ended),
            incident_task_id: Some(task.id),
            seat: Some(2),
            ..Default::default()
        };

        let incident = incident_of(&store, Some(&round)).unwrap().expect("the task");
        assert_eq!(incident.id, task.id);
        assert_eq!(incident.at.as_deref(), Some(ended.to_rfc3339_z().as_str()));
        assert_eq!(incident.seat, Some(2), "the seat written on the round");

        let unseated = amenbo_core::model::AutomationRunTask { ended_at: None, seat: None, ..round.clone() };
        let json = serde_json::to_value(incident_of(&store, Some(&unseated)).unwrap().expect("the task"))
            .expect("json");
        assert!(json.get("at").is_none(), "a stretch with no end says no time");
        assert!(json.get("seat").is_none(), "nor a seat where none was written");
        let unfiled = amenbo_core::model::AutomationRunTask { incident_task_id: None, ..round };
        assert!(incident_of(&store, Some(&unfiled)).unwrap().is_none(), "a round that filed nothing has none");
        assert!(incident_of(&store, None).unwrap().is_none(), "nor a run with no round");
    }

    /// **A role carries what its own round passes on, and nothing of another's** — each to the role it
    /// is filed under, labelled with the action standing on the spot that files it, marked where the
    /// task depends on another, and with the title of the task a run last passed on from there.
    #[test]
    fn a_role_carries_what_its_own_round_passes_on() {
        use amenbo_core::ops::automation_run::RolePass;
        let role = |id: i64, name: &str| AutomationRole { id, name: name.into(), ..Default::default() };
        let passes = [
            RolePass { from_role_id: 1, to_role_id: 2, placement_id: 10, depends: true, last_task_id: Some(7) },
            RolePass { from_role_id: 1, to_role_id: 3, placement_id: 11, depends: false, last_task_id: None },
            RolePass { from_role_id: 2, to_role_id: 3, placement_id: 20, depends: false, last_task_id: None },
        ];
        let spots = BTreeMap::from([
            (10, "テストのタスクを起票する".to_string()),
            (11, "Report".to_string()),
            (20, "Report".to_string()),
        ]);
        let titles = BTreeMap::from([(7, "テストを足す：検索の絞り込み".to_string())]);
        let json = |id: i64, name: &str| {
            let dto = role_dto(role(id, name), None, &passes, &spots, &titles);
            serde_json::to_value(dto).expect("json")["passes"].clone()
        };
        assert_eq!(
            json(1, "Alice"),
            serde_json::json!([
                {
                    "toRole": 2, "placement": 10, "name": "テストのタスクを起票する", "depends": true,
                    "taskRef": "AMB-T-7", "taskTitle": "テストを足す：検索の絞り込み",
                },
                { "toRole": 3, "placement": 11, "name": "Report", "depends": false },
            ]),
        );
        assert_eq!(json(3, "Carol"), serde_json::json!([]), "a role whose round passes nothing");
    }

    /// **A role goes out with how many it has in the saved version** beside the draft's, and without it
    /// where the version holds no such role.
    #[test]
    fn a_role_goes_out_with_how_many_it_has_in_the_saved_version() {
        let role = AutomationRole { id: 1, name: "Alice".into(), headcount: 3, ..Default::default() };
        let json = |saved: Option<u32>| {
            serde_json::to_value(role_dto(role.clone(), saved, &[], &BTreeMap::new(), &BTreeMap::new())).expect("json")
        };
        let saved = json(Some(2));
        assert_eq!((saved["headcount"].as_u64(), saved["savedHeadcount"].as_u64()), (Some(3), Some(2)));
        assert_eq!(saved["startsBy"], "task", "a role nobody changed is started by a task");
        assert!(json(None).get("savedHeadcount").is_none(), "a role the saved version does not hold");
    }

    /// **A task passed on goes out with the roles at both ends and the task**, and leaves out what has
    /// since gone — a role taken out, a task deleted.
    #[test]
    fn a_task_passed_on_goes_out_with_its_roles_and_its_task() {
        let whole = AutomationRunPassDto {
            from_role: Some(1),
            to_role: Some(2),
            task: Some(7),
            task_ref: Some("AMB-T-7".into()),
            task_title: Some("Add the tests".into()),
            current: true,
        };
        assert_eq!(
            serde_json::to_value(&whole).expect("json"),
            serde_json::json!({
                "fromRole": 1, "toRole": 2, "task": 7, "taskRef": "AMB-T-7", "taskTitle": "Add the tests",
                "current": true,
            }),
        );
        let gone = AutomationRunPassDto {
            from_role: None,
            to_role: Some(2),
            task: None,
            task_ref: None,
            task_title: None,
            current: false,
        };
        assert_eq!(serde_json::to_value(&gone).expect("json"), serde_json::json!({ "toRole": 2 }));
    }

    /// **The four role doors write through core and read back on the detail.** A role is added with
    /// its agent and model or with a headcount, renamed and given another headcount, reordered against
    /// another, has its agent cleared — the model going with it — and is taken away. A model with no
    /// agent, a role that is not there and the last role taken out are core's refusals, passed on rather
    /// than reworded.
    #[test]
    fn roles_are_added_edited_reordered_and_removed() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-roles");
        std::env::set_var("AMENBO_HOME", &tmp);
        let automation_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Roles".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id
        };
        let roles = || automation_detail(automation_id).unwrap().expect("the automation").roles;

        automation_role_add(automation_id, "Alice".into(), None, None, None, Some("claude".into()), Some("opus".into()))
            .unwrap();
        automation_role_add(automation_id, "Bob".into(), Some(2), Some("eye".into()), None, None, None).unwrap();
        assert!(
            automation_role_add(automation_id, "Alice".into(), None, None, None, None, Some("opus".into())).is_err(),
            "a model with no agent names nothing"
        );
        let names = |roles: &[AutomationRoleDto]| roles.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        let listed = roles();
        assert_eq!(names(&listed), ["Devの係", "Alice", "Bob"], "after the one it was born with");
        let (born, alice, bob) = (listed[0].id, listed[1].id, listed[2].id);
        assert_eq!((listed[1].agent.as_deref(), listed[1].model.as_deref()), (Some("claude"), Some("opus")));
        assert_eq!((listed[1].headcount, listed[2].headcount), (1, 2), "one in a role unless given");

        automation_role_edit(bob, Some("Carol".into()), Some(3), None, None, Some(true), None, None, None, None, None, None).unwrap();
        automation_role_edit(alice, None, None, None, None, None, None, None, None, Some(true), None, None).unwrap();
        let listed = roles();
        assert_eq!(names(&listed), ["Devの係", "Alice", "Carol"]);
        assert_eq!(listed[2].icon, None, "the clear takes the icon away");
        assert_eq!(listed[2].headcount, 3);
        assert_eq!((listed[1].agent.as_deref(), listed[1].model.as_deref()), (None, None), "the model goes with the agent");
        assert!(
            automation_role_edit(alice, None, None, None, None, None, None, None, None, None, Some("opus".into()), None).is_err(),
            "a model with no agent is refused on an edit too"
        );

        automation_role_remove(bob).unwrap();
        assert_eq!(names(&roles()), ["Devの係", "Alice"]);
        assert!(automation_role_remove(bob).is_err(), "a role that is gone is not found");
        automation_role_remove(alice).unwrap();
        assert!(automation_role_remove(born).is_err(), "the last role is not taken out");
        assert_eq!(names(&roles()), ["Devの係"]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **A role that starts nowhere is given the built-in that takes a task as its start**, and the
    /// write names that placement for the picture to mark. A second press on the same role is core's
    /// refusal, passed on, and puts nothing more on the picture.
    #[test]
    fn a_role_that_starts_nowhere_starts_at_the_built_in_that_takes_a_task() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-role-start");
        std::env::set_var("AMENBO_HOME", &tmp);
        let automation_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Roles".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id
        };
        automation_role_add(automation_id, "Alice".into(), None, None, None, None, None).unwrap();
        let detail = || automation_detail(automation_id).unwrap().expect("the automation");
        let alice = detail().roles.iter().find(|r| r.name == "Alice").expect("Alice").id;
        assert_eq!(detail().roles.iter().find(|r| r.id == alice).unwrap().entry_placement_id, None);

        let ack = automation_role_start_take_task(alice).unwrap();
        let after = detail();
        let start = after.roles.iter().find(|r| r.id == alice).unwrap().entry_placement_id;
        assert_eq!(ack.placements.len(), 1, "the placement put on comes back");
        assert_eq!(start, Some(ack.placements[0]), "the role starts at it");
        let placed = after.placements.iter().find(|p| p.id == ack.placements[0]).expect("on the picture");
        assert_eq!(placed.builtin.as_deref(), Some("take_task"));

        assert!(automation_role_start_take_task(alice).is_err(), "a role that starts somewhere is refused");
        assert_eq!(detail().placements.len(), after.placements.len(), "and nothing more is put on");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **A role is made to start by a trigger by its word** (`AMB-D-1127`), which takes away where it
    /// started; a word that is no way of starting is refused. A role started by a trigger is given its
    /// start off the shelf — a built-in by its key, or an action made on the spot — but not the built-in
    /// that takes a task. What the reader picked is not named as put on for them.
    #[test]
    fn a_role_started_by_a_trigger_is_given_its_start_off_the_shelf() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-role-start-trigger");
        std::env::set_var("AMENBO_HOME", &tmp);
        let automation_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Roles".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id
        };
        automation_role_add(automation_id, "Alice".into(), None, None, None, None, None).unwrap();
        automation_role_add(automation_id, "Bob".into(), None, None, None, None, None).unwrap();
        let detail = || automation_detail(automation_id).unwrap().expect("the automation");
        let role = |name: &str| detail().roles.into_iter().find(|r| r.name == name).expect("the role");
        let (alice, bob) = (role("Alice").id, role("Bob").id);
        assert_eq!(role("Alice").starts_by, "task", "a role added starts by a task");

        automation_role_start_take_task(alice).unwrap();
        let edit = |id: i64, word: &str| {
            automation_role_edit(id, None, None, Some(word.into()), None, None, None, None, None, None, None, None)
        };
        assert!(edit(alice, "timer").is_err(), "no way of starting");
        edit(alice, "trigger").unwrap();
        assert_eq!(role("Alice").starts_by, "trigger");
        assert_eq!(role("Alice").entry_placement_id, None, "changing how it starts takes its start away");

        assert!(automation_role_start_at_builtin(alice, "take_task".into(), None).is_err(), "never at take_task");
        let ack = automation_role_start_at_builtin(alice, "fetch".into(), None).unwrap();
        assert!(ack.placements.is_empty(), "the reader picked it");
        let start = role("Alice").entry_placement_id.expect("Alice starts somewhere");
        let placed = detail().placements.into_iter().find(|p| p.id == start).expect("on the picture");
        assert_eq!(placed.builtin.as_deref(), Some("fetch"));

        assert!(automation_role_start_new(bob, "決める".into(), "project".into()).is_err(), "Bob starts by a task");
        edit(bob, "trigger").unwrap();
        let ack = automation_role_start_new(bob, "決める".into(), "project".into()).unwrap();
        assert_eq!(ack.actions.len(), 1, "the action made comes back");
        let start = role("Bob").entry_placement_id.expect("Bob starts somewhere");
        let placed = detail().placements.into_iter().find(|p| p.id == start).expect("on the picture");
        assert_eq!(placed.action_id, ack.actions[0]);
        assert!(automation_role_start_at(bob, ack.actions[0]).is_err(), "Bob starts somewhere already");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **A trigger goes out as bare values** (`AMB-D-396`): its `id` and `enabled`, each kind of `when`
    /// and `task` by its `kind`, with its own fields, the script and condition where it has them, and
    /// `nextAt` and `lastFiledAt` as RFC3339 instants, and `lastRefused` as its time and the refusal
    /// in the shape a `CmdError` travels in. What is absent is left out rather than sent as `null`.
    #[test]
    fn a_trigger_goes_out_as_its_kinds_and_values() {
        use amenbo_core::model::{AutomationTrigger, StepScript, TriggerCondition, TriggerTask, TriggerWhen};
        let next_at = amenbo_core::time::Timestamp::now();
        let script = StepScript { program: "/bin/check".into(), args: vec!["-q".into()], timeout_minutes: 5 };
        let base = AutomationTrigger {
            id: 1,
            automation_id: 1,
            enabled: true,
            name: "受信箱".into(),
            role_id: None,
            when: TriggerWhen::Every { minutes: 60 },
            condition: None,
            script: None,
            task: TriggerTask::Fixed { title: "見る".into(), notes: "メモ".into(), data: None, files: Vec::new(), key: None },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
            next_at,
            last_filed_at: None,
            last_refused: None,
            met_while_held_at: None,
            order_key: "a0".into(),
            created_at: next_at,
            updated_at: next_at,
        };
        let json = |t: AutomationTrigger| serde_json::to_value(AutomationTriggerDto::from(t)).expect("json");

        assert_eq!(
            json(base.clone()),
            serde_json::json!({
                "id": 1,
                "enabled": true,
                "name": "受信箱",
                "when": { "kind": "every", "minutes": 60 },
                "task": { "kind": "fixed", "title": "見る", "notes": "メモ" },
                "values": [],
                "nextAt": next_at.to_rfc3339_z(),
            }),
        );
        let classified = json(AutomationTrigger {
            values: vec![amenbo_core::model::AutomationTriggerValue {
                id: 9,
                trigger_id: 1,
                dimension_id: 4,
                value_id: 12,
                created_at: next_at,
                updated_at: next_at,
            }],
            priority: Some(amenbo_core::model::Priority::Medium),
            ..base.clone()
        });
        assert_eq!(classified["values"], serde_json::json!([12]), "the classification goes out by value ids");
        assert_eq!(classified["priority"], "medium");
        let placed = json(AutomationTrigger { at_binding_id: Some(5), ..base.clone() });
        assert_eq!(placed["atBindingId"], 5, "the folder goes out by its binding's id");
        let handed = json(AutomationTrigger {
            task: TriggerTask::Fixed {
                title: String::new(),
                notes: String::new(),
                data: Some(r#"{"issue": 123}"#.into()),
                files: vec!["/tmp/brief.md".into()],
                key: Some("issue-123".into()),
            },
            ..base.clone()
        });
        assert_eq!(
            handed["task"],
            serde_json::json!({
                "kind": "fixed",
                "title": "",
                "notes": "",
                "data": "{\"issue\": 123}",
                "files": ["/tmp/brief.md"],
                "key": "issue-123",
            }),
            "a fixed one's data, files and key go out where it has them",
        );
        let full = json(AutomationTrigger {
            role_id: Some(7),
            when: TriggerWhen::Tasks,
            condition: Some(TriggerCondition { filter: "status:todo".into(), role_id: None, below: 3 }),
            script: Some(script.clone()),
            task: TriggerTask::Script { script },
            ..base.clone()
        });
        assert_eq!(full["roleId"], 7);
        let filed_at = amenbo_core::time::Timestamp::now();
        let filed = json(AutomationTrigger { enabled: false, last_filed_at: Some(filed_at), ..base.clone() });
        assert_eq!(filed["enabled"], false);
        assert_eq!(filed["lastFiledAt"], filed_at.to_rfc3339_z());
        let refused_at = amenbo_core::time::Timestamp::now();
        let why = amenbo_core::model::Refused {
            code: "invalid_trigger_file_missing".into(),
            message: "the file '/tmp/next.md' is not there".into(),
            fields: [("path".to_string(), "/tmp/next.md".to_string())].into(),
            parts: Vec::new(),
        };
        let refused = json(AutomationTrigger {
            last_refused: Some(amenbo_core::model::TriggerRefusal { at: refused_at, why }),
            ..base.clone()
        });
        assert_eq!(
            refused["lastRefused"],
            serde_json::json!({
                "at": refused_at.to_rfc3339_z(),
                "code": "invalid_trigger_file_missing",
                "message_en": "the file '/tmp/next.md' is not there",
                "fields": { "path": "/tmp/next.md" },
                "parts": [],
            }),
        );
        assert_eq!(full["when"], serde_json::json!({ "kind": "tasks" }));
        assert_eq!(full["condition"], serde_json::json!({ "filter": "status:todo", "below": 3 }));
        let program = serde_json::json!({ "program": "/bin/check", "args": ["-q"], "timeoutMinutes": 5 });
        assert_eq!(full["script"], program);
        assert_eq!(full["task"], serde_json::json!({ "kind": "script", "script": program }));
        assert_eq!(json(AutomationTrigger { when: TriggerWhen::Idle, ..base.clone() })["when"], serde_json::json!({ "kind": "idle" }));
        assert_eq!(json(AutomationTrigger { when: TriggerWhen::Script, ..base.clone() })["when"], serde_json::json!({ "kind": "script" }));
        assert_eq!(
            json(AutomationTrigger { task: TriggerTask::File { path: "/tmp/next.md".into() }, ..base.clone() })["task"],
            serde_json::json!({ "kind": "file", "path": "/tmp/next.md" }),
        );
        assert_eq!(
            json(AutomationTrigger { task: TriggerTask::Asked, ..base.clone() })["task"],
            serde_json::json!({ "kind": "asked" }),
            "what its own script writes",
        );
        let handing = TriggerTask::Fixed {
            title: String::new(),
            notes: String::new(),
            data: Some(r#"{"issue": 123}"#.into()),
            files: vec!["/tmp/brief.md".into()],
            key: None,
        };
        assert_eq!(
            json(AutomationTrigger { task: handing, ..base })["task"],
            serde_json::json!({
                "kind": "fixed",
                "title": "",
                "notes": "",
                "data": r#"{"issue": 123}"#,
                "files": ["/tmp/brief.md"],
            }),
            "a fixed one's data and files go out where it has them",
        );
    }

    /// **Who a failed round is filed to goes out and comes back in one form**: `{ kind: "human" }` or
    /// `{ kind: "role", roleId }`, read off core's and read back into it unchanged.
    #[test]
    fn who_failures_are_filed_to_reads_and_writes_in_one_form() {
        use amenbo_core::model::FailuresTo;
        for (to, wire) in [
            (FailuresTo::Human, serde_json::json!({ "kind": "human" })),
            (FailuresTo::Role { role_id: 7 }, serde_json::json!({ "kind": "role", "roleId": 7 })),
        ] {
            assert_eq!(serde_json::to_value(AutomationFailuresToDto::from(to)).expect("writes"), wire);
            let back = serde_json::from_value::<AutomationFailuresToDto>(wire).expect("reads");
            assert_eq!(FailuresTo::from(back), to);
        }
    }

    /// **The classification a failed round is filed with is written whole and read back on the detail.**
    /// A required axis left empty is a reason the save would be refused, by the axis's name; choosing a
    /// value on it takes the reason away, and writing none brings it back. Two values on one axis are
    /// core's refusal, passed on, and leave what was written before.
    #[test]
    fn the_classification_of_a_failed_round_is_written_whole_and_read_back() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-failure-values");
        std::env::set_var("AMENBO_HOME", &tmp);
        let (automation_id, sound, picture) = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Failure".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let axis = store
                .dimension_add(
                    project.id,
                    amenbo_core::ops::dimension::NewDimension {
                        name: "テーマ".into(),
                        applies_to: amenbo_core::model::DimensionAppliesTo::Task,
                        ..Default::default()
                    },
                )
                .unwrap()
                .id;
            let sound = store.dimension_value_add(axis, "音", None, None).unwrap().id;
            let picture = store.dimension_value_add(axis, "絵", None, None).unwrap().id;
            // An axis with no values cannot be required, so it turns required once it has some.
            store.dimension_update(axis, None, None, None, None, None, None, Some(true), None, None, None).unwrap();
            let id = store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id;
            (id, sound, picture)
        };
        let detail = || automation_detail(automation_id).unwrap().expect("the automation");
        let empty_axes = || {
            detail()
                .save_blocks
                .into_iter()
                .filter(|block| block.code == "not_ready_automation_failure_axis_empty")
                .map(|block| block.fields.get("axis").cloned().unwrap_or_default())
                .collect::<Vec<_>>()
        };
        assert!(detail().failure_values.is_empty(), "born with none");
        assert_eq!(empty_axes(), vec!["テーマ".to_string()], "the required axis is a reason");

        automation_edit(automation_id, None, None, None, None, Some(vec![sound])).unwrap();
        assert_eq!(detail().failure_values, vec![sound]);
        assert!(empty_axes().is_empty(), "a value on it takes the reason away");

        assert!(
            automation_edit(automation_id, None, None, None, None, Some(vec![sound, picture])).is_err(),
            "two values on one axis are core's refusal",
        );
        assert_eq!(detail().failure_values, vec![sound], "a refusal writes nothing");

        automation_edit(automation_id, None, None, None, None, Some(vec![])).unwrap();
        assert!(detail().failure_values.is_empty(), "none written");
        assert_eq!(empty_axes(), vec!["テーマ".to_string()]);
    }

    /// **The classification of the task a trigger files is asked about as it is typed, and written with
    /// it.** A required axis it leaves empty is named, by the axis's name, until a value is pressed on
    /// it; a value that is not there counts for none. Saving with the axis empty is core's refusal,
    /// passed on; saving with a value on it writes the classification and the priority, read back on
    /// the detail.
    #[test]
    fn the_classification_of_a_triggers_task_is_asked_about_and_written() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-trigger-values");
        std::env::set_var("AMENBO_HOME", &tmp);
        let (automation_id, sound) = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "TriggerValues".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let axis = store
                .dimension_add(
                    project.id,
                    amenbo_core::ops::dimension::NewDimension {
                        name: "テーマ".into(),
                        applies_to: amenbo_core::model::DimensionAppliesTo::Task,
                        ..Default::default()
                    },
                )
                .unwrap()
                .id;
            let sound = store.dimension_value_add(axis, "音", None, None).unwrap().id;
            store.dimension_update(axis, None, None, None, None, None, None, Some(true), None, None, None).unwrap();
            let id = store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id;
            (id, sound)
        };
        assert_eq!(automation_trigger_axes_empty(automation_id, vec![]).unwrap(), vec!["テーマ".to_string()]);
        assert_eq!(
            automation_trigger_axes_empty(automation_id, vec![sound + 1000]).unwrap(),
            vec!["テーマ".to_string()],
            "a value that is not there counts for none",
        );
        assert!(automation_trigger_axes_empty(automation_id, vec![sound]).unwrap().is_empty());

        let input = |v: serde_json::Value| serde_json::from_value::<AutomationTriggerInputDto>(v).expect("reads");
        assert!(
            automation_trigger_add(
                automation_id,
                input(serde_json::json!({
                    "when": { "kind": "idle" },
                    "task": { "kind": "fixed", "title": "曲を作る", "notes": "" },
                })),
            )
            .is_err(),
            "a required axis left empty is core's refusal",
        );
        automation_trigger_add(
            automation_id,
            input(serde_json::json!({
                "when": { "kind": "idle" },
                "task": { "kind": "fixed", "title": "曲を作る", "notes": "" },
                "values": [sound],
                "priority": "medium",
            })),
        )
        .unwrap();
        let trigger = &automation_detail(automation_id).unwrap().expect("the automation").triggers[0];
        assert_eq!(trigger.values, vec![sound]);
        assert_eq!(trigger.priority, Some("medium"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **The folder of the task a trigger files is written with it**: in a project with two linked
    /// folders, saving with none chosen is core's refusal, under its own code, and saving with one
    /// writes it, read back on the detail.
    #[test]
    fn the_folder_of_a_triggers_task_is_written_and_refused_unchosen_of_several() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-trigger-folder");
        std::env::set_var("AMENBO_HOME", &tmp);
        let (automation_id, folder) = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "TriggerFolder".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let mut registry = store.bindings();
            registry.record_project_ref(project.id, "/work/app");
            registry.record_project_ref(project.id, "/work/site");
            store.save_bindings(&registry).unwrap();
            let folder = store.bound_folders_of(project.id).unwrap()[1].id;
            let id = store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id;
            (id, folder)
        };
        let input = |at: Option<i64>| {
            serde_json::from_value::<AutomationTriggerInputDto>(serde_json::json!({
                "when": { "kind": "idle" },
                "task": { "kind": "fixed", "title": "見る", "notes": "" },
                "atBindingId": at,
            }))
            .expect("reads")
        };
        match automation_trigger_add(automation_id, input(None)) {
            Ok(_) => panic!("none chosen of several must be refused"),
            Err(e) => assert_eq!(e.code, "invalid_trigger_folder_unchosen"),
        }
        automation_trigger_add(automation_id, input(Some(folder))).unwrap();
        let trigger = &automation_detail(automation_id).unwrap().expect("the automation").triggers[0];
        assert_eq!(trigger.at_binding_id, Some(folder));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **A trigger as a screen writes it reads into core's** ([`amenbo_core::ops::automation::NewTrigger`]):
    /// every kind of `when` and `task`, the classification, priority and folder of the task it files, and
    /// what the screen leaves out — the name, the role, the condition, the script, a script's timeout, a
    /// fixed one's data, files and key, the classification, the priority and the folder — read as none.
    #[test]
    fn a_trigger_written_by_a_screen_reads_into_cores() {
        use amenbo_core::model::{TriggerCondition, TriggerWhen};
        use amenbo_core::ops::automation::{NewTrigger, NewTriggerTask};
        let read = |v: serde_json::Value| NewTrigger::from(serde_json::from_value::<AutomationTriggerInputDto>(v).expect("reads"));

        assert_eq!(
            read(serde_json::json!({
                "when": { "kind": "every", "minutes": 30 },
                "task": { "kind": "fixed", "title": "見る", "notes": "" },
            })),
            NewTrigger {
                name: String::new(),
                role_id: None,
                when: TriggerWhen::Every { minutes: 30 },
                condition: None,
                script: None,
                task: NewTriggerTask::Fixed { title: "見る".into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            },
        );
        let full = read(serde_json::json!({
            "name": "整える",
            "roleId": 4,
            "when": { "kind": "script" },
            "condition": { "filter": "status:todo", "below": 2 },
            "script": { "program": "/bin/ask", "args": ["a b"], "timeoutMinutes": 3 },
            "task": { "kind": "script", "script": { "program": "/bin/write" } },
            "values": [12, 15],
            "priority": "high",
            "atBindingId": 5,
        }));
        assert_eq!((full.name.as_str(), full.role_id, full.when), ("整える", Some(4), TriggerWhen::Script));
        assert_eq!(full.values, vec![12, 15], "the classification is read by value ids");
        assert_eq!(full.priority, Some(amenbo_core::model::Priority::High));
        assert_eq!(full.at_binding_id, Some(5), "the folder is read by its binding's id");
        assert_eq!(full.condition, Some(TriggerCondition { filter: "status:todo".into(), role_id: None, below: 2 }));
        assert_eq!(
            full.script,
            Some(NewScript { program: "/bin/ask".into(), args: vec!["a b".into()], timeout_minutes: Some(3) }),
        );
        assert_eq!(
            full.task,
            NewTriggerTask::Script(NewScript { program: "/bin/write".into(), args: vec![], timeout_minutes: None }),
        );
        let when = |v: serde_json::Value| read(serde_json::json!({ "when": v, "task": { "kind": "file", "path": "/x" } }));
        assert_eq!(when(serde_json::json!({ "kind": "idle" })).when, TriggerWhen::Idle);
        assert_eq!(when(serde_json::json!({ "kind": "tasks" })).task, NewTriggerTask::File { path: "/x".into() });
        assert_eq!(
            read(serde_json::json!({ "when": { "kind": "script" }, "task": { "kind": "asked" } })).task,
            NewTriggerTask::Asked,
        );
        assert_eq!(
            read(serde_json::json!({
                "when": { "kind": "idle" },
                "task": {
                    "kind": "fixed",
                    "title": "",
                    "notes": "",
                    "data": "{\"issue\": 123}",
                    "files": ["/tmp/brief.md"],
                    "key": "issue-123",
                },
            }))
            .task,
            NewTriggerTask::Fixed {
                title: String::new(),
                notes: String::new(),
                data: r#"{"issue": 123}"#.into(),
                files: vec!["/tmp/brief.md".into()],
                key: "issue-123".into(),
            },
            "a fixed one's data, files and key are read where the screen writes them",
        );
        assert!(
            serde_json::from_value::<AutomationTriggerInputDto>(serde_json::json!({
                "when": { "kind": "hourly" },
                "task": { "kind": "fixed", "title": "見る", "notes": "" },
            }))
            .is_err(),
            "a kind core does not know is refused"
        );
    }

    /// **Every trigger is listed with what holds it back, and the triggers are held and resumed through
    /// the same doors the tab presses** (`AMB-D-1275`). Two triggers of an automation nobody has saved are
    /// listed in the order they were written, held back by that; one switched off is listed too, as off,
    /// and counted apart. A hold of every project's triggers reads back on the list until it is resumed,
    /// and a project's own hold on that project, with when it ends.
    #[test]
    fn every_trigger_is_listed_and_the_triggers_are_held_and_resumed() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-trigger-list");
        std::env::set_var("AMENBO_HOME", &tmp);
        let (project_id, automation_id) = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Listed".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let id = store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id;
            (project.id, id)
        };
        let input = |v: serde_json::Value| serde_json::from_value::<AutomationTriggerInputDto>(v).expect("reads");
        let listed = |project: Option<i64>| serde_json::to_value(automation_trigger_list(project).unwrap()).expect("json");
        assert_eq!(listed(None)["rows"], serde_json::json!([]), "none written yet");
        assert_eq!(listed(None)["projects"], serde_json::json!([]), "no project carries one");

        for (name, when) in [("受信箱", serde_json::json!({ "kind": "every", "minutes": 30 })), ("点検", serde_json::json!({ "kind": "idle" }))] {
            automation_trigger_add(
                automation_id,
                input(serde_json::json!({ "name": name, "when": when, "task": { "kind": "fixed", "title": "見る", "notes": "" } })),
            )
            .unwrap();
        }
        let list = listed(None);
        assert_eq!(list["rows"].as_array().map(Vec::len), Some(2));
        assert_eq!(list["rows"][0]["trigger"]["name"], "受信箱");
        assert_eq!(list["rows"][0]["projectName"], "Listed");
        assert_eq!(list["rows"][0]["automationName"], "Dev");
        assert_eq!(list["rows"][0]["startsOnTime"], true);
        assert_eq!(list["rows"][1]["startsOnTime"], false);
        assert_eq!(list["rows"][0]["held"], serde_json::json!({ "kind": "never_saved" }), "nobody has saved it");
        assert_eq!(list["projects"][0]["projectName"], "Listed");
        assert_eq!(list["projects"][0]["projectId"], project_id);
        assert_eq!(list["projects"][0]["tally"]["on"], 2, "the one on a condition is counted too");
        assert_eq!(list["tally"]["on"], 2);
        assert!(list.get("allProjectsHold").is_none(), "nothing held");

        let idle = automation_detail(automation_id).unwrap().expect("the automation").triggers[1].id;
        automation_trigger_set_enabled(idle, false).unwrap();
        let list = listed(Some(project_id));
        assert_eq!(list["rows"][1]["held"], serde_json::json!({ "kind": "disabled" }), "switched off is still listed");
        assert_eq!((list["tally"]["on"].clone(), list["tally"]["off"].clone()), (serde_json::json!(1), serde_json::json!(1)));
        assert_eq!(
            (list["projects"][0]["tally"]["on"].clone(), list["projects"][0]["tally"]["off"].clone()),
            (serde_json::json!(1), serde_json::json!(1)),
        );

        automation_triggers_hold(None, AutomationTriggerHoldForDto::UntilResumed).unwrap();
        let list = listed(None);
        assert!(list["allProjectsHold"].get("heldAt").is_some(), "held");
        assert!(list["allProjectsHold"].get("until").is_none(), "until somebody resumes them");
        automation_triggers_resume(None).unwrap();
        assert!(listed(None).get("allProjectsHold").is_none(), "resumed");

        automation_triggers_hold(Some(project_id), AutomationTriggerHoldForDto::Hour).unwrap();
        let list = listed(Some(project_id));
        assert!(list.get("allProjectsHold").is_none(), "only the project's are held");
        assert_eq!(list["projects"][0]["hold"]["projectId"], project_id);
        assert!(list["projects"][0]["hold"]["until"].is_string(), "an hour from now");
        automation_triggers_resume(Some(project_id)).unwrap();
        assert!(listed(Some(project_id))["projects"][0].get("hold").is_none(), "resumed");
    }

    /// **Skipping a trigger's next start moves its `nextAt` on by one interval** and switches nothing
    /// (`AMB-D-1276`). One that starts on a condition has no next time to skip, and neither has one
    /// switched off: both are core's refusals, passed on, and leave the trigger as it was.
    #[test]
    fn the_next_start_of_a_trigger_is_skipped_once() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-trigger-skip-next");
        std::env::set_var("AMENBO_HOME", &tmp);
        let automation_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Skipped".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id
        };
        let input = |v: serde_json::Value| serde_json::from_value::<AutomationTriggerInputDto>(v).expect("reads");
        for (name, when) in [("受信箱", serde_json::json!({ "kind": "every", "minutes": 30 })), ("点検", serde_json::json!({ "kind": "idle" }))] {
            automation_trigger_add(
                automation_id,
                input(serde_json::json!({ "name": name, "when": when, "task": { "kind": "fixed", "title": "見る", "notes": "" } })),
            )
            .unwrap();
        }
        let triggers = || {
            let triggers = automation_detail(automation_id).unwrap().expect("the automation").triggers;
            serde_json::to_value(triggers).expect("json").as_array().cloned().expect("triggers")
        };
        let at = |t: &serde_json::Value| {
            amenbo_core::time::Timestamp::parse_rfc3339(t["nextAt"].as_str().expect("nextAt")).expect("an instant")
        };
        let before = triggers();
        let (every, idle) = (before[0]["id"].as_i64().unwrap(), before[1]["id"].as_i64().unwrap());

        automation_trigger_skip_next(every).unwrap();
        let after = triggers();
        assert_eq!(
            (at(&after[0]).0 - at(&before[0]).0).num_minutes(),
            30,
            "the start it was about to make is skipped, and the one after it kept",
        );
        assert_eq!(after[0]["enabled"], true, "skipping switches nothing off");

        assert!(automation_trigger_skip_next(idle).is_err(), "one on a condition has no next time to skip");
        assert_eq!(triggers()[1], after[1], "and is left as it was");

        automation_trigger_set_enabled(every, false).unwrap();
        assert!(automation_trigger_skip_next(every).is_err(), "one switched off has none either");
        assert_eq!(at(&triggers()[0]), at(&after[0]), "and keeps its time");
    }

    /// **The trigger commands write through core and read back on the detail.** Two are added and read
    /// back in the order they were added, each with its `id`, enabled and with no `lastFiledAt`. One is
    /// written again as another kind and keeps its id and place; one is switched off and on; one is taken
    /// away and the other stays. A wait under a minute is core's refusal, passed on, and leaves what was
    /// written before.
    #[test]
    fn triggers_are_added_rewritten_switched_and_taken_away() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-trigger");
        std::env::set_var("AMENBO_HOME", &tmp);
        let automation_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            let project = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "Trigger".into(),
                    view: amenbo_core::model::View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            store.automation_add(project.id, NewAutomation { name: "Dev".into(), ..Default::default() }).unwrap().id
        };
        let triggers = || automation_detail(automation_id).unwrap().expect("the automation").triggers;
        let input = |v: serde_json::Value| serde_json::from_value::<AutomationTriggerInputDto>(v).expect("reads");
        assert!(triggers().is_empty(), "born with none");

        let typed = |filter: &str| AutomationTriggerConditionDto { filter: filter.into(), role_id: None, below: 3 };
        assert_eq!(automation_trigger_count(automation_id, typed("status:todo")).unwrap(), 0, "no task matches yet");
        assert!(automation_trigger_count(automation_id, typed("project:Other")).is_err(), "a `project:` is refused");
        assert!(triggers().is_empty(), "counting writes nothing");

        let try_typed = |v: serde_json::Value| tauri::async_runtime::block_on(automation_trigger_try(automation_id, input(v), 7));
        assert_eq!(
            try_typed(serde_json::json!({
                "when": { "kind": "every", "minutes": 60 },
                "condition": { "filter": "status:todo", "below": 1 },
                "task": { "kind": "fixed", "title": "受信箱を見る", "notes": "メモ" },
            }))
            .unwrap(),
            AutomationTriggerTriedDto::Files {
                title: "受信箱を見る".into(),
                notes: "メモ".into(),
                data: None,
                key: None,
                files: Vec::new(),
            },
            "no task matches, so fewer than one do",
        );
        assert!(
            try_typed(serde_json::json!({
                "when": { "kind": "every", "minutes": 0 },
                "task": { "kind": "fixed", "title": "受信箱を見る", "notes": "" },
            }))
            .is_err(),
            "a wait under a minute is core's refusal",
        );
        assert!(trigger_tries().is_empty(), "a try over is forgotten");
        automation_trigger_try_stop(7);
        assert!(triggers().is_empty(), "trying writes nothing");

        automation_trigger_add(
            automation_id,
            input(serde_json::json!({
                "name": "受信箱",
                "when": { "kind": "every", "minutes": 60 },
                "task": { "kind": "fixed", "title": "受信箱を見る", "notes": "メモ" },
            })),
        )
        .unwrap();
        automation_trigger_add(
            automation_id,
            input(serde_json::json!({
                "name": "点検",
                "when": { "kind": "idle" },
                "task": { "kind": "fixed", "title": "点検する", "notes": "" },
            })),
        )
        .unwrap();
        let read_back = serde_json::to_value(triggers()).expect("json");
        assert_eq!(read_back.as_array().map(Vec::len), Some(2));
        assert_eq!(read_back[0]["name"], "受信箱");
        assert_eq!(read_back[1]["name"], "点検");
        assert_eq!(read_back[0]["enabled"], true);
        assert!(read_back[0].get("lastFiledAt").is_none(), "none filed yet");
        assert!(read_back[0].get("lastRefused").is_none(), "none refused yet");
        assert_eq!(read_back[0]["when"], serde_json::json!({ "kind": "every", "minutes": 60 }));
        assert_eq!(read_back[0]["task"], serde_json::json!({ "kind": "fixed", "title": "受信箱を見る", "notes": "メモ" }));
        let next_at = read_back[0]["nextAt"].as_str().expect("an instant");
        assert!(chrono::DateTime::parse_from_rfc3339(next_at).is_ok(), "{next_at} is RFC3339");
        let (inbox, check) = (triggers()[0].id, triggers()[1].id);
        assert_ne!(inbox, check);

        assert!(
            automation_trigger_update(
                inbox,
                input(serde_json::json!({
                    "when": { "kind": "every", "minutes": 0 },
                    "task": { "kind": "fixed", "title": "見る", "notes": "" },
                })),
            )
            .is_err(),
            "a wait under a minute is refused"
        );
        assert!(matches!(triggers()[0].when, AutomationTriggerWhenDto::Every { minutes: 60 }));

        automation_trigger_set_enabled(inbox, false).unwrap();
        assert!(!triggers()[0].enabled, "switched off");
        assert!(triggers()[1].enabled, "the other is left as it was");

        automation_trigger_update(
            inbox,
            input(serde_json::json!({
                "when": { "kind": "tasks" },
                "condition": { "filter": "status:todo", "below": 2 },
                "task": { "kind": "file", "path": std::env::temp_dir().join("next.md") },
            })),
        )
        .unwrap();
        let read_back = triggers();
        assert_eq!((read_back[0].id, read_back[1].id), (inbox, check), "it keeps its id and its place");
        assert!(matches!(read_back[0].when, AutomationTriggerWhenDto::Tasks));
        assert_eq!(read_back[0].condition, Some(AutomationTriggerConditionDto { filter: "status:todo".into(), role_id: None, below: 2 }));
        assert!(!read_back[0].enabled, "rewriting it leaves it switched off");

        automation_trigger_set_enabled(inbox, true).unwrap();
        assert!(triggers()[0].enabled, "switched on again");

        automation_trigger_delete(inbox).unwrap();
        let left: Vec<i64> = triggers().iter().map(|t| t.id).collect();
        assert_eq!(left, [check], "the other stays");
        assert!(automation_trigger_delete(inbox).is_err(), "a trigger that is gone is not found");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **A clean room step's file output takes where it is copied to and its extension, its inputs,
    /// file outputs and files take where they go inside the room, and the step takes MCP servers**,
    /// each written, read back and taken away through the doors the action's
    /// build screen presses. What core refuses comes back as a refusal.
    #[test]
    fn a_clean_room_steps_outputs_and_mcp_servers_are_written_and_read_back() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("automation-clean-room-parts");
        std::env::set_var("AMENBO_HOME", &tmp);
        let action_id = {
            let mut store = amenbo_core::Store::open().unwrap();
            store.automation_action_add(None, "Review", "").unwrap().id
        };
        automation_step_add(action_id, "Read".into(), "Read it.".into(), false, None, None, None, vec!["read".into()], vec![])
            .unwrap();
        let step = || {
            automation_action_detail(action_id).unwrap().expect("the action").steps.into_iter().next().expect("the step")
        };
        let step_id = step().id;
        automation_step_edit(
            step_id, None, None, None, None, None, None, None, None, None, None, None, None, None, None, Some(true),
        )
        .unwrap();
        let exit_id = step().exits.iter().find(|e| e.name == "read").expect("the way out").id;
        automation_output_add(exit_id, "report".into(), "file".into(), true).unwrap();
        automation_output_add(exit_id, "verdict".into(), "value".into(), true).unwrap();
        let output = |name: &str| {
            let exit = step().exits.into_iter().find(|e| e.id == exit_id).expect("the way out");
            let port = exit.outputs.into_iter().find(|p| p.name == name).expect("the output");
            (port.place_at, port.ext)
        };

        automation_output_edit(exit_id, "report".into(), Some("docs/review.md".into()), None, Some(".json".into()), None, None, None, None, None, None)
            .unwrap();
        assert_eq!(output("report"), (Some("docs/review.md".into()), Some(".json".into())));
        automation_output_edit(exit_id, "report".into(), None, Some(true), None, None, None, None, None, None, None).unwrap();
        assert_eq!(output("report"), (None, Some(".json".into())), "a clear takes one away and leaves the other");
        assert!(
            automation_output_edit(exit_id, "report".into(), Some("/etc/review.md".into()), None, None, None, None, None, None, None, None).is_err(),
            "an absolute path is refused"
        );
        assert!(
            automation_output_edit(exit_id, "verdict".into(), Some("verdict.md".into()), None, None, None, None, None, None, None, None).is_err(),
            "a value output is copied nowhere"
        );
        assert!(
            automation_output_edit(exit_id, "missing".into(), None, None, Some(".md".into()), None, None, None, None, None, None).is_err(),
            "an output not declared is not found"
        );

        let room = |name: &str| {
            let exit = step().exits.into_iter().find(|e| e.id == exit_id).expect("the way out");
            exit.outputs.into_iter().find(|p| p.name == name).expect("the output").room_path
        };
        automation_output_edit(exit_id, "report".into(), None, None, None, None, Some("out/report.md".into()), None, None, None, None)
            .unwrap();
        assert_eq!(room("report"), Some("out/report.md".into()), "the room path reaches the screen");
        assert!(
            automation_output_edit(exit_id, "report".into(), None, None, None, None, Some("../report.md".into()), None, None, None, None)
                .is_err(),
            "a room path that climbs out is refused"
        );
        assert!(
            automation_output_edit(exit_id, "verdict".into(), None, None, None, None, Some("verdict.md".into()), None, None, None, None)
                .is_err(),
            "a value output has no file in the room"
        );

        automation_input_declare("step".into(), step_id, "brief".into(), "file".into(), true).unwrap();
        let input_room = || step().inputs.into_iter().find(|p| p.name == "brief").expect("the input").room_path;
        automation_input_edit("step".into(), step_id, "brief".into(), None, None, None, Some("in/brief.md".into()), None)
            .unwrap();
        assert_eq!(input_room(), Some("in/brief.md".into()));
        assert!(
            automation_input_edit(
                "step".into(),
                step_id,
                "brief".into(),
                None,
                None,
                None,
                Some("OUT/report.md".into()),
                None
            )
            .is_err(),
            "a room path another of the step's already takes is refused"
        );
        automation_input_edit("step".into(), step_id, "brief".into(), None, None, None, None, Some(true)).unwrap();
        assert_eq!(input_room(), None, "a clear takes it away");

        automation_step_file_add(step_id, "guide".into(), "docs/guide.md".into()).unwrap();
        let file = || step().files.into_iter().next().expect("the file");
        automation_step_file_edit(file().id, None, None, Some("ref/guide.md".into()), None).unwrap();
        assert_eq!(file().room_path, Some("ref/guide.md".into()));
        assert_eq!(file().path, "docs/guide.md", "what is not named is kept");
        assert!(
            automation_step_file_edit(file().id, None, None, Some("/ref/guide.md".into()), None).is_err(),
            "an absolute room path is refused"
        );
        automation_step_file_edit(file().id, None, None, None, Some(true)).unwrap();
        assert_eq!(file().room_path, None);

        let rewrites = |name: &str| {
            let exit = step().exits.into_iter().find(|e| e.id == exit_id).expect("the way out");
            let port = exit.outputs.into_iter().find(|p| p.name == name).expect("the output");
            port.rewrites.map(|r| (r.kind, r.name))
        };
        assert!(
            automation_output_edit(exit_id, "report".into(), None, None, None, None, None, None, Some("brief".into()), None, None)
                .is_err(),
            "an output that rewrites a file says no room path of its own"
        );
        automation_output_edit(exit_id, "report".into(), None, None, None, None, None, Some(true), Some("brief".into()), None, None)
            .unwrap();
        assert_eq!(rewrites("report"), Some(("input", "brief".into())), "the input it rewrites reaches the screen by name");
        assert_eq!(room("report"), None);
        automation_output_edit(exit_id, "report".into(), None, None, None, None, None, None, None, Some("guide".into()), None)
            .unwrap();
        assert_eq!(rewrites("report"), Some(("file", "guide".into())), "a file the step is handed is named apart");
        assert!(
            automation_output_edit(exit_id, "report".into(), None, None, None, None, None, None, Some("nothing".into()), None, None)
                .is_err(),
            "an input the step does not have is not found"
        );
        assert!(
            automation_output_edit(exit_id, "report".into(), None, None, None, None, None, None, None, Some("nothing".into()), None)
                .is_err(),
            "a file the step is not handed is not found"
        );
        automation_output_edit(exit_id, "report".into(), None, None, None, None, None, None, None, None, Some(true)).unwrap();
        assert_eq!(rewrites("report"), None, "a clear takes it away");

        let servers = || step().mcp;
        automation_step_mcp_add(step_id, "search".into(), "/usr/bin/search".into(), vec!["--stdio".into()], vec![])
            .unwrap();
        assert!(
            automation_step_mcp_add(step_id, "amenbo".into(), "amenbo".into(), vec![], vec![]).is_err(),
            "Amenbo's own server is never handed to a clean room"
        );
        let listed = servers();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].name.as_str(), listed[0].command.as_str()), ("search", "/usr/bin/search"));
        assert_eq!(listed[0].args, ["--stdio"]);
        assert!(listed[0].tools.is_empty(), "no tool named lets the agent use them all");

        automation_step_mcp_edit(listed[0].id, Some("lookup".into()), None, Some(vec![]), Some(vec!["find".into()]))
            .unwrap();
        let listed = servers();
        assert_eq!(listed[0].name, "lookup");
        assert_eq!(listed[0].command, "/usr/bin/search", "what is not named is kept");
        assert!(listed[0].args.is_empty(), "the arguments are written whole");
        assert_eq!(listed[0].tools, ["find"]);

        automation_step_mcp_remove(listed[0].id).unwrap();
        assert!(servers().is_empty());
        assert!(automation_step_mcp_remove(listed[0].id).is_err(), "a server that is gone is not found");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **Which outputs Amenbo fills reaches the screen** (`AMB-D-1234`): an error way out's three say
    /// which they are, so the panel can set them apart from a person's and leave them unedited, and a
    /// person's output says nothing of it.
    #[test]
    fn an_output_amenbo_fills_says_which_it_is() {
        use amenbo_core::model::AutomationPortFill;
        let port = |name: &str, fills: Option<AutomationPortFill>| AutomationPort {
            id: 1,
            owner_kind: AutomationPortOwner::Exit,
            owner_id: 1,
            direction: AutomationPortDirection::Out,
            name: name.into(),
            kind: AutomationPortKind::Value,
            required: false,
            order_key: "a".into(),
            place_at: None,
            ext: None,
            fills,
            room_path: None,
            rewrites: None,
            created_at: amenbo_core::time::Timestamp::now(),
            updated_at: amenbo_core::time::Timestamp::now(),
        };
        for fill in AutomationPortFill::ALL {
            let json = serde_json::to_value(port_dto(port(fill.name(), Some(fill)))).unwrap();
            assert_eq!(json["fills"], fill.as_str());
        }
        let json = serde_json::to_value(port_dto(port("summary", None))).unwrap();
        assert!(json.get("fills").is_none(), "a person's output carries no fills");
    }
}
