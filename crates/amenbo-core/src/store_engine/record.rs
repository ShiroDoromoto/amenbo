//! The field projection of one record.
//!
//! This is the only place that decides **what** a mutation writes to the truth source; where it goes —
//! which transaction it is flushed through — is [`crate::ops`]'s `emit_create` / `emit_update` call.
//! A domain operation ([`crate::ops`]) projects the record it wants to write into a [`Record`] here.
//!
//! There are only two ways to record something:
//! - **Create**: project every field of the record (the [`Record`] itself).
//! - **Update**: compare the `before` and `after` projections and write only the columns whose value
//!   changed ([`Record::changed_from`] — the one record the op touched, never a scan of the database).
//!   Structurally, this cannot miss a field the way writing columns out by hand can.
//!
//! The stored form of a value (Text / Integer / Null) and the dataset and column names are decided
//! **here and nowhere else**. Two mappings means one of them goes stale, so even fixtures write through
//! this one ([`put_database`]). The stored spelling of an enum is defined once on the model itself
//! (`as_str` / `parse`), so the forward projection (here) and the reverse one ([`super::hydrate`]) share
//! a vocabulary rather than each keeping a local copy of it; round-trip tests watch that the two agree.

use chrono::NaiveDate;
use rusqlite::types::Value;

use crate::model::{
    ActorKind, Attachment, Automation, AutomationAction, AutomationActionVersion, AutomationCfg,
    AutomationEdge, AutomationExit, AutomationPlacement, AutomationPlacementStep, AutomationPort,
    AutomationLaunch, AutomationLaunchRole, AutomationPendingStart, AutomationRole, AutomationRun, AutomationTriggerHold,
    AutomationRunPass, AutomationRunStep, AutomationRunTask, AutomationRunValue,
    AutomationFailureValue, AutomationStep, AutomationStepFile, AutomationStepMcp, AutomationTrigger, AutomationTriggerValue, AutomationVersion,
    TriggerTask, TriggerWhen,
    AutomationWire, Database, Decision, DecisionComment, DecisionDimensionValue,
    DecisionEdge, DecisionMadeIn, DecisionTaskLink,
    Dimension, DimensionValue, NotifyTarget,
    Project, ProjectNotify, ProjectNotifyEvent, ProjectNotifyTarget, Secret, StepScript,
    Task,
    TaskComment, TaskCommit, TaskDependency, TaskDimensionValue, TaskMadeIn,
};
use crate::time::Timestamp;

/// One record projected onto its dataset, its row id and all of its fields.
#[derive(Clone, Debug)]
pub struct Record {
    pub dataset: &'static str,
    pub id: i64,
    pub fields: Vec<(&'static str, Value)>,
}

impl Record {
    fn new(dataset: &'static str, id: i64, fields: Vec<(&'static str, Value)>) -> Self {
        Self { dataset, id, fields }
    }

    /// The columns an update has to write: exactly those whose value changed from `before`. Both field
    /// lists come from the same projection function, so their column order matches — which is what makes
    /// the zip comparison sound.
    ///
    /// The columns it empties come first. The writes land one column at a time, and a pair the schema
    /// lets hold only one value (`start_on` / `start_at`, `AMB-D-1082`) has to be emptied on the old side
    /// before the new side is filled, whichever way the value moves.
    pub fn changed_from(&self, before: &Record) -> Vec<(&'static str, Value)> {
        debug_assert_eq!(self.dataset, before.dataset);
        debug_assert_eq!(self.id, before.id);
        let mut changed: Vec<(&'static str, Value)> = before
            .fields
            .iter()
            .zip(&self.fields)
            .filter(|((_, b), (_, a))| b != a)
            .map(|(_, (col, a))| (*col, a.clone()))
            .collect();
        changed.sort_by_key(|(_, v)| *v != Value::Null);
        changed
    }
}

// ───────────────────────── value helpers ─────────────────────────

fn tv(s: &str) -> Value {
    Value::Text(s.to_string())
}
fn ov(s: &Option<String>) -> Value {
    s.as_ref().map(|s| tv(s)).unwrap_or(Value::Null)
}
fn bv(v: bool) -> Value {
    Value::Integer(v as i64)
}
/// A genuine integer value (`size_bytes`) — not a key.
fn iv(n: i64) -> Value {
    Value::Integer(n)
}
/// The stored value of a key (`id`, a reference column). The physical column is INTEGER, so it is written
/// as an integer.
fn kv(n: i64) -> Value {
    Value::Integer(n)
}
fn kv_opt(n: &Option<i64>) -> Value {
    n.map(Value::Integer).unwrap_or(Value::Null)
}
/// A run limit ([`crate::model::Automation::run_limit`]) or a role's place in a ranking
/// ([`crate::model::AutomationRole::priority`], [`crate::model::AutomationLaunchRole::priority`]): the
/// number, or NULL for none.
fn number_opt(n: Option<u32>) -> Value {
    n.map(|n| Value::Integer(i64::from(n))).unwrap_or(Value::Null)
}
/// The three columns a script is written to — its program, its arguments as a JSON array, and its
/// timeout — or NULL, `''` and NULL for a step that is not one.
fn script_values(script: &Option<StepScript>) -> [Value; 3] {
    match script {
        Some(s) => [
            tv(&s.program),
            tv(&serde_json::to_string(&s.args).expect("a list of strings always serializes")),
            iv(s.timeout_minutes),
        ],
        None => [Value::Null, tv(""), Value::Null],
    }
}
fn tsv(t: &Timestamp) -> Value {
    tv(&t.to_rfc3339_z())
}
fn tsov(t: &Option<Timestamp>) -> Value {
    t.as_ref().map(tsv).unwrap_or(Value::Null)
}
fn dov(d: &Option<NaiveDate>) -> Value {
    d.map(|d| tv(&d.to_string())).unwrap_or(Value::Null)
}
fn kov(k: &Option<ActorKind>) -> Value {
    k.map(|k| tv(k.as_str())).unwrap_or(Value::Null)
}

/// Append the two audit columns to a field list.
fn with_audit(
    mut f: Vec<(&'static str, Value)>,
    c: &Timestamp,
    u: &Timestamp,
) -> Vec<(&'static str, Value)> {
    f.push(("created_at", tsv(c)));
    f.push(("updated_at", tsv(u)));
    f
}

// ───────────────────────── per-record field projection ─────────────────────────
// The column order only has to agree between `before` and `after` — that is what `changed_from`'s zip
// comparison rests on.

pub fn project(p: &Project) -> Record {
    Record::new(
        "project",
        p.id,
        with_audit(
            vec![
                ("name", tv(&p.name)),
                ("notes", tv(&p.notes)),
                ("color", ov(&p.color)),
                ("icon", ov(&p.icon)),
                ("icon_source", ov(&p.icon_source)),
                ("default_view", tv(p.default_view.as_str())),
                ("archived", bv(p.archived)),
                ("order_key", tv(&p.order_key)),
                ("slug", ov(&p.slug)),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn task(t: &Task) -> Record {
    Record::new(
        "task",
        t.id,
        with_audit(
            vec![
                ("title", tv(&t.title)),
                ("notes", tv(&t.notes)),
                ("subtype", tv(t.subtype.as_str())),
                ("completed_at", tsov(&t.completed_at)),
                ("status", tv(t.status.as_str())),
                ("status_changed_at", tsov(&t.status_changed_at)),
                ("draft", bv(t.draft)),
                ("created_by_kind", kov(&t.created_by_kind)),
                ("assignee_kind", kov(&t.assignee_kind)),
                ("assigned_at", tsov(&t.assigned_at)),
                ("start_on", dov(&t.start.and_then(|s| s.on()))),
                ("due_on", dov(&t.due.and_then(|s| s.on()))),
                ("start_at", tsov(&t.start.and_then(|s| s.at()))),
                ("due_at", tsov(&t.due.and_then(|s| s.at()))),
                ("priority", t.priority.map(|p| tv(p.as_str())).unwrap_or(Value::Null)),
                ("project_id", kv_opt(&t.project_id)),
                ("order_key", ov(&t.order_key)),
                ("at_binding_id", kv_opt(&t.at_binding_id)),
                ("role_id", kv_opt(&t.role_id)),
                ("made_in_run_step_id", kv_opt(&t.made_in_run_step_id)),
            ],
            &t.created_at,
            &t.updated_at,
        ),
    )
}

pub fn dependency(d: &TaskDependency) -> Record {
    Record::new(
        "task_dependency",
        d.id,
        with_audit(
            vec![
                ("task_id", kv(d.task_id)),
                ("blocked_by_id", kv(d.blocked_by_id)),
                ("created_by_kind", kov(&d.created_by_kind)),
                ("established_at", tsov(&d.established_at)),
            ],
            &d.created_at,
            &d.updated_at,
        ),
    )
}

pub fn task_commit(c: &TaskCommit) -> Record {
    Record::new(
        "task_commit",
        c.id,
        with_audit(
            vec![
                ("task_id", kv(c.task_id)),
                ("sha", tv(&c.sha)),
                ("created_by_kind", kov(&c.created_by_kind)),
            ],
            &c.created_at,
            &c.updated_at,
        ),
    )
}

pub fn task_made_in(m: &TaskMadeIn) -> Record {
    Record::new(
        "task_made_in",
        m.id,
        with_audit(
            vec![
                ("task_id", kv(m.task_id)),
                ("pane", tv(&m.pane)),
                ("pane_name", ov(&m.pane_name)),
                ("pane_resume", ov(&m.pane_resume)),
            ],
            &m.created_at,
            &m.updated_at,
        ),
    )
}

pub fn decision_made_in(m: &DecisionMadeIn) -> Record {
    Record::new(
        "decision_made_in",
        m.id,
        with_audit(
            vec![
                ("decision_id", kv(m.decision_id)),
                ("pane", tv(&m.pane)),
                ("pane_name", ov(&m.pane_name)),
                ("pane_resume", ov(&m.pane_resume)),
            ],
            &m.created_at,
            &m.updated_at,
        ),
    )
}

pub fn secret(s: &Secret) -> Record {
    Record::new(
        "secret",
        s.id,
        with_audit(
            vec![
                ("project_id", kv_opt(&s.project_id)),
                ("area", tv(s.area.as_str())),
                ("owner_id", kv_opt(&s.owner_id)),
                ("field_key", tv(&s.field_key)),
                ("value", tv(&s.value)),
            ],
            &s.created_at,
            &s.updated_at,
        ),
    )
}

pub fn notify_target(t: &NotifyTarget) -> Record {
    Record::new(
        "notify_target",
        t.id,
        with_audit(
            vec![
                ("kind", tv(t.kind.as_str())),
                ("name", tv(&t.name)),
                ("is_default", bv(t.is_default)),
                // Mail-mode, and Null on a Slack target — the kind above is what says which.
                ("smtp_host", ov(&t.smtp_host)),
                ("smtp_port", kv_opt(&t.smtp_port)),
                ("smtp_user", ov(&t.smtp_user)),
                ("mail_from", ov(&t.mail_from)),
            ],
            &t.created_at,
            &t.updated_at,
        ),
    )
}

pub fn project_notify(n: &ProjectNotify) -> Record {
    Record::new(
        "project_notify",
        n.id,
        with_audit(
            vec![
                ("project_id", kv(n.project_id)),
                ("enabled", bv(n.enabled)),
                ("mail_to", tv(&n.mail_to)),
            ],
            &n.created_at,
            &n.updated_at,
        ),
    )
}

pub fn project_notify_target(t: &ProjectNotifyTarget) -> Record {
    Record::new(
        "project_notify_target",
        t.id,
        with_audit(
            vec![("project_id", kv(t.project_id)), ("target_id", kv(t.target_id))],
            &t.created_at,
            &t.updated_at,
        ),
    )
}

pub fn project_notify_event(e: &ProjectNotifyEvent) -> Record {
    Record::new(
        "project_notify_event",
        e.id,
        with_audit(
            vec![("project_id", kv(e.project_id)), ("event", tv(&e.event))],
            &e.created_at,
            &e.updated_at,
        ),
    )
}

pub fn decision(d: &Decision) -> Record {
    Record::new(
        "decision",
        d.id,
        with_audit(
            vec![
                ("project_id", kv(d.project_id)),
                ("title", tv(&d.title)),
                ("body", tv(&d.body)),
                ("status", tv(d.status.as_str())),
                ("draft", bv(d.draft)),
                ("status_changed_at", tsov(&d.status_changed_at)),
                ("decided_at", tsov(&d.decided_at)),
                ("decided_by", ov(&d.decided_by)),
            ],
            &d.created_at,
            &d.updated_at,
        ),
    )
}

pub fn decision_edge(e: &DecisionEdge) -> Record {
    Record::new(
        "decision_edge",
        e.id,
        with_audit(
            vec![
                ("decision_id", kv(e.decision_id)),
                ("target_decision_id", kv(e.target_decision_id)),
                ("kind", tv(e.kind.as_str())),
                ("drawn_at", tsov(&e.drawn_at)),
            ],
            &e.created_at,
            &e.updated_at,
        ),
    )
}

pub fn decision_task_link(l: &DecisionTaskLink) -> Record {
    Record::new(
        "decision_task_link",
        l.id,
        with_audit(
            vec![
                ("decision_id", kv(l.decision_id)),
                ("task_id", kv(l.task_id)),
                ("linked_at", tsov(&l.linked_at)),
            ],
            &l.created_at,
            &l.updated_at,
        ),
    )
}

pub fn dimension(d: &Dimension) -> Record {
    Record::new(
        "dimension",
        d.id,
        with_audit(
            vec![
                ("project_id", kv(d.project_id)),
                ("name", tv(&d.name)),
                ("notes", tv(&d.notes)),
                ("cardinality", tv(d.cardinality.as_str())),
                ("ordered", bv(d.ordered)),
                ("role", tv(d.role.as_str())),
                ("show_on_card", bv(d.show_on_card)),
                ("required", bv(d.required)),
                ("applies_to", tv(d.applies_to.as_str())),
                ("sequential", bv(d.sequential)),
                ("order_key", tv(&d.order_key)),
                ("slug", ov(&d.slug)),
            ],
            &d.created_at,
            &d.updated_at,
        ),
    )
}

pub fn dimension_value(v: &DimensionValue) -> Record {
    Record::new(
        "dimension_value",
        v.id,
        with_audit(
            vec![
                ("dimension_id", kv(v.dimension_id)),
                ("name", tv(&v.name)),
                ("order_key", tv(&v.order_key)),
                ("slug", ov(&v.slug)),
                ("start_on", dov(&v.start_on)),
                ("end_on", dov(&v.end_on)),
                ("closed", bv(v.closed)),
                ("closed_changed_at", tsov(&v.closed_changed_at)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn task_dimension_value(v: &TaskDimensionValue) -> Record {
    Record::new(
        "task_dimension_value",
        v.id,
        with_audit(
            vec![
                ("task_id", kv(v.task_id)),
                ("dimension_id", kv(v.dimension_id)),
                ("value_id", kv(v.value_id)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn decision_dimension_value(v: &DecisionDimensionValue) -> Record {
    Record::new(
        "decision_dimension_value",
        v.id,
        with_audit(
            vec![
                ("decision_id", kv(v.decision_id)),
                ("dimension_id", kv(v.dimension_id)),
                ("value_id", kv(v.value_id)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn task_comment(c: &TaskComment) -> Record {
    Record::new(
        "task_comment",
        c.id,
        with_audit(
            vec![
                ("task_id", kv(c.task_id)),
                ("author_kind", kov(&c.author_kind)),
                ("text", tv(&c.text)),
                ("posted_at", tsov(&c.posted_at)),
                ("edited_at", tsov(&c.edited_at)),
                ("automation_run_step_id", kv_opt(&c.automation_run_step_id)),
            ],
            &c.created_at,
            &c.updated_at,
        ),
    )
}

pub fn decision_comment(c: &DecisionComment) -> Record {
    Record::new(
        "decision_comment",
        c.id,
        with_audit(
            vec![
                ("decision_id", kv(c.decision_id)),
                ("author_kind", kov(&c.author_kind)),
                ("text", tv(&c.text)),
                ("edited_at", tsov(&c.edited_at)),
            ],
            &c.created_at,
            &c.updated_at,
        ),
    )
}

pub fn attachment(a: &Attachment) -> Record {
    Record::new(
        "attachment",
        a.id,
        with_audit(
            vec![
                ("target_type", tv(a.target_type.as_str())),
                ("target_id", kv(a.target_id)),
                ("kind", tv(a.kind.as_str())),
                ("blob_hash", ov(&a.blob_hash)),
                ("filename", ov(&a.filename)),
                ("mime", ov(&a.mime)),
                ("size_bytes", a.size_bytes.map(iv).unwrap_or(Value::Null)),
                ("url", ov(&a.url)),
                ("created_by_kind", kov(&a.created_by_kind)),
                ("order_key", tv(&a.order_key)),
            ],
            &a.created_at,
            &a.updated_at,
        ),
    )
}

// ───────────────────────── automation: what is built ─────────────────────────
// The run side's five tables are at the foot of this file, under a heading of their own.

pub fn automation_action(a: &AutomationAction) -> Record {
    Record::new(
        "automation_action",
        a.id,
        with_audit(
            vec![
                ("project_id", kv_opt(&a.project_id)),
                ("name", tv(&a.name)),
                ("note", tv(&a.note)),
                ("entry_step_id", kv_opt(&a.entry_step_id)),
                ("builtin", ov(&a.builtin)),
                ("builtin_dimension_id", kv_opt(&a.builtin_dimension_id)),
                ("builtin_version", a.builtin_version.map(iv).unwrap_or(Value::Null)),
                ("draft", bv(a.draft)),
                ("one_at_a_time", bv(a.one_at_a_time)),
                ("order_key", tv(&a.order_key)),
            ],
            &a.created_at,
            &a.updated_at,
        ),
    )
}

pub fn automation(a: &Automation) -> Record {
    Record::new(
        "automation",
        a.id,
        with_audit(
            vec![
                ("project_id", kv(a.project_id)),
                ("name", tv(&a.name)),
                ("notes", tv(&a.notes)),
                ("archived", bv(a.archived)),
                ("failures_to_kind", a.failures_to.map(|f| tv(f.kind_str())).unwrap_or(Value::Null)),
                ("failures_to_role_id", kv_opt(&a.failures_to.and_then(|f| f.role_id()))),
                ("export_only", bv(a.export_only)),
                ("stopped", bv(a.stopped)),
                ("run_limit", number_opt(a.run_limit)),
                ("prioritized", bv(a.prioritized)),
                ("order_key", tv(&a.order_key)),
            ],
            &a.created_at,
            &a.updated_at,
        ),
    )
}

pub fn automation_failure_value(v: &AutomationFailureValue) -> Record {
    Record::new(
        "automation_failure_value",
        v.id,
        with_audit(
            vec![
                ("automation_id", kv(v.automation_id)),
                ("dimension_id", kv(v.dimension_id)),
                ("value_id", kv(v.value_id)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn automation_trigger_value(v: &AutomationTriggerValue) -> Record {
    Record::new(
        "automation_trigger_value",
        v.id,
        with_audit(
            vec![
                ("trigger_id", kv(v.trigger_id)),
                ("dimension_id", kv(v.dimension_id)),
                ("value_id", kv(v.value_id)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

/// One trigger's own row. The classification of the task it files ([`AutomationTrigger::values`]) is
/// rows of their own ([`automation_trigger_value`]), so it is not here.
pub fn automation_trigger(t: &AutomationTrigger) -> Record {
    let [script_program, script_args, script_timeout_minutes] = script_values(&t.script);
    let [task_script_program, task_script_args, task_script_timeout_minutes] =
        script_values(&t.task.script().cloned());
    let (task_title, task_notes, task_path, task_data, task_files, task_key) = match &t.task {
        TriggerTask::Fixed { title, notes, data, files, key } => (
            tv(title),
            tv(notes),
            Value::Null,
            ov(data),
            match files.is_empty() {
                true => Value::Null,
                false => Value::Text(serde_json::to_string(files).expect("a list of strings is JSON")),
            },
            ov(key),
        ),
        TriggerTask::File { path } => (Value::Null, Value::Null, tv(path), Value::Null, Value::Null, Value::Null),
        TriggerTask::Script { .. } | TriggerTask::Asked => {
            (Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null)
        }
    };
    Record::new(
        "automation_trigger",
        t.id,
        with_audit(
            vec![
                ("automation_id", kv(t.automation_id)),
                ("enabled", bv(t.enabled)),
                ("name", tv(&t.name)),
                ("role_id", kv_opt(&t.role_id)),
                ("when_kind", tv(t.when.kind_str())),
                (
                    "every_minutes",
                    match t.when {
                        TriggerWhen::Every { minutes } => iv(minutes.into()),
                        TriggerWhen::Idle | TriggerWhen::Tasks | TriggerWhen::Script => Value::Null,
                    },
                ),
                ("condition_filter", t.condition.as_ref().map(|c| tv(&c.filter)).unwrap_or(Value::Null)),
                ("condition_below", t.condition.as_ref().map(|c| iv(c.below.into())).unwrap_or(Value::Null)),
                ("script_program", script_program),
                ("script_args", script_args),
                ("script_timeout_minutes", script_timeout_minutes),
                ("task_kind", tv(t.task.kind_str())),
                ("task_title", task_title),
                ("task_notes", task_notes),
                ("task_path", task_path),
                ("task_script_program", task_script_program),
                ("task_script_args", task_script_args),
                ("task_script_timeout_minutes", task_script_timeout_minutes),
                ("next_at", tsv(&t.next_at)),
                ("last_filed_at", tsov(&t.last_filed_at)),
                ("order_key", tv(&t.order_key)),
                ("condition_role_id", kv_opt(&t.condition.as_ref().and_then(|c| c.role_id))),
                ("task_data", task_data),
                ("task_files", task_files),
                ("task_key", task_key),
                ("task_priority", t.priority.map(|p| tv(p.as_str())).unwrap_or(Value::Null)),
                ("refused_at", tsov(&t.last_refused.as_ref().map(|r| r.at))),
                (
                    "refused_why",
                    match &t.last_refused {
                        Some(r) => tv(&serde_json::to_string(&r.why).expect("a refusal is JSON")),
                        None => Value::Null,
                    },
                ),
                ("met_while_held_at", tsov(&t.met_while_held_at)),
                ("at_binding_id", kv_opt(&t.at_binding_id)),
            ],
            &t.created_at,
            &t.updated_at,
        ),
    )
}

pub fn automation_placement(p: &AutomationPlacement) -> Record {
    Record::new(
        "automation_placement",
        p.id,
        with_audit(
            vec![
                ("automation_id", kv(p.automation_id)),
                ("action_id", kv(p.action_id)),
                ("version", p.version.map(iv).unwrap_or(Value::Null)),
                ("order_key", tv(&p.order_key)),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn automation_placement_step(p: &AutomationPlacementStep) -> Record {
    Record::new(
        "automation_placement_step",
        p.id,
        with_audit(
            vec![
                ("placement_id", kv(p.placement_id)),
                ("step_id", kv(p.step_id)),
                ("agent", tv(&p.agent)),
                ("model", ov(&p.model)),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn automation_role(r: &AutomationRole) -> Record {
    Record::new(
        "automation_role",
        r.id,
        with_audit(
            vec![
                ("automation_id", kv(r.automation_id)),
                ("name", tv(&r.name)),
                ("icon", ov(&r.icon)),
                ("entry_placement_id", kv_opt(&r.entry_placement_id)),
                ("agent", ov(&r.agent)),
                ("model", ov(&r.model)),
                ("order_key", tv(&r.order_key)),
                ("headcount", iv(r.headcount.into())),
                ("take_order", tv(r.take_order.as_str())),
                ("starts_by", tv(r.starts_by.as_str())),
                ("priority", number_opt(r.priority)),
            ],
            &r.created_at,
            &r.updated_at,
        ),
    )
}

pub fn automation_action_step(s: &AutomationStep) -> Record {
    let [script_program, script_args, script_timeout_minutes] = script_values(&s.script);
    Record::new(
        "automation_action_step",
        s.id,
        with_audit(
            vec![
                ("action_id", kv(s.action_id)),
                ("name", tv(&s.name)),
                ("prompt", tv(&s.prompt)),
                ("builtin", ov(&s.builtin)),
                ("script_program", script_program),
                ("script_args", script_args),
                ("script_timeout_minutes", script_timeout_minutes),
                ("interactive", bv(s.interactive)),
                ("work_dir_ref", ov(&s.work_dir_ref)),
                ("report_to_task", bv(s.report_to_task)),
                ("show_history", bv(s.show_history)),
                ("show_notes", bv(s.show_notes)),
                ("show_decisions", bv(s.show_decisions)),
                ("show_comments", bv(s.show_comments)),
                ("expected_minutes", s.expected_minutes.map(iv).unwrap_or(Value::Null)),
                ("clean_room", bv(s.clean_room)),
                ("order_key", tv(&s.order_key)),
            ],
            &s.created_at,
            &s.updated_at,
        ),
    )
}

pub fn automation_cfg(c: &AutomationCfg) -> Record {
    Record::new(
        "automation_cfg",
        c.id,
        with_audit(
            vec![
                ("owner_kind", tv(c.owner_kind.as_str())),
                ("owner_id", kv(c.owner_id)),
                ("name", tv(&c.name)),
                ("kind", tv(c.kind.as_str())),
                ("required", bv(c.required)),
                ("options", ov(&c.options)),
                ("value", ov(&c.value)),
                ("order_key", tv(&c.order_key)),
            ],
            &c.created_at,
            &c.updated_at,
        ),
    )
}

pub fn automation_exit(e: &AutomationExit) -> Record {
    Record::new(
        "automation_exit",
        e.id,
        with_audit(
            vec![
                ("owner_kind", tv(e.owner_kind.as_str())),
                ("owner_id", kv(e.owner_id)),
                ("name", tv(&e.name)),
                ("order_key", tv(&e.order_key)),
            ],
            &e.created_at,
            &e.updated_at,
        ),
    )
}

pub fn automation_port(p: &AutomationPort) -> Record {
    Record::new(
        "automation_port",
        p.id,
        with_audit(
            vec![
                ("owner_kind", tv(p.owner_kind.as_str())),
                ("owner_id", kv(p.owner_id)),
                ("direction", tv(p.direction.as_str())),
                ("name", tv(&p.name)),
                ("kind", tv(p.kind.as_str())),
                ("required", bv(p.required)),
                ("order_key", tv(&p.order_key)),
                ("place_at", ov(&p.place_at)),
                ("ext", ov(&p.ext)),
                ("fills", p.fills.map(|f| tv(f.as_str())).unwrap_or(Value::Null)),
                ("room_path", ov(&p.room_path)),
                ("rewrites_kind", p.rewrites.map(|w| tv(w.kind_str())).unwrap_or(Value::Null)),
                ("rewrites_id", kv_opt(&p.rewrites.map(|w| w.id()))),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn automation_step_file(f: &AutomationStepFile) -> Record {
    Record::new(
        "automation_step_file",
        f.id,
        with_audit(
            vec![
                ("step_id", kv(f.step_id)),
                ("name", tv(&f.name)),
                ("path", tv(&f.path)),
                ("room_path", ov(&f.room_path)),
                ("order_key", tv(&f.order_key)),
            ],
            &f.created_at,
            &f.updated_at,
        ),
    )
}

pub fn automation_step_mcp(m: &AutomationStepMcp) -> Record {
    let list = |l: &[String]| tv(&serde_json::to_string(l).expect("a list of strings always serializes"));
    Record::new(
        "automation_step_mcp",
        m.id,
        with_audit(
            vec![
                ("step_id", kv(m.step_id)),
                ("name", tv(&m.name)),
                ("command", tv(&m.command)),
                ("args", list(m.args.as_slice())),
                ("tools", list(m.tools.as_slice())),
                ("order_key", tv(&m.order_key)),
            ],
            &m.created_at,
            &m.updated_at,
        ),
    )
}

pub fn automation_edge(e: &AutomationEdge) -> Record {
    Record::new(
        "automation_edge",
        e.id,
        with_audit(
            vec![
                ("owner_kind", tv(e.owner_kind.as_str())),
                ("owner_id", kv(e.owner_id)),
                ("from_id", kv(e.from_id)),
                ("exit_id", kv(e.exit_id)),
                ("to_id", kv_opt(&e.to_id)),
                ("ends", tv(e.ends.as_str())),
                ("exit_to_id", kv_opt(&e.exit_to_id)),
                ("max_times", e.max_times.map(iv).unwrap_or(Value::Null)),
                ("order_key", tv(&e.order_key)),
            ],
            &e.created_at,
            &e.updated_at,
        ),
    )
}

pub fn automation_wire(w: &AutomationWire) -> Record {
    Record::new(
        "automation_wire",
        w.id,
        with_audit(
            vec![
                ("owner_kind", tv(w.owner_kind.as_str())),
                ("owner_id", kv(w.owner_id)),
                ("from_id", kv(w.from_id)),
                ("from_exit_id", kv_opt(&w.from_exit_id)),
                ("from_port_id", kv(w.from_port_id)),
                ("to_id", kv(w.to_id)),
                ("to_port_id", kv(w.to_port_id)),
            ],
            &w.created_at,
            &w.updated_at,
        ),
    )
}

// ───────────────────────── automation: what ran ─────────────────────────
// All six of the run side's tables — the launch, and the five a run writes. The launch and the first two
// of the five are written when a run is launched; the other three are written as its steps are opened
// and reported on.

pub fn automation_run(r: &AutomationRun) -> Record {
    Record::new(
        "automation_run",
        r.id,
        with_audit(
            vec![
                ("automation_id", kv(r.automation_id)),
                ("project_id", kv(r.project_id)),
                ("status", tv(r.status.as_str())),
                ("pause_requested", bv(r.pause_requested)),
                ("pause_before_next_task", bv(r.pause_before_next_task)),
                ("pause_kind", r.pause_kind.map(|k| tv(k.as_str())).unwrap_or(Value::Null)),
                ("stopped_reason", r.stopped_reason.map(|s| tv(s.as_str())).unwrap_or(Value::Null)),
                ("started_by_kind", kov(&r.started_by_kind)),
                ("started_at", tsov(&r.started_at)),
                ("ended_at", tsov(&r.ended_at)),
                ("acknowledged_at", tsov(&r.acknowledged_at)),
                ("handed_task", ov(&r.handed_task)),
                ("acknowledged_by_kind", kov(&r.acknowledged_by_kind)),
                ("stopped_detail", ov(&r.stopped_detail)),
                ("launch_id", kv_opt(&r.launch_id)),
                ("role_id", kv_opt(&r.role_id)),
                ("start_trigger", ov(&r.start_trigger)),
                ("start_title", ov(&r.start_title)),
                ("start_notes", ov(&r.start_notes)),
                ("start_data", ov(&r.start_data)),
                ("trigger_id", kv_opt(&r.trigger_id)),
                ("incident_task_id", kv_opt(&r.incident_task_id)),
                ("start_key", ov(&r.start_key)),
                ("automation_version", r.automation_version.map(iv).unwrap_or(Value::Null)),
                ("default_agent", ov(&r.default_agent)),
            ],
            &r.created_at,
            &r.updated_at,
        ),
    )
}

pub fn automation_launch(l: &AutomationLaunch) -> Record {
    Record::new(
        "automation_launch",
        l.id,
        with_audit(
            vec![
                ("automation_id", kv(l.automation_id)),
                ("project_id", kv(l.project_id)),
                ("status", tv(l.status.as_str())),
                ("started_by_kind", kov(&l.started_by_kind)),
                ("ended_at", tsov(&l.ended_at)),
                ("run_limit", number_opt(l.run_limit)),
                ("prioritized", bv(l.prioritized)),
            ],
            &l.created_at,
            &l.updated_at,
        ),
    )
}

pub fn automation_pending_start(p: &AutomationPendingStart) -> Record {
    Record::new(
        "automation_pending_start",
        p.id,
        with_audit(
            vec![
                ("automation_id", kv(p.automation_id)),
                ("role_id", kv(p.role_id)),
                ("role_name", tv(&p.role_name)),
                ("trigger_id", kv_opt(&p.trigger_id)),
                ("trigger_name", tv(&p.trigger_name)),
                ("key", ov(&p.key)),
                ("title", ov(&p.title)),
                ("notes", ov(&p.notes)),
                ("data", ov(&p.data)),
                ("run_id", kv_opt(&p.run_id)),
                ("incident_task_id", kv_opt(&p.incident_task_id)),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn automation_trigger_hold(h: &AutomationTriggerHold) -> Record {
    Record::new(
        "automation_trigger_hold",
        h.id,
        with_audit(
            vec![
                ("project_id", kv_opt(&h.project_id)),
                ("held_at", tsv(&h.held_at)),
                ("until", tsov(&h.until)),
                ("held_by_kind", kov(&h.held_by_kind)),
            ],
            &h.created_at,
            &h.updated_at,
        ),
    )
}

pub fn automation_launch_role(l: &AutomationLaunchRole) -> Record {
    Record::new(
        "automation_launch_role",
        l.id,
        with_audit(
            vec![
                ("launch_id", kv(l.launch_id)),
                ("role_id", kv(l.role_id)),
                ("headcount", iv(i64::from(l.headcount))),
                ("held", bv(l.held)),
                ("priority", number_opt(l.priority)),
            ],
            &l.created_at,
            &l.updated_at,
        ),
    )
}

pub fn automation_action_version(v: &AutomationActionVersion) -> Record {
    Record::new(
        "automation_action_version",
        v.id,
        with_audit(
            vec![
                ("action_id", kv(v.action_id)),
                ("version", iv(v.version)),
                ("entry_step_id", kv_opt(&v.entry_step_id)),
                ("steps", tv(&v.steps)),
                ("exits", tv(&v.exits)),
                ("ports", tv(&v.ports)),
                ("cfgs", tv(&v.cfgs)),
                ("edges", tv(&v.edges)),
                ("wires", tv(&v.wires)),
                ("one_at_a_time", bv(v.one_at_a_time)),
                ("files", tv(&v.files)),
                ("mcp", tv(&v.mcp)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn automation_version(v: &AutomationVersion) -> Record {
    Record::new(
        "automation_version",
        v.id,
        with_audit(
            vec![
                ("automation_id", kv(v.automation_id)),
                ("version", iv(v.version)),
                ("placements", tv(&v.placements)),
                ("cfgs", tv(&v.cfgs)),
                ("placement_steps", tv(&v.placement_steps)),
                ("edges", tv(&v.edges)),
                ("wires", tv(&v.wires)),
                ("roles", tv(&v.roles)),
                ("run_limit", number_opt(v.run_limit)),
                ("prioritized", bv(v.prioritized)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

pub fn automation_run_task(t: &AutomationRunTask) -> Record {
    Record::new(
        "automation_run_task",
        t.id,
        with_audit(
            vec![
                ("run_id", kv(t.run_id)),
                ("seq", iv(t.seq)),
                ("task_id", kv_opt(&t.task_id)),
                ("started_at", tsov(&t.started_at)),
                ("ended_at", tsov(&t.ended_at)),
                ("role_id", kv_opt(&t.role_id)),
                ("incident_task_id", kv_opt(&t.incident_task_id)),
                ("seat", t.seat.map(iv).unwrap_or(Value::Null)),
            ],
            &t.created_at,
            &t.updated_at,
        ),
    )
}

pub fn automation_run_pass(p: &AutomationRunPass) -> Record {
    Record::new(
        "automation_run_pass",
        p.id,
        with_audit(
            vec![
                ("run_id", kv(p.run_id)),
                ("run_task_id", kv(p.run_task_id)),
                ("to_role_id", kv_opt(&p.to_role_id)),
                ("task_id", kv_opt(&p.task_id)),
                ("placement_id", kv_opt(&p.placement_id)),
            ],
            &p.created_at,
            &p.updated_at,
        ),
    )
}

pub fn automation_run_step(s: &AutomationRunStep) -> Record {
    Record::new(
        "automation_run_step",
        s.id,
        with_audit(
            vec![
                ("run_id", kv(s.run_id)),
                ("run_task_id", kv_opt(&s.run_task_id)),
                ("seq", iv(s.seq)),
                ("exit_id", kv_opt(&s.exit_id)),
                ("report", tv(&s.report)),
                ("report_withheld", bv(s.report_withheld)),
                ("output_tail", tv(&s.output_tail)),
                ("status", tv(s.status.as_str())),
                ("started_at", tsov(&s.started_at)),
                ("ended_at", tsov(&s.ended_at)),
                ("exit_code", s.exit_code.map(iv).unwrap_or(Value::Null)),
                ("automation_version", s.automation_version.map(iv).unwrap_or(Value::Null)),
                ("placement_id", kv_opt(&s.placement_id)),
                ("step_id", kv_opt(&s.step_id)),
                ("placed", tv(&s.placed)),
                ("room", tv(&s.room)),
            ],
            &s.created_at,
            &s.updated_at,
        ),
    )
}

pub fn automation_run_value(v: &AutomationRunValue) -> Record {
    Record::new(
        "automation_run_value",
        v.id,
        with_audit(
            vec![
                ("run_step_id", kv(v.run_step_id)),
                ("direction", tv(v.direction.as_str())),
                ("exit_id", kv_opt(&v.exit_id)),
                ("port_id", kv(v.port_id)),
                ("kind", tv(v.kind.as_str())),
                ("value", ov(&v.value)),
                ("attachment_id", kv_opt(&v.attachment_id)),
                ("task_id", kv_opt(&v.task_id)),
                ("from_run_step_id", kv_opt(&v.from_run_step_id)),
            ],
            &v.created_at,
            &v.updated_at,
        ),
    )
}

/// Flush a whole [`Database`] into the truth source — **a fixture-only entry point**. The mapping is
/// still the one `Record` projection above: all this does is list *which collections* to flush, and it
/// knows nothing of columns or values. So **a test writes through the same mapping production does**,
/// and a fixture cannot drift away from it. Production writes do not come through here (an op writes one
/// record at a time, through [`crate::ops`]'s `emit_create` / `emit_update`). What needs this is the case
/// where **the model is built first and the reads are then tried against it**: `hydrate`'s round-trip
/// oracle, and the scale seeding (`tests/common`, through `seed_database`) that would be O(N²) if each
/// row went through `ops`. The device-local overview tables (bindings, read receipts, …) are not part of
/// a `Database`, so they are not written — which is why the resulting DB **must never be swapped in as a
/// live truth source**. It writes rows without the activity that says so, so it is `pub(crate)`.
#[cfg_attr(not(any(test, feature = "scale")), allow(dead_code))]
pub(crate) fn put_database(tx: &super::WriteTx<'_>, db: &Database) -> super::Result<()> {
    fn put(tx: &super::WriteTx<'_>, r: Record) -> super::Result<()> {
        tx.put_record(r.dataset, r.id, &r.fields)
    }
    for x in &db.projects {
        put(tx, project(x))?;
    }
    for x in &db.tasks {
        put(tx, task(x))?;
    }
    for x in &db.task_dependencies {
        put(tx, dependency(x))?;
    }
    for x in &db.task_commits {
        put(tx, task_commit(x))?;
    }
    for x in &db.decisions {
        put(tx, decision(x))?;
    }
    for x in &db.decision_edges {
        put(tx, decision_edge(x))?;
    }
    for x in &db.decision_task_links {
        put(tx, decision_task_link(x))?;
    }
    for x in &db.dimensions {
        put(tx, dimension(x))?;
    }
    for x in &db.dimension_values {
        put(tx, dimension_value(x))?;
    }
    for x in &db.task_dimension_values {
        put(tx, task_dimension_value(x))?;
    }
    for x in &db.decision_dimension_values {
        put(tx, decision_dimension_value(x))?;
    }
    for x in &db.task_comments {
        put(tx, task_comment(x))?;
    }
    for x in &db.decision_comments {
        put(tx, decision_comment(x))?;
    }
    for x in &db.attachments {
        put(tx, attachment(x))?;
    }
    // Store-level scalars have no per-record dataset, so they go to the store_meta KV table.
    tx.set_meta(super::META_SCHEMA_VERSION, Some(&db.schema_version))?;
    Ok(())
}

/// Flush `db` into `engine` in one transaction, for the scale seeding outside the crate (`tests/common`,
/// shared by the scale guards and the read-hotpath bench). Only the `scale` feature builds it, and no
/// product build turns that feature on.
#[cfg(feature = "scale")]
#[doc(hidden)]
pub fn seed_database(engine: &super::StoreEngine, db: &Database) -> super::Result<()> {
    let tx = engine.write()?;
    put_database(&tx, db)?;
    tx.commit()
}
