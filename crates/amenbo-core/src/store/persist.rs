//! The write path. **Mutations issue SQL straight against the truth source**: a write wrapper
//! ([`Store::add_task`] and friends) opens a [`crate::store_engine::WriteTx`], has `ops` do its
//! reads and writes inside it, and commits. **One logical operation = one transaction.** A surface
//! (CLI or GUI) that only wants to write the config calls [`Store::save_config`] instead.

use chrono::NaiveDate;

use crate::error::Result;
use crate::store_engine::WriteTx;

use super::write_reach::{self, AutomationPart, WriteTarget};
use super::{ensure_dir, write_atomic, Store};

/// The one target a "write an action here" press adds beyond the picture it is pressed on: the
/// device's library, where an action belongs to no project at all.
///
/// The project's shelf needs none — the picture's own row already declares that project, so the guard
/// and the sync version read it from there. Only "no project" is a place the picture does not name,
/// and a narrowed reach is refused it (`super::write_reach`), which is the guard doing its job: a
/// facet bound to one project must not write onto the shelf every project reads.
fn device_shelf(shelf: crate::ops::automation::ActionShelf) -> Option<WriteTarget> {
    match shelf {
        crate::ops::automation::ActionShelf::Device => Some(WriteTarget::NewIn(None)),
        crate::ops::automation::ActionShelf::Project => None,
    }
}

/// The name of the way out a line hangs on, read before the line is spliced — which way out of the
/// box it leaves is what [`crate::ops::automation::close_after_filed`] asks.
fn exit_name_of(
    tx: &crate::store_engine::WriteTx<'_>,
    edge: &crate::model::AutomationEdge,
) -> Result<Option<String>> {
    Ok(crate::store_engine::read::automation_exit(tx.conn(), edge.exit_id)?.map(|exit| exit.name))
}

/// **Amenbo's own default agent for an automation** — the agent chosen for the project it belongs
/// to ([`crate::wake::step_agent`]), the last of the three a step's agent is chosen from
/// ([`crate::ops::automation_run::Launcher::default_agent`]). `None` where the project has no agent
/// chosen, or where the automation is not there to say which project.
fn default_agent(
    conn: &rusqlite::Connection,
    config: &crate::config::Config,
    automation_id: i64,
) -> Result<Option<String>> {
    Ok(crate::store_engine::read::automation(conn, automation_id)?
        .and_then(|automation| crate::wake::step_agent(config, automation.project_id)))
}

/// [`default_agent`] for the automation a run was launched from.
fn default_agent_of_run(
    conn: &rusqlite::Connection,
    config: &crate::config::Config,
    run_id: i64,
) -> Result<Option<String>> {
    match crate::store_engine::read::automation_run(conn, run_id)? {
        Some(run) => default_agent(conn, config, run.automation_id),
        None => Ok(None),
    }
}

impl Store {
    /// **One logical operation = one transaction.** Opens `BEGIN IMMEDIATE`, hands it to `op`, and
    /// commits if `op` succeeds. If `op` returns early via `?` the guard drops before the commit and
    /// **not one** of that operation's writes survives — a torn row is structurally impossible.
    /// `op` also does its reads inside the same `tx` (the `before` snapshot, the new id from `next_id`, a
    /// sibling's `order_key`, the CAS of a reservation): hoist a read out of the transaction and a
    /// concurrent writer will build on the same snapshot and the two will erase each other.
    /// `targets` declares **the entities this mutation touches** ([`write_reach`]). The reach guard
    /// stands in this one place, and a mutation that names an entity outside the binding from a
    /// closed reach (the AI facet) fails with `out_of_reach`. Because the declaration is an argument
    /// it **cannot be forgotten** — a new write wrapper necessarily goes through the guard. The check
    /// runs before `op`, so "written, then refused" cannot happen.
    ///
    /// The same declaration is what moves the **sync version** of every project the mutation reaches
    /// (`AMB-D-582`): read here, before `op`, while a row about to be deleted can still name its project
    /// and a re-homing still names both ends; stamped at the commit, and only if the batch wrote anything.
    ///
    /// The activity lines `op` queued ([`WriteTx::record_activity`]) are appended to the ledger by
    /// [`WriteTx::commit`], **after** the commit succeeds — a batch that fails leaves none. So are the
    /// blobs `op` let go of ([`WriteTx::let_blobs_go`]) reclaimed ([`Self::reclaim_after_delete`]).
    fn write_one<T>(
        &mut self,
        targets: &[WriteTarget],
        op: impl FnOnce(&WriteTx<'_>) -> Result<T>,
    ) -> Result<T> {
        let reach = self.reach;
        let mut tx = self.engine.write()?;
        tx.write_in(self.config.language.as_deref().unwrap_or("en"));
        write_reach::guard(tx.conn(), reach, targets)?;
        for project in write_reach::projects_of(tx.conn(), targets)? {
            tx.touches_project(project);
        }
        let out = op(&tx)?;
        let orphaned = tx.take_blobs_let_go();
        tx.commit()?;
        self.reclaim_after_delete(&orphaned);
        Ok(out)
    }

    /// [`Self::write_one`] **for a write on one run**, with the definitions it reads taken before the
    /// transaction opens and handed in ([`crate::ops::automation_run::take_defs`]) — so the store is
    /// not held while a definition is assembled.
    fn write_on_run<T>(
        &mut self,
        run_id: i64,
        targets: &[WriteTarget],
        op: impl FnOnce(&WriteTx<'_>) -> Result<T>,
    ) -> Result<T> {
        let taken = crate::ops::automation_run::take_defs(self.engine.conn(), run_id)?;
        taken.hand_in(|| self.write_one(targets, op))
    }

    /// [`Self::write_on_run`] for a write on one execution of a run, on the run it belongs to. One that
    /// does not exist is left for `op` to answer.
    fn write_on_run_step<T>(
        &mut self,
        run_step_id: i64,
        op: impl FnOnce(&WriteTx<'_>) -> Result<T>,
    ) -> Result<T> {
        let targets = [WriteTarget::AttachTo(crate::model::AttachmentTarget::AutomationRunStep, run_step_id)];
        match crate::store_engine::read::automation_run_step(self.engine.conn(), run_step_id)? {
            Some(step) => self.write_on_run(step.run_id, &targets, op),
            None => self.write_one(&targets, op),
        }
    }

    /// Create a task (one operation = one transaction). Both the conversational number
    /// (`next_id`) and the placement sibling's `order_key` are read-then-write, and those reads
    /// happen inside this transaction. Once the task exists, if its project has a time axis
    /// (`role: time_axis`) it is assigned by default to **the period that contains today** — this is
    /// automation, not a requirement: when no period applies (no time axis, no window containing
    /// today, an inbox task) the task is created unassigned, and the user can override or clear it
    /// later with `dimension set` / `unset`. Both CLI and GUI funnel their creation paths through
    /// here, so this one place is where the default takes effect. The assignment rides in the **same
    /// transaction** as the task row, so a task that should have the default can never commit
    /// without it. To classify at creation, call [`Self::add_task_with_dimensions`] — this is that,
    /// with nothing named.
    pub fn add_task(&mut self, input: crate::ops::task::NewTask) -> Result<crate::model::Task> {
        self.add_task_with_dimensions(input, &[])
    }

    /// [`Self::add_task`], with classification the caller already decided on — the values ride in the
    /// **same transaction** as the task row, so a task filed under an axis can never commit without it,
    /// and a create that fails leaves no half-classified task behind. The ids are resolved by the
    /// surface (a value is named by the axis it lives on, and that resolution belongs where the names
    /// are); here they are applied in the order given.
    ///
    /// **What the caller names wins over the default.** The time-axis default fills the axis nobody
    /// named — assign it first and the explicit value would land as a *replacement*, writing a period
    /// the task never belonged to and then deleting it, inside the transaction anyone watching the store
    /// is reading. So the caller's values go on first, and the default is offered only to an axis they
    /// left alone.
    pub fn add_task_with_dimensions(
        &mut self,
        input: crate::ops::task::NewTask,
        value_ids: &[i64],
    ) -> Result<crate::model::Task> {
        let today = crate::time::today();
        let home = WriteTarget::NewIn(input.project_id);
        self.write_one(&[home], |tx| {
            let task = crate::ops::task::add(tx, input)?;
            // An axis is single-select, so naming one twice is last-wins rather than two rows; the
            // surface is where that is refused, with the names to say which axis was named twice.
            let mut named_axes: Vec<i64> = Vec::with_capacity(value_ids.len());
            for &value_id in value_ids {
                let (tv, _) = crate::ops::dimension::set(tx, task.id, value_id)?;
                named_axes.push(tv.dimension_id);
            }
            if let Some(project_id) = task.project_id {
                let default =
                    crate::ops::task::time_axis_default(tx.conn(), project_id, today, &named_axes)?;
                if let Some((_, value_id)) = default {
                    crate::ops::dimension::set(tx, task.id, value_id)?;
                }
            }
            // No plugin `task.created` here: the creation is not over yet, and a subscriber hearing about a
            // task nobody can pick up has nothing to do with it (`AMB-D-557`). It fires from
            // `finish_task_creation` instead. The timeline's line is already queued, by `ops::task::add`.
            Ok(task)
        })
    }

    /// Finish creating a task (one operation = one transaction) — the second stage of the creation
    /// [`Self::add_task`] began (`AMB-D-554`). It clears the fourth premise of `ready` and nothing else,
    /// so the task stops being held out of the mailbox and out of a reservation, and keeps everything it
    /// was given while it was being put together.
    ///
    /// `actor` is whoever ended the creation, stamped onto the `task.created` event the op fires.
    pub fn finish_task_creation(
        &mut self,
        id: i64,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::task::finish_creating(tx, id, actor))
    }

    /// Update a task's fields (one operation = one transaction).
    pub fn update_task(
        &mut self,
        id: i64,
        patch: crate::ops::task::TaskPatch,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::task::update(tx, id, patch))
    }

    /// Take the folder off every task of `project_id`, and off every trigger of its automations, whose
    /// folder **is not bound any more** (`AMB-D-648`, `AMB-D-1284`) — what an `unbind` leaves behind.
    /// Returns how many tasks and triggers lost their folder.
    ///
    /// One row at a time, through the ordinary update, so each is a write anything watching the store
    /// learns about: the place is the row's own field, and a bulk `UPDATE` behind the ops layer would move
    /// it where the change feed and the plugins could not see it.
    ///
    /// **Called where a folder is unbound, and nowhere else.** A project *deleted* takes its tasks with it,
    /// so there is nothing left there to clear; and a task that had already moved to another project is not
    /// this project's to write — the read is what stops such a task from pointing outside
    /// ([`crate::store_engine::read::tasks_with_a_gone_folder`] says why).
    pub fn forget_gone_folders(&mut self, project_id: i64) -> Result<usize> {
        let stale =
            crate::store_engine::read::tasks_with_a_gone_folder(self.engine.conn(), project_id)?;
        for id in &stale {
            self.write_one(&[WriteTarget::Task(*id)], |tx| {
                crate::ops::task::update(
                    tx,
                    *id,
                    crate::ops::task::TaskPatch { clear_at: true, ..Default::default() },
                )
            })?;
        }
        let triggers =
            crate::store_engine::read::triggers_with_a_gone_folder(self.engine.conn(), project_id)?;
        for id in &triggers {
            let automation_id = self.automation_of_trigger(*id)?;
            self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
                crate::ops::automation::trigger_clear_folder(tx, *id)
            })?;
        }
        Ok(stale.len() + triggers.len())
    }

    /// Assign or unassign a task's assignee (one operation = one transaction). `actor` is who performed
    /// the assignment (the process facet), stamped onto the `task.assigned` observation event; the
    /// assignee that lands is `kind`, a separate thing.
    pub fn set_task_assignee(
        &mut self,
        id: i64,
        kind: Option<crate::model::ActorKind>,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::task::set_assignee(tx, id, kind, actor))
    }

    /// Set a task's status (one operation = one transaction). The compare-and-swap that reserves a
    /// task (`todo → in_progress`) reads the truth source's current status inside this transaction.
    /// `actor` is the process facet, stamped onto the `task.status_changed` / `task.done` event.
    pub fn set_task_status(
        &mut self,
        id: i64,
        status: crate::model::TaskStatus,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::task::set_status(tx, id, status, actor))
    }

    /// Done / reopen — sugar over `set_task_status` (one operation = one transaction). `actor` is the
    /// process facet, stamped onto the emitted status event.
    pub fn set_task_completed(
        &mut self,
        id: i64,
        completed: bool,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| {
            crate::ops::task::set_completed(tx, id, completed, actor)
        })
    }

    /// Done with its report (`AMB-D-963`): the report lands as a comment and the task goes to `done`, in
    /// **one** transaction. The comment is written first, while the task is still open — a closed task takes
    /// no new comment, so a report written after the transition would be refused.
    pub fn complete_task_with_report(
        &mut self,
        id: i64,
        report: &str,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| {
            crate::ops::comment::add_comment(tx, id, actor, report)?;
            crate::ops::task::set_completed(tx, id, true, actor)
        })
    }

    /// Rejected with its reason (`AMB-D-397`, `AMB-D-963`): the reason lands as a comment and the task goes
    /// to `rejected`, in **one** transaction, the comment first for the same reason as
    /// [`Self::complete_task_with_report`].
    pub fn reject_task_with_reason(
        &mut self,
        id: i64,
        reason: &str,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        self.write_one(&[WriteTarget::Task(id)], |tx| {
            crate::ops::comment::add_comment(tx, id, actor, reason)?;
            crate::ops::task::set_status(tx, id, crate::model::TaskStatus::Rejected, actor)
        })
    }

    /// Delete a task — a hard delete (one operation = one transaction). The task row and its
    /// dependency edges go in the same transaction (leave one behind and you have a dangling edge).
    /// Blobs the delete orphaned are reclaimed after the commit ([`Self::reclaim_after_delete`]). The
    /// delete leaves a line **only in the file ledger**, queued with [`WriteTx::record_activity`] and
    /// appended once the commit succeeds — since a deletion takes its row with it, that line is the
    /// only thing that remembers what was deleted. What was deleted (its title, its project) becomes
    /// unreadable the moment the row is gone, so it is read **before** the delete, inside the same
    /// transaction.
    pub fn delete_task(&mut self, id: i64, actor: crate::model::ActorKind) -> Result<()> {
        let orphaned = self.write_one(&[WriteTarget::Task(id)], |tx| {
            let title = crate::store_engine::read::task_title(tx.conn(), id)?;
            let project = crate::store_engine::read::task_project_id(tx.conn(), id)?;
            let activity_id = tx.mint_activity_id()?;
            let orphaned = crate::ops::task::delete(tx, id, actor)?;
            let entry = crate::activity_log::Entry {
                id: activity_id,
                at: crate::time::Timestamp::now(),
                actor: Some(actor),
                project,
                task: Some(id),
                decision: None,
                event: crate::activity_log::event::task_deleted(title.as_deref()),
            };
            tx.record_activity(entry);
            Ok(orphaned)
        })?;
        self.reclaim_after_delete(&orphaned);
        Ok(())
    }

    /// Reclaim the bytes of blobs a deletion let go of. Call this **after the commit**: erase bytes
    /// inside the transaction and a rollback restores the rows while the bytes are gone for good.
    /// Best-effort — a failure leaves the deletion successful, and anything missed is unreachable
    /// garbage with zero references that the full sweep in `gc_blobs` (project teardown,
    /// `doctor --fix`) picks up later. Every path passes `GC_MIN_AGE` so a concurrent attach's
    /// in-flight bytes are not swept.
    fn reclaim_after_delete(&self, orphaned: &[String]) {
        let _ = self.reclaim_blobs(orphaned, crate::blob::GC_MIN_AGE);
    }

    /// Re-home a task (change which project it belongs to) and reorder it (one operation = one
    /// transaction). Checking that it exists, reading its current home and reading its placement
    /// siblings all happen inside this transaction. A task is only ever placed in a project.
    pub fn move_task(
        &mut self,
        id: i64,
        target_project: Option<i64>,
        pos: crate::ops::Position,
        actor: crate::model::ActorKind,
    ) -> Result<crate::model::Task> {
        // Re-homing touches the destination too: both where it comes from and where it lands have
        // to be within reach. With no destination the task stays in its own project, which
        // `Task(id)` already covers.
        let mut targets = vec![WriteTarget::Task(id)];
        if let Some(project) = target_project {
            targets.push(WriteTarget::NewIn(Some(project)));
        }
        self.write_one(&targets, |tx| crate::ops::task::move_to(tx, id, target_project, pos, actor))
    }

    /// Add a dependency edge (one operation = one transaction). Idempotent: if the edge already
    /// exists, `created=false`.
    pub fn depend_task(
        &mut self,
        id: i64,
        blocked_by_id: i64,
        created_by_kind: Option<crate::model::ActorKind>,
    ) -> Result<(crate::model::TaskDependency, bool)> {
        self.write_one(
            &[WriteTarget::Task(id), WriteTarget::Task(blocked_by_id)],
            |tx| crate::ops::dependency::add(tx, id, blocked_by_id, created_by_kind),
        )
    }

    /// Remove a dependency edge (one operation = one transaction). If there is none, it is a no-op
    /// and returns `false`.
    pub fn undepend_task(&mut self, id: i64, blocked_by_id: i64) -> Result<bool> {
        self.write_one(
            &[WriteTarget::Task(id), WriteTarget::Task(blocked_by_id)],
            |tx| crate::ops::dependency::remove(tx, id, blocked_by_id),
        )
    }

    /// Record a commit SHA on a task (one operation = one transaction). The SHA is validated and
    /// normalised at the ops door; idempotent — a SHA already on the task yields `created=false`.
    pub fn add_task_commit(
        &mut self,
        id: i64,
        sha: &str,
        created_by_kind: Option<crate::model::ActorKind>,
    ) -> Result<(crate::model::TaskCommit, bool)> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::commit::add(tx, id, sha, created_by_kind))
    }

    /// Forget a commit SHA on a task (one operation = one transaction). If it is not recorded, it is a
    /// no-op and returns `false`.
    pub fn remove_task_commit(&mut self, id: i64, sha: &str) -> Result<bool> {
        self.write_one(&[WriteTarget::Task(id)], |tx| crate::ops::commit::remove(tx, id, sha))
    }

    /// Set (`Some`) or clear (`None`) one of Amenbo's own secrets at one layer (one operation = one
    /// transaction) — a notification target's connection, the Viewer's keys (`AMB-D-884`). Returns whether
    /// anything changed. Reach is guarded by [`Self::layer_target`]: a project's row is that project's
    /// content, and the device row is no project's.
    pub fn set_secret(
        &mut self,
        project_id: Option<i64>,
        area: crate::model::SecretArea,
        owner_id: Option<i64>,
        field_key: &str,
        value: Option<&str>,
    ) -> Result<bool> {
        self.write_one(&Self::layer_target(project_id), |tx| {
            crate::ops::secret::set(tx, project_id, area, owner_id, field_key, value)
        })
    }

    /// Erase every layer's secrets for one owner (one operation = one transaction) — what the delete of a
    /// notification target runs before taking the target's row, and what an unpairing of the Viewer runs
    /// over the keys the feature itself holds (`owner_id` `None`). Returns how many rows went.
    ///
    /// **Deliberately unguarded by project reach**: what it deletes is one owner's residue, not any
    /// project's content, and a sweep that stopped at the bound project would leave a credential behind in
    /// every other. The blast radius is fixed by the area and the owner — no caller can aim this at a
    /// project's tasks, decisions or comments.
    pub fn forget_secrets(
        &mut self,
        area: crate::model::SecretArea,
        owner_id: Option<i64>,
    ) -> Result<usize> {
        self.write_one(&[], |tx| crate::ops::secret::forget_owner(tx, area, owner_id))
    }

    /// Add a notification target to the device's shelf (one operation = one transaction, `AMB-D-885`).
    ///
    /// **Unguarded by project reach**: the shelf belongs to the device and to no project, so there is no
    /// project to hold the write to. What contains it is the row's own shape — a name and a kind, no
    /// project's content anywhere in reach.
    pub fn notify_target_add(
        &mut self,
        kind: crate::model::NotifyKind,
        name: &str,
    ) -> Result<crate::model::NotifyTarget> {
        self.write_one(&[], |tx| crate::ops::notify::add_target(tx, kind, name))
    }

    /// Rename a notification target (one operation = one transaction).
    pub fn notify_target_rename(
        &mut self,
        id: i64,
        name: &str,
    ) -> Result<crate::model::NotifyTarget> {
        self.write_one(&[], |tx| crate::ops::notify::rename_target(tx, id, name))
    }

    /// Write a mail target's SMTP connection — everything but the password, which is a
    /// [`Self::set_secret`] (one operation = one transaction). Refused on a Slack target.
    pub fn notify_target_set_mail_connection(
        &mut self,
        id: i64,
        conn: crate::ops::notify::MailConnection,
    ) -> Result<crate::model::NotifyTarget> {
        self.write_one(&[], |tx| crate::ops::notify::set_mail_connection(tx, id, conn))
    }

    /// Move the default mark onto this target — where a **newly created** project starts out pointing
    /// (one operation = one transaction). The projects already standing keep their own selection.
    pub fn notify_target_set_default(&mut self, id: i64) -> Result<crate::model::NotifyTarget> {
        self.write_one(&[], |tx| crate::ops::notify::set_default(tx, id))
    }

    /// Delete a notification target, the selections that hold it and the credential it kept (one
    /// operation = one transaction). Returns the projects that lost it, in id order — read before the
    /// rows go, since afterwards nobody can be asked.
    pub fn notify_target_delete(&mut self, id: i64) -> Result<Vec<i64>> {
        self.write_one(&[], |tx| crate::ops::notify::delete_target(tx, id))
    }

    /// Turn one project's notifications on or off (one operation = one transaction). Off keeps the
    /// targets and the events where they are. Returns whether anything changed.
    pub fn project_notify_set_enabled(&mut self, project_id: i64, enabled: bool) -> Result<bool> {
        self.write_one(&[WriteTarget::Project(project_id)], |tx| {
            crate::ops::notify::set_enabled(tx, project_id, enabled)
        })
    }

    /// Write where one project's mail is addressed (one operation = one transaction). Returns whether
    /// anything changed.
    pub fn project_notify_set_mail_to(&mut self, project_id: i64, mail_to: &str) -> Result<bool> {
        self.write_one(&[WriteTarget::Project(project_id)], |tx| {
            crate::ops::notify::set_mail_to(tx, project_id, mail_to)
        })
    }

    /// Send one project's notifications through one more target (one operation = one transaction).
    /// Idempotent. Returns whether anything changed.
    pub fn project_notify_select_target(
        &mut self,
        project_id: i64,
        target_id: i64,
    ) -> Result<bool> {
        self.write_one(&[WriteTarget::Project(project_id)], |tx| {
            crate::ops::notify::select_target(tx, project_id, target_id).map(|(_, created)| created)
        })
    }

    /// Stop sending one project's notifications through one target (one operation = one transaction).
    /// The target stays on the shelf. Returns whether anything changed.
    pub fn project_notify_deselect_target(
        &mut self,
        project_id: i64,
        target_id: i64,
    ) -> Result<bool> {
        self.write_one(&[WriteTarget::Project(project_id)], |tx| {
            crate::ops::notify::deselect_target(tx, project_id, target_id)
        })
    }

    /// Tick or untick one of the thirteen events a project reports (one operation = one transaction).
    /// An unknown name is refused. Returns whether anything changed.
    pub fn project_notify_set_event(
        &mut self,
        project_id: i64,
        event: &str,
        on: bool,
    ) -> Result<bool> {
        self.write_one(&[WriteTarget::Project(project_id)], |tx| {
            crate::ops::notify::set_event(tx, project_id, event, on)
        })
    }

    /// What a write at one layer is guarded against (`AMB-D-601`). A project's row is that project's
    /// content, so it is `WriteTarget::Project` and an AI outside its binding is refused. The device row is
    /// no project's, so there is no project to hold it to — the containment left is that the row's whole
    /// address is an area and an owner, which names nothing a project owns.
    fn layer_target(project_id: Option<i64>) -> Vec<WriteTarget> {
        project_id.map(WriteTarget::Project).into_iter().collect()
    }

    /// Create a project (one operation = one transaction). The ordering sibling's `order_key` is read
    /// inside this transaction.
    pub fn project_add(
        &mut self,
        input: crate::ops::project::NewProject,
    ) -> Result<crate::model::Project> {
        self.write_one(&[WriteTarget::NewProject], |tx| crate::ops::project::add(tx, input))
    }

    /// Update a project's fields (one operation = one transaction).
    pub fn project_update(
        &mut self,
        id: i64,
        patch: crate::ops::project::ProjectPatch,
    ) -> Result<crate::model::Project> {
        self.write_one(&[WriteTarget::Project(id)], |tx| crate::ops::project::update(tx, id, patch))
    }

    /// Reorder a project (one operation = one transaction).
    pub fn project_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::Project> {
        self.write_one(&[WriteTarget::Project(id)], |tx| crate::ops::project::move_to(tx, id, pos))
    }

    /// Archive or unarchive a project (one operation = one transaction).
    pub fn project_set_archived(
        &mut self,
        id: i64,
        archived: bool,
    ) -> Result<crate::model::Project> {
        self.write_one(&[WriteTarget::Project(id)], |tx| crate::ops::project::set_archived(tx, id, archived))
    }

    /// Delete a project — a hard delete (one operation = one transaction). The cascade that removes
    /// its tasks and their dependency edges rides along. Filesystem and ledger teardown belongs to
    /// the layer above (`project_teardown`). Blob reclamation nonetheless runs here as well: the
    /// teardown above is **bound up with releasing the bound folders**, and deletion paths that never
    /// call it (library users, tests that only hit project delete) must not leave bytes behind (the
    /// full sweep in `project_teardown` remains as the catch-all and picks up blobs that were skipped
    /// for being too young). The ledger gets one line per project ([`WriteTx::record_activity`]), and
    /// the tasks and decisions taken down with it are recorded **as counts only** — a line each would
    /// have a single delete bury thousands of lines in the ledger and wash every other story away.
    ///
    /// **The plugin outbox is the opposite**: it gets an event for every task and comment the cascade
    /// carried off, which the op itself fires ([`crate::ops::project::delete`]).
    pub fn project_delete(&mut self, id: i64, actor: crate::model::ActorKind) -> Result<()> {
        let orphaned = self.write_one(&[WriteTarget::Project(id)], |tx| {
            use crate::store_engine::read;
            let name = read::project_name(tx.conn(), id)?;
            // Read the cascade set **before** the delete: afterwards there is no row left to count.
            let tasks = read::task_ids_in_project(tx.conn(), id)?.len();
            let decisions = read::decision_ids_in_project(tx.conn(), id)?.len();
            let activity_id = tx.mint_activity_id()?;
            let orphaned = crate::ops::project::delete(tx, id, actor)?;
            let entry = crate::activity_log::Entry {
                id: activity_id,
                at: crate::time::Timestamp::now(),
                actor: Some(actor),
                project: Some(id),
                task: None,
                decision: None,
                event: crate::activity_log::event::project_deleted(
                    name.as_deref(),
                    tasks,
                    decisions,
                ),
            };
            tx.record_activity(entry);
            Ok(orphaned)
        })?;
        self.reclaim_after_delete(&orphaned);
        Ok(())
    }

    /// Create a dimension — an axis of classification (one operation = one transaction).
    pub fn dimension_add(
        &mut self,
        project_id: i64,
        new: crate::ops::dimension::NewDimension,
    ) -> Result<crate::model::Dimension> {
        self.write_one(&[WriteTarget::NewIn(Some(project_id))], |tx| crate::ops::dimension::add(tx, project_id, new))
    }

    /// Update a dimension's name, notes, how many of its values one record may hold, whether its values
    /// are ordered, its role, whether it belongs on the task card, whether it refuses to be left empty,
    /// which entity it classifies, its slug, and whether its tasks wait for the values before their own
    /// (one operation = one transaction). Handed back beside the axis is how many tasks that wait holds
    /// now ([`crate::ops::dimension::held_by_order`]) — read in the same transaction, so raising the
    /// setting says at once how much of the backlog it holds back (`AMB-D-990`). Zero on an axis
    /// without it.
    #[allow(clippy::too_many_arguments)]
    pub fn dimension_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        notes: Option<&str>,
        cardinality: Option<crate::model::DimensionCardinality>,
        ordered: Option<bool>,
        role: Option<crate::model::DimensionRole>,
        show_on_card: Option<bool>,
        required: Option<bool>,
        applies_to: Option<crate::model::DimensionAppliesTo>,
        slug: Option<&str>,
        sequential: Option<bool>,
    ) -> Result<(crate::model::Dimension, usize)> {
        self.write_one(&[WriteTarget::Dimension(id)], |tx| {
            let d = crate::ops::dimension::update(
                tx, id, name, notes, cardinality, ordered, role, show_on_card, required, applies_to,
                slug, sequential,
            )?;
            let held = crate::ops::dimension::held_by_order(tx, &d)?;
            Ok((d, held))
        })
    }

    /// Reorder a dimension (one operation = one transaction).
    pub fn dimension_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::Dimension> {
        self.write_one(&[WriteTarget::Dimension(id)], |tx| crate::ops::dimension::move_to(tx, id, pos))
    }

    /// Delete a dimension — a hard delete (one operation = one transaction). The cascade that removes
    /// its values and the task assignments to them rides along, so live values can never be left
    /// hanging off a dimension that is gone.
    pub fn dimension_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::Dimension(id)], |tx| crate::ops::dimension::delete(tx, id))
    }

    /// Add a value to a dimension (one operation = one transaction). Pass a `period` and the creation
    /// and the period both commit together (`Some((start, end))`; a `None` at either end leaves that
    /// end open). `slug` names the value's readable key; `None` takes the id-derived default.
    pub fn dimension_value_add(
        &mut self,
        dimension_id: i64,
        name: &str,
        slug: Option<&str>,
        period: Option<(Option<NaiveDate>, Option<NaiveDate>)>,
    ) -> Result<crate::model::DimensionValue> {
        self.write_one(&[WriteTarget::Dimension(dimension_id)], |tx| {
            let v = crate::ops::dimension::value_add(tx, dimension_id, name, slug)?;
            match period {
                Some((start_on, end_on)) => {
                    crate::ops::dimension::value_set_dates(tx, v.id, start_on, end_on)
                }
                None => Ok(v),
            }
        })
    }

    /// Update a dimension value's name, slug and period (one operation = one transaction). A `None`
    /// argument leaves that field as it is. The rename, the slug and the period are bundled into one
    /// transaction, so if the period is rejected for running backwards neither of the others survives
    /// either.
    pub fn dimension_value_update(
        &mut self,
        value_id: i64,
        name: Option<&str>,
        slug: Option<&str>,
        period: Option<(Option<NaiveDate>, Option<NaiveDate>)>,
    ) -> Result<crate::model::DimensionValue> {
        self.write_one(&[WriteTarget::DimensionValue(value_id)], |tx| {
            let mut v = match name {
                Some(name) => Some(crate::ops::dimension::value_rename(tx, value_id, name)?),
                None => None,
            };
            if let Some(slug) = slug {
                v = Some(crate::ops::dimension::value_set_slug(tx, value_id, slug)?);
            }
            if let Some((start_on, end_on)) = period {
                v = Some(crate::ops::dimension::value_set_dates(tx, value_id, start_on, end_on)?);
            }
            match v {
                Some(v) => Ok(v),
                // Nothing was specified, so nothing is written — just return the current value.
                None => crate::store_engine::read::dimension_value(tx.conn(), value_id)?
                    .ok_or_else(|| {
                        crate::ops::dimension::VALUE_NOUN.not_found(value_id.to_string())
                    }),
            }
        })
    }

    /// Close a dimension value, or open it again (one operation = one transaction). Closing retires the
    /// value from what a record is newly filed under and leaves everything already filed under it where
    /// it is (`AMB-D-829`); it asks for the axis's `closable` role, while opening back is free on any
    /// axis. A door of its own rather than an arm of [`Self::dimension_value_update`], for the reason the
    /// period has one: a value's fields are set one concern at a time.
    pub fn dimension_value_set_closed(
        &mut self,
        value_id: i64,
        closed: bool,
    ) -> Result<crate::model::DimensionValue> {
        self.write_one(&[WriteTarget::DimensionValue(value_id)], |tx| {
            crate::ops::dimension::value_set_closed(tx, value_id, closed)
        })
    }

    /// Reorder a dimension value (one operation = one transaction). Refused on an unordered dimension.
    pub fn dimension_value_move(
        &mut self,
        value_id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::DimensionValue> {
        self.write_one(&[WriteTarget::DimensionValue(value_id)], |tx| crate::ops::dimension::value_move(tx, value_id, pos))
    }

    /// Delete a dimension value — a hard delete (one operation = one transaction). The assignments to
    /// that value, on tasks and on decisions alike, go with it, unless `reassign_to` names another value
    /// of the same axis for them to move to — which a required axis demands whenever there are tasks on
    /// it. What never goes is a task or a decision itself: removing a value un-classifies, it does not
    /// delete (`AMB-D-781`).
    pub fn dimension_value_delete(&mut self, value_id: i64, reassign_to: Option<i64>) -> Result<()> {
        let mut targets = vec![WriteTarget::DimensionValue(value_id)];
        // The destination is written to as well (the assignments land on it), so it is declared for the
        // reach guard alongside the value being removed.
        targets.extend(reassign_to.map(WriteTarget::DimensionValue));
        self.write_one(&targets, |tx| crate::ops::dimension::value_delete(tx, value_id, reassign_to))
    }

    /// Assign a dimension value to a task (one operation = one transaction). Deleting the old row
    /// (the existing assignment on the same axis) and inserting the new one ride together, so the
    /// invariant of one row per `(task, dimension)` is never broken in between.
    pub fn set_task_dimension_value(
        &mut self,
        task_id: i64,
        value_id: i64,
    ) -> Result<(crate::model::TaskDimensionValue, bool)> {
        self.write_one(
            &[WriteTarget::Task(task_id), WriteTarget::DimensionValue(value_id)],
            |tx| crate::ops::dimension::set(tx, task_id, value_id),
        )
    }

    /// Remove a dimension value assignment from a task (one operation = one transaction). If there is
    /// none, it is a no-op and returns `false`.
    pub fn unset_task_dimension_value(&mut self, task_id: i64, value_id: i64) -> Result<bool> {
        self.write_one(
            &[WriteTarget::Task(task_id), WriteTarget::DimensionValue(value_id)],
            |tx| crate::ops::dimension::unset(tx, task_id, value_id),
        )
    }

    /// Assign a dimension value to a decision (one operation = one transaction) — the decision side of
    /// [`Self::set_task_dimension_value`] (`AMB-D-781`), and one transaction for the same reason: the
    /// one row per `(decision, dimension)` is never broken in between.
    pub fn set_decision_dimension_value(
        &mut self,
        decision_id: i64,
        value_id: i64,
    ) -> Result<(crate::model::DecisionDimensionValue, bool)> {
        self.write_one(
            &[WriteTarget::Decision(decision_id), WriteTarget::DimensionValue(value_id)],
            |tx| crate::ops::dimension::set_on_decision(tx, decision_id, value_id),
        )
    }

    /// Remove a dimension value assignment from a decision (one operation = one transaction). If there
    /// is none, it is a no-op and returns `false`.
    pub fn unset_decision_dimension_value(
        &mut self,
        decision_id: i64,
        value_id: i64,
    ) -> Result<bool> {
        self.write_one(
            &[WriteTarget::Decision(decision_id), WriteTarget::DimensionValue(value_id)],
            |tx| crate::ops::dimension::unset_on_decision(tx, decision_id, value_id),
        )
    }

    /// Add one system event to a task's activity (one operation = one transaction). It **does not
    /// ride in the mutation's own transaction**: activity is not the system of record, so the line is
    /// queued in a transaction of its own ([`WriteTx::record_activity`]) and [`WriteTx::commit`]
    /// appends it **after** that commit succeeds (crash before the commit and no line appears; crash
    /// after it and the line is lost — we err towards losing a line, never towards duplicating one).
    /// The callers (CLI, GUI) invoke this after the mutation wrapper has committed. A line the
    /// mutation itself narrates — a task created, its status, assignee or project changed, a decision
    /// recorded — is not written here: the op queues it in the mutation's own transaction. A failed
    /// append is only a warning and the mutation proceeds. The line goes only into the file ledger
    /// ([`crate::activity_log`]); all that stays in the DB is the sequence-number mark, and the event
    /// itself — who did what — is one line of JSONL. Same shape as the deletion events
    /// ([`Self::delete_task`] and friends): the only difference between this path and the deletion
    /// path is whether the target's row survives.
    pub fn add_system_event(
        &mut self,
        author_kind: crate::model::ActorKind,
        target_id: i64,
        event: serde_json::Value,
    ) -> Result<crate::activity_log::Entry> {
        self.write_one(&[WriteTarget::Task(target_id)], |tx| {
            let entry = crate::activity_log::Entry {
                id: tx.mint_activity_id()?,
                at: crate::time::Timestamp::now(),
                actor: Some(author_kind),
                // A ledger line carries its own project — a file cannot be joined against the DB.
                project: crate::store_engine::read::task_project_id(tx.conn(), target_id)?,
                task: Some(target_id),
                decision: None,
                event,
            };
            tx.record_activity(entry.clone());
            Ok(entry)
        })
    }

    /// Add a comment to a task (one operation = one transaction).
    pub fn add_task_comment(
        &mut self,
        task_id: i64,
        author_kind: crate::model::ActorKind,
        text: &str,
    ) -> Result<crate::model::TaskComment> {
        self.write_one(&[WriteTarget::Task(task_id)], |tx| {
            crate::ops::comment::add_comment(tx, task_id, author_kind, text)
        })
    }

    /// Hard-delete a task comment (one operation = one transaction). If there is none, it is a no-op
    /// and returns `false`. `actor` is the facet doing the deleting — the comment row says who *wrote*
    /// it, and that is a different person from whoever takes it back.
    pub fn remove_task_comment(&mut self, id: i64, actor: crate::model::ActorKind) -> Result<bool> {
        self.write_one(&[WriteTarget::TaskComment(id)], |tx| {
            crate::ops::comment::remove_comment(tx, id, actor)
        })
    }

    /// Edit the body of a task comment (one operation = one transaction). Not found if there is none.
    pub fn edit_task_comment(&mut self, id: i64, text: &str) -> Result<crate::model::TaskComment> {
        self.write_one(&[WriteTarget::TaskComment(id)], |tx| crate::ops::comment::edit_comment(tx, id, text))
    }

    /// Create a decision (one operation = one transaction). A decision's conversational number comes
    /// from `next_id` in a number space of its own, separate from tasks, and that read happens
    /// inside this transaction. Once the decision exists, if its project has a time axis
    /// (`role: time_axis`) it is assigned by default to **the period that contains today**, exactly as a
    /// task is — automation, not a requirement. To classify at creation, call
    /// [`Self::add_decision_with_dimensions`] — this is that, with nothing named.
    pub fn add_decision(
        &mut self,
        input: crate::ops::decision::NewDecision,
    ) -> Result<crate::model::Decision> {
        self.add_decision_with_dimensions(input, &[])
    }

    /// [`Self::add_decision`], with classification the caller already decided on — the decision side of
    /// [`Self::add_task_with_dimensions`] (`AMB-D-781`), and one transaction for the same reason: a
    /// decision filed under an axis can never commit without it, and a create that fails leaves no
    /// half-classified decision behind. The ids are resolved by the surface (a value is named by the axis
    /// it lives on, and that resolution belongs where the names are); here they are applied in the order
    /// given.
    ///
    /// **The time-axis default lands here too**, on the same terms as the task side: the era that
    /// contains today fills the axis nobody named, and what the caller names wins over it. A decision is
    /// classified on the same axes a task is (`AMB-D-781`), and a required one is read where the writing
    /// ends (`AMB-D-790`), so an era nobody wrote would hold up every settling for want of a value the
    /// store can settle itself (`AMB-D-147` fills the axis rather than demanding it). The day it reads is
    /// the day the decision is recorded, not the day it is settled: a write at the settling would put a
    /// second job on that one point. A time axis narrowed off decisions is left alone (`AMB-D-789`).
    ///
    /// **Nothing is demanded here** (`AMB-D-925`). The creation has two stages, and the first one asks
    /// for nothing — the axes a project requires are read at `decision finish-writing`, walked by the
    /// same person who wrote the decision, exactly as `task finish-creating` reads them on the task side
    /// (`AMB-D-734`). What this call reports back is which axes are still blank, not a refusal.
    pub fn add_decision_with_dimensions(
        &mut self,
        input: crate::ops::decision::NewDecision,
        value_ids: &[i64],
    ) -> Result<crate::model::Decision> {
        let today = crate::time::today();
        self.write_one(&[WriteTarget::NewIn(Some(input.project_id))], |tx| {
            let decision = crate::ops::decision::add(tx, input)?;
            // An axis is single-select, so naming one twice is last-wins rather than two rows; the
            // surface is where that is refused, with the names to say which axis was named twice.
            let mut named_axes: Vec<i64> = Vec::with_capacity(value_ids.len());
            for &value_id in value_ids {
                let (dv, _) = crate::ops::dimension::set_on_decision(tx, decision.id, value_id)?;
                named_axes.push(dv.dimension_id);
            }
            let value_id = crate::store_engine::read::current_time_axis_value(
                tx.conn(),
                decision.project_id,
                today,
            )?;
            if let Some(value_id) = value_id {
                let axis_id = crate::store_engine::read::dimension_id_of_value(tx.conn(), value_id)?;
                let axis = match axis_id {
                    Some(axis_id) => crate::store_engine::read::dimension(tx.conn(), axis_id)?,
                    None => None,
                };
                // The axis has to classify decisions for a value on one to mean anything
                // (`AMB-D-789`), and `--dim` is refused on the side an axis does not classify — so the
                // default writes nothing the caller would have been turned away for naming.
                if let Some(axis) = axis {
                    if axis.applies_to.on_decision() && !named_axes.contains(&axis.id) {
                        crate::ops::dimension::set_on_decision(tx, decision.id, value_id)?;
                    }
                }
            }
            Ok(decision)
        })
    }

    /// Edit the body of a decision that is still under discussion (one operation = one transaction).
    pub fn update_decision(
        &mut self,
        id: i64,
        patch: crate::ops::decision::DecisionPatch,
    ) -> Result<crate::model::Decision> {
        self.write_one(&[WriteTarget::Decision(id)], |tx| crate::ops::decision::update(tx, id, patch))
    }

    /// End the writing of a decision (one operation = one transaction) — the second stage of its
    /// creation (`AMB-D-918`). Returns `(decision, changed)`; `changed` is `false` when the writing
    /// was already finished, which is what keeps `decision.accepted` to one firing per decision
    /// ([`crate::ops::decision::finish_writing`] fires it).
    ///
    /// A real transition also leaves a `decision.decided` line in the activity ledger, which the op
    /// queues in the same transaction and this door appends after the commit.
    pub fn finish_writing_decision(
        &mut self,
        id: i64,
        decided_by: Option<String>,
        actor: crate::model::ActorKind,
    ) -> Result<(crate::model::Decision, bool)> {
        self.write_one(&[WriteTarget::Decision(id)], |tx| {
            crate::ops::decision::finish_writing(tx, id, decided_by, actor)
        })
    }

    /// Reject a decision (one operation = one transaction). Returns `(decision, changed)`; `changed`
    /// is `false` on the idempotent noop (already rejected). `actor` is the process facet, stamped onto
    /// the `decision.rejected` event fired on a real transition, and onto the activity line the op
    /// queues with it — the ledger twin of [`Store::finish_writing_decision`], appended after the commit.
    pub fn reject_decision(
        &mut self,
        id: i64,
        actor: crate::model::ActorKind,
    ) -> Result<(crate::model::Decision, bool)> {
        self.write_one(&[WriteTarget::Decision(id)], |tx| crate::ops::decision::reject(tx, id, actor))
    }

    /// Return an accepted decision to discussion (one operation = one transaction). Returns
    /// `(decision, changed)`; `changed` is `false` on the idempotent noop (already proposed).
    pub fn reopen_decision(&mut self, id: i64) -> Result<(crate::model::Decision, bool)> {
        self.write_one(&[WriteTarget::Decision(id)], |tx| crate::ops::decision::reopen(tx, id))
    }

    /// Supersede one decision with another (one operation = one transaction) — one `supersedes` edge
    /// and nothing else. Neither row is rewritten: the old decision stops being current because the
    /// edge says so, and settling the new side is [`Store::finish_writing_decision`]'s business
    /// (`AMB-D-918`), and that side's `decision.decided` line comes from the op it calls,
    /// [`crate::ops::decision::finish_writing`]. Drawing an edge settles nothing, so this writes neither
    /// an event nor a ledger line.
    /// Returns `(new_decision, changed)`; `changed` is `false` when the edge was already there.
    pub fn supersede_decision(
        &mut self,
        new_id: i64,
        old_id: i64,
    ) -> Result<(crate::model::Decision, bool)> {
        self.write_one(
            &[WriteTarget::Decision(new_id), WriteTarget::Decision(old_id)],
            |tx| crate::ops::decision::supersede(tx, new_id, old_id),
        )
    }

    /// Amend a decision in part — an `amends` edge (one operation = one transaction).
    pub fn amend_decision(&mut self, new_id: i64, old_id: i64) -> Result<crate::model::Decision> {
        self.write_one(
            &[WriteTarget::Decision(new_id), WriteTarget::Decision(old_id)],
            |tx| crate::ops::decision::amend(tx, new_id, old_id),
        )
    }

    /// Record that one decision rests on another — a `builds_on` edge (one operation = one
    /// transaction). Neither decision's row is touched: this is one edge row and nothing else.
    pub fn decision_builds_on(
        &mut self,
        new_id: i64,
        old_id: i64,
    ) -> Result<crate::model::Decision> {
        self.write_one(
            &[WriteTarget::Decision(new_id), WriteTarget::Decision(old_id)],
            |tx| crate::ops::decision::builds_on(tx, new_id, old_id),
        )
    }

    /// Remove one edge between decisions — all three edge types (one operation = one transaction).
    /// This is how mis-wired edges are corrected; if there is none, it returns `false`. Remove a
    /// `supersedes` edge and the target simply becomes current again, since currency is a derived
    /// projection — there is nothing else to clean up.
    pub fn unlink_decision_edge(&mut self, decision_id: i64, target_decision_id: i64) -> Result<bool> {
        self.write_one(
            &[WriteTarget::Decision(decision_id), WriteTarget::Decision(target_decision_id)],
            |tx| crate::ops::decision::unlink_edge(tx, decision_id, target_decision_id),
        )
    }

    /// Delete a decision — a hard delete (one operation = one transaction). The decision's row and
    /// its task links go in the same transaction (leave one behind and you have a dangling link).
    /// Blobs the delete orphaned are reclaimed after the commit. The ledger line points at the
    /// decision through its `decision` field ([`crate::activity_log::Entry`]).
    pub fn delete_decision(&mut self, id: i64, actor: crate::model::ActorKind) -> Result<()> {
        let orphaned = self.write_one(&[WriteTarget::Decision(id)], |tx| {
            use crate::store_engine::read;
            let title = read::decision_title(tx.conn(), id)?;
            let project = read::decision_project_id(tx.conn(), id)?;
            let activity_id = tx.mint_activity_id()?;
            let orphaned = crate::ops::decision::delete(tx, id)?;
            let entry = crate::activity_log::Entry {
                id: activity_id,
                at: crate::time::Timestamp::now(),
                actor: Some(actor),
                project,
                task: None,
                decision: Some(id),
                event: crate::activity_log::event::decision_deleted(title.as_deref()),
            };
            tx.record_activity(entry);
            Ok(orphaned)
        })?;
        self.reclaim_after_delete(&orphaned);
        Ok(())
    }

    /// Link a decision to a task (one operation = one transaction). Idempotent: if the link already
    /// exists, `created=false`.
    pub fn link_decision(
        &mut self,
        decision_id: i64,
        task_id: i64,
    ) -> Result<(crate::model::DecisionTaskLink, bool)> {
        self.write_one(
            &[WriteTarget::Decision(decision_id), WriteTarget::Task(task_id)],
            |tx| crate::ops::decision::link(tx, decision_id, task_id),
        )
    }

    /// Remove that link (one operation = one transaction). If there is none, it is a no-op and
    /// returns `false`.
    pub fn unlink_decision(&mut self, decision_id: i64, task_id: i64) -> Result<bool> {
        self.write_one(
            &[WriteTarget::Decision(decision_id), WriteTarget::Task(task_id)],
            |tx| crate::ops::decision::unlink(tx, decision_id, task_id),
        )
    }

    /// Add a comment to a decision (one operation = one transaction).
    pub fn add_decision_comment(
        &mut self,
        decision_id: i64,
        author_kind: crate::model::ActorKind,
        text: &str,
    ) -> Result<crate::model::DecisionComment> {
        self.write_one(&[WriteTarget::Decision(decision_id)], |tx| {
            crate::ops::decision::add_comment(tx, decision_id, author_kind, text)
        })
    }

    /// Hard-delete a decision comment (one operation = one transaction). If there is none, it is a
    /// no-op and returns `false`.
    pub fn remove_decision_comment(&mut self, id: i64) -> Result<bool> {
        self.write_one(&[WriteTarget::DecisionComment(id)], |tx| crate::ops::decision::remove_comment(tx, id))
    }

    /// Edit the body of a decision comment (one operation = one transaction). Not found if there is
    /// none.
    pub fn edit_decision_comment(
        &mut self,
        id: i64,
        text: &str,
    ) -> Result<crate::model::DecisionComment> {
        self.write_one(&[WriteTarget::DecisionComment(id)], |tx| crate::ops::decision::edit_comment(tx, id, text))
    }

    /// Create a `blob`-mode attachment (one operation = one transaction). The read of the trailing
    /// `order_key` happens inside this transaction. Ingesting the bytes themselves is the caller's
    /// job, out of band.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_blob(
        &mut self,
        target_type: crate::model::AttachmentTarget,
        target_id: i64,
        blob_hash: &str,
        filename: &str,
        mime: Option<&str>,
        size_bytes: i64,
        created_by_kind: crate::model::ActorKind,
    ) -> Result<crate::model::Attachment> {
        self.write_one(&[WriteTarget::AttachTo(target_type, target_id)], |tx| {
            crate::ops::attachment::add_blob(
                tx, target_type, target_id, blob_hash, filename, mime, size_bytes,
                created_by_kind,
            )
        })
    }

    /// Create a `url`-mode attachment (one operation = one transaction).
    #[allow(clippy::too_many_arguments)]
    pub fn attach_url(
        &mut self,
        target_type: crate::model::AttachmentTarget,
        target_id: i64,
        url: &str,
        label: Option<&str>,
        created_by_kind: crate::model::ActorKind,
    ) -> Result<crate::model::Attachment> {
        self.write_one(&[WriteTarget::AttachTo(target_type, target_id)], |tx| {
            crate::ops::attachment::add_url(
                tx, target_type, target_id, url, label, created_by_kind,
            )
        })
    }

    /// Remove an attachment — a hard delete (one operation = one transaction). If nothing is
    /// attached, it is a no-op and returns `false`. For a blob attachment, the bytes are reclaimed
    /// too, once we have confirmed no other attachment points at them.
    pub fn remove_attachment(&mut self, attachment_id: i64) -> Result<bool> {
        let removed = self.write_one(&[WriteTarget::Attachment(attachment_id)], |tx| {
            crate::ops::attachment::remove(tx, attachment_id)
        })?;
        let orphaned: Vec<String> =
            removed.iter().filter_map(|r| r.blob_hash.clone()).collect();
        self.reclaim_after_delete(&orphaned);
        Ok(removed.is_some())
    }

    /// Delete the attachment rows whose target is gone ([`crate::validate::orphan_attachments`]) and
    /// reclaim the bytes they were holding alive — the other half of what `doctor --fix` calls.
    ///
    /// An orphan is unreachable from every surface: nothing lists it, nothing opens it, and the only thing
    /// it still does is keep its `blob_hash` in the GC root set so the bytes are never collected. Dropping
    /// it destroys nothing a reader could have got to, which is why it sits beside the other cleanups and
    /// asks for no confirmation. The blobs go the same way every delete's do — reclaimed after the commit,
    /// and only where no live attachment still points at the same content.
    ///
    /// **No reach guard, and none is possible**: an attachment's project is read through the row it hung
    /// off, and that row is precisely what is gone. It belongs to no project, exactly as an orphan folder
    /// row does ([`Self::forget_orphan_dirs`]), so there is no project whose binding could contain it and
    /// no project version to move. Returns how many rows were swept.
    pub fn sweep_orphan_attachments(&mut self) -> Result<usize> {
        let orphans = crate::validate::orphan_attachments(self.engine.conn())?;
        if orphans.is_empty() {
            return Ok(0);
        }
        let tx = self.engine.write()?;
        let mut orphaned = Vec::new();
        for orphan in &orphans {
            if let Some(removed) = crate::ops::attachment::remove(&tx, orphan.id)? {
                orphaned.extend(removed.blob_hash);
            }
        }
        tx.commit()?;
        self.reclaim_after_delete(&orphaned);
        Ok(orphans.len())
    }

    /// Drop from the binding registry the folder rows no live project claims
    /// ([`crate::binding::orphan_dirs`]) — this is what `doctor --fix` calls. It tidies an index, it
    /// does not destroy anything: it touches neither the folders' contents nor their `.amenbo`, so it
    /// is safe to run without asking for confirmation. Returns how many folders were forgotten.
    pub fn forget_orphan_dirs(&self) -> Result<usize> {
        let orphans = crate::binding::orphan_dirs(self);
        if orphans.is_empty() {
            return Ok(0);
        }
        let mut registry = self.bindings();
        for dir in &orphans {
            registry.forget_dir(dir);
        }
        self.save_bindings(&registry)?;
        Ok(orphans.len())
    }
}

/// The write wrappers for building an automation's definition. Every one of them is the same shape as
/// its neighbours above — declare what is touched, open one transaction, let [`crate::ops::automation`]
/// do its reads and writes inside it — and what the declaration buys is in [`write_reach`]: the reach
/// guard and the sync version are both read off it, so neither is a thing a new wrapper here can forget.
impl Store {
    /// Add an action to the library (one operation = one transaction). `project_id` `None` is the
    /// device's own library, which is a human's to write: an AI bound to a project is turned away from
    /// it the way it is from the inbox.
    pub fn automation_action_add(
        &mut self,
        project_id: Option<i64>,
        name: &str,
        note: &str,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::NewIn(project_id)], |tx| {
            crate::ops::automation::action_add(tx, project_id, name, note)
        })
    }

    /// **Make a library action of a built-in under a name of its own** (one operation = one transaction)
    /// — the split by its input, one of which is made per list of values in a project's library
    /// ([`crate::ops::automation_builtin::named_action`]). It comes back saved as its version 1.
    pub fn automation_builtin_action_add(
        &mut self,
        project_id: i64,
        key: &str,
        name: &str,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::NewIn(Some(project_id))], |tx| {
            crate::ops::automation_builtin::named_action(tx, key, project_id, name)
        })
    }

    /// **Write a whole action from one prompt** (one operation = one transaction): the action, the one
    /// step carrying that prompt, and the ways out and inputs they are declared with
    /// ([`crate::ops::automation::action_from_prompt`]). Half of it would be an action nothing can
    /// open, which is why it is one write.
    pub fn automation_action_from_prompt(
        &mut self,
        project_id: Option<i64>,
        new: crate::ops::automation::NewStep,
        exits: &[String],
        inputs: &[(String, crate::model::AutomationPortKind, bool)],
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::NewIn(project_id)], |tx| {
            crate::ops::automation::action_from_prompt(tx, project_id, new, exits, inputs)
        })
    }

    /// Rename a library action, or rewrite what it is for (one operation = one transaction).
    pub fn automation_action_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        note: Option<&str>,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_update(tx, id, name, note)
        })
    }

    /// Say whether one run at a time may be inside this action (one operation = one transaction).
    pub fn automation_action_set_one_at_a_time(
        &mut self,
        id: i64,
        on: bool,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_set_one_at_a_time(tx, id, on)
        })
    }

    /// Name the step a placement of this action opens first, or clear it (one operation = one
    /// transaction).
    pub fn automation_action_set_entry(
        &mut self,
        id: i64,
        step_id: Option<i64>,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_set_entry(tx, id, step_id)
        })
    }

    /// Reorder a library action within its library (one operation = one transaction).
    pub fn automation_action_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_move(tx, id, pos)
        })
    }

    /// Move a library action to the device's library (`None`) or a project's (one operation = one
    /// transaction). Both ends are declared, so an AI bound to a project can neither take an action out
    /// of it nor bring one in from the device's library, and both projects' versions move.
    pub fn automation_action_set_scope(
        &mut self,
        id: i64,
        project_id: Option<i64>,
    ) -> Result<crate::model::AutomationAction> {
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Action, id), WriteTarget::NewIn(project_id)],
            |tx| crate::ops::automation::action_set_scope(tx, id, project_id),
        )
    }

    /// Delete a library action with the steps inside it and everything it declared (one operation =
    /// one transaction). Refused while it is placed on a picture.
    pub fn automation_action_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_delete(tx, id)
        })
    }

    /// Save what is inside an action as its next version once its own check passes; the first save of
    /// one still being created finishes its creation (`AMB-D-1005`; one operation = one transaction).
    /// Each placement is declared as well as the action: that first save points the placements standing
    /// on it at version 1, and a device's action can stand on another project's automation.
    pub fn automation_action_save(&mut self, id: i64) -> Result<crate::model::AutomationActionVersion> {
        let mut targets = vec![WriteTarget::AutomationPart(AutomationPart::Action, id)];
        for placement in crate::store_engine::read::automation_placement_ids_using_action(self.engine.conn(), id)? {
            targets.push(WriteTarget::AutomationPart(AutomationPart::Placement, placement));
        }
        self.write_one(&targets, |tx| crate::ops::automation::action_save(tx, id))
    }

    /// Throw away what is written inside an action since its newest version (one operation = one
    /// transaction) — [`crate::ops::automation::action_discard`].
    pub fn automation_action_discard(&mut self, id: i64) -> Result<crate::model::AutomationActionVersion> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, id)], |tx| {
            crate::ops::automation::action_discard(tx, id)
        })
    }

    /// Give up an action made on the spot, with every placement standing on it, the lines into them put
    /// back as they were (`AMB-D-1005`; one operation = one transaction). Each placement is declared as
    /// well as the action: a device's action can stand on another project's automation, and that
    /// picture is rewritten too.
    pub fn automation_action_abandon(&mut self, id: i64) -> Result<()> {
        let mut targets = vec![WriteTarget::AutomationPart(AutomationPart::Action, id)];
        for placement in crate::store_engine::read::automation_placement_ids_using_action(self.engine.conn(), id)? {
            targets.push(WriteTarget::AutomationPart(AutomationPart::Placement, placement));
        }
        self.write_one(&targets, |tx| crate::ops::automation::action_abandon(tx, id))
    }

    /// Create an automation (one operation = one transaction).
    pub fn automation_add(
        &mut self,
        project_id: i64,
        new: crate::ops::automation::NewAutomation,
    ) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::NewIn(Some(project_id))], |tx| {
            crate::ops::automation::add(tx, project_id, new)
        })
    }

    /// **Take one automation in from a file, as new**, into `project_id` (one operation = one
    /// transaction) — [`crate::ops::automation_import::import`]. A refusal anywhere leaves nothing behind.
    /// A file carrying an action of the device's library writes there too, which is a human's to do: an
    /// AI bound to a project is turned away from it, as [`Self::automation_action_add`] is.
    pub fn automation_import(
        &mut self,
        project_id: i64,
        file: &crate::ops::automation_export::AutomationFile,
    ) -> Result<crate::model::Automation> {
        let mut targets = vec![WriteTarget::NewIn(Some(project_id))];
        if file.actions.iter().any(|a| a.global) {
            targets.push(WriteTarget::NewIn(None));
        }
        self.write_one(&targets, |tx| crate::ops::automation_import::import(tx, project_id, file))
    }

    /// Change an automation's name, notes, archived flag, where a failed round is filed or the
    /// classification a failed round's task is filed with (one operation = one transaction) —
    /// [`crate::ops::automation::update`].
    pub fn automation_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        notes: Option<&str>,
        archived: Option<bool>,
        failures_to: Option<Option<crate::model::FailuresTo>>,
        failure_values: Option<&[i64]>,
    ) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::update(tx, id, name, notes, archived, failures_to, failure_values)
        })
    }

    /// Have the most runs of an automation that go at once be `limit`, or no limit (one operation = one
    /// transaction) — [`crate::ops::automation::run_limit_set`].
    pub fn automation_run_limit_set(&mut self, id: i64, limit: Option<u32>) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::run_limit_set(tx, id, limit)
        })
    }

    /// Rank an automation's roles, or stop ranking them (one operation = one transaction) —
    /// [`crate::ops::automation::prioritized_set`].
    pub fn automation_prioritized_set(&mut self, id: i64, on: bool) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::prioritized_set(tx, id, on)
        })
    }

    /// Rank an automation's roles in the order given, every one of them named once (one operation = one
    /// transaction) — [`crate::ops::automation::priority_order_set`].
    pub fn automation_priority_order_set(
        &mut self,
        id: i64,
        role_ids: &[i64],
    ) -> Result<Vec<crate::model::AutomationRole>> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::priority_order_set(tx, id, role_ids)
        })
    }

    /// Have an automation's triggers be the one given, or none (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_set`].
    pub fn automation_trigger_set(
        &mut self,
        id: i64,
        trigger: Option<crate::ops::automation::NewTrigger>,
    ) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::trigger_set(tx, id, trigger)
        })
    }

    /// Add a trigger to an automation, after the ones it has (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_add`].
    pub fn automation_trigger_add(
        &mut self,
        automation_id: i64,
        trigger: crate::ops::automation::NewTrigger,
    ) -> Result<crate::model::AutomationTrigger> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::trigger_add(tx, automation_id, trigger)
        })
    }

    /// Write one trigger afresh (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_update`].
    pub fn automation_trigger_update(
        &mut self,
        trigger_id: i64,
        trigger: crate::ops::automation::NewTrigger,
    ) -> Result<crate::model::AutomationTrigger> {
        let automation_id = self.automation_of_trigger(trigger_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::trigger_update(tx, trigger_id, trigger)
        })
    }

    /// Take one trigger away from its automation (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_delete`].
    pub fn automation_trigger_delete(&mut self, trigger_id: i64) -> Result<()> {
        let automation_id = self.automation_of_trigger(trigger_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::trigger_delete(tx, trigger_id)
        })
    }

    /// Have one trigger be asked or not (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_set_enabled`].
    pub fn automation_trigger_set_enabled(
        &mut self,
        trigger_id: i64,
        enabled: bool,
    ) -> Result<crate::model::AutomationTrigger> {
        let automation_id = self.automation_of_trigger(trigger_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::trigger_set_enabled(tx, trigger_id, enabled)
        })
    }

    /// Skip one trigger's next time, counted at the present (one operation = one transaction) —
    /// [`crate::ops::automation::trigger_skip_next`].
    pub fn automation_trigger_skip_next(&mut self, trigger_id: i64) -> Result<crate::model::AutomationTrigger> {
        let automation_id = self.automation_of_trigger(trigger_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::trigger_skip_next(tx, trigger_id, crate::time::Timestamp::now())
        })
    }

    /// **Hold the triggers of one project, or of every project where `project_id` is `None`**, for
    /// `for_` counted from the present, as `by` held them (one operation = one transaction) —
    /// [`crate::ops::automation::triggers_hold`]. Every project's is outside a reach narrowed to one
    /// project, so an AI bound to one is refused it here as well.
    pub fn automation_triggers_hold(
        &mut self,
        project_id: Option<i64>,
        for_: crate::ops::automation::TriggerHoldFor,
        by: crate::model::ActorKind,
    ) -> Result<crate::model::AutomationTriggerHold> {
        let now = crate::time::Timestamp::now();
        self.write_one(&[Self::trigger_hold_target(project_id)], |tx| {
            crate::ops::automation::triggers_hold(tx, project_id, for_.until(now), Some(by), now)
        })
    }

    /// **Resume the triggers of one project, or of every project where `project_id` is `None`** (one
    /// operation = one transaction) — [`crate::ops::automation::triggers_resume`]. `None` where nothing
    /// held them.
    pub fn automation_triggers_resume(
        &mut self,
        project_id: Option<i64>,
    ) -> Result<Option<crate::model::AutomationTriggerHold>> {
        self.write_one(&[Self::trigger_hold_target(project_id)], |tx| {
            crate::ops::automation::triggers_resume(tx, project_id)
        })
    }

    /// What a hold of the triggers is reached through: its project, or — for every project's — the
    /// place outside every project.
    fn trigger_hold_target(project_id: Option<i64>) -> WriteTarget {
        match project_id {
            Some(project_id) => WriteTarget::Project(project_id),
            None => WriteTarget::NewIn(None),
        }
    }

    /// The automation a trigger is one of — what its write is reached through — or not found.
    fn automation_of_trigger(&self, trigger_id: i64) -> Result<i64> {
        crate::store_engine::read::automation_trigger(self.engine.conn(), trigger_id)?
            .map(|trigger| trigger.automation_id)
            .ok_or_else(|| crate::error::Error::not_found(format!("automation trigger '{trigger_id}' not found")))
    }

    /// Stop an automation from starting new rounds, or let it start them again (one operation = one
    /// transaction) — [`crate::ops::automation::stop`].
    pub fn automation_set_stopped(
        &mut self,
        id: i64,
        stopped: bool,
    ) -> Result<crate::ops::automation::Stopped> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::stop(tx, id, stopped)
        })
    }

    /// Reorder an automation within its project (one operation = one transaction).
    pub fn automation_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::Automation> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::move_to(tx, id, pos)
        })
    }

    /// Save an automation as its next version, once the launch check passes (one operation = one
    /// transaction) — [`crate::ops::automation::save`], asked with Amenbo's own default agent for the
    /// automation's project ([`Self::automation_default_agent`]).
    pub fn automation_save(&mut self, id: i64) -> Result<crate::model::AutomationVersion> {
        let agent = self.automation_default_agent(id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::save(tx, id, agent.as_deref())
        })
    }

    /// **Amenbo's own default agent for an automation** — the last of the three a step's agent is chosen
    /// from, after the step at its placement and the role whose round reaches it
    /// ([`crate::ops::automation_run::Launcher::default_agent`]). Read off this store's configuration
    /// for the automation's project ([`crate::wake::step_agent`]); `None` where the project has no
    /// agent chosen.
    pub fn automation_default_agent(&self, automation_id: i64) -> Result<Option<String>> {
        default_agent(self.engine.conn(), &self.config, automation_id)
    }

    /// Throw away what is written on an automation since its newest version (one operation = one
    /// transaction) — [`crate::ops::automation::discard`].
    pub fn automation_discard(&mut self, id: i64) -> Result<crate::model::AutomationVersion> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::discard(tx, id)
        })
    }

    /// Put an action on an automation (one operation = one transaction).
    pub fn automation_placement_add(
        &mut self,
        automation_id: i64,
        action_id: i64,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)],
            |tx| crate::ops::automation::placement_add(tx, automation_id, action_id),
        )
    }

    /// Put an action in on a line (one operation = one transaction): the placement and the two edges
    /// that leave nothing pointing at nothing — and, straight after a role's start that files a task,
    /// the built-in that closes it ([`crate::ops::automation::close_after_filed`]).
    pub fn automation_placement_insert(
        &mut self,
        edge_id: i64,
        action_id: i64,
    ) -> Result<crate::ops::automation::Placed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Edge, edge_id)], |tx| {
            let from = crate::store_engine::read::automation_edge(tx.conn(), edge_id)?;
            let placement = crate::ops::automation::placement_insert(tx, edge_id, action_id)?;
            let closer = match from {
                Some(edge) => crate::ops::automation::close_after_filed(
                    tx,
                    edge.from_id,
                    exit_name_of(tx, &edge)?.as_deref(),
                    &placement,
                )?,
                None => None,
            };
            Ok(crate::ops::automation::Placed { placement, closer })
        })
    }

    /// Make an empty action and put it in on a line (one operation = one transaction): the action,
    /// the placement, and the two edges that leave nothing pointing at nothing.
    ///
    /// The write declares the shelf as well as the line, because the action being born is what the
    /// device's library would gain — a target the edge alone does not name.
    pub fn automation_placement_insert_new(
        &mut self,
        edge_id: i64,
        shelf: crate::ops::automation::ActionShelf,
        name: &str,
    ) -> Result<crate::ops::automation::Placed> {
        let mut targets = vec![WriteTarget::AutomationPart(AutomationPart::Edge, edge_id)];
        targets.extend(device_shelf(shelf));
        self.write_one(&targets, |tx| {
            let from = crate::store_engine::read::automation_edge(tx.conn(), edge_id)?;
            let placement = crate::ops::automation::placement_insert_new(tx, edge_id, shelf, name)?;
            let closer = match from {
                Some(edge) => crate::ops::automation::close_after_filed(
                    tx,
                    edge.from_id,
                    exit_name_of(tx, &edge)?.as_deref(),
                    &placement,
                )?,
                None => None,
            };
            Ok(crate::ops::automation::Placed { placement, closer })
        })
    }

    /// Put an action on after a way out that says nothing yet (one operation = one transaction): the
    /// placement and the one line from that way out to it — and, straight after a role's start that
    /// files a task, the built-in that closes it ([`crate::ops::automation::close_after_filed`]).
    pub fn automation_placement_insert_at_exit(
        &mut self,
        from_id: i64,
        exit_name: Option<&str>,
        action_id: i64,
    ) -> Result<crate::ops::automation::Placed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, from_id)], |tx| {
            let placement = crate::ops::automation::placement_insert_at_exit(
                tx, from_id, exit_name, action_id,
            )?;
            let closer = crate::ops::automation::close_after_filed(tx, from_id, exit_name, &placement)?;
            Ok(crate::ops::automation::Placed { placement, closer })
        })
    }

    /// Make an empty action and put it on after a way out that says nothing yet (one operation = one
    /// transaction). The shelf is declared as for [`Self::automation_placement_insert_new`].
    pub fn automation_placement_insert_new_at_exit(
        &mut self,
        from_id: i64,
        exit_name: Option<&str>,
        shelf: crate::ops::automation::ActionShelf,
        name: &str,
    ) -> Result<crate::ops::automation::Placed> {
        let mut targets = vec![WriteTarget::AutomationPart(AutomationPart::Placement, from_id)];
        targets.extend(device_shelf(shelf));
        self.write_one(&targets, |tx| {
            let placement = crate::ops::automation::placement_insert_new_at_exit(
                tx, from_id, exit_name, shelf, name,
            )?;
            let closer = crate::ops::automation::close_after_filed(tx, from_id, exit_name, &placement)?;
            Ok(crate::ops::automation::Placed { placement, closer })
        })
    }

    /// **Put a built-in on an automation** (one operation = one transaction): its library action is
    /// written from Amenbo's definition the first time any automation here places it, and found again
    /// after that ([`crate::ops::automation_builtin::action`]).
    ///
    /// The device's shelf is not declared as a target, although the action lands there. What is written
    /// on it is Amenbo's own, from its definition and never edited, not something a person puts on that
    /// shelf — so a session bound to one project may place a built-in as it may place its own actions
    /// (`AMB-D-964`).
    ///
    /// `axis` is the axis a built-in that splits by one splits by, and nothing for any other: that one
    /// is written once per axis, in the axis's project's library (`AMB-D-972`).
    pub fn automation_builtin_place(
        &mut self,
        automation_id: i64,
        key: &str,
        axis: Option<i64>,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)],
            |tx| {
                let action = crate::ops::automation_builtin::action_on(tx, key, axis)?;
                crate::ops::automation::placement_add(tx, automation_id, action.id)
            },
        )
    }

    /// **Put a built-in in on a line** (one operation = one transaction) —
    /// [`Self::automation_builtin_place`] for a picture already drawn: the way out that was pressed
    /// comes to point at the new placement, which goes on to where that way out used to when it has one
    /// way out besides the error one ([`crate::ops::automation::placement_insert`]). The device's shelf
    /// is left undeclared for the same reason as there.
    pub fn automation_builtin_insert(
        &mut self,
        edge_id: i64,
        key: &str,
        axis: Option<i64>,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Edge, edge_id)], |tx| {
            let action = crate::ops::automation_builtin::action_on(tx, key, axis)?;
            crate::ops::automation::placement_insert(tx, edge_id, action.id)
        })
    }

    /// **Put a built-in on after a way out that says nothing yet** (one operation = one transaction) —
    /// [`Self::automation_builtin_insert`] for a way out with no line on it
    /// ([`crate::ops::automation::placement_insert_at_exit`]). The device's shelf is left undeclared
    /// for the same reason as there.
    pub fn automation_builtin_insert_at_exit(
        &mut self,
        from_id: i64,
        exit_name: Option<&str>,
        key: &str,
        axis: Option<i64>,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, from_id)], |tx| {
            let action = crate::ops::automation_builtin::action_on(tx, key, axis)?;
            crate::ops::automation::placement_insert_at_exit(tx, from_id, exit_name, action.id)
        })
    }

    /// Reorder a placement within its automation's lists (one operation = one transaction).
    pub fn automation_placement_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, id)], |tx| {
            crate::ops::automation::placement_move(tx, id, pos)
        })
    }

    /// Move a placement onto another saved version of its action (`AMB-D-1000`; one operation = one
    /// transaction) — [`crate::ops::automation::placement_version_set`].
    pub fn automation_placement_version_set(
        &mut self,
        id: i64,
        version: i64,
    ) -> Result<crate::model::AutomationPlacement> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, id)], |tx| {
            crate::ops::automation::placement_version_set(tx, id, version)
        })
    }

    /// Take a placement off its automation with the answers and lines hanging on it (one operation =
    /// one transaction).
    pub fn automation_placement_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, id)], |tx| {
            crate::ops::automation::placement_delete(tx, id)
        })
    }

    /// Choose who carries one step out at one placement (one operation = one transaction).
    pub fn automation_placement_step_set(
        &mut self,
        placement_id: i64,
        step_id: i64,
        agent: &str,
        model: Option<&str>,
    ) -> Result<crate::model::AutomationPlacementStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, placement_id)], |tx| {
            crate::ops::automation::placement_step_set(tx, placement_id, step_id, agent, model)
        })
    }

    /// Leave nobody chosen for one step at one placement (one operation = one transaction).
    pub fn automation_placement_step_clear(&mut self, placement_id: i64, step_id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, placement_id)], |tx| {
            crate::ops::automation::placement_step_clear(tx, placement_id, step_id)
        })
    }

    /// Define a role in an automation (one operation = one transaction) —
    /// [`crate::ops::automation::role_add`].
    pub fn automation_role_add(
        &mut self,
        automation_id: i64,
        new: crate::ops::automation::NewRole,
    ) -> Result<crate::model::AutomationRole> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)], |tx| {
            crate::ops::automation::role_add(tx, automation_id, new)
        })
    }

    /// Change a role's name, icon, way of working or default agent and model (one operation = one
    /// transaction) — [`crate::ops::automation::role_update`].
    pub fn automation_role_update(
        &mut self,
        id: i64,
        change: crate::ops::automation::RoleChange,
    ) -> Result<crate::model::AutomationRole> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            crate::ops::automation::role_update(tx, id, change)
        })
    }

    /// Put the built-in that takes a task on a role's automation and make the role start there (one
    /// operation = one transaction) — [`crate::ops::automation::role_start_take_task`].
    pub fn automation_role_start_take_task(
        &mut self,
        id: i64,
    ) -> Result<crate::ops::automation::RoleStarted> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            crate::ops::automation::role_start_take_task(tx, id)
        })
    }

    /// Put an action on a role's automation and make the role, one started by a trigger, start there
    /// (one operation = one transaction) — [`crate::ops::automation::role_start_at`].
    pub fn automation_role_start_at(
        &mut self,
        id: i64,
        action_id: i64,
    ) -> Result<crate::ops::automation::RoleStarted> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            crate::ops::automation::role_start_at(tx, id, action_id)
        })
    }

    /// [`Self::automation_role_start_at`] for a built-in, named by its key — and, for the one that
    /// splits by an axis, the axis (one operation = one transaction). The built-in's library action is
    /// written on the way where none was yet, as [`Self::automation_builtin_insert`] does.
    pub fn automation_role_start_at_builtin(
        &mut self,
        id: i64,
        key: &str,
        axis: Option<i64>,
    ) -> Result<crate::ops::automation::RoleStarted> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            let action = crate::ops::automation_builtin::action_on(tx, key, axis)?;
            crate::ops::automation::role_start_at(tx, id, action.id)
        })
    }

    /// Make an empty action and make a role started by a trigger start at it (one operation = one
    /// transaction) — [`crate::ops::automation::role_start_new`].
    pub fn automation_role_start_new(
        &mut self,
        id: i64,
        shelf: crate::ops::automation::ActionShelf,
        name: &str,
    ) -> Result<crate::ops::automation::RoleStarted> {
        let mut targets = vec![WriteTarget::AutomationPart(AutomationPart::Role, id)];
        targets.extend(device_shelf(shelf));
        self.write_one(&targets, |tx| crate::ops::automation::role_start_new(tx, id, shelf, name))
    }

    /// Move one role to a place in the ranking of its automation's roles (one operation = one
    /// transaction) — [`crate::ops::automation::role_priority_set`].
    pub fn automation_role_priority_set(&mut self, id: i64, priority: u32) -> Result<Vec<crate::model::AutomationRole>> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            crate::ops::automation::role_priority_set(tx, id, priority)
        })
    }

    /// Take a role out of its automation (one operation = one transaction).
    pub fn automation_role_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Role, id)], |tx| {
            crate::ops::automation::role_delete(tx, id)
        })
    }

    /// Delete an automation and everything built into it (one operation = one transaction). The
    /// subtree rides one transaction: apply it half-way and a step's ways out outlive the step. An
    /// archived one takes its runs with it, and the files attached to them are reclaimed once the
    /// transaction commits, as [`Self::project_delete`] does.
    pub fn automation_delete(&mut self, id: i64) -> Result<()> {
        let orphaned = self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Automation, id)], |tx| {
            crate::ops::automation::delete(tx, id)
        })?;
        self.reclaim_after_delete(&orphaned);
        Ok(())
    }

    /// **Stop every run a previous launch left standing** — the ones that are `running`
    /// when the app comes up, which cannot be either (one operation = one transaction).
    ///
    /// A run's steps are terminals of the app, so nothing it was carrying out survived the app
    /// ending: a `running` row on the way up is a record of what was true before, and left alone it
    /// holds a task nobody is working. A run waiting in the built-in that waits is the exception, and
    /// goes on waiting ([`crate::ops::automation_stop::stranded`]).
    ///
    /// **The runs it will catch are read first, so the write declares them.** The guard itself is
    /// nothing to this caller — the app's reach is every project — but the declaration is also what
    /// says which projects the write touched, and a sweep that named none would move no project's
    /// sync version while moving its rows. Nothing else writes runs while the app is coming up, so
    /// the list read here is the list the sweep finds.
    pub fn automation_sweep(&mut self) -> Result<Vec<crate::model::AutomationRun>> {
        let conn = self.engine.conn();
        let caught = crate::ops::automation_stop::stranded(conn)?;
        let targets: Vec<WriteTarget> = caught
            .into_iter()
            .map(|id| WriteTarget::AutomationPart(AutomationPart::Run, id))
            .collect();
        self.write_one(&targets, crate::ops::automation_stop::sweep)
    }

    /// **Launch an automation** — check it, copy its steps into a run, and start it (one operation =
    /// one transaction). Where its role's start would wait for a task with none to take, no run is made and
    /// the launch stands open for a run to be started in once one turns up
    /// ([`crate::ops::automation_run::start`]).
    ///
    /// The reach is the automation's, the run being made under it.
    ///
    /// `by` carries what the store cannot answer — which agents this machine can start, whether the
    /// workspace is open, and who pressed ([`crate::ops::automation_run::Launcher`]). What it says of
    /// Amenbo's own default agent is replaced by this store's ([`Self::automation_default_agent`]).
    /// It hands the run nothing: work reaches it as a task filed with one of its roles (`AMB-D-1123`).
    pub fn automation_launch(
        &mut self,
        automation_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
    ) -> Result<crate::ops::automation_run::Started> {
        let agent = self.automation_default_agent(automation_id)?;
        let by = crate::ops::automation_run::Launcher { default_agent: agent.as_deref(), ..*by };
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)],
            |tx| crate::ops::automation_run::start(tx, automation_id, &by),
        )
    }

    /// **Fire one trigger of an automation** — file its task where the trigger is aimed at a role
    /// started by a task, write a pending start of the role where it is aimed at one started by a
    /// trigger, or decide not to (one operation = one transaction) — [`crate::ops::automation_run::fire`].
    /// The run is started once there is room ([`Self::automation_launch_top_up`]). A launch its checks
    /// refuse takes the whole transaction with it, so nothing of that time is left but why (below).
    /// `said` is what the trigger's scripts said to file one, run before this write
    /// ([`crate::ops::automation_run::ask_trigger`]); `None` for a trigger with no script. A trigger
    /// taken away since it was found due files nothing.
    ///
    /// The file the trigger's task is read from, then the files the trigger hands on, are taken in first,
    /// outside the transaction (`AMB-D-1134`, [`crate::ops::automation_run::read_trigger_file`]) — the
    /// files held to the per-file limit of an attachment and put in the blob store, as an attachment's
    /// bytes always are: those it names by their paths are read from there
    /// ([`crate::ops::automation_run::read_trigger_files`]), and those its program left in `out/` are
    /// taken in as a script step's are ([`crate::ops::automation_run::take_in_program_files`],
    /// [`Self::automation_script_ran`]). One not there, or not taken in, is an error, and nothing is
    /// started (`AMB-D-1135`).
    ///
    /// **An error is kept on the trigger** before it is answered ([`Self::automation_trigger_refused`]),
    /// so its screen says why it did not start (`AMB-D-1136`) — whether it came from reading its files
    /// or from the write that would have started.
    pub fn automation_trigger_fire(
        &mut self,
        trigger_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        said: Option<&crate::ops::automation_run::ScriptsSaid>,
    ) -> Result<Option<crate::ops::automation_run::Fired>> {
        let fired = self.fire_trigger(trigger_id, by, said);
        if let Err(why) = &fired {
            // Kept as well as it can be: a store that cannot take this write either has already said
            // why in the error answered.
            let _ = self.automation_trigger_refused(trigger_id, why);
        }
        fired
    }

    /// **Keep on a trigger that it was to start a run now and could not, and why** (`AMB-D-1136`) —
    /// [`crate::ops::automation_run::refused`], in a write of its own. For an error raised where the
    /// run would have been started ([`Self::automation_trigger_fire`]) or before it, where the
    /// trigger's programs gave no answer. A store merely held by another writer is not the trigger's
    /// failure, and is not kept.
    pub fn automation_trigger_refused(&mut self, trigger_id: i64, why: &crate::error::Error) -> Result<()> {
        if matches!(why, crate::error::Error::StoreBusy(_)) {
            return Ok(());
        }
        let Some(trigger) = crate::store_engine::read::automation_trigger(self.engine.conn(), trigger_id)? else {
            return Ok(());
        };
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, trigger.automation_id)],
            |tx| crate::ops::automation_run::refused(tx, trigger_id, why, crate::time::Timestamp::now()),
        )
    }

    /// **Write what a trigger comes to, its script having said no now** (`AMB-D-1278`) —
    /// [`crate::ops::automation_run::said_no`], `scripts` being the programs that were run. Opens no
    /// write where nothing changes, since a script may say no every minute.
    pub fn automation_trigger_said_no(
        &mut self,
        trigger_id: i64,
        scripts: &crate::ops::automation_run::TriggerScripts,
    ) -> Result<()> {
        let now = crate::time::Timestamp::now();
        let Some(trigger) = crate::store_engine::read::automation_trigger(self.engine.conn(), trigger_id)? else {
            return Ok(());
        };
        if crate::ops::automation_run::after_said_no(&trigger, scripts, now).is_none() {
            return Ok(());
        }
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, trigger.automation_id)],
            |tx| crate::ops::automation_run::said_no(tx, trigger_id, scripts, now),
        )
    }

    /// **Keep on these triggers that their time came while the triggers are held** (`AMB-D-1275`) —
    /// [`crate::ops::automation_run::note_met_while_held`], in one write, for the ones a look found
    /// ([`crate::ops::automation_run::TriggersDue::met_while_held`]). A trigger taken away since is passed
    /// over.
    pub fn automation_triggers_met_while_held(&mut self, trigger_ids: &[i64]) -> Result<()> {
        let mut automations = std::collections::BTreeSet::new();
        for &trigger_id in trigger_ids {
            if let Some(trigger) = crate::store_engine::read::automation_trigger(self.engine.conn(), trigger_id)? {
                automations.insert(trigger.automation_id);
            }
        }
        if automations.is_empty() {
            return Ok(());
        }
        let targets: Vec<WriteTarget> =
            automations.into_iter().map(|id| WriteTarget::AutomationPart(AutomationPart::Automation, id)).collect();
        self.write_one(&targets, |tx| {
            crate::ops::automation_run::note_met_while_held(tx, trigger_ids, crate::time::Timestamp::now())
        })
    }

    /// [`Self::automation_trigger_fire`], before what it answers is kept.
    fn fire_trigger(
        &mut self,
        trigger_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        said: Option<&crate::ops::automation_run::ScriptsSaid>,
    ) -> Result<Option<crate::ops::automation_run::Fired>> {
        let Some(trigger) = crate::store_engine::read::automation_trigger(self.engine.conn(), trigger_id)? else {
            return Ok(None);
        };
        let from_file = crate::ops::automation_run::read_trigger_file(&trigger.task)?;
        let blobs = self.blobs();
        let mut files = crate::ops::automation_run::read_trigger_files(
            crate::ops::automation_run::trigger_files(&trigger.task, from_file.as_ref()),
            &self.config.attachment_limits,
            &blobs,
        )?;
        if let Some(wrote) = said.and_then(|said| said.handed(&trigger.task)) {
            files.extend(crate::ops::automation_run::take_in_program_files(
                &wrote.files,
                &self.config.attachment_limits,
                &blobs,
            )?);
        }
        let automation_id = trigger.automation_id;
        let agent = self.automation_default_agent(automation_id)?;
        let by = crate::ops::automation_run::Launcher { default_agent: agent.as_deref(), ..*by };
        self.write_one(
            &[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)],
            |tx| {
                let now = crate::time::Timestamp::now();
                crate::ops::automation_run::fire(tx, trigger_id, &by, now, said, from_file.as_ref(), &files)
            },
        )
    }

    /// **Walk an automation through as a test run** ([`crate::ops::automation_rehearse`]): the launch
    /// and every step opened and reported on the road a run takes, with no agent started and no
    /// built-in carried out.
    ///
    /// **The transaction is never committed.** The run, its steps and the placeholder tasks it filed
    /// are there only for the next step to read, and dropping the transaction takes them all away —
    /// nothing reaches the change feed, and no project's version moves. The reach is still guarded, as
    /// the launch's is: reading an automation out of reach through here would be reading it.
    pub fn automation_rehearse(
        &mut self,
        automation_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
        handed: &crate::ops::automation_run::HandedAtLaunch,
    ) -> Result<crate::ops::automation_rehearse::Rehearsal> {
        let agent = self.automation_default_agent(automation_id)?;
        let by = crate::ops::automation_run::Launcher { default_agent: agent.as_deref(), ..*by };
        let mut tx = self.engine.write()?;
        tx.write_in(self.config.language.as_deref().unwrap_or("en"));
        write_reach::guard(
            tx.conn(),
            self.reach,
            &[WriteTarget::AutomationPart(AutomationPart::Automation, automation_id)],
        )?;
        crate::ops::automation_rehearse::rehearse(&tx, automation_id, &by, handed)
    }

    /// **Put down one thing a step produced**, on the output its id names.
    pub fn automation_out(
        &mut self,
        run_step_id: i64,
        port_id: i64,
        produced: crate::ops::automation_report::Produced<'_>,
    ) -> Result<crate::model::AutomationRunValue> {
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::out(tx, run_step_id, port_id, produced))
    }

    /// **A step has finished**: stamp the way out it left through, keep its report, and answer with
    /// what the run does next.
    pub fn automation_done(
        &mut self,
        run_step_id: i64,
        exit_id: Option<i64>,
        report: &str,
    ) -> Result<crate::ops::automation_report::Next> {
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::done(tx, run_step_id, exit_id, report))
    }

    /// **A script step's program has ended**: write down what it came to, and answer with what the run
    /// does next, as [`Self::automation_done`] does ([`crate::ops::automation_report::script_ran`]).
    ///
    /// The files it left are put in the blob store first, outside the transaction, as an attachment's
    /// bytes always are. One that no output names stays unreferenced, and the sweep collects it
    /// ([`Self::gc_blobs`]).
    pub fn automation_script_ran(
        &mut self,
        run_step_id: i64,
        ran: &crate::ops::automation_script::Ran,
    ) -> Result<crate::ops::automation_report::Next> {
        let blobs = self.blobs();
        let kept = match &ran.ended {
            crate::ops::automation_script::Ended::Wrote { files, .. } => files
                .iter()
                .map(|(name, bytes)| Ok::<_, crate::error::Error>((name.clone(), blobs.ingest_bytes(bytes)?)))
                .collect::<Result<Vec<_>>>()?,
            _ => Vec::new(),
        };
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::script_ran(tx, run_step_id, ran, &kept))
    }

    /// **A script step's program has nobody waiting for it any more, and nothing it came to was kept**:
    /// the step leaves by the error way out, saying so, and the answer is what the run does next
    /// ([`crate::ops::automation_report::script_lost`]).
    pub fn automation_script_lost(&mut self, run_step_id: i64) -> Result<crate::ops::automation_report::Next> {
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::script_lost(tx, run_step_id))
    }

    /// **A clean-room step's files have been put down in its room**: write down what came of it, and
    /// answer with what the run does next where the step left by the error way out for a file it reads
    /// that was not there — `None` where it goes on to start its agent
    /// ([`crate::ops::automation_report::room_placed`]).
    ///
    /// Each file to read is put in the blob store first, from where it was put down in the room, outside
    /// the transaction, as an attachment's bytes always are.
    pub fn automation_room_placed(
        &mut self,
        run_step_id: i64,
        placing: &crate::ops::automation_room::Placing,
    ) -> Result<Option<crate::ops::automation_report::Next>> {
        let blobs = self.blobs();
        let kept = placing
            .placed
            .iter()
            .map(|one| one.read.as_deref().map(|path| blobs.ingest_path(path)).transpose())
            .collect::<Result<Vec<_>>>()?;
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::room_placed(tx, run_step_id, placing, &kept))
    }

    /// **A clean-room step's agent has ended**: write down what it came to, and answer with what the
    /// run does next, as [`Self::automation_done`] does ([`crate::ops::automation_report::room_left`]).
    ///
    /// Each output's file it wrote is put in the blob store first, as a file and held to the per-file
    /// limit of an attachment, outside the transaction, as an attachment's bytes always are
    /// ([`crate::ops::automation_room::outs_kept`]). One that no file output takes stays unreferenced,
    /// and the sweep collects it ([`Self::gc_blobs`]).
    pub fn automation_room_left(
        &mut self,
        run_step_id: i64,
        left: &crate::ops::automation_report::RoomLeft,
    ) -> Result<crate::ops::automation_report::Next> {
        let kept =
            crate::ops::automation_room::outs_kept(&left.outs, &self.config.attachment_limits, &self.blobs())?;
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_report::room_left(tx, run_step_id, left, &kept))
    }

    /// **End a held step whose time has come** — the built-in that waits (`AMB-D-983`) — by its done
    /// way out, and answer with what the run does next, as [`Self::automation_done`] does
    /// ([`crate::ops::automation_builtin::time_up`]).
    pub fn automation_time_up(&mut self, run_step_id: i64) -> Result<crate::ops::automation_report::Next> {
        self.write_on_run_step(run_step_id, |tx| crate::ops::automation_builtin::time_up(tx, run_step_id))
    }

    /// **Ask a run to pause.** An action under way finishes first; a run with none under way pauses now.
    pub fn automation_pause(
        &mut self,
        run_id: i64,
    ) -> Result<crate::ops::automation_stop::Paused> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::pause(tx, run_id)
        })
    }

    /// **Ask a run to pause before it takes its next task**
    /// ([`crate::ops::automation_stop::pause_run_before_next_task`]). A run waiting for room pauses now.
    pub fn automation_pause_run_before_next_task(
        &mut self,
        run_id: i64,
    ) -> Result<crate::ops::automation_stop::Paused> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::pause_run_before_next_task(tx, run_id)
        })
    }

    /// **Pick a paused run up again** ([`crate::ops::automation_stop::resume`]). `startable` and
    /// `models` are a launch's ([`crate::ops::automation_run::Launcher`]): a run paused before its next
    /// task is pointed at the newest saved version and checked as a launch is, with this store's default agent
    /// ([`Self::automation_default_agent`]).
    pub fn automation_resume(
        &mut self,
        run_id: i64,
        startable: Option<&[String]>,
        models: &crate::ops::automation_run::ModelsHere,
    ) -> Result<crate::ops::automation_stop::Resumed> {
        let agent = default_agent_of_run(self.engine.conn(), &self.config, run_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::resume(tx, run_id, startable, models, agent.as_deref())
        })
    }

    /// **Point a run standing where its role starts at a newer saved version**
    /// ([`crate::ops::automation_run::take_up_newer`]). `startable` and `models` are a launch's, as
    /// [`Self::automation_resume`]'s are. The reach is the run's.
    pub fn automation_take_up_newer(
        &mut self,
        run_id: i64,
        startable: Option<&[String]>,
        models: &crate::ops::automation_run::ModelsHere,
    ) -> Result<crate::ops::automation_run::TakenUp> {
        let agent = default_agent_of_run(self.engine.conn(), &self.config, run_id)?;
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_run::take_up_newer(tx, run_id, startable, models, agent.as_deref())
        })
    }

    /// **Cancel a paused run** (one operation = one transaction, `AMB-D-1002`). A run still going is
    /// refused: it is paused first, or force-canceled through [`Self::automation_stop`]. The reach is
    /// the run's, as stopping it.
    pub fn automation_cancel(
        &mut self,
        run_id: i64,
    ) -> Result<crate::ops::automation_stop::Ended> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::cancel(tx, run_id)
        })
    }

    /// **Stop a run now** — the force-cancel (one operation = one transaction).
    ///
    /// The reach is the run's, like opening a step: what this writes are the run's own rows, the task
    /// it was holding, and the line left on that task.
    ///
    /// `ending` is how it ends: [`crate::ops::automation_stop::Ending::Canceled`] for a person who
    /// said stop, a failure with its reason for everything else.
    pub fn automation_stop(
        &mut self,
        run_id: i64,
        ending: crate::ops::automation_stop::Ending,
    ) -> Result<crate::ops::automation_stop::Ended> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::stop(tx, run_id, ending)
        })
    }

    /// **Pause a launch** — each of its runs still going is asked to pause, and no run is started in it
    /// until it is picked up again ([`crate::ops::automation_stop::pause_launch`]). The reach is the
    /// launch's.
    pub fn automation_launch_pause(&mut self, launch_id: i64) -> Result<crate::ops::automation_stop::LaunchActed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::pause_launch(tx, launch_id)
        })
    }

    /// **Pause a launch before each of its runs takes its next task**
    /// ([`crate::ops::automation_stop::pause_launch_before_next_task`]).
    pub fn automation_launch_pause_before_next_task(
        &mut self,
        launch_id: i64,
    ) -> Result<crate::ops::automation_stop::LaunchActed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::pause_launch_before_next_task(tx, launch_id)
        })
    }

    /// **Pick a paused launch up again** ([`crate::ops::automation_stop::resume_launch`]). `startable`
    /// and `models` are a launch's, as [`Self::automation_resume`]'s are, with this store's default agent
    /// for the launch's automation.
    pub fn automation_launch_resume(
        &mut self,
        launch_id: i64,
        startable: Option<&[String]>,
        models: &crate::ops::automation_run::ModelsHere,
    ) -> Result<crate::ops::automation_stop::LaunchActed> {
        let agent = match crate::store_engine::read::automation_launch(self.engine.conn(), launch_id)? {
            Some(launch) => default_agent(self.engine.conn(), &self.config, launch.automation_id)?,
            None => None,
        };
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::resume_launch(tx, launch_id, startable, models, agent.as_deref())
        })
    }

    /// **Cancel a paused launch** ([`crate::ops::automation_stop::cancel_launch`], `AMB-D-1002`). One with
    /// a run still running is refused.
    pub fn automation_launch_cancel(&mut self, launch_id: i64) -> Result<crate::ops::automation_stop::LaunchActed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::cancel_launch(tx, launch_id)
        })
    }

    /// **Stop a launch now** — the force-cancel of every run of it still going
    /// ([`crate::ops::automation_stop::stop_launch`]).
    pub fn automation_launch_stop(&mut self, launch_id: i64) -> Result<crate::ops::automation_stop::LaunchActed> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::stop_launch(tx, launch_id)
        })
    }

    /// **Stop a launch now, and switch off the triggers that lead to it**
    /// ([`crate::ops::automation_stop::stop_launch_and_its_triggers`]) — one write, so a launch that
    /// cannot be stopped switches none off. The triggers are written on the launch's automation.
    pub fn automation_launch_stop_with_triggers(
        &mut self,
        launch_id: i64,
    ) -> Result<crate::ops::automation_stop::LaunchActed> {
        let automation_id = crate::store_engine::read::automation_launch(self.engine.conn(), launch_id)?
            .ok_or_else(|| crate::error::Error::not_found(format!("launch '{launch_id}' not found")))?
            .automation_id;
        self.write_one(
            &[
                WriteTarget::AutomationPart(AutomationPart::Launch, launch_id),
                WriteTarget::AutomationPart(AutomationPart::Automation, automation_id),
            ],
            |tx| crate::ops::automation_stop::stop_launch_and_its_triggers(tx, launch_id),
        )
    }

    /// **Change how many are in one role for this launch alone**
    /// ([`crate::ops::automation_run::launch_headcount_set`]).
    pub fn automation_launch_headcount_set(
        &mut self,
        launch_id: i64,
        role_id: i64,
        headcount: u32,
    ) -> Result<crate::model::AutomationLaunchRole> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_headcount_set(tx, launch_id, role_id, headcount)
        })
    }

    /// **Put one role of this launch back at its definition's headcount**
    /// ([`crate::ops::automation_run::launch_headcount_reset`]).
    pub fn automation_launch_headcount_reset(
        &mut self,
        launch_id: i64,
        role_id: i64,
    ) -> Result<crate::model::AutomationLaunchRole> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_headcount_reset(tx, launch_id, role_id)
        })
    }

    /// **Change the most runs that go at once in this launch alone**
    /// ([`crate::ops::automation_run::launch_limit_set`]).
    pub fn automation_launch_limit_set(
        &mut self,
        launch_id: i64,
        limit: Option<u32>,
    ) -> Result<crate::model::AutomationLaunch> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_limit_set(tx, launch_id, limit)
        })
    }

    /// **Put this launch back at its definition's run limit**
    /// ([`crate::ops::automation_run::launch_limit_reset`]).
    pub fn automation_launch_limit_reset(&mut self, launch_id: i64) -> Result<crate::model::AutomationLaunch> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_limit_reset(tx, launch_id)
        })
    }

    /// **Change the ranking of this launch's roles alone** — whether it is on, the order, or both in one
    /// transaction ([`crate::ops::automation_run::launch_priority_set`]).
    pub fn automation_launch_priority_set(
        &mut self,
        launch_id: i64,
        on: Option<bool>,
        order: Option<&[i64]>,
    ) -> Result<crate::ops::automation_run::LaunchRanking> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_priority_set(tx, launch_id, on, order)
        })
    }

    /// **Put the ranking of this launch's roles back at its definition's**
    /// ([`crate::ops::automation_run::launch_priority_reset`]).
    pub fn automation_launch_priority_reset(
        &mut self,
        launch_id: i64,
    ) -> Result<crate::ops::automation_run::LaunchRanking> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::launch_priority_reset(tx, launch_id)
        })
    }

    /// **Stop one role of a launch taking tasks once the task under way is done**
    /// ([`crate::ops::automation_stop::hold_launch_role`]).
    pub fn automation_launch_role_hold(
        &mut self,
        launch_id: i64,
        role_id: i64,
    ) -> Result<crate::ops::automation_stop::RoleHeld> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::hold_launch_role(tx, launch_id, role_id)
        })
    }

    /// **Take one role of a launch up again** ([`crate::ops::automation_stop::release_launch_role`]).
    pub fn automation_launch_role_release(
        &mut self,
        launch_id: i64,
        role_id: i64,
    ) -> Result<crate::model::AutomationLaunchRole> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_stop::release_launch_role(tx, launch_id, role_id)
        })
    }

    /// **Start one more run in a running launch**, where there is room and a task to take — or nothing
    /// (one operation = one transaction) — [`crate::ops::automation_run::top_up`]. A launch its checks
    /// refuse takes the whole transaction with it.
    pub fn automation_launch_top_up(
        &mut self,
        launch_id: i64,
        by: &crate::ops::automation_run::Launcher<'_>,
    ) -> Result<Option<crate::model::AutomationRun>> {
        let agent = match crate::store_engine::read::automation_launch(self.engine.conn(), launch_id)? {
            Some(launch) => default_agent(self.engine.conn(), &self.config, launch.automation_id)?,
            None => None,
        };
        let by = crate::ops::automation_run::Launcher { default_agent: agent.as_deref(), ..*by };
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Launch, launch_id)], |tx| {
            crate::ops::automation_run::top_up(tx, launch_id, &by)
        })
    }

    /// **A step's program ended before the step reported** — fail its run as a crash, where the step
    /// is still the one the run is on (one operation = one transaction). The reach is the run's.
    pub fn automation_step_ended(
        &mut self,
        run_step_id: i64,
    ) -> Result<Option<crate::ops::automation_stop::Ended>> {
        let Some(step) = crate::store_engine::read::automation_run_step(self.engine.conn(), run_step_id)?
        else {
            return Ok(None);
        };
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, step.run_id)], |tx| {
            crate::ops::automation_stop::step_ended(tx, run_step_id)
        })
    }

    /// **Keep what an agent's step had on its terminal as its run failed** (one operation = one
    /// transaction), answering whether it was written
    /// ([`crate::ops::automation_stop::keep_failed_screen`]).
    pub fn automation_keep_failed_screen(
        &mut self,
        run_step_id: i64,
        screen: &str,
        code: Option<i64>,
    ) -> Result<bool> {
        let Some(step) = crate::store_engine::read::automation_run_step(self.engine.conn(), run_step_id)?
        else {
            return Ok(false);
        };
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, step.run_id)], |tx| {
            crate::ops::automation_stop::keep_failed_screen(tx, run_step_id, screen, code)
        })
    }

    /// **Say a failed run has been seen** (one operation = one transaction), so it leaves the top of the
    /// runs tab for the history under it. The reach is the run's, like stopping it; `by` is kept as
    /// whose mark it is (`AMB-D-989`).
    pub fn automation_acknowledge(
        &mut self,
        run_id: i64,
        by: crate::model::ActorKind,
    ) -> Result<crate::model::AutomationRun> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_stop::acknowledge(tx, run_id, by)
        })
    }

    /// **Open one step of a run** — write the execution down and build the text its terminal is
    /// started on (one operation = one transaction).
    ///
    /// The reach is the run's, not the automation's: what this writes are the run's own rows, and a
    /// run is filed under the project it was launched from.
    ///
    /// `startable` is what this machine can start, handed in the way the launch takes it
    /// (`AMB-D-792`): `None` is nobody asked, and then no step is judged on its agent.
    ///
    /// **A built-in that drives git does that first, outside the transaction**
    /// ([`crate::ops::automation_builtin::work_outside`]): a fetch waits on the remote, and every other
    /// writer to the store would wait on it too. The transaction writes down what came of it.
    pub fn automation_step_open(
        &mut self,
        run_id: i64,
        at: crate::model::RunDefKey,
        startable: Option<&[String]>,
    ) -> Result<crate::ops::automation_step::Opened> {
        let language = self.config.language.as_deref().unwrap_or("en");
        let outside = crate::ops::automation_builtin::work_outside(self.engine.conn(), language, run_id, at)?;
        self.write_on_run(run_id, &[WriteTarget::AutomationPart(AutomationPart::Run, run_id)], |tx| {
            crate::ops::automation_step::open(tx, run_id, at, startable, outside)
        })
    }

    /// Add a step to a library action (one operation = one transaction).
    pub fn automation_step_add(
        &mut self,
        action_id: i64,
        new: crate::ops::automation::NewStep,
    ) -> Result<crate::model::AutomationStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, action_id)], |tx| {
            crate::ops::automation::step_add(tx, action_id, new)
        })
    }

    /// Change a step (one operation = one transaction).
    #[allow(clippy::too_many_arguments)]
    pub fn automation_step_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        prompt: Option<&str>,
        interactive: Option<bool>,
        work_dir_ref: Option<Option<&str>>,
        report_to_task: Option<bool>,
        show_history: Option<bool>,
        show_notes: Option<bool>,
        show_decisions: Option<bool>,
        show_comments: Option<bool>,
        script: Option<Option<crate::ops::automation::NewScript>>,
        expected_minutes: Option<Option<i64>>,
        clean_room: Option<bool>,
    ) -> Result<crate::model::AutomationStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, id)], |tx| {
            crate::ops::automation::step_update(
                tx,
                id,
                name,
                prompt,
                interactive,
                work_dir_ref,
                report_to_task,
                show_history,
                show_notes,
                show_decisions,
                show_comments,
                script,
                expected_minutes,
                clean_room,
            )
        })
    }

    /// Put a step in on a line (one operation = one transaction): the step, the ways out and inputs it
    /// was written with, and the two edges that leave nothing pointing at nothing.
    pub fn automation_step_insert(
        &mut self,
        edge_id: i64,
        new: crate::ops::automation::NewStep,
        exits: &[String],
        inputs: &[(String, crate::model::AutomationPortKind, bool)],
    ) -> Result<crate::model::AutomationStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Edge, edge_id)], |tx| {
            crate::ops::automation::step_insert(tx, edge_id, new, exits, inputs)
        })
    }

    /// Put a step on after a way out that says nothing yet (one operation = one transaction): the
    /// step, the ways out and inputs it was written with, and the one line from that way out to it.
    pub fn automation_step_insert_at_exit(
        &mut self,
        from_id: i64,
        exit_name: Option<&str>,
        new: crate::ops::automation::NewStep,
        exits: &[String],
        inputs: &[(String, crate::model::AutomationPortKind, bool)],
    ) -> Result<crate::model::AutomationStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, from_id)], |tx| {
            crate::ops::automation::step_insert_at_exit(tx, from_id, exit_name, new, exits, inputs)
        })
    }

    /// Reorder a step within its action's lists (one operation = one transaction).
    pub fn automation_step_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationStep> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, id)], |tx| {
            crate::ops::automation::step_move(tx, id, pos)
        })
    }

    /// Delete a step with its declarations and every edge and wire naming it (one operation = one
    /// transaction).
    pub fn automation_step_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, id)], |tx| {
            crate::ops::automation::step_delete(tx, id)
        })
    }

    /// Add a way out to a step or a library action (one operation = one transaction).
    pub fn automation_exit_add(
        &mut self,
        owner_kind: crate::model::AutomationOwner,
        owner_id: i64,
        name: Option<&str>,
    ) -> Result<crate::model::AutomationExit> {
        self.write_one(&[declarer_target(owner_kind, owner_id)], |tx| {
            crate::ops::automation::exit_add(tx, owner_kind, owner_id, name)
        })
    }

    /// Rename a way out (one operation = one transaction). Whatever named the old name is parted from it.
    pub fn automation_exit_rename(
        &mut self,
        id: i64,
        name: Option<&str>,
    ) -> Result<crate::model::AutomationExit> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Exit, id)], |tx| {
            crate::ops::automation::exit_rename(tx, id, name)
        })
    }

    /// Reorder a way out within its owner's list (one operation = one transaction).
    pub fn automation_exit_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationExit> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Exit, id)], |tx| {
            crate::ops::automation::exit_move(tx, id, pos)
        })
    }

    /// Delete a way out with the outputs declared on it (one operation = one transaction).
    pub fn automation_exit_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Exit, id)], |tx| {
            crate::ops::automation::exit_delete(tx, id)
        })
    }

    /// Declare a port — an input on a step or an action, an output on a way out — and, with `room_path`,
    /// where its file goes in a clean room, or with `rewrites`, which file of the room a file output
    /// rewrites in place (one operation = one transaction: a path or a file refused leaves no port
    /// behind).
    #[allow(clippy::too_many_arguments)]
    pub fn automation_port_add(
        &mut self,
        owner_kind: crate::model::AutomationPortOwner,
        owner_id: i64,
        direction: crate::model::AutomationPortDirection,
        name: &str,
        kind: crate::model::AutomationPortKind,
        required: bool,
        room_path: Option<&str>,
        rewrites: Option<crate::model::AutomationRewrite>,
    ) -> Result<crate::model::AutomationPort> {
        let target = match owner_kind.declarer() {
            Some(declarer) => declarer_target(declarer, owner_id),
            None => WriteTarget::AutomationPart(AutomationPart::Exit, owner_id),
        };
        self.write_one(&[target], |tx| {
            let port = crate::ops::automation::port_add(tx, owner_kind, owner_id, direction, name, kind, required)?;
            if room_path.is_none() && rewrites.is_none() {
                return Ok(port);
            }
            crate::ops::automation::port_update(
                tx,
                port.id,
                None,
                None,
                None,
                None,
                None,
                room_path.map(Some),
                rewrites.map(Some),
            )
        })
    }

    /// Change a port's name, what it carries, whether it is required, where a file output's file is put
    /// back and what it is named with, where its file goes in a clean room, or which file of the room a
    /// file output rewrites in place (one operation = one transaction).
    #[allow(clippy::too_many_arguments)]
    pub fn automation_port_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        kind: Option<crate::model::AutomationPortKind>,
        required: Option<bool>,
        place_at: Option<Option<&str>>,
        ext: Option<Option<&str>>,
        room_path: Option<Option<&str>>,
        rewrites: Option<Option<crate::model::AutomationRewrite>>,
    ) -> Result<crate::model::AutomationPort> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Port, id)], |tx| {
            crate::ops::automation::port_update(tx, id, name, kind, required, place_at, ext, room_path, rewrites)
        })
    }

    /// Reorder a port within its owner's list (one operation = one transaction).
    pub fn automation_port_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationPort> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Port, id)], |tx| {
            crate::ops::automation::port_move(tx, id, pos)
        })
    }

    /// Delete a port (one operation = one transaction).
    pub fn automation_port_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Port, id)], |tx| {
            crate::ops::automation::port_delete(tx, id)
        })
    }

    /// Hand a step a file to read, at the bottom of its list, and, with `room_path`, where it goes in a
    /// clean room (one operation = one transaction: a path refused leaves no file behind).
    pub fn automation_step_file_add(
        &mut self,
        step_id: i64,
        name: &str,
        path: &str,
        room_path: Option<&str>,
    ) -> Result<crate::model::AutomationStepFile> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, step_id)], |tx| {
            let file = crate::ops::automation::step_file_add(tx, step_id, name, path)?;
            match room_path {
                Some(room) => crate::ops::automation::step_file_update(tx, file.id, None, None, Some(Some(room))),
                None => Ok(file),
            }
        })
    }

    /// Change a file a step reads: its name, where it is, or where it goes in a clean room (one operation =
    /// one transaction).
    pub fn automation_step_file_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        path: Option<&str>,
        room_path: Option<Option<&str>>,
    ) -> Result<crate::model::AutomationStepFile> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::StepFile, id)], |tx| {
            crate::ops::automation::step_file_update(tx, id, name, path, room_path)
        })
    }

    /// Stop handing a step a file to read (one operation = one transaction).
    pub fn automation_step_file_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::StepFile, id)], |tx| {
            crate::ops::automation::step_file_delete(tx, id)
        })
    }

    /// Hand a clean-room step an MCP server, at the bottom of its list (one operation = one transaction).
    pub fn automation_step_mcp_add(
        &mut self,
        step_id: i64,
        name: &str,
        command: &str,
        args: &[String],
        tools: &[String],
    ) -> Result<crate::model::AutomationStepMcp> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Step, step_id)], |tx| {
            crate::ops::automation::step_mcp_add(tx, step_id, name, command, args, tools)
        })
    }

    /// Change an MCP server a step is handed: its name, its program, its arguments or the tools the agent
    /// is let use (one operation = one transaction).
    pub fn automation_step_mcp_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        command: Option<&str>,
        args: Option<&[String]>,
        tools: Option<&[String]>,
    ) -> Result<crate::model::AutomationStepMcp> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::StepMcp, id)], |tx| {
            crate::ops::automation::step_mcp_update(tx, id, name, command, args, tools)
        })
    }

    /// Stop handing a step an MCP server (one operation = one transaction).
    pub fn automation_step_mcp_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::StepMcp, id)], |tx| {
            crate::ops::automation::step_mcp_delete(tx, id)
        })
    }

    /// Declare a setting on a library action (one operation = one transaction).
    pub fn automation_cfg_add(
        &mut self,
        action_id: i64,
        name: &str,
        kind: crate::model::AutomationCfgKind,
        required: bool,
        options: Option<&str>,
    ) -> Result<crate::model::AutomationCfg> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Action, action_id)], |tx| {
            crate::ops::automation::cfg_add(tx, action_id, name, kind, required, options)
        })
    }

    /// Change a setting's declaration (one operation = one transaction).
    pub fn automation_cfg_update(
        &mut self,
        id: i64,
        name: Option<&str>,
        kind: Option<crate::model::AutomationCfgKind>,
        required: Option<bool>,
        options: Option<Option<&str>>,
    ) -> Result<crate::model::AutomationCfg> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Cfg, id)], |tx| {
            crate::ops::automation::cfg_update(tx, id, name, kind, required, options)
        })
    }

    /// Answer a setting on one placement (one operation = one transaction). The placement takes a row
    /// of its own under the action's declared name, and the answer goes there.
    pub fn automation_cfg_set(
        &mut self,
        placement_id: i64,
        name: &str,
        value: Option<&str>,
    ) -> Result<crate::model::AutomationCfg> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Placement, placement_id)], |tx| {
            crate::ops::automation::cfg_set(tx, placement_id, name, value)
        })
    }

    /// Reorder a setting within its owner's list (one operation = one transaction).
    pub fn automation_cfg_move(
        &mut self,
        id: i64,
        pos: crate::ops::Position,
    ) -> Result<crate::model::AutomationCfg> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Cfg, id)], |tx| {
            crate::ops::automation::cfg_move(tx, id, pos)
        })
    }

    /// Delete a setting (one operation = one transaction).
    pub fn automation_cfg_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Cfg, id)], |tx| {
            crate::ops::automation::cfg_delete(tx, id)
        })
    }

    /// Say what happens after one box leaves through one way out (one operation = one transaction).
    pub fn automation_edge_add(
        &mut self,
        owner_kind: crate::model::AutomationPictureOwner,
        from_id: i64,
        exit_name: Option<&str>,
        target: crate::ops::automation::EdgeTarget,
        max_times: Option<i64>,
    ) -> Result<crate::model::AutomationEdge> {
        self.write_one(&[box_target(owner_kind, from_id)], |tx| {
            crate::ops::automation::edge_add(tx, owner_kind, from_id, exit_name, target, max_times)
        })
    }

    /// Change where an edge goes, or how often it may be taken (one operation = one transaction).
    pub fn automation_edge_update(
        &mut self,
        id: i64,
        target: Option<crate::ops::automation::EdgeTarget>,
        max_times: Option<Option<i64>>,
    ) -> Result<crate::model::AutomationEdge> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Edge, id)], |tx| {
            crate::ops::automation::edge_update(tx, id, target, max_times)
        })
    }

    /// Delete an edge (one operation = one transaction).
    pub fn automation_edge_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Edge, id)], |tx| {
            crate::ops::automation::edge_delete(tx, id)
        })
    }

    /// Join what one way out hands on to what a later box takes in (one operation = one transaction).
    ///
    /// An end at [`crate::model::ACTION_BOUNDARY`] is the action itself, not a step, so only the other
    /// end is checked for reach — the action is the one that step is inside. A wire with the boundary at
    /// both ends is left for the op to refuse.
    ///
    /// The flag is whether the wire was drawn just now: `false` answers the same wire already there
    /// ([`crate::ops::automation::draw_wire`]).
    pub fn automation_wire_add(
        &mut self,
        owner_kind: crate::model::AutomationPictureOwner,
        from_id: i64,
        from_exit_name: Option<&str>,
        from_port_name: &str,
        to_id: i64,
        to_port_name: &str,
    ) -> Result<(crate::model::AutomationWire, bool)> {
        let targets: Vec<WriteTarget> = [from_id, to_id]
            .into_iter()
            .filter(|&id| id != crate::model::ACTION_BOUNDARY)
            .map(|id| box_target(owner_kind, id))
            .collect();
        self.write_one(
            &targets,
            |tx| {
                crate::ops::automation::draw_wire(
                    tx,
                    owner_kind,
                    from_id,
                    from_exit_name,
                    from_port_name,
                    to_id,
                    to_port_name,
                )
            },
        )
    }

    /// Delete a wire (one operation = one transaction).
    pub fn automation_wire_delete(&mut self, id: i64) -> Result<()> {
        self.write_one(&[WriteTarget::AutomationPart(AutomationPart::Wire, id)], |tx| {
            crate::ops::automation::wire_delete(tx, id)
        })
    }
}

/// The write target for whichever of the two declared a way out or a port.
fn declarer_target(owner_kind: crate::model::AutomationOwner, owner_id: i64) -> WriteTarget {
    match owner_kind {
        crate::model::AutomationOwner::Step => {
            WriteTarget::AutomationPart(AutomationPart::Step, owner_id)
        }
        crate::model::AutomationOwner::Action => {
            WriteTarget::AutomationPart(AutomationPart::Action, owner_id)
        }
    }
}

/// The write target for one box of a picture: an automation's is a placement, an action's is a step.
fn box_target(owner_kind: crate::model::AutomationPictureOwner, box_id: i64) -> WriteTarget {
    match owner_kind {
        crate::model::AutomationPictureOwner::Automation => {
            WriteTarget::AutomationPart(AutomationPart::Placement, box_id)
        }
        crate::model::AutomationPictureOwner::Action => {
            WriteTarget::AutomationPart(AutomationPart::Step, box_id)
        }
    }
}

impl Store {
    /// Write only the settings (`config.json`) to disk. The domain data has already been committed by
    /// the write wrappers, one transaction per operation, so this is what a surface (CLI, GUI) calls
    /// after it has changed `store.config`.
    pub fn save_config(&mut self) -> Result<()> {
        self.persist()
    }

    /// Write the settings to disk. The truth source for domain data is the engine (the write wrappers
    /// have already landed it, one transaction per operation), so all this is responsible for is
    /// persisting the config.
    pub(super) fn persist(&mut self) -> Result<()> {
        ensure_dir(&self.paths.base_dir)?;
        let cfg_json = serde_json::to_string_pretty(&self.config)?;
        write_atomic(&self.paths.config_file, cfg_json.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paths;

    fn line(tx: &WriteTx<'_>, title: &str) -> Result<crate::activity_log::Entry> {
        Ok(crate::activity_log::Entry {
            id: tx.mint_activity_id()?,
            at: crate::time::Timestamp::now(),
            actor: Some(crate::model::ActorKind::Ai),
            project: None,
            task: None,
            decision: None,
            event: crate::activity_log::event::task_created(title),
        })
    }

    fn ledger(s: &Store) -> Vec<serde_json::Value> {
        std::fs::read_to_string(&s.paths.activity_file)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).expect("a whole line of JSON"))
            .collect()
    }

    /// The lines an operation queues reach the ledger once it commits, in the order it queued them, each
    /// under the id minted for it inside the transaction.
    #[test]
    fn the_lines_an_operation_queues_are_appended_after_it_commits() {
        let dir = amenbo_scratch::scratch("write-one-activity");
        let mut s = Store::open_at(Paths::at(dir.clone())).unwrap();

        let ids = s
            .write_one(&[], |tx| {
                let first = line(tx, "first")?;
                let second = line(tx, "second")?;
                let ids = (first.id, second.id);
                tx.record_activity(first);
                tx.record_activity(second);
                Ok(ids)
            })
            .unwrap();

        let lines = ledger(&s);
        let got: Vec<_> = lines.iter().map(|l| (l["id"].as_i64(), l["event"]["title"].clone())).collect();
        assert_eq!(
            got,
            vec![(Some(ids.0), serde_json::json!("first")), (Some(ids.1), serde_json::json!("second"))]
        );
        assert!(ids.0 < ids.1, "each line takes its own number from the activity sequence");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A path that opens the store's engine itself, the way `due::emit` or `save_bindings` do, carries
    /// its queued lines out just as `write_one` does: the store names its ledger on the engine it opens.
    #[test]
    fn a_write_opened_outside_write_one_still_reaches_the_ledger() {
        let dir = amenbo_scratch::scratch("engine-write-activity");
        let s = Store::open_at(Paths::at(dir.clone())).unwrap();

        let tx = s.engine.write().unwrap();
        let entry = line(&tx, "direct").unwrap();
        let id = entry.id;
        tx.record_activity(entry);
        tx.commit().unwrap();

        let lines = ledger(&s);
        let got: Vec<_> = lines.iter().map(|l| (l["id"].as_i64(), l["event"]["title"].clone())).collect();
        assert_eq!(got, vec![(Some(id), serde_json::json!("direct"))]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An operation that fails after queuing a line leaves no line: the line goes with the rolled-back
    /// batch, and so does the id minted for it.
    #[test]
    fn a_failed_operation_leaves_no_line() {
        let dir = amenbo_scratch::scratch("write-one-activity-rollback");
        let mut s = Store::open_at(Paths::at(dir.clone())).unwrap();

        let mut minted = None;
        let failed: Result<()> = s.write_one(&[], |tx| {
            let entry = line(tx, "never")?;
            minted = Some(entry.id);
            tx.record_activity(entry);
            Err(crate::error::Error::invalid("the operation fails after queuing"))
        });
        assert!(failed.is_err());
        assert!(ledger(&s).is_empty(), "a rolled-back operation leaves no line in the ledger");

        let next = s.write_one(&[], |tx| Ok(tx.mint_activity_id()?)).unwrap();
        assert_eq!(Some(next), minted, "the id minted inside the rolled-back batch is not spent");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The blobs an operation let go of ([`WriteTx::let_blobs_go`]) are reclaimed once it commits — those
    /// no attachment points at any more. Bytes another attachment still points at stay, and so does
    /// anything the full sweep would find left over afterwards.
    #[test]
    fn the_blobs_an_operation_let_go_of_are_reclaimed_once_it_commits() {
        use crate::model::{ActorKind, AttachmentTarget};
        let dir = amenbo_scratch::scratch("write-one-blobs");
        let mut s = Store::open_at(Paths::at(dir.clone())).unwrap();
        let dropped = s.blobs().ingest_bytes(b"Alice's notes").unwrap().hash;
        let shared = s.blobs().ingest_bytes(b"Bob's notes").unwrap().hash;
        s.write_one(&[], |tx| {
            for (run, hash) in [(1, &dropped), (1, &shared), (2, &shared)] {
                crate::ops::attachment::add_blob(tx, AttachmentTarget::AutomationRun, run, hash, "notes.txt", None, 1, ActorKind::Ai)?;
            }
            Ok(())
        })
        .unwrap();
        // The reclaim spares bytes younger than GC_MIN_AGE, so age them past it.
        let old = std::time::SystemTime::now() - (crate::blob::GC_MIN_AGE + std::time::Duration::from_secs(60));
        for hash in [&dropped, &shared] {
            let f = std::fs::File::options().write(true).open(dir.join(crate::blob::BLOBS_SUBDIR).join(hash)).unwrap();
            f.set_modified(old).unwrap();
        }

        s.write_one(&[], |tx| {
            tx.let_blobs_go(crate::ops::sweep_polymorphic(tx, AttachmentTarget::AutomationRun, 1)?);
            Ok(())
        })
        .unwrap();

        assert!(!s.blobs().has(&dropped), "the bytes nothing points at any more are gone");
        assert!(s.blobs().has(&shared), "the bytes another attachment points at stay");
        assert_eq!(s.gc_blobs(std::time::Duration::ZERO).unwrap().removed, 0, "the sweep finds nothing left over");
        std::fs::remove_dir_all(&dir).ok();
    }
}
