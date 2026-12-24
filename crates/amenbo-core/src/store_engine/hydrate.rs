//! Reverse projection: reconstruct an in-memory [`Database`] from the engine SQLite read-model.
//!
//! This is the inverse of the [`super::record`] projection: the engine is the store's truth
//! source, and this reads every read-model table back into the model shapes.
//!
//! **Nothing in production calls this**: reads issue indexed SQL straight at the read-model, and
//! this is O(rows). Its callers are tests, which take an in-memory oracle from it (the round-trip
//! oracle below reads a `Database` out of the same rows the SQL path serves), and the `seed`
//! binary in `amenbo-cli`.
//!
//! It reads only a store already carried to this build's format: a store whose `format_version` is
//! below [`LATEST_VERSION`] is refused with [`StoreEngineError::NotMigrated`]. Migrating is the
//! chain's job ([`super::migrate::run`]), not this read's.
//!
//! Faithfulness: every dataset in [`super::schema`] round-trips field-for-field (the forward
//! projection and this reverse read share the same column vocabulary). The store-level singleton
//! scalar `Database::schema_version` has **no per-record dataset** (it is a store-level scalar, not a per-record field);
//! it lives in the `store_meta` KV table and is read back via [`crate::store_engine::read_meta`].
//!
//! Row order is canonical: the `SELECT … ORDER BY id` of every table sorts each collection by `id`
//! ascending, so a hydrated `Database` is byte-identical (export/JSON) regardless of write order.
//!
//! The row→model mapping lives in one function per table (`task_row`, `project_row`, …), shared by
//! the whole-table read here and the single-row loaders in [`super::read`]. One row, one mapping: a
//! `Task` read by id and a `Task` read by `hydrate_database` cannot drift apart.

use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, Row};

use super::schema::col;
use super::sql::{Col, ColType, Int, NotNull, Nullability, Nullable, Read, Text};
use super::migrate::LATEST_VERSION;
use super::{read_format_version, Result, StoreEngineError};
use crate::model::{
    ActorKind, Attachment, AttachmentKind, AttachmentTarget, Automation, AutomationAction,
    AutomationActionVersion, AutomationCfg, AutomationCfgKind, AutomationCfgOwner, AutomationEdge,
    AutomationEnds,
    AutomationExit, AutomationOwner, AutomationPictureOwner, AutomationPlacement,
    AutomationLaunch, AutomationLaunchRole, AutomationLaunchStatus, AutomationPauseKind, AutomationPendingStart, AutomationTriggerHold,
    AutomationPlacementStep,
    AutomationRole,
    AutomationPort, AutomationPortDirection, AutomationPortFill, AutomationPortKind,
    AutomationPortOwner, AutomationRewrite, AutomationRun, AutomationRunStatus,
    AutomationRunPass, AutomationRunStep, AutomationRunStepStatus, AutomationRunTask, AutomationRunValue,
    AutomationFailureValue, AutomationStep, AutomationStepFile, AutomationStepMcp, AutomationStoppedReason, AutomationTrigger, AutomationTriggerValue,
    AutomationVersion, AutomationWire, Database, RoleStart, TakeOrder, TriggerCondition, TriggerRefusal, TriggerTask,
    TriggerWhen,
    Decision, DecisionComment, DecisionDimensionValue, DecisionEdge, DecisionEdgeKind,
    DecisionMadeIn, DecisionStatus, DecisionTaskLink,
    Dimension, DimensionAppliesTo, DimensionCardinality,
    DimensionRole, DimensionValue, FailuresTo, NotifyKind, NotifyTarget, Priority, Schedule,
    ProjectNotify, ProjectNotifyEvent, ProjectNotifyTarget, Secret, SecretArea,
    Project, StepScript, Subtype, Task, TaskComment, TaskCommit, TaskDependency, TaskMadeIn,
    TaskDimensionValue, TaskStatus, View,
};
use crate::time::Timestamp;

// ───────────────────────── value readers ─────────────────────────

/// Box a message into the `rusqlite` conversion-failure error (parse failures surface as a normal
/// read error rather than a panic).
fn bad(msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, msg.into())
}

fn parse_ts(s: &str) -> rusqlite::Result<Timestamp> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| Timestamp(d.with_timezone(&Utc)))
        .map_err(|e| bad(format!("bad timestamp {s:?}: {e}")))
}

/// Read a column by the identifier the registry generated for it ([`col`]) — the column's name and the
/// Rust shape it reads back as (its SQLite type and whether it admits `NULL`) both come off the same
/// declaration that emits its DDL. A column the store does not have is a name that does not compile, and
/// a nullable one cannot be read as a bare `String`. The read is by name, not by position: these
/// mappings run over a `SELECT *`, so there is no list to keep in step with (which is why they need no
/// [`super::sql::Select`]).
fn get<T: ColType, N: Nullability>(r: &Row, c: Col<T, N>) -> rusqlite::Result<<Col<T, N> as Read>::Out>
where
    Col<T, N>: Read,
{
    r.get(c.name())
}

fn ts(r: &Row, c: Col<Text, NotNull>) -> rusqlite::Result<Timestamp> {
    parse_ts(&get(r, c)?)
}

fn ts_opt(r: &Row, c: Col<Text, Nullable>) -> rusqlite::Result<Option<Timestamp>> {
    get(r, c)?.as_deref().map(parse_ts).transpose()
}

fn date_opt(r: &Row, c: Col<Text, Nullable>) -> rusqlite::Result<Option<NaiveDate>> {
    match get(r, c)? {
        Some(s) => NaiveDate::parse_from_str(&s, "%Y-%m-%d")
            .map(Some)
            .map_err(|e| bad(format!("bad date {s:?}: {e}"))),
        None => Ok(None),
    }
}

/// A day-or-instant pair read back as one value (`AMB-D-1082`). The schema refuses a row that fills
/// both, so there is no third case to say anything about.
fn schedule(
    r: &Row,
    on: Col<Text, Nullable>,
    at: Col<Text, Nullable>,
) -> rusqlite::Result<Option<Schedule>> {
    Ok(Schedule::from_columns(date_opt(r, on)?, ts_opt(r, at)?))
}

fn enum_req<T>(r: &Row, c: Col<Text, NotNull>, f: impl Fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let s = get(r, c)?;
    f(&s).ok_or_else(|| bad(format!("unknown {} value {s:?}", c.name())))
}

fn enum_opt<T>(
    r: &Row,
    c: Col<Text, Nullable>,
    f: impl Fn(&str) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    match get(r, c)? {
        Some(s) => f(&s).map(Some).ok_or_else(|| bad(format!("unknown {} value {s:?}", c.name()))),
        None => Ok(None),
    }
}

/// The script a step is, read off its three columns: `None` where no program is written. The arguments
/// are a JSON array, and `''` — the column's default, on a row written before there were scripts — reads
/// as none.
fn script(
    r: &Row,
    program: Col<Text, Nullable>,
    args: Col<Text, NotNull>,
    timeout_minutes: Col<Int, Nullable>,
) -> rusqlite::Result<Option<StepScript>> {
    let Some(program) = get(r, program)? else {
        return Ok(None);
    };
    let raw = get(r, args)?;
    let args = match raw.as_str() {
        "" => Vec::new(),
        json => serde_json::from_str(json).map_err(|e| bad(format!("bad script_args {json:?}: {e}")))?,
    };
    let timeout_minutes = get(r, timeout_minutes)?
        .ok_or_else(|| bad(format!("script {program:?} has no script_timeout_minutes")))?;
    Ok(Some(StepScript { program, args, timeout_minutes }))
}

/// `(created_at, updated_at)` — the audit pair every record carries, named through its own table's
/// columns (they are the same two `Col`s on every table, but the table they come from is the caller's).
fn audit(r: &Row, created_at: Col<Text, NotNull>, updated_at: Col<Text, NotNull>) -> rusqlite::Result<(Timestamp, Timestamp)> {
    Ok((ts(r, created_at)?, ts(r, updated_at)?))
}

// Key columns (`id`, an `fk!` reference, the polymorphic `target_id`) are all INTEGER, so they read back
// as a `Col<Int>` and `get` answers them as they are — none of them needs a reader of its own.
//
// The reverse of an enum's wire string is defined once on the model itself (`View::parse` and friends),
// so it shares its vocabulary with the forward `as_str` the projection writes. Nothing is copied out
// locally here.

// ───────────────────────── row readers ─────────────────────────
//
// One function per table: the single definition of "this row is this record". `hydrate_database`
// maps a whole table through it; `super::read`'s single-row loaders map one row through the same
// function, so the two cannot disagree about a column.
//
// Every column is named through the registry's typed identifier (`col::<table>::ALL`), so the columns
// these mappings read are the columns the store has — and a rename in the registry lands here as a
// compile error rather than as a silently absent value.

pub(super) fn project_row(r: &Row) -> rusqlite::Result<Project> {
    const C: col::project::Cols = col::project::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Project {
        id: get(r, C.id)?,
        name: get(r, C.name)?,
        notes: get(r, C.notes)?,
        color: get(r, C.color)?,
        // Both read null on a store an older binary wrote (no icon was registrable then), which is
        // faithful: a project with no icon and one that predates the column are the same project.
        icon: get(r, C.icon)?,
        icon_source: get(r, C.icon_source)?,
        default_view: enum_req(r, C.default_view, View::parse)?,
        archived: get(r, C.archived)?,
        order_key: get(r, C.order_key)?,
        // A store written by an older binary predating the column reads null here (no slug), which is
        // faithful.
        slug: get(r, C.slug)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_row(r: &Row) -> rusqlite::Result<Task> {
    const C: col::task::Cols = col::task::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Task {
        id: get(r, C.id)?,
        title: get(r, C.title)?,
        notes: get(r, C.notes)?,
        subtype: enum_req(r, C.subtype, Subtype::parse)?,
        completed_at: ts_opt(r, C.completed_at)?,
        status: enum_req(r, C.status, TaskStatus::parse)?,
        status_changed_at: ts_opt(r, C.status_changed_at)?,
        draft: get(r, C.draft)?,
        created_by_kind: enum_opt(r, C.created_by_kind, ActorKind::parse)?,
        assignee_kind: enum_opt(r, C.assignee_kind, ActorKind::parse)?,
        assigned_at: ts_opt(r, C.assigned_at)?,
        start: schedule(r, C.start_on, C.start_at)?,
        due: schedule(r, C.due_on, C.due_at)?,
        priority: enum_opt(r, C.priority, Priority::parse)?,
        project_id: get(r, C.project_id)?,
        order_key: get(r, C.order_key)?,
        at_binding_id: get(r, C.at_binding_id)?,
        role_id: get(r, C.role_id)?,
        made_in_run_step_id: get(r, C.made_in_run_step_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_dependency_row(r: &Row) -> rusqlite::Result<TaskDependency> {
    const C: col::task_dependency::Cols = col::task_dependency::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(TaskDependency {
        id: get(r, C.id)?,
        task_id: get(r, C.task_id)?,
        blocked_by_id: get(r, C.blocked_by_id)?,
        created_by_kind: enum_opt(r, C.created_by_kind, ActorKind::parse)?,
        established_at: ts_opt(r, C.established_at)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_commit_row(r: &Row) -> rusqlite::Result<TaskCommit> {
    const C: col::task_commit::Cols = col::task_commit::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(TaskCommit {
        id: get(r, C.id)?,
        task_id: get(r, C.task_id)?,
        sha: get(r, C.sha)?,
        created_by_kind: enum_opt(r, C.created_by_kind, ActorKind::parse)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_made_in_row(r: &Row) -> rusqlite::Result<TaskMadeIn> {
    const C: col::task_made_in::Cols = col::task_made_in::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(TaskMadeIn {
        id: get(r, C.id)?,
        task_id: get(r, C.task_id)?,
        pane: get(r, C.pane)?,
        pane_name: get(r, C.pane_name)?,
        pane_resume: get(r, C.pane_resume)?,
        created_at,
        updated_at,
    })
}

pub(super) fn decision_made_in_row(r: &Row) -> rusqlite::Result<DecisionMadeIn> {
    const C: col::decision_made_in::Cols = col::decision_made_in::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DecisionMadeIn {
        id: get(r, C.id)?,
        decision_id: get(r, C.decision_id)?,
        pane: get(r, C.pane)?,
        pane_name: get(r, C.pane_name)?,
        pane_resume: get(r, C.pane_resume)?,
        created_at,
        updated_at,
    })
}

pub(super) fn secret_row(r: &Row) -> rusqlite::Result<Secret> {
    const C: col::secret::Cols = col::secret::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Secret {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        area: enum_req(r, C.area, SecretArea::parse)?,
        // Polymorphic (an unconstrained key, not `fk!`): which table it names is `area`'s to say, and
        // NULL says the area itself holds the secret.
        owner_id: get(r, C.owner_id)?,
        field_key: get(r, C.field_key)?,
        value: get(r, C.value)?,
        created_at,
        updated_at,
    })
}

pub(super) fn notify_target_row(r: &Row) -> rusqlite::Result<NotifyTarget> {
    const C: col::notify_target::Cols = col::notify_target::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(NotifyTarget {
        id: get(r, C.id)?,
        kind: enum_req(r, C.kind, NotifyKind::parse)?,
        name: get(r, C.name)?,
        is_default: get(r, C.is_default)?,
        // Mail-mode, and None on a Slack target — the kind above is what says which.
        smtp_host: get(r, C.smtp_host)?,
        smtp_port: get(r, C.smtp_port)?,
        smtp_user: get(r, C.smtp_user)?,
        mail_from: get(r, C.mail_from)?,
        created_at,
        updated_at,
    })
}

pub(super) fn project_notify_row(r: &Row) -> rusqlite::Result<ProjectNotify> {
    const C: col::project_notify::Cols = col::project_notify::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(ProjectNotify {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        enabled: get(r, C.enabled)?,
        mail_to: get(r, C.mail_to)?,
        created_at,
        updated_at,
    })
}

pub(super) fn project_notify_target_row(r: &Row) -> rusqlite::Result<ProjectNotifyTarget> {
    const C: col::project_notify_target::Cols = col::project_notify_target::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(ProjectNotifyTarget {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        target_id: get(r, C.target_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn project_notify_event_row(r: &Row) -> rusqlite::Result<ProjectNotifyEvent> {
    const C: col::project_notify_event::Cols = col::project_notify_event::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(ProjectNotifyEvent {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        event: get(r, C.event)?,
        created_at,
        updated_at,
    })
}

pub(super) fn decision_row(r: &Row) -> rusqlite::Result<Decision> {
    const C: col::decision::Cols = col::decision::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Decision {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        title: get(r, C.title)?,
        body: get(r, C.body)?,
        status: enum_req(r, C.status, DecisionStatus::parse)?,
        draft: get(r, C.draft)?,
        status_changed_at: ts_opt(r, C.status_changed_at)?,
        decided_at: ts_opt(r, C.decided_at)?,
        decided_by: get(r, C.decided_by)?,
        created_at,
        updated_at,
    })
}

pub(super) fn decision_edge_row(r: &Row) -> rusqlite::Result<DecisionEdge> {
    const C: col::decision_edge::Cols = col::decision_edge::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DecisionEdge {
        id: get(r, C.id)?,
        decision_id: get(r, C.decision_id)?,
        target_decision_id: get(r, C.target_decision_id)?,
        kind: enum_req(r, C.kind, DecisionEdgeKind::parse)?,
        drawn_at: ts_opt(r, C.drawn_at)?,
        created_at,
        updated_at,
    })
}

pub(super) fn decision_task_link_row(r: &Row) -> rusqlite::Result<DecisionTaskLink> {
    const C: col::decision_task_link::Cols = col::decision_task_link::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DecisionTaskLink {
        id: get(r, C.id)?,
        decision_id: get(r, C.decision_id)?,
        task_id: get(r, C.task_id)?,
        linked_at: ts_opt(r, C.linked_at)?,
        created_at,
        updated_at,
    })
}

pub(super) fn dimension_row(r: &Row) -> rusqlite::Result<Dimension> {
    const C: col::dimension::Cols = col::dimension::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Dimension {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        name: get(r, C.name)?,
        notes: get(r, C.notes)?,
        cardinality: enum_req(r, C.cardinality, DimensionCardinality::parse)?,
        ordered: get(r, C.ordered)?,
        role: enum_req(r, C.role, DimensionRole::parse)?,
        show_on_card: get(r, C.show_on_card)?,
        required: get(r, C.required)?,
        applies_to: enum_req(r, C.applies_to, DimensionAppliesTo::parse)?,
        sequential: get(r, C.sequential)?,
        // A store an older binary left behind reads null here (no slug), which is faithful — the same
        // reading `project_row` gives its own.
        slug: get(r, C.slug)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn dimension_value_row(r: &Row) -> rusqlite::Result<DimensionValue> {
    const C: col::dimension_value::Cols = col::dimension_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DimensionValue {
        id: get(r, C.id)?,
        dimension_id: get(r, C.dimension_id)?,
        name: get(r, C.name)?,
        slug: get(r, C.slug)?,
        order_key: get(r, C.order_key)?,
        start_on: date_opt(r, C.start_on)?,
        end_on: date_opt(r, C.end_on)?,
        closed: get(r, C.closed)?,
        closed_changed_at: ts_opt(r, C.closed_changed_at)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_dimension_value_row(r: &Row) -> rusqlite::Result<TaskDimensionValue> {
    const C: col::task_dimension_value::Cols = col::task_dimension_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(TaskDimensionValue {
        id: get(r, C.id)?,
        task_id: get(r, C.task_id)?,
        dimension_id: get(r, C.dimension_id)?,
        value_id: get(r, C.value_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn decision_dimension_value_row(r: &Row) -> rusqlite::Result<DecisionDimensionValue> {
    const C: col::decision_dimension_value::Cols = col::decision_dimension_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DecisionDimensionValue {
        id: get(r, C.id)?,
        decision_id: get(r, C.decision_id)?,
        dimension_id: get(r, C.dimension_id)?,
        value_id: get(r, C.value_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn task_comment_row(r: &Row) -> rusqlite::Result<TaskComment> {
    const C: col::task_comment::Cols = col::task_comment::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(TaskComment {
        id: get(r, C.id)?,
        task_id: get(r, C.task_id)?,
        author_kind: enum_opt(r, C.author_kind, ActorKind::parse)?,
        text: get(r, C.text)?,
        posted_at: ts_opt(r, C.posted_at)?,
        created_at,
        updated_at,
        edited_at: ts_opt(r, C.edited_at)?,
        automation_run_step_id: get(r, C.automation_run_step_id)?,
    })
}

pub(super) fn decision_comment_row(r: &Row) -> rusqlite::Result<DecisionComment> {
    const C: col::decision_comment::Cols = col::decision_comment::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(DecisionComment {
        id: get(r, C.id)?,
        decision_id: get(r, C.decision_id)?,
        author_kind: enum_opt(r, C.author_kind, ActorKind::parse)?,
        text: get(r, C.text)?,
        created_at,
        updated_at,
        edited_at: ts_opt(r, C.edited_at)?,
    })
}

pub(super) fn attachment_row(r: &Row) -> rusqlite::Result<Attachment> {
    const C: col::attachment::Cols = col::attachment::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Attachment {
        id: get(r, C.id)?,
        target_type: enum_req(r, C.target_type, AttachmentTarget::parse)?,
        // Polymorphic (an unconstrained key, not `fk!`): which table it names is `target_type`'s to say.
        target_id: get(r, C.target_id)?,
        kind: enum_req(r, C.kind, AttachmentKind::parse)?,
        blob_hash: get(r, C.blob_hash)?,
        filename: get(r, C.filename)?,
        mime: get(r, C.mime)?,
        size_bytes: get(r, C.size_bytes)?,
        url: get(r, C.url)?,
        created_by_kind: enum_opt(r, C.created_by_kind, ActorKind::parse)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

// ───────────────────────── automation: what is built ─────────────────────────
// The run side's five tables are at the foot of this section, under a heading of their own.

pub(super) fn automation_action_row(r: &Row) -> rusqlite::Result<AutomationAction> {
    const C: col::automation_action::Cols = col::automation_action::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationAction {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        name: get(r, C.name)?,
        note: get(r, C.note)?,
        entry_step_id: get(r, C.entry_step_id)?,
        builtin: get(r, C.builtin)?,
        builtin_dimension_id: get(r, C.builtin_dimension_id)?,
        builtin_version: get(r, C.builtin_version)?,
        draft: get(r, C.draft)?,
        one_at_a_time: get(r, C.one_at_a_time)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

/// Where a failed round is filed, read back from its two columns. A role with no id, or an id beside a
/// person, is a row nothing writes, and reads as an error rather than as one of the two.
fn failures_to(kind: Option<String>, role_id: Option<i64>) -> rusqlite::Result<Option<FailuresTo>> {
    match (kind.as_deref(), role_id) {
        (None, None) => Ok(None),
        (Some("human"), None) => Ok(Some(FailuresTo::Human)),
        (Some("role"), Some(role_id)) => Ok(Some(FailuresTo::Role { role_id })),
        (kind, role_id) => Err(bad(format!("bad failures_to {kind:?} with role {role_id:?}"))),
    }
}

/// One trigger of an automation, read back from its row. A kind of when or of task beside a missing
/// part is a row nothing writes, and reads as an error. The classification of the task it files is rows
/// of its own, so it is left empty here, for the reader that holds the connection to fill in
/// ([`super::read::automation_trigger`]).
pub(super) fn automation_trigger_row(r: &Row) -> rusqlite::Result<AutomationTrigger> {
    const C: col::automation_trigger::Cols = col::automation_trigger::ALL;
    let when = match (get(r, C.when_kind)?.as_str(), get(r, C.every_minutes)?) {
        ("every", Some(minutes)) => TriggerWhen::Every {
            minutes: u32::try_from(minutes).map_err(|_| bad(format!("bad every_minutes {minutes}")))?,
        },
        ("idle", None) => TriggerWhen::Idle,
        ("tasks", None) => TriggerWhen::Tasks,
        ("script", None) => TriggerWhen::Script,
        (kind, minutes) => return Err(bad(format!("bad trigger when {kind:?} with minutes {minutes:?}"))),
    };
    let condition = match (get(r, C.condition_filter)?, get(r, C.condition_below)?, get(r, C.condition_role_id)?) {
        (None, None, None) => None,
        (Some(filter), Some(below), role_id) => Some(TriggerCondition {
            filter,
            role_id,
            below: u32::try_from(below).map_err(|_| bad(format!("bad condition_below {below}")))?,
        }),
        (filter, below, role_id) => {
            return Err(bad(format!("bad trigger condition {filter:?} below {below:?} role {role_id:?}")))
        }
    };
    if when == TriggerWhen::Tasks && condition.is_none() {
        return Err(bad("a tasks trigger with no condition".to_string()));
    }
    let ask_script = script(r, C.script_program, C.script_args, C.script_timeout_minutes)?;
    if when == TriggerWhen::Script && ask_script.is_none() {
        return Err(bad("a script trigger with no script".to_string()));
    }
    let task = match get(r, C.task_kind)?.as_str() {
        "fixed" => TriggerTask::Fixed {
            title: get(r, C.task_title)?.unwrap_or_default(),
            notes: get(r, C.task_notes)?.unwrap_or_default(),
            data: get(r, C.task_data)?,
            files: match get(r, C.task_files)? {
                None => Vec::new(),
                Some(files) => serde_json::from_str(&files).map_err(|e| bad(format!("bad task_files {files:?}: {e}")))?,
            },
            key: get(r, C.task_key)?,
        },
        "file" => TriggerTask::File {
            path: get(r, C.task_path)?.ok_or_else(|| bad("a file trigger task with no path".to_string()))?,
        },
        "script" => TriggerTask::Script {
            script: script(r, C.task_script_program, C.task_script_args, C.task_script_timeout_minutes)?
                .ok_or_else(|| bad("a script trigger task with no program".to_string()))?,
        },
        "asked" if ask_script.is_some() => TriggerTask::Asked,
        "asked" => return Err(bad("a trigger handing on what its script writes, with no script".to_string())),
        kind => return Err(bad(format!("bad trigger task {kind:?}"))),
    };
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationTrigger {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        enabled: get(r, C.enabled)?,
        name: get(r, C.name)?,
        role_id: get(r, C.role_id)?,
        when,
        condition,
        script: ask_script,
        task,
        values: Vec::new(),
        priority: enum_opt(r, C.task_priority, Priority::parse)?,
        at_binding_id: get(r, C.at_binding_id)?,
        next_at: ts(r, C.next_at)?,
        last_filed_at: ts_opt(r, C.last_filed_at)?,
        last_refused: match (ts_opt(r, C.refused_at)?, get(r, C.refused_why)?) {
            (None, None) => None,
            (Some(at), Some(why)) => Some(TriggerRefusal {
                at,
                why: serde_json::from_str(&why).map_err(|e| bad(format!("bad refused_why {why:?}: {e}")))?,
            }),
            (at, why) => return Err(bad(format!("bad trigger refusal at {at:?} why {why:?}"))),
        },
        met_while_held_at: ts_opt(r, C.met_while_held_at)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

/// One value of the classification an automation's failed round's task is filed with, read back from its
/// row.
pub(super) fn automation_failure_value_row(r: &Row) -> rusqlite::Result<AutomationFailureValue> {
    const C: col::automation_failure_value::Cols = col::automation_failure_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationFailureValue {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        dimension_id: get(r, C.dimension_id)?,
        value_id: get(r, C.value_id)?,
        created_at,
        updated_at,
    })
}

/// One value of the classification a trigger's task is filed with, read back from its row.
pub(super) fn automation_trigger_value_row(r: &Row) -> rusqlite::Result<AutomationTriggerValue> {
    const C: col::automation_trigger_value::Cols = col::automation_trigger_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationTriggerValue {
        id: get(r, C.id)?,
        trigger_id: get(r, C.trigger_id)?,
        dimension_id: get(r, C.dimension_id)?,
        value_id: get(r, C.value_id)?,
        created_at,
        updated_at,
    })
}

/// An automation, read back from its own row. Its triggers and the classification its failed round's
/// task is filed with are rows of their own, so they are left empty here, for the reader that holds the
/// connection to fill in ([`super::read::automation`]).
pub(super) fn automation_row(r: &Row) -> rusqlite::Result<Automation> {
    const C: col::automation::Cols = col::automation::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(Automation {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        name: get(r, C.name)?,
        notes: get(r, C.notes)?,
        archived: get(r, C.archived)?,
        failures_to: failures_to(get(r, C.failures_to_kind)?, get(r, C.failures_to_role_id)?)?,
        export_only: get(r, C.export_only)?,
        failure_values: Vec::new(),
        triggers: Vec::new(),
        stopped: get(r, C.stopped)?,
        run_limit: run_limit(get(r, C.run_limit)?)?,
        prioritized: get(r, C.prioritized)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

/// A run limit as its column holds it ([`Automation::run_limit`]): NULL for none, and a number that does
/// not fit a `u32` refused as a bad row, as a headcount's is.
fn run_limit(n: Option<i64>) -> rusqlite::Result<Option<u32>> {
    n.map(|n| u32::try_from(n).map_err(|_| bad(format!("bad run_limit {n}")))).transpose()
}

pub(super) fn automation_placement_row(r: &Row) -> rusqlite::Result<AutomationPlacement> {
    const C: col::automation_placement::Cols = col::automation_placement::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationPlacement {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        action_id: get(r, C.action_id)?,
        version: get(r, C.version)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_placement_step_row(r: &Row) -> rusqlite::Result<AutomationPlacementStep> {
    const C: col::automation_placement_step::Cols = col::automation_placement_step::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationPlacementStep {
        id: get(r, C.id)?,
        placement_id: get(r, C.placement_id)?,
        step_id: get(r, C.step_id)?,
        agent: get(r, C.agent)?,
        model: get(r, C.model)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_role_row(r: &Row) -> rusqlite::Result<AutomationRole> {
    const C: col::automation_role::Cols = col::automation_role::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRole {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        name: get(r, C.name)?,
        icon: get(r, C.icon)?,
        entry_placement_id: get(r, C.entry_placement_id)?,
        agent: get(r, C.agent)?,
        model: get(r, C.model)?,
        order_key: get(r, C.order_key)?,
        headcount: {
            let n: i64 = get(r, C.headcount)?;
            u32::try_from(n).map_err(|_| bad(format!("bad headcount {n}")))?
        },
        take_order: enum_req(r, C.take_order, TakeOrder::parse)?,
        starts_by: enum_req(r, C.starts_by, RoleStart::parse)?,
        priority: {
            let n: Option<i64> = get(r, C.priority)?;
            n.map(|n| u32::try_from(n).map_err(|_| bad(format!("bad priority {n}")))).transpose()?
        },
        created_at,
        updated_at,
    })
}

pub(super) fn automation_action_step_row(r: &Row) -> rusqlite::Result<AutomationStep> {
    const C: col::automation_action_step::Cols = col::automation_action_step::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationStep {
        id: get(r, C.id)?,
        action_id: get(r, C.action_id)?,
        name: get(r, C.name)?,
        prompt: get(r, C.prompt)?,
        builtin: get(r, C.builtin)?,
        script: script(r, C.script_program, C.script_args, C.script_timeout_minutes)?,
        interactive: get(r, C.interactive)?,
        work_dir_ref: get(r, C.work_dir_ref)?,
        report_to_task: get(r, C.report_to_task)?,
        show_history: get(r, C.show_history)?,
        show_notes: get(r, C.show_notes)?,
        show_decisions: get(r, C.show_decisions)?,
        show_comments: get(r, C.show_comments)?,
        expected_minutes: get(r, C.expected_minutes)?,
        clean_room: get(r, C.clean_room)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_cfg_row(r: &Row) -> rusqlite::Result<AutomationCfg> {
    const C: col::automation_cfg::Cols = col::automation_cfg::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationCfg {
        id: get(r, C.id)?,
        owner_kind: enum_req(r, C.owner_kind, AutomationCfgOwner::parse)?,
        // Polymorphic (an unconstrained key, not `fk!`): which table it names is `owner_kind`'s to say.
        owner_id: get(r, C.owner_id)?,
        name: get(r, C.name)?,
        kind: enum_req(r, C.kind, AutomationCfgKind::parse)?,
        required: get(r, C.required)?,
        options: get(r, C.options)?,
        value: get(r, C.value)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_exit_row(r: &Row) -> rusqlite::Result<AutomationExit> {
    const C: col::automation_exit::Cols = col::automation_exit::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationExit {
        id: get(r, C.id)?,
        owner_kind: enum_req(r, C.owner_kind, AutomationOwner::parse)?,
        owner_id: get(r, C.owner_id)?,
        name: get(r, C.name)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_port_row(r: &Row) -> rusqlite::Result<AutomationPort> {
    const C: col::automation_port::Cols = col::automation_port::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    // The two columns of what a file output rewrites, both or neither: a word with no id is unknown.
    let rewrites_id: Option<i64> = get(r, C.rewrites_id)?;
    let rewrites = enum_opt(r, C.rewrites_kind, |k| rewrites_id.and_then(|id| AutomationRewrite::parse(k, id)))?;
    Ok(AutomationPort {
        id: get(r, C.id)?,
        owner_kind: enum_req(r, C.owner_kind, AutomationPortOwner::parse)?,
        owner_id: get(r, C.owner_id)?,
        direction: enum_req(r, C.direction, AutomationPortDirection::parse)?,
        name: get(r, C.name)?,
        kind: enum_req(r, C.kind, AutomationPortKind::parse)?,
        required: get(r, C.required)?,
        order_key: get(r, C.order_key)?,
        place_at: get(r, C.place_at)?,
        ext: get(r, C.ext)?,
        fills: enum_opt(r, C.fills, AutomationPortFill::parse)?,
        room_path: get(r, C.room_path)?,
        rewrites,
        created_at,
        updated_at,
    })
}

/// One file a step is handed to read, read back from its row.
pub(super) fn automation_step_file_row(r: &Row) -> rusqlite::Result<AutomationStepFile> {
    const C: col::automation_step_file::Cols = col::automation_step_file::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationStepFile {
        id: get(r, C.id)?,
        step_id: get(r, C.step_id)?,
        name: get(r, C.name)?,
        path: get(r, C.path)?,
        room_path: get(r, C.room_path)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

/// One MCP server a clean-room step is handed, read back from its row. `args` and `tools` are JSON
/// arrays, and `''` — the column's default — reads as none.
pub(super) fn automation_step_mcp_row(r: &Row) -> rusqlite::Result<AutomationStepMcp> {
    const C: col::automation_step_mcp::Cols = col::automation_step_mcp::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    let list = |raw: String, what: &str| -> rusqlite::Result<Vec<String>> {
        match raw.as_str() {
            "" => Ok(Vec::new()),
            json => serde_json::from_str(json).map_err(|e| bad(format!("bad {what} {json:?}: {e}"))),
        }
    };
    Ok(AutomationStepMcp {
        id: get(r, C.id)?,
        step_id: get(r, C.step_id)?,
        name: get(r, C.name)?,
        command: get(r, C.command)?,
        args: list(get(r, C.args)?, "args")?,
        tools: list(get(r, C.tools)?, "tools")?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_edge_row(r: &Row) -> rusqlite::Result<AutomationEdge> {
    const C: col::automation_edge::Cols = col::automation_edge::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationEdge {
        id: get(r, C.id)?,
        owner_kind: enum_req(r, C.owner_kind, AutomationPictureOwner::parse)?,
        owner_id: get(r, C.owner_id)?,
        from_id: get(r, C.from_id)?,
        exit_id: get(r, C.exit_id)?,
        to_id: get(r, C.to_id)?,
        ends: enum_req(r, C.ends, AutomationEnds::parse)?,
        exit_to_id: get(r, C.exit_to_id)?,
        max_times: get(r, C.max_times)?,
        order_key: get(r, C.order_key)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_wire_row(r: &Row) -> rusqlite::Result<AutomationWire> {
    const C: col::automation_wire::Cols = col::automation_wire::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationWire {
        id: get(r, C.id)?,
        owner_kind: enum_req(r, C.owner_kind, AutomationPictureOwner::parse)?,
        owner_id: get(r, C.owner_id)?,
        from_id: get(r, C.from_id)?,
        from_exit_id: get(r, C.from_exit_id)?,
        from_port_id: get(r, C.from_port_id)?,
        to_id: get(r, C.to_id)?,
        to_port_id: get(r, C.to_port_id)?,
        created_at,
        updated_at,
    })
}

// ───────────────────────── automation: what ran ─────────────────────────

pub(super) fn automation_run_row(r: &Row) -> rusqlite::Result<AutomationRun> {
    const C: col::automation_run::Cols = col::automation_run::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRun {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        project_id: get(r, C.project_id)?,
        status: enum_req(r, C.status, AutomationRunStatus::parse)?,
        pause_requested: get(r, C.pause_requested)?,
        pause_before_next_task: get(r, C.pause_before_next_task)?,
        pause_kind: enum_opt(r, C.pause_kind, AutomationPauseKind::parse)?,
        stopped_reason: enum_opt(r, C.stopped_reason, AutomationStoppedReason::parse)?,
        started_by_kind: enum_opt(r, C.started_by_kind, ActorKind::parse)?,
        started_at: ts_opt(r, C.started_at)?,
        ended_at: ts_opt(r, C.ended_at)?,
        acknowledged_at: ts_opt(r, C.acknowledged_at)?,
        handed_task: get(r, C.handed_task)?,
        acknowledged_by_kind: enum_opt(r, C.acknowledged_by_kind, ActorKind::parse)?,
        stopped_detail: get(r, C.stopped_detail)?,
        launch_id: get(r, C.launch_id)?,
        role_id: get(r, C.role_id)?,
        start_trigger: get(r, C.start_trigger)?,
        start_title: get(r, C.start_title)?,
        start_notes: get(r, C.start_notes)?,
        start_data: get(r, C.start_data)?,
        trigger_id: get(r, C.trigger_id)?,
        incident_task_id: get(r, C.incident_task_id)?,
        start_key: get(r, C.start_key)?,
        automation_version: get(r, C.automation_version)?,
        default_agent: get(r, C.default_agent)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_launch_row(r: &Row) -> rusqlite::Result<AutomationLaunch> {
    const C: col::automation_launch::Cols = col::automation_launch::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationLaunch {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        project_id: get(r, C.project_id)?,
        status: enum_req(r, C.status, AutomationLaunchStatus::parse)?,
        started_by_kind: enum_opt(r, C.started_by_kind, ActorKind::parse)?,
        ended_at: ts_opt(r, C.ended_at)?,
        run_limit: run_limit(get(r, C.run_limit)?)?,
        prioritized: get(r, C.prioritized)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_launch_role_row(r: &Row) -> rusqlite::Result<AutomationLaunchRole> {
    const C: col::automation_launch_role::Cols = col::automation_launch_role::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationLaunchRole {
        id: get(r, C.id)?,
        launch_id: get(r, C.launch_id)?,
        role_id: get(r, C.role_id)?,
        headcount: {
            let n: i64 = get(r, C.headcount)?;
            u32::try_from(n).map_err(|_| bad(format!("bad headcount {n}")))?
        },
        held: get(r, C.held)?,
        priority: {
            let n: Option<i64> = get(r, C.priority)?;
            n.map(|n| u32::try_from(n).map_err(|_| bad(format!("bad priority {n}")))).transpose()?
        },
        created_at,
        updated_at,
    })
}

pub(super) fn automation_pending_start_row(r: &Row) -> rusqlite::Result<AutomationPendingStart> {
    const C: col::automation_pending_start::Cols = col::automation_pending_start::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationPendingStart {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        role_id: get(r, C.role_id)?,
        role_name: get(r, C.role_name)?,
        trigger_id: get(r, C.trigger_id)?,
        trigger_name: get(r, C.trigger_name)?,
        key: get(r, C.key)?,
        title: get(r, C.title)?,
        notes: get(r, C.notes)?,
        data: get(r, C.data)?,
        run_id: get(r, C.run_id)?,
        incident_task_id: get(r, C.incident_task_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_trigger_hold_row(r: &Row) -> rusqlite::Result<AutomationTriggerHold> {
    const C: col::automation_trigger_hold::Cols = col::automation_trigger_hold::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationTriggerHold {
        id: get(r, C.id)?,
        project_id: get(r, C.project_id)?,
        held_at: ts(r, C.held_at)?,
        until: ts_opt(r, C.until)?,
        held_by_kind: enum_opt(r, C.held_by_kind, ActorKind::parse)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_action_version_row(r: &Row) -> rusqlite::Result<AutomationActionVersion> {
    const C: col::automation_action_version::Cols = col::automation_action_version::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationActionVersion {
        id: get(r, C.id)?,
        action_id: get(r, C.action_id)?,
        version: get(r, C.version)?,
        entry_step_id: get(r, C.entry_step_id)?,
        steps: get(r, C.steps)?,
        exits: get(r, C.exits)?,
        ports: get(r, C.ports)?,
        cfgs: get(r, C.cfgs)?,
        edges: get(r, C.edges)?,
        wires: get(r, C.wires)?,
        one_at_a_time: get(r, C.one_at_a_time)?,
        files: get(r, C.files)?,
        mcp: get(r, C.mcp)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_version_row(r: &Row) -> rusqlite::Result<AutomationVersion> {
    const C: col::automation_version::Cols = col::automation_version::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationVersion {
        id: get(r, C.id)?,
        automation_id: get(r, C.automation_id)?,
        version: get(r, C.version)?,
        placements: get(r, C.placements)?,
        cfgs: get(r, C.cfgs)?,
        placement_steps: get(r, C.placement_steps)?,
        edges: get(r, C.edges)?,
        wires: get(r, C.wires)?,
        roles: get(r, C.roles)?,
        run_limit: run_limit(get(r, C.run_limit)?)?,
        prioritized: get(r, C.prioritized)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_run_task_row(r: &Row) -> rusqlite::Result<AutomationRunTask> {
    const C: col::automation_run_task::Cols = col::automation_run_task::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRunTask {
        id: get(r, C.id)?,
        run_id: get(r, C.run_id)?,
        seq: get(r, C.seq)?,
        task_id: get(r, C.task_id)?,
        started_at: ts_opt(r, C.started_at)?,
        ended_at: ts_opt(r, C.ended_at)?,
        role_id: get(r, C.role_id)?,
        incident_task_id: get(r, C.incident_task_id)?,
        seat: get(r, C.seat)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_run_pass_row(r: &Row) -> rusqlite::Result<AutomationRunPass> {
    const C: col::automation_run_pass::Cols = col::automation_run_pass::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRunPass {
        id: get(r, C.id)?,
        run_id: get(r, C.run_id)?,
        run_task_id: get(r, C.run_task_id)?,
        to_role_id: get(r, C.to_role_id)?,
        task_id: get(r, C.task_id)?,
        placement_id: get(r, C.placement_id)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_run_step_row(r: &Row) -> rusqlite::Result<AutomationRunStep> {
    const C: col::automation_run_step::Cols = col::automation_run_step::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRunStep {
        id: get(r, C.id)?,
        run_id: get(r, C.run_id)?,
        run_task_id: get(r, C.run_task_id)?,
        seq: get(r, C.seq)?,
        exit_id: get(r, C.exit_id)?,
        report: get(r, C.report)?,
        report_withheld: get(r, C.report_withheld)?,
        output_tail: get(r, C.output_tail)?,
        status: enum_req(r, C.status, AutomationRunStepStatus::parse)?,
        started_at: ts_opt(r, C.started_at)?,
        ended_at: ts_opt(r, C.ended_at)?,
        exit_code: get(r, C.exit_code)?,
        automation_version: get(r, C.automation_version)?,
        placement_id: get(r, C.placement_id)?,
        step_id: get(r, C.step_id)?,
        placed: get(r, C.placed)?,
        room: get(r, C.room)?,
        created_at,
        updated_at,
    })
}

pub(super) fn automation_run_value_row(r: &Row) -> rusqlite::Result<AutomationRunValue> {
    const C: col::automation_run_value::Cols = col::automation_run_value::ALL;
    let (created_at, updated_at) = audit(r, C.created_at, C.updated_at)?;
    Ok(AutomationRunValue {
        id: get(r, C.id)?,
        run_step_id: get(r, C.run_step_id)?,
        direction: enum_req(r, C.direction, AutomationPortDirection::parse)?,
        exit_id: get(r, C.exit_id)?,
        port_id: get(r, C.port_id)?,
        kind: enum_req(r, C.kind, AutomationPortKind::parse)?,
        value: get(r, C.value)?,
        attachment_id: get(r, C.attachment_id)?,
        task_id: get(r, C.task_id)?,
        from_run_step_id: get(r, C.from_run_step_id)?,
        created_at,
        updated_at,
    })
}

// ───────────────────────── table readers ─────────────────────────

/// Read a whole read-model table into model records, `id` ascending (matches the `by_id` hydrate).
/// Every row is a live record: a delete removes the row, so there is nothing here to filter. Raw by
/// necessity: the **table comes in as a name** — the caller is the reverse projection, which walks every
/// table the registry declares — so there is no `col::` constant to name it with, and `SELECT *` has no
/// list to count off while the mapping (`f`) reads each column **by name** through the registry's typed
/// identifiers.
pub(super) fn rows<T>(conn: &Connection, table: &str, f: impl Fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} ORDER BY id"))?;
    let out = stmt.query_map([], |r| f(r))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(out)
}

/// Read one record by `id`, or `None` when no such row exists — which, since a delete removes the row,
/// is also what a deleted record reads as. Raw for the same reason as [`rows`]: the table is a name the
/// caller brings, and the row is read by name rather than by position.
pub(super) fn row_by_id<T>(
    conn: &Connection,
    table: &str,
    id: i64,
    f: impl Fn(&Row) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE id = ?1"))?;
    let mut hits = stmt.query_map([id], |r| f(r))?;
    match hits.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}

/// Reconstruct an in-memory [`Database`] from the engine read-model tables. The per-record collections
/// come from their read-model tables; the store-level singleton scalar `schema_version` comes from the
/// `store_meta` KV table (see the module docs).
pub fn hydrate_database(conn: &Connection) -> Result<Database> {
    let found = read_format_version(conn)?;
    if found < LATEST_VERSION {
        return Err(StoreEngineError::NotMigrated { found, latest: LATEST_VERSION });
    }
    let projects = rows(conn, "project", project_row)?;
    let tasks = rows(conn, "task", task_row)?;
    let task_dependencies = rows(conn, "task_dependency", task_dependency_row)?;
    let task_commits = rows(conn, "task_commit", task_commit_row)?;
    let decisions = rows(conn, "decision", decision_row)?;
    let decision_edges = rows(conn, "decision_edge", decision_edge_row)?;
    let decision_task_links = rows(conn, "decision_task_link", decision_task_link_row)?;
    let dimensions = rows(conn, "dimension", dimension_row)?;
    let dimension_values = rows(conn, "dimension_value", dimension_value_row)?;
    let task_dimension_values = rows(conn, "task_dimension_value", task_dimension_value_row)?;
    let decision_dimension_values =
        rows(conn, "decision_dimension_value", decision_dimension_value_row)?;
    let task_comments = rows(conn, "task_comment", task_comment_row)?;
    let decision_comments = rows(conn, "decision_comment", decision_comment_row)?;
    let attachments = rows(conn, "attachment", attachment_row)?;

    Ok(Database {
        // The store-level singleton scalar lives in the store_meta KV table (no per-record dataset).
        // An older store predating that table reads None → fall back to the current schema version
        // (the same default the genesis path then re-stamps on first save).
        schema_version: crate::store_engine::read_meta(conn, crate::store_engine::META_SCHEMA_VERSION)?
            .unwrap_or_else(|| crate::model::SCHEMA_VERSION.to_string()),
        projects,
        tasks,
        task_dependencies,
        task_commits,
        decisions,
        decision_edges,
        decision_task_links,
        dimensions,
        dimension_values,
        task_dimension_values,
        decision_dimension_values,
        task_comments,
        decision_comments,
        attachments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_engine::record;

    /// Flush the fixture `Database` into the truth source through **the production write mapping**
    /// ([`record::put_database`]). The in-memory engine is born at this build's shape but carries no
    /// `format_version`, so it is stamped as genesis would stamp it.
    fn project_database(db: &Database, engine: &StoreEngine) -> crate::store_engine::Result<()> {
        engine.stamp_format_version()?;
        let tx = engine.write()?;
        record::put_database(&tx, db)?;
        tx.commit()
    }
    use crate::store_engine::read;
    use crate::store_engine::StoreEngine;

    /// One record in every collection, every field non-empty (every `Option` is `Some`, every enum set).
    /// Shared by the round-trip oracle and the single-record loader parity test below.
    fn fixture_database() -> Database {
        let now = crate::time::Timestamp::now();

        let db = Database {
            // Store-level singleton scalar: round-tripped through the store_meta KV table.
            schema_version: crate::model::SCHEMA_VERSION.to_string(),
            projects: vec![Project {
                id: 1,
                name: "PJ".to_string(),
                notes: "notes".to_string(),
                color: Some("red".to_string()),
                icon: Some("data:image/png;base64,AAAA".to_string()),
                icon_source: Some("a".repeat(64)),
                default_view: View::Board,
                archived: true,
                order_key: "a0".to_string(),
                // The human-readable identifier — exercises the `slug` column.
                slug: Some("pj-1".to_string()),
                created_at: now,
                updated_at: now,
            }],
            tasks: vec![Task {
                id: 42,
                title: "round-trip".to_string(),
                notes: "with notes".to_string(),
                subtype: Subtype::Milestone,
                completed_at: Some(now),
                status: TaskStatus::Done,
                status_changed_at: Some(now),
                // Set, like every other field here: `false` is the default, so a dropped column would
                // round-trip clean against it.
                draft: true,
                created_by_kind: Some(ActorKind::Ai),
                assignee_kind: Some(ActorKind::Ai),
                assigned_at: Some(now),
                // A day on one side and an instant on the other, so each of the four columns is
                // either what is read back or what has to come back empty.
                start: Some(Schedule::Day("2026-07-01".parse().unwrap())),
                due: Some(Schedule::At(now)),
                priority: Some(Priority::High),
                project_id: Some(1),
                order_key: Some("a0".to_string()),
                // Set for the same reason `draft` is: `None` is the default, so a column that failed to
                // round-trip would read as the value this field is meant to be testing.
                at_binding_id: Some(7),
                // Left `None`: a `Database` carries no automation, so there is no role here for the key to
                // name. The column is round-tripped by the ops tests, against a role that exists.
                role_id: None,
                made_in_run_step_id: None,
                created_at: now,
                updated_at: now,
            }],
            task_dependencies: vec![TaskDependency {
                id: 1,
                task_id: 42,
                blocked_by_id: 42,
                created_by_kind: Some(ActorKind::Ai),
                established_at: Some(now),
                created_at: now,
                updated_at: now,
            }],
            task_commits: vec![TaskCommit {
                id: 1,
                task_id: 42,
                sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
                created_by_kind: Some(ActorKind::Ai),
                created_at: now,
                updated_at: now,
            }],
            decisions: vec![Decision {
                id: 43,
                project_id: 1,
                title: "RDB を真実源にする".to_string(),
                body: "結論と根拠".to_string(),
                status: DecisionStatus::Rejected,
                // Seeded `true` for the reason the task's is: `false` is the field's default, so an
                // empty-vs-empty compare would hide a dropped column.
                draft: true,
                status_changed_at: Some(now),
                decided_at: Some(now),
                decided_by: Some("user-1".to_string()),
                created_at: now,
                updated_at: now,
            }],
            // The edge points the fixture's one decision at itself — the same self-reference
            // `task_dependency` uses above, so the row is a real `decision → decision` edge without a
            // second decision. `Amends` (not the enum's default) so a dropped column cannot pass.
            decision_edges: vec![DecisionEdge {
                id: 1,
                decision_id: 43,
                target_decision_id: 43,
                kind: DecisionEdgeKind::Amends,
                drawn_at: Some(now),
                created_at: now,
                updated_at: now,
            }],
            decision_task_links: vec![DecisionTaskLink {
                id: 1,
                decision_id: 43,
                task_id: 42,
                linked_at: Some(now),
                created_at: now,
                updated_at: now,
            }],
            dimensions: vec![Dimension {
                id: 1,
                project_id: 1,
                name: "フェーズ".to_string(),
                notes: "時間軸".to_string(),
                cardinality: DimensionCardinality::Single,
                ordered: true,
                role: DimensionRole::TimeAxis,
                // Set for the same reason `at_binding_id` is: `false` is the default, so a column that
                // failed to round-trip would read as the value this field is meant to be testing.
                show_on_card: true,
                required: true,
                // Set away from `Both`, its default, for the reason the two flags above are set away
                // from theirs.
                applies_to: DimensionAppliesTo::Decision,
                // Set away from `false`, its default, for the reason the flags above are.
                sequential: true,
                // The readable key — exercises the `slug` column, as `project`'s own does above.
                slug: Some("phase".to_string()),
                order_key: "a0".to_string(),
                created_at: now,
                updated_at: now,
            }],
            dimension_values: vec![DimensionValue {
                id: 1,
                dimension_id: 1,
                name: "done".to_string(),
                slug: Some("done".to_string()),
                order_key: "a0".to_string(),
                start_on: Some("2026-06-20".parse().unwrap()),
                end_on: Some("2026-07-07".parse().unwrap()),
                // Closed (not the field's default) so a dropped column cannot pass, as the edge kind
                // above does with its enum.
                closed: true,
                // Stamped, for the reason `closed` is set away from its default.
                closed_changed_at: Some(now),
                created_at: now,
                updated_at: now,
            }],
            task_dimension_values: vec![TaskDimensionValue {
                id: 1,
                task_id: 42,
                dimension_id: 1,
                value_id: 1,
                created_at: now,
                updated_at: now,
            }],
            decision_dimension_values: vec![DecisionDimensionValue {
                id: 1,
                decision_id: 43,
                dimension_id: 1,
                value_id: 1,
                created_at: now,
                updated_at: now,
            }],
            task_comments: vec![TaskComment {
                id: 1,
                task_id: 42,
                author_kind: Some(ActorKind::Ai),
                text: "looks good".to_string(),
                posted_at: Some(now),
                created_at: now,
                updated_at: now,
                // The fact that it was edited round-trips too — a column the projection never wrote
                // would fail right here.
                edited_at: Some(now),
                // A line a person typed, which is what every comment is until a step of a run carries
                // its report onto the task.
                automation_run_step_id: None,
            }],
            decision_comments: vec![DecisionComment {
                id: 1,
                decision_id: 43,
                author_kind: Some(ActorKind::Ai),
                text: "この根拠に同意".to_string(),
                created_at: now,
                updated_at: now,
                edited_at: Some(now),
            }],
            attachments: vec![Attachment {
                id: 1,
                target_type: AttachmentTarget::Decision,
                target_id: 43,
                kind: AttachmentKind::Blob,
                blob_hash: Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string()),
                filename: Some("spec.pdf".to_string()),
                mime: Some("application/pdf".to_string()),
                size_bytes: Some(2048),
                url: None,
                created_by_kind: Some(ActorKind::Ai),
                order_key: "m".to_string(),
                created_at: now,
                updated_at: now,
            }],
        };

        // Guard: every collection is populated, so a new collection added to `Database` without a
        // fixture record here trips this (forcing the oracle to stay comprehensive).
        assert!(
            !db.projects.is_empty()
                && !db.tasks.is_empty()
                && !db.task_dependencies.is_empty()
                && !db.task_commits.is_empty()
                && !db.decisions.is_empty()
                && !db.decision_edges.is_empty()
                && !db.decision_task_links.is_empty()
                && !db.dimensions.is_empty()
                && !db.dimension_values.is_empty()
                && !db.task_dimension_values.is_empty()
                && !db.decision_dimension_values.is_empty()
                && !db.task_comments.is_empty()
                && !db.decision_comments.is_empty()
                && !db.attachments.is_empty(),
            "fixture must cover every collection"
        );
        db
    }

    #[test]
    fn project_then_hydrate_round_trips_every_field() {
        let db = fixture_database();

        // Forward (project) → reverse (hydrate). The input is the oracle.
        let engine = StoreEngine::open_in_memory().unwrap();
        project_database(&db, &engine).unwrap();
        let back = hydrate_database(engine.conn()).unwrap();

        let want = serde_json::to_value(&db).unwrap();
        let got = serde_json::to_value(&back).unwrap();
        assert_eq!(want, got, "model↔engine round-trip diverged");
    }

    /// A record read by id is the same record `hydrate_database` produces for that id — the
    /// two share one row→model function per table, and this pins that they cannot drift.
    #[test]
    fn a_record_read_by_id_matches_the_hydrated_one() {
        let engine = StoreEngine::open_in_memory().unwrap();
        project_database(&fixture_database(), &engine).unwrap();
        let conn = engine.conn();
        let db = hydrate_database(conn).unwrap();

        // Each loader against its collection's single record. `json!`-comparing keeps this honest
        // for models that do not derive `PartialEq`.
        let pairs: Vec<(&str, serde_json::Value, serde_json::Value)> = vec![
            ("task", json(&db.tasks[0]), json(&read::task(conn, 42).unwrap().unwrap())),
            ("project", json(&db.projects[0]), json(&read::project(conn, 1).unwrap().unwrap())),
            ("decision", json(&db.decisions[0]), json(&read::decision(conn, 43).unwrap().unwrap())),
            ("dimension", json(&db.dimensions[0]), json(&read::dimension(conn, 1).unwrap().unwrap())),
            ("dimension_value", json(&db.dimension_values[0]), json(&read::dimension_value(conn, 1).unwrap().unwrap())),
            ("task_dimension_value", json(&db.task_dimension_values[0]), json(&read::task_dimension_value(conn, 1).unwrap().unwrap())),
            ("decision_dimension_value", json(&db.decision_dimension_values[0]), json(&read::decision_dimension_value(conn, 1).unwrap().unwrap())),
            ("task_dependency", json(&db.task_dependencies[0]), json(&read::task_dependency(conn, 1).unwrap().unwrap())),
            ("task_commit", json(&db.task_commits[0]), json(&read::task_commit(conn, 1).unwrap().unwrap())),
            ("decision_edge", json(&db.decision_edges[0]), json(&read::decision_edge(conn, 1).unwrap().unwrap())),
            ("decision_task_link", json(&db.decision_task_links[0]), json(&read::decision_task_link(conn, 1).unwrap().unwrap())),
            ("task_comment", json(&db.task_comments[0]), json(&read::task_comment(conn, 1).unwrap().unwrap())),
            ("decision_comment", json(&db.decision_comments[0]), json(&read::decision_comment(conn, 1).unwrap().unwrap())),
            ("attachment", json(&db.attachments[0]), json(&read::attachment(conn, 1).unwrap().unwrap())),
        ];
        for (table, hydrated, by_id) in pairs {
            assert_eq!(hydrated, by_id, "`{table}` read by id diverged from the hydrated record");
        }

        assert!(
            read::task(conn, 999).unwrap().is_none(),
            "an absent id loads to None, not an error"
        );
    }

    /// A store the chain has not carried to this build's format is refused by name, not left to fail
    /// on whichever column a later step added.
    #[test]
    fn a_store_below_the_latest_format_is_refused_as_not_migrated() {
        let engine = StoreEngine::open_in_memory().unwrap();
        project_database(&fixture_database(), &engine).unwrap();
        let older = LATEST_VERSION - 1;
        engine
            .set_meta(crate::store_engine::META_FORMAT_VERSION, Some(&older.to_string()))
            .unwrap();

        match hydrate_database(engine.conn()) {
            Err(StoreEngineError::NotMigrated { found, latest }) => {
                assert_eq!((found, latest), (older, LATEST_VERSION));
            }
            other => panic!("expected NotMigrated, got {other:?}"),
        }
    }

    fn json<T: serde::Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).unwrap()
    }
}
