//! Task operations.
//!
//! Ordering: a task's placement is `Task.order_key`, held on the task itself. Relations between tasks are
//! expressed by exactly one thing — the dependency edge (`ops/dependency.rs`).
//!
//! **Writes are SQL straight at the engine.** Each mutator takes the [`WriteTx`] (`BEGIN IMMEDIATE`) the
//! caller opened, and does its reads (the `before` snapshot, the new id from `next_id`, the siblings' `order_key`s,
//! the CAS for a reservation) and its writes **inside the same transaction**. Hoist a read out of it and two
//! writers will both write on top of the same snapshot, erasing each other. The transaction is opened by
//! [`crate::Store`]'s write wrappers (`add_task` / `set_task_status` / …), which are all the CLI and the GUI
//! ever call.

use chrono::NaiveDate;

use crate::activity_log;
use crate::error::{Error, ErrorCode, Msg, Result};
use crate::model::{
    ActorKind, AttachmentTarget, DecisionStatus, Priority, Schedule, Subtype, Task, TaskStatus,
};
use crate::ops::{emit_create, emit_update, event, place, MadeIn, Noun, Position};
use crate::store_engine::{read, record, WriteTx};
use crate::view::ReserveBlocker;
use crate::time::Timestamp;

/// This entity's word (the English/Japanese pair for `not_found` messages).
pub(crate) const NOUN: Noun = Noun { en: "task", code: ErrorCode::NotFoundTask };

/// Which kind a type-prefixed reference names — the code in `AMB-T-<n>` / `AMB-D-<n>`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TypedKind {
    Task,
    Decision,
}

/// Split a type-prefixed reference — `AMB-T-<n>` / `AMB-D-<n>`, or the bare `T-<n>` / `D-<n>`, prefixes
/// case-insensitive — into `(kind, number)`. Tasks and decisions have separate number spaces, so the code
/// lets a number that `#<n>` alone would leave ambiguous name its type. `None` if the input does not fit the
/// form. Shared with decision reference resolution (hence `pub(crate)`).
///
/// `AMB-` is what Amenbo *renders* ([`crate::idref`]), so accepting it is what makes a ref the user
/// copied off the screen paste back in. The bare form stays accepted because reading is the loose side: the
/// collision the namespace exists to prevent is in foreign text, and text a user hands Amenbo directly is
/// not foreign.
pub(crate) fn parse_typed_ref(s: &str) -> Option<(TypedKind, u32)> {
    let (head, num) = crate::idref::strip_namespace(s).split_once('-')?;
    let kind = if head.eq_ignore_ascii_case(crate::idref::RefKind::Task.code()) {
        TypedKind::Task
    } else if head.eq_ignore_ascii_case(crate::idref::RefKind::Decision.code()) {
        TypedKind::Decision
    } else {
        return None;
    };
    Some((kind, num.parse().ok()?))
}

/// Read `#12` or `12` (decimal only) as a `number`; `None` if it does not fit. Shared with decisions
/// (`pub(crate)`).
pub(crate) fn parse_number_ref(s: &str) -> Option<u32> {
    let body = s.strip_prefix('#').unwrap_or(s);
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    body.parse().ok()
}

pub struct NewTask {
    pub title: String,
    /// The already-resolved project id.
    pub project_id: Option<i64>,
    pub due: Option<Schedule>,
    pub start: Option<Schedule>,
    pub priority: Option<Priority>,
    pub notes: String,
    /// The creator's facet. Left unset, the creator is unknown (and treated as "not authored by the AI").
    pub created_by_kind: Option<ActorKind>,
    /// The bound folder this task is worked in, already resolved to a binding id (`AMB-D-648`). Left
    /// unset, the task names no folder. The create reads nothing of where it was typed: filling it from
    /// there when `--at` is left out (`AMB-D-1012`) is the caller's to do before it calls.
    pub at_binding_id: Option<i64>,
    /// The session this was filed from ([`MadeIn`], `AMB-D-897`), or `None` for a task filed outside the
    /// talk window. Stated by the caller for the same reason `at_binding_id` is — the create reads
    /// nothing of where it was typed.
    pub made_in: Option<MadeIn>,
    /// The role this task is worked under, by its id — one of the roles an automation of the task's own
    /// project defines. Left unset, the task has no role.
    pub role_id: Option<i64>,
    /// The step execution of an automation run this was filed in, or `None` for a task filed outside
    /// every run. Stated by the caller for the reason `made_in` is. An id that names no step is
    /// written as `None`: it came off an environment this store did not set.
    pub made_in_run_step_id: Option<i64>,
}

/// Create a task. **There are two read-then-writes here** — the conversational sequence number
/// (`next_id`) and the siblings' `order_key`s for placement. Both are read inside the same
/// `BEGIN IMMEDIATE` transaction as the write: read them outside it and two concurrent writers see the same
/// high-water mark and **take the same number**.
pub fn add(tx: &WriteTx<'_>, input: NewTask) -> Result<Task> {
    if input.title.trim().is_empty() {
        return Err(Error::invalid("a task title cannot be empty"));
    }
    let now = Timestamp::now();

    // Allocate the conversational sequence number. The id (INTEGER PK) *is* that number, and numbers are
    // **globally unique on the device** — so the mark is read without narrowing to a project (the id is
    // mandatory, so an inbox task gets one too). It is read inside the same `BEGIN IMMEDIATE` as the write
    // (`next_id`) — read it outside and a concurrent writer takes the same id.
    let id = read::next_id(tx.conn(), "task")?;

    // With a project, allocate an `order_key` and put it on the task's own columns; without one it is an
    // inbox task (all `None`). The sibling ordering is computed before the task is inserted (the new task
    // does not count as its own sibling).
    let (project_id, order_key) = match input.project_id {
        Some(proj) => {
            let sibs = read::placement_siblings(tx.conn(), proj, None)?;
            let key = place(&sibs, &Position::Bottom)?;
            (Some(proj), Some(key))
        }
        None => (None, None),
    };

    checked_role(tx, project_id, input.role_id)?;
    // A step that is not there is dropped rather than refused: filing a task inside a step is never
    // refused (`AMB-D-1011`), and an id the environment carried from another store's run must not stop it.
    let made_in_run_step_id = match input.made_in_run_step_id {
        Some(step) if read::automation_run_step(tx.conn(), step)?.is_some() => Some(step),
        _ => None,
    };

    let task = Task {
        id,
        title: input.title,
        notes: input.notes,
        subtype: Subtype::Default,
        completed_at: None,
        status: TaskStatus::Todo,
        // The task's first status (`todo`) begins now, so its status clock starts here.
        status_changed_at: Some(now),
        // A creation begins here and is finished by `finish_creating`, and this is the default rather
        // than a flag (`AMB-D-554`): a guard the caller has to remember to ask for is broken on the run
        // where they forget, and what it guards — nobody picking work up before its premises are
        // declared — is exactly what a forgotten flag would let through.
        draft: true,
        created_by_kind: input.created_by_kind,
        assignee_kind: None,
        assigned_at: None,
        start: input.start,
        due: input.due,
        priority: input.priority,
        project_id,
        order_key,
        at_binding_id: input.at_binding_id,
        role_id: input.role_id,
        made_in_run_step_id,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::task(&task))?;
    // The session it was filed from, in the same transaction as the task itself (`AMB-D-897`): the row
    // exists to answer "which session made this", and one written afterwards would be missing from
    // exactly the tasks whose creating process did not get that far.
    if let Some(made_in) = input.made_in {
        emit_create(
            tx,
            record::task_made_in(&crate::model::TaskMadeIn {
                id: read::next_id(tx.conn(), "task_made_in")?,
                task_id: task.id,
                pane: made_in.pane,
                pane_name: made_in.pane_name,
                pane_resume: made_in.pane_resume,
                created_at: now,
                updated_at: now,
            }),
        )?;
    }
    // The timeline's `task.created` is the moment the task is filed, while it is still being written —
    // unlike the plugins' event, which waits for `finish_creating` (`AMB-D-557`): a person reading the
    // timeline can see the task on the board from here on. `add` takes no actor, so the creator stands in.
    record_line(tx, &task, task.created_by_kind, activity_log::event::task_created(&task.title))?;
    Ok(task)
}

/// **The time-axis value a new task gets without anyone naming it** (`AMB-D-147`), as (axis, value): the
/// period of `project_id`'s time axis that contains `today`, or `None` when there is none — no time axis,
/// no window containing today, a time axis narrowed off tasks (`AMB-D-789`) — or when its axis is one of
/// `named_axes`, since what the caller names wins over the default.
///
/// Every way a task is filed asks this one place — `task add` ([`crate::Store::add_task_with_dimensions`])
/// and the built-in that files a task (`automation_builtin_make`), which asks it before it checks the
/// axes the project requires, so a required time axis is filled rather than refused.
pub(crate) fn time_axis_default(
    conn: &rusqlite::Connection,
    project_id: i64,
    today: NaiveDate,
    named_axes: &[i64],
) -> Result<Option<(i64, i64)>> {
    let Some(value_id) = read::current_time_axis_value(conn, project_id, today)? else { return Ok(None) };
    let Some(axis_id) = read::dimension_id_of_value(conn, value_id)? else { return Ok(None) };
    let Some(axis) = read::dimension(conn, axis_id)? else { return Ok(None) };
    Ok((axis.applies_to.on_task() && !named_axes.contains(&axis_id)).then_some((axis_id, value_id)))
}

/// Finish creating a task — the second stage of the creation [`add`] began (`AMB-D-554`). It clears the
/// fourth premise and touches nothing else: the status, the assignee, and every edge drawn while the task
/// was being put together all stay as they are. What changes is that the task stops being held out of the
/// mailbox and out of a reservation.
///
/// **One direction.** The premise exists so that nobody picks work up before the person filing it has
/// finished writing it; once they have, there is nothing left for it to hold, so there is no route back.
/// A task filed by mistake ends the way any other does — `reject` for work decided against, `delete` for a
/// row that should not exist.
///
/// Finishing a creation that is already finished hands the task straight back rather than refusing: there
/// is no state to protect and nothing the caller would do differently on being told. The surfaces
/// short-circuit it into a reported no-op, which is where "already finished" is worth saying.
///
/// **It is where a required classification is read** (`AMB-D-734`). An axis its project marked required
/// and this task carries no value on holds the creation here, named so the caller knows what to fill in.
/// This is the flag's only bite: `ready` says nothing about it, so raising one does not move a task that
/// is already through this door, and no other operation asks again.
///
/// This is also where `task.created` reaches the plugins (`AMB-D-557`): for a subscriber, the moment a
/// task is born is the moment it can be acted on. `actor` is whoever ended the creation.
///
/// **It writes nothing, and that is load-bearing.** Composing the row anyway would leave `updated_at` as
/// the one column that moved — the clock always having moved — and a task whose only change is that it was
/// touched is a change the whole store then carries: a change-feed row, a project version, and the signal
/// that says the project moved (`AMB-D-582`). A reader outside the store re-reads its window over a call
/// that ended nothing.
pub fn finish_creating(tx: &WriteTx<'_>, id: i64, actor: ActorKind) -> Result<Task> {
    let before = live_before(tx, id)?;
    if !before.draft {
        return Ok(before);
    }
    let empty = unmet_required_axes(tx, &before)?;
    if !empty.is_empty() {
        return Err(Error::Invalid(
            Msg::new(format!(
                "this task carries no value on {}, which this project requires",
                empty.join(", ")
            ))
            .coded(ErrorCode::InvalidTaskRequiredDimension)
            .with("names", empty.join(", ")),
        ));
    }
    let after = Task { draft: false, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::task(&before), record::task(&after))?;
    event::emit_task_created(tx, &after, actor)?;
    Ok(after)
}

/// The names of the project's required axes this task carries no value on, in display order
/// (`AMB-D-734`). Only the axes that classify tasks are asked: an axis narrowed to decisions means
/// nothing here, and holding a creation on one would demand a value no task can carry (`AMB-D-789`).
/// Empty is the pass. Read inside the caller's transaction, so a flag raised while this
/// creation was being finished is either seen here or lands after the commit — never half-seen.
///
/// One query for the axes and one per axis for the assignment: a project's axes are a handful, and the
/// list is already narrowed to the required ones, so this walks what the premise is actually about
/// rather than the task's whole classification.
fn unmet_required_axes(tx: &WriteTx<'_>, task: &Task) -> Result<Vec<String>> {
    // Axes belong to a project, so a task in none is asked for nothing — there is no raiser to have
    // required anything of it.
    let Some(project_id) = task.project_id else {
        return Ok(Vec::new());
    };
    let mut empty = Vec::new();
    for (axis_id, name) in
        read::required_dimensions(tx.conn(), project_id, crate::model::ClassifiedSide::Task)?
    {
        if read::assignment_ids_on_axis(tx.conn(), task.id, axis_id)?.is_empty() {
            empty.push(name);
        }
    }
    Ok(empty)
}

#[derive(Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub due: Option<Schedule>,
    pub start: Option<Schedule>,
    pub priority: Option<Priority>,
    pub clear_due: bool,
    pub clear_priority: bool,
    pub clear_start: bool,
    /// The bound folder to work this task in, already resolved to a binding id (`AMB-D-648`).
    pub at_binding_id: Option<i64>,
    pub clear_at: bool,
    /// The role to work this task under, by its id — one of its own project's.
    pub role_id: Option<i64>,
    /// Take the role off, so the task has none.
    pub clear_role: bool,
}

/// A task's role has to be one an automation of the task's own project defines. A task in no project
/// has no automation to take a role from, so it can name none.
fn checked_role(tx: &WriteTx<'_>, project_id: Option<i64>, role_id: Option<i64>) -> Result<()> {
    let Some(role_id) = role_id else { return Ok(()) };
    let role = read::automation_role(tx.conn(), role_id)?
        .ok_or_else(|| Error::not_found(format!("role '{role_id}' not found")))?;
    let owner = read::automation(tx.conn(), role.automation_id)?.map(|a| a.project_id);
    if project_id.is_none() {
        return Err(Error::invalid(
            "this task is in no project, so there is no automation for it to take a role from",
        ));
    }
    if owner != project_id {
        return Err(Error::invalid(format!(
            "role '{}' is defined in an automation of another project — a task takes a role from its own \
             project's automations",
            role.name
        )));
    }
    Ok(())
}

/// Read a task's `before` snapshot **from this transaction**. not_found if it does not exist (every mutation
/// targets a live row and nothing else).
fn live_before(tx: &WriteTx<'_>, id: i64) -> Result<Task> {
    read::task(tx.conn(), id)?.ok_or_else(|| NOUN.not_found(id.to_string()))
}

/// Queue one activity line about `task` ([`crate::activity_log`]), for the store's write door to append
/// once this transaction commits. Queued here, at the write point, rather than by the surface that called
/// it, so the line is there whoever wrote — the CLI, the GUI, or an automation run's own steps. The line
/// carries the project the task is in once this write has landed.
fn record_line(
    tx: &WriteTx<'_>,
    task: &Task,
    actor: Option<ActorKind>,
    event: serde_json::Value,
) -> Result<()> {
    tx.record_activity(activity_log::Entry {
        id: tx.mint_activity_id()?,
        at: task.updated_at,
        actor,
        project: task.project_id,
        task: Some(task.id),
        decision: None,
        event,
    });
    Ok(())
}

/// **Leave the line saying an automation's trigger named `name` filed `task`**
/// ([`activity_log::event::task_filed_by_trigger`]) — written by the built-in that files the task a
/// trigger handed it, beside the `task.created` [`add`] wrote, and nowhere else. No actor: nobody
/// pressed anything.
pub(crate) fn record_filed_by_trigger(tx: &WriteTx<'_>, task: &Task, name: &str) -> Result<()> {
    record_line(tx, task, None, activity_log::event::task_filed_by_trigger(name))
}

pub fn update(tx: &WriteTx<'_>, id: i64, patch: TaskPatch) -> Result<Task> {
    let before = live_before(tx, id)?;
    let mut t = before.clone();
    if let Some(title) = patch.title {
        if title.trim().is_empty() {
            return Err(Error::invalid("a task title cannot be empty"));
        }
        t.title = title;
    }
    if let Some(notes) = patch.notes {
        t.notes = notes;
    }
    if patch.clear_due {
        t.due = None;
    } else if let Some(d) = patch.due {
        t.due = Some(d);
    }
    if patch.clear_start {
        t.start = None;
    } else if let Some(d) = patch.start {
        t.start = Some(d);
    }
    if patch.clear_priority {
        t.priority = None;
    } else if let Some(p) = patch.priority {
        t.priority = Some(p);
    }
    if patch.clear_at {
        t.at_binding_id = None;
    } else if let Some(binding_id) = patch.at_binding_id {
        t.at_binding_id = Some(binding_id);
    }
    if patch.clear_role {
        t.role_id = None;
    } else if let Some(role_id) = patch.role_id {
        checked_role(tx, t.project_id, Some(role_id))?;
        t.role_id = Some(role_id);
    }
    t.updated_at = Timestamp::now();
    emit_update(tx, record::task(&before), record::task(&t))?;
    Ok(t)
}

/// Assign an owner, or take one away. In a single local store the assignee is a facet and nothing more:
/// `Some(Human)` means it is for the human, `Some(Ai)` means it is for "that person's AI" (me-ai), and
/// `None` means unassigned.
///
/// `assigned_at` is written with it: now when the assignee changes, nothing when it is taken away, and left
/// where it was when the same facet is assigned again.
///
/// `actor` is who performed the assignment, stamped onto the `task.assigned` event; the assignee that
/// lands is `kind`, a separate thing.
pub fn set_assignee(
    tx: &WriteTx<'_>,
    id: i64,
    kind: Option<ActorKind>,
    actor: ActorKind,
) -> Result<Task> {
    let before = live_before(tx, id)?;
    let now = Timestamp::now();
    let assigned_at = if kind == before.assignee_kind { before.assigned_at } else { kind.map(|_| now) };
    let after = Task { assignee_kind: kind, assigned_at, updated_at: now, ..before.clone() };
    emit_update(tx, record::task(&before), record::task(&after))?;
    event::emit_task_assigned(tx, &after, before.assignee_kind, actor)?;
    // Unlike the plugins' event, the timeline narrates the unassignment too; the same facet again is no line.
    if kind != before.assignee_kind {
        let to_kind = kind.map(|k| k.as_str());
        record_line(tx, &after, Some(actor), activity_log::event::task_assigned(to_kind))?;
    }
    Ok(after)
}

/// Done / reopen — sugar over [`set_status`], and like it, the status event it fires carries `actor`.
pub fn set_completed(tx: &WriteTx<'_>, id: i64, completed: bool, actor: ActorKind) -> Result<Task> {
    set_status(tx, id, if completed { TaskStatus::Done } else { TaskStatus::Todo }, actor)
}

/// How an error body names its subject (the conversational reference `#12`). Read from the source of truth,
/// like everything else a guard judges on — if it cannot be read, quote the argument as given.
fn subject(tx: &WriteTx<'_>, id: i64) -> String {
    read::task(tx.conn(), id)
        .ok()
        .flatten()
        .as_ref()
        .map(crate::view::display_ref)
        .unwrap_or_else(|| format!("'{id}'"))
}

/// Build the body of a `not_ready` error: one refusal, over a list of reasons whose length is only known
/// here. For a premise that has been overruled, the advice keys off **whether a successor exists**, not off
/// status: currency lives in a derived projection, so only the successor lets us say "relink it" about a
/// decision that is still `accepted` yet no longer current.
///
/// Each reason is built twice over, and both are the same act: an English sentence, which is what the CLI
/// prints and what any surface holding no dictionary falls back to, and a code plus the values behind it, so
/// the GUI can write that reason in the reader's language (`AMB-D-413`). The reasons ride as parts of the
/// message rather than being folded into one string here — joining them is punctuation, and punctuation
/// belongs to the language doing the reading.
fn not_ready(subject: &str, blockers: &[ReserveBlocker]) -> Error {
    let mut reasons = Vec::new();
    for b in blockers {
        match b {
            ReserveBlocker::OpenBlocker { label } => {
                reasons.push(
                    Msg::new(format!("blocker {label} is not done"))
                        .coded(ErrorCode::NotReadyOpenBlocker)
                        .with("ref", label),
                );
            }
            ReserveBlocker::UnsettledPremise { label, superseded_by: Some(succ), .. } => {
                reasons.push(
                    Msg::new(format!("premise {label} was superseded by {succ} — relink it"))
                        .coded(ErrorCode::NotReadyPremiseSuperseded)
                        .with("ref", label)
                        .with("successor", succ),
                );
            }
            ReserveBlocker::UnsettledPremise { label, status, superseded_by: None } => match status {
                DecisionStatus::Rejected => {
                    reasons.push(
                        Msg::new(format!("premise {label} was rejected — the task needs rethinking"))
                            .coded(ErrorCode::NotReadyPremiseRejected)
                            .with("ref", label),
                    );
                }
                // "It was superseded" is caught by the arm above (successor present) — currency is a
                // derived projection and never surfaces in status, so a premise that is no longer
                // current with no successor cannot reach here. `decided` can, and by one route only: a
                // decision whose writing is not finished (`AMB-D-918`), which `unsettled_premise`
                // holds back whatever its status says. A settled premise that nothing supersedes and
                // nobody is still writing goes through without reaching here.
                DecisionStatus::Decided => {
                    reasons.push(
                        Msg::new(format!("premise {label} is not settled — wait for it to be written to the end, or unlink it"))
                            .coded(ErrorCode::NotReadyPremiseUnsettled)
                            .with("ref", label),
                    );
                }
            },
            // There is no force. Starting early means the declared day is wrong, so the way through is
            // to correct the declaration — which is what the advice names, rather than a flag that would
            // let the declaration rot into decoration. The English names the command that corrects it;
            // the template the GUI writes from names the field on screen instead, because a person in
            // front of a window has no command line in front of them.
            // A start at an instant is said in the reader's own zone, to the minute (`AMB-D-1082`).
            ReserveBlocker::NotStartedYet { start } => {
                let start = match start {
                    Schedule::Day(day) => crate::time::date_to_string(*day),
                    Schedule::At(at) => at.0.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
                };
                reasons.push(
                    Msg::new(format!(
                        "it is not due to start until {start} — run `task update {subject} --start today` if that is wrong"
                    ))
                    .coded(ErrorCode::NotReadyNotStarted)
                    .with("start", start),
                );
            }
            // The one reason the reserver can clear where they stand, so the sentence is the next thing
            // to do rather than something to go and wait for. It asks for nobody's ruling (`AMB-D-558`):
            // the task is not finished being written, and finishing it is the whole of what is left.
            // No value rides with it — the refusal above already names the task, and the reason itself
            // has nothing further to point at.
            ReserveBlocker::StillDraft => {
                reasons.push(
                    Msg::new("it is still being created — finish creating it first")
                        .coded(ErrorCode::NotReadyDraft),
                );
            }
            // A value a person closes, not one the reserver can move past: the axis says its values are
            // stages (`AMB-D-990`), and what comes before this task's own has not been called finished.
            // Both names ride along, so a screen can say which value to go and close.
            ReserveBlocker::WaitingOnValue { axis, value } => {
                reasons.push(
                    Msg::new(format!("{value} ({axis}), ordered before it, is not closed yet"))
                        .coded(ErrorCode::NotReadyWaitingOnValue)
                        .with("axis", axis)
                        .with("value", value),
                );
            }
        }
    }
    let sentence = format!(
        "cannot reserve task {subject}: {}",
        reasons.iter().map(Msg::en).collect::<Vec<_>>().join("; ")
    );
    let msg = reasons.into_iter().fold(
        Msg::new(sentence).coded(ErrorCode::NotReady).with("ref", subject),
        Msg::part,
    );
    Error::NotReady(msg)
}

/// Set the status. `status` is the single source of truth for completion, and whether a task is done is
/// derived from `status == Done` ([`Task::completed`]). `completed_at` carries a value only while done, and
/// is `None` otherwise. Reserving (`→ in_progress`) is a **compare-and-swap**: it succeeds only if the task
/// is currently `todo` (i.e. a conditional update with `WHERE status='todo'`). Reserving from anything else
/// — already `in_progress` (a second session starting the same task), or `blocked`/`done` — is rejected with
/// [`Error::AlreadyReserved`]. The only thing it judges on is whether the source state is `todo`; who the
/// reserver is never enters into it. A reservation always goes via `todo` (from `blocked`/`done` you return
/// to `todo` first). The other transitions (`→ todo` / `→ blocked` / `→ done`) are unconditional once the
/// task is written, and idempotent re-setting is the caller's business. **A task whose creation is still
/// open has no transition at all**: `→ done` / `→ blocked` / `→ rejected` are refused with
/// [`Error::Invalid`] ([`ErrorCode::InvalidTaskStatusDraft`]), `→ in_progress` is refused by the `ready`
/// guard below, and `→ todo` is where it already stands — so a draft stays `todo` until someone finishes
/// creating it, and the way to be rid of one written in error is [`delete`] (`AMB-D-846`).
///
/// A reservation **also demands `ready`**: a task with an
/// unfinished blocker left on it, or with a decision linked as a premise that is not settled, is rejected
/// with [`Error::NotReady`]. That is evaluated after the CAS, so "another session holds it" and "its premises
/// are unmet" arrive as different errors. There is no `--force`, and no actor is exempt (the coherence of a
/// declaration does not depend on who declares it). The check fires **on the transition only** — a dependency
/// added to an already `in_progress` task does not strip its status. **Both reads come from the source of
/// truth**: [`read::task_status`] and [`read::reserve_blockers`] are read **inside the same transaction** as
/// the UPDATE, so no other writer can slip between them — a reservation another process holds, or a blocker
/// it has finished, is already visible to this judgement.
///
/// `actor` is the process facet, stamped onto the `task.status_changed` / `task.done` / `task.rejected`
/// event a real transition fires; a re-set that did not move the status fires nothing.
pub fn set_status(tx: &WriteTx<'_>, id: i64, status: TaskStatus, actor: ActorKind) -> Result<Task> {
    let now = Timestamp::now();
    // The CAS guard for the reserve transition: nothing but `todo` may move to `in_progress`.
    let current =
        read::task_status(tx.conn(), id)?.ok_or_else(|| NOUN.not_found(id.to_string()))?;
    if status == TaskStatus::InProgress && current != TaskStatus::Todo {
        let (cur, subject) = (current.as_str(), subject(tx, id));
        return Err(Error::AlreadyReserved(
            Msg::new(
                format!("cannot reserve task {subject}: it is '{cur}', not 'todo' (reserve is todo → in_progress; another session may hold it)"),
            )
            // The status is not sent: naming it would put an English token ('in_progress') inside the
            // reader's sentence, and what the sentence has to say is that it is not `todo`.
            .coded(ErrorCode::AlreadyReserved)
            .with("ref", subject),
        ));
    }
    // A creation that is still open pins the status where it stands (`AMB-D-846`). None of the three
    // closing or stalling transitions says anything true about a half-written task: `done` claims work
    // finished, `blocked` an outside stall, and `rejected` a judgement on work that was written. A draft
    // written in error is a mistake in the writing, not a decision to be recorded, so the way out of it is
    // `delete`. `not_ready` is not reused for this: its sentence opens with "cannot reserve", which is not
    // what is being refused here.
    if matches!(status, TaskStatus::Done | TaskStatus::Blocked | TaskStatus::Rejected)
        && read::task_draft(tx.conn(), id)?
    {
        let subject = subject(tx, id);
        return Err(Error::Invalid(
            Msg::new(format!(
                "cannot change the status of task {subject}: it is still being created — finish creating it, or delete it"
            ))
            .coded(ErrorCode::InvalidTaskStatusDraft)
            .with("ref", subject),
        ));
    }
    // A reservation only goes through once the declared premises hold: no open blocker, and every decision
    // linked as a premise settled.
    if status == TaskStatus::InProgress {
        let blockers = read::reserve_blockers(tx.conn(), id, crate::time::today(), Timestamp::now())?;
        if !blockers.is_empty() {
            return Err(not_ready(&subject(tx, id), &blockers));
        }
    }
    let before = live_before(tx, id)?;
    // Stamp the status clock **only on a real transition** — an idempotent re-set to the same status must
    // not move it, or the reservation instant it holds while `in_progress` would drift on every no-op write
    // (`AMB-D-366`). `updated_at` still moves unconditionally; that is exactly the difference the two carry.
    let status_changed_at =
        if status == before.status { before.status_changed_at } else { Some(now) };
    let after = Task {
        status,
        completed_at: (status == TaskStatus::Done).then_some(now),
        status_changed_at,
        updated_at: now,
        ..before.clone()
    };
    emit_update(tx, record::task(&before), record::task(&after))?;
    event::emit_task_status(tx, &after, before.status, actor)?;
    if status != before.status {
        let line = activity_log::event::task_status_changed(before.status.as_str(), status.as_str());
        record_line(tx, &after, Some(actor), line)?;
    }
    Ok(after)
}

/// Hard-delete a task. Placement (project / order_key) lives on the task's own columns, so it goes with the row.
///
/// The events go out **before** the rows do (`AMB-D-405`): each is stamped with the project the task was
/// in, which only a task that is still there can say.
pub fn delete(tx: &WriteTx<'_>, id: i64, actor: ActorKind) -> Result<Vec<String>> {
    let before = live_before(tx, id)?;
    event::emit_task_subtree_deleted(tx, before.id, actor, &Timestamp::now().to_rfc3339_z())?;
    delete_subtree(tx, before.id)
}

/// Hard-delete one task and its children (the id must already be known to exist). This is the body of
/// [`delete`], and [`crate::ops::project::delete`] uses it to remove a project's tasks, so deleting a project
/// runs the same sweep. Every child is deleted **by this op**, child-first: the comments, the dependency
/// edges at either end, the commit anchors, the dimension assignments and the decision links, and only then
/// the task row. Each of those rows stands for something a person can point at, so its deletion has to pass
/// through code that can tell what went (`AMB-D-403`) rather than happen inside the database. The
/// polymorphic children come first of all — the task's own attachments, plus the attachments hanging off
/// each comment, swept before that comment goes, because once the parent row is gone nobody can find them
/// any more. Returns the blob hashes this subtree let go of — the candidates for reclamation after commit.
pub(in crate::ops) fn delete_subtree(tx: &WriteTx<'_>, id: i64) -> Result<Vec<String>> {
    let mut orphaned = Vec::new();
    for comment_id in read::task_comment_ids(tx.conn(), id)? {
        orphaned.extend(crate::ops::sweep_polymorphic(tx, AttachmentTarget::TaskComment, comment_id)?);
        tx.delete_record("task_comment", comment_id)?;
    }
    for edge_id in read::task_dependency_ids(tx.conn(), id)? {
        tx.delete_record("task_dependency", edge_id)?;
    }
    for commit_id in read::task_commit_ids(tx.conn(), id)? {
        tx.delete_record("task_commit", commit_id)?;
    }
    if let Some(made_in_id) = read::task_made_in_id(tx.conn(), id)? {
        tx.delete_record("task_made_in", made_in_id)?;
    }
    for assignment_id in read::assignment_ids_of_task(tx.conn(), id)? {
        tx.delete_record("task_dimension_value", assignment_id)?;
    }
    for link_id in read::decision_task_link_ids_of_task(tx.conn(), id)? {
        tx.delete_record("decision_task_link", link_id)?;
    }
    orphaned.extend(crate::ops::sweep_polymorphic(tx, AttachmentTarget::Task, id)?);
    tx.delete_record("task", id)?;
    Ok(orphaned)
}

/// Rehome (change project) and reorder. **Read-then-write** (scan the siblings' `order_key`s, then write the
/// new key). All three reads — liveness, current project, siblings — happen in the same transaction as the
/// write. Placement is by project only, and is held on the task itself.
///
/// A change of project fires `task.moved`, stamped with `actor`; a reorder within the project fires nothing.
pub fn move_to(
    tx: &WriteTx<'_>,
    id: i64,
    target_project: Option<i64>,
    pos: Position,
    actor: ActorKind,
) -> Result<Task> {
    let before = live_before(tx, id)?;

    let proj = target_project
        .or(before.project_id)
        .ok_or_else(|| Error::invalid("a target project is required (specify --project)"))?;

    // An edge that was legal within one project becomes a crossing as soon as one of its ends moves. A guard
    // at creation time alone cannot hold the invariant, so re-check the edges against the destination. If one
    // of them would cross, detaching it before the move is the caller's call — cutting it silently would make
    // dependencies, decision links and classifications disappear without a sound.
    if read::edge_peer_projects(tx.conn(), id)?
        .into_iter()
        .any(|peer| crate::ops::crosses_projects(Some(proj), peer))
    {
        return Err(Error::invalid(
            "moving this task there would leave an edge crossing projects — detach its dependencies / decision links / dimension values first",
        ));
    }

    // A role is defined in an automation of the task's project, so in another project it would name a
    // role that is not that project's. Taking it off is the caller's call, as cutting an edge is.
    if before.role_id.is_some() && before.project_id != Some(proj) {
        return Err(Error::invalid(
            "this task has a role defined in its own project's automation — take its role off before moving \
             it to another project",
        ));
    }

    let sibs = read::placement_siblings(tx.conn(), proj, Some(id))?;
    let key = place(&sibs, &pos)?;

    let after = Task {
        project_id: Some(proj),
        order_key: Some(key),
        updated_at: Timestamp::now(),
        ..before.clone()
    };
    emit_update(tx, record::task(&before), record::task(&after))?;
    event::emit_task_moved(tx, &after, before.project_id, actor)?;
    if after.project_id != before.project_id {
        let line = activity_log::event::task_moved(Some(&proj.to_string()));
        record_line(tx, &after, Some(actor), line)?;
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_support::{mk_project, mk_task, mk_task_in, with_tx};
    use crate::store_engine::WriteTx;

    // --- Reserving (todo → in_progress): the compare-and-swap ---

    /// Prepare one inbox task to reserve, and hand it to `f`.
    fn with_task(f: impl FnOnce(&WriteTx<'_>, i64)) {
        with_tx(|tx| {
            let tid = mk_task(tx, "claim me");
            f(tx, tid);
        });
    }

    /// A task left at the first stage of its creation — what `mk_task_in` would have finished for you.
    /// The premise this file's required-classification tests are about is only readable while it stands.
    fn draft_in(tx: &WriteTx<'_>, title: &str, project_id: Option<i64>) -> i64 {
        add(
            tx,
            NewTask {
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
        .id
    }

    /// The current status, read from the source of truth.
    fn status_of(tx: &WriteTx<'_>, id: i64) -> TaskStatus {
        read::task_status(tx.conn(), id).unwrap().expect("the task is live")
    }

    /// Move a task between the two stages of its creation. Finishing one is production's own
    /// [`finish_creating`]; putting one back is a move no surface offers — the premise runs one way
    /// (`AMB-D-554`) — so a test that needs the far side of a transition writes the column itself, through
    /// the same mapping every other write goes through.
    fn set_draft(tx: &WriteTx<'_>, id: i64, draft: bool) {
        if !draft {
            finish_creating(tx, id, crate::model::ActorKind::Ai).unwrap();
            return;
        }
        let before = live_before(tx, id).unwrap();
        let after = Task { draft, updated_at: Timestamp::now(), ..before.clone() };
        emit_update(tx, record::task(&before), record::task(&after)).unwrap();
    }

    #[test]
    fn a_creation_lands_unfinished_and_finishing_it_is_the_second_stage() {
        // The default, which is the whole of the guard (`AMB-D-554`): what `add` returns is a task still
        // being created, so no run has to remember to ask for it. Finishing it is the other stage, and it
        // moves that one premise and nothing else.
        with_tx(|tx| {
            let pid = mk_project(tx, "PJ");
            let t = add(
                tx,
                NewTask {
                    title: "組み立て中".to_string(),
                    project_id: Some(pid),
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
            .unwrap();
            assert!(t.draft, "a creation begins unfinished");
            assert_eq!(t.status, TaskStatus::Todo, "which is not a status — the task is todo like any other");

            let finished = finish_creating(tx, t.id, crate::model::ActorKind::Ai).unwrap();
            assert!(!finished.draft, "finishing the creation clears the premise");
            assert_eq!(finished.status, TaskStatus::Todo, "and moves nothing else");
            assert_eq!(finished.title, t.title);

            // Asked again it does not refuse: there is no state to protect, and saying so is the surface's
            // job rather than this one's.
            assert!(!finish_creating(tx, t.id, crate::model::ActorKind::Ai).unwrap().draft);
        });
    }

    /// The one point the required-classification flag bites (`AMB-D-734`): a creation cannot be finished
    /// while an axis the project requires is still blank, and the refusal names the axes to fill in.
    #[test]
    fn a_required_axis_holds_the_creation_until_it_is_answered() {
        with_tx(|tx| {
            let pid = mk_project(tx, "PJ");
            let tid = draft_in(tx, "分類のないタスク", Some(pid));
            let axis = crate::ops::dimension::add(
                tx,
                pid,
                crate::ops::dimension::NewDimension {
                    name: "プロダクト".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let value = crate::ops::dimension::value_add(tx, axis.id, "Amenbo本体", None).unwrap();

            // While the axis demands nothing, the creation finishes with the axis blank.
            let other = draft_in(tx, "先に締めたタスク", Some(pid));
            assert!(!finish_creating(tx, other, crate::model::ActorKind::Ai).unwrap().draft);

            crate::ops::dimension::update(tx, axis.id, None, None, None, None, None, None, Some(true), None, None, None)
                .unwrap();

            // Raising it does not reopen the creation that already finished — the premise is read at the
            // door and nowhere else.
            assert!(!finish_creating(tx, other, crate::model::ActorKind::Ai).unwrap().draft);

            // The one still open is held, and told which axis is empty.
            let err = finish_creating(tx, tid, crate::model::ActorKind::Ai).unwrap_err();
            assert!(
                err.message_en().contains("プロダクト"),
                "the refusal names the axis to fill in: {}",
                err.message_en()
            );
            assert!(live_before(tx, tid).unwrap().draft, "and the creation is still open");

            // Answer the axis and the same call goes through.
            crate::ops::dimension::set(tx, tid, value.id).unwrap();
            assert!(!finish_creating(tx, tid, crate::model::ActorKind::Ai).unwrap().draft);
        });
    }

    /// A task in no project answers to no axis: axes belong to a project, so there is no raiser to have
    /// required anything of it.
    #[test]
    fn a_task_in_no_project_is_asked_for_no_classification() {
        with_tx(|tx| {
            let pid = mk_project(tx, "PJ");
            let axis = crate::ops::dimension::add(
                tx,
                pid,
                crate::ops::dimension::NewDimension {
                    name: "プロダクト".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            crate::ops::dimension::value_add(tx, axis.id, "Amenbo本体", None).unwrap();
            crate::ops::dimension::update(tx, axis.id, None, None, None, None, None, None, Some(true), None, None, None)
                .unwrap();

            let loose = draft_in(tx, "どのプロジェクトにも属さない", None);
            assert!(!finish_creating(tx, loose, crate::model::ActorKind::Ai).unwrap().draft);
        });
    }

    #[test]
    fn reserving_a_todo_succeeds() {
        with_task(|tx, tid| {
            let t = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            assert_eq!(t.status, TaskStatus::InProgress);
        });
    }

    #[test]
    fn double_reserve_is_rejected_as_already_reserved() {
        // Two reservations in a row on the same todo: the first goes through, the second is rejected as
        // AlreadyReserved (this is what stops two sessions starting the same task).
        with_task(|tx, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "already_reserved");
            // The state stays in_progress — a rejection never regresses it.
            assert_eq!(status_of(tx, tid), TaskStatus::InProgress);
        });
    }

    #[test]
    fn releasing_to_todo_then_reserving_again_succeeds() {
        // Letting go back to `todo`, then reserving again, goes through.
        with_task(|tx, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap();
            let t = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            assert_eq!(t.status, TaskStatus::InProgress);
        });
    }

    #[test]
    fn reserving_from_blocked_or_done_is_rejected() {
        // A reservation always goes via `todo`. Reserving straight from `blocked`/`done` is rejected.
        for from in [TaskStatus::Blocked, TaskStatus::Done] {
            with_task(|tx, tid| {
                set_status(tx, tid, from, crate::model::ActorKind::Ai).unwrap();
                let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
                assert_eq!(err.code(), "already_reserved", "reserve from {from:?} must be rejected");
                assert_eq!(status_of(tx, tid), from, "status unchanged on rejection");
            });
        }
    }

    #[test]
    fn non_reserve_transitions_are_unconditional() {
        // The other transitions (→ blocked / → done / → todo) are untouched by the CAS and never regress.
        with_task(|tx, tid| {
            assert_eq!(set_status(tx, tid, TaskStatus::Blocked, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Blocked);
            assert_eq!(set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Done);
            assert!(set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().completed_at.is_some());
            assert_eq!(set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Todo);
            // done → todo drops completed_at.
            assert!(read::task(tx.conn(), tid).unwrap().unwrap().completed_at.is_none());
        });
    }

    #[test]
    fn status_changed_at_stamps_transitions_only() {
        with_task(|tx, tid| {
            // Created `todo` — the status clock starts at creation.
            let born = read::task(tx.conn(), tid).unwrap().unwrap().status_changed_at;
            assert!(born.is_some(), "a fresh task carries its status_changed_at");

            // A real transition re-stamps it.
            let reserved = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status_changed_at;
            assert!(reserved.is_some(), "reserving stamps the status clock");

            // An idempotent re-set to the *same* status must not move it — the reservation instant is held
            // steady while in_progress (`AMB-D-366`). done → done exercises the no-op path (in_progress →
            // in_progress is refused by the CAS).
            let done = set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status_changed_at;
            let done_again = set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status_changed_at;
            assert_eq!(done, done_again, "re-setting the same status leaves status_changed_at unmoved");
        });
    }

    /// `assigned_at` moves as the assignee does and at no other time: the same facet again leaves it, and
    /// taking the assignee off empties it.
    #[test]
    fn assigned_at_follows_the_assignee() {
        use crate::model::ActorKind::{Ai, Human};
        const PLANTED: &str = "2020-01-01T00:00:00Z";
        with_task(|tx, tid| {
            let read_at =
                || read::task(tx.conn(), tid).unwrap().unwrap().assigned_at.map(|t| t.to_rfc3339_z());
            // An instant is second-resolution, so a write is told from no write by an old one planted first.
            let plant = || {
                let old = rusqlite::types::Value::Text(PLANTED.to_string());
                tx.set_field("task", tid, "assigned_at", old).unwrap();
            };
            assert_eq!(read_at(), None, "a fresh task has nobody on it");

            set_assignee(tx, tid, Some(Human), Ai).unwrap();
            assert!(read_at().is_some(), "assigning stamps it");

            plant();
            set_assignee(tx, tid, Some(Human), Ai).unwrap();
            assert_eq!(read_at().as_deref(), Some(PLANTED), "the same facet again leaves it");
            set_status(tx, tid, TaskStatus::Blocked, Ai).unwrap();
            assert_eq!(read_at().as_deref(), Some(PLANTED), "and so does any other write");

            set_assignee(tx, tid, Some(Ai), Human).unwrap();
            assert!(read_at().is_some_and(|at| at.as_str() > PLANTED), "another facet moves it");

            set_assignee(tx, tid, None, Human).unwrap();
            assert_eq!(read_at(), None, "nobody on it, nothing to date");
        });
    }

    // --- A reservation demands ready (not_ready, and there is no force) ---

    /// Prepare one project with one numbered task in it (`#1`), and hand them to `f`.
    fn with_numbered_task(f: impl FnOnce(&WriteTx<'_>, i64, i64)) {
        with_tx(|tx| {
            let pid = mk_project(tx, "PJ");
            let tid = mk_task_in(tx, "reserve me", Some(pid));
            f(tx, pid, tid);
        });
    }

    fn new_decision(tx: &WriteTx<'_>, project_id: i64, title: &str) -> i64 {
        crate::ops::decision::add(
            tx,
            crate::ops::decision::NewDecision {
                proposed_by: None,
                title: title.to_string(),
                body: String::new(),
                project_id,
                made_in: None,
            },
        )
        .unwrap()
        .id
    }

    /// A date moves between a day and an instant both ways, and the half it leaves is emptied — the
    /// schema refuses a row holding both (`AMB-D-1082`), so a write that filled the new half before
    /// emptying the old one would fail here.
    #[test]
    fn a_due_date_moves_between_a_day_and_an_instant() {
        with_numbered_task(|tx, _pid, tid| {
            let day = Schedule::Day("2026-10-24".parse().unwrap());
            let at = Schedule::At(Timestamp::parse_rfc3339("2026-10-24T08:00:00Z").unwrap());
            for want in [day, at, day] {
                update(tx, tid, TaskPatch { due: Some(want), ..TaskPatch::default() }).unwrap();
                assert_eq!(read::task(tx.conn(), tid).unwrap().unwrap().due, Some(want));
            }
            update(tx, tid, TaskPatch { clear_due: true, ..TaskPatch::default() }).unwrap();
            assert_eq!(read::task(tx.conn(), tid).unwrap().unwrap().due, None);
        });
    }

    #[test]
    fn reserving_a_task_with_an_open_blocker_is_rejected_as_not_ready() {
        with_numbered_task(|tx, pid, tid| {
            let blocker = mk_task_in(tx, "do me first", Some(pid));
            crate::ops::dependency::add(tx, tid, blocker, None).unwrap();

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("blocker AMB-T-2 is not done"), "{}", err.message_en());
            assert_eq!(status_of(tx, tid), TaskStatus::Todo, "rejected, and the status has not moved");

            // Once the blocker is done the premise holds, and the reservation goes through.
            set_status(tx, blocker, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap();
            assert_eq!(set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::InProgress);
        });
    }

    #[test]
    fn reserving_a_task_whose_premise_is_unsettled_names_the_reason() {
        // A decision that is not alive as a premise points at a different way out for each state (under one
        // code).
        with_numbered_task(|tx, pid, tid| {
            // still being written: wait for it to be written to the end, or unlink it.
            let drafted = new_decision(tx, pid, "まだ議論中");
            crate::ops::decision::link(tx, drafted, tid).unwrap();
            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("premise AMB-D-1 is not settled"), "{}", err.message_en());

            // written out: the premise is alive, so the reservation goes through.
            crate::ops::decision::finish_writing(tx, drafted, None, crate::model::ActorKind::Ai).unwrap();
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap();

            // superseded: tell them to relink to the successor.
            let successor = new_decision(tx, pid, "置き換える決定");
            crate::ops::decision::supersede(tx, successor, drafted).unwrap();
            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("premise AMB-D-1 was superseded by AMB-D-2"), "{}", err.message_en());

            // rejected: the task itself needs rethinking.
            crate::ops::decision::unlink(tx, drafted, tid).unwrap();
            let rejected = new_decision(tx, pid, "却下された案");
            crate::ops::decision::reject(tx, rejected, crate::model::ActorKind::Ai).unwrap();
            crate::ops::decision::link(tx, rejected, tid).unwrap();
            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert!(err.message_en().contains("premise AMB-D-3 was rejected"), "{}", err.message_en());

            // Unlink the premise and the task is startable at once — that is the way out.
            crate::ops::decision::unlink(tx, rejected, tid).unwrap();
            assert_eq!(set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::InProgress);
        });
    }

    /// The arm `AMB-D-918` adds to the premise: a decision whose writing is not finished holds the
    /// reserve, whatever its `status` says. Today `accept` lowers the flag as it settles the decision,
    /// so the only way to stand a decision up in that pair is to write it — which is what this does,
    /// and what `decision finish-writing` will reach through the front door.
    #[test]
    fn an_accepted_premise_still_being_written_holds_the_reserve() {
        with_numbered_task(|tx, pid, tid| {
            let premise = new_decision(tx, pid, "書きかけのまま採択された決定");
            crate::ops::decision::link(tx, premise, tid).unwrap();
            crate::ops::decision::finish_writing(tx, premise, None, crate::model::ActorKind::Ai).unwrap();

            let before = crate::store_engine::read::decision(tx.conn(), premise).unwrap().unwrap();
            let after = crate::model::Decision { draft: true, ..before.clone() };
            crate::ops::emit_update(
                tx,
                crate::store_engine::record::decision(&before),
                crate::store_engine::record::decision(&after),
            )
            .unwrap();

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("premise AMB-D-1 is not settled"), "{}", err.message_en());

            // Lower the flag again and the reservation goes through — nothing else about the premise
            // moved, so the flag is the whole of what refused it.
            crate::ops::emit_update(
                tx,
                crate::store_engine::record::decision(&after),
                crate::store_engine::record::decision(&before),
            )
            .unwrap();
            assert_eq!(set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::InProgress);
        });
    }

    /// Several reasons at once is the shape no template can be written for, so the refusal sends them
    /// apart: the English stays one line for the CLI, and each reason also travels as a part naming its
    /// own sentence, so the side holding a dictionary writes each one and joins them itself (`AMB-D-413`).
    #[test]
    fn a_refusal_with_several_reasons_sends_each_of_them_named() {
        with_numbered_task(|tx, pid, tid| {
            let blocker = mk_task_in(tx, "do me first", Some(pid));
            crate::ops::dependency::add(tx, tid, blocker, None).unwrap();
            let proposed = new_decision(tx, pid, "まだ議論中");
            crate::ops::decision::link(tx, proposed, tid).unwrap();

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert_eq!(
                err.fields().and_then(|f| f.iter().find(|(k, _)| *k == "ref").map(|(_, v)| v.to_string())),
                Some("AMB-T-1".to_string()),
                "the task refused is named on the refusal itself"
            );

            let codes: Vec<&str> = err.parts().iter().filter_map(|p| p.code()).map(ErrorCode::as_str).collect();
            assert_eq!(codes, vec!["not_ready_open_blocker", "not_ready_premise_unsettled"]);

            // Each reason carries what its own sentence is built from, so a template can be filled from it.
            let refs: Vec<String> = err
                .parts()
                .iter()
                .filter_map(|p| p.fields().iter().find(|(k, _)| *k == "ref").map(|(_, v)| v.to_string()))
                .collect();
            assert_eq!(refs, vec!["AMB-T-2".to_string(), "AMB-D-1".to_string()]);

            // And the one-line English the CLI prints still says both.
            let en = err.message_en();
            assert!(en.contains("blocker AMB-T-2 is not done"), "{en}");
            assert!(en.contains("premise AMB-D-1 is not settled"), "{en}");
        });
    }

    #[test]
    fn the_cas_is_evaluated_before_the_ready_guard() {
        // "Another session holds it" and "its premises are unmet" are different failures. When both hold, it
        // is the CAS that fires.
        with_numbered_task(|tx, pid, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            let blocker = mk_task_in(tx, "do me first", Some(pid));
            crate::ops::dependency::add(tx, tid, blocker, None).unwrap();

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "already_reserved", "re-reserving an in_progress task is what the CAS rejects");
        });
    }

    #[test]
    fn the_ready_guard_only_fires_on_the_reserve_transition() {
        // The check fires on the transition only. A dependency added to a task already under way does not
        // strip its reservation, and `→ todo` / `→ blocked` / `→ done` go through whatever the premises say
        // (the way to let a task go is never blocked).
        with_numbered_task(|tx, pid, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            let blocker = mk_task_in(tx, "do me first", Some(pid));
            crate::ops::dependency::add(tx, tid, blocker, None).unwrap();

            assert_eq!(status_of(tx, tid), TaskStatus::InProgress, "a dependency added after the fact does not strip the reservation");
            assert_eq!(set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Todo);
            assert_eq!(set_status(tx, tid, TaskStatus::Blocked, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Blocked);
            assert_eq!(set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Done);
        });
    }

    #[test]
    fn the_reserve_guard_and_the_ready_filter_share_one_predicate() {
        // Don't let the reserve guard and the mailbox filter drift into an asymmetry by running on different
        // predicates. Both sides ask the source-of-truth SQL — the mailbox through its `ready:yes` filter,
        // the reserve guard through `reserve_blockers`.
        with_numbered_task(|tx, pid, tid| {
            let blocker = mk_task_in(tx, "do me first", Some(pid));
            let premise = new_decision(tx, pid, "まだ議論中");
            let ready_in_mailbox = |tx: &WriteTx<'_>| {
                crate::query::list(
                    tx.conn(),
                    crate::reach::Reach::All,
                    crate::query::ListParams {
                        project_id: None,
                        filter_expr: Some("ready:yes".to_string()),
                        text: None,
                        sort: "created".to_string(),
                        limit: None,
                        offset: None,
                    },
                )
                .unwrap()
                .tasks
                .iter()
                .any(|t| t.id == tid)
            };
            let check = |tx: &WriteTx<'_>| {
                assert_eq!(
                    read::reserve_blockers(tx.conn(), tid, crate::time::today(), Timestamp::now()).unwrap().is_empty(),
                    ready_in_mailbox(tx),
                    "reserve_blockers が空 ⇔ mailbox の ready:yes に出る"
                );
            };
            check(tx);
            crate::ops::dependency::add(tx, tid, blocker, None).unwrap();
            check(tx);
            crate::ops::decision::link(tx, premise, tid).unwrap();
            check(tx);
            set_status(tx, blocker, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap();
            check(tx);
            crate::ops::decision::finish_writing(tx, premise, None, crate::model::ActorKind::Ai).unwrap();
            check(tx);
            // The third premise rides the same symmetry: a start day still ahead has to hide the task
            // from the mailbox and refuse the reserve, or the two would disagree about one task.
            let tomorrow = crate::time::today() + chrono::Duration::days(1);
            update(tx, tid, TaskPatch { start: Some(Schedule::Day(tomorrow)), ..TaskPatch::default() }).unwrap();
            check(tx);
            // A start at an instant is held to that instant on both sides (`AMB-D-1082`).
            for hours in [1, -1] {
                let at = Timestamp(Timestamp::now().0 + chrono::Duration::hours(hours));
                update(tx, tid, TaskPatch { start: Some(Schedule::At(at)), ..TaskPatch::default() }).unwrap();
                check(tx);
            }
            update(tx, tid, TaskPatch { clear_start: true, ..TaskPatch::default() }).unwrap();
            check(tx);
            // And the fourth: a creation still unfinished has to hide the task from the mailbox and
            // refuse the reserve, on the same predicate as the three before it.
            set_draft(tx, tid, true);
            check(tx);
            set_draft(tx, tid, false);
            check(tx);
            assert!(read::reserve_blockers(tx.conn(), tid, crate::time::today(), Timestamp::now()).unwrap().is_empty());
        });
    }

    #[test]
    fn reserving_a_task_still_being_created_is_rejected_as_not_ready() {
        // The premise is a guard, not a filter: naming the number directly must not get past what the
        // mailbox hides (`AMB-D-555`). What clears it is the one thing the reserver can do where they
        // stand — finish creating the task — and the refusal says so without asking anyone's ruling
        // (`AMB-D-558`).
        with_numbered_task(|tx, _pid, tid| {
            set_draft(tx, tid, true);

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("still being created"), "{}", err.message_en());
            assert_eq!(status_of(tx, tid), TaskStatus::Todo, "rejected, and the status has not moved");

            // Finishing the creation is the way through — the same move the message names.
            set_draft(tx, tid, false);
            assert_eq!(
                set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status,
                TaskStatus::InProgress
            );
        });
    }

    #[test]
    fn a_reopened_creation_keeps_the_reservation_and_leaves_only_the_way_back_to_todo() {
        // Half of this is the rule the other three premises share: a premise that reappears under a
        // running task does not strip the status it already holds. The other half is where the fourth
        // premise parts from them (`AMB-D-846`) — it does not merely hold the reserve back, it refuses to
        // close or stall the task at all, so the one transition left is the way back to `todo`.
        with_numbered_task(|tx, _pid, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            set_draft(tx, tid, true);

            assert_eq!(status_of(tx, tid), TaskStatus::InProgress, "a creation reopened after the fact does not strip the reservation");
            assert_eq!(set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Todo);
            for refused in [TaskStatus::Blocked, TaskStatus::Done, TaskStatus::Rejected] {
                let err = set_status(tx, tid, refused, crate::model::ActorKind::Ai).unwrap_err();
                assert_eq!(err.code(), "invalid_task_status_draft", "{refused:?}");
                assert!(err.message_en().contains("still being created"), "{}", err.message_en());
                assert_eq!(status_of(tx, tid), TaskStatus::Todo, "refused, and the status has not moved: {refused:?}");
            }
            // Finishing the creation is what opens them again — and a draft written in error leaves by
            // `delete`, never by a status.
            set_draft(tx, tid, false);
            assert_eq!(set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Done);
        });
    }

    #[test]
    fn a_task_still_being_created_is_listed_but_held_back_on_every_read() {
        // The fourth premise, and the half of it that is easy to get wrong: a draft is **not** hidden
        // (`AMB-D-555`) — it stays on every listing and carries the reason it cannot be picked up. So
        // three things have to hold at once: the task is still listed, every read that projects `ready`
        // says false, and the mailbox drops it.
        with_numbered_task(|tx, _pid, tid| {
            let card = |tx: &WriteTx<'_>| {
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(None))
                    .unwrap()
                    .tasks
                    .into_iter()
                    .find(|t| t.id == tid)
                    .expect("a task being created is listed like any other")
            };
            let detail = |tx: &WriteTx<'_>| crate::query::task_detail(tx.conn(), tid).unwrap();
            let in_mailbox = |tx: &WriteTx<'_>| {
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(Some("ready:yes")))
                    .unwrap()
                    .tasks
                    .iter()
                    .any(|t| t.id == tid)
            };

            for (draft, what) in [(true, "still being created"), (false, "creation finished")] {
                set_draft(tx, tid, draft);
                let (card, detail) = (card(tx), detail(tx));
                // The reason and the verdict are one derivation, as they are for the start day.
                assert_eq!(card.draft, draft, "card reason: {what}");
                assert_eq!(detail.draft, draft, "detail reason: {what}");
                assert_eq!(card.ready, !draft, "card ready: {what}");
                assert_eq!(detail.ready, !draft, "detail ready: {what}");
                assert_eq!(in_mailbox(tx), !draft, "ready:yes filter: {what}");
            }
        });
    }

    #[test]
    fn the_draft_filter_cuts_the_store_in_the_two_stages_a_creation_has() {
        // `draft:` is the doorway to the creations still open, which `ready:no` cannot open on its own —
        // it lumps four premises together. The two arms have to partition the store: every task is being
        // created or has been, and never both.
        with_numbered_task(|tx, pid, being_created| {
            let matches = |tx: &WriteTx<'_>, filter: &str| -> Vec<i64> {
                let mut ids =
                    crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(Some(filter)))
                        .unwrap()
                        .tasks
                        .iter()
                        .map(|t| t.id)
                        .collect::<Vec<_>>();
                ids.sort_unstable();
                ids
            };
            let finished = mk_task_in(tx, "created and done being created", Some(pid));
            set_draft(tx, being_created, true);

            assert_eq!(matches(tx, "draft:yes"), vec![being_created], "draft:yes = still being created");
            assert_eq!(matches(tx, "draft:no"), vec![finished], "draft:no = the creation is finished");

            let mut all = matches(tx, "draft:yes");
            all.extend(matches(tx, "draft:no"));
            all.sort_unstable();
            assert_eq!(all, matches(tx, ""), "the two arms partition the store");
        });
    }

    #[test]
    fn reserving_a_task_whose_start_day_has_not_come_is_rejected_as_not_ready() {
        // Naming the number directly must not get past what the mailbox hides — the asymmetry between
        // what is visible and what is writable is the whole thing this guard is here to keep closed.
        // There is no force: the way through is to correct the declaration, which is what the message says.
        with_numbered_task(|tx, _pid, tid| {
            let tomorrow = crate::time::today() + chrono::Duration::days(1);
            update(tx, tid, TaskPatch { start: Some(Schedule::Day(tomorrow)), ..TaskPatch::default() }).unwrap();

            let err = set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap_err();
            assert_eq!(err.code(), "not_ready");
            assert!(err.message_en().contains("not due to start until"), "{}", err.message_en());
            assert!(err.message_en().contains("--start today"), "the way through is named: {}", err.message_en());
            assert_eq!(status_of(tx, tid), TaskStatus::Todo, "rejected, and the status has not moved");

            // Correcting the declaration is the way through — the same move the message names.
            update(tx, tid, TaskPatch { start: Some(Schedule::Day(crate::time::today())), ..TaskPatch::default() })
                .unwrap();
            assert_eq!(
                set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap().status,
                TaskStatus::InProgress
            );
        });
    }

    #[test]
    fn the_start_day_guard_only_fires_on_the_reserve_transition() {
        // Same rule as the other two premises: a start day pushed into the future does not strip a
        // reservation already held, and the other transitions stay unconditional.
        with_numbered_task(|tx, _pid, tid| {
            set_status(tx, tid, TaskStatus::InProgress, crate::model::ActorKind::Ai).unwrap();
            let tomorrow = crate::time::today() + chrono::Duration::days(1);
            update(tx, tid, TaskPatch { start: Some(Schedule::Day(tomorrow)), ..TaskPatch::default() }).unwrap();

            assert_eq!(status_of(tx, tid), TaskStatus::InProgress, "a start day set after the fact does not strip the reservation");
            assert_eq!(set_status(tx, tid, TaskStatus::Todo, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Todo);
            assert_eq!(set_status(tx, tid, TaskStatus::Blocked, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Blocked);
            assert_eq!(set_status(tx, tid, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap().status, TaskStatus::Done);
        });
    }

    #[test]
    fn a_start_day_still_ahead_holds_the_task_back_on_every_read() {
        // The third premise: a task declared to start later is not ready yet. Every read that projects
        // `ready` has to say so — the task card, the task detail, and the `ready:` filter that SQL
        // restates — or the mailbox and `task show` would disagree about the same task.
        with_numbered_task(|tx, _pid, tid| {
            let today = crate::time::today();
            let in_hours = |h| Timestamp(Timestamp::now().0 + chrono::Duration::hours(h));
            let set_start = |tx: &WriteTx<'_>, start: Option<Schedule>| {
                update(tx, tid, TaskPatch { start, clear_start: start.is_none(), ..TaskPatch::default() })
                    .unwrap();
            };
            // The card path (`task list`), the detail path (`task show`), and the filter path.
            let card = |tx: &WriteTx<'_>| {
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(None))
                    .unwrap()
                    .tasks
                    .into_iter()
                    .find(|t| t.id == tid)
                    .expect("the task is listed whatever its start day")
                    .ready
            };
            let detail = |tx: &WriteTx<'_>| crate::query::task_detail(tx.conn(), tid).unwrap().ready;
            let in_mailbox = |tx: &WriteTx<'_>| {
                crate::query::list(
                    tx.conn(),
                    crate::reach::Reach::All,
                    list_params(Some("ready:yes")),
                )
                .unwrap()
                .tasks
                .iter()
                .any(|t| t.id == tid)
            };

            for (start, want, what) in [
                (None, true, "no start day declared"),
                (Some(Schedule::Day(today - chrono::Duration::days(1))), true, "started yesterday"),
                (Some(Schedule::Day(today)), true, "starts today"),
                (Some(Schedule::Day(today + chrono::Duration::days(1))), false, "starts tomorrow"),
                // An instant is held to the instant, not to the day it falls on (`AMB-D-1082`).
                (Some(Schedule::At(in_hours(-1))), true, "started an hour ago"),
                (Some(Schedule::At(in_hours(1))), false, "starts in an hour"),
            ] {
                set_start(tx, start);
                assert_eq!(card(tx), want, "card: {what}");
                assert_eq!(detail(tx), want, "detail: {what}");
                assert_eq!(in_mailbox(tx), want, "ready:yes filter: {what}");
            }
        });
    }

    #[test]
    fn a_task_held_back_by_its_start_day_carries_the_date_it_waits_for() {
        // A `ready: false` with nothing to point at is the failure this guards: a plain `task list` shows
        // every task, so the one the mailbox skips has to say *why* on the spot. The reason travels beside
        // `blocked_by_open` / `blocked_by_decisions` on both faces, and it is present exactly when the
        // start day is the thing holding the task back — never when the task is ready.
        with_numbered_task(|tx, _pid, tid| {
            let today = crate::time::today();
            let tomorrow = today + chrono::Duration::days(1);
            let card = |tx: &WriteTx<'_>| {
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(None))
                    .unwrap()
                    .tasks
                    .into_iter()
                    .find(|t| t.id == tid)
                    .expect("the task is listed whatever its start day")
            };
            let detail = |tx: &WriteTx<'_>| crate::query::task_detail(tx.conn(), tid).unwrap();
            let in_hours = |h| Timestamp(Timestamp::now().0 + chrono::Duration::hours(h));
            let soon = in_hours(2);

            for (start, want, what) in [
                (None, None, "no start day declared"),
                (Some(Schedule::Day(today - chrono::Duration::days(1))), None, "started yesterday"),
                (Some(Schedule::Day(today)), None, "starts today"),
                (Some(Schedule::Day(tomorrow)), Some(Schedule::Day(tomorrow)), "starts tomorrow"),
                (Some(Schedule::At(in_hours(-1))), None, "started an hour ago"),
                // An instant still ahead is carried to the instant, not rounded to the day it falls on
                // (`AMB-D-1082`).
                (Some(Schedule::At(soon)), Some(Schedule::At(soon)), "starts in two hours"),
            ] {
                update(tx, tid, TaskPatch { start, clear_start: start.is_none(), ..TaskPatch::default() }).unwrap();
                let (card, detail) = (card(tx), detail(tx));
                assert_eq!(card.not_started_until, want, "card: {what}");
                assert_eq!(detail.not_started_until, want, "detail: {what}");
                // The reason and the verdict are one derivation: a reason present means not ready, and a
                // task that is not ready for want of a start day always has one.
                assert_eq!(card.ready, want.is_none(), "card ready: {what}");
                assert_eq!(detail.ready, want.is_none(), "detail ready: {what}");
            }
        });
    }

    #[test]
    fn the_start_filter_cuts_the_same_three_ways_the_start_day_is_read() {
        // `start:` is the doorway to the waiting queue that `ready:no` cannot open on its own — it lumps
        // three premises together. So each arm has to land on exactly the tasks that arm names, and the
        // three arms have to partition the store: every task is declared-and-arrived, declared-and-ahead,
        // or not declared, and never two of those.
        with_numbered_task(|tx, pid, arrived| {
            let today = crate::time::today();
            let matches = |tx: &WriteTx<'_>, filter: &str| -> Vec<i64> {
                let mut ids = crate::query::list(
                    tx.conn(),
                    crate::reach::Reach::All,
                    list_params(Some(filter)),
                )
                .unwrap()
                .tasks
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>();
                ids.sort_unstable();
                ids
            };
            let in_hours = |h| Timestamp(Timestamp::now().0 + chrono::Duration::hours(h));
            let with_start = |tx: &WriteTx<'_>, title: &str, start: Option<Schedule>| {
                add(
                    tx,
                    NewTask {
                        title: title.to_string(),
                        project_id: Some(pid),
                        due: None,
                        start,
                        priority: None,
                        notes: String::new(),
                        created_by_kind: None,
                        at_binding_id: None,
                        role_id: None,
                        made_in_run_step_id: None,
                        made_in: None,
                    },
                )
                .unwrap()
                .id
            };

            // Yesterday and today both count as arrived — the arm is "has the day come", not "is the day
            // today", which is where a reader is most likely to expect the other reading.
            update(
                tx,
                arrived,
                TaskPatch { start: Some(Schedule::Day(today)), ..TaskPatch::default() },
            )
            .unwrap();
            let long_arrived =
                with_start(tx, "started yesterday", Some(Schedule::Day(today - chrono::Duration::days(1))));
            let ahead = with_start(tx, "starts tomorrow", Some(Schedule::Day(today + chrono::Duration::days(1))));
            // An instant is held to now, as `ready` holds it (`AMB-D-1082`), whichever day it falls on.
            let arrived_at = with_start(tx, "started an hour ago", Some(Schedule::At(in_hours(-1))));
            let ahead_at = with_start(tx, "starts in an hour", Some(Schedule::At(in_hours(1))));
            let undeclared = with_start(tx, "no start day", None);

            let mut want_arrived = vec![arrived, long_arrived, arrived_at];
            want_arrived.sort_unstable();
            let mut want_ahead = vec![ahead, ahead_at];
            want_ahead.sort_unstable();
            assert_eq!(matches(tx, "start:today"), want_arrived, "start:today = the day has come");
            assert_eq!(matches(tx, "start:future"), want_ahead, "start:future = still ahead");
            assert_eq!(matches(tx, "start:none"), vec![undeclared], "start:none = nothing declared");

            // The three partition the store: no task is missing from all of them, and none is in two.
            let mut all = matches(tx, "start:today");
            all.extend(matches(tx, "start:future"));
            all.extend(matches(tx, "start:none"));
            all.sort_unstable();
            let mut every = matches(tx, "");
            every.sort_unstable();
            assert_eq!(all, every, "the three arms partition the store");
        });
    }

    #[test]
    fn the_due_filter_reads_a_deadline_at_an_instant_on_the_readers_day() {
        // `due:` cuts by the reader's day whichever way the deadline is held (`AMB-D-1082`): an instant
        // lands on the day it falls on here, and once now passes it, it is overdue rather than today. The
        // three windows the due warning reads — overdue, today, tomorrow — must stay disjoint for both.
        with_numbered_task(|tx, pid, undeclared| {
            let today = crate::time::today();
            let day = |n| today + chrono::Duration::days(n);
            let start_of = |n| crate::time::local_day_start_utc(day(n)).0;
            let second = chrono::Duration::seconds(1);
            let matches = |tx: &WriteTx<'_>, filter: &str| -> Vec<i64> {
                let mut ids = crate::query::list(
                    tx.conn(),
                    crate::reach::Reach::All,
                    list_params(Some(filter)),
                )
                .unwrap()
                .tasks
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>();
                ids.sort_unstable();
                ids
            };
            let with_due = |tx: &WriteTx<'_>, title: &str, due: Schedule| {
                add(
                    tx,
                    NewTask {
                        title: title.to_string(),
                        project_id: Some(pid),
                        due: Some(due),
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
                .unwrap()
                .id
            };
            let sorted = |mut ids: Vec<i64>| {
                ids.sort_unstable();
                ids
            };

            let yesterday = with_due(tx, "due yesterday", Schedule::Day(day(-1)));
            let on_today = with_due(tx, "due today", Schedule::Day(today));
            let tomorrow = with_due(tx, "due tomorrow", Schedule::Day(day(1)));
            let week_end = with_due(tx, "due in seven days", Schedule::Day(day(7)));
            let past_week = with_due(tx, "due in eight days", Schedule::Day(day(8)));
            // An instant just gone is overdue whether it fell today or, just after midnight, yesterday.
            let at = |t| Schedule::At(Timestamp(t));
            let passed_at = with_due(tx, "due a second ago", at(Timestamp::now().0 - second));
            let later_today_at = with_due(tx, "due at the end of today", at(start_of(1) - second));
            let tomorrow_at = with_due(tx, "due tomorrow at one", at(start_of(1) + chrono::Duration::hours(1)));
            let week_end_at = with_due(tx, "due at the end of the seventh day", at(start_of(8) - second));
            let past_week_at = with_due(tx, "due as the eighth day begins", at(start_of(8)));

            assert_eq!(matches(tx, "due:overdue"), sorted(vec![yesterday, passed_at]), "due:overdue");
            assert_eq!(matches(tx, "due:today"), sorted(vec![on_today, later_today_at]), "due:today");
            assert_eq!(matches(tx, "due:tomorrow"), sorted(vec![tomorrow, tomorrow_at]), "due:tomorrow");
            assert_eq!(
                matches(tx, "due:week"),
                sorted(vec![on_today, tomorrow, week_end, later_today_at, tomorrow_at, week_end_at]),
                "due:week = today through seven days on, not yet past"
            );
            assert_eq!(matches(tx, "due:none"), vec![undeclared], "due:none = neither a day nor an instant");
            let mut dated = matches(tx, "");
            dated.retain(|id| *id != undeclared);
            assert_eq!(matches(tx, "due:any"), dated, "due:any = a day or an instant, past or not");

            // A range holds both of its end days whole, and what is already past with them.
            assert_eq!(
                matches(tx, "due:yesterday..today"),
                sorted(vec![yesterday, on_today, passed_at, later_today_at]),
                "a range keeps what is past"
            );
            assert_eq!(
                matches(tx, "due:+1d..+7d"),
                sorted(vec![tomorrow, week_end, tomorrow_at, week_end_at]),
                "the last second of the last day is in, the start of the day after is not"
            );
            assert_eq!(
                matches(tx, &format!("due:{}..{}", day(8), day(9))),
                sorted(vec![past_week, past_week_at]),
                "the instant the first day begins is in"
            );
            assert_eq!(
                matches(tx, "due:today..today"),
                matches(tx, &format!("due:{today}")),
                "a range of one day is that day"
            );
        });
    }

    fn with_due(tx: &WriteTx<'_>, pid: i64, title: &str, due: Schedule) -> i64 {
        add(
            tx,
            NewTask {
                title: title.to_string(),
                project_id: Some(pid),
                due: Some(due),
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
        .unwrap()
        .id
    }

    #[test]
    fn status_buckets_a_deadline_at_an_instant_by_the_readers_day() {
        // `status` reads a deadline the way `due:` does (`AMB-D-1082`): an instant is overdue once now
        // passes it and otherwise falls on the reader's day. Within a day, the instants come first in
        // time order, and the day-only deadline — the end of that day — comes last.
        with_numbered_task(|tx, pid, _undeclared| {
            let today = crate::time::today();
            let start_of = |n| crate::time::local_day_start_utc(today + chrono::Duration::days(n)).0;
            let second = chrono::Duration::seconds(1);
            let at = |t| Schedule::At(Timestamp(t));
            let ids = |cards: &[crate::view::TaskCompact]| cards.iter().map(|t| t.id).collect::<Vec<_>>();

            let yesterday = with_due(tx, pid, "due yesterday", Schedule::Day(today - chrono::Duration::days(1)));
            let yesterday_at = with_due(tx, pid, "due as yesterday began", at(start_of(-1) + second));
            let on_today = with_due(tx, pid, "due today", Schedule::Day(today));
            let later_today_at = with_due(tx, pid, "due at the end of today", at(start_of(1) - second));
            let tomorrow = with_due(tx, pid, "due tomorrow", Schedule::Day(today + chrono::Duration::days(1)));
            let tomorrow_at = with_due(tx, pid, "due tomorrow at one", at(start_of(1) + chrono::Duration::hours(1)));

            let s = crate::query::status(tx.conn(), "today", crate::reach::Reach::All).unwrap();
            assert_eq!(
                s.overdue.iter().map(|o| (o.task.id, o.days_overdue)).collect::<Vec<_>>(),
                vec![(yesterday_at, 1), (yesterday, 1)],
                "overdue: the instant first within its day, each one day late",
            );
            let due_today = ids(s.due_today.as_deref().unwrap());
            assert_eq!(due_today.len(), 2, "today: the day and the instant still ahead today");
            assert!(due_today.contains(&on_today) && due_today.contains(&later_today_at));
            assert_eq!(
                (s.counts.overdue, s.counts.due_today, s.counts.upcoming_7d, s.counts.no_due),
                (2, 2, 2, 1),
                "counts read the instant as well, and only the task made with no deadline has none",
            );

            let w = crate::query::status(tx.conn(), "week", crate::reach::Reach::All).unwrap();
            assert_eq!(
                ids(w.due_this_week.as_deref().unwrap()),
                vec![later_today_at, on_today, tomorrow_at, tomorrow],
                "the week: by the reader's day, the instant ahead of the day-only deadline",
            );
        });
    }

    #[test]
    fn sorting_by_due_puts_an_instant_before_the_day_only_deadline_of_its_day() {
        // `--sort due` orders the two columns as one deadline (`AMB-D-1082`): the reader's day first, the
        // instants of a day in time order, then that day's day-only deadline. `-due` reverses all of it.
        with_numbered_task(|tx, pid, undeclared| {
            let d = |n| NaiveDate::from_ymd_opt(2030, 1, n).unwrap();
            let at = |n, h| {
                Schedule::At(Timestamp(crate::time::local_day_start_utc(d(n)).0 + chrono::Duration::hours(h)))
            };
            let day9 = with_due(tx, pid, "the 9th", Schedule::Day(d(9)));
            let noon9 = with_due(tx, pid, "the 9th at noon", at(9, 12));
            let day10 = with_due(tx, pid, "the 10th", Schedule::Day(d(10)));
            let noon10 = with_due(tx, pid, "the 10th at noon", at(10, 12));
            let eight10 = with_due(tx, pid, "the 10th at eight", at(10, 8));
            let sorted = |sort: &str| {
                let params = crate::query::ListParams { sort: sort.to_string(), ..list_params(None) };
                crate::query::list(tx.conn(), crate::reach::Reach::All, params)
                    .unwrap()
                    .tasks
                    .iter()
                    .map(|t| t.id)
                    .collect::<Vec<_>>()
            };

            let want = vec![noon9, day9, eight10, noon10, day10, undeclared];
            assert_eq!(sorted("due"), want, "by day, the instants of a day ahead of its day-only deadline");
            assert_eq!(sorted("-due"), want.into_iter().rev().collect::<Vec<_>>(), "`-due` reverses whole");
        });
    }

    #[test]
    fn an_empty_ready_query_says_what_a_start_day_is_holding_back() {
        // The forgetting this closes: a start day mistyped far into the future empties the mailbox, and an
        // empty mailbox reads as "nothing to do". So the count and the first day ride along with the
        // emptiness — and only there: a query that matched something has nothing to explain, and the
        // waiting set is the caller's own, not the whole store's.
        with_numbered_task(|tx, pid, ready| {
            let today = crate::time::today();
            let soon = today + chrono::Duration::days(30);
            let far = today + chrono::Duration::days(400);
            let waiting = |tx: &WriteTx<'_>, filter: &str| {
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(Some(filter)))
                    .unwrap()
                    .waiting_on_start
                    .map(|w| (w.count, w.earliest))
            };
            let mine = "assignee:me-ai status:todo ready:yes";

            for (title, start) in [("mistyped, far ahead", far), ("waiting, sooner", soon)] {
                let id = add(
                    tx,
                    NewTask {
                        title: title.to_string(),
                        project_id: Some(pid),
                        due: None,
                        start: Some(Schedule::Day(start)),
                        priority: None,
                        notes: String::new(),
                        created_by_kind: None,
                        at_binding_id: None,
                        role_id: None,
                        made_in_run_step_id: None,
                        made_in: None,
                    },
                )
                .unwrap()
                .id;
                set_assignee(tx, id, Some(ActorKind::Ai), ActorKind::Ai).unwrap();
            }
            set_assignee(tx, ready, Some(ActorKind::Ai), ActorKind::Ai).unwrap();

            // While something is ready, the mailbox is not empty and there is nothing to explain.
            assert_eq!(waiting(tx, mine), None, "a query that matched says nothing about the queue");

            // Empty it, and the two waiting tasks are named — the earliest day being the sooner one, not
            // the mistyped one that would otherwise be the only sign anything is wrong.
            set_status(tx, ready, TaskStatus::Done, crate::model::ActorKind::Ai).unwrap();
            assert_eq!(
                waiting(tx, mine),
                Some((2, Schedule::Day(soon))),
                "the empty mailbox says what it is not showing",
            );

            // A start at an instant is weighed against a start day by when each begins for the reader
            // (`AMB-D-1082`): one nine hours into a day well before the sooner day is the earliest, and
            // it is named as the instant, not as its day.
            let at = crate::time::local_day_start_utc(today + chrono::Duration::days(10));
            let at = crate::time::Timestamp(at.0 + chrono::Duration::hours(9));
            let id = add(
                tx,
                NewTask {
                    title: "waiting on an instant".to_string(),
                    project_id: Some(pid),
                    due: None,
                    start: Some(Schedule::At(at)),
                    priority: None,
                    notes: String::new(),
                    created_by_kind: None,
                    at_binding_id: None,
                    role_id: None,
                    made_in_run_step_id: None,
                    made_in: None,
                },
            )
            .unwrap()
            .id;
            set_assignee(tx, id, Some(ActorKind::Ai), ActorKind::Ai).unwrap();
            assert_eq!(waiting(tx, mine), Some((3, Schedule::At(at))), "the instant comes first");
            // `earliest` keeps saying a day, and the instant rides beside it.
            let json = serde_json::to_value(
                crate::query::list(tx.conn(), crate::reach::Reach::All, list_params(Some(mine)))
                    .unwrap()
                    .waiting_on_start,
            )
            .unwrap();
            assert_eq!(json["earliest"], at.local_date().to_string(), "the day it falls on");
            assert_eq!(json["earliest_at"], at.to_rfc3339_z(), "and the instant itself");

            // The waiting set is the same query's: a mailbox belonging to the human is empty with nothing
            // behind it, even though the AI's queue is full.
            assert_eq!(
                waiting(tx, "assignee:me status:todo ready:yes"),
                None,
                "the queue counted is the one the caller asked about",
            );

            // Only a query that asked for ready work explains itself; a plain listing is not a mailbox.
            assert_eq!(waiting(tx, "status:rejected"), None, "not a ready query");
        });
    }

    #[test]
    fn an_unknown_start_arm_is_an_error_rather_than_an_empty_result() {
        // A misspelt arm silently matching nothing would read as "nothing is waiting" — the one answer a
        // waiting queue must never give wrongly.
        let err = crate::query::Filter::parse("start:tomorrow", crate::time::today()).unwrap_err();
        assert!(
            err.to_string().contains("today / future / none"),
            "the message names the arms: {err}"
        );
    }

    /// `ListParams` for a whole-store read, optionally filtered — the three ready paths only differ in
    /// the filter, so the rest is spelled once.
    fn list_params(filter: Option<&str>) -> crate::query::ListParams {
        crate::query::ListParams {
            project_id: None,
            filter_expr: filter.map(str::to_string),
            text: None,
            sort: "created".to_string(),
            limit: None,
            offset: None,
        }
    }

    // --- The crossing guard on rehoming (the three arms of `read::edge_peer_projects`) ---

    /// Create one decision and link it to `task` (this builds the far side of the third arm — the decision
    /// link).
    fn link_decision(tx: &WriteTx<'_>, project_id: i64, task_id: i64) {
        let d = crate::ops::decision::add(
            tx,
            crate::ops::decision::NewDecision {
                proposed_by: None,
                title: "前提".to_string(),
                body: String::new(),
                project_id,
                made_in: None,
            },
        )
        .unwrap();
        crate::ops::decision::link(tx, d.id, task_id).unwrap();
    }

    /// A move that leaves the far side of an edge behind is refused. Dependencies are checked in **both
    /// directions** — whether the depending task moves or the depended-on one does, what is left behind is an
    /// edge across projects. Decision links are no different.
    #[test]
    fn moving_a_task_away_from_its_edges_is_refused() {
        with_tx(|tx| {
            let alpha = mk_project(tx, "alpha");
            let beta = mk_project(tx, "beta");
            let a = mk_task_in(tx, "a", Some(alpha));
            let b = mk_task_in(tx, "b", Some(alpha));
            let c = mk_task_in(tx, "c", Some(alpha));
            crate::ops::dependency::add(tx, a, b, None).unwrap(); // a depends on b
            link_decision(tx, alpha, c);

            for (id, why) in [(a, "the depending side"), (b, "the depended-on side"), (c, "the decision-link side")] {
                let err = move_to(tx, id, Some(beta), Position::Bottom, crate::model::ActorKind::Ai).unwrap_err();
                assert_eq!(err.code(), "invalid_value", "moving {why} would leave an edge across projects");
                assert_eq!(
                    read::task(tx.conn(), id).unwrap().unwrap().project_id,
                    Some(alpha),
                    "a refused move does not change what it belongs to"
                );
            }
        });
    }

    /// A task with no edges moves — what the guard looks at is the far side of an edge, not the move itself.
    #[test]
    fn moving_a_task_with_no_edges_is_allowed() {
        with_tx(|tx| {
            let alpha = mk_project(tx, "alpha");
            let beta = mk_project(tx, "beta");
            let free = mk_task_in(tx, "free", Some(alpha));

            let moved = move_to(tx, free, Some(beta), Position::Bottom, crate::model::ActorKind::Ai).unwrap();
            assert_eq!(moved.project_id, Some(beta));
        });
    }

    #[test]
    fn delete_takes_the_tasks_comments_with_it() {
        // Deletion is a hard delete, and the op takes the task's comments with it — not one orphan is
        // left behind.
        with_tx(|tx| {
            let tid = mk_task(tx, "消えるタスク");
            crate::ops::comment::add_comment(tx, tid, ActorKind::Ai, "コメント").unwrap();
            let survivor = mk_task(tx, "残るタスク");
            crate::ops::comment::add_comment(tx, survivor, ActorKind::Ai, "残るコメント").unwrap();

            delete(tx, tid, crate::model::ActorKind::Ai).unwrap();

            assert!(read::task(tx.conn(), tid).unwrap().is_none(), "the task's row itself goes");
            assert!(read::comment_list(tx.conn(), tid).unwrap().is_empty(), "the comments go with it");
            // The surviving task's comment is untouched, and no orphaned row is left (that one row is all the
            // table holds).
            assert_eq!(read::comment_list(tx.conn(), survivor).unwrap().len(), 1);
            assert_eq!(read::all_task_comments(tx.conn()).unwrap().len(), 1, "deletion leaves no orphans");
        });
    }

    /// File a task in the pane `pane`, and hand back its id.
    fn filed_in_pane(tx: &WriteTx<'_>, title: &str, pane: &str) -> i64 {
        add(
            tx,
            NewTask {
                title: title.to_string(),
                project_id: None,
                due: None,
                start: None,
                priority: None,
                notes: String::new(),
                created_by_kind: None,
                at_binding_id: None,
                role_id: None,
                made_in_run_step_id: None,
                made_in: Some(MadeIn {
                    pane: pane.to_string(),
                    pane_name: Some("移行を書いている窓".into()),
                    pane_resume: Some("0f9c".into()),
                }),
            },
        )
        .unwrap()
        .id
    }

    /// The create writes the session it was filed from, and writes it whole (`AMB-D-897`).
    #[test]
    fn add_records_the_session_it_was_made_in() {
        with_tx(|tx| {
            let tid = filed_in_pane(tx, "ペインのついたタスク", "7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114");

            let made_in = read::task_made_in(tx.conn(), tid).unwrap().expect("the pane's row");
            assert_eq!(made_in.task_id, tid);
            assert_eq!(made_in.pane, "7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114");
            assert_eq!(made_in.pane_name.as_deref(), Some("移行を書いている窓"));
            assert_eq!(made_in.pane_resume.as_deref(), Some("0f9c"));
        });
    }

    /// A task filed outside the talk window leaves no row — there is no pane to name, and a row
    /// carrying nothing would read as a session that cannot be found.
    #[test]
    fn add_outside_a_pane_writes_no_row() {
        with_tx(|tx| {
            let tid = mk_task(tx, "窓の外で立てたタスク");
            assert!(read::task_made_in(tx.conn(), tid).unwrap().is_none());
        });
    }

    /// The session a task was made in goes with the task (`AMB-D-897`). The reference is `RESTRICT`,
    /// so a row left behind would not orphan anything — it would stop the delete, which is worse: the
    /// task could not be removed at all.
    #[test]
    fn delete_takes_the_pane_the_task_was_made_in_with_it() {
        with_tx(|tx| {
            let tid = filed_in_pane(tx, "消えるタスク", "7b3f0c1e-2d4a-4c88-9a51-6e0d2f83b114");
            let survivor = filed_in_pane(tx, "残るタスク", "1f0b6d92-8c47-4a10-b3e5-5d9a7c204e6b");

            delete(tx, tid, crate::model::ActorKind::Ai).unwrap();

            assert!(read::task(tx.conn(), tid).unwrap().is_none(), "the task's row itself goes");
            assert!(read::task_made_in(tx.conn(), tid).unwrap().is_none(), "and the pane goes with it");
            assert!(
                read::task_made_in(tx.conn(), survivor).unwrap().is_some(),
                "the other task's is untouched",
            );
        });
    }

    // --- Conversational numbering (globally unique on the device) ---

    /// A task's conversational number — its id. `None` if the row is gone.
    fn number_of(tx: &WriteTx<'_>, task_id: i64) -> Option<i64> {
        read::task(tx.conn(), task_id).unwrap().map(|t| t.id)
    }

    #[test]
    fn numbering_is_dense_within_a_project() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let a = mk_task_in(tx, "1", Some(p));
            let b = mk_task_in(tx, "2", Some(p));
            let c = mk_task_in(tx, "3", Some(p));
            assert_eq!((number_of(tx, a), number_of(tx, b), number_of(tx, c)), (Some(1), Some(2), Some(3)));
        });
    }

    #[test]
    fn numbering_never_reuses_a_deleted_number() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let a = mk_task_in(tx, "1", Some(p)); // #1
            let _b = mk_task_in(tx, "2", Some(p)); // #2
            delete(tx, a, crate::model::ActorKind::Ai).unwrap(); // delete #1
            // Deleted rows still count toward the max, so the next one is #3: #1 is never handed out again,
            // and the sequence is allowed to have holes.
            let c = mk_task_in(tx, "3", Some(p));
            assert_eq!(number_of(tx, c), Some(3));
        });
    }

    #[test]
    fn numbering_is_global_across_projects() {
        with_tx(|tx| {
            // Numbers come from one sequence per device; crossing a project does not restart it.
            let p1 = mk_project(tx, "alpha");
            let p2 = mk_project(tx, "beta");
            let x = mk_task_in(tx, "x", Some(p1));
            let y = mk_task_in(tx, "y", Some(p2));
            let z = mk_task_in(tx, "z", Some(p1));
            assert_eq!((number_of(tx, x), number_of(tx, y), number_of(tx, z)), (Some(1), Some(2), Some(3)));
        });
    }

    /// An inbox task is numbered like any other: the number *is* the key (`task.id`), a row without a
    /// key cannot exist, and the number comes from the one global sequence.
    #[test]
    fn inbox_task_is_numbered_like_any_other() {
        with_tx(|tx| {
            let id = mk_task(tx, "no project");
            let t = read::task(tx.conn(), id).unwrap().unwrap();
            assert_eq!(t.id, 1, "the inbox task takes #1");
            assert_eq!(t.id, id, "the number is the key");
            assert!(t.project_id.is_none(), "and it stays in the inbox all the same (belonging to no project)");
        });
    }

    // --- Reference resolution (T-n / D-n / #n / n) ---

    /// References are resolved through the same SQL path as in production
    /// ([`crate::query::resolve_task_ref`]).
    fn resolve_ref(tx: &WriteTx<'_>, input: &str) -> Result<i64> {
        crate::query::resolve_task_ref(tx.conn(), input)
    }


    /// `KEY-n` is not part of the reference grammar — silently dropping an arbitrary prefix would turn
    /// `ZZZ-1` into `#1`, so it is rejected.
    #[test]
    fn resolve_ref_refuses_a_prefixed_number() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let _t1 = mk_task_in(tx, "a", Some(p)); // #1
            assert!(resolve_ref(tx, "AMENBO-1").is_err());
            assert!(resolve_ref(tx, "ZZZ-1").is_err());
        });
    }

    #[test]
    fn resolve_ref_accepts_hash_and_bare_number() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let t = mk_task_in(tx, "a", Some(p)); // #1
            assert_eq!(resolve_ref(tx, "#1").unwrap(), t);
            assert_eq!(resolve_ref(tx, "1").unwrap(), t);
            // A number that does not exist is not_found.
            assert!(resolve_ref(tx, "#2").is_err());
        });
    }

    #[test]
    fn resolve_ref_bare_number_is_global() {
        with_tx(|tx| {
            // Numbers are unique across the whole store, so they resolve uniquely with no project context and
            // never turn ambiguous.
            let p1 = mk_project(tx, "alpha");
            let p2 = mk_project(tx, "beta");
            let a1 = mk_task_in(tx, "a", Some(p1)); // #1
            let a2 = mk_task_in(tx, "b", Some(p1)); // #2
            let b1 = mk_task_in(tx, "c", Some(p2)); // #3
            assert_eq!(resolve_ref(tx, "#1").unwrap(), a1);
            assert_eq!(resolve_ref(tx, "#2").unwrap(), a2);
            assert_eq!(resolve_ref(tx, "#3").unwrap(), b1);
        });
    }

    /// The bare key resolves. The number *is* the key, so this is the *same* input as `#1`.
    #[test]
    fn resolve_ref_takes_the_bare_key() {
        with_tx(|tx| {
            let tid = mk_task(tx, "claim me"); // an inbox task is numbered too
            assert_eq!(resolve_ref(tx, &tid.to_string()).unwrap(), tid);
            assert_eq!(resolve_ref(tx, &format!("#{tid}")).unwrap(), tid, "it points at the same row");
        });
    }

    #[test]
    fn resolve_ref_refuses_a_deleted_number() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let t = mk_task_in(tx, "a", Some(p)); // #1
            delete(tx, t, crate::model::ActorKind::Ai).unwrap();
            // A deleted task's number no longer resolves.
            assert!(resolve_ref(tx, "#1").is_err());
        });
    }

    #[test]
    fn parse_helpers_discriminate_forms() {
        assert_eq!(parse_number_ref("#12"), Some(12));
        assert_eq!(parse_number_ref("12"), Some(12));
        assert_eq!(parse_number_ref("#"), None);
        assert_eq!(parse_number_ref("01KVM"), None); // letters mixed in: not a number
        // The type prefixes T-/D- (case-insensitive). Any other single-letter key is not a type prefix.
        assert_eq!(parse_typed_ref("T-12"), Some((TypedKind::Task, 12)));
        assert_eq!(parse_typed_ref("d-3"), Some((TypedKind::Decision, 3)));
        assert_eq!(parse_typed_ref("X-1"), None); // anything but T/D is not a type prefix
        assert_eq!(parse_typed_ref("AMENBO-1"), None); // a multi-character key is not a type prefix
        assert_eq!(parse_typed_ref("T-"), None); // no number
        // The namespaced form Amenbo renders reads back, so a ref pastes in off the screen.
        assert_eq!(parse_typed_ref(&crate::idref::task(12)), Some((TypedKind::Task, 12)));
        assert_eq!(parse_typed_ref(&crate::idref::decision(3)), Some((TypedKind::Decision, 3)));
        assert_eq!(parse_typed_ref("amb-t-7"), Some((TypedKind::Task, 7))); // the prefix folds case
        assert_eq!(parse_typed_ref("AMB-X-1"), None); // the namespace does not make X a type prefix
        assert_eq!(parse_typed_ref("AMB-P-1"), None); // a project is not one of the two number spaces
    }

    #[test]
    fn resolve_ref_honors_type_prefix() {
        with_tx(|tx| {
            let p = mk_project(tx, "amenbo 開発");
            let t = mk_task_in(tx, "a", Some(p)); // task #1
            // `AMB-T-1` names the task explicitly, as does the bare `T-1`; `#1` and `1` still mean the task.
            assert_eq!(resolve_ref(tx, "AMB-T-1").unwrap(), t);
            assert_eq!(resolve_ref(tx, "T-1").unwrap(), t);
            assert_eq!(resolve_ref(tx, "#1").unwrap(), t);
            // `AMB-D-1` names a decision, so it is not found as a task.
            assert!(resolve_ref(tx, "AMB-D-1").is_err());
            assert!(resolve_ref(tx, "D-1").is_err());
        });
    }
}
