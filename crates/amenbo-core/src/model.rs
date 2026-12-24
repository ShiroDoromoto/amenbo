//! The domain model — the logical schema.
//!
//! The structs in this module are, as written, **the format of the local store**. Every record carries
//! its audit metadata (id / created_at / updated_at). Deletion is physical.
//!

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// A project's default view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    List,
    Board,
    Calendar,
    Timeline,
}

impl View {
    pub fn as_str(&self) -> &'static str {
        match self {
            View::List => "list",
            View::Board => "board",
            View::Calendar => "calendar",
            View::Timeline => "timeline",
        }
    }

    pub fn parse(s: &str) -> Option<View> {
        match s {
            "list" => Some(View::List),
            "board" => Some(View::Board),
            "calendar" => Some(View::Calendar),
            "timeline" => Some(View::Timeline),
            _ => None,
        }
    }
}

/// A task's priority — a fixed enum, not a user-defined scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    pub fn as_str(&self) -> &'static str {
        match self {
            Priority::High => "high",
            Priority::Medium => "medium",
            Priority::Low => "low",
        }
    }

    pub fn parse(s: &str) -> Option<Priority> {
        match s {
            "high" => Some(Priority::High),
            "medium" => Some(Priority::Medium),
            "low" => Some(Priority::Low),
            _ => None,
        }
    }

    /// Sort weight — `high` comes first.
    pub fn rank(&self) -> u8 {
        match self {
            Priority::High => 0,
            Priority::Medium => 1,
            Priority::Low => 2,
        }
    }
}

/// A task's subtype. Classification belongs to a separate entity (the dimension), so all that is left
/// here is `default` / `milestone`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subtype {
    #[default]
    Default,
    Milestone,
}

impl Subtype {
    pub fn as_str(&self) -> &'static str {
        match self {
            Subtype::Default => "default",
            Subtype::Milestone => "milestone",
        }
    }

    pub fn parse(s: &str) -> Option<Subtype> {
        match s {
            "default" => Some(Subtype::Default),
            "milestone" => Some(Subtype::Milestone),
            _ => None,
        }
    }
}

/// A task's status. It is **the authority on completion**: being done is derived from `Done`
/// ([`Task::completed`]), never stored alongside it.
///
/// `Done` and `Rejected` are the two terminals, and the difference between them is whether the work was
/// *carried out* (`AMB-D-397`): a task nobody is going to do ends at `Rejected`, where recording it as
/// `Done` would make the history claim something that never happened and deleting it would take the
/// reasoning away with the row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Todo,
    InProgress,
    Done,
    Blocked,
    /// Considered, and decided against. A terminal that is not an achievement — so `completed_at`, the
    /// day the work was *finished*, stays unset, and when the rejection happened is what
    /// [`Task::status_changed_at`] holds.
    Rejected,
}

impl TaskStatus {
    /// Every status there is, in the order a board reads them. The one place they are enumerated, so a
    /// surface that lists them (the filter grammar an agent reads before it queries) cannot fall behind
    /// the enum.
    pub const ALL: [TaskStatus; 5] = [
        TaskStatus::Todo,
        TaskStatus::InProgress,
        TaskStatus::Done,
        TaskStatus::Blocked,
        TaskStatus::Rejected,
    ];

    /// The **terminals**: the statuses that mean the work is not coming back. Written once here so the
    /// two readings of an ended task cannot drift apart — *closed* is this set, *carried out* is `Done`
    /// alone ([`Task::completed`]).
    pub const CLOSED: [TaskStatus; 2] = [TaskStatus::Done, TaskStatus::Rejected];

    /// Is this task over, whichever way it ended? What a dependency asks before it releases what it was
    /// holding back, and what an "outstanding work" count asks before it counts a task. Not the same
    /// question as [`Task::completed`], which asks whether the work was *carried out*.
    pub fn is_closed(&self) -> bool {
        Self::CLOSED.contains(self)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Todo => "todo",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Done => "done",
            TaskStatus::Blocked => "blocked",
            TaskStatus::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<TaskStatus> {
        match s {
            "todo" => Some(TaskStatus::Todo),
            "in_progress" => Some(TaskStatus::InProgress),
            "done" => Some(TaskStatus::Done),
            "blocked" => Some(TaskStatus::Blocked),
            "rejected" => Some(TaskStatus::Rejected),
            _ => None,
        }
    }
}

/// The facet an action or an attribution belongs to: the human, or the human's AI.
/// It is **a label that assumes an honest actor** — a guardrail against accidents, not a security
/// boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    #[default]
    Human,
    Ai,
}

impl ActorKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ActorKind::Human => "human",
            ActorKind::Ai => "ai",
        }
    }

    pub fn parse(s: &str) -> Option<ActorKind> {
        match s {
            "human" => Some(ActorKind::Human),
            "ai" => Some(ActorKind::Ai),
            _ => None,
        }
    }
}

/// The lifecycle state of a decision record: `Decided`, or `Rejected` — the two ways a decision can
/// end, and there is no third (`AMB-D-918`). Saving one is what decides it (`AMB-D-917`), so there is
/// no stage before the verdict for a status to name: **"still being written" is `Decision::draft`**, a
/// flag beside this one, the shape the task side has carried since `AMB-D-553`.
/// Decisions have no todo/in_progress workflow the way tasks do, and they never show up in a mailbox.
/// **"Superseded" is not a state.** It is a *relationship between decisions* — the `supersedes` edge —
/// and currency is a projection derived from it (`current` = not pointed at by a live `supersedes` edge).
/// Stored as a flag, deleting the superseding decision would strand its target at `superseded` forever: a
/// decision nothing overturns, drifting on as history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    /// Decided. The word `decided_at` / `decided_by` already speak, so the three read as one
    /// (`AMB-D-918`). It is what a decision is from the moment it is recorded; the stamps are filled
    /// in one stage on, where the writing ends.
    #[default]
    Decided,
    /// Rejected — considered, and not adopted.
    Rejected,
}

impl DecisionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DecisionStatus::Decided => "decided",
            DecisionStatus::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<DecisionStatus> {
        match s {
            "decided" => Some(DecisionStatus::Decided),
            "rejected" => Some(DecisionStatus::Rejected),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Project {
    /// Primary key (INTEGER). It stays an integer across every boundary — Rust, TS, `--json`.
    pub id: i64,
    pub name: String,
    pub notes: String,
    pub color: Option<String>,
    /// The image the project shows for itself, as a small `data:image/…` URL — a 96px square PNG,
    /// capped at [`crate::config::AVATAR_MAX_BYTES`]. `None` means the project has none, and the
    /// surfaces fall back to the colour and the first letter of the name. Its original lives in the
    /// blob store, named by [`Project::icon_source`] (`AMB-D-839`).
    #[serde(default)]
    pub icon: Option<String>,
    /// The BLAKE3 hash of the icon's original image in the blob store (`<store>/blobs/<hash>`), kept so
    /// a different size can be baked later without asking the human to choose the file again
    /// (`AMB-D-839`). `None` where there is no icon, or where one was registered without an original.
    /// It moves with [`Project::icon`] and never apart from it — a hash left standing beside another
    /// image's display version would name the wrong original.
    #[serde(default)]
    pub icon_source: Option<String>,
    pub default_view: View,
    pub archived: bool,
    pub order_key: String,
    /// A short human-readable identifier, unique on this device (e.g. "amenbo"). Derived from the name at
    /// creation and immutable thereafter. The primary key (`id`) is the real identifier; the slug is
    /// **corroborating evidence** — an `.amenbo` pointer carries both, and if the slug disagrees with the
    /// one on the project `id` names, we warn that the pointer belongs to a different store.
    #[serde(default)]
    pub slug: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// When a task starts or is due: a calendar day, or an instant (`AMB-D-1082`). A task holds one of the
/// two for each, never both, and nothing reads the columns it is stored in apart from this type — a day
/// is in `start_on` / `due_on`, an instant in `start_at` / `due_at`, and the schema refuses a row that
/// fills both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// A day with no time in it: the reader's own calendar day, the same `2026-10-24` in Tokyo and in
    /// London (`AMB-D-429`).
    Day(NaiveDate),
    /// A moment every reader shares, shown in each reader's own zone.
    At(Timestamp),
}

impl Schedule {
    /// The two columns read back as one value. A row the schema let through holds at most one of them.
    pub fn from_columns(on: Option<NaiveDate>, at: Option<Timestamp>) -> Option<Self> {
        at.map(Schedule::At).or(on.map(Schedule::Day))
    }

    /// What `start_on` / `due_on` holds: the day, when this is one.
    pub fn on(&self) -> Option<NaiveDate> {
        match self {
            Schedule::Day(d) => Some(*d),
            Schedule::At(_) => None,
        }
    }

    /// What `start_at` / `due_at` holds: the instant, when this is one.
    pub fn at(&self) -> Option<Timestamp> {
        match self {
            Schedule::Day(_) => None,
            Schedule::At(t) => Some(*t),
        }
    }

    /// The reader's calendar day this falls on: the day itself, or the day the instant falls on for the
    /// reader ([`Timestamp::local_date`]).
    pub fn day(&self) -> NaiveDate {
        match self {
            Schedule::Day(d) => *d,
            Schedule::At(t) => t.local_date(),
        }
    }

    /// The moment this starts, for weighing one against another: a day begins when it begins for the
    /// reader ([`crate::time::local_day_start_utc`]), and an instant is its own moment (`AMB-D-1082`).
    pub fn begins(&self) -> Timestamp {
        match self {
            Schedule::Day(d) => crate::time::local_day_start_utc(*d),
            Schedule::At(t) => *t,
        }
    }
}

/// How an `Option<Schedule>` is carried through serde: as the two keys of its columns, side by side
/// (`AMB-D-807`). `#[serde(flatten, with = "schedule_wire::start")]` on a field writes `start_on` and
/// `start_at`; `due` writes `due_on` and `due_at`. Both keys are always written, the empty one as
/// `null`, and reading refuses a value that fills both.
pub mod schedule_wire {
    macro_rules! wire {
        ($m:ident, $on:ident, $at:ident) => {
            pub mod $m {
                use chrono::NaiveDate;
                use serde::{Deserialize, Deserializer, Serialize, Serializer};

                use crate::model::Schedule;
                use crate::time::Timestamp;

                #[derive(Serialize, Deserialize)]
                struct Wire {
                    #[serde(default)]
                    $on: Option<NaiveDate>,
                    #[serde(default)]
                    $at: Option<Timestamp>,
                }

                pub fn serialize<S: Serializer>(v: &Option<Schedule>, s: S) -> Result<S::Ok, S::Error> {
                    Wire { $on: v.and_then(|v| v.on()), $at: v.and_then(|v| v.at()) }.serialize(s)
                }

                pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Schedule>, D::Error> {
                    let w = Wire::deserialize(d)?;
                    if w.$on.is_some() && w.$at.is_some() {
                        return Err(serde::de::Error::custom(concat!(
                            "`", stringify!($on), "` and `", stringify!($at), "` cannot both hold a value"
                        )));
                    }
                    Ok(Schedule::from_columns(w.$on, w.$at))
                }
            }
        };
    }

    wire!(start, start_on, start_at);
    wire!(due, due_on, due_at);
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Task {
    /// The primary key, and also the conversational number (displayed as `AMB-T-<n>`). They are one and the
    /// same number — there is no separate `number` field.
    pub id: i64,
    pub title: String,
    pub notes: String,
    pub subtype: Subtype,
    /// When it was completed. Set only while `status == Done`; `None` otherwise. *Whether* a task is done
    /// is derived from `status` ([`Task::completed`]), so this field says only *when*.
    pub completed_at: Option<Timestamp>,
    /// The authority on status, and the single truth about completion. There is no independent `completed`
    /// boolean: being done is derived from `status == Done` ([`Task::completed`]).
    #[serde(default)]
    pub status: TaskStatus,
    /// When the current `status` began — updated **only** on a status change, never on an ordinary field
    /// write (`updated_at` moves on any write, so it cannot answer "when did this status begin"). Because
    /// `in_progress` is exclusive (reserving is a CAS from `todo`), while a task is reserved this holds the
    /// reservation instant, and a reopen re-stamps it to the latest reservation. It is the basis for
    /// judging whether a premise changed *after* a task was reserved (`AMB-D-366`). `None` for a task that
    /// predates the column (an older store never stamped it).
    #[serde(default)]
    pub status_changed_at: Option<Timestamp>,
    /// Is the task still being put together? Creation is two stages, and this is the one it is at
    /// (`AMB-D-552`): `true` while it is being assembled, `false` once the creation was finished. It is a
    /// premise of `ready` and not a sixth status (`AMB-D-553`) — a draft is on the board and in every
    /// listing, it just cannot be reserved (`AMB-D-555`). `false` is what a task from a store that
    /// predates the column means, and it is the truth about it: the build that wrote it had no second
    /// stage to leave it in.
    #[serde(default)]
    pub draft: bool,
    /// The creator's facet. `None` means unknown (older data), which reads as "not authored by the AI".
    #[serde(default)]
    pub created_by_kind: Option<ActorKind>,
    /// The assignee's facet. `ai` means "for this person's AI" (me-ai). In a single local store, an
    /// assignee is one of exactly two facets, human or ai; `None` means unassigned.
    #[serde(default)]
    pub assignee_kind: Option<ActorKind>,
    /// When the present assignee was put on the task — overwritten as the assignee changes, and `None` while
    /// nobody is on it. Assigning the facet already there does not move it. `None` as well for a task
    /// assigned before the column was there whose assignment the activity ledger no longer held.
    #[serde(default)]
    pub assigned_at: Option<Timestamp>,
    /// When it starts, as a day or an instant (`AMB-D-1082`). Carried as the two keys the columns are
    /// named, `start_on` and `start_at`, of which at most one holds a value.
    #[serde(flatten, with = "schedule_wire::start")]
    pub start: Option<Schedule>,
    /// When it is due, the same way: `due_on` and `due_at`.
    #[serde(flatten, with = "schedule_wire::due")]
    pub due: Option<Schedule>,
    pub priority: Option<Priority>,
    /// The project it belongs to. A task lives in exactly one project — it never multi-homes — so
    /// placement is held on the task itself. `None` means unfiled (the inbox).
    #[serde(default)]
    pub project_id: Option<i64>,
    /// Where it sits within its project. `None` when unfiled — the inbox has no ordering.
    #[serde(default)]
    pub order_key: Option<String>,
    /// Which of the project's bound folders this task is worked in (`AMB-D-648`), as the id of the
    /// binding row — never a path, so the folder can be moved or renamed under it. `None` is a task that
    /// names no folder, which is every task unless someone said otherwise: nothing infers a place from
    /// where the task was filed. Having one refuses nothing on its own — no reservation and no worktree
    /// is stopped for it here; it is expressiveness the surfaces around Amenbo may act on.
    #[serde(default)]
    pub at_binding_id: Option<i64>,
    /// The role this task is worked under — one of the roles an automation of the task's own project
    /// defines ([`AutomationRole`]), by its id. It is a field of its own beside the assignee, not a kind
    /// of it: `assignee_kind` says whether a person or an AI holds the task, and handing the task back
    /// to a person writes that and leaves this as it was. Nor is it a classification — no axis carries
    /// it. `None` is a task with no role, which is every task unless someone named one.
    #[serde(default)]
    pub role_id: Option<i64>,
    /// The step execution of an automation run this task was filed in ([`AutomationRunStep`]), by its
    /// id — which run it was is read off that step. `None` is every task filed outside a run. Written at
    /// the create and never rewritten.
    #[serde(default)]
    pub made_in_run_step_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Task {
    /// Is this task done? `status` is the sole source of truth for completion — there is no independent
    /// `completed` boolean, only this derivation of `done ⟺ completed`.
    pub fn completed(&self) -> bool {
        self.status == TaskStatus::Done
    }
}

/// A dependency between two tasks, as an edge object — one edge, one record. `task_id` depends on
/// `blocked_by_id`, i.e. the latter should be done first. The reverse direction (`blocks`) is not stored;
/// it is derived at query time. Removing a dependency deletes the row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskDependency {
    pub id: i64,
    /// The blocked side — this depends on …
    pub task_id: i64,
    /// The blocker — … must be done first.
    pub blocked_by_id: i64,
    /// The creator's facet.
    #[serde(default)]
    pub created_by_kind: Option<ActorKind>,
    /// When this edge was established — what the premise-change judgement dates it by (`AMB-D-372`).
    /// Stamped once when the edge is drawn and never rewritten; `created_at` records the same instant but
    /// is a record column, so it takes no part in the judgement. `None` only on a row that predates the
    /// column and was never backfilled — read as "not after the status clock", i.e. no premise change.
    #[serde(default)]
    pub established_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A git commit SHA recorded against a task — one row, one commit (a task carries many). Amenbo keeps the
/// SHA as an opaque string: it never reads git, verifies the commit exists, or knows which forge it lives
/// on. It is the anchor from history back to a task: a public commit carries no store-local reference, so
/// the chain can only be drawn on the task side. `sha` is the full-length lower-case hex the ops layer
/// admits at the door (40 hex = SHA-1, 64 = SHA-256); short forms and refs are refused before they land.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskCommit {
    pub id: i64,
    /// The task this commit belongs to.
    pub task_id: i64,
    /// The full commit SHA, lower-case hex.
    pub sha: String,
    /// The creator's facet. `None` reads as human (older data).
    #[serde(default)]
    pub created_by_kind: Option<ActorKind>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The session a task was made in (`AMB-D-897`) — one row a task, and none for a task made outside the
/// talk window.
///
/// **It names the pane, not the terminal.** A terminal is a process and ends with it; the pane it was
/// drawn in outlives every terminal opened there, so the pane is the thing a reader can still be taken
/// back to ([`crate::session::PANE_VAR`]).
///
/// The three are read in turn, and each answers where the one before it cannot: the pane while it is
/// open, the handle where it has been closed but the conversation is still there, and the name where
/// neither can be reached — which is the question this was raised for ("which session made this?"),
/// answerable even when nothing can be opened.
///
/// **No road out carries it** ([`crate::export::WITHHELD_ON_THE_WAY_OUT`]): a pane is this machine's,
/// and on another device there is nothing here to open.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskMadeIn {
    pub id: i64,
    /// The task this was made in the course of.
    pub task_id: i64,
    /// The id of the pane it was made in ([`crate::frames::SavedPane::id`]).
    pub pane: String,
    /// What that pane was called at the time, or `None` for a pane nobody had named.
    #[serde(default)]
    pub pane_name: Option<String>,
    /// The handle that pane's provider is resumed from ([`crate::frames::SavedPane::resume`]), or
    /// `None` for a pane there was no way back into.
    #[serde(default)]
    pub pane_resume: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The decision's side of [`TaskMadeIn`] — same three values, its own table, for the reason
/// [`DecisionComment`] is a table of its own beside [`TaskComment`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecisionMadeIn {
    pub id: i64,
    /// The decision this was made in the course of.
    pub decision_id: i64,
    /// The id of the pane it was made in ([`crate::frames::SavedPane::id`]).
    pub pane: String,
    /// What that pane was called at the time, or `None` for a pane nobody had named.
    #[serde(default)]
    pub pane_name: Option<String>,
    /// The handle that pane's provider is resumed from, or `None` for a pane there was no way back
    /// into.
    #[serde(default)]
    pub pane_resume: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Which of Amenbo's own features a [`Secret`] belongs to (`AMB-D-884`). Closed, because the features
/// that hold a credential are the body's own and are added one deliberate step at a time — a new one
/// widens this and the column's `CHECK` together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretArea {
    /// A notification target's connection — a Slack webhook, an SMTP password (`AMB-D-885`).
    #[default]
    Notify,
    /// The Viewer's server: the token it is reached with, the key its rows are sealed with
    /// (`AMB-D-886`).
    Viewer,
}

impl SecretArea {
    pub fn as_str(&self) -> &'static str {
        match self {
            SecretArea::Notify => "notify",
            SecretArea::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<SecretArea> {
        match s {
            "notify" => Some(SecretArea::Notify),
            "viewer" => Some(SecretArea::Viewer),
            _ => None,
        }
    }
}

/// **A secret one of Amenbo's own features holds, at one layer** (`AMB-D-884`). The body had no place for
/// a credential until this: `config.json` holds none by its own account, and the features that needed one
/// were plugins then, keeping theirs in a table of the mechanism's, which went with it.
///
/// A table of its own rather than a flag on a settings row: an exclusion
/// stated once, about a whole table, holds for the path nobody remembered to teach. It is named in
/// [`crate::export::WITHHELD_ON_THE_WAY_OUT`], so no road out of the store carries it; a backup does,
/// copying the file whole, because that road leads back to the same person's own machine.
///
/// The value is never handed to a face. A screen asks whether a field is set and stops there; the
/// plaintext is read at the moment the feature connects.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Secret {
    pub id: i64,
    /// The project this secret belongs to, or `None` for the device row. Both layers are real here: a
    /// notification target and the Viewer are the device's, and a project may still hold one of its own.
    pub project_id: Option<i64>,
    /// Which feature holds it.
    pub area: SecretArea,
    /// The row inside that area the secret hangs off — a notification target's id — or `None` where the
    /// area itself holds it (the Viewer's keys hang off no row). Polymorphic: which table it names is
    /// `area`'s to say, so no constraint holds it and the delete op sweeps it.
    #[serde(default)]
    pub owner_id: Option<i64>,
    /// The field's key (spelled out because `key` is a SQLite keyword).
    pub field_key: String,
    /// The secret value, in plaintext — at-rest secrecy is the OS's full-disk encryption, the same
    /// delegation the truth source itself makes.
    pub value: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **What a notification is carried by** (`AMB-D-885`) — the kind a [`NotifyTarget`] is. It decides which
/// of the target's connection columns mean anything, and which credential the target keeps in [`Secret`].
/// Closed, because a new kind is a deliberate step: it widens this, the column's `CHECK`, and the shelf's
/// colour and glyph together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyKind {
    /// A Slack channel, reached by an incoming webhook. The URL *is* the channel, so it is the whole
    /// connection — and a credential, so it is held in `secret` under
    /// [`NotifyTarget::SLACK_WEBHOOK_URL`] rather than on the row.
    #[default]
    Slack,
    /// An SMTP relay. Server, port, account and sender sit on the row; only the password is held in
    /// `secret` ([`NotifyTarget::SMTP_PASSWORD`]).
    Mail,
}

impl NotifyKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            NotifyKind::Slack => "slack",
            NotifyKind::Mail => "mail",
        }
    }

    pub fn parse(s: &str) -> Option<NotifyKind> {
        match s {
            "slack" => Some(NotifyKind::Slack),
            "mail" => Some(NotifyKind::Mail),
            _ => None,
        }
    }
}

/// **One connection this device can send a notification through, under a name** (`AMB-D-885`).
///
/// It belongs to the device and to no project. A webhook is written here once and every project that
/// wants it **selects** it ([`ProjectNotifyTarget`]), so a URL that changes is one edit rather than one
/// per project. The shape that was turned down is a device default each project overrides: that gives
/// every field an inherited/overridden state of its own, and reading where a project's notifications
/// actually go then takes two screens.
///
/// **The credential is not on this row.** A Slack target's webhook URL and a mail target's SMTP password
/// are [`Secret`] rows addressed `(None, SecretArea::Notify, Some(id), field_key)` — the table no road
/// out of the store walks. What stays here is what a screen may draw: the kind, the name, and the parts
/// of a mail connection that are not a password.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NotifyTarget {
    pub id: i64,
    /// What carries the message — and which of the columns below mean anything.
    pub kind: NotifyKind,
    /// The name the person gave it. This is how a project's screen offers it, so it is the target's
    /// whole identity there: two Slack webhooks are told apart by nothing else.
    pub name: String,
    /// Is this the target a newly created project starts out pointing at? At most one row holds it
    /// ([`crate::ops::notify`] moves the mark rather than raising a second). Not an inherited value: it
    /// decides where a project **starts**, and from then on the project's own selection is the whole
    /// answer — which is what keeps "default" from becoming a tier.
    pub is_default: bool,
    /// The relay a mail target hands the message to. `None` on a Slack target, which has no such field
    /// at all — the two kinds share this table the way `attachment`'s two modes share theirs.
    pub smtp_host: Option<String>,
    /// The port that relay listens on (587 on nearly every provider). Mail-mode.
    pub smtp_port: Option<i64>,
    /// The account to authenticate as, written out in full. Mail-mode; empty where the relay asks for
    /// neither account nor password.
    pub smtp_user: Option<String>,
    /// The address the message is sent from. Mail-mode; empty falls back to the account, which is what
    /// most providers will accept.
    pub mail_from: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl NotifyTarget {
    /// The `secret` field key a Slack target's incoming-webhook URL is held under.
    pub const SLACK_WEBHOOK_URL: &'static str = "webhook_url";
    /// The `secret` field key a mail target's SMTP password is held under.
    pub const SMTP_PASSWORD: &'static str = "smtp_password";
}

/// **One project's notification row** (`AMB-D-885`): whether it notifies at all, and where its mail is
/// addressed. Which targets carry it is [`ProjectNotifyTarget`] and what it reports is
/// [`ProjectNotifyEvent`] — both sets rather than columns, so one project reaches a Slack channel and an
/// inbox at once, which the per-carrier shape could not write.
///
/// **`enabled` is not "is a target selected".** They are deliberately apart: someone going away for a
/// fortnight stops the notifications with one switch and finds the settings still standing on the way
/// back. And it is one switch rather than two steps: a feature of the body runs nobody else's code, so
/// there is no consent for a second switch to be (`AMB-D-434`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectNotify {
    pub id: i64,
    pub project_id: i64,
    /// Does this project notify? Off keeps the targets and the events where they are.
    pub enabled: bool,
    /// Where a mail target's message is addressed — several addresses on one line, separated by commas,
    /// as the person typed them. Empty falls back to the target's own account.
    ///
    /// The project's and not the target's, because it answers **who is told**, which is this project's
    /// business, while the target answers what carries it. It is also the one field here a kind decides
    /// the meaning of: a project with no mail target among its selection has no use for it.
    pub mail_to: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **A target this project's notifications are carried by** (`AMB-D-885`) — one row per
/// `(project, target)`. A set and not a column: `AMB-D-885` keeps Slack and mail in one feature, and the
/// thing that makes them one is that a project answers "where" with as many targets as it likes.
///
/// It names the project directly rather than the [`ProjectNotify`] row, as [`ProjectNotifyEvent`] does:
/// all three hang off the project, so deleting one takes all three the same way and no order between
/// them has to be remembered.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectNotifyTarget {
    pub id: i64,
    pub project_id: i64,
    /// The [`NotifyTarget`] that carries it.
    pub target_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **An event this project reports** (`AMB-D-885`) — one row per `(project, event)`, naming one of the
/// thirteen in [`crate::lifecycle::V1_EVENTS`] that say what happened. Six of them are what a
/// project starts with (`AMB-D-714`).
///
/// `store.changed` is not among the thirteen and is refused here: it says only that *something* moved,
/// which is a signal for a mirror to re-read on and nothing a person can be told.
///
/// **No rows is an answer**, not an unset: the [`ProjectNotify`] row's existence is what says the
/// project has been set up, so a project that ticked every box off reports nothing and stays on.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectNotifyEvent {
    pub id: i64,
    pub project_id: i64,
    /// The event's name, as [`crate::lifecycle::name`] spells it (`task.done`). Text rather than a
    /// fourth copy of the catalog: the names are one versioned set that belongs to `plugin_payload`, the
    /// column's `CHECK` states which of them this column admits, and `ops::notify` holds the two to each
    /// other.
    pub event: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A decision — a premise that holds now, settled with the human — as a first-class entity that sits
/// beside Task, under Project. Its body is edited in place, while it is still being written and after it
/// is settled alike; what an edit cannot do is overturn, and a conclusion that changes is a new decision
/// that `supersedes` this one (`AMB-D-363`). It carries a status of its own ([`DecisionStatus`]) and, while
/// the writing is still open, a `draft` flag — but no mailbox workflow, so decisions never clutter a task
/// list. Their numbers are a global sequence in a space of their own, separate from tasks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Decision {
    /// The primary key, and also the decision number (displayed as `AMB-D-<n>` — a number space separate from
    /// tasks').
    pub id: i64,
    /// The project it lives under. Decisions do not multi-home: one decision, one project.
    pub project_id: i64,
    pub title: String,
    /// The decision itself: the conclusion and the grounds for it. Distil rather than transcribe — the raw
    /// discussion does not belong here, and watch for PII on the way in.
    pub body: String,
    /// Lifecycle state.
    #[serde(default)]
    pub status: DecisionStatus,
    /// Is the decision still being written? A premise of `ready` on the tasks that rest on it, and a
    /// flag rather than a status for the reason [`Task::draft`] is one (`AMB-D-553`, `AMB-D-918`): a
    /// decision half-written is visible everywhere, and what it cannot do is hold a reserve open.
    /// `false` is "the writing is finished", which is what every decision in a store older than the
    /// column means.
    #[serde(default)]
    pub draft: bool,
    /// When the decision last moved between settled and unsettled — stamped by the four routes that move
    /// it (recording it, ending the writing, rejecting, reopening) and never by an ordinary edit: a body
    /// rewritten in place moves `updated_at` and leaves this still answering "when did this decision last
    /// change what it is". The symmetric twin of [`Task::status_changed_at`], and the far side of the
    /// comparison that says a premise came back open *after* a task was reserved (`AMB-D-373`).
    ///
    /// **It outlived the column's name.** Ending the writing and reopening move `draft` rather than
    /// `status` (`AMB-D-918`), and they are exactly the two the reopen axis has to date, so they keep
    /// stamping it. Reading it as "when `status` last changed" would leave that axis deaf.
    ///
    /// Not `decided_at`: that one is the moment of *settling* and is cleared by a reopen, so it cannot
    /// answer for a decision that is being written again — which is the one state the reopen axis judges.
    /// `None` only for a decision no migration reached (every existing row was backfilled).
    #[serde(default)]
    pub status_changed_at: Option<Timestamp>,
    /// When the writing ended and the decision was settled — unset while it is still being written, and
    /// cleared again by a reopen.
    #[serde(default)]
    pub decided_at: Option<Timestamp>,
    /// The decider token, for display.
    #[serde(default)]
    pub decided_by: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The kind of an edge between decisions. The variants are cut by **behaviour** — what this edge tells
/// you to do with the older decision from now on — not by taxonomy. All three sit on one axis, "how to
/// read it": don't read it any more (`Supersedes`), read it together with this one (`Amends`), read it
/// first (`BuildsOn`). A generic `related` edge would change nothing about how the target is read, so it
/// has no place on that axis — which is why there isn't one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionEdgeKind {
    /// Consigns the target to history: it stops being current, and is greyed out.
    #[default]
    Supersedes,
    /// Partially revises the target. The target **stays current**, and the two are read together.
    Amends,
    /// **Builds on** the target. It changes neither the target's currency nor how it is read; it supplies
    /// only the **reading order** (read that one first) and the **blast radius of overturning it** (the
    /// reverse lookup: the decisions that need revisiting if this one falls). `Supersedes` and `Amends`
    /// both imply it, so it is never laid on top of either for the same pair.
    BuildsOn,
}

impl DecisionEdgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            DecisionEdgeKind::Supersedes => "supersedes",
            DecisionEdgeKind::Amends => "amends",
            DecisionEdgeKind::BuildsOn => "builds_on",
        }
    }

    pub fn parse(s: &str) -> Option<DecisionEdgeKind> {
        match s {
            "supersedes" => Some(DecisionEdgeKind::Supersedes),
            "amends" => Some(DecisionEdgeKind::Amends),
            "builds_on" => Some(DecisionEdgeKind::BuildsOn),
            _ => None,
        }
    }
}

/// A decision → decision edge. One edge, one record (the same shape as `TaskDependency`), so a single
/// decision can point at **several** older ones, per kind — the edges form a DAG. The direction is always
/// new → old: `decision_id` is the side that drew the edge, `target_decision_id` the older side it points
/// at, and the older row is never rewritten (the reverse lookup, "who overturned me?", is derived from the
/// index on `target_decision_id`). A pair can carry only one kind (`decision_edge_pair` UNIQUE):
/// supersedes and amends contradict each
/// other, and builds_on is implied by both, so stacking it adds nothing. Removing an edge deletes the row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecisionEdge {
    pub id: i64,
    /// The side that drew the edge — the newer decision.
    pub decision_id: i64,
    /// The side pointed at — the older decision.
    pub target_decision_id: i64,
    pub kind: DecisionEdgeKind,
    /// When the edge came to carry its current `kind` — the third premise-change intent column, beside
    /// [`TaskDependency::established_at`] and [`DecisionTaskLink::linked_at`] (`AMB-D-372`). What dates a
    /// supersession, the target's row being left alone by it (`AMB-D-373`).
    #[serde(default)]
    pub drawn_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A bidirectional link between a decision and a task. One link, one record (the same shape as
/// `TaskDependency`). It is many-to-many and cheap to traverse either way — the implementation tasks a
/// decision spawned, and the decision that motivated a task — because the SQLite truth source can just
/// join. Removing a link deletes the row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecisionTaskLink {
    pub id: i64,
    pub decision_id: i64,
    pub task_id: i64,
    /// When the link was drawn — the twin of [`TaskDependency::established_at`], and what dates a linked
    /// decision for the premise-change judgement (`AMB-D-372`).
    #[serde(default)]
    pub linked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

// ───────────────────────── the unified dimension model ─────────────────────────
// Every axis a task can be classified along — phase, category, whatever the user invents — goes through
// one mechanism: the Dimension.

/// How many values of an axis one record may hold — the axis's own answer, like `show_on_card` and
/// `required` (`AMB-D-826`). `Single` constrains `(task, dimension)` to one row and is where every axis
/// starts and where every axis an upgrade brings in stays; `Multi` lets one record answer the axis with
/// several of its values, so a record that genuinely spans a set of them is filed under all of them
/// rather than under a representative one.
///
/// **`Multi` and `role: TimeAxis` do not go together.** A time axis resolves the "current era" to a
/// single value ([`crate::store_engine::read::current_time_axis_value`]) and writes that one onto a new
/// record; belonging to several eras leaves both halves of that undefined. `ops::dimension` refuses the
/// pair at both doors it can be built through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionCardinality {
    #[default]
    Single,
    Multi,
}

impl DimensionCardinality {
    pub fn as_str(&self) -> &'static str {
        match self {
            DimensionCardinality::Single => "single",
            DimensionCardinality::Multi => "multi",
        }
    }

    pub fn parse(s: &str) -> Option<DimensionCardinality> {
        match s {
            "single" => Some(DimensionCardinality::Single),
            "multi" => Some(DimensionCardinality::Multi),
            _ => None,
        }
    }
}

/// A dimension's role. `TimeAxis` nominates this dimension as the project's axis of time, which is what
/// earns it special treatment in the views' filter affordances. The user is free to call that axis
/// "phase", or "sprint", or anything else — the role is the engine's vocabulary, the name is data. The
/// mechanism is identical to every other axis; only this flag is added.
///
/// `Closable` nominates an axis whose values can be **closed**: a value nobody is to be filed under any
/// more, which stays where it is and keeps every record already filed under it (`AMB-D-829`). Without
/// it the only way to retire a value is to delete it, and that takes the classification with it — what
/// was filed under a finished release stops being findable at all. The flag is on the axis rather than
/// on the value because closing means something on the axis that keeps raising values and retiring them
/// (a release, a theme) and nothing on the one whose values are the vocabulary itself.
///
/// **One axis holds one role.** An axis is either the time axis or the closable one, and the two say
/// different things about what its values are: a time axis retires a value by its period running out,
/// which is the very thing `DimensionValue::covers` reads, so it needs no second way of saying the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionRole {
    #[default]
    None,
    TimeAxis,
    Closable,
}

impl DimensionRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            DimensionRole::None => "none",
            DimensionRole::TimeAxis => "time_axis",
            DimensionRole::Closable => "closable",
        }
    }

    pub fn parse(s: &str) -> Option<DimensionRole> {
        match s {
            "none" => Some(DimensionRole::None),
            "time_axis" => Some(DimensionRole::TimeAxis),
            "closable" => Some(DimensionRole::Closable),
            _ => None,
        }
    }
}

/// What a classification axis is allowed to classify: tasks, decisions, or both (`AMB-D-789`). An axis
/// is one mechanism serving two entities, and until this column existed it served them both whether or
/// not that made sense — a project's "occupancy" axis is an exclusive lane on a real device, and a
/// decision record occupies no device, yet opening one offered the choice. The values are shared either
/// way: narrowing an axis says where it *means* something, never which values it holds.
///
/// `Both` is the default, and deliberately the wide side — the opposite of `show_on_card` and
/// `required`, which start `false`. Those widen into crowding; this one, started narrow, would betray
/// the plain expectation that an axis somebody raised applies where they raise it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionAppliesTo {
    Task,
    Decision,
    #[default]
    Both,
}

impl DimensionAppliesTo {
    pub fn as_str(&self) -> &'static str {
        match self {
            DimensionAppliesTo::Task => "task",
            DimensionAppliesTo::Decision => "decision",
            DimensionAppliesTo::Both => "both",
        }
    }

    pub fn parse(s: &str) -> Option<DimensionAppliesTo> {
        match s {
            "task" => Some(DimensionAppliesTo::Task),
            "decision" => Some(DimensionAppliesTo::Decision),
            "both" => Some(DimensionAppliesTo::Both),
            _ => None,
        }
    }

    /// Does this axis mean anything on a task?
    pub fn on_task(&self) -> bool {
        matches!(self, DimensionAppliesTo::Task | DimensionAppliesTo::Both)
    }

    /// Does this axis mean anything on a decision?
    pub fn on_decision(&self) -> bool {
        matches!(self, DimensionAppliesTo::Decision | DimensionAppliesTo::Both)
    }
}

/// Which of the two classified entities a question is being asked about — the side an axis has to
/// classify to mean anything there (`AMB-D-789`). The same two words as [`DimensionAppliesTo`]'s narrow
/// arms, kept a type apart because this one has no `Both`: a listing, a filter or a page is always read
/// on exactly one side, and it is the axis, never the reader, that gets to say "both".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassifiedSide {
    Task,
    Decision,
}

impl ClassifiedSide {
    /// The `applies_to` values an axis may carry and still classify this side.
    pub fn accepted(self) -> [DimensionAppliesTo; 2] {
        match self {
            ClassifiedSide::Task => [DimensionAppliesTo::Task, DimensionAppliesTo::Both],
            ClassifiedSide::Decision => [DimensionAppliesTo::Decision, DimensionAppliesTo::Both],
        }
    }

    /// What a refusal calls the records on this side ("does not classify decisions").
    pub fn plural(self) -> &'static str {
        match self {
            ClassifiedSide::Task => "tasks",
            ClassifiedSide::Decision => "decisions",
        }
    }
}

/// The classification axis itself — one "column". Scoped to a project; its set of values lives in
/// [`DimensionValue`], its assignments to tasks in [`TaskDimensionValue`] and its assignments to
/// decisions in [`DecisionDimensionValue`]. Categories, phases and any
/// axis a user invents all fold into this one mechanism. Every dimension is a plain, user-editable
/// classification axis: there are no built-in fixed axes and no locked values (status and priority are
/// first-class task attributes instead, not dimensions). `order_key` is where the dimension itself sits in
/// the display order; `ordered` says whether its **values** have an order (if they do, their `order_key`
/// is what sorts them).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Dimension {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    /// Free-form description (Markdown).
    #[serde(default)]
    pub notes: String,
    pub cardinality: DimensionCardinality,
    /// Do the values have an order? If so they sort by their `order_key`; if not, they are an unordered
    /// set.
    pub ordered: bool,
    pub role: DimensionRole,
    /// Does a task's value on this axis belong on its card? The axis holds the answer, not the device
    /// looking at it (`AMB-D-651`): which axes a board shows is a reading of the project that whoever
    /// raised the axis settles, so every face and every machine gets the same one. `false` is where an
    /// axis starts and where every axis an upgrade brings in stays, so the cards keep the surface
    /// `AMB-D-40` drew until somebody names an axis to widen it (`AMB-D-650`).
    #[serde(default)]
    pub show_on_card: bool,
    /// Does this axis refuse to be left empty? A task carrying no value here cannot have its creation
    /// finished (`AMB-D-734`): a task that was never classified is one nobody can hand to a release
    /// later, so the axis's raiser gets to say the axis has to be answered. It is the axis's own answer,
    /// like `show_on_card`, and it bites at one point only — `ops::task::finish_creating`. It is
    /// deliberately **not** a `ready` premise: raising the flag would otherwise drop every task already
    /// filed to `ready:no` in one stroke, and a flag that can be raised at any time must not be able to
    /// stop the whole backlog. `false` is where an axis starts and where every axis an upgrade brings in
    /// stays.
    #[serde(default)]
    pub required: bool,
    /// Which side of the store this axis classifies (`AMB-D-789`). `Both` is where every axis starts and
    /// where every axis an upgrade brings in stays, so nothing an existing store classified changes
    /// meaning. Narrowing "both → one side" leaves the assignments already made on the other side in
    /// place; they simply stop meaning anything, the way a time axis's dates do once `role` goes back to
    /// `None`.
    #[serde(default)]
    pub applies_to: DimensionAppliesTo,
    /// Does a task on this axis wait for the values ordered before its own (`AMB-D-990`)? Set, a task
    /// is not ready while any value ahead of its value in the order is still open — the order is read
    /// as the one run of stages the whole axis moves through, and closing a value is a person saying a
    /// stage is over. It is the axis's own answer, like `required`, and only an axis on which the
    /// reading holds may carry it: ordered, closable, single-select, and classifying tasks
    /// (`ops::dimension` holds those four while it is set). `false` is where an axis starts and where
    /// every axis an upgrade brings in stays, since order and closing alone do not say the values are
    /// stages — a client axis is ordered and closable, and its values run side by side.
    #[serde(default)]
    pub sequential: bool,
    /// The axis's readable, stable key — what names it **outside** Amenbo (`AMB-D-735`). The id is the
    /// real identifier; the slug is the one that can be read and typed where the id cannot be and the
    /// display name (Japanese, spaces and all) may not go. Unique within the project. `None` is only
    /// what a store written before the column says, and what a row holds for the instant between being
    /// created and being filled: every saved row carries one, and it is `ops::dimension` that holds
    /// that true, not the table.
    #[serde(default)]
    pub slug: Option<String>,
    /// Where the dimension itself sits in the display order.
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One value a dimension can take (say, "bug" on a category axis). On an ordered dimension `order_key` is
/// what sorts them; on an unordered one it is carried only as a stable key. `start_on` / `end_on` are the
/// **payload of the `DimensionRole::TimeAxis` role** — when the period this
/// value names begins and ends. The physical columns exist on every value, but their meaning, their
/// editability, and the resolution of "the current period" apply only to values on a time_axis dimension;
/// the layers above (ops / CLI / GUI) are the gatekeepers. They are held independently of `cardinality`
/// and `ordered`, so overlapping time axes (campaign-style) can reuse the same columns. This is a
/// different layer from [`Dimension::role`], which is the nomination flag — do not conflate the two.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DimensionValue {
    pub id: i64,
    pub dimension_id: i64,
    pub name: String,
    /// The value's readable, stable key — [`Dimension::slug`]'s counterpart, unique within the axis
    /// (`AMB-D-735`). It is what a caller outside Amenbo names this value by: a theme's branch, a
    /// release's folder, anything that has to spell a classification and cannot spell `AMB-DIMV-46`.
    #[serde(default)]
    pub slug: Option<String>,
    pub order_key: String,
    /// First day of the period, inclusive. `None` means the start is open.
    #[serde(default)]
    pub start_on: Option<NaiveDate>,
    /// Last day of the period, inclusive. `None` means "ongoing" — an open end.
    #[serde(default)]
    pub end_on: Option<NaiveDate>,
    /// Is this value closed — retired from the choices a record is newly filed under, while everything
    /// already filed under it stays (`AMB-D-829`)? It is the **payload of the
    /// [`DimensionRole::Closable`] role**, the way `start_on` / `end_on` are the time axis's: the column
    /// is on every value, and closing one is refused unless its axis carries the role
    /// (`ops::dimension::value_set_closed`). Reopening is free on any axis, so an axis that loses the
    /// role never strands a value nobody can bring back.
    ///
    /// A closed value keeps its id, its name, its key and its place in the order — reopening it has to
    /// find all four where they were, and a filter naming it goes on resolving, which is the whole point
    /// of closing rather than deleting. What it stops doing is taking new records:
    /// `ops::dimension::set` and its decision twin refuse it, and the guards that ask whether an axis
    /// still offers anything count the open values alone.
    ///
    /// `false` is where every value starts and where every value an upgrade brings in stays.
    #[serde(default)]
    pub closed: bool,
    /// When [`closed`](Self::closed) last flipped, one way or the other — stamped by
    /// `ops::dimension::value_set_closed` when the move changes something, and by nothing else: a rename or
    /// a reorder moves `updated_at` and leaves this alone. It is the value's side of the comparison that
    /// says a value ordered before a task's own came back open **after** the task was reserved
    /// (`AMB-D-990`, `AMB-D-366`) — the twin of [`Decision::status_changed_at`] on the reopen axis.
    ///
    /// `None` where no close or reopen has happened since the column arrived, which reads as predating
    /// every reservation: an undatable reopen errs quiet, as every other premise does.
    #[serde(default)]
    pub closed_changed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl DimensionValue {
    /// Does `date` fall inside this value's period `[start_on, end_on]`, both ends inclusive? An open end
    /// is unbounded — a `None` side is always satisfied. Both ends `None` means the period was never set,
    /// and that covers **no** date at all: "the current period" has to resolve to exactly one of the values
    /// that actually drew a window, and letting the window-less ones match would empty the window of
    /// meaning.
    pub fn covers(&self, date: NaiveDate) -> bool {
        if self.start_on.is_none() && self.end_on.is_none() {
            return false;
        }
        self.start_on.is_none_or(|s| s <= date) && self.end_on.is_none_or(|e| date <= e)
    }
}

/// The assignment of a dimension value to a task — the join record. `dimension_id` is denormalised onto
/// it so that ops and reads can hold a single-select axis to its `(task, dimension)` one row, sweep a
/// multi-select one's rows together (`AMB-D-826`), and filter on an axis directly, without joining
/// through to the value. Removing an assignment deletes the row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskDimensionValue {
    pub id: i64,
    pub task_id: i64,
    pub dimension_id: i64,
    pub value_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The assignment of a dimension value to a **decision** — the task join record's twin (`AMB-D-781`).
/// Same shape and same denormalised `dimension_id`, and the values it names are the axis's own: a
/// decision is classified along the axes the project already has, never along a set raised for
/// decisions. A separate table rather than a `target_type` column on [`TaskDimensionValue`], for the
/// reason `decision_comment` is separate from `task_comment` — each end keeps a real foreign key.
/// Removing an assignment deletes the row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecisionDimensionValue {
    pub id: i64,
    pub decision_id: i64,
    pub dimension_id: i64,
    pub value_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A durable comment. It is durable, human-authored data, so it gets a table of its own, `task_comment`
/// (the `task_` prefix is what distinguishes it from `decision_comment` and the like). A comment is always
/// addressed to a task and always has a body. The other half of the timeline — the system events — exists
/// as no row at all: those live only in the ledger file ([`crate::activity_log`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskComment {
    pub id: i64,
    pub task_id: i64,
    /// The author's facet. `None` reads as human (older data).
    #[serde(default)]
    pub author_kind: Option<ActorKind>,
    pub text: String,
    /// When the comment was posted — the intent column a holder's "what arrived since I reserved" is dated
    /// by, against [`Task::status_changed_at`] (`AMB-D-963`, `AMB-D-372`). Fixed at insert; an edit does
    /// not move it. `None` only on a row no write and no backfill ever stamped.
    #[serde(default)]
    pub posted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// When the body was edited in place afterwards; `None` if it never was. `updated_at` cannot stand in
    /// for it: instants are second-precision, so an edit made within the same second leaves `updated_at`
    /// equal to `created_at`. We keep no revision history by design, which makes this the only clue a
    /// reader has that the text is not the text they read a moment ago.
    #[serde(default)]
    pub edited_at: Option<Timestamp>,
    /// Which step of which automation run carried this comment onto the task, where one did. `None` is
    /// every comment a person wrote, and also the ones an AI typed itself while a step of a run had the
    /// terminal — what this records is a step's own report being carried onto the task, not who was at
    /// the keyboard. The run's id alone would not answer it: a run walks several tasks in turn, so the
    /// step execution is the smallest thing that says which of them a report was about.
    #[serde(default)]
    pub automation_run_step_id: Option<i64>,
}

/// A durable comment on a decision record. Its own table, `decision_comment`, mirroring `TaskComment`
/// rather than sharing one polymorphic table: every comment holds a real FK to its parent
/// (`decision_id → decision.id`), and anything decision-specific that shows up later can grow here
/// without littering `task_comment` with nullable columns.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DecisionComment {
    pub id: i64,
    pub decision_id: i64,
    /// The author's facet. `None` reads as human (older data).
    #[serde(default)]
    pub author_kind: Option<ActorKind>,
    pub text: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// When the body was edited in place afterwards; `None` if it never was. `updated_at` cannot stand in
    /// for it: instants are second-precision, so an edit made within the same second leaves `updated_at`
    /// equal to `created_at`. We keep no revision history by design, which makes this the only clue a
    /// reader has that the text is not the text they read a moment ago.
    #[serde(default)]
    pub edited_at: Option<Timestamp>,
}

/// How an attachment was taken in. `Blob` is the default — the file is ingested into the store,
/// content-addressed, and the bytes `blob_hash` points at live out-of-band rather than in the engine.
/// `Url` is an external link, which we do not manage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    #[default]
    Blob,
    Url,
}

impl AttachmentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AttachmentKind::Blob => "blob",
            AttachmentKind::Url => "url",
        }
    }

    pub fn parse(s: &str) -> Option<AttachmentKind> {
        match s {
            "blob" => Some(AttachmentKind::Blob),
            "url" => Some(AttachmentKind::Url),
            _ => None,
        }
    }
}

/// What an attachment hangs off. Tasks and decision records themselves, the comments on either
/// (`task_comment` / `decision_comment`), and one execution of one step of an automation run
/// (`automation_run_step`). A comment's attachments are kept **separately** from the parent record's,
/// which is what preserves the chronology of which comment a file arrived with. The target is
/// polymorphic — `target_type` names the table, and SQL cannot enforce a reference across it. The
/// `target_type` column is a string, so adding a variant is purely additive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentTarget {
    #[default]
    Task,
    Decision,
    /// Attached to a durable comment on a task ([`TaskComment`]).
    TaskComment,
    /// Attached to a durable comment on a decision record ([`DecisionComment`]).
    DecisionComment,
    /// Attached to one execution of one step of an automation run (`automation_run_step`) — the file a
    /// step produced, filed where it was produced, and what a file a clean-room step was handed to read
    /// held when it was put down in its room ([`PlacedFile::attachment_id`]).
    AutomationRunStep,
    /// Attached to a run as a whole (`automation_run`) — a file the trigger that started it handed on
    /// ([`TriggerTask`]), read from its path when the run started.
    AutomationRun,
    /// Attached to a pending start of a role started by a trigger (`automation_pending_start`) — a file
    /// the trigger handed on, kept until a round takes it ([`AutomationPendingStart`], `AMB-D-1264`).
    AutomationPendingStart,
}

impl AttachmentTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            AttachmentTarget::Task => "task",
            AttachmentTarget::Decision => "decision",
            AttachmentTarget::TaskComment => "task_comment",
            AttachmentTarget::DecisionComment => "decision_comment",
            AttachmentTarget::AutomationRunStep => "automation_run_step",
            AttachmentTarget::AutomationRun => "automation_run",
            AttachmentTarget::AutomationPendingStart => "automation_pending_start",
        }
    }

    pub fn parse(s: &str) -> Option<AttachmentTarget> {
        match s {
            "task" => Some(AttachmentTarget::Task),
            "decision" => Some(AttachmentTarget::Decision),
            "task_comment" => Some(AttachmentTarget::TaskComment),
            "decision_comment" => Some(AttachmentTarget::DecisionComment),
            "automation_run_step" => Some(AttachmentTarget::AutomationRunStep),
            "automation_run" => Some(AttachmentTarget::AutomationRun),
            "automation_pending_start" => Some(AttachmentTarget::AutomationPendingStart),
            _ => None,
        }
    }

    /// The ref space the target is numbered in — what turns `(target_type, target_id)` back into the
    /// ref a reader knows it by (`AMB-T-12`, `AMB-TC-12`). The pair is polymorphic, so this mapping is
    /// the one place the column's values line up with [`crate::idref::RefKind`]; everything that has to
    /// name a target quotes it through here rather than spelling the cases again.
    ///
    /// `None` for a run, a step execution and a pending start: a step execution is named by the run it
    /// sits in, and a run and a pending start by their numbers, not by a ref a person types back, so there
    /// is no ref space to render any of them in ([`Self::target_ref`] says what is quoted instead).
    pub const fn ref_kind(self) -> Option<crate::idref::RefKind> {
        match self {
            AttachmentTarget::Task => Some(crate::idref::RefKind::Task),
            AttachmentTarget::Decision => Some(crate::idref::RefKind::Decision),
            AttachmentTarget::TaskComment => Some(crate::idref::RefKind::TaskComment),
            AttachmentTarget::DecisionComment => Some(crate::idref::RefKind::DecisionComment),
            AttachmentTarget::AutomationRunStep
            | AttachmentTarget::AutomationRun
            | AttachmentTarget::AutomationPendingStart => None,
        }
    }

    /// The target rendered as the ref a reader quotes it by. A target with no ref space of its own falls
    /// to the raw `(type, id)` pair — the same thing [`crate::validate`] prints for a `target_type` the
    /// model does not know, and the whole of what can be quoted either way.
    pub fn target_ref(self, id: i64) -> String {
        match self.ref_kind() {
            Some(kind) => crate::idref::render(kind, id),
            None => format!("{}:{}", self.as_str(), id),
        }
    }
}

/// An attachment on a task or a decision record. Two modes: `blob` (the default — ingested into the store,
/// content-addressed) and `url` (an external link we do not manage). A blob's bytes are not held in the
/// engine but out-of-band in the content-addressed blob store, and all the truth source keeps here is the
/// metadata: `blob_hash` / `filename` / `mime` / `size_bytes`. In url mode the external link sits in `url`
/// and the blob metadata columns are empty.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    /// What it hangs off (task / decision / task_comment / decision_comment).
    pub target_type: AttachmentTarget,
    /// The id (INTEGER primary key) of the record it hangs off. Which table that is, `target_type` says.
    pub target_id: i64,
    pub kind: AttachmentKind,
    /// The content-address in blob mode — a BLAKE3 fingerprint of the bytes. It is what gives us dedup,
    /// tamper detection, and identity across devices. `None` in url mode.
    #[serde(default)]
    pub blob_hash: Option<String>,
    /// What the attachment is called: the file's own name (blob) or the display label (url). A blob
    /// renamed at attach time carries the label with the file's suffix kept on it, because this one
    /// field is read as a name again past the ingest — `attach save` writes under it, and `attach open`
    /// gives the OS a copy carrying its extension. What the bytes *are* is [`Attachment::mime`]'s, read
    /// off the file itself and never off this.
    #[serde(default)]
    pub filename: Option<String>,
    /// MIME type — the GUI picks its viewer by it.
    #[serde(default)]
    pub mime: Option<String>,
    /// The blob's byte length, for keeping an eye on how much space attachments take. `None` in url mode.
    #[serde(default)]
    pub size_bytes: Option<i64>,
    /// The external link in url mode. `None` in blob mode.
    #[serde(default)]
    pub url: Option<String>,
    /// The provenance facet (human / ai). `None` for placeholders and older data.
    #[serde(default)]
    pub created_by_kind: Option<ActorKind>,
    /// Where it sits among the attachments on the same target.
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Attachment {
    /// The attachment as one line of a list, led by `handle` (`AMB-ATT-<n>`, spelled however the surface
    /// spells refs): its kind, its name, then a blob's type and size or a link's address. `attach ls`,
    /// `task show` and a step's launch text all list attachments in this one shape, so an id read off any
    /// of them is the one `attach show` / `save` take.
    pub fn listed_as(&self, handle: &str) -> String {
        let label = self.filename.clone().or_else(|| self.url.clone()).unwrap_or_else(|| "(no name)".to_string());
        match self.kind {
            AttachmentKind::Blob => {
                let size = self.size_bytes.unwrap_or(0);
                let mime = self.mime.as_deref().unwrap_or("application/octet-stream");
                format!("{handle}  blob  {label}  {mime}  {size}B")
            }
            AttachmentKind::Url => {
                let u = self.url.as_deref().unwrap_or("");
                format!("{handle}  url   {label}  {u}")
            }
        }
    }
}

// ───────────────────────── automation: what is built ─────────────────────────
//
// Twelve records for the definition, mirroring the twelve definition tables the store_engine schema
// declares. What ran is five more tables that no model shape covers yet — they are the launch side's,
// and nothing here reads them.
//
// Three layers, one word each (`AMB-D-949`): an Automation places AutomationActions, an action holds
// AutomationSteps, and one step is one terminal. An AutomationPlacement is one action standing at one
// spot of one automation.
//
// Four of the records hang off more than one kind of owner, because what they say is the same
// whichever of them says it: a way out (AutomationExit) and a port (AutomationPort) are a step's or
// an action's, a setting (AutomationCfg) is declared by an action and answered by a placement, and
// the picture (AutomationEdge, AutomationWire) is drawn either on an automation or inside an action.
// Each carries an owner enum instead of one nullable key per kind.

/// Which of the two an [`AutomationExit`] or an [`AutomationPort`] is declared by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationOwner {
    Step,
    Action,
}

impl AutomationOwner {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationOwner::Step => "step",
            AutomationOwner::Action => "action",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationOwner> {
        match s {
            "step" => Some(AutomationOwner::Step),
            "action" => Some(AutomationOwner::Action),
            _ => None,
        }
    }
}

/// Which of the two halves of a setting an [`AutomationCfg`] row is: the action's declaration, or one
/// placement's answer to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationCfgOwner {
    Action,
    Placement,
}

impl AutomationCfgOwner {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationCfgOwner::Action => "action",
            AutomationCfgOwner::Placement => "placement",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationCfgOwner> {
        match s {
            "action" => Some(AutomationCfgOwner::Action),
            "placement" => Some(AutomationCfgOwner::Placement),
            _ => None,
        }
    }
}

/// Which picture an [`AutomationEdge`] or an [`AutomationWire`] is drawn on — and with it, what the
/// boxes at either end are: an automation's are [`AutomationPlacement`]s, an action's are
/// [`AutomationStep`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPictureOwner {
    #[default]
    Automation,
    Action,
}

impl AutomationPictureOwner {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPictureOwner::Automation => "automation",
            AutomationPictureOwner::Action => "action",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPictureOwner> {
        match s {
            "automation" => Some(AutomationPictureOwner::Automation),
            "action" => Some(AutomationPictureOwner::Action),
            _ => None,
        }
    }

    /// The table the boxes of this picture are rows of — what `from_id` and `to_id` name.
    pub fn box_table(&self) -> &'static str {
        match self {
            AutomationPictureOwner::Automation => "automation_placement",
            AutomationPictureOwner::Action => "automation_action_step",
        }
    }
}

/// Which of the three an [`AutomationPort`] hangs off. What a step or an action takes in is declared by
/// that step or action; what it hands on is declared by the way out it left through, so the exit is a
/// third owner here and nowhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPortOwner {
    Step,
    Action,
    Exit,
}

impl AutomationPortOwner {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPortOwner::Step => "step",
            AutomationPortOwner::Action => "action",
            AutomationPortOwner::Exit => "exit",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPortOwner> {
        match s {
            "step" => Some(AutomationPortOwner::Step),
            "action" => Some(AutomationPortOwner::Action),
            "exit" => Some(AutomationPortOwner::Exit),
            _ => None,
        }
    }

    /// The same owner read as an [`AutomationOwner`] — `None` for an exit, which that pair does not
    /// admit. It is what lets one declaration carry both tables' owners without a second spelling of
    /// step-or-action.
    pub fn declarer(&self) -> Option<AutomationOwner> {
        match self {
            AutomationPortOwner::Step => Some(AutomationOwner::Step),
            AutomationPortOwner::Action => Some(AutomationOwner::Action),
            AutomationPortOwner::Exit => None,
        }
    }
}

/// What a setting is, which is what the build screen draws for it: a task filter, a folder, a choice
/// out of a list, a number, or free text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationCfgKind {
    TaskFilter,
    Folder,
    Choice,
    Number,
    Text,
}

impl AutomationCfgKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationCfgKind::TaskFilter => "taskfilter",
            AutomationCfgKind::Folder => "folder",
            AutomationCfgKind::Choice => "choice",
            AutomationCfgKind::Number => "number",
            AutomationCfgKind::Text => "text",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationCfgKind> {
        match s {
            "taskfilter" => Some(AutomationCfgKind::TaskFilter),
            "folder" => Some(AutomationCfgKind::Folder),
            "choice" => Some(AutomationCfgKind::Choice),
            "number" => Some(AutomationCfgKind::Number),
            "text" => Some(AutomationCfgKind::Text),
            _ => None,
        }
    }
}

/// Which way a port faces: `In` is what a step takes, `Out` is what a way out of it hands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPortDirection {
    In,
    Out,
}

impl AutomationPortDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPortDirection::In => "in",
            AutomationPortDirection::Out => "out",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPortDirection> {
        match s {
            "in" => Some(AutomationPortDirection::In),
            "out" => Some(AutomationPortDirection::Out),
            _ => None,
        }
    }
}

/// What a port carries. `TaskTake` is the one that decides what the run is about — the task it comes
/// out holding is the task every step after it works on — and `TaskMake` is a task a step raised along
/// the way, which the run does not work and nothing reserves.
///
/// Ordered so a set of them lists in the order they are declared in here, which is the order the way
/// out's own line reads in ([`crate::ops::automation_step`]'s "how to hand your work back").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPortKind {
    Value,
    File,
    TaskTake,
    TaskMake,
}

impl AutomationPortKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPortKind::Value => "value",
            AutomationPortKind::File => "file",
            AutomationPortKind::TaskTake => "task_take",
            AutomationPortKind::TaskMake => "task_make",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPortKind> {
        match s {
            "value" => Some(AutomationPortKind::Value),
            "file" => Some(AutomationPortKind::File),
            "task_take" => Some(AutomationPortKind::TaskTake),
            "task_make" => Some(AutomationPortKind::TaskMake),
            _ => None,
        }
    }
}

/// What happens once a way out is taken: go on to another box, leave the action through one of the ways
/// out it declares, close the run — or the round, where the run goes round once per task
/// ([`crate::ops::automation_run::goes_round`]) — or stop it and call a person.
///
/// `Exit` is an action's picture's alone. It is the line that joins what an action declares to what is
/// inside it: the inner step ends, and the run leaves the action by the way out
/// [`AutomationEdge::exit_to_id`] keys, which is the way out the picture the placement stands on then
/// reads. On an automation's picture there is nothing outside to leave to, so `Done` is where a run,
/// or one round of it, ends there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationEnds {
    #[default]
    Go,
    Done,
    Halt,
    Exit,
}

impl AutomationEnds {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationEnds::Go => "go",
            AutomationEnds::Done => "done",
            AutomationEnds::Halt => "halt",
            AutomationEnds::Exit => "exit",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationEnds> {
        match s {
            "go" => Some(AutomationEnds::Go),
            "done" => Some(AutomationEnds::Done),
            "halt" => Some(AutomationEnds::Halt),
            "exit" => Some(AutomationEnds::Exit),
            _ => None,
        }
    }
}

/// The name of the way out every step and every action carries and nobody writes: the one taken when
/// the step fell over. It is spelled apart from every name a person can give
/// ([`crate::ops::automation::exit_add`] refuses it as input), so an exit list can hold it without a
/// flag column saying which row it is.
///
/// **With no edge on it, it halts** — stops the run and calls a person. That is what lets the launch
/// check pass an automation nobody wrote an edge for on it
/// ([`crate::ops::automation_run::check`]): every step is born carrying this way out, so asking for
/// one more edge per step would be asking for the case that is already handled. An
/// [`AutomationEdge`] on it is how somebody says otherwise.
pub const ERROR_EXIT: &str = "*";

/// The name of the way out every step and every action is born with beside [`ERROR_EXIT`]: the one a
/// step that finished leaves by when it has only one. It is an ordinary name — a person may rename it
/// or delete it — and it is written at birth so that no way out goes without a name: a way out with
/// none was drawn blank on its line and read as "the only one" even beside others.
///
/// **Left unsaid, a way out is this one.** Where a caller names no way out — `4:` on the command line,
/// `step-done` with no `--exit`, a built-in that finished — it is the way out called this, on whatever
/// owner is being read.
pub const DONE_EXIT: &str = "完了";

/// The number of times a way back may be taken for one task before the run is stopped
/// ([`AutomationEdge::max_times`]). Ten, because the thing it guards against is a loop that never
/// converges, not a review that goes round three times.
///
/// **Every edge into a box is born carrying it, and only a way back is counted by it**
/// ([`crate::ops::automation::lines_back`]). Whether a line goes back turns on every other line of the
/// picture, so one drawn going down can come to go back as the picture is drawn on — and then it is
/// already capped.
pub const DEFAULT_MAX_TIMES: i64 = 10;

/// How long a script step's program may run when its timeout is not written ([`StepScript`]), in
/// minutes.
pub const DEFAULT_SCRIPT_TIMEOUT_MINUTES: i64 = 30;

/// The longest a script step's timeout may be written as, in minutes: six hours.
pub const MAX_SCRIPT_TIMEOUT_MINUTES: i64 = 360;

/// **How long a step is expected to take when it does not say** ([`AutomationStep::expected_minutes`]),
/// in minutes. It stops nothing: it is what a step that has been quiet for a while is measured
/// against before it is taken to have stalled. The number is a placeholder, not a measurement.
pub const DEFAULT_EXPECTED_MINUTES: i64 = 10;

/// The longest a step's expected time may be written as, in minutes: six hours, as a script's timeout.
pub const MAX_EXPECTED_MINUTES: i64 = 360;

/// How many a role of an automation has when nobody has said otherwise: one ([`AutomationRole::headcount`]).
pub const DEFAULT_ROLE_HEADCOUNT: u32 = 1;

/// **The most a role's headcount may be written as** ([`AutomationRole::headcount`]). It is there to
/// turn away a number that cannot be meant, and it is checked where the headcount is written
/// (`ops::automation`), not by the store, so changing it needs no migration.
pub const MAX_ROLE_HEADCOUNT: u32 = 10;

pub(crate) fn default_role_headcount() -> u32 {
    DEFAULT_ROLE_HEADCOUNT
}

/// **The most an automation's run limit may be written as** ([`Automation::run_limit`]). Like
/// [`MAX_ROLE_HEADCOUNT`], it is there to turn away a number that cannot be meant, and it is checked where
/// the limit is written (`ops::automation`), not by the store, so changing it needs no migration. A limit
/// is there to bring the sessions going at once below what the roles' headcounts come to, and a hundred
/// at once is past what one machine is meant to run. No limit is written as `None`, not as a large number.
pub const MAX_RUN_LIMIT: u32 = 100;

/// **The order a role takes its tasks in** ([`AutomationRole::take_order`]) — which of the tasks not
/// started under it the built-in that takes a task reserves first. Four orders, and only these: the ops
/// write a role's order as this type, and a word that is none of the four is refused where a row is
/// read back ([`TakeOrder::parse`]) and where an exported file is read — not by a `CHECK`
/// (`AMB-D-1124`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeOrder {
    /// Highest priority first, and among tasks of the same priority the one made first. The default.
    #[default]
    Priority,
    /// The nearest deadline first; a task with none comes after every task that has one.
    Due,
    /// The one made first, first.
    Created,
    /// The order a person put the tasks in by hand (`task move`, the task's `order_key`).
    Order,
}

impl TakeOrder {
    /// Every order, in the order they are offered in.
    pub const ALL: [TakeOrder; 4] = [TakeOrder::Priority, TakeOrder::Due, TakeOrder::Created, TakeOrder::Order];

    pub fn as_str(&self) -> &'static str {
        match self {
            TakeOrder::Priority => "priority",
            TakeOrder::Due => "due",
            TakeOrder::Created => "created",
            TakeOrder::Order => "order",
        }
    }

    pub fn parse(s: &str) -> Option<TakeOrder> {
        TakeOrder::ALL.into_iter().find(|order| order.as_str() == s)
    }

    /// **The `task list --sort` the order lists by** (`store_engine::read::order_by`). The default
    /// adds the time a task was made after its priority, so tasks of one priority are taken oldest first.
    pub fn sort(&self) -> &'static str {
        match self {
            TakeOrder::Priority => "priority,created",
            TakeOrder::Due => "due",
            TakeOrder::Created => "created",
            TakeOrder::Order => "order",
        }
    }
}

/// **How a role's round starts** ([`AutomationRole::starts_by`], `AMB-D-1127`) — by a task of the role
/// turning up, or by a trigger aimed at the role. Two ways, and only these: a word that is neither is
/// refused where a row is read back ([`RoleStart::parse`]) and where an exported file is read, as
/// [`TakeOrder`]'s are.
///
/// **What a round may start at follows from it** (`AMB-D-1132`): a role started by a task starts at the
/// built-in that takes a task, and that built-in stands nowhere else; a role started by a trigger starts
/// at anything but it, and files the tasks it works rather than taking one, so it reaches no built-in that
/// needs a task before it has one. The launch check is what holds a picture to this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleStart {
    /// A task of the role turning up starts a round, at the built-in that takes a task. The default,
    /// and what every role written before roles had a way of starting is read as.
    #[default]
    Task,
    /// A trigger aimed at the role starts a round, with no task filed for it.
    Trigger,
}

impl RoleStart {
    /// Both ways, in the order they are offered in.
    pub const ALL: [RoleStart; 2] = [RoleStart::Task, RoleStart::Trigger];

    pub fn as_str(&self) -> &'static str {
        match self {
            RoleStart::Task => "task",
            RoleStart::Trigger => "trigger",
        }
    }

    pub fn parse(s: &str) -> Option<RoleStart> {
        RoleStart::ALL.into_iter().find(|start| start.as_str() == s)
    }
}

/// **The action itself, standing on its own picture** — what an [`AutomationWire`] names at the end
/// that crosses the action's edge. A wire out of it hands an input the action declares to a step
/// inside; a wire into it fills an output declared on the way out the run is leaving by.
///
/// `0` is the id no row holds — SQLite's rowid aliases start at 1, the same sentinel a reference column
/// defaults to — so it can never be read as one of the steps the picture is drawn with. It is an
/// action's picture's alone: an automation's boxes have nothing outside them to reach.
pub const ACTION_BOUNDARY: i64 = 0;

/// **A unit worth using twice** — one entry of the library. `project_id` `None` is one held by the
/// device rather than by a project, and it is reachable from every project on it.
///
/// It is a picture of its own: the [`AutomationStep`]s hang off it, the edges and wires between them
/// are drawn on it, and `entry_step_id` is the step a placement of it opens first.
///
/// It names no agent and no model: who is asked to carry a prompt out is each [`AutomationStep`]'s
/// answer, so two automations can run the same action with different agents.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationAction {
    pub id: i64,
    /// The project whose library this is in, or `None` for the device's own.
    #[serde(default)]
    pub project_id: Option<i64>,
    pub name: String,
    /// What this action is for, in the builder's own words. It is shown on the build screen and on
    /// the library's row, and a launch never carries it, the same way [`Automation::notes`] does not.
    pub note: String,
    /// The step this action opens first. The first step written takes it, and deleting it hands it to
    /// the first step left (`AMB-T-5517`), so it is `None` only while the action has no step or after
    /// it is cleared; launching an automation that places it then is refused at the launch check, not here.
    #[serde(default)]
    pub entry_step_id: Option<i64>,
    /// **The built-in this action stands for**, by its key, or `None` for one a person wrote
    /// (`AMB-D-964`). Its rows are written from Amenbo's own definition and are not edited
    /// ([`crate::ops::automation_builtin`]) — but the ways out of the split by its input, which are the
    /// values a person writes on it and saves as versions (`AMB-D-1234`).
    #[serde(default)]
    pub builtin: Option<String>,
    /// **The axis it splits by**, for the built-in whose ways out are an axis's values (`AMB-D-972`),
    /// and `None` on every other action. There is one such action per axis: the ways out are the
    /// action's rows, and they follow the axis's values ([`crate::ops::automation_builtin_split`]).
    /// `None` on one of them is an axis deleted from under it.
    #[serde(default)]
    pub builtin_dimension_id: Option<i64>,
    /// **Which version of the built-in's definition these rows were written from**, or `None` for an
    /// action a person wrote (`AMB-D-1000`). A definition whose ways out, outputs or settings change
    /// takes the next version, and is written as a new action beside the old one; a placement keeps
    /// the one it points at.
    #[serde(default)]
    pub builtin_version: Option<i64>,
    /// **Still being written** (`AMB-D-1005`): an action made on the spot where it was placed, whose
    /// author has not yet said they are done with it or that they no longer want it. The launch check
    /// refuses an automation standing on one. Only an action made on the spot is born this way — one
    /// added to the library by itself, and a built-in, never are.
    ///
    /// The flag, and the word, are [`Task::draft`]'s (`AMB-D-552`, `AMB-D-558`).
    #[serde(default)]
    pub draft: bool,
    /// **One run at a time**: a run reaching this action while another run is inside it waits until
    /// that one leaves. It belongs to the action as it is being written, and saving copies it into the
    /// version ([`AutomationActionVersion::one_at_a_time`]), which is the answer a placement goes by.
    #[serde(default)]
    pub one_at_a_time: bool,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One automation** — the actions placed on it and what runs after what.
///
/// What every step of every run is told before its own prompt is not here: it is Amenbo's own fixed
/// sentences ([`crate::agents::preamble`]), the same for every automation (`AMB-D-952`).
///
/// A run starts where each role's round starts ([`AutomationRole::entry_placement_id`]); from there the
/// edges are walked, and the place a placement sits in the picture and the number it is drawn with both
/// fall out of that walk rather than out of `order_key`, which records only the order things were added
/// in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Automation {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub notes: String,
    #[serde(default)]
    pub archived: bool,
    /// **Where a round that fails is filed** — a person, or one of this automation's own roles. `None`
    /// while nobody has said; launching without one is refused at the launch check. Like `archived`,
    /// it is the automation's, not part of a saved version.
    #[serde(default)]
    pub failures_to: Option<FailuresTo>,
    /// **The classification a failed round's task is filed with** — one value per axis, each one of this
    /// automation's project's own, in the order they were written. An axis the project requires with no
    /// value here holds the save and the launch ([`crate::ops::automation_run::check`]). Like
    /// `archived`, it is the automation's, not part of a saved version, and not part of its export.
    #[serde(default)]
    pub failure_values: Vec<AutomationFailureValue>,
    /// **A definition from before automations had roles, kept only to be written out.** Set on every
    /// automation a store already held when the definition took its present shape, and on none made or
    /// imported since. It is not turned into the new shape: which axis becomes a role, and which lines are
    /// there to hand on or sort out an error, only the person who built it can say. So it is never
    /// launched and its definition is not edited; it can be exported, rebuilt by hand and imported as a
    /// new automation, and archived or deleted. Like `archived`, it is the automation's, not part of a
    /// saved version.
    #[serde(default)]
    pub export_only: bool,
    /// **What files a task on its own and starts a run of this automation with it**, in the order they
    /// were written — empty for an automation only a person starts. Each is asked on its own, and only a
    /// trigger that is [`AutomationTrigger::enabled`] is. Like `archived`, they are the automation's, not
    /// part of a saved version, and not part of its export.
    #[serde(default)]
    pub triggers: Vec<AutomationTrigger>,
    /// **A person stopped this automation**, so it starts no new round: it is not launched, its triggers
    /// file nothing, and a run of it pauses where it finishes a round, or at once where it is waiting
    /// where its round starts for a task to take. A round under way is not cut short. Like `archived`, it is the
    /// automation's, not part of a saved version.
    #[serde(default)]
    pub stopped: bool,
    /// **The most runs of this automation that go at once**, across its roles (`AMB-D-1145`), counted
    /// the way a role's headcount is: running or paused. `None` is no limit — as many as the roles'
    /// headcounts come to. From 1 up to [`MAX_RUN_LIMIT`]. Unlike `archived`, it is part of a saved
    /// version, as the headcounts are, and each launch copies it from the newest one
    /// ([`AutomationLaunch::run_limit`]).
    #[serde(default)]
    pub run_limit: Option<u32>,
    /// **Whether its roles are ranked** (`AMB-D-1267`): `true` lets the role higher in
    /// [`AutomationRole::priority`] take the next seat where the run limit holds the roles back. Off
    /// until a person turns it on, and on no automation written before it existed (v170), which leaves
    /// the longest waiting first (`AMB-D-1145`). Set apart from `run_limit`, and with no limit too.
    /// Unlike `archived`, part of a saved version, as `run_limit` is.
    #[serde(default)]
    pub prioritized: bool,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Automation {
    /// **The triggers aimed at one role** (`AMB-D-1127`) — those naming it as theirs
    /// ([`AutomationTrigger::role_id`]), in the order they were written in. Of a role that starts by a
    /// trigger, these are what start its rounds; of one that starts by a task, what files the tasks it
    /// takes.
    pub fn triggers_aimed_at(&self, role_id: i64) -> impl Iterator<Item = &AutomationTrigger> {
        self.triggers.iter().filter(move |trigger| trigger.role_id == Some(role_id))
    }
}

/// **One value of the classification a failed round's task is filed with** ([`Automation::failure_values`])
/// — the row that says this automation answers the axis `dimension_id` with `value_id`. `dimension_id` is
/// denormalised, as [`TaskDimensionValue`]'s is, so one row per axis is held by the table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationFailureValue {
    pub id: i64,
    pub automation_id: i64,
    pub dimension_id: i64,
    pub value_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **Who a failed round of an automation is filed to** ([`Automation::failures_to`]): a person, or a
/// role defined in the same automation ([`AutomationRole`]). A person carries no id: it is who a task
/// assigned to [`ActorKind::Human`] goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FailuresTo {
    Human,
    Role { role_id: i64 },
}

impl FailuresTo {
    /// The stored spelling of the kind (`automation.failures_to_kind`).
    pub fn kind_str(&self) -> &'static str {
        match self {
            FailuresTo::Human => "human",
            FailuresTo::Role { .. } => "role",
        }
    }

    /// The role it names, or `None` for a person.
    pub fn role_id(&self) -> Option<i64> {
        match self {
            FailuresTo::Human => None,
            FailuresTo::Role { role_id } => Some(*role_id),
        }
    }
}

/// The fewest minutes a trigger waits between two tasks it files: the least a [`TriggerWhen::Every`]
/// may be written with, and the rest a [`TriggerWhen::Idle`], a [`TriggerWhen::Tasks`] or a
/// [`TriggerWhen::Script`] always takes after each one.
pub const MIN_TRIGGER_EVERY_MINUTES: u32 = 1;

/// **One of an automation's triggers** ([`Automation::triggers`]) — what starts a run with nobody pressing
/// start, in three parts: [`TriggerWhen`], with its [`TriggerCondition`] and its script if it has them,
/// answers whether to start one now, [`TriggerTask`] says what it hands on, and the run is the
/// automation's own. Aimed at a role started by a task, it files a task with what it hands on; aimed at
/// a role started by a trigger, it writes a pending start of the role holding what it hands on
/// ([`AutomationPendingStart`], `AMB-D-1259`). Either way it does so whether or not a seat is free or
/// the run limit is reached: those make the run wait, not the start (`AMB-D-1260`). No agent works on
/// the first two; the third is a run like any other.
///
/// A time it answers no leaves nothing behind — no task, no pending start, no record — so the only
/// things it keeps are `next_at` and `last_filed_at`, which move on when it starts, and
/// `last_refused`, written only when it was to start and could not, and `met_while_held_at`, written
/// only when its time came while the triggers were held. Its script saying no clears `last_refused`,
/// and moves the `next_at` of an `every` on (`AMB-D-1278`). One that starts on time
/// ([`Self::starts_on_time`]) may also have its next time skipped, which moves its `next_at` alone
/// ([`crate::ops::automation::trigger_skip_next`]). A time it files a task leaves a
/// line in that task's timeline naming it by `name` ([`crate::activity_log::event::task_filed_by_trigger`]).
/// Each trigger of an automation keeps its own: one starting moves no other one's on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationTrigger {
    pub id: i64,
    pub automation_id: i64,
    /// Is it asked? One that is not files nothing, and its `next_at` stays where it was.
    pub enabled: bool,
    /// What it is called, as the timeline of a task it filed names it, and as a pending start it wrote
    /// keeps it ([`AutomationPendingStart::trigger_name`]). May be blank.
    #[serde(default)]
    pub name: String,
    /// The role the task it files is worked under — one of the same automation's own
    /// ([`AutomationRole`]) — or `None` for the automation's first role. An `idle` asks that role's
    /// seats whether any is taken (`AMB-D-1123`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<i64>,
    pub when: TriggerWhen,
    /// The tasks it looks at before filing one, on top of `when` — `None` where it looks at none. A
    /// [`TriggerWhen::Tasks`] always has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<TriggerCondition>,
    /// The program it asks before filing one, on top of `when` and `condition` — `None` where it asks
    /// none. It files one only where the program says so in its `output.json` —
    /// `{"version":1,"file":true}`, or `{"version":2,"start":true,…}` with what it hands on written beside
    /// it ([`crate::ops::automation_run::ask_script`], [`TriggerTask::Asked`]). A
    /// [`TriggerWhen::Script`] always has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<StepScript>,
    pub task: TriggerTask,
    /// **The classification of the task it files** — one value per axis, each one of the automation's
    /// project's own, in the order they were written (`AMB-D-1136`). Only a trigger that files a task —
    /// aimed at a role started by a task, or at no role — has any; one aimed at a role started by a
    /// trigger files none. An axis the project requires with no value here holds its save, and its start
    /// where the axis became required after it was written. Kept in rows of their own, read in with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<AutomationTriggerValue>,
    /// **The priority of the task it files**, `None` for none (`AMB-D-1136`) — as [`Self::values`], only
    /// on a trigger that files a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// **The folder the task it files is worked in** (`AMB-D-1284`) — one of the folders linked to the
    /// automation's project, by the id of its binding row as [`Task::at_binding_id`] is, and as
    /// [`Self::values`] only on a trigger that files a task. `None` where none is chosen: the task then
    /// names the project's one linked folder, or none where it has none, and with several the save and
    /// the start are refused. Unlinking the folder takes it off again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_binding_id: Option<i64>,
    /// When it is next asked whether to file a task (for an `idle`, a `tasks` or a `script`, the soonest
    /// it may start): set when the trigger is written, and moved on each time it starts — and, for an
    /// `every`, each time its script says no (`AMB-D-1278`). Only for one that starts on time
    /// ([`Self::starts_on_time`]) is it when it starts, and only that one may also have it moved on by
    /// one time without starting ([`crate::ops::automation::trigger_skip_next`]).
    pub next_at: Timestamp,
    /// When it last started — filed a task or wrote a pending start — or `None` where it has not since
    /// it was written.
    #[serde(default)]
    pub last_filed_at: Option<Timestamp>,
    /// **The last time it was to start a run and could not, and why** (`AMB-D-1136`) — a file it reads
    /// or hands on not there (`AMB-D-1135`), a task it could not file, its programs giving no answer.
    /// `None` where it has not failed since it last started or its script last said no: either clears
    /// it. A time held back before its script is asked leaves it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refused: Option<TriggerRefusal>,
    /// **When a look last found it would have started but for the triggers held** (`AMB-D-1275`,
    /// [`AutomationTriggerHold`]) — its time come, its condition holding, nothing else of its own holding
    /// it back ([`crate::ops::automation_run::triggers_due`]). It counts as met while the hold in force
    /// holds only where it is at or after when that hold began ([`Self::met_while`]), so a hold begun again
    /// counts afresh. `None` where no look has found so; a start clears it, as it starts the once it was
    /// held back from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met_while_held_at: Option<Timestamp>,
    /// The order the automation's triggers are written in.
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AutomationTrigger {
    /// **Does it start at its `next_at`** — an `every` with no script? Only then is `next_at` the time it
    /// starts, so only then can its next time be told ahead or skipped (`AMB-D-1276`). A condition on
    /// top of it is weighed at that time, so one with a condition is one too. Any other is asked at its
    /// `next_at` whether to start, and when it will is not known ahead.
    pub fn starts_on_time(&self) -> bool {
        matches!(self.when, TriggerWhen::Every { .. }) && self.script.is_none()
    }

    /// **Whether it was found to have been met while `hold` holds** ([`Self::met_while_held_at`]) — at or
    /// after the hold began. One found so under a hold that has since run out and been made again is not.
    pub fn met_while(&self, hold: &AutomationTriggerHold) -> bool {
        self.met_while_held_at.is_some_and(|at| at >= hold.held_at)
    }
}

/// **When a trigger last could not start a run, and why** ([`AutomationTrigger::last_refused`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerRefusal {
    pub at: Timestamp,
    pub why: Refused,
}

/// **Why something was refused, kept as the error said it** — the code naming its sentence, the English
/// sentence, the values the sentence is built from and the sentences it is composed of, so a screen
/// writes it in its reader's language from its dictionary as it writes a refusal it is answered with
/// (`AMB-D-413`). A part keeps no parts of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// The code naming the sentence ([`crate::error::ErrorCode`]) — the error's family code where it
    /// names none, and `error` for a part that names none.
    pub code: String,
    /// The sentence, in English.
    pub message: String,
    /// The values the sentence is built from — and, for a trigger's program that gave no answer, the end
    /// of what it printed as `output_tail` ([`crate::ops::automation_run::unanswered`]), which is no part of
    /// the sentence.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fields: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Refused>,
}

impl Refused {
    /// What `error` says, kept.
    pub fn of(error: &crate::error::Error) -> Self {
        let fields = error.fields().map(fields_of).unwrap_or_default();
        Refused {
            code: error.code().to_string(),
            message: error.message_en(),
            fields,
            parts: error
                .parts()
                .iter()
                .map(|part| Refused {
                    code: part.code().map_or("error", crate::error::ErrorCode::as_str).to_string(),
                    message: part.en().to_string(),
                    fields: fields_of(part.fields()),
                    parts: Vec::new(),
                })
                .collect(),
        }
    }
}

/// The values a sentence is built from, as [`Refused::fields`] keeps them.
fn fields_of(fields: &crate::error::Fields) -> std::collections::BTreeMap<String, String> {
    fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// **One value of the classification a trigger's task is filed with** ([`AutomationTrigger::values`]) —
/// the row that says this trigger answers the axis `dimension_id` with `value_id`. `dimension_id` is
/// denormalised, as [`AutomationFailureValue`]'s is, so one row per axis is held by the table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationTriggerValue {
    pub id: i64,
    pub trigger_id: i64,
    pub dimension_id: i64,
    pub value_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **Whether a trigger files a task now** — the first part of [`AutomationTrigger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerWhen {
    /// Every `minutes` minutes, counted from when the trigger was written and then from each time it
    /// started — a pending start written each time, whether or not one it wrote before is left
    /// (`AMB-D-1262`). With no script, its next time may be skipped, which moves it on by `minutes`
    /// without starting ([`crate::ops::automation::trigger_skip_next`]).
    Every { minutes: u32 },
    /// Whenever no seat of the trigger's role is taken by a run under way (`running` or `paused`) —
    /// counted over every run in those seats, whoever started it (`AMB-D-1123`). It still waits
    /// [`MIN_TRIGGER_EVERY_MINUTES`] after it is written and after each time it starts, so a run that
    /// ends at once is not followed by another on every look. Nor does it start while a pending start
    /// it wrote is left (`AMB-D-1262`).
    Idle,
    /// Whenever its [`TriggerCondition`] holds, with nothing else to wait for — whatever the seats of
    /// its role and the run limit, which make the run wait rather than the start (`AMB-D-1260`). It
    /// waits [`MIN_TRIGGER_EVERY_MINUTES`] after it is written and after each time it starts, as an
    /// `idle` does, and does not start while a pending start it wrote is left (`AMB-D-1262`).
    Tasks,
    /// Whenever its script says to, with nothing else to wait for — held back, like a `tasks`, neither
    /// by the seats of its role nor by the run limit, waiting [`MIN_TRIGGER_EVERY_MINUTES`] after it is
    /// written and after each time it starts, and not starting while a pending start it wrote is left
    /// (`AMB-D-1262`).
    Script,
}

impl TriggerWhen {
    /// The stored spelling of the kind (`automation_trigger.when_kind`).
    pub fn kind_str(&self) -> &'static str {
        match self {
            TriggerWhen::Every { .. } => "every",
            TriggerWhen::Idle => "idle",
            TriggerWhen::Tasks => "tasks",
            TriggerWhen::Script => "script",
        }
    }

    /// How long after `from` it is next asked.
    pub fn after(&self, from: Timestamp) -> Timestamp {
        let minutes = match self {
            TriggerWhen::Every { minutes } => *minutes,
            TriggerWhen::Idle | TriggerWhen::Tasks | TriggerWhen::Script => MIN_TRIGGER_EVERY_MINUTES,
        };
        Timestamp(from.0 + chrono::Duration::minutes(i64::from(minutes)))
    }
}

/// **The tasks a trigger looks at before it files one** ([`AutomationTrigger::condition`]): it files
/// one only while fewer than `below` tasks of the automation's project match `filter` — and, where it
/// names a role, are worked under that role. So a trigger keeps a queue topped up rather than piling
/// tasks onto one nobody is working through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerCondition {
    /// What `task list --filter` takes, read inside the automation's project — so it may not name a
    /// `project:` of its own. Empty counts every task of the project.
    pub filter: String,
    /// The role the tasks counted are worked under — one of the same automation's own
    /// ([`AutomationRole`]) — or `None` to count them whatever their role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<i64>,
    /// It files a task only while fewer than this many match: 1 or more.
    pub below: u32,
}

/// The most bytes the data a trigger hands on may take — the `data` of a [`TriggerTask::Fixed`], the one
/// its file says, or what a program writes as its `data`: 64 KiB.
pub const MAX_TRIGGER_DATA_BYTES: usize = 64 * 1024;

/// **What a trigger hands on** — the second part of [`AutomationTrigger`]: a title, notes, data as JSON,
/// files and a key. Aimed at a role started by a trigger, they are kept on the pending start it writes
/// ([`AutomationPendingStart`], the files attached to it as [`AttachmentTarget::AutomationPendingStart`]),
/// and the round that takes it reads them from there (`AMB-D-1264`). Where it files a task — aimed at a role
/// started by a task, or at no role — the title, notes, data and files are also the task's (`AMB-D-1136`):
/// the title and notes are its own, the data closes its notes as a JSON code block, and the files are
/// attached to it; the key is not used there (`AMB-D-1142`). A time it cannot say anything — the file not
/// read, the program not answering — starts nothing, as a time it decides no does
/// ([`crate::ops::automation_run::fire`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerTask {
    /// The same every time, as written on the trigger. The title may be blank only where the trigger is
    /// aimed at a role started by a trigger, which files no task. `data` is JSON of at most
    /// [`MAX_TRIGGER_DATA_BYTES`], `None` for none. `files` are named by their full paths and read
    /// afresh each time it starts, never when it is written; one not there then starts nothing. `key` is
    /// matched against the runs under way and the pending starts of the role only where the trigger is
    /// aimed at a role started by a trigger (`AMB-D-1261`), and passed over where it files a task
    /// (`AMB-D-1142`); `None` for none.
    Fixed {
        title: String,
        notes: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// What the file at `path`, by its full path, says each time it starts a run, read then and never
    /// when it is written; one not there then starts nothing. A JSON object says the title, notes, data,
    /// files and key,
    /// `{"version":2,"title":"…","notes":"…","data":{…},"files":["/full/path",…],"key":"…"}`, each left
    /// out where it has none — the files read from their paths then too. Any other file says it in
    /// lines, with no key: its first line that is not blank is the title, and what follows it the notes
    /// ([`crate::ops::automation_run::task_from_file`]).
    File { path: String },
    /// What the program writes in its `output.json` each time it starts a run —
    /// `{"version":1,"title":"…","notes":"…"}` with the notes left out where it has none, or
    /// `{"version":2,"title":"…","notes":"…","data":{…},"key":"…"}` with the files it leaves in `out/`
    /// beside it ([`crate::ops::automation_run::write_script`]). Run, like the trigger's own script,
    /// outside any write.
    Script { script: StepScript },
    /// What the trigger's own script ([`AutomationTrigger::script`]) writes beside its say that a run is
    /// to start — the title, notes, data and key of `{"version":2,"start":true,…}`, and the files it
    /// leaves in `out/` ([`crate::ops::automation_run::ask_script`]), each of them optional. Only a
    /// trigger that asks a script has it. A script that answers in version 1 hands on nothing.
    Asked,
}

impl TriggerTask {
    /// The stored spelling of the kind (`automation_trigger.task_kind`).
    pub fn kind_str(&self) -> &'static str {
        match self {
            TriggerTask::Fixed { .. } => "fixed",
            TriggerTask::File { .. } => "file",
            TriggerTask::Script { .. } => "script",
            TriggerTask::Asked => "asked",
        }
    }

    /// The program that writes what it hands on, where it is a [`TriggerTask::Script`].
    pub fn script(&self) -> Option<&StepScript> {
        match self {
            TriggerTask::Script { script } => Some(script),
            TriggerTask::Fixed { .. } | TriggerTask::File { .. } | TriggerTask::Asked => None,
        }
    }
}

/// **One action, placed on one automation.** It carries no prompt and no way out of its own — those
/// are the action's. What is this row's is which action stands here, and, through the
/// [`AutomationCfg`] answers, the [`AutomationPlacementStep`] choices and the lines drawn onto it,
/// everything that belongs to this spot rather than to the library. The same action placed twice gives
/// two rows.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationPlacement {
    pub id: i64,
    pub automation_id: i64,
    pub action_id: i64,
    /// **The saved version of the action this placement stands on** ([`AutomationActionVersion::version`]),
    /// or `None`. A built-in's is `None`, because its `action_id` already names one version
    /// (`AMB-D-1000`); so is one on an action nobody has saved yet.
    #[serde(default)]
    pub version: Option<i64>,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One step of one action**, and one terminal when it is opened. Its `prompt` is its own — an action
/// holds the prompts rather than being one. Who carries it out is not: that is chosen where the action
/// is placed ([`AutomationPlacementStep`]), else falls back to its role's default and then Amenbo's.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationStep {
    pub id: i64,
    pub action_id: i64,
    pub name: String,
    pub prompt: String,
    /// **The built-in this step is**, by its key, or `None` for a step an agent carries out in a
    /// terminal (`AMB-D-964`). A built-in step has no prompt and nobody is chosen for it: Amenbo carries
    /// it out where the step is opened ([`crate::ops::automation_builtin`]).
    #[serde(default)]
    pub builtin: Option<String>,
    /// **The script this step is**, or `None` for a step that is not one (`AMB-D-1016`) — the third way a
    /// step is carried out, beside an agent and a built-in. A step is never both a script and a built-in.
    #[serde(default)]
    pub script: Option<StepScript>,
    /// May this step wait for a person? A step that does not say so is not left standing on one.
    #[serde(default)]
    pub interactive: bool,
    /// The name of the setting or the input the working folder is taken from — a name, not a path, so
    /// the answer is given where the action is placed rather than baked in here.
    #[serde(default)]
    pub work_dir_ref: Option<String>,
    /// Does this step's report also land as a comment on the task? Never on one that is closed by then.
    #[serde(default)]
    pub report_to_task: bool,
    /// Is the run's story so far handed to this step? On unless somebody turns it off.
    #[serde(default)]
    pub show_history: bool,
    /// Are the notes of the task the run is on handed to this step? On unless somebody turns it off
    /// (`AMB-D-965`). The decisions linked to the task and its comments have switches of their own.
    #[serde(default)]
    pub show_notes: bool,
    /// Are the decisions linked to the task the run is on handed to this step? On unless somebody turns
    /// it off.
    #[serde(default)]
    pub show_decisions: bool,
    /// Are the comments on the task the run is on handed to this step? On unless somebody turns it off.
    #[serde(default)]
    pub show_comments: bool,
    /// **How long this step is expected to take**, in minutes, or `None` for
    /// [`DEFAULT_EXPECTED_MINUTES`] — between 1 and [`MAX_EXPECTED_MINUTES`] where written. It stops
    /// nothing: it is what the step is measured against before it is taken to have stalled.
    ///
    /// **Left out of the JSON when unwritten.** A saved version ([`AutomationActionVersion::steps`]) is
    /// compared with the live steps as JSON, and one saved before steps said this has no such key — so a
    /// step that says nothing has to write none, or every action saved before would read as unsaved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_minutes: Option<i64>,
    /// **Is this step run in a clean room** (`AMB-D-1227`) — an agent step shut in a folder of its own,
    /// working only from the prompt and the files it is handed, so nothing else it might read steers it.
    /// Only a step an agent carries out can be one: never a built-in or a script.
    ///
    /// **Left out of the JSON when off**, for the reason [`AutomationStep::expected_minutes`] is: a
    /// saved version is compared with the live steps as JSON, and one saved before steps said this has no
    /// such key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clean_room: bool,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **What a script step starts** (`AMB-D-1016`): a program, by its full path, and the arguments it is
/// given. Where the program lives is not limited, because what the person's machine has is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepScript {
    /// The program, by its full path.
    pub program: String,
    /// One argument per entry, handed to the program as it is: no shell is in between, so nothing in
    /// one is expanded or split.
    #[serde(default)]
    pub args: Vec<String>,
    /// How long the program may run before it is stopped, in minutes —
    /// [`DEFAULT_SCRIPT_TIMEOUT_MINUTES`] unless written, and never more than
    /// [`MAX_SCRIPT_TIMEOUT_MINUTES`].
    pub timeout_minutes: i64,
}

/// **Who carries one step out at one placement** — chosen where the action is placed, step by step.
/// It is the first of the three a step's agent is chosen from: a step with no row here falls back to the
/// default of the role whose round reaches the placement ([`AutomationRole`]), and then to Amenbo's own
/// ([`crate::ops::automation_run::Launcher::default_agent`]). Where none of the three names an agent,
/// the launch check refuses a run that would open the step.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationPlacementStep {
    pub id: i64,
    pub placement_id: i64,
    pub step_id: i64,
    pub agent: String,
    /// `None` leaves the agent's own default model.
    #[serde(default)]
    pub model: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One role defined in an automation** — a name and an icon a person knows it by, the way it works,
/// and the agent and model its steps fall back to.
///
/// It is not the task's assignee, which says whether a person or an AI is to do the task: a role is one
/// of the parts an automation is split into, and the two are kept apart.
///
/// **The way it works is where its round starts** (`entry_placement_id`), a placement of the same
/// automation. `None` while it is still being built.
///
/// **`agent` and `model` are defaults, nothing more.** A step's agent is chosen from three, in order: the
/// choice made for the step where its action is placed ([`AutomationPlacementStep`]), then this default
/// for every placement the role's round reaches from `entry_placement_id` — up to where another
/// role's round begins — then Amenbo's own
/// ([`crate::ops::automation_run::Launcher::default_agent`]). A placement more than one round reaches
/// takes the first of those roles in the order they are defined in. `model` is named only beside an
/// agent and comes with it, and `None` leaves the agent's own default.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationRole {
    pub id: i64,
    pub automation_id: i64,
    pub name: String,
    /// **How many are in it** — how many tasks under this role may be under way at once. From 1 up
    /// to [`MAX_ROLE_HEADCOUNT`], [`DEFAULT_ROLE_HEADCOUNT`] until somebody changes it. It is part of
    /// the role, so a saved version keeps it; one saved without it reads as the default. A launch
    /// copies it as it opens ([`AutomationLaunchRole`]), so one saved takes hold from the next launch.
    #[serde(default = "default_role_headcount")]
    pub headcount: u32,
    /// **The order it takes its tasks in** — which of the tasks not started under it is reserved first.
    /// [`TakeOrder::Priority`] until somebody changes it. It is part of the role, so a saved version
    /// keeps it; one saved without it reads as the default.
    #[serde(default)]
    pub take_order: TakeOrder,
    /// **How its round starts** — by a task of it, or by a trigger aimed at it (`AMB-D-1127`).
    /// [`RoleStart::Task`] until somebody changes it. It is part of the role, so a saved version keeps
    /// it; one saved without it reads as the default.
    #[serde(default)]
    pub starts_by: RoleStart,
    /// The icon it is drawn with, by the name the GUI knows it under, or `None` for none chosen.
    #[serde(default)]
    pub icon: Option<String>,
    /// The placement its round starts at, or `None`.
    #[serde(default)]
    pub entry_placement_id: Option<i64>,
    /// The agent its steps fall back to, or `None` for none.
    #[serde(default)]
    pub agent: Option<String>,
    /// The model beside `agent`, or `None` for the agent's own default.
    #[serde(default)]
    pub model: Option<String>,
    /// **Its place in the ranking of the automation's roles** ([`Automation::prioritized`],
    /// `AMB-D-1267`): 1 is the top. Either every role of an automation has one, 1 to how many there are
    /// with none shared, or none has: none is ranked until a person first turns the ranking on, which
    /// numbers them in the order they are defined in. Turned off, the numbers stay, so turning it on
    /// again finds the order it left. A role added to a ranked automation goes to the bottom, and one
    /// deleted closes the gap. Apart from `order_key` (`AMB-D-1266`). It is part of the role, so a saved
    /// version keeps it.
    ///
    /// **Left out of the JSON when `None`**, for the reason [`AutomationPort::place_at`] is: a saved
    /// version is compared with the live roles as JSON, and one saved before roles were ranked has no
    /// such key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u32>,
    /// The order the roles are defined in.
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Default for AutomationRole {
    fn default() -> Self {
        AutomationRole {
            id: 0,
            automation_id: 0,
            name: String::new(),
            headcount: DEFAULT_ROLE_HEADCOUNT,
            take_order: TakeOrder::Priority,
            starts_by: RoleStart::Task,
            icon: None,
            entry_placement_id: None,
            agent: None,
            model: None,
            priority: None,
            order_key: String::new(),
            created_at: Timestamp::default(),
            updated_at: Timestamp::default(),
        }
    }
}

/// **A setting, declared by an action and answered where it is placed.** The action's row is the
/// declaration alone, so its `value` is `None`; each placement of that action carries a row of its own
/// under the same `name`, and that is where the answer written while building sits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationCfg {
    pub id: i64,
    pub owner_kind: AutomationCfgOwner,
    pub owner_id: i64,
    pub name: String,
    pub kind: AutomationCfgKind,
    pub required: bool,
    /// The choices, as JSON, for `kind = Choice`. `None` for every other kind.
    #[serde(default)]
    pub options: Option<String>,
    /// The answer written while building, as JSON. `None` on the action's declaration row.
    #[serde(default)]
    pub value: Option<String>,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **A way out of a step or an action**, named by whoever built it. Which one the agent took is the
/// whole condition the next box is chosen by. Every owner is born with [`DONE_EXIT`] and
/// [`ERROR_EXIT`], and none goes without a name (v74 named the ones written before).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationExit {
    pub id: i64,
    pub owner_kind: AutomationOwner,
    pub owner_id: i64,
    pub name: String,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **What a step or an action takes in, and what a way out of it hands on.** One record for both, told
/// apart by `direction`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationPort {
    pub id: i64,
    pub owner_kind: AutomationPortOwner,
    pub owner_id: i64,
    pub direction: AutomationPortDirection,
    pub name: String,
    pub kind: AutomationPortKind,
    pub required: bool,
    pub order_key: String,
    /// **Where the file a file output carries is put back**, relative to the step's working folder — a
    /// file output's alone. `None` leaves the file where the step wrote it.
    ///
    /// **Left out of the JSON when unwritten**, for the reason [`AutomationStep::expected_minutes`] is:
    /// a saved version is compared with the live ports as JSON, and one saved before ports said this has
    /// no such key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place_at: Option<String>,
    /// **The extension the file a file output carries is named with**, its dot included (`.json`) — a
    /// file output's alone. An output with a [`AutomationPort::place_at`] is named with that path's
    /// extension instead, and one that says neither with `.md`. Left out of the JSON when unwritten, as
    /// `place_at` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    /// **What Amenbo fills this output with when the step fell over** (`AMB-D-1234`) — set on the three
    /// outputs every error way out carries ([`AutomationPortFill`]), and `None` on every port a person
    /// declared. A person neither renames nor deletes one of these, and no step writes it. Left out of
    /// the JSON when `None`, as `place_at` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fills: Option<AutomationPortFill>,
    /// **Where this port's file is put inside the clean room's temporary folder**, relative to it
    /// (`src/score.abc`) — an input (value or file) of a clean-room step, or a file output of one of its
    /// ways out, alone. Whoever builds the step decides it: the room names nothing at random
    /// (`AMB-D-1240`). Left out of the JSON when unwritten, as `place_at` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
    /// **The file of the clean room this file output rewrites in place** (`AMB-D-1245`): an input of the
    /// same step carrying a file, or a file the step is handed. The output then says no
    /// [`AutomationPort::room_path`] of its own: it is read from where the file it names is put. A file
    /// output of a clean-room step's way out other than the error one alone. Left out of the JSON when
    /// unwritten, as `place_at` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<AutomationRewrite>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **Which file of the clean room a file output rewrites** ([`AutomationPort::rewrites`],
/// `AMB-D-1245`): an input of the step carrying a file, or a file the step is handed. The two are told
/// apart because their ids are counted apart. A value is never rewritten: it is read with the blanks at
/// either end cut off, so it would change though the agent changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationRewrite {
    /// An [`AutomationPort`] of the step: an input carrying a file.
    Input(i64),
    /// An [`AutomationStepFile`] of the step.
    File(i64),
}

impl AutomationRewrite {
    /// The word stored for which of the two it is (`automation_port.rewrites_kind`).
    pub fn kind_str(&self) -> &'static str {
        match self {
            AutomationRewrite::Input(_) => "input",
            AutomationRewrite::File(_) => "file",
        }
    }

    /// The id of the row it names (`automation_port.rewrites_id`).
    pub fn id(&self) -> i64 {
        match self {
            AutomationRewrite::Input(id) | AutomationRewrite::File(id) => *id,
        }
    }

    /// Read back off the two columns it is stored in.
    pub fn parse(kind: &str, id: i64) -> Option<AutomationRewrite> {
        match kind {
            "input" => Some(AutomationRewrite::Input(id)),
            "file" => Some(AutomationRewrite::File(id)),
            _ => None,
        }
    }
}

/// **One of the three outputs Amenbo fills on an error way out** (`AMB-D-1234`): the kind of failure,
/// why, and the time the step can be tried again from. Every error way out carries all three, none of
/// them required, under the names [`Self::name`] gives — names no person's output on that way out may
/// take. Which row is which is read off this, never off the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPortFill {
    /// One word of [`crate::ops::automation_failure::FailureKind`].
    Kind,
    /// What went wrong, as the step's report says it.
    Reason,
    /// When the step can be tried again, as RFC 3339 in UTC — what the built-in "wait" reads as the time
    /// to wait until. Empty where the failure says no such time.
    Time,
}

impl AutomationPortFill {
    /// The three, in the order an error way out lists them.
    pub const ALL: [AutomationPortFill; 3] =
        [AutomationPortFill::Kind, AutomationPortFill::Reason, AutomationPortFill::Time];

    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPortFill::Kind => "kind",
            AutomationPortFill::Reason => "reason",
            AutomationPortFill::Time => "time",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPortFill> {
        match s {
            "kind" => Some(AutomationPortFill::Kind),
            "reason" => Some(AutomationPortFill::Reason),
            "time" => Some(AutomationPortFill::Time),
            _ => None,
        }
    }

    /// **The name the output is declared under** — one fixed word, whatever language the app is shown in,
    /// as [`DONE_EXIT`] is.
    pub fn name(&self) -> &'static str {
        match self {
            AutomationPortFill::Kind => "種類",
            AutomationPortFill::Reason => "理由",
            AutomationPortFill::Time => "時刻",
        }
    }
}

/// **A file a step is handed to read** — one file, named one by one: no glob and no folder. `path` is
/// relative to the step's working folder, and `name` is what the step's prompt reads it by, unique within
/// the step. A file not there stops the step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationStepFile {
    pub id: i64,
    pub step_id: i64,
    pub name: String,
    pub path: String,
    /// **Where the file is put inside the clean room's temporary folder**, relative to it, as
    /// [`AutomationPort::room_path`] is — a clean-room step's file alone. Left out of the JSON when
    /// unwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **An MCP server a clean-room step is handed** — one inspection tool the agent may call, started over
/// stdio as `command` with `args`. Only a step run in a clean room declares one: what is handed is
/// passed to the agent with `--mcp-config`, and every other MCP server it might otherwise read is left
/// out (`AMB-D-1225`). `name` is what the agent's tools are named under (`mcp__<name>__<tool>`), unique
/// within the step.
///
/// `tools` are the tools of the server the agent is let use, by the server's own names for them. None
/// written lets it use every tool the server has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationStepMcp {
    pub id: i64,
    pub step_id: i64,
    pub name: String,
    /// The program the server is started as, by its path or by a name the machine's `PATH` reaches.
    pub command: String,
    /// One argument per entry, handed to the program as it is. Left out of the JSON when none, as
    /// [`AutomationStepFile::room_path`] is when unwritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The tools the agent is let use. Left out of the JSON when none, which lets it use them all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **What happens after a way out is taken.** The edge carries no condition of its own: the exit *is*
/// the condition.
///
/// `owner_kind` says which picture the line is drawn on, and with it what `from_id` and `to_id` name —
/// a placement on an automation, a step inside an action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationEdge {
    pub id: i64,
    pub owner_kind: AutomationPictureOwner,
    pub owner_id: i64,
    pub from_id: i64,
    /// The way out this edge hangs on — the [`AutomationExit`] row, not its name, so renaming the way
    /// out leaves the edge on it (`AMB-D-961`). On an automation's picture it is a way out of the action
    /// the placement stands on; on an action's, a way out of the step.
    pub exit_id: i64,
    /// Where it goes, for `ends = Go`. `None` for the three that go to no box of this picture.
    #[serde(default)]
    pub to_id: Option<i64>,
    pub ends: AutomationEnds,
    /// The way out of the action the run leaves by, for `ends = Exit` — one the action this picture
    /// belongs to declares. `None` on every other `ends`.
    #[serde(default)]
    pub exit_to_id: Option<i64>,
    /// How often this edge may be taken for one task. `None` is no limit, which is the right answer for
    /// an edge into a box that takes a fresh task. **Counted only while the edge goes back**
    /// ([`crate::ops::automation::lines_back`]); on a line going down it is carried and not counted.
    #[serde(default)]
    pub max_times: Option<i64>,
    pub order_key: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **What is handed from one box to the next**, on either of the two pictures an [`AutomationEdge`] is
/// drawn on. The way out it leaves by and the ports at either end are keyed, so renaming either leaves
/// the wire on it (`AMB-D-961`). One action placed twice on an automation gives two placements declaring
/// the same port rows, so `from_id` and `to_id` are what say which of them is meant.
///
/// On an action's picture either end may be [`ACTION_BOUNDARY`] instead of a step, which is how what the
/// action declares reaches what is inside it. Out of the boundary comes an input the action declares
/// (`from_exit_id` is `None` — an action's inputs hang on the action, not on a way out); into it goes
/// an output declared on the way out of the action that this way out of the step returns to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationWire {
    pub id: i64,
    pub owner_kind: AutomationPictureOwner,
    pub owner_id: i64,
    pub from_id: i64,
    #[serde(default)]
    pub from_exit_id: Option<i64>,
    /// The port it leaves from — an output on that way out, or, from [`ACTION_BOUNDARY`], an input the
    /// action declares. Keyed, so renaming the port leaves the wire on it (`AMB-D-961`).
    pub from_port_id: i64,
    pub to_id: i64,
    /// The port it lands on — an input of the box, or, into [`ACTION_BOUNDARY`], an output on the way
    /// out of the action the source returns to.
    pub to_port_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One saved version of an action a person wrote** — what was inside it at the moment it was saved,
/// copied whole and never rewritten. A placement stands on one ([`AutomationPlacement::version`]), so
/// writing on in the action changes no automation until a placement is moved onto a newer version.
///
/// The JSON fields are the rows as they stood, each its own record under its own id: ids are never
/// reused, so the edges and wires here key their ways out and ports exactly as the rows did
/// (`AMB-D-961`), and a row deleted from the action afterwards still means the same thing here.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationActionVersion {
    pub id: i64,
    pub action_id: i64,
    /// Counts up from 1 within one action.
    pub version: i64,
    /// The step the copy opens first, by its id in `steps`, or `None` where the action had none.
    #[serde(default)]
    pub entry_step_id: Option<i64>,
    /// The steps — JSON, [`AutomationStep`]s.
    pub steps: String,
    /// The ways out of the action and of each step — JSON, [`AutomationExit`]s.
    pub exits: String,
    /// The inputs of the action and of each step, and the outputs on every one of those ways out —
    /// JSON, [`AutomationPort`]s.
    pub ports: String,
    /// The settings the action declares — JSON, [`AutomationCfg`]s.
    pub cfgs: String,
    /// The edges drawn inside the action — JSON, [`AutomationEdge`]s.
    pub edges: String,
    /// The wires drawn inside the action — JSON, [`AutomationWire`]s.
    pub wires: String,
    /// [`AutomationAction::one_at_a_time`] as it stood when this version was saved.
    #[serde(default)]
    pub one_at_a_time: bool,
    /// The files each step is handed to read — JSON, [`AutomationStepFile`]s. A version saved before
    /// steps were handed files holds `[]`, and a row written without the column `''`; both read as none.
    #[serde(default)]
    pub files: String,
    /// The MCP servers each clean-room step is handed — JSON, [`AutomationStepMcp`]s. A version saved
    /// before steps were handed servers holds `[]`, and a row written without the column `''`; both read
    /// as none.
    #[serde(default)]
    pub mcp: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One saved version of an automation** — its picture at the moment it was saved, copied whole and
/// never rewritten. A run reads one of these, and names which ([`AutomationRun::automation_version`]).
///
/// The six JSON fields are the rows as they stood, each its own record under its own id, for the reason
/// [`AutomationActionVersion`]'s are (`AMB-D-961`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationVersion {
    pub id: i64,
    pub automation_id: i64,
    /// Counts up from 1 within one automation.
    pub version: i64,
    /// The placements, each with the version of its action it stood on — JSON, [`AutomationPlacement`]s.
    pub placements: String,
    /// The answers written for each placement's settings — JSON, [`AutomationCfg`]s.
    pub cfgs: String,
    /// The agents and models chosen for each placement's steps — JSON, [`AutomationPlacementStep`]s.
    pub placement_steps: String,
    /// The edges drawn on the automation — JSON, [`AutomationEdge`]s.
    pub edges: String,
    /// The wires drawn on the automation — JSON, [`AutomationWire`]s.
    pub wires: String,
    /// The roles defined in the automation — JSON, [`AutomationRole`]s. A version saved before roles
    /// existed holds `[]`.
    #[serde(default)]
    pub roles: String,
    /// [`Automation::run_limit`] as it stood when this version was saved. `None` on a version saved
    /// before automations had one.
    #[serde(default)]
    pub run_limit: Option<u32>,
    /// [`Automation::prioritized`] as it stood when this version was saved. `false` on a version saved
    /// before automations had it. The ranking itself is on the roles ([`AutomationRole::priority`]).
    #[serde(default)]
    pub prioritized: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

// ───────────────────────── automation: what ran ─────────────────────────

/// Where one launch of an automation stands — the runs it started side by side, taken together
/// ([`AutomationLaunch`]).
///
/// `Running` starts a run into a role's free seat while that role has a task to take, and stays so with
/// no run under way. `Paused` starts no run: a person paused it, and each run under way was asked to
/// pause too. `Ended` is over — a person stopped it, and no run is started in it again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationLaunchStatus {
    #[default]
    Running,
    Paused,
    Ended,
}

impl AutomationLaunchStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationLaunchStatus::Running => "running",
            AutomationLaunchStatus::Paused => "paused",
            AutomationLaunchStatus::Ended => "ended",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationLaunchStatus> {
        match s {
            "running" => Some(AutomationLaunchStatus::Running),
            "paused" => Some(AutomationLaunchStatus::Paused),
            "ended" => Some(AutomationLaunchStatus::Ended),
            _ => None,
        }
    }
}

/// **One launch of an automation — the runs it starts side by side, taken as one.**
///
/// A person launches an automation once, and the launch runs as many runs of each role at once as that
/// role's headcount ([`crate::ops::automation_run::seats`]) while it has tasks to take: where one run
/// ends, the next is started in the same launch ([`crate::ops::automation_run::top_up`]). A run one
/// of its triggers starts, or one started once a task turns up for an automation waiting on one, joins
/// the launch standing; where none is standing, it opens one. An automation has at most one launch that has not ended.
///
/// Pausing, picking up and stopping a launch acts on each run under way in it
/// ([`crate::ops::automation_stop::pause_launch`] and the ops beside it). It stays open with no run under
/// way, and ends only where a person stops it ([`crate::ops::automation_stop::stop_launch`],
/// [`crate::ops::automation_stop::cancel_launch`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationLaunch {
    pub id: i64,
    pub automation_id: i64,
    /// The project the automation was launched from, as its runs carry it.
    pub project_id: i64,
    pub status: AutomationLaunchStatus,
    /// Who pressed launch. `None` for one a trigger, or a task turning up, opened.
    #[serde(default)]
    pub started_by_kind: Option<ActorKind>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// **The most runs that go at once in this launch**, across its roles — the run limit copied from the
    /// newest saved version when the launch opened ([`Automation::run_limit`]), then changed on the launch
    /// alone ([`crate::ops::automation_run::launch_limit_set`]), as a role's headcount is
    /// ([`AutomationLaunchRole`]). `None` is no limit.
    #[serde(default)]
    pub run_limit: Option<u32>,
    /// **Whether its roles are ranked** (`AMB-D-1267`) — [`Automation::prioritized`] copied from the
    /// newest saved version when the launch opened, then changed on the launch alone
    /// ([`crate::ops::automation_run::launch_priority_set`]), as `run_limit` is. The ranking itself is on
    /// its roles ([`AutomationLaunchRole::priority`]).
    #[serde(default)]
    pub prioritized: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **How many are in one role for one launch** ([`AutomationLaunch`]) — the role's headcount copied from
/// the newest saved version when the launch opened, then changed on the launch alone
/// ([`crate::ops::automation_run::launch_headcount_set`]). The definition is left as it is: a headcount
/// saved takes hold from the next launch, and once this one ends the next copies the definition again.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationLaunchRole {
    pub id: i64,
    pub launch_id: i64,
    /// The role, as the saved version names it — a plain id, kept whether or not the role is still in
    /// the draft.
    pub role_id: i64,
    /// From 1 up to [`MAX_ROLE_HEADCOUNT`].
    pub headcount: u32,
    /// **The role is stopped taking tasks for this launch** — "stop once the task is done"
    /// ([`crate::ops::automation_stop::hold_launch_role`]). Its runs finish the task they are on and take
    /// no new one, and its free seats stay empty until it is taken up again
    /// ([`crate::ops::automation_stop::release_launch_role`]). Apart from `headcount`, which stays as
    /// it was: taken up again, the role fills its seats back up to it.
    #[serde(default)]
    pub held: bool,
    /// **Its place in the launch's ranking of the roles** ([`AutomationLaunch::prioritized`]), 1 the top —
    /// [`AutomationRole::priority`] copied when the launch opened, then changed on the launch alone
    /// ([`crate::ops::automation_run::launch_priority_set`]). Either every row of a launch has one, none
    /// shared, or none has. A row written for a role saved after the launch opened goes to the bottom.
    /// Kept while the ranking is off, so turning it on again finds the order it left.
    #[serde(default)]
    pub priority: Option<u32>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One pending start of a role started by a trigger** (`AMB-D-1259`) — written each time a trigger aimed
/// at the role says to start, whether or not a seat is free or the run limit is reached, and taken by a
/// round of a run in one of the role's seats. Waiting is counted from [`Self::created_at`]
/// (`AMB-D-1260`).
///
/// It keeps what the trigger handed on until a round takes it (`AMB-D-1264`): the title, notes, data and
/// key here, and the files attached to it ([`AttachmentTarget::AutomationPendingStart`]). The round that
/// takes it holds it ([`Self::run_id`]) until it is over: one that goes on to its next round or ends
/// lets it go, and one that fails puts it back to wait for the task the failure was filed as
/// ([`Self::incident_task_id`], `AMB-D-1263`). It goes with its role and its automation, and when the
/// role comes to start by a task ([`crate::ops::automation::pending_start_delete`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationPendingStart {
    pub id: i64,
    pub automation_id: i64,
    /// The role it is a start of, one started by a trigger ([`RoleStart::Trigger`]).
    pub role_id: i64,
    /// The role's name as it was when the pending start was written ('' for blank).
    pub role_name: String,
    /// The trigger that wrote it. `None` where the trigger has since been taken out.
    #[serde(default)]
    pub trigger_id: Option<i64>,
    /// The trigger's name as it was when the pending start was written ('' for blank).
    pub trigger_name: String,
    /// The key the trigger handed on (`AMB-D-1261`), `None` for none.
    #[serde(default)]
    pub key: Option<String>,
    /// The title the trigger handed on, `None` for none.
    #[serde(default)]
    pub title: Option<String>,
    /// The notes the trigger handed on, `None` for none.
    #[serde(default)]
    pub notes: Option<String>,
    /// The data the trigger handed on, as JSON text of at most [`MAX_TRIGGER_DATA_BYTES`], `None` for none.
    #[serde(default)]
    pub data: Option<String>,
    /// **The run whose round took it** — `None` while it waits. A round under way holds it, so its key
    /// counts as that run's (`AMB-D-1261`); `SET NULL` puts it back to wait where the run is deleted.
    #[serde(default)]
    pub run_id: Option<i64>,
    /// **The task filed where the round that took it failed** (`AMB-D-1263`) — it waits again, and no
    /// round takes it until that task is closed. `None` where no round that took it failed, and where
    /// that task has since been deleted (`SET NULL`).
    #[serde(default)]
    pub incident_task_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **The triggers held, of every project or of one** (`AMB-D-1275`) — while it holds, no trigger it
/// covers starts: it files no task and writes no pending start. The runs already under way go on as they
/// were. One row for every project at most, and one for each project.
///
/// It holds until [`Self::until`], or until somebody resumes the triggers where that is `None`. Past
/// it, the row holds nothing, and reads as if it were not there: the triggers resume by themselves, and a
/// trigger whose time came while they were held starts once, at the next look
/// ([`crate::ops::automation_run::fire`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationTriggerHold {
    pub id: i64,
    /// The project whose triggers it holds — `None` for every project's.
    #[serde(default)]
    pub project_id: Option<i64>,
    /// When the triggers began to be held. A hold made again after one ran out begins again; one whose
    /// end is moved while it holds keeps when it began. A trigger counts as met while it holds only where
    /// a look found so at or after this ([`AutomationTrigger::met_while`]), so one begun again counts afresh.
    pub held_at: Timestamp,
    /// When it stops holding — `None` for until somebody resumes the triggers.
    #[serde(default)]
    pub until: Option<Timestamp>,
    /// Who held them, a person or their AI.
    #[serde(default)]
    pub held_by_kind: Option<ActorKind>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AutomationTriggerHold {
    /// Whether it holds the triggers at `now`: it has no end, or `now` is before it.
    pub fn holds_at(&self, now: Timestamp) -> bool {
        self.until.is_none_or(|until| now < until)
    }
}

/// Where one run of one automation stands (`AMB-D-955`).
///
/// `Running` is where every launch begins, so a launch never waits (`AMB-D-947`): one past the
/// automation's headcount is refused rather than queued. `Paused` keeps the place. The
/// three ends say what happened rather than how it was reached: `Completed` is the picture run out —
/// for a run that goes round once per task, the entry finding no task left to take — `Failed` is a run
/// that could not get there, and `Canceled` is a person who said stop.
///
/// **`Completed` is not success.** Reaching the end of the picture says nothing about whether the work
/// went well — an automation can wire a "could not fix it" way out to the end — and nothing here judges
/// that, so the word does not claim it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationRunStatus {
    #[default]
    Running,
    Paused,
    Completed,
    Failed,
    Canceled,
}

impl AutomationRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationRunStatus::Running => "running",
            AutomationRunStatus::Paused => "paused",
            AutomationRunStatus::Completed => "completed",
            AutomationRunStatus::Failed => "failed",
            AutomationRunStatus::Canceled => "canceled",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationRunStatus> {
        match s {
            "running" => Some(AutomationRunStatus::Running),
            "paused" => Some(AutomationRunStatus::Paused),
            "completed" => Some(AutomationRunStatus::Completed),
            "failed" => Some(AutomationRunStatus::Failed),
            "canceled" => Some(AutomationRunStatus::Canceled),
            _ => None,
        }
    }
}

/// Why a run failed — carried only by a [`AutomationRunStatus::Failed`] run.
///
/// It is stored rather than worked out afterwards: the records show a crash (the step execution is left
/// `failed`) and say nothing about a loop that ran out of turns, an agent that was not there, or an input
/// nothing filled. A person who pressed stop is not here: that run is `Canceled`, and the person knows
/// why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationStoppedReason {
    Crashed,
    MaxTimes,
    NoAgent,
    /// A step's required input had nothing to fill it ([`crate::ops::automation_step`]).
    NoInput,
    /// Nothing was left for it to open: the version it points at stopped leading anywhere while it was
    /// out ([`crate::ops::automation_run::Waiting::NoWayOn`]), or a way out leads to a spot that version
    /// does not hold.
    NoWayOn,
    /// A step left through a way out the picture wires to halt the run — an ending the author of the
    /// automation chose, rather than one the machinery ran into. Its round is filed as any failure's is.
    Halted,
    /// The run went on — to the next task, or to its end — with the task it had taken still in progress
    /// (`AMB-D-967`). The launch check refuses a picture that can do this, so reaching it means the
    /// check missed a line: the machinery's fault, not the author's and not the agent's.
    LeftTaskOpen,
    /// The run came back to where its round starts, the automation had been saved since the version it
    /// points at, and the newer
    /// version did not pass the check a launch asks — or starts by filing a task, which only a launch is
    /// handed what to file ([`crate::ops::automation_run::take_up_newer`]). What it did not pass is kept
    /// on the run ([`AutomationRun::stopped_detail`]).
    FailedCheck,
}

impl AutomationStoppedReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationStoppedReason::Crashed => "crashed",
            AutomationStoppedReason::MaxTimes => "max_times",
            AutomationStoppedReason::NoAgent => "no_agent",
            AutomationStoppedReason::NoInput => "no_input",
            AutomationStoppedReason::NoWayOn => "no_way_on",
            AutomationStoppedReason::Halted => "halted",
            AutomationStoppedReason::LeftTaskOpen => "left_task_open",
            AutomationStoppedReason::FailedCheck => "failed_check",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationStoppedReason> {
        match s {
            "crashed" => Some(AutomationStoppedReason::Crashed),
            "max_times" => Some(AutomationStoppedReason::MaxTimes),
            "no_agent" => Some(AutomationStoppedReason::NoAgent),
            "no_input" => Some(AutomationStoppedReason::NoInput),
            "no_way_on" => Some(AutomationStoppedReason::NoWayOn),
            "halted" => Some(AutomationStoppedReason::Halted),
            "left_task_open" => Some(AutomationStoppedReason::LeftTaskOpen),
            "failed_check" => Some(AutomationStoppedReason::FailedCheck),
            _ => None,
        }
    }
}

/// **Which of the two pauses a paused run stopped at** — carried only by a
/// [`AutomationRunStatus::Paused`] run.
///
/// It is stored because the request that brought the pause about is spent by it: both
/// `pause_requested` and `pause_before_next_task` are cleared when the run reaches `paused`, and the
/// two pauses are not picked up again alike (`AMB-D-1015`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationPauseKind {
    /// At the end of an action (`AMB-D-1002`): the run may be partway through a task.
    EndOfAction,
    /// Before the built-in that takes a task (`AMB-D-1009`): the run holds no task.
    BeforeNextTask,
}

impl AutomationPauseKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationPauseKind::EndOfAction => "end_of_action",
            AutomationPauseKind::BeforeNextTask => "before_next_task",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationPauseKind> {
        match s {
            "end_of_action" => Some(AutomationPauseKind::EndOfAction),
            "before_next_task" => Some(AutomationPauseKind::BeforeNextTask),
            _ => None,
        }
    }
}

/// **One run of one automation** — one of the runs a launch starts side by side ([`AutomationLaunch`]).
///
/// `pause_requested` is the gap between the button and the pause: an action is under way and is not cut
/// in half, so the request is recorded and the run reaches `paused` when that action ends
/// (`AMB-D-1002`).
///
/// `pause_before_next_task` is the same gap, one task wide: the run goes on until it next reaches the
/// built-in that takes a task, and reaches `paused` there without taking one (`AMB-D-1009`).
///
/// Reaching `paused` spends both requests; `pause_kind` is what is left of them — which of the two the
/// run stopped at (`AMB-D-1015`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationRun {
    pub id: i64,
    pub automation_id: i64,
    /// The project the automation was launched from, carried here so a run can be found without
    /// walking back through a definition that may since have been archived.
    pub project_id: i64,
    /// The launch it was started in ([`AutomationLaunch`]). `None` for a run written before launches
    /// were kept, and for a test run, which is thrown away and belongs to none.
    #[serde(default)]
    pub launch_id: Option<i64>,
    pub status: AutomationRunStatus,
    pub pause_requested: bool,
    /// Asked to pause before it takes its next task
    /// ([`crate::ops::automation_stop::pause_run_before_next_task`]).
    #[serde(default)]
    pub pause_before_next_task: bool,
    /// Which pause it stopped at. Set only while `status` is `Paused`.
    #[serde(default)]
    pub pause_kind: Option<AutomationPauseKind>,
    /// Why it failed. Set only while `status` is `Failed`.
    #[serde(default)]
    pub stopped_reason: Option<AutomationStoppedReason>,
    /// Who pressed launch. `None` for a run whose launcher said nothing about itself, and for one
    /// that one of an automation's triggers started, which nobody pressed ([`AutomationTrigger`]).
    #[serde(default)]
    pub started_by_kind: Option<ActorKind>,
    /// When it began. Set at launch, since a launch starts on the spot (`AMB-D-947`); `None` only on a
    /// run written by a build that could still leave one waiting.
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// When a person said they had seen this failure. Only a `Failed` run is ever acknowledged, and it
    /// stays at the top of the runs tab until it is (`AMB-D-955`).
    #[serde(default)]
    pub acknowledged_at: Option<Timestamp>,
    /// Who acknowledged it, a person or their AI (`AMB-D-989`). Set with `acknowledged_at`; a mark
    /// written before a CLI could set one is a person's, since the app's button was the only way.
    #[serde(default)]
    pub acknowledged_by_kind: Option<ActorKind>,
    /// **What a person handed over to file the task a run started by filing**, as JSON — kept on runs
    /// launched before what is handed was filed as a task ahead of the run (`AMB-D-1123`). No run is
    /// written with one now, and nothing reads it: what a launch is handed is filed as a task with a
    /// role before the run starts ([`crate::ops::automation_run::HandedAtLaunch`]).
    #[serde(default)]
    pub handed_task: Option<String>,
    /// **What a run failed with [`AutomationStoppedReason::FailedCheck`] did not pass**, as the refusal
    /// said it. `None` for every other run.
    #[serde(default)]
    pub stopped_detail: Option<String>,
    /// **The role the run is a seat of** ([`AutomationRole`]) — set at launch and never changed while
    /// the run lasts. The run takes only tasks worked under it
    /// ([`crate::ops::automation_run::roles_started`]). `None` for a run of an automation none of whose
    /// roles names where its round starts, for a run that ended before runs were given one (v128), and
    /// where the role has since been taken out (`SET NULL`).
    #[serde(default)]
    pub role_id: Option<i64>,
    /// **The name of the trigger that started the run** ([`AutomationTrigger::name`]), as it was then —
    /// blank where the trigger had none. `None` for a run a trigger did not start, and for every run
    /// started from v169 on: what a trigger hands on is kept on its pending start, and a round reads it
    /// from there ([`AutomationPendingStart`], `AMB-D-1264`).
    #[serde(default)]
    pub start_trigger: Option<String>,
    /// **What the trigger that started the run handed on** ([`TriggerTask`]): its title, notes and data
    /// (JSON), each `None` where it handed none. Its files are attached to the run
    /// ([`AttachmentTarget::AutomationRun`]). All `None` on a run a trigger did not start, and on every
    /// run started from v169 on, as [`Self::start_trigger`] is.
    #[serde(default)]
    pub start_title: Option<String>,
    /// The notes the trigger handed on, as [`Self::start_title`] is kept.
    #[serde(default)]
    pub start_notes: Option<String>,
    /// The data (JSON) the trigger handed on, as [`Self::start_title`] is kept.
    #[serde(default)]
    pub start_data: Option<String>,
    /// **The key the trigger handed on** (`AMB-D-1137`), kept only on a run a trigger started straight
    /// into a role started by a trigger before v169 — `None` on every other run, and where it handed
    /// none. While this run is running or paused, a trigger writes no pending start of the same role
    /// with the same key ([`crate::ops::automation_run::fire`]); from v169 on, the key is the pending
    /// start's ([`AutomationPendingStart::key`], `AMB-D-1261`).
    #[serde(default)]
    pub start_key: Option<String>,
    /// **The trigger that started the run in a role started by a trigger** ([`AutomationTrigger`],
    /// `AMB-D-1127`) — set at launch, on runs started from v140 until v169. `None` for a run started
    /// any other way, and for every run started since: a run in a role started by a trigger takes the
    /// role's pending starts ([`AutomationPendingStart`]), each written by a trigger of its own.
    #[serde(default)]
    pub trigger_id: Option<i64>,
    /// **The task filed where this run, started by a trigger before v169, failed** (`AMB-D-1128`).
    /// `None` for every other run: since v169 the task is filed on the pending start the round took
    /// ([`AutomationPendingStart::incident_task_id`], `AMB-D-1263`).
    #[serde(default)]
    pub incident_task_id: Option<i64>,
    /// **The saved version of the automation the run reads** ([`AutomationVersion::version`],
    /// `AMB-D-1219`) — the newest saved one at launch, moved on only where the run takes up a newer one
    /// before its next round ([`crate::ops::automation_run::take_up_newer`]). A saved version is never
    /// written on, so the run reads it as it was launched on. `None` on a run that had ended before runs
    /// pointed at a version (v154).
    #[serde(default)]
    pub automation_version: Option<i64>,
    /// **Amenbo's own default agent as it stood for this run**
    /// ([`crate::ops::automation_run::Launcher::default_agent`]) — the one setting of this machine's a
    /// step falls back to, kept so the version reads the same for as long as the run goes. Set again where
    /// the run takes up a newer version. `None` where none was set.
    #[serde(default)]
    pub default_agent: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **Which step a run opens, or opened** — the step `step_id` of the placement `placement_id`, as version
/// `automation_version` of the automation holds it (`AMB-D-1219`). What a step execution names
/// ([`AutomationRunStep::def_key`]) and what a step as a run reads it is found by
/// ([`AutomationRunDef::key`]).
///
/// Each part is `None` only on a step execution carried in from a copy that named none (v154).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RunDefKey {
    #[serde(default)]
    pub automation_version: Option<i64>,
    #[serde(default)]
    pub placement_id: Option<i64>,
    #[serde(default)]
    pub step_id: Option<i64>,
}

/// **One step of one placement, as a run reads it** — assembled from the saved version the run points at
/// ([`crate::ops::automation_run::assemble`], `AMB-D-1219`) with the run's default agent put in, so every
/// run of one version reads the same. The three JSON fields hold what has no field of its own — the ways
/// out and each one's outputs, the step's inputs, and the settings' answers — and are read back whole.
///
/// A build before v154 wrote one of these down per step for every run, in a table v166 dropped. Those
/// copies carry their own `id` and `run_id`, and a run log written then keeps them under their id
/// ([`crate::run_log`]); one assembled now belongs to no row, and its `id` is 0.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationRunDef {
    pub id: i64,
    pub run_id: i64,
    /// Which spot of the picture this step stands on. Kept after that placement is taken off;
    /// `None` only where an earlier build cleared it.
    #[serde(default)]
    pub placement_id: Option<i64>,
    /// The action that placement stood on ([`AutomationPlacement::action_id`]), kept with it so a run
    /// still says which action it is inside once the placement is taken off. `None` on a row a build
    /// before this was kept wrote.
    #[serde(default)]
    pub action_id: Option<i64>,
    /// Whether one run at a time may be inside that action, as the version the placement stood on said
    /// ([`AutomationAction::one_at_a_time`]). Off on a row a build before this was kept wrote.
    #[serde(default)]
    pub one_at_a_time: bool,
    /// Which step of the placement's action this is. Kept after that step is deleted; `None`
    /// only where an earlier build cleared it.
    #[serde(default)]
    pub step_id: Option<i64>,
    pub name: String,
    /// The prompt as it read at launch.
    #[serde(default)]
    pub prompt: Option<String>,
    /// The built-in the step was, or `None` for one an agent carries out — what makes opening it carry
    /// it out in place rather than open a terminal. `agent` is empty on such a step.
    #[serde(default)]
    pub builtin: Option<String>,
    /// The version of the built-in the step was (`AMB-D-1000`): what its code reads to behave as the
    /// definition this step's ways out were written from.
    #[serde(default)]
    pub builtin_version: Option<i64>,
    /// The saved version of the automation this step was read from ([`AutomationVersion::version`]).
    /// `None` only on a copy a build before v154 took from a draft.
    #[serde(default)]
    pub automation_version: Option<i64>,
    /// The script the step was, or `None` for one that was not ([`StepScript`]).
    #[serde(default)]
    pub script: Option<StepScript>,
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    pub interactive: bool,
    #[serde(default)]
    pub work_dir_ref: Option<String>,
    pub report_to_task: bool,
    pub show_history: bool,
    #[serde(default)]
    pub show_notes: bool,
    #[serde(default)]
    pub show_decisions: bool,
    #[serde(default)]
    pub show_comments: bool,
    /// How long the step was expected to take, in minutes, as it stood at launch with
    /// [`DEFAULT_EXPECTED_MINUTES`] already put in where the step said nothing
    /// ([`AutomationStep::expected_minutes`]). `None` only on a row a build before this was kept wrote,
    /// which [`AutomationRunDef::expected_minutes_or_default`] reads as the default.
    #[serde(default)]
    pub expected_minutes: Option<i64>,
    /// Whether the step is run in a clean room ([`AutomationStep::clean_room`]). Off on a row a build
    /// before this was kept wrote.
    #[serde(default)]
    pub clean_room: bool,
    /// The files the step is handed to read — JSON ([`RunDefFile`]). Empty, or `[]`, on a step handed
    /// none and on a row a build before this was kept wrote.
    #[serde(default)]
    pub files: String,
    /// The MCP servers the step is handed — JSON ([`RunDefMcp`]). Empty, or `[]`, on a step handed none
    /// and on a row a build before this was kept wrote.
    #[serde(default)]
    pub mcp: String,
    /// The ways out, with the outputs declared on each — JSON ([`RunDefExit`]).
    pub exits: String,
    /// The inputs the step takes, each with the outputs wired into it — JSON ([`RunDefIn`]).
    pub ins: String,
    /// The settings and the answers written for them — JSON ([`RunDefCfg`]).
    pub cfg: String,
    /// **The roles whose round starts at this step** — JSON, an array of [`AutomationRole`] ids. A role
    /// names the placement its round starts at (`entry_placement_id`), and this is that placement's first
    /// step, as the roles stand in the version. `[]` on every other step, and on a row a build before
    /// roles were kept wrote.
    #[serde(default)]
    pub roles: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AutomationRunDef {
    /// **How long the step was expected to take**, in minutes: what the version says, or
    /// [`DEFAULT_EXPECTED_MINUTES`] on a row a build before that was kept wrote.
    pub fn expected_minutes_or_default(&self) -> i64 {
        self.expected_minutes.unwrap_or(DEFAULT_EXPECTED_MINUTES)
    }

    /// **The roles whose round starts at this step** ([`AutomationRunDef::roles`]) — none where its JSON
    /// is empty or does not read.
    pub fn role_ids(&self) -> Vec<i64> {
        serde_json::from_str(&self.roles).unwrap_or_default()
    }

    /// **The files the step is handed to read** ([`AutomationRunDef::files`]), in the order the step
    /// lists them — none where its JSON is empty or does not read.
    pub fn read_files(&self) -> Vec<RunDefFile> {
        serde_json::from_str(&self.files).unwrap_or_default()
    }

    /// **The MCP servers the step is handed** ([`AutomationRunDef::mcp`]), in the order the step lists
    /// them — none where its JSON is empty or does not read, and then the agent is handed no MCP server
    /// at all.
    pub fn read_mcp(&self) -> Vec<RunDefMcp> {
        serde_json::from_str(&self.mcp).unwrap_or_default()
    }

    /// **Which step this is** ([`RunDefKey`]) — what a step execution opened from it names.
    pub fn key(&self) -> RunDefKey {
        RunDefKey { automation_version: self.automation_version, placement_id: self.placement_id, step_id: self.step_id }
    }

    /// **The name one port of this step was declared under**, by the id the run's values key it by
    /// ([`RunDefPort::id`]) — an output on any of its ways out, or one of its inputs. `None` where the
    /// step declares no port of that id, or its JSON does not read.
    pub fn port_name(&self, port_id: i64) -> Option<String> {
        let exits: Vec<RunDefExit> = serde_json::from_str(&self.exits).ok()?;
        if let Some(port) = exits.iter().flat_map(|e| e.outs.iter()).find(|p| p.id == port_id) {
            return Some(port.name.clone());
        }
        let ins: Vec<RunDefIn> = serde_json::from_str(&self.ins).ok()?;
        ins.into_iter().find(|i| i.port.id == port_id).map(|i| i.port.name)
    }
}

/// One way out, as [`AutomationRunDef::exits`] holds it: which row it was, its name, and what leaves
/// through it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefExit {
    /// The [`AutomationExit`] row this was read from — what `step-done --exit` names and what the
    /// run's records key the way out by. Kept after the row itself is renamed or gone.
    pub id: i64,
    /// [`ERROR_EXIT`] is the error one. Every step carries one (v74 named the ones written before).
    pub name: String,
    pub outs: Vec<RunDefPort>,
    /// What follows leaving by it, resolved at launch across the action's edge — `None` where nothing
    /// was drawn after it (`AMB-D-961`).
    #[serde(default)]
    pub then: Option<RunDefLine>,
    /// The action's way out a line inside the action returns this one to, where it leaves the action —
    /// what the automation's picture is read by, and what a limit on the automation's line is counted
    /// against.
    #[serde(default)]
    pub returns_to: Option<i64>,
}

/// **What follows one way out**, as the version the run points at says ([`RunDefExit::then`]): the line
/// walked, and where it goes. A line inside the action that returns to one of the action's ways out has
/// been followed out to the automation's line from that way out, so what is kept is always the line the
/// run actually walks next — never [`AutomationEnds::Exit`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefLine {
    /// The [`AutomationEdge`] row walked — what a limit on how often it may be taken is counted
    /// against.
    pub edge_id: i64,
    /// Which picture that line is drawn on, the box it leaves and the way out it leaves by — the three
    /// its turns are counted on.
    pub picture: AutomationPictureOwner,
    pub from_id: i64,
    pub exit_id: i64,
    /// `Go`, `Done` or `Halt`.
    pub ends: AutomationEnds,
    /// For `Go`: the step opened next, by its placement and its step. `step_id` is
    /// `None` where the placement's action had no step to open.
    #[serde(default)]
    pub placement_id: Option<i64>,
    #[serde(default)]
    pub step_id: Option<i64>,
    /// How often the line may be taken for one task; `None` is no limit. Kept only where the line went
    /// back when the run was launched ([`crate::ops::automation::lines_back`]).
    #[serde(default)]
    pub max_times: Option<i64>,
}

/// One port, as the snapshot holds it — which row it was, its name, what it carries, and whether it
/// has to be there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefPort {
    /// The [`AutomationPort`] row this was read from — what `step-out` names and what the run's values
    /// key the port by. Kept after the row itself is renamed or gone.
    pub id: i64,
    pub name: String,
    pub kind: AutomationPortKind,
    pub required: bool,
    /// Where a file output's file is put back ([`AutomationPort::place_at`]). `None` on every other
    /// port, and on a row a build before this was kept wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place_at: Option<String>,
    /// The extension a file output's file is named with ([`AutomationPort::ext`]), as the step wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    /// What Amenbo fills this output with when the step fell over ([`AutomationPort::fills`]). `None` on
    /// every port a person declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fills: Option<AutomationPortFill>,
    /// Where the port's file is put inside the clean room's temporary folder
    /// ([`AutomationPort::room_path`]). `None` outside a clean room: a version saved before the path existed is
    /// given one by v163, as the rows are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
    /// The file of the clean room a file output rewrites in place ([`AutomationPort::rewrites`]): its
    /// file is read from where that file is put, as it is when the step ends. `None` on every other port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<AutomationRewrite>,
}

/// One file the step is handed to read, as [`AutomationRunDef::files`] holds it
/// ([`AutomationStepFile`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefFile {
    /// The [`AutomationStepFile`] row this was read from. Kept after the row itself is rewritten or gone.
    pub id: i64,
    pub name: String,
    /// Relative to the step's working folder.
    pub path: String,
    /// Where the file is put inside the clean room's temporary folder
    /// ([`AutomationStepFile::room_path`]). `None` outside a clean room: a version saved before the path existed is
    /// given one by v163, as the rows are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
}

/// One MCP server the step is handed, as [`AutomationRunDef::mcp`] holds it ([`AutomationStepMcp`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefMcp {
    /// The [`AutomationStepMcp`] row this was read from. Kept after the row itself is rewritten or gone.
    pub id: i64,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// The tools the agent is let use; none lets it use every tool the server has.
    #[serde(default)]
    pub tools: Vec<String>,
}

/// One input, as [`AutomationRunDef::ins`] holds it: the port, and every step output the wires joined
/// to it at launch.
///
/// The wires are read off the version with the step, not off the draft while the run moves
/// (`AMB-D-961`): a value reaches this input from the outputs named here and from nothing else, whatever
/// the picture has since become.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefIn {
    #[serde(flatten)]
    pub port: RunDefPort,
    /// Empty where no wire reached it — and in a row no launch ever resolved, which v63 fills in only
    /// for runs that could still open a step.
    #[serde(default)]
    pub from: Vec<RunDefSource>,
}

/// One output of one step of one placement that a wire joined to an input — which step it
/// leaves ([`AutomationRunDef::placement_id`], [`AutomationRunDef::step_id`]), the way out it leaves by,
/// and the output, keyed as [`RunDefPort::id`] keys it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefSource {
    pub placement_id: i64,
    pub step_id: i64,
    #[serde(default)]
    pub exit_id: Option<i64>,
    pub port_id: i64,
}

/// One setting and the answer written for it while the automation was built.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDefCfg {
    pub name: String,
    pub kind: AutomationCfgKind,
    pub required: bool,
    #[serde(default)]
    pub options: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
}

/// **How one step execution ended** — or that it has not.
///
/// `Failed` is the step that fell over, which is a different fact from the agent reporting that it found
/// nothing: the first leaves through the error way out and the second through one somebody declared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationRunStepStatus {
    #[default]
    Running,
    Done,
    Failed,
    Stopped,
}

impl AutomationRunStepStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutomationRunStepStatus::Running => "running",
            AutomationRunStepStatus::Done => "done",
            AutomationRunStepStatus::Failed => "failed",
            AutomationRunStepStatus::Stopped => "stopped",
        }
    }

    pub fn parse(s: &str) -> Option<AutomationRunStepStatus> {
        match s {
            "running" => Some(AutomationRunStepStatus::Running),
            "done" => Some(AutomationRunStepStatus::Done),
            "failed" => Some(AutomationRunStepStatus::Failed),
            "stopped" => Some(AutomationRunStepStatus::Stopped),
            _ => None,
        }
    }
}

/// **One task a run worked on**, in the order it took them — a stretch of the run rather than a moment
/// of it, and one round of it: a run goes round once per task, from where its round starts, which takes
/// it, to the end of the picture ([`crate::ops::automation_run::goes_round`]).
///
/// `seq` is 1 for a run that never goes round, and the row is what the per-task edge counts are kept
/// against. `task_id` is empty until a `task_take` output hands one over, so the row exists before it
/// has a subject.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationRunTask {
    pub id: i64,
    pub run_id: i64,
    pub seq: i64,
    /// The task this stretch is about, or `None` while nothing has handed one over — and where the
    /// task has since been deleted.
    #[serde(default)]
    pub task_id: Option<i64>,
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// **The role the round is worked under** — the role the task named when it was taken, among the
    /// roles the steps the run reads start ([`AutomationRunDef::roles`]). `None` for a round of a run whose
    /// automation defines no role, for one that has not taken its task yet, and where the role has since
    /// been taken out.
    #[serde(default)]
    pub role_id: Option<i64>,
    /// **The task this round was filed as when it failed** — filed to whoever the automation sends a
    /// failed round to ([`Automation::failures_to`]), with `task_id` waiting on it. `None` for a round
    /// that did not fail, and where that task has since been deleted.
    #[serde(default)]
    pub incident_task_id: Option<i64>,
    /// **The seat the round failed in**, counted from 1 — its run's place among the runs of its role
    /// under way as it failed, oldest first, which is the number the launch's pane gave it while it sat
    /// there. Written as the failure is filed, beside `incident_task_id`, since nothing read afterwards
    /// can tell it: the runs ahead of it may have left in the same second. `None` for a round that did
    /// not fail, for one of a run started in no launch, and for one that failed before this was written.
    #[serde(default)]
    pub seat: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **How much of a run's record one automation has behind it**: its runs, and the rounds they went
/// ([`AutomationRunTask`], one per task a run took). Deleting an archived automation takes all of it,
/// and its confirmation names both counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationHistory {
    pub runs: usize,
    pub rounds: usize,
}

/// **One task a round filed for another role to work** — passed from the role of the round
/// (`run_task_id`'s [`AutomationRunTask::role_id`]) to `to_role_id`. Written where the task is filed
/// ([`crate::ops::automation_builtin_make`]), so it stands whether or not the run goes on to take it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationRunPass {
    pub id: i64,
    pub run_id: i64,
    /// The round that filed it.
    pub run_task_id: i64,
    /// The role it was filed under. `None` where that role has since been taken out.
    #[serde(default)]
    pub to_role_id: Option<i64>,
    /// The task it filed. `None` where the task has since been deleted.
    #[serde(default)]
    pub task_id: Option<i64>,
    /// The spot of the picture whose step filed it ([`AutomationRunDef::placement_id`]), kept after that
    /// placement is taken off. `None` on a record written before this was kept.
    #[serde(default)]
    pub placement_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// **One step, run once.** `seq` is the move number within the run, so a step the run comes back to has
/// a row per visit.
///
/// `report` is what the agent said when it finished, kept whole. The story handed to later steps shows
/// its first line only, and the full text is here.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AutomationRunStep {
    pub id: i64,
    pub run_id: i64,
    /// The stretch of the run this execution belongs to. `None` only where a step went looking for a
    /// task and found none.
    #[serde(default)]
    pub run_task_id: Option<i64>,
    pub seq: i64,
    /// The way out the agent left through, keyed as the step it ran keys it
    /// ([`RunDefExit::id`]) — `None` while it is still running.
    #[serde(default)]
    pub exit_id: Option<i64>,
    pub report: String,
    /// **Whether the report was kept off the task it was owed to** — the step was built to carry its
    /// report onto the task (`report_to_task`), and the task was closed by then, so nobody would have
    /// read it there (`AMB-D-963`). The report itself is still [`AutomationRunStep::report`].
    #[serde(default)]
    pub report_withheld: bool,
    /// The last of what a script step wrote to its standard output and its standard error, in the order
    /// it was written and without its escape sequences, kept so a failed run can be read (`AMB-D-1016`).
    /// An agent's step that failed its run keeps its terminal's screen as it stood instead
    /// ([`crate::ops::automation_stop::keep_failed_screen`]). Empty on every other step.
    #[serde(default)]
    pub output_tail: String,
    pub status: AutomationRunStepStatus,
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// **What the program in an agent's step exited with**, kept beside its screen
    /// ([`AutomationRunStep::output_tail`]) where the step failed its run by the program ending on its
    /// own and the code was heard ([`crate::ops::automation_stop::keep_failed_screen`]). `None` on
    /// every other step.
    #[serde(default)]
    pub exit_code: Option<i64>,
    /// **The saved version of the automation this execution was opened on** — what it was asked to do is
    /// that version's step ([`AutomationRunStep::def_key`], `AMB-D-1219`). A step of an earlier round
    /// may name an earlier version than its run does now.
    #[serde(default)]
    pub automation_version: Option<i64>,
    /// The spot of the picture it was opened from, in that version. Kept after the placement is taken off.
    #[serde(default)]
    pub placement_id: Option<i64>,
    /// Which step of the action at that spot it ran. Kept after the step is deleted.
    #[serde(default)]
    pub step_id: Option<i64>,
    /// **What a clean-room step was handed in its room** (`AMB-D-1226`), as JSON: a list of
    /// [`PlacedFile`], read by [`AutomationRunStep::placed_files`]. Empty on every other step, and on
    /// one whose files were not put down.
    #[serde(default)]
    pub placed: String,
    /// **Where a clean-room step's room is** (`AMB-D-1226`): the folder chosen for it as it was opened
    /// ([`crate::tmpdir::room_path`]), made outside the store before its files are put down, and removed
    /// once the step is closed — by its way out, or by its run ending under it. Empty on every other step.
    #[serde(default)]
    pub room: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AutomationRunStep {
    /// **Which step this execution ran** ([`RunDefKey`]) — read as its run reads it
    /// ([`crate::ops::automation_run::def_of`]).
    pub fn def_key(&self) -> RunDefKey {
        RunDefKey { automation_version: self.automation_version, placement_id: self.placement_id, step_id: self.step_id }
    }

    /// **The files put down in this step's room** ([`AutomationRunStep::placed`]), in the order they
    /// were put down — none where its JSON is empty or does not read.
    pub fn placed_files(&self) -> Vec<PlacedFile> {
        serde_json::from_str(&self.placed).unwrap_or_default()
    }
}

/// **One file put down in a clean-room step's room**, as [`AutomationRunStep::placed`] holds it: the
/// name the step declared it under, the path inside the room it was put down at, and where it came from.
///
/// The path is the one whoever built the step decided (`AMB-D-1240`): they chose to show it to the agent
/// (`AMB-D-1225`), so a report that names it keeps it as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedFile {
    /// The input's port name, or the file to read's name ([`RunDefFile::name`]).
    pub name: String,
    /// The path inside the room it was put down at ([`RunDefPort::room_path`], [`RunDefFile::room_path`]).
    pub placed_as: String,
    /// The input it was handed through ([`RunDefPort::id`]); `None` for a file to read. What it held is
    /// the input's own record ([`AutomationRunValue`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_id: Option<i64>,
    /// The file to read it was read from ([`RunDefFile::id`]); `None` for an input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<i64>,
    /// Where a file to read was read from, relative to the step's working folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The attachment on this execution that keeps what a file to read held
    /// ([`AttachmentTarget::AutomationRunStep`]). `None` for an input, and for a file an older build put
    /// down empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<i64>,
    /// Whether it was put down empty, because a file to read marked optional was not there. Only a record
    /// an older build wrote says so: a file to read that is not there now ends the step instead
    /// (`AMB-D-1246`), and this build writes `false`, which is left out of the JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub emptied: bool,
}

/// **One value that went in or came out of a step execution**, under the port's *name* — the port row
/// itself may be re-declared or gone by the time this is read, so the name is what is kept.
///
/// Which of the three payload fields means anything is [`AutomationRunValue::kind`]'s to say.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationRunValue {
    pub id: i64,
    /// The step execution that received it (`In`) or produced it (`Out`).
    pub run_step_id: i64,
    pub direction: AutomationPortDirection,
    /// The way out it left through, for an `Out`, keyed as [`AutomationRunStep::exit_id`] is. `None` on
    /// an `In`, and on an `Out` whose step has not finished.
    #[serde(default)]
    pub exit_id: Option<i64>,
    /// The port it went through, keyed as the step it went through keys it ([`RunDefPort::id`]).
    pub port_id: i64,
    pub kind: AutomationPortKind,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub attachment_id: Option<i64>,
    #[serde(default)]
    pub task_id: Option<i64>,
    /// Where an `In` value came from — without it the chain from a value back to what produced it is
    /// not in the store. An `Out` has nothing to say here.
    #[serde(default)]
    pub from_run_step_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A serde-shaped vessel holding every record of one store at once. It is **not the store's contents**:
/// the truth source is SQLite, and [`crate::store::Store`] does not hold one of these. The shape exists
/// for the places that need the records handed over **as a single lump**, none of them in production:
/// the projection-parity tests (raise the vessel from the truth source with
/// [`crate::store_engine::hydrate_database`], project it back onto the engine, and compare for
/// fidelity), and the `seed` binary in `amenbo-cli`. Backup and restore do not raise it: they prove a
/// snapshot with `integrity_check` and row counts ([`mod@crate::archive`]). It is not the
/// substrate of export: export streams rows straight out of the read model and never
/// hydrates into this ([`crate::export`]). Nor is there any way to load rows into a store through it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Database {
    pub schema_version: String,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub task_dependencies: Vec<TaskDependency>,
    /// A task's recorded commit SHAs. Hydration tolerates their absence — a store predating the table
    /// yields an empty vec.
    #[serde(default)]
    pub task_commits: Vec<TaskCommit>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    /// Edges between decisions. Hydration tolerates their absence — a store without them yields an empty
    /// vec.
    #[serde(default)]
    pub decision_edges: Vec<DecisionEdge>,
    #[serde(default)]
    pub decision_task_links: Vec<DecisionTaskLink>,
    /// The unified dimension model. Hydration tolerates its absence — a store without it yields an empty
    /// vec.
    #[serde(default)]
    pub dimensions: Vec<Dimension>,
    #[serde(default)]
    pub dimension_values: Vec<DimensionValue>,
    #[serde(default)]
    pub task_dimension_values: Vec<TaskDimensionValue>,
    /// The decision side of the dimension model. Hydration tolerates its absence — a store predating
    /// the table yields an empty vec.
    #[serde(default)]
    pub decision_dimension_values: Vec<DecisionDimensionValue>,
    #[serde(default)]
    pub task_comments: Vec<TaskComment>,
    /// Comments on decision records. Hydration tolerates their absence — a store without them yields an
    /// empty vec.
    #[serde(default)]
    pub decision_comments: Vec<DecisionComment>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

/// The current schema version.
pub const SCHEMA_VERSION: &str = "1";

/// The store **format version** this binary reads and writes — a monotonically increasing scalar, and a
/// different thing entirely from the frozen `SCHEMA_VERSION` (`"1"`). It is bumped only by a **breaking
/// migration**: one that drops or renames a column or table an older reader's SQL needs. Every write-path
/// open stamps this version into `store_meta.format_version`. The forward-migration gate compares the
/// `format_version` a store recorded against this constant, and if `store > FORMAT_VERSION` it fails with
/// a clear error: this store has been updated by a newer Amenbo, so update to the latest one
/// (`amenbo update`). **The chain decides the version.** This constant *is* the end of the version chain
/// ([`crate::store_engine::migrate::LATEST_VERSION`]), and **a number is never written here**: add one
/// step and the version goes up; without a step it cannot. The thing that carries a breaking migration is
/// that numbered step, not the open. A store with no `format_version` key **reads as v0**
/// ([`crate::store_engine::read_format_version`]).
/// The chain's baseline ([`crate::store_engine::migrate::BASELINE_VERSION`]) is the oldest store this
/// build can open; there is no path back to anything older.
pub const FORMAT_VERSION: i64 = crate::store_engine::migrate::LATEST_VERSION;

impl Default for Database {
    fn default() -> Self {
        Database {
            schema_version: SCHEMA_VERSION.to_string(),
            projects: Vec::new(),
            tasks: Vec::new(),
            task_dependencies: Vec::new(),
            task_commits: Vec::new(),
            decisions: Vec::new(),
            decision_edges: Vec::new(),
            decision_task_links: Vec::new(),
            dimensions: Vec::new(),
            dimension_values: Vec::new(),
            task_dimension_values: Vec::new(),
            decision_dimension_values: Vec::new(),
            task_comments: Vec::new(),
            decision_comments: Vec::new(),
            attachments: Vec::new(),
        }
    }
}

