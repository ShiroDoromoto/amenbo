//! Domain operations (CRUD, reordering, completion, rehoming).
//!
//! **Deletes are hard deletes** (`DELETE`). One rule governs them:
//!
//! **A subtree is removed explicitly by the delete op, children first** — never left to an implicit schema
//! `CASCADE`. That covers the entities (`project delete` removes that project's tasks, decisions and
//! dimensions before the project row itself) and equally the rows hanging off them: comments, dependency
//! edges, commit anchors, dimension values, assignments, decision links. Each of those is a row a person
//! can point at, and a row deleted by a constraint is deleted where no code can see it — so what goes must
//! go through an op that read its id first (`AMB-D-403`). Only Amenbo's own settings — the per-project
//! ones (`plugin_config` / `plugin_enable`, and the three a project's notifications are written on) and
//! the credentials beside them (`secret`) — ride the schema, having nothing to tell.
//!
//! The polymorphic children are the ones no constraint *could* cover: `attachment` (a reference
//! discriminated by `target_type`) and a `secret`'s `owner_id` (discriminated by `area`). The delete op
//! sweeps its own — [`sweep_polymorphic`] for the first, [`secret::forget_owner`] for the second — ahead
//! of the row they hang off.
//!
//! The one settings row that does **not** ride the schema is a project's selection of a notification
//! target ([`notify::delete_target`]): the target's own delete is stopped by it (`RESTRICT`), which is
//! how the count a screen asks for — "two projects use this" — is read before anything goes.
//!
//! **Mutations issue SQL straight at the source of truth (the read-model).** Every mutator takes only the
//! [`WriteTx`] (`BEGIN IMMEDIATE`) the caller opened, and reads both its `before` snapshot and any existence
//! check **inside that transaction**, through [`crate::store_engine::read`].
//!
//! **A write that records no observation event stays inside `ops`.** The public mutators write the event
//! for what they did in the same transaction; the pieces they are built from — [`emit_create`],
//! [`emit_update`] and the `task` / `decision` `delete_subtree` sweeps — write rows only, so they are
//! `pub(in crate::ops)`: a new path elsewhere in the crate cannot reach the rows without going through an
//! op that tells.

pub mod attachment;
pub mod automation;
pub mod automation_builtin;
pub mod automation_builtin_close;
pub mod automation_builtin_cut;
pub mod automation_builtin_defer;
pub mod automation_builtin_fetch;
pub mod automation_builtin_fold;
pub mod automation_builtin_hand_back;
pub mod automation_builtin_make;
pub mod automation_builtin_split;
pub mod automation_builtin_take;
pub mod automation_builtin_wait;
pub mod automation_clean_room;
pub mod automation_clean_room_view;
pub mod automation_export;
pub mod automation_failure;
pub mod automation_import;
pub mod automation_rehearse;
pub mod automation_report;
pub mod automation_room;
pub mod automation_run;
/// What the automation reads for each run, as the runs going at once grow in number (`AMB-D-1282`).
#[cfg(test)]
mod automation_scaling;
pub mod automation_script;
pub mod automation_step;
pub mod automation_stop;
pub mod automation_view;
pub mod commit;
pub mod decision;
pub mod dependency;
pub mod dimension;
mod event;
pub mod comment;
pub mod notify;
pub mod project;
pub mod secret;
pub mod task;
pub mod user;

use crate::error::{Error, Result};
use crate::model::AttachmentTarget;
use crate::order::key_between;
use crate::store_engine::{Record, WriteTx};

/// The session a task or a decision was made in, as it is handed to the create (`AMB-D-897`) — the
/// pane it was typed in, what that pane was called at the time, and the handle its conversation is
/// resumed from. It becomes a [`crate::model::TaskMadeIn`] or a [`crate::model::DecisionMadeIn`] row
/// written in the same transaction as the record it belongs to.
///
/// **The create does not go looking for it.** The values arrive from whoever typed the command and
/// from nowhere else: read inside the create, they would be read from whatever process happened to be
/// running — a GUI started from a pane would then stamp that pane on every task made in it, and a test
/// could not set them at all, the environment being one thing a whole test binary shares (`AMB-D-897`).
///
/// `None` on the create is a record made outside the talk window, and it writes no row.
#[derive(Clone, Debug)]
pub struct MadeIn {
    /// The id of the pane it was made in ([`crate::frames::SavedPane::id`]).
    pub pane: String,
    /// What that pane was called at the time, or `None` for a pane nobody had named.
    pub pane_name: Option<String>,
    /// The handle that pane's provider is resumed from ([`crate::frames::SavedPane::resume`]), or
    /// `None` for a pane there is no way back into.
    pub pane_resume: Option<String>,
}

impl MadeIn {
    /// The three values as a caller reads them off the environment, or `None` where there is no pane
    /// to name — which is every `amenbo` typed outside the talk window.
    ///
    /// **A blank pane is no pane.** A variable can be inherited set to nothing, and a row carrying an
    /// empty id is worse than no row: it is read back as a session that existed and cannot be found,
    /// where the absent row correctly says the record was made outside the window.
    pub fn from_pane(
        pane: Option<String>,
        pane_name: Option<String>,
        pane_resume: Option<String>,
    ) -> Option<Self> {
        let pane = pane.filter(|p| !p.trim().is_empty())?;
        Some(MadeIn { pane, pane_name, pane_resume })
    }
}

/// **A project boundary is a context boundary.** Rejects any edge that spans projects — decision↔decision
/// (supersedes / amends / builds_on), decision↔task, task↔task (dependency). Each project is worked by its
/// own AI agent, and an agent assembles its context by **following the references it can follow**. A
/// crossing edge is one of those references: the moment it exists, the contents of one project's decisions
/// and tasks have a path into the other's context. **The inbox (`project_id` of `None`) belongs to no
/// project**, so an edge with the inbox on either end is no crossing at all and goes through — only two
/// *real, distinct* projects break this invariant.
pub(crate) fn crosses_projects(a: Option<i64>, b: Option<i64>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x != y)
}

/// [`crosses_projects`] as a guard: rejects the edge, naming what it was.
pub(crate) fn guard_same_project(
    a: Option<i64>,
    b: Option<i64>,
    what: &str,
) -> Result<()> {
    if crosses_projects(a, b) {
        return Err(Error::invalid(
            format!("{what} would cross projects — a project's context must not leak into another"),
        ));
    }
    Ok(())
}

/// Emit every field of a newly created record to the source of truth (**one logical operation = one
/// transaction**). *What* gets written is decided solely by the projection in
/// [`crate::store_engine::record`]; all this function decides is the **destination** — this operation's
/// `BEGIN IMMEDIATE` transaction ([`WriteTx`]). A `?` on the way out drops the guard before commit and
/// **nothing lands**: a partially written row is structurally impossible.
pub(in crate::ops) fn emit_create(tx: &WriteTx<'_>, rec: Record) -> Result<()> {
    for (col, val) in rec.fields {
        tx.set_field(rec.dataset, rec.id, col, val)?;
    }
    Ok(())
}

/// Emit only the columns an update actually changed (same destination rule as [`emit_create`]). The `before`
/// snapshot and the existence check are read from the same `tx` ([`crate::store_engine::read`]), so the write
/// lands **on top of the state it was computed from** — take `before` outside the transaction and another
/// process can write the same row in between, making the diff read as "unchanged" and silently dropping the
/// write.
pub(in crate::ops) fn emit_update(tx: &WriteTx<'_>, before: Record, after: Record) -> Result<()> {
    for (col, val) in after.changed_from(&before) {
        tx.set_field(after.dataset, after.id, col, val)?;
    }
    Ok(())
}

/// Hard-delete the polymorphic children — `attachment` rows — of an entity being deleted. What
/// `attachment.target_id` points at is decided by its sibling column `target_type`, so it can carry no
/// `REFERENCES` clause and the schema's `ON DELETE` will not look after it — the delete op that removes the
/// parent sweeps them instead (leave them and the row outlives the entity it hung off, unreachable, while
/// its `blob_hash` stays in the GC root set and keeps the bytes alive for good). Returns the blob hashes the
/// deleted attachments pointed at: the bytes live out of band, so they do not go with the row — they are
/// reclaimed only once nothing references them, and this is the only moment the candidates are knowable
/// (with the rows gone there is nobody left to ask which blobs were orphaned). **Reclamation happens after
/// commit**, so all we do here is hand the candidates back; a caller with no return value to carry them up
/// in hands them to the transaction instead ([`WriteTx::let_blobs_go`]). What may be swept is named as an
/// [`AttachmentTarget`], not as text: a caller can only say one of the
/// things the column's `CHECK` accepts, so a sweep for something nothing can hang off — which would compile,
/// run, and quietly match no row — is not sayable.
pub(crate) fn sweep_polymorphic(
    tx: &WriteTx<'_>,
    target_type: AttachmentTarget,
    target_id: i64,
) -> Result<Vec<String>> {
    let orphaned = crate::store_engine::read::blob_hashes_for_target(tx.conn(), target_type, target_id)?;
    tx.delete_records_for_target(target_type, target_id)?;
    Ok(orphaned)
}

/// Scaffolding for the ops unit tests. Mutations issue SQL straight at the source of truth, so the tests open
/// an in-memory engine too and run **inside a single transaction** (reads through the same `tx` see the
/// writes even with no commit).
#[cfg(test)]
pub(crate) mod test_support {
    use crate::store_engine::{StoreEngine, WriteTx};

    /// Open an in-memory engine and hand one write transaction to `f` (never committed — every assertion
    /// reads back through the same `tx`).
    pub(crate) fn with_tx(f: impl FnOnce(&WriteTx<'_>)) {
        let engine = new_engine();
        let tx = engine.write().expect("write transaction");
        f(&tx);
    }

    /// [`with_tx`], with the transaction opened in `language` — what the store's write door does from
    /// the reader's settings ([`crate::store_engine::WriteTx::write_in`]).
    pub(crate) fn with_tx_in(language: &str, f: impl FnOnce(&WriteTx<'_>)) {
        let engine = new_engine();
        let mut tx = engine.write().expect("write transaction");
        tx.write_in(language);
        f(&tx);
    }

    /// [`with_tx`], on an engine that keeps a run log ([`crate::run_log`]) — so the rounds a run finishes
    /// are gathered, and [`WriteTx::queued_rounds`] can read them before the commit writes them.
    pub(crate) fn with_tx_keeping_runs(f: impl FnOnce(&WriteTx<'_>)) {
        let mut engine = new_engine();
        let base = std::path::Path::new("/nonexistent-run-log");
        engine.keep_run_logs_in(crate::run_log::Place { runs: base.join("runs"), blobs: base.join("blobs") });
        let tx = engine.write().expect("write transaction");
        f(&tx);
    }

    /// **Open one step of a run, the work outside the store and all**, in the one transaction a test
    /// runs in ([`crate::ops::automation_step::open`] takes that work done beforehand).
    pub(crate) fn open(
        tx: &WriteTx<'_>,
        run_id: i64,
        at: crate::model::RunDefKey,
        startable: Option<&[String]>,
    ) -> crate::error::Result<crate::ops::automation_step::Opened> {
        let outside = crate::ops::automation_builtin::work_outside(tx.conn(), tx.language(), run_id, at)?;
        crate::ops::automation_step::open(tx, run_id, at, startable, outside)
    }

    /// **Let an automation have as many runs going at once as one role may hold**
    /// ([`crate::model::MAX_ROLE_HEADCOUNT`]), for a test that stands several side by side.
    pub(crate) fn room_for_runs(tx: &WriteTx<'_>, automation_id: i64) {
        room_for(tx, automation_id, crate::model::MAX_ROLE_HEADCOUNT);
    }

    /// **Let an automation have `n` runs going at once** — its roles' headcount added up to `n`. Its first
    /// role (every automation has one) is given what the others leave of `n`, and where a version of it is
    /// saved the draft is saved again, since a launch copies the newest saved version
    /// ([`crate::ops::automation_run::seats`]). Where a launch is standing, the role is given the same
    /// headcount on it too, as a person would for that launch
    /// ([`crate::ops::automation_run::launch_headcount_set`]).
    pub(crate) fn room_for(tx: &WriteTx<'_>, automation_id: i64, n: u32) {
        use crate::ops::automation::{role_update, version_add, RoleChange};
        let roles = crate::store_engine::read::automation_roles_of(tx.conn(), automation_id).expect("read roles");
        let (first, others) = roles.split_first().expect("an automation always has a role");
        let rest: u32 = others.iter().map(|r| r.headcount).sum();
        let headcount = n.checked_sub(rest).filter(|h| *h >= 1).expect("the other roles leave room");
        role_update(tx, first.id, RoleChange { headcount: Some(headcount), ..RoleChange::default() })
            .expect("set the headcount");
        if crate::store_engine::read::automation_version_latest(tx.conn(), automation_id).expect("read").is_some() {
            version_add(tx, automation_id).expect("save the headcount");
        }
        if let Some(launch) =
            crate::store_engine::read::automation_launch_standing(tx.conn(), automation_id).expect("read")
        {
            crate::ops::automation_run::launch_headcount_set(tx, launch.id, first.id, headcount)
                .expect("set the headcount for the launch");
        }
    }

    /// **Save an automation's draft as its next version, where the draft holds anything its newest version
    /// does not** — a launch reads only a saved version
    /// ([`crate::ops::automation_run::ReadsFrom::Saved`]), and one nobody has saved is refused. Written
    /// down without asking the launch check ([`crate::ops::automation::version_add`]), so a test of what
    /// the check refuses still has a version to launch. One that does not exist, or that is kept only to
    /// be written out — which is not saved — is left as it is: a launch refuses it before reading a
    /// version.
    pub(crate) fn save_draft(tx: &WriteTx<'_>, automation_id: i64) {
        let conn = tx.conn();
        let Some(automation) = crate::store_engine::read::automation(conn, automation_id).expect("read") else {
            return;
        };
        if automation.export_only {
            return;
        }
        let saved = crate::store_engine::read::automation_version_latest(conn, automation_id).expect("read").is_some();
        if !saved || crate::ops::automation::unsaved(conn, automation_id).expect("read") {
            crate::ops::automation::version_add(tx, automation_id).expect("save the draft");
        }
    }

    /// [`save_draft`], then [`crate::ops::automation_run::launch`].
    pub(crate) fn launch_saved(
        tx: &WriteTx<'_>,
        automation_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
    ) -> crate::error::Result<crate::model::AutomationRun> {
        save_draft(tx, automation_id);
        crate::ops::automation_run::launch(tx, automation_id, by)
    }

    /// [`save_draft`], then [`crate::ops::automation_run::launch_handing`] of the saved version.
    pub(crate) fn launch_handing_saved(
        tx: &WriteTx<'_>,
        automation_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        handed: &crate::ops::automation_run::HandedAtLaunch,
    ) -> crate::error::Result<crate::model::AutomationRun> {
        save_draft(tx, automation_id);
        crate::ops::automation_run::launch_handing(tx, automation_id, by, handed)
    }

    /// [`save_draft`], then [`crate::ops::automation_run::start`].
    pub(crate) fn start_saved(
        tx: &WriteTx<'_>,
        automation_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
    ) -> crate::error::Result<crate::ops::automation_run::Started> {
        save_draft(tx, automation_id);
        crate::ops::automation_run::start(tx, automation_id, by)
    }

    /// [`save_draft`] of the trigger's automation, then [`crate::ops::automation_run::fire`].
    pub(crate) fn fire_saved(
        tx: &WriteTx<'_>,
        trigger_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        now: crate::time::Timestamp,
        said: Option<&crate::ops::automation_run::ScriptsSaid>,
        from_file: Option<&crate::ops::automation_run::TriggerFileSaid>,
        files: &[crate::ops::automation_run::TriggerFileRead],
    ) -> crate::error::Result<Option<crate::ops::automation_run::Fired>> {
        if let Some(trigger) = crate::store_engine::read::automation_trigger(tx.conn(), trigger_id).expect("read") {
            save_draft(tx, trigger.automation_id);
        }
        crate::ops::automation_run::fire(tx, trigger_id, by, now, said, from_file, files)
    }

    /// [`fire_saved`], then **the run the launch the trigger joined is given next** — what the app's look
    /// starts once a trigger has filed a task or written a pending start
    /// ([`crate::ops::automation_run::top_up`]). `None` where the trigger was held back, or where the
    /// launch has no room or nothing waiting.
    pub(crate) fn fired_run(
        tx: &WriteTx<'_>,
        trigger_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        now: crate::time::Timestamp,
        said: Option<&crate::ops::automation_run::ScriptsSaid>,
        from_file: Option<&crate::ops::automation_run::TriggerFileSaid>,
        files: &[crate::ops::automation_run::TriggerFileRead],
    ) -> crate::error::Result<Option<crate::model::AutomationRun>> {
        if fire_saved(tx, trigger_id, by, now, said, from_file, files)?.is_none() {
            return Ok(None);
        }
        let trigger = crate::store_engine::read::automation_trigger(tx.conn(), trigger_id)?.expect("the trigger");
        let launch = crate::store_engine::read::automation_launch_standing(tx.conn(), trigger.automation_id)?
            .expect("the launch it joined");
        crate::ops::automation_run::top_up(tx, launch.id, by)
    }

    /// **Open the step `run_id` waits for**, the work outside the store and all ([`open`]) — where a run
    /// of a role started by a trigger starts its round, the round takes its pending start here
    /// ([`crate::ops::automation_step::open`]).
    pub(crate) fn open_next(
        tx: &WriteTx<'_>,
        run_id: i64,
        startable: Option<&[String]>,
    ) -> crate::ops::automation_step::Opened {
        let crate::ops::automation_run::Waiting::Step(next) =
            crate::ops::automation_run::next_def(tx.conn(), run_id).expect("next")
        else {
            panic!("the run waits for a step");
        };
        open(tx, run_id, next.key(), startable).expect("open")
    }

    /// **Have the role an automation was born with start its round at `placement`** (`AMB-D-1123`), and
    /// answer that role's id. A test that needs a run to start somewhere names it this way.
    pub(crate) fn start_at(tx: &WriteTx<'_>, automation_id: i64, placement: i64) -> i64 {
        use crate::ops::automation::{role_update, RoleChange};
        let born = crate::store_engine::read::automation_roles_of(tx.conn(), automation_id)
            .expect("read roles")
            .remove(0);
        let change = RoleChange { entry_placement_id: Some(Some(placement)), ..RoleChange::default() };
        role_update(tx, born.id, change).expect("where the role starts").id
    }

    /// **Give a task to a role** — the built-in that takes a task, in a run in that role's seats, takes
    /// only a task of it.
    pub(crate) fn give_to(tx: &WriteTx<'_>, task: i64, role: i64) {
        let patch = super::task::TaskPatch { role_id: Some(role), ..Default::default() };
        super::task::update(tx, task, patch).expect("give the task to the role");
    }

    /// An empty in-memory engine (`let tx = &e.write().unwrap();` opens a write transaction).
    pub(crate) fn new_engine() -> StoreEngine {
        StoreEngine::open_in_memory().expect("in-memory engine")
    }

    /// **One action of one step, placed on one automation** — the smallest thing a run can walk
    /// (`AMB-D-949`), and what a test that needs one spot on a picture asks for. `agent` is chosen for
    /// the step at that placement (`AMB-D-960`).
    pub(crate) fn mk_placed(
        tx: &WriteTx<'_>,
        automation: &crate::model::Automation,
        name: &str,
        prompt: &str,
        agent: &str,
    ) -> (crate::model::AutomationAction, crate::model::AutomationPlacement) {
        let action = crate::ops::automation::action_from_prompt(
            tx,
            Some(automation.project_id),
            crate::ops::automation::NewStep::new(name, prompt),
            &[],
            &[],
        )
        .expect("write the action");
        let placement = crate::ops::automation::placement_add(tx, automation.id, action.id)
            .expect("place it");
        let step = action.entry_step_id.expect("an entry step");
        crate::ops::automation::placement_step_set(tx, placement.id, step, agent, None)
            .expect("choose who carries it out");
        (action, placement)
    }

    /// **The id the step a step execution ran keys one way out by**, found by its name — what a test
    /// that reads "leave by `found`" hands `step-done`, which takes the id (`AMB-D-961`). `None` where
    /// the step declares no such way out.
    pub(crate) fn way_out(tx: &WriteTx<'_>, run_step_id: i64, name: &str) -> Option<i64> {
        let step = crate::store_engine::read::automation_run_step(tx.conn(), run_step_id).ok()??;
        let def = crate::ops::automation_run::def_of(tx.conn(), &step).ok()??;
        let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&def.exits).ok()?;
        exits.into_iter().find(|e| e.name == name).map(|e| e.id)
    }

    /// **The id of one output a run's step declares**, by its name — on the way out `exit` keys where it
    /// says one, and otherwise on the first way out that declares the name. `step-out` takes the id.
    pub(crate) fn out_port(
        tx: &WriteTx<'_>,
        run_step_id: i64,
        exit: Option<i64>,
        name: &str,
    ) -> i64 {
        let step = crate::store_engine::read::automation_run_step(tx.conn(), run_step_id)
            .expect("read")
            .expect("the step execution");
        let def = crate::ops::automation_run::def_of(tx.conn(), &step).expect("read").expect("the step it ran");
        let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&def.exits).expect("exits");
        exits
            .iter()
            .filter(|e| exit.is_none() || Some(e.id) == exit)
            .find_map(|e| e.outs.iter().find(|p| p.name == name))
            .map(|p| p.id)
            .unwrap_or_else(|| panic!("no output '{name}' on step execution {run_step_id}"))
    }

    /// **The id of one input a run's step declares**, by its name — what the values handed to it key.
    pub(crate) fn in_port(tx: &WriteTx<'_>, run_step: &crate::model::AutomationRunStep, name: &str) -> i64 {
        let def = crate::ops::automation_run::def_of(tx.conn(), run_step).expect("read").expect("the step it ran");
        let ins: Vec<crate::model::RunDefIn> = serde_json::from_str(&def.ins).expect("ins");
        ins.iter()
            .find(|i| i.port.name == name)
            .map(|i| i.port.id)
            .unwrap_or_else(|| panic!("no input '{name}' on step execution {}", run_step.id))
    }

    /// **The id of one way out a box declares**, by its name — `None` being the done one.
    pub(crate) fn exit_id(
        tx: &WriteTx<'_>,
        owner: crate::model::AutomationOwner,
        owner_id: i64,
        name: Option<&str>,
    ) -> i64 {
        crate::store_engine::read::automation_exit_by_name(tx.conn(), owner, owner_id, name)
            .expect("read")
            .expect("the way out")
            .id
    }

    /// The one step a [`mk_placed`] action holds.
    pub(crate) fn only_step(
        tx: &WriteTx<'_>,
        action: &crate::model::AutomationAction,
    ) -> crate::model::AutomationStep {
        crate::store_engine::read::automation_action_step(
            tx.conn(),
            action.entry_step_id.expect("an entry step"),
        )
        .expect("read")
        .expect("the step")
    }

    /// **A way out of a [`mk_placed`] action**, declared the way an action of one step carries it: on
    /// the action, on its step, and joined by the line inside that returns the step's to the action's.
    pub(crate) fn mk_exit(tx: &WriteTx<'_>, action: &crate::model::AutomationAction, name: &str) {
        use crate::model::{AutomationOwner, AutomationPictureOwner};
        use crate::ops::automation::{edge_add, exit_add, EdgeTarget};
        let step = only_step(tx, action);
        exit_add(tx, AutomationOwner::Action, action.id, Some(name)).expect("the action's way out");
        exit_add(tx, AutomationOwner::Step, step.id, Some(name)).expect("the step's way out");
        edge_add(
            tx,
            AutomationPictureOwner::Action,
            step.id,
            Some(name),
            EdgeTarget::Exit(Some(name.to_string())),
            None,
        )
        .expect("the line back to the action's way out");
    }

    /// **An output on one way out of a [`mk_placed`] action**, declared on the action's way out and on
    /// the step's of the same name, and wired from the step's into the action's across its edge.
    ///
    /// It is declared past the refusal of a `task_take` output ([`crate::ops::automation::port_add`]):
    /// a store written before that refusal can hold an action of a person's that takes a task, and
    /// this is how the tests of the run side draw one.
    pub(crate) fn mk_out(
        tx: &WriteTx<'_>,
        action: &crate::model::AutomationAction,
        exit: Option<&str>,
        name: &str,
        kind: crate::model::AutomationPortKind,
        required: bool,
    ) {
        use crate::model::{
            AutomationOwner, AutomationPictureOwner, AutomationPortDirection, AutomationPortOwner,
            ACTION_BOUNDARY,
        };
        use crate::ops::automation::{declare_port, wire_add};
        let step = only_step(tx, action);
        for (owner, id) in [(AutomationOwner::Action, action.id), (AutomationOwner::Step, step.id)] {
            let way_out = crate::store_engine::read::automation_exit_by_name(tx.conn(), owner, id, exit)
                .expect("read")
                .expect("the way out");
            declare_port(
                tx,
                AutomationPortOwner::Exit,
                way_out.id,
                AutomationPortDirection::Out,
                name,
                kind,
                required,
            )
            .expect("output");
        }
        wire_add(tx, AutomationPictureOwner::Action, step.id, exit, name, ACTION_BOUNDARY, name)
            .expect("the wire out to the action");
    }

    /// **An input of a [`mk_placed`] action**, declared on the action and on its step, and wired from
    /// the action to the step across its edge.
    pub(crate) fn mk_in(
        tx: &WriteTx<'_>,
        action: &crate::model::AutomationAction,
        name: &str,
        kind: crate::model::AutomationPortKind,
        required: bool,
    ) {
        use crate::model::{
            AutomationPictureOwner, AutomationPortDirection, AutomationPortOwner, ACTION_BOUNDARY,
        };
        use crate::ops::automation::{port_add, wire_add};
        let step = only_step(tx, action);
        let owners = [(AutomationPortOwner::Action, action.id), (AutomationPortOwner::Step, step.id)];
        for (owner, id) in owners {
            port_add(tx, owner, id, AutomationPortDirection::In, name, kind, required).expect("input");
        }
        wire_add(tx, AutomationPictureOwner::Action, ACTION_BOUNDARY, None, name, step.id, name)
            .expect("the wire in from the action");
    }

    /// One axis carrying one value, in the given project. Returns the value's id — what a classification
    /// names.
    pub(crate) fn mk_value(tx: &WriteTx<'_>, project_id: i64, axis: &str, value: &str) -> i64 {
        let dimension = crate::ops::dimension::add(
            tx,
            project_id,
            crate::ops::dimension::NewDimension {
                name: axis.to_string(),
                notes: String::new(),
                cardinality: crate::model::DimensionCardinality::Single,
                ordered: false,
                role: crate::model::DimensionRole::None,
                show_on_card: false,
                required: false,
                applies_to: crate::model::DimensionAppliesTo::Both,
                sequential: false,
                slug: None,
            },
        )
        .expect("add dimension")
        .id;
        crate::ops::dimension::value_add(tx, dimension, value, None).expect("add value").id
    }

    /// Create one inbox task (no project) and return its id.
    /// **Close the task, then end the run**, after one way out of a placement: the built-in that closes
    /// it placed on the automation, the line to it, and the line from it to the end. A run does not end
    /// with the task it took still in progress (`AMB-D-967`), so this is what an automation that ends
    /// after its work draws.
    pub(crate) fn mk_closed_after(
        tx: &WriteTx<'_>,
        automation: &crate::model::Automation,
        from: i64,
        exit: Option<&str>,
    ) -> crate::model::AutomationPlacement {
        use crate::model::AutomationPictureOwner;
        use crate::ops::automation::{edge_add, placement_add, EdgeTarget};
        let close = crate::ops::automation_builtin::action(tx, "close_task").expect("the built-in's action");
        let close = placement_add(tx, automation.id, close.id).expect("place it");
        let on = AutomationPictureOwner::Automation;
        edge_add(tx, on, from, exit, EdgeTarget::Go(close.id), None).expect("on to the close");
        edge_add(tx, on, close.id, None, EdgeTarget::Done, None).expect("and the end");
        close
    }

    pub(crate) fn mk_task(tx: &WriteTx<'_>, title: &str) -> i64 {
        mk_task_in(tx, title, None)
    }

    /// Have `dirs` be the folders linked to `project_id`, and no others of any project's, answering their
    /// binding rows' ids in the order given.
    pub(crate) fn link_folders(tx: &WriteTx<'_>, project_id: i64, dirs: &[&str]) -> Vec<i64> {
        let mut reg = crate::binding::Registry::default();
        reg.project_dirs.entry(project_id).or_default().extend(dirs.iter().map(|dir| dir.to_string()));
        crate::overview::write_bindings(tx, &reg).expect("link the folders");
        let held = crate::overview::bound_folders(tx.conn()).expect("folders");
        dirs.iter().map(|dir| held.iter().find(|f| f.dir == *dir).expect("linked").id).collect()
    }

    /// Create one task in the given project (`None` for the inbox) and return its id. **Both stages of the
    /// creation** run here (`AMB-D-554`), so what the fixture hands back is a task there is nothing left to
    /// write on — which is what every test that reserves it, lists it or ends it is asking for. A test about
    /// the first stage calls `task::add` itself and stops there.
    pub(crate) fn mk_task_in(tx: &WriteTx<'_>, title: &str, project_id: Option<i64>) -> i64 {
        let id = super::task::add(
            tx,
            super::task::NewTask {
                title: title.to_string(),
                project_id,
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: None,
                at_binding_id: None,
                role_id: None,
                made_in_run_step_id: None,
                made_in: None,
            },
        )
        .expect("add task")
        .id;
        super::task::finish_creating(tx, id, crate::model::ActorKind::Ai).expect("finish creating the task");
        id
    }

    /// Create one decision in the given project and return its id — a decision always sits in one
    /// (there is no inbox on that side).
    pub(crate) fn mk_decision_in(tx: &WriteTx<'_>, title: &str, project_id: i64) -> i64 {
        super::decision::add(
            tx,
            super::decision::NewDecision {
                proposed_by: None,
                title: title.to_string(),
                body: String::new(),
                project_id,
                made_in: None,
            },
        )
        .expect("add decision")
        .id
    }

    /// Create one project and return its id.
    pub(crate) fn mk_project(tx: &WriteTx<'_>, name: &str) -> i64 {
        super::project::add(
            tx,
            super::project::NewProject {
                name: name.to_string(),
                view: crate::model::View::List,
                notes: String::new(),
                color: None,
            },
        )
        .expect("add project")
        .id
    }

    /// The outbox's head — the cursor a test takes just before the step whose events it reads.
    pub(crate) fn outbox_head(tx: &WriteTx<'_>) -> i64 {
        crate::store_engine::outbox::outbox_head(tx.conn()).expect("the outbox head")
    }

    /// The observation events the outbox gained after `after`, oldest first, as `(event, actor, new
    /// state)`. The ledger's own `store.changed` is left out: it says nothing about which event happened.
    pub(crate) fn events_after(tx: &WriteTx<'_>, after: i64) -> Vec<(String, String, Option<String>)> {
        use crate::store_engine::outbox::{events_since, OutboxSlice};
        let OutboxSlice::Events { rows, .. } = events_since(tx.conn(), after, 10_000).expect("the outbox")
        else {
            panic!("nothing was trimmed from the outbox");
        };
        rows.into_iter()
            .filter(|r| r.event != crate::lifecycle::name::STORE_CHANGED)
            .map(|r| (r.event, r.actor, r.new_state))
            .collect()
    }

    /// One event as [`events_after`] reads it back, written by the AI facet — the only actor whose events
    /// a notification sends (`AMB-D-473`).
    pub(crate) fn by_ai(event: &str, new_state: Option<&str>) -> (String, String, Option<String>) {
        (event.to_string(), crate::model::ActorKind::Ai.as_str().to_string(), new_state.map(str::to_string))
    }
}

/// No edge may cross a project boundary — from any entry point.
#[cfg(test)]
mod cross_project_tests {
    use super::test_support::{mk_project, mk_task_in, mk_value, with_tx};
    use crate::store_engine::WriteTx;

    fn mk_decision(tx: &WriteTx<'_>, project_id: i64, title: &str) -> i64 {
        super::decision::add(
            tx,
            super::decision::NewDecision { project_id, title: title.to_string(), body: String::new(), made_in: None, proposed_by: None },
        )
        .expect("add decision")
        .id
    }

    /// Decision↔decision (supersede / amend / builds_on all funnel into `put_edge`).
    #[test]
    fn a_decision_edge_cannot_cross_projects() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let (da, db) = (mk_decision(tx, a, "A の決定"), mk_decision(tx, b, "B の決定"));
            let same = mk_decision(tx, a, "A のもう 1 つ");

            for r in [
                super::decision::supersede(tx, db, da).err(),
                super::decision::amend(tx, db, da).err(),
                super::decision::builds_on(tx, db, da).err(),
            ] {
                let e = r.expect("a crossing must be rejected");
                assert_eq!(e.code(), "invalid_value", "{e}");
            }
            // Within one project it goes through (what we blocked is the crossing, not the edge itself).
            super::decision::builds_on(tx, same, da).expect("within one project it goes through");
        });
    }

    /// Decision↔task. An inbox task belongs to no project, so it constitutes no crossing and goes through.
    #[test]
    fn a_decision_task_link_cannot_cross_projects_but_the_inbox_is_not_a_project() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let da = mk_decision(tx, a, "A の決定");
            let tb = mk_task_in(tx, "B のタスク", Some(b));
            let ta = mk_task_in(tx, "A のタスク", Some(a));
            let inbox = mk_task_in(tx, "受信箱のタスク", None);

            let e = super::decision::link(tx, da, tb).expect_err("a crossing must be rejected");
            assert_eq!(e.code(), "invalid_value", "{e}");
            super::decision::link(tx, da, ta).expect("within one project it goes through");
            super::decision::link(tx, da, inbox).expect("the inbox has no project, so this is no crossing");
        });
    }

    /// Task↔task (dependency). A task in another project cannot be named as a blocker.
    #[test]
    fn a_dependency_cannot_cross_projects() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let ta = mk_task_in(tx, "A のタスク", Some(a));
            let ta2 = mk_task_in(tx, "A のもう 1 つ", Some(a));
            let tb = mk_task_in(tx, "B のタスク", Some(b));

            let e = super::dependency::add(tx, ta, tb, None).expect_err("a crossing must be rejected");
            assert_eq!(e.code(), "invalid_value", "{e}");
            super::dependency::add(tx, ta, ta2, None).expect("within one project it goes through");
        });
    }

    /// Task↔dimension value (a classification). Naming another project's axis means reading what that
    /// project calls its axes and what values they offer — the same crossing as any other edge. An inbox
    /// task belongs to no project, so classifying it is no crossing.
    #[test]
    fn a_classification_cannot_cross_projects_but_the_inbox_is_not_a_project() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let va = mk_value(tx, a, "分類", "バグ");
            let vb = mk_value(tx, b, "分類", "バグ");
            let ta = mk_task_in(tx, "A のタスク", Some(a));
            let inbox = mk_task_in(tx, "受信箱のタスク", None);

            let e = super::dimension::set(tx, ta, vb).expect_err("a crossing must be rejected");
            assert_eq!(e.code(), "invalid_value", "{e}");
            super::dimension::set(tx, ta, va).expect("within one project it goes through");
            super::dimension::set(tx, inbox, vb).expect("the inbox has no project, so this is no crossing");
        });
    }

    /// The same re-check, for a classification: a task filed on this project's axis cannot be re-homed
    /// while it is still filed there.
    #[test]
    fn moving_a_task_cannot_leave_a_classification_crossing_projects() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let ta = mk_task_in(tx, "A のタスク", Some(a));
            let value = mk_value(tx, a, "分類", "バグ");
            super::dimension::set(tx, ta, value).expect("a classification within one project");

            let e = super::task::move_to(tx, ta, Some(b), super::Position::Bottom, crate::model::ActorKind::Ai)
                .expect_err("a move that would leave a crossing must be rejected");
            assert_eq!(e.code(), "invalid_value", "{e}");

            // Clear the classification and it moves — the same "we never cut edges silently" rule the
            // dependency case follows.
            super::dimension::unset(tx, ta, value).expect("clear the classification");
            super::task::move_to(tx, ta, Some(b), super::Position::Bottom, crate::model::ActorKind::Ai).expect("once cleared, it moves");
        });
    }

    /// An edge that was legal when it was made becomes a crossing once one of its ends moves — so moves are
    /// checked too. A guard at creation time alone cannot hold the invariant.
    #[test]
    fn moving_a_task_cannot_leave_an_edge_crossing_projects() {
        with_tx(|tx| {
            let (a, b) = (mk_project(tx, "A"), mk_project(tx, "B"));
            let ta = mk_task_in(tx, "A のタスク", Some(a));
            let blocker = mk_task_in(tx, "A のブロッカー", Some(a));
            super::dependency::add(tx, ta, blocker, None).expect("a dependency within one project");

            let e = super::task::move_to(tx, ta, Some(b), super::Position::Bottom, crate::model::ActorKind::Ai)
                .expect_err("a move that would leave a crossing must be rejected");
            assert_eq!(e.code(), "invalid_value", "{e}");

            // Detach the dependency and it moves (whether to detach is the caller's call — we never cut
            // edges silently).
            super::dependency::remove(tx, ta, blocker).expect("detach the dependency");
            super::task::move_to(tx, ta, Some(b), super::Position::Bottom, crate::model::ActorKind::Ai).expect("once detached, it moves");
        });
    }
}

/// The session a record was made in, as the create is handed it (`AMB-D-897`).
#[cfg(test)]
mod made_in_tests {
    use super::MadeIn;

    /// The door [`MadeIn::from_pane`] holds: a pane names a session, and nothing else does.
    #[test]
    fn a_blank_pane_is_no_pane() {
        assert!(
            MadeIn::from_pane(None, Some("名前".into()), Some("0f9c".into())).is_none(),
            "outside the talk window there is no pane, whatever else was handed along",
        );
        assert!(
            MadeIn::from_pane(Some("   ".into()), None, None).is_none(),
            "a variable inherited set to nothing is not a pane either",
        );
        let made_in =
            MadeIn::from_pane(Some("7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114".into()), None, None)
                .expect("a pane with neither a name nor a way back is still a pane");
        assert_eq!(made_in.pane, "7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114");
    }
}

/// A delete op takes its own children — every row that stands for a concept goes through code, and the
/// database is left nothing to sweep behind it (`AMB-D-403`).
#[cfg(test)]
mod delete_children_tests {
    use super::test_support::{mk_project, mk_task_in};
    use crate::model::{ActorKind, DimensionCardinality, DimensionRole};
    use crate::store_engine::{StoreEngine, WriteTx};

    /// An engine with the `REFERENCES` unenforced, which is what keeps these assertions about the *op*.
    /// With no constraint acting, a child that is gone is a child the op deleted, and a child the op forgot
    /// is a row left behind here — rather than a parent `DELETE` the database refused, which is what the
    /// declarations do (`AMB-D-403`) and what the constraints' own tests are for.
    fn unenforced_engine() -> StoreEngine {
        StoreEngine::open_in_memory_unchecked().expect("in-memory engine")
    }

    /// Run `f` against one unenforced write transaction (never committed, as with `with_tx`).
    fn with_unenforced_tx(f: impl FnOnce(&WriteTx<'_>)) {
        let engine = unenforced_engine();
        let tx = engine.write().expect("write transaction");
        f(&tx);
    }

    /// One integer, straight off the source of truth — the tables are being counted for emptiness, which
    /// is precisely what the read layer (built for live graphs) does not offer.
    fn scalar(tx: &WriteTx<'_>, sql: &str) -> i64 {
        tx.conn().query_row(sql, [], |r| r.get(0)).expect("count rows")
    }

    fn mk_decision(tx: &WriteTx<'_>, project_id: i64, title: &str) -> i64 {
        super::decision::add(
            tx,
            super::decision::NewDecision { project_id, title: title.to_string(), body: String::new(), made_in: None, proposed_by: None },
        )
        .expect("add decision")
        .id
    }

    fn mk_dimension(tx: &WriteTx<'_>, project_id: i64, name: &str) -> i64 {
        super::dimension::add(
            tx,
            project_id,
            super::dimension::NewDimension {
                name: name.to_string(),
                notes: String::new(),
                cardinality: DimensionCardinality::Single,
                ordered: false,
                role: DimensionRole::None,
                show_on_card: false,
                required: false,
                applies_to: crate::model::DimensionAppliesTo::Both,
                sequential: false,
                slug: None,
            },
        )
        .expect("add dimension")
        .id
    }

    /// A project with everything hanging off it: two tasks (one blocking the other), a comment, a commit
    /// anchor and a classification on each, a decision linked to both, and a second decision naming the
    /// first. Returns `(project, task, other_task, decision, dimension, value)`.
    fn seed(tx: &WriteTx<'_>) -> (i64, i64, i64, i64, i64, i64) {
        let p = mk_project(tx, "消えるPJ");
        let t = mk_task_in(tx, "消えるタスク", Some(p));
        let other = mk_task_in(tx, "並びのタスク", Some(p));
        let d = mk_decision(tx, p, "この実装の根拠");
        let d2 = mk_decision(tx, p, "その上に立つ決定");
        let dim = mk_dimension(tx, p, "分類");
        let value = super::dimension::value_add(tx, dim, "バグ", None).expect("add value").id;

        super::comment::add_comment(tx, t, ActorKind::Ai, "作業メモ").expect("comment on the task");
        super::decision::add_comment(tx, d, ActorKind::Ai, "裁定の理由").expect("comment on the decision");
        super::dependency::add(tx, t, other, None).expect("a dependency edge");
        super::commit::add(tx, t, &"a".repeat(40), None).expect("a commit anchor");
        super::dimension::set(tx, t, value).expect("classify the task");
        super::decision::link(tx, d, t).expect("link the decision to the task");
        super::decision::link(tx, d, other).expect("and to the other task");
        super::decision::builds_on(tx, d2, d).expect("an edge naming the decision");

        (p, t, other, d, dim, value)
    }

    /// Deleting a task takes its comments, the edges at both of its ends, its commit anchors, its
    /// classifications and its decision links — and touches nothing that belongs to another task.
    #[test]
    fn deleting_a_task_takes_its_own_children_only() {
        with_unenforced_tx(|tx| {
            let (_, t, other, _, _, _) = seed(tx);

            super::task::delete(tx, t, crate::model::ActorKind::Ai).expect("delete the task");

            let left = scalar(tx, &format!(
                "SELECT (SELECT COUNT(*) FROM task_comment WHERE task_id = {t})
                      + (SELECT COUNT(*) FROM task_dependency WHERE task_id = {t} OR blocked_by_id = {t})
                      + (SELECT COUNT(*) FROM task_commit WHERE task_id = {t})
                      + (SELECT COUNT(*) FROM task_dimension_value WHERE task_id = {t})
                      + (SELECT COUNT(*) FROM decision_task_link WHERE task_id = {t})"
            ));
            assert_eq!(left, 0, "no child of the deleted task is left behind");
            assert_eq!(
                scalar(tx, &format!("SELECT COUNT(*) FROM decision_task_link WHERE task_id = {other}")),
                1,
                "the other task's link to the same decision survives",
            );
        });
    }

    /// Deleting a decision takes its comments, the edges at both of its ends, and its task links.
    #[test]
    fn deleting_a_decision_takes_its_own_children() {
        with_unenforced_tx(|tx| {
            let (_, _, _, d, _, _) = seed(tx);

            super::decision::delete(tx, d).expect("delete the decision");

            let left = scalar(tx, &format!(
                "SELECT (SELECT COUNT(*) FROM decision_comment WHERE decision_id = {d})
                      + (SELECT COUNT(*) FROM decision_edge
                         WHERE decision_id = {d} OR target_decision_id = {d})
                      + (SELECT COUNT(*) FROM decision_task_link WHERE decision_id = {d})"
            ));
            assert_eq!(left, 0, "no child of the deleted decision is left behind");
        });
    }

    /// Deleting a dimension takes its values, and each value the assignments naming it. Deleting one
    /// value alone takes the same assignments — the axis-wide sweep is that step repeated.
    #[test]
    fn deleting_a_dimension_takes_its_values_and_their_assignments() {
        with_unenforced_tx(|tx| {
            let (_, _, _, _, dim, value) = seed(tx);

            super::dimension::delete(tx, dim).expect("delete the dimension");

            assert_eq!(
                scalar(tx, &format!("SELECT COUNT(*) FROM dimension_value WHERE dimension_id = {dim}")),
                0,
                "the axis's values go with it",
            );
            assert_eq!(
                scalar(tx, &format!("SELECT COUNT(*) FROM task_dimension_value WHERE value_id = {value}")),
                0,
                "and the classifications on them",
            );
        });
    }

    /// Deleting a project runs every one of those sweeps: nothing anywhere in the store still names a row
    /// the delete took.
    #[test]
    fn deleting_a_project_leaves_no_child_row_anywhere() {
        with_unenforced_tx(|tx| {
            let (p, ..) = seed(tx);

            super::project::delete(tx, p, crate::model::ActorKind::Ai).expect("delete the project");

            for table in [
                "task",
                "task_comment",
                "task_dependency",
                "task_commit",
                "task_dimension_value",
                "decision",
                "decision_comment",
                "decision_edge",
                "decision_task_link",
                "dimension",
                "dimension_value",
            ] {
                assert_eq!(
                    scalar(tx, &format!("SELECT COUNT(*) FROM {table}")),
                    0,
                    "{table} is empty once the project that owned every row is deleted",
                );
            }
        });
    }
}

/// What a conversational reference points at. Tasks and decisions have **separate number spaces**, so the
/// type prefixes `T-47` / `D-47` let a reference name its type. A bare `#47` is looked up across both spaces
/// — if the same number exists in each, it is ambiguous (and the error asks for a prefix).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    Task(i64),
    Decision(i64),
}

impl Ref {
    /// The id referenced (both are INTEGER primary keys — the conversational number itself).
    pub fn id(&self) -> i64 {
        match self {
            Ref::Task(id) | Ref::Decision(id) => *id,
        }
    }
}

/// Read a reference string as an **id** — `AMB-P-<n>` as Amenbo renders it, or the bare `<n>`. The id
/// *is* the conversational number, so this one parser covers the id arm of every resolver that takes either
/// a name or an id (project / dimension / dimension value). Empty, blank or non-decimal input gives `None` —
/// as an id it matches nothing.
///
/// `kind` scopes which namespaced form is accepted, so a ref from the wrong number space (`AMB-T-<n>` at a
/// project resolver) stays unreadable rather than resolving to that project.
pub(crate) fn parse_id_ref(kind: crate::idref::RefKind, reference: &str) -> Option<i64> {
    let s = crate::idref::strip(kind, reference.trim());
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

pub(crate) fn pick(mut hits: Vec<Ref>, input: &str) -> Result<Ref> {
    match hits.len() {
        0 => Err(Error::not_found(format!("'{input}' not found"))),
        1 => Ok(hits.pop().unwrap()),
        _ => Err(Error::AmbiguousId {
            prefix: input.to_string(),
            candidates: hits.iter().map(|r| r.id().to_string()).collect(),
        }),
    }
}

pub(crate) fn pick_anywhere(hits: Vec<Ref>, number: u32) -> Result<Ref> {
    let (task, decision) = (crate::idref::task(number.into()), crate::idref::decision(number.into()));
    match hits.len() {
        0 => Err(Error::not_found(format!("'{number}' names neither {task} nor {decision}"))),
        1 => Ok(hits.into_iter().next().unwrap()),
        // Numbers are device-global, so a bare number is ambiguous only across the two number spaces — a
        // task and a decision. Quote both refs: the kind code is exactly what disjoins them.
        _ => Err(Error::invalid(format!("{number} is both a task and a decision; use {task} or {decision}"))),
    }
}

/// An entity's name, so the `not_found` of `#N` / id resolution has a single source. Each ops module holds
/// the word for its own entity once, as a `const NOUN`, and leaves message building to this.
///
/// The `code` is the same word again, in the form the GUI writes the sentence from (`AMB-D-413`). It sits
/// here rather than at the call sites because the noun *is* the sentence: nothing of "task X was not found"
/// survives into "dimension X was not found" except the id, so there is one code per entity and each one
/// gets its own template.
#[derive(Clone, Copy)]
pub(crate) struct Noun {
    pub en: &'static str,
    pub code: crate::error::ErrorCode,
}

impl Noun {
    /// The refusal `<en> '<token>' not found` — and, for the side that writes it in another language,
    /// this entity's code and the token it could not find.
    pub fn not_found(self, token: impl std::fmt::Display) -> Error {
        Error::NotFound(
            crate::error::Msg::new(format!("{} '{token}' not found", self.en))
            .coded(self.code)
            .with("ref", token),
        )
    }
}

/// How key / name / number resolution converges: no hit → `not_found()`, exactly one → resolved, several →
/// `AmbiguousId` listing the candidates. Each module keeps only its own predicate — which set it narrows and
/// how — and leaves the convergence here.
pub(crate) fn pick_id<T: ToString>(
    mut hits: Vec<T>,
    token: &str,
    not_found: impl FnOnce() -> Error,
) -> Result<T> {
    match hits.len() {
        0 => Err(not_found()),
        1 => Ok(hits.pop().unwrap()),
        _ => Err(Error::AmbiguousId {
            prefix: token.to_string(),
            candidates: hits.iter().map(ToString::to_string).collect(),
        }),
    }
}

/// Where a reorder puts the item (`--before` / `--after` / `--top` / `--bottom`).
#[derive(Clone, Debug)]
pub enum Position {
    Top,
    Bottom,
    /// Before this anchor (an id within the same ordering).
    Before(i64),
    /// After this anchor.
    After(i64),
}

impl Position {
    /// Build a `Position` from the CLI flags. More than one is an error; none means `Bottom`.
    pub fn from_flags(
        top: bool,
        bottom: bool,
        before: Option<i64>,
        after: Option<i64>,
    ) -> Result<Position> {
        let count = top as u8 + bottom as u8 + before.is_some() as u8 + after.is_some() as u8;
        if count > 1 {
            return Err(Error::invalid("specify exactly one of --before / --after / --top / --bottom"));
        }
        Ok(match (top, bottom, before, after) {
            (_, _, Some(id), _) => Position::Before(id),
            (_, _, _, Some(id)) => Position::After(id),
            (true, _, _, _) => Position::Top,
            _ => Position::Bottom,
        })
    }
}

/// Compute the key for the given position, from an ascending list of `(id, order_key)` siblings (the item
/// being moved is already excluded).
///
/// The anchor of `Before`/`After` must be an id in that sibling set (not_found if it is not).
pub fn place(siblings: &[(i64, String)], pos: &Position) -> Result<String> {
    let key = match pos {
        Position::Top => key_between(None, siblings.first().map(|(_, k)| k.as_str()))?,
        Position::Bottom => key_between(siblings.last().map(|(_, k)| k.as_str()), None)?,
        Position::Before(id) => {
            let idx = anchor_index(siblings, *id)?;
            let prev = if idx == 0 {
                None
            } else {
                Some(siblings[idx - 1].1.as_str())
            };
            key_between(prev, Some(siblings[idx].1.as_str()))?
        }
        Position::After(id) => {
            let idx = anchor_index(siblings, *id)?;
            let next = siblings.get(idx + 1).map(|(_, k)| k.as_str());
            key_between(Some(siblings[idx].1.as_str()), next)?
        }
    };
    Ok(key)
}

fn anchor_index(siblings: &[(i64, String)], id: i64) -> Result<usize> {
    siblings
        .iter()
        .position(|(i, _)| *i == id)
        .ok_or_else(|| {
            Error::not_found(format!("reorder anchor '{id}' not found in the same ordering"))
        })
}

