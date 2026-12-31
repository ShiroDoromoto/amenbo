//! The shapes the GUI is answered in. Every type here carries `#[derive(TS)]`, which writes
//! `app/src/bindings/bindings.ts` during `cargo test` — the single source of the TypeScript types
//! (`AMB-D-54`) — so this file is what a reader opens to learn what a command hands back, and what
//! a change to one of them moves on the front end.
//!
//! Definitions only. The shaping — reading the store and filling these in — stays in the command
//! layer beside the wiring that needs it (`crate::commands`), which is also where the `impl`s live.
//! Literal unions are pinned with `#[ts(type = ...)]`; `skip_serializing_if` is made optional with
//! `#[ts(optional)]`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ActorDto {
    pub(crate) name: String,
    #[ts(type = "\"human\" | \"ai\"")]
    pub(crate) kind: &'static str,
    /// Optional avatar image for the facet (data URL). The roster loads it from config; other
    /// ActorDto uses (assignee, author) leave it unset. Omitted when unset, and the front end draws
    /// an identicon instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) avatar: Option<String>,
}

/// One value of a dimension (a choice on the axis). Ordered dimensions arrive in `order_key` order.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DimensionValueDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// The value's readable key (`AMB-D-735`) — what names it outside Amenbo, where its display name
    /// cannot go. Omitted only for a row still being written; every saved value carries one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) slug: Option<String>,
    /// Start of the period, `YYYY-MM-DD` (inclusive). Omitted means an open start. A period is the
    /// payload of `role: time_axis`, not a generic attribute of a value — reads pass it straight
    /// through, and the gatekeeper for showing the date fields sits in the GUI.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) start_on: Option<String>,
    /// End of the period, `YYYY-MM-DD` (inclusive). Omitted means "ongoing" (an open end).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) end_on: Option<String>,
    /// Is this value closed — retired from what a record is newly filed under, while everything already
    /// filed under it stays (`AMB-D-829`)? It is the payload of `role: closable`, the way a period is the
    /// time axis's. Sent for every value, meaningful only where the axis carries that role — the shape
    /// the period fields already have.
    ///
    /// The screens read it to three different ends: the filter offers a closed value like any other
    /// (filtering by it is the whole point of closing rather than deleting), the value picker hides it
    /// unless the record already carries it, and the classification panel shows every value with the
    /// switch that closes and reopens one.
    pub(crate) closed: bool,
}

/// One unified dimension (classification axis), values included, so the GUI's dimension editor and
/// assignment selects render from real data. `role` is `none`, `time_axis` (phase) or `closable` —
/// the axis whose values can be closed rather than deleted (`AMB-D-829`); `cardinality`
/// is `single` or `multi` — how many of the axis's values one record may hold (`AMB-D-826`), which is
/// what the detail pane reads to draw one select or a row of chips; `ordered`
/// says whether the values have an order; `showOnCard` says whether a task's value on this axis
/// belongs on its card (`AMB-D-651`) — the axis's own answer, so it reads the same on every device;
/// `required` says the axis refuses to be left empty (`AMB-D-734`), which the detail pane reads to
/// hold "finish creating" back rather than letting the write be refused at the door; `slug` is the
/// readable key the axis and each of its values answer to outside Amenbo (`AMB-D-735`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DimensionDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// The axis's readable key (`AMB-D-735`), the counterpart of a value's. Omitted only for a row
    /// still being written; every saved axis carries one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) slug: Option<String>,
    pub(crate) notes: String,
    /// How many of this axis's values one record may hold (`AMB-D-826`). Every axis starts `single`,
    /// where one value replaces the last; `multi` is the one that gains a value and keeps what it had.
    /// The detail pane reads it to draw one select or a row of chips.
    #[ts(type = "\"single\" | \"multi\"")]
    pub(crate) cardinality: String,
    /// What this axis is nominated as (`amenbo_core::model::DimensionRole`). `time_axis` is the one
    /// whose values carry periods and resolve the current era; `closable` is the one whose values can
    /// be closed — retired from what a record is newly filed under, while everything already filed
    /// under them stays (`AMB-D-829`). One role per axis, and `none` is where every axis starts.
    #[ts(type = "\"none\" | \"time_axis\" | \"closable\"")]
    pub(crate) role: String,
    pub(crate) ordered: bool,
    pub(crate) show_on_card: bool,
    pub(crate) required: bool,
    /// Which of the two entities this axis classifies (`AMB-D-789`). The screens read it to decide
    /// which of them offer the axis at all — the board and the task card the task side, the decision
    /// pane the decision side — while the manager, which is where it is set, offers every axis.
    #[ts(type = "\"task\" | \"decision\" | \"both\"")]
    pub(crate) applies_to: String,
    /// Does a task on this axis wait for the values ordered before its own (`AMB-D-990`)? Off where
    /// every axis starts; the manager draws the switch that raises it, held down on an axis that is not
    /// ordered, closable, single-select and classifying tasks.
    pub(crate) sequential: bool,
    pub(crate) values: Vec<DimensionValueDto>,
}

/// One task × dimension assignment (`valueId` is set on the `dimensionId` axis). A card carries its own
/// and the detail pane reads them for the task it shows — one row per assignment, so a multi-select axis
/// (`AMB-D-826`) answers with several rows naming the same `dimensionId`.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskDimensionAssignmentDto {
    #[ts(type = "number")]
    pub(crate) dimension_id: i64,
    #[ts(type = "number")]
    pub(crate) value_id: i64,
}

/// One decision × dimension assignment (`valueId` is set on the `dimensionId` axis) — the decision
/// side of [`TaskDimensionAssignmentDto`], a type of its own because the two ends are (`AMB-D-781`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DecisionDimensionAssignmentDto {
    #[ts(type = "number")]
    pub(crate) dimension_id: i64,
    #[ts(type = "number")]
    pub(crate) value_id: i64,
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ProjectDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) color: String,
    /// The image the project shows for itself, as the `data:image/…` URL of the small square that was
    /// baked when it was registered, or `null` where there is none (`AMB-D-839`). The tabs down the
    /// edge of the face draw it in place of the colour and the first character (`AMB-D-838`), and they
    /// draw every project — so it rides here rather than being fetched a project at a time. Only the
    /// display version: the file it was baked from stays in the blob store and never comes out to the
    /// webview.
    pub(crate) icon: Option<String>,
    #[ts(type = "\"list\" | \"board\" | \"calendar\" | \"timeline\"")]
    pub(crate) view: String,
    /// Open task count (todo/in_progress/blocked — anything but done, live only). The sidebar's
    /// count badge.
    pub(crate) open_count: usize,
    /// Unified dimensions (classification axes). Empty means none are in use. Task classification
    /// happens on these axes and nowhere else.
    pub(crate) dimensions: Vec<DimensionDto>,
}

/// The editable fields of one project, so the project settings screen can prefill its form.
/// The snapshot's `ProjectDto` does not carry notes/archived (every project rides in it — keep it
/// light), so we fetch them with `project_get` only when the settings screen opens. `archived` is
/// included (unarchiving is driven from this screen too).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettingsDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) notes: String,
    pub(crate) color: String,
    /// The image the project shows for itself, as a `data:image/…` URL, or `null` where it has none and
    /// the surfaces fall back to the colour and the first letter of the name (`AMB-D-839`). The
    /// original it was baked from stays in the blob store and never rides out here — the screen shows
    /// the display version and sends a whole new pair when the human registers another image.
    pub(crate) icon: Option<String>,
    #[ts(type = "\"list\" | \"board\" | \"calendar\" | \"timeline\"")]
    pub(crate) view: String,
    pub(crate) archived: bool,
}

/// One row of the collapsible "Archived (N)" section at the foot of the sidebar. These never ride
/// in the snapshot's `ProjectDto` (which comes from `project_overview` — active projects only), so
/// they are fetched over a dedicated read path, `project_list_archived`. Restoring navigates to the
/// settings screen by this id and calls `project_set_archived`.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ArchivedProjectDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) color: String,
}

/// One bound folder, as listed by the folder manager on the project settings screen. `path` is the
/// absolute path where the `.amenbo` pointer was placed; `exists` says whether that folder is still
/// there (false means moved or deleted — stale, and we offer a way to clean it up). Same shape as
/// the CLI's `project show` `bound_folders` (`bound_folders_json`).
/// `mismatch` is the verdict "that folder's `.amenbo` belongs to a different store"
/// ([`SlugMismatchDto`]). `legacy` means "the pointer is in the old format (`project_id` is not
/// readable as an integer)" — both are fixed by the same relink (rewriting the pointer in the
/// current format). A pointer with no `project_id` cannot mismatch, so the two are exclusive.
/// `pointer_missing` means "the folder is there, but it has no readable `.amenbo`" — the registry
/// points at this project, yet an AI started in that folder will not resolve here (it walks up to a
/// parent, or falls back to `init` recovery). Exclusive with the other two (no pointer, nothing to
/// inspect inside it), and the fix is the same relink.
/// `foreign` is the one finding that says the folder is **refused** rather than merely suspect
/// ([`ForeignStoreDto`], `AMB-D-685`): the pointer names another store, so a command run there stops
/// before it reads anything. The row would otherwise look healthy, which is the whole reason it is
/// carried here — and the fix is again the same relink, this build claiming the folder for itself.
/// `id` is the binding row's own, which a re-point keeps (`AMB-D-648`): what a trigger names its
/// task's folder by.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct BoundFolderDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) path: String,
    pub(crate) exists: bool,
    pub(crate) mismatch: Option<SlugMismatchDto>,
    pub(crate) legacy: bool,
    pub(crate) pointer_missing: bool,
    pub(crate) foreign: Option<ForeignStoreDto>,
}

/// That folder's `.amenbo` was written by a build of another channel
/// ([`amenbo_core::binding::DirBinding::mismatched_store`]) — production against `amenbo-dev`, or a
/// throwaway `amenbo-dev-<task>`. The CLI refuses outright there (`pointer_other_store`); the GUI,
/// having no cwd to be refused in, says so on the row instead. Both names travel, because the
/// sentence needs the pair: whose the folder is, and who is looking at it. `running` is the same for
/// every row of a listing (it is this build's own name) and is repeated on each rather than read from
/// a second call — the row then holds everything its wording needs, the way [`SlugMismatchDto`] does.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ForeignStoreDto {
    /// The store name written in the folder's `.amenbo`.
    pub(crate) recorded: String,
    /// The store name of the build that is listing it.
    pub(crate) running: String,
}

/// The slug in `.amenbo` disagrees with what the store actually holds
/// ([`amenbo_core::binding::SlugMismatch`]). The CLI prints an English warning in its location
/// header; the GUI hands over the raw material only and lets i18n compose the wording (same verdict,
/// said differently). **Resolution is not blocked** (the id is authoritative) — we report it and
/// nudge a relink (`project_bind_folder`), nothing more.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SlugMismatchDto {
    /// Primary key of the project the pointer names (whatever this number leads to, it is not the
    /// project whose slug was recorded).
    /// `number` on the TS side (the default `bigint` cannot be interpolated into the warning text).
    #[ts(type = "number")]
    pub(crate) project_id: i64,
    /// The slug that was written in `.amenbo`.
    pub(crate) recorded: String,
    /// The slug of the project `project_id` actually points at (it may not have one).
    pub(crate) actual: Option<String>,
}

/// A reference to a record a decision points at, or is pointed at by (id + display name +
/// conversational ref). For cross-link display: `D-<n>` when the target is a decision, `#<n>` when
/// it is a task (the numbering spaces are separate). Both ids are integer keys.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DecisionRefDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// `null` when a forward edge dangles (a supersedes / amends target no longer live); the screen
    /// composes the placeholder in `config.language`. Reverse edges always carry a name.
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) r#ref: Option<String>,
}

/// One value a task waits on (`AMB-D-990`): the axis and the value, by name — what a person closes to
/// let the task be picked up — and the axis's id, which is where the press on it goes: the axis's names
/// are not unique in a project, so the name alone cannot find it again.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct WaitingOnValueDto {
    #[ts(type = "number")]
    pub(crate) dimension_id: i64,
    pub(crate) axis: String,
    pub(crate) value: String,
}

/// A reference to a premise decision (the far end of builds_on). It is more than a
/// [`DecisionRefDto`] because it carries **whether the premise is still alive** — surfacing on
/// screen the decisions that stand on a rotten premise (the whole reason this type exists).
/// `superseded_by` is the conversational ref (`AMB-D-<n>`) of the decision that overturned the premise,
/// and is omitted when the premise is current (currency is not stored anywhere else — whether this
/// field is empty *is* the answer).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PremiseRefDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// `null` when the premise target dangles (a `builds_on` onto a decision no longer live); the screen
    /// composes the placeholder in `config.language`.
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) r#ref: Option<String>,
    /// Ref (`D-<n>`) of the decision that overturned the premise. Absent means the premise is current.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) superseded_by: Option<String>,
}

/// A reference with no entity key behind it (a decision's `decided_by` — an opaque token that
/// cannot be looked up).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PlainRefDto {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// One decision record. The real data behind the list, the detail view and the cross-links.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DecisionDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// Conversational ref (`D-<n>`, a numbering space of its own, separate from tasks). The display
    /// form of `id`.
    pub(crate) r#ref: String,
    pub(crate) title: String,
    pub(crate) body: String,
    /// decided / rejected — the two ways a decision ends (`AMB-D-918`). "Superseded" is not a status
    /// — it is an edge, and `superseded_by` is where it is read; neither is "still being written",
    /// which is `draft` below.
    #[ts(type = "\"decided\" | \"rejected\"")]
    pub(crate) status: String,
    /// Is this decision still being written (`AMB-D-918`)? The pane draws its doors off this rather
    /// than off the status: while it is up, the decision is unfinished and the tasks resting on it are
    /// held back; `decision finish-writing` lowers it.
    pub(crate) draft: bool,
    /// The project it lives under (the id is an integer key).
    pub(crate) project: Option<ProjectRefDto>,
    /// Decisions this one replaced (supersession, forward). One decision can replace several.
    pub(crate) supersedes: Vec<DecisionRefDto>,
    /// Decisions that replaced this one (reverse lookup).
    pub(crate) superseded_by: Vec<DecisionRefDto>,
    /// Decisions this one partially revised (amends, forward; the target stays current).
    pub(crate) amends: Vec<DecisionRefDto>,
    /// Decisions that partially revised this one (reverse lookup).
    pub(crate) amended_by: Vec<DecisionRefDto>,
    /// Decisions this one takes as a premise (builds_on, forward) — read them first. They stay current.
    pub(crate) builds_on: Vec<PremiseRefDto>,
    /// Decisions that take this one as a premise (reverse lookup) — what would need revisiting if
    /// this one were overturned (the blast radius).
    pub(crate) built_on_by: Vec<DecisionRefDto>,
    pub(crate) decided_at: Option<String>,
    pub(crate) decided_by: Option<PlainRefDto>,
    /// Linked tasks (cross-link), carrying status — is the work this decision created still open?
    pub(crate) linked_tasks: Vec<LinkedTaskRefDto>,
    pub(crate) created_at: String,
    /// When it last changed in any way — a body edit and a status transition alike. The pane hides it
    /// where it only repeats `created_at` or `decided_at`, so it reads as "changed since".
    pub(crate) updated_at: String,
}

/// A reference to a task from a record tied to it — the decision it came out of, or a task on the
/// other end of a dependency. A [`TaskRefDto`] plus its ref and **status**, so the screen can say
/// whether that work is finished without reading the task.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct LinkedTaskRefDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) r#ref: Option<String>,
    #[ts(type = "\"todo\" | \"in_progress\" | \"done\" | \"blocked\" | \"rejected\"")]
    pub(crate) status: String,
}

/// A reference to a project (id + display name). The id is an integer key.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ProjectRefDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
}

/// A reference to a task (id + title). The id is an integer key.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskRefDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
}

/// Where one task sits (project only — classification lives on the dimension axes). The real data
/// behind the project row in the task detail view.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PlacementDto {
    pub(crate) project: ProjectRefDto,
}

/// Premises that moved under a task **after it was reserved** (`AMB-D-366`, `AMB-D-373`) — the holder-side
/// surface. Each list is a way readiness was withdrawn since the task went `in_progress`: a blocker that
/// has not ended pinned on, a decision linked but not yet settled, a decision that was already linked
/// and has stopped being settled, or a value ordered before the task's own reopened (`AMB-D-990`).
/// Carried on the card only when there is a change to show (see
/// [`TaskCardDto::premise_change`]), so the screen draws the note exactly when it matters.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PremiseChangeDto {
    /// Not-done blockers whose dependency edge was added after the reservation, in edge order.
    pub(crate) added_blockers: Vec<TaskRefDto>,
    /// Unsettled decisions linked after the reservation, in link order.
    pub(crate) added_decisions: Vec<DecisionRefDto>,
    /// Decisions already linked that stopped being settled after the reservation, in link order.
    pub(crate) reopened_decisions: Vec<DecisionRefDto>,
    /// Values ordered before the task's own that were reopened after the reservation and are open still
    /// (`AMB-D-990`). The task keeps going — the wait bites at the reservation alone — so this is how
    /// its holder hears that the stage before theirs is not over after all.
    pub(crate) reopened_values: Vec<WaitingOnValueDto>,
}

/// When a task starts or is due, as one value (`AMB-D-1082`): a calendar day, or an instant — the wire
/// form of [`amenbo_core::model::Schedule`]. A day (`YYYY-MM-DD`) is the reader's own calendar day; an
/// instant (RFC3339 UTC) is shown in the reader's zone, and wherever the screen cuts by day it is read on
/// the reader's day it falls on.
#[derive(Serialize, TS, Debug, Clone, PartialEq)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ScheduleDto {
    Day { day: String },
    At { at: String },
}

impl From<amenbo_core::model::Schedule> for ScheduleDto {
    fn from(s: amenbo_core::model::Schedule) -> Self {
        match s {
            amenbo_core::model::Schedule::Day(d) => ScheduleDto::Day { day: amenbo_core::time::date_to_string(d) },
            amenbo_core::model::Schedule::At(t) => ScheduleDto::At { at: t.to_rfc3339_z() },
        }
    }
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskCardDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) title: String,
    /// The name it goes by on screen, `#<n>` (the display form of `id`).
    pub(crate) r#ref: String,
    pub(crate) notes: String,
    #[ts(type = "number | null")]
    pub(crate) project_id: Option<i64>,
    #[ts(type = "\"todo\" | \"in_progress\" | \"done\" | \"blocked\" | \"rejected\"")]
    pub(crate) status: &'static str,
    pub(crate) assignee: Option<ActorDto>,
    /// The role the task is worked under, by its id — one of [`TaskRoleDto`]'s — or `null` for none.
    #[ts(type = "number | null")]
    pub(crate) role_id: Option<i64>,
    #[ts(type = "\"high\" | \"medium\" | \"low\" | null")]
    pub(crate) priority: Option<&'static str>,
    pub(crate) due: Option<ScheduleDto>,
    /// The declared start, whether or not it has come. `not_started_until` below is the premise this
    /// field can raise; this is the field itself, which is what the pane editing it has to show — a start
    /// that has already come is still a value the person put there and may want back.
    pub(crate) start: Option<ScheduleDto>,
    /// Completion timestamp (RFC3339 UTC). Used to sort the Done column newest-first, among other
    /// things. None while the task is still open.
    pub(crate) completed_at: Option<String>,
    pub(crate) comments: usize,
    /// Can it be reserved? — no open blockers, every decision it rests on settled, the declared start
    /// day arrived, and the creation finished: the reasons
    /// [`amenbo_core::view::ReserveBlocker`] enumerates.
    pub(crate) ready: bool,
    /// Dependencies: blockers that are not done yet, each with its status. Drives the chip on a card
    /// that says why it cannot start. The ended ones are in [`TaskDependenciesDto`].
    pub(crate) blocked_by: Vec<LinkedTaskRefDto>,
    /// Where the task sits (with the project's display name), so the detail pane's project row
    /// renders from real data. Absent when the task is unplaced (inbox).
    pub(crate) placement: Option<PlacementDto>,
    pub(crate) created_by: Option<ActorDto>,
    /// The decision records that motivated this task (cross-link). Symmetric with
    /// `DecisionDto.linked_tasks`; drives navigation from the task detail view to the decision record.
    pub(crate) linked_decisions: Vec<DecisionRefDto>,
    /// Those `linked_decisions` that are not settled yet as grounds. Together with `blocked_by` they
    /// determine `ready` (both empty means ready). The reason a reservation was refused
    /// (`not_ready`) only ever appears in a toast that vanishes in seconds, so we name the decisions
    /// that are holding it back, letting the detail pane hold the same fact permanently.
    pub(crate) blocked_by_decisions: Vec<DecisionRefDto>,
    /// The declared start, when it is still ahead — the third reason `ready` is false, beside
    /// `blocked_by` and `blocked_by_decisions`. Always serialized, `null` when the start is no reason,
    /// so every `ready: false` the GUI draws carries a reason it can name on screen.
    pub(crate) not_started_until: Option<ScheduleDto>,
    /// Is the task still being put together — the fourth reason `ready` is false (`AMB-D-553`). A draft
    /// is drawn on the board like any other card (`AMB-D-555`), so the card has to carry the reason it
    /// cannot be picked up, the way `not_started_until` does for the third.
    pub(crate) draft: bool,
    /// The values ordered before the task's own that are not closed yet, on an axis whose tasks wait
    /// along its order — the fifth reason `ready` is false (`AMB-D-990`). Empty when nothing is waited
    /// on, so the card names every value a person has to close before the task can be picked up.
    pub(crate) waiting_on_values: Vec<WaitingOnValueDto>,
    /// Every value the task is classified by, on every axis — an axis that no longer classifies tasks
    /// included, since which axes are drawn is the screen's to say. Empty when it is filed nowhere.
    pub(crate) dimension_values: Vec<TaskDimensionAssignmentDto>,
    /// Premises pinned on **after this task was reserved** (`AMB-D-366`, the holder-side surface): a
    /// blocker or an unsettled decision added since it went `in_progress`, silently withdrawing readiness
    /// the holder never asked to give up. Present only for an `in_progress` task that actually acquired
    /// one — `null` for every other status and when nothing changed — so the surface (a chip on the row,
    /// a firm warn when the holder leaves `in_progress`) draws exactly when it should.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) premise_change: Option<PremiseChangeDto>,
    /// When the task was written (RFC3339 UTC). The detail pane's answer to "how long has this been
    /// sitting here" — nothing else on the card dates the task itself.
    pub(crate) created_at: String,
    /// When the task was last written to (RFC3339 UTC). **Any** write moves it — a comment, a due date,
    /// a title fix — so it dates the record, not the status: what a status last moved is
    /// `status_changed_at`'s to say, and neither is a judgement input (`AMB-D-372`).
    pub(crate) updated_at: String,
}

/// One role a task of a project can be worked under: a role defined in one of the project's
/// automations. The task editor lists these, automation by automation and each in the order it is
/// defined in, as the choices of its role field — leaving out an archived automation's, except the one
/// a task already has.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskRoleDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// The icon it is drawn with, by the name the GUI knows it under, or `null` for none chosen.
    pub(crate) icon: Option<String>,
    #[ts(type = "number")]
    pub(crate) automation_id: i64,
    /// The name of the automation it is defined in, to tell apart two roles of the same name.
    pub(crate) automation_name: String,
    /// Whether the automation it is defined in is archived. Such a role is not offered as a new choice.
    pub(crate) automation_archived: bool,
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ActivityTargetDto {
    /// Decisions are destinations too (`decision.deleted` names a decision in the ledger's decision
    /// column). If the type only said task/project, the front end's branch would drop decisions on
    /// the floor.
    #[serde(rename = "type")]
    #[ts(type = "\"task\" | \"project\" | \"decision\"")]
    pub(crate) target_type: String,
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) title: String,
    /// Is the target still around? Only a live target can be a destination — rows for deleted tasks,
    /// projects and decisions stay in the ledger but have nowhere to open, so it is this, not the
    /// type, that decides whether the row is clickable.
    pub(crate) live: bool,
}

/// A system event as the GUI needs it: the kind names the sentence template, and the rest are the
/// values that go into it. No prose — the wording lives in the GUI's dictionary, in the reader's
/// language, and the target's own name comes from [`ActivityTargetDto::title`] beside this.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct EventDto {
    pub(crate) kind: String,
    /// `task.status_changed`: the status the task moved to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) status: Option<String>,
    /// `task.assigned`: the facet the task went to. Absent means the assignee was taken away, which
    /// is a different sentence rather than a missing value.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) to_kind: Option<String>,
    /// `project.deleted`: how much went with the project. Both are always sent together, so the
    /// sentence can say "none of either" without having to tell absent from zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[ts(type = "number")]
    pub(crate) tasks: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[ts(type = "number")]
    pub(crate) decisions: Option<u64>,
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ActivityItemDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// Which id sequence this row's `id` was drawn from (`amenbo_core::activity::Seq::rank`). The
    /// timeline merges sources that number independently, so `id` alone names no row: a task comment
    /// and a decision comment can carry the same one (`AMB-D-388`). A front end that identifies rows —
    /// to de-duplicate a page boundary, or to key a list — has to pair the two.
    #[ts(type = "number")]
    pub(crate) seq: i64,
    pub(crate) at: String,
    #[ts(type = "\"system\" | \"comment\"")]
    pub(crate) kind: String,
    pub(crate) author: ActorDto,
    pub(crate) target: ActivityTargetDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) event: Option<EventDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) text: Option<String>,
    /// Comment rows only: when the body was later edited in place. Absent when it was never edited.
    /// No revision history is kept, so this is the only hint a reader gets that the body is not what
    /// they read a moment ago.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) edited_at: Option<String>,
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// The user's language (config.json, global). Decides how the GUI localizes its UI labels. Null
    /// when unset.
    pub(crate) language: Option<String>,
    /// How dates are written (config.json, global) — a BCP-47 tag. Null means the one that goes
    /// with `language`, which is what most people want; a value is the reader whose two answers
    /// differ. Passed through as written: whether a tag is usable is the formatter's judgement, and
    /// the front end falls back to the language's rather than failing to draw a date.
    pub(crate) date_locale: Option<String>,
    /// This person's roster — the two facets that come from config (human / ai). It is the one
    /// supply line for every roster in the GUI: the assignee picker (unassigned / human name / AI
    /// name), the display name and avatar in settings, and display-name resolution. `kind` is the
    /// facet (`human`/`ai`); `name` is the effective display name from `config.human_name` /
    /// `ai_name`.
    pub(crate) roster: Vec<ActorDto>,
    pub(crate) projects: Vec<ProjectDto>,
    // Tasks and decisions are not carried here in full. Lists come from `task_page`, `board_page` and
    // `decision_page`, and single records from `tasks_by_ids` / `decisions_by_ids` — each fetching
    // only the window it needs (bounded memory).
    pub(crate) activity: Vec<ActivityItemDto>,
    /// Findings of the read-only integrity check run at startup — computed by the first snapshot of
    /// the process and carried unchanged by every later one. If anything is wrong, the GUI raises a
    /// warning banner (it never repairs anything by itself). A store with
    /// `config.startup_integrity_check` off adds nothing here.
    pub(crate) startup_health: StartupHealthDto,
    /// Whether an update exists. If the published `latest.json` names a version newer than the one
    /// running, `updateAvailable=true` — the material for the GUI's "an update is available (open
    /// the installer)" banner.
    pub(crate) version_status: VersionStatusDto,
    /// Level of perf instrumentation (the explicit value of `config.perf_log` — `off`,
    /// `budget-only` or `verbose`). Null when unset, and the front end falls back to the dev-build
    /// default of on (budget-only).
    pub(crate) perf_log: Option<String>,
    /// Update checking on or off (`config.update_check`, default true). Exposed so the settings
    /// screen's toggle can reflect the current value. When off, upstream latest.json is never
    /// queried, so `update_available` can never be raised.
    pub(crate) update_check: bool,
    /// Start at login on or off (`config.autostart`, default false). Exposed so the settings screen's
    /// switch can reflect the current value. It carries what the user asked for, not a reading of the
    /// OS — the registration itself lives outside the app, and only a shipped build ever draws the
    /// switch (a development build registers nothing, `AMB-D-547`).
    pub(crate) autostart: bool,
    /// What this device answered about the hourly tick (`config.tick_consent`) — `"yes"`, `"no"`, or
    /// null for a device nobody has asked yet (`AMB-D-707`). Exposed so the settings screen's switch
    /// can show the answer on record, the way `autostart` above is.
    ///
    /// Three states and a two-way switch, because the third is not a setting: never having answered is
    /// the *absence* of one, and what it means on the machine — no timer registered — is what "off"
    /// already says. The difference the null carries is whether the band may still put the question
    /// (`AMB-D-718`), which core decides and this screen never asks about.
    pub(crate) tick_consent: Option<String>,
    /// Whether taking the tick's registration away leaves a row behind in the OS's own list
    /// ([`amenbo_core::tick::removal_leaves_a_row`] — macOS, and only macOS). A fact about the build,
    /// so it rides in the snapshot rather than being asked for: what the settings switch needs it for
    /// is the sentence to say the moment it is switched off, and left unsaid the row that stays reads
    /// as a removal that failed.
    pub(crate) tick_removal_leaves_a_row: bool,
    /// The view a project created without one of its own opens in (`config.default_view`, default
    /// board). Exposed so the settings screen can show and change it. It is only the answer nobody
    /// gave: a project already carries its own `view`, and this never repaints one.
    #[ts(type = "\"list\" | \"board\" | \"calendar\" | \"timeline\"")]
    pub(crate) default_view: String,
    /// The store signature, read **before** anything else in this sheet (`AMB-T-5680`). The GUI keeps it
    /// as the one its own writes are compared against, so it has to be no newer than the rows it came
    /// with: read after them, a write from outside landing in between would be taken for our own and
    /// never reach the screen. Read first, it can only be older, and that costs one re-read too many.
    /// It rides here rather than in a second call for the same reason — two calls leave a gap.
    pub(crate) signature: StoreSignatureDto,
}

/// The startup integrity check, shaped for the GUI: it feeds a read-only warning banner. Empty means
/// no warning (the counterpart of the CLI's stderr warning).
#[derive(Serialize, Default, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct StartupHealthDto {
    /// The problems doctor found (orphaned or dangling references, and so on). No prose sentence
    /// rides along — the GUI composes one from the kind and params in `config.language`
    /// (`src/core/i18n/`), so we hand these over as the same [`DoctorIssueDto`] the doctor screen
    /// uses.
    pub(crate) issues: Vec<DoctorIssueDto>,
}

/// The **update available** state, for the GUI. Takes the store's `version_status` and raises
/// `update_available` when upstream (the published `latest.json`) names a version newer than the one
/// running. That is what puts up the GUI's "an update is available" banner and its "open the
/// installer" affordance.
#[derive(Serialize, Default, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct VersionStatusDto {
    /// Version of the GUI binary that is running.
    pub(crate) app_version: String,
    /// A newer version exists in the published distribution.
    pub(crate) update_available: bool,
    /// The version being offered (for display; the first one found). `None` means no update.
    pub(crate) newer_version: Option<String>,
}

/// What `task_page` returns: the task cards on the page, plus the total number of matches before
/// paging. The front end sizes its pager or virtual scroller from `total_matched` and draws only the
/// window in `tasks` (it never holds them all).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskPageDto {
    pub(crate) tasks: Vec<TaskCardDto>,
    /// Total number of matches, before paging (limit/offset) is applied.
    pub(crate) total_matched: usize,
    /// The offset that was applied (how many were skipped).
    pub(crate) offset: usize,
    /// The limit that was applied (page size). None means no cap — everything from `offset` on.
    pub(crate) limit: Option<usize>,
    /// The dependencies between open tasks with at least one end on the page; the other end may be on
    /// another page. Given for the `list` sort alone, and only where nothing narrows it.
    pub(crate) dependencies: Vec<TaskDependencyEndsDto>,
}

/// One dependency between two tasks: `taskId` waits on `blockedById`.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskDependencyEndsDto {
    #[ts(type = "number")]
    pub(crate) task_id: i64,
    #[ts(type = "number")]
    pub(crate) blocked_by_id: i64,
}

/// What `board_page` returns: the board's three open columns.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct BoardPageDto {
    pub(crate) todo: BoardColumnDto,
    pub(crate) in_progress: BoardColumnDto,
    pub(crate) blocked: BoardColumnDto,
}

/// One open column of the board.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct BoardColumnDto {
    /// The first of its cards, 50 at most, in the order they are drawn.
    pub(crate) tasks: Vec<TaskCardDto>,
    /// How many tasks the column holds, given or not.
    pub(crate) total: usize,
    /// Those of `total` that are ready to start, whoever they are assigned to. 0 in every column but `todo`.
    pub(crate) ready: usize,
    /// The dependencies between the column's own tasks that its lines are drawn from: every one between two
    /// of `tasks`, and for a task tied to others past them, one that says so. Empty where the board is
    /// narrowed.
    pub(crate) dependencies: Vec<TaskDependencyEndsDto>,
}

/// One task of the inbox: its card, when it last came to the human (RFC3339 UTC; `null` when neither its
/// assignment nor a comment of the AI's is dated), and whether the AI has commented since this device last
/// looked at it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct InboxItemDto {
    pub(crate) task: TaskCardDto,
    pub(crate) triggered_at: Option<String>,
    pub(crate) unread: bool,
}

/// What `inbox_page` returns: the tasks on the page, and how many the whole inbox holds.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct InboxPageDto {
    pub(crate) items: Vec<InboxItemDto>,
    pub(crate) total: usize,
}

/// What `inbox_standing` returns: how many tasks the inbox holds, and the ids of those this device has yet
/// to raise a notification for.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct InboxStandingDto {
    pub(crate) total: usize,
    #[ts(type = "Array<number>")]
    pub(crate) arrivals: Vec<i64>,
}

/// One day of what `task_due_days` returns: the day (`YYYY-MM-DD`), how many matching tasks are due on
/// it, and the cards of the first few. A day with no task is not among the answers.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskDueDayDto {
    pub(crate) day: String,
    pub(crate) total: usize,
    pub(crate) first: Vec<TaskCardDto>,
}

/// What `task_due_span` returns: the first and the last day (`YYYY-MM-DD`) the matching tasks are due.
/// A deadline at an instant counts as the reader's day it falls on.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskDueSpanDto {
    pub(crate) first: String,
    pub(crate) last: String,
}

/// What a write command returns: the ids it touched and the scopes to invalidate, and nothing else
/// (the output contract for writes — affected ids only, never bodies or secrets). The GUI takes this
/// and invalidates exactly those query keys (there is no optimistic update). `scopes` are the
/// coarse-grained key namespaces: "tasks" (lists and boards), "decisions" (decision records),
/// "automationRuns" (runs and launches) and the like — `ACK_WATCHERS` in `core/mutations` maps each to
/// the query keys it sends stale.
/// **There is deliberately no escape hatch that invalidates everything** — a write command knows
/// what it touched, and any coarse hammer within reach would get used. The surfaces that swap the
/// data wholesale (a full restore) return no ack at all; the front end explicitly refetches every
/// query (`runRestore`).
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WriteAck {
    /// Task ids that were touched (the single-record query `["task", id]` gets invalidated).
    pub(crate) tasks: Vec<i64>,
    /// Decision ids that were touched (the single-record query `["decision", id]` gets invalidated).
    pub(crate) decisions: Vec<i64>,
    /// Automation ids the write made. Not an invalidation key — the "automations" scope already
    /// reaches every automation query — but the one road back from a write to what it created, so a
    /// screen that has just made an automation can open it without going to look for the row that
    /// was not there before.
    pub(crate) automations: Vec<i64>,
    /// Library action ids the write made — [`Self::automations`] one layer down, for a build screen
    /// that has just made an action on the spot and goes on to build it (`AMB-D-956`).
    pub(crate) actions: Vec<i64>,
    /// Placements the write put on for the reader rather than picked by them — the built-in that closes
    /// a filed task, put on after the first action (`AMB-T-5797`), and the built-in that takes a task,
    /// put on as a role's start (`AMB-D-1123`) — so the picture can say so.
    pub(crate) placements: Vec<i64>,
    /// Coarse-grained scopes to invalidate ("tasks"/"decisions"). Empty means there is no query to
    /// invalidate — as with a roster write, where refetching the snapshot in `loadSnapshot` is
    /// enough to show the change.
    pub(crate) scopes: Vec<&'static str>,
}

/// What a force-cancel of a run answers: whether this press was the one that stopped it, and the ack
/// the pressing screen redraws on — flattened, so the front end reads it as a [`WriteAck`] with one
/// more field (`forceCancelRun`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStopAck {
    pub(crate) stopped: bool,
    #[serde(flatten)]
    pub(crate) ack: WriteAck,
}

/// For the "location" line under Settings > Data. Returns the real, OS-independent path (the
/// app-data root).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct StoreLocationsDto {
    /// Absolute path of the app-data root (the parent directory of the single `store.sqlite`).
    pub(crate) root: String,
}

/// The two license files the app ships beside itself, for the credits screen: Amenbo's own and the
/// notices for the third-party software and data compiled or bundled into it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct LicensesDto {
    /// The text of `LICENSE` (Apache-2.0).
    pub(crate) license: String,
    /// The text of `THIRD-PARTY-NOTICES`, as `scripts/gen-third-party-notices.mjs` wrote it.
    pub(crate) third_party_notices: String,
}

/// The one font a skin carries, on the way to the window. The bytes ride as base64 with the
/// wrapping already taken out — the window decodes once and hands the buffer to `FontFace`, which
/// is measurably quicker than a `data:` URI and touches no CSP directive.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinFontDto {
    /// The name the generated face is given, and the one the skin's `font` puts at the head of its
    /// stack.
    pub(crate) family: String,
    /// The woff2, base64, clean.
    pub(crate) data: String,
}

/// One picture a skin lays behind one of its surfaces, on the way to the window: the file it is in
/// and the two words that say how it is laid. The url is not here — where a custom protocol lives
/// differs by platform, and building one is the window's (`app/src/core/customScheme.ts`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinBackgroundDto {
    /// The file inside the skin's zip, by the name it has in there. What the window puts on the
    /// address it builds for [`crate::skinproto`].
    pub(crate) file: String,
    /// `cover`, `contain` or `tile`, as the check left it.
    pub(crate) fit: String,
    /// Where in its place the picture sits — one of the nine spots, as the check left it.
    pub(crate) at: String,
}

/// The skin this device has on, as the window wears it: the two sides' tables of token name to
/// value, with the leading `--` left off the way the file writes them. `null` from the command
/// rather than an empty pair when nothing is on — "no skin" and "a skin that sets nothing" are not
/// the same answer, and only one of them can happen.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinTablesDto {
    /// The skin's own name, the one the config holds and the file is kept under.
    pub(crate) name: String,
    /// What it is called on screen, in the author's own words.
    pub(crate) title: String,
    /// The same name per language, where the author wrote any: language code to the name in that
    /// language. Empty on a skin that wrote none, which is every skin that came from before
    /// `titles:` was a key. Picking one of them is the window's (`AMB-D-396`).
    pub(crate) titles: std::collections::BTreeMap<String, String>,
    /// The light side's values, as the check left them: known names a skin may set, text only.
    pub(crate) light: std::collections::BTreeMap<String, String>,
    /// The dark side's values, on the same terms.
    pub(crate) dark: std::collections::BTreeMap<String, String>,
    /// The drawings it lays in place of this build's own, by the name of the icon each one stands
    /// in for — each one a `data:` URI the window lays as a mask (`AMB-D-937`). Empty on a skin
    /// that replaced none, which is every skin that carries no drawings.
    ///
    /// The bytes ride here rather than being fetched, the way the face's do: a drawing is a few
    /// kilobytes, every replaced one is wanted the moment the window draws anything, and a mask
    /// laid from a `data:` URI needs no door opened in the CSP that is not open already. What
    /// the icon is held against is not here — the name is one this build draws and the bytes are
    /// a drawing a mask can be read off, both settled by the check.
    pub(crate) icons: std::collections::BTreeMap<String, String>,
    /// The font it carries, where it carries one the check took.
    pub(crate) font: Option<SkinFontDto>,
    /// The pictures it lays, by the place each one goes (`c-bg`, `c-surface`, `c-sunken`,
    /// `c-pane-bg`). Empty on a skin that carries none, which is every skin that is not packed.
    pub(crate) backgrounds: std::collections::BTreeMap<String, SkinBackgroundDto>,
    /// What the skin's file was when these tables were read off it, for the window to put on the
    /// addresses it builds. A skin taken in again under the same name keeps the name and the
    /// filenames inside it, so without this the webview would draw the pictures it already has.
    /// `built-in` on the ones that ship inside the build, whose materials cannot change under a
    /// running window.
    pub(crate) stamp: String,
}

/// One skin this device holds, as the settings screen lists it. The fields are the header's, and
/// `error` is what came back where the file would not read — it is one of the person's own files,
/// sitting in the directory, so it is listed rather than left out.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinRowDto {
    pub(crate) name: String,
    pub(crate) title: String,
    /// The name per language, on the terms `SkinTablesDto` holds it. Empty on a row that would not
    /// read, the way the rest of the header is.
    pub(crate) titles: std::collections::BTreeMap<String, String>,
    pub(crate) author: Option<String>,
    pub(crate) version: Option<String>,
    /// The sides the author says they made, `light` and `dark` in the order written.
    pub(crate) themes: Vec<String>,
    pub(crate) license: Option<String>,
    pub(crate) homepage: Option<String>,
    /// Why this file could not be read, where it could not. `null` on every skin that reads.
    pub(crate) error: Option<String>,
    /// The face it carries and the licence that face is under, where it carries one the check
    /// took. The licence in full is not here — it is a document, and it is fetched when it is
    /// opened rather than on every listing.
    pub(crate) font_family: Option<String>,
    pub(crate) font_license: Option<String>,
    /// The name of the file this device keeps the skin under, extension and all. `null` for the
    /// four that ship inside the build, which are held in no file — which is also what says
    /// whether there is anything to write out.
    pub(crate) file_name: Option<String>,
}

/// What this device holds, and which of them is on. `on` may name a skin that is not in `skins` —
/// the file can be moved aside from underneath the setting, and saying so is better than quietly
/// showing nothing selected.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinListDto {
    pub(crate) on: Option<String>,
    pub(crate) skins: Vec<SkinRowDto>,
}

/// One thing the check set aside while reading a file the reader is about to take in. `theme` is
/// `null` for a header key, which belongs to no side.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinWarningDto {
    /// `unknown` (a name this build has no meaning for), `closed` (one it keeps to itself),
    /// `notText` (a value that did not arrive as text), `unsafeValue` (one that is text and is not
    /// a shape a value may have), `scale` (a multiplier not taken as written), `frame` (a frame
    /// value not taken as written), `choice` (a word outside the list this build draws),
    /// `background` (a background that is not laid), `icon` (a drawing that is not laid in place
    /// of an icon), or `font` (the one embedded font).
    pub(crate) kind: String,
    pub(crate) theme: Option<String>,
    pub(crate) key: String,
    /// Why, where the kind alone does not say it — in English, the way a refusal reads. `null` for
    /// the three that are about one named key and say the whole of it by kind.
    pub(crate) detail: Option<String>,
}

/// One pairing that came out under its floor, with the numbers. The names are token names and the
/// numbers are numbers, so the row reads the same in every language.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinReadingDto {
    pub(crate) theme: String,
    pub(crate) ink: String,
    pub(crate) ground: String,
    pub(crate) ratio: f64,
    pub(crate) floor: f64,
}

/// What reading one file gave, for the screen that is about to take it in. A file the check turns
/// away does not come back as one of these — it comes back as the command failing, because there is
/// nothing of it to show and nothing to decide.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinJudgementDto {
    pub(crate) name: String,
    pub(crate) title: String,
    /// The name per language, on the terms `SkinTablesDto` holds it — here as well, because the
    /// panel names the skin before it is taken in, and it names it to the same reader.
    pub(crate) titles: std::collections::BTreeMap<String, String>,
    pub(crate) author: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) themes: Vec<String>,
    /// The version of the skin already kept under this name, where one is. `Some(None)` cannot be
    /// spelled here, so a held skin whose author wrote no version comes back as `held` with a null
    /// version — the screen says "the one there" rather than naming it.
    pub(crate) held: bool,
    pub(crate) held_version: Option<String>,
    pub(crate) warnings: Vec<SkinWarningDto>,
    /// The pairings under their floor, worst first.
    pub(crate) short: Vec<SkinReadingDto>,
    /// The colours no number could be read from, as `side.name`.
    pub(crate) unread: Vec<String>,
    /// The grounds a picture is laid over, by token name. Nothing on one of them was measured, so
    /// the screen says so rather than leaving a reader to read `measured` as the whole screen.
    pub(crate) covered: Vec<String>,
    /// How many pairings were measured, so "nothing fell" is told from "nothing ran".
    pub(crate) measured: u32,
    /// The font it carries, where the check took one. Here as well as in the tables because the
    /// screen asks what the face has glyphs for before the file is taken in, not after.
    pub(crate) font: Option<SkinFontDto>,
    /// Every file the skin carries beside its document, in the order its zip holds them. What the
    /// file holds rather than what the document names, so a reader is shown the whole of what
    /// would land on their machine.
    pub(crate) carries: Vec<SkinMaterialDto>,
}

/// One file a skin carries, for the panel that lists what is in it before it is taken in.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SkinMaterialDto {
    /// The name it has in the zip, which is the name the document points at it by.
    pub(crate) file: String,
    /// What it weighs unpacked.
    #[ts(type = "number")]
    pub(crate) bytes: u64,
    /// What the bytes turned out to be — `png`, `jpeg`, `webp`, `svg`, `woff2` — or `null` where
    /// they are neither a picture nor a face. A form is not translated: it reads the same in every
    /// language, the way a token name and a ratio do.
    pub(crate) kind: Option<String>,
    /// Where the document points at this file, as the panel writes a key — `font_file`,
    /// `backgrounds.<place>` or `icons.<name>`. `null` where nothing in the document names it,
    /// which is a file that rides along and is drawn with nowhere.
    pub(crate) named_at: Option<String>,
}

/// One row of the change feed. **Which row of which table changed, and how** — that is all; no
/// values, no bodies (the caller refetches from the source of truth).
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRowDto {
    /// Dataset the changed row belongs to (`task`, `task_comment`, `decision`, ...).
    pub(crate) dataset: String,
    /// Id of the changed row (the conversational number itself).
    pub(crate) row_id: i64,
    /// `insert` / `update` / `delete`.
    pub(crate) op: String,
}

/// The changes after a cursor. The GUI folds them into scopes and invalidates **only what moved**.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesDto {
    /// Oldest first. Empty when `expired`.
    pub(crate) rows: Vec<ChangeRowDto>,
    /// The cursor to pass next time: the id of the last row if there were any, otherwise the cursor
    /// that came in. When `expired`, it is **the feed's current head** — after a full refetch
    /// (reconcile), the caller can resume incremental reads from there (changes that landed during
    /// the refetch stay ahead of the cursor, so none are lost).
    pub(crate) cursor: i64,
    /// The page was cut short by `limit` — there is more. The caller calls again with the returned
    /// cursor.
    pub(crate) more: bool,
    /// **The cursor has expired.** Truncation discarded rows the caller had not read, and the feed
    /// can no longer say what changed. Reading the empty response as "nothing changed" would freeze
    /// the screen on stale data, so the caller sees this and falls back to refetching from the source
    /// of truth.
    pub(crate) expired: bool,
}

/// What `decision_page` returns: the decisions on the page, plus the total count before paging.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DecisionPageDto {
    pub(crate) decisions: Vec<DecisionDto>,
    pub(crate) total_matched: usize,
}

/// One state the decision list can be narrowed to. Draft is a flag and superseded an edge, so a decision
/// can be in more than one at once.
#[derive(Clone, Copy, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub enum DecisionStateDto {
    Draft,
    Decided,
    Rejected,
    Superseded,
}

/// The order a page of decisions comes in. `createdDesc` is what `decision_page` falls back on; the decision
/// list offers the other four.
#[derive(Clone, Copy, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub enum DecisionOrderDto {
    CreatedDesc,
    NumberDesc,
    NumberAsc,
    DecidedDesc,
    DecidedAsc,
}

/// Which face of a record the words landed on — the wire form of
/// [`amenbo_core::query::HitFace`]. Crossing as a name rather than a rank keeps the face something the
/// screen can label and icon; the rank is the engine's business.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "snake_case")]
pub enum SearchFaceDto {
    Title,
    Body,
    Comment,
    Label,
    Attachment,
}

/// One place the words are written: the face, the record that face belongs to, and the excerpt that
/// points at it. The wire form of [`amenbo_core::query::SearchHit`].
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SearchHitDto {
    pub(crate) face: SearchFaceDto,
    /// Which side the record is on — `task` or `decision`. The face alone does not say: a title is either.
    pub(crate) kind: String,
    /// The record's ref (`AMB-T-<n>` / `AMB-D-<n>`) — what the row opens, and where the number in it
    /// comes from.
    pub(crate) r#ref: String,
    pub(crate) title: String,
    /// The comment the words are in (`AMB-TC-<n>` / `AMB-DC-<n>`), when the hit is not on the record's
    /// own faces.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) comment: Option<String>,
    /// The hit's own instant, RFC3339 — a comment's posting time, or when the text it sits in was last
    /// written.
    pub(crate) at: String,
    pub(crate) snippet: String,
    /// Where in `snippet` the words landed, for the row to highlight. Sorted and never overlapping, and
    /// counted in the excerpt's **characters** — `Array.from(snippet)` splits it in that unit, `snippet[i]`
    /// does not.
    ///
    /// The core says this so that the screen does not have to match anything itself: the folding a match
    /// takes (NFKC, case, kana) lives with the index, and a second one on this side would be a second
    /// answer to what a term matches (`AMB-D-566`).
    pub(crate) matches: Vec<SearchMatchDto>,
    /// Where the record this row points at stands — what the row shows past the ref and the title, so the
    /// reader can tell a task still to be done from one that is over without opening it. Absent only when
    /// the record stopped being readable between the page and the read that fills this in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) standing: Option<SearchStandingDto>,
}

/// A record's state, and — for a task — its priority and what it is filed under. The wire form of
/// [`amenbo_core::query::HitStanding`]; `kind` on the row says which vocabulary `status` is drawn from.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SearchStandingDto {
    /// `todo` / `in_progress` / `done` / `blocked` / `rejected` for a task, `decided` / `rejected`
    /// for a decision.
    pub(crate) status: String,
    /// Tasks only, and only where one was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) priority: Option<String>,
    /// Whether the writing is still unfinished — decisions only, and `false` for a task. The status
    /// cannot stand in for it: a decision is `decided` from the moment it is saved (`AMB-D-918`).
    pub(crate) draft: bool,
    /// Tasks only, in axis order — empty for a task placed on no axis.
    pub(crate) labels: Vec<SearchLabelDto>,
}

/// One placement, in the words a person gave it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SearchLabelDto {
    pub(crate) axis: String,
    pub(crate) value: String,
}

/// One run of `snippet` a term landed on — half-open, in characters. The wire form of
/// [`amenbo_core::query::MatchRange`].
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SearchMatchDto {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// One page of hits, and how many there are in all.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SearchResultDto {
    pub(crate) hits: Vec<SearchHitDto>,
    /// How many there are in all — what tells the screen its page left something behind.
    pub(crate) total_matched: usize,
}

/// What a reference resolves to (`kind` — task or decision — and the entity's id). The GUI branches
/// on it to decide which detail pane a link opens.
///
/// It is the answer to `resolve_ref` and the payload of the board's `ref-activated` event, which are
/// the two ways a ref becomes a destination: one clicked in a body, and one clicked in a pane of the
/// talk window (`crate::windows::show_ref`). The same shape for both on purpose — a ref that came
/// from the other window is not a second kind of destination, and giving it one would be an invitation
/// for the two to drift over what a click opens.
// Clone because Tauri's `emit` takes the payload by value and may hand it to more than one listener.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct RefTargetDto {
    #[ts(type = "\"task\" | \"decision\"")]
    pub(crate) kind: String,
    /// The entity's primary key (an integer for both tasks and decisions). `kind` says which table
    /// it points into.
    #[ts(type = "number")]
    pub(crate) id: i64,
}

/// **A place on the ledger a run's pane sends the reader to** (`AMB-T-5539`): one automation's build
/// screen, with the box the run stopped at pressed where there is one, or — with no automation named —
/// the project's automations on the tab the run is listed on, or — with an axis named — the project's
/// board with its classification panel open on that axis, where a value holding a waiting run's tasks
/// back is closed (`AMB-D-999`). It is asked for from the workspace and followed on the board, so
/// when the two are separate windows it crosses between them (`crate::windows::show_ledger`), the
/// way a ref does ([`RefTargetDto`]).
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct LedgerPlaceDto {
    /// The project the place is in. Absent only with `triggers` set and no automation or axis named:
    /// the "triggers" tab with every project picked — the workspace bar's chip (`AMB-D-1275`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) project: Option<i64>,
    /// The automation whose build screen to open. Absent is the tab named by `runs`, or the
    /// "triggers" tab where `triggers` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) automation: Option<i64>,
    /// The box to press on that screen — the placement the run stopped at.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) placement: Option<i64>,
    /// With no automation named, the tab the run is listed on: "history", or "running" for a failure
    /// nobody has acknowledged yet (`AMB-D-955`). Absent is "history". Passed through as it came: only
    /// the ledger that opens the tab reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "\"running\" | \"history\"")]
    pub(crate) runs: Option<String>,
    /// The axis to open the project's classification panel on. Named, it wins over the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) dimension: Option<i64>,
    /// With no automation named, open the "triggers" tab rather than one listing runs — the
    /// workspace sidebar's "see all" under what starts on its own (`AMB-D-1275`). Absent is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) triggers: Option<bool>,
}

/// A folder to work in and the project it belongs to — the first loop's one press, on its way from
/// the ledger to the workspace (`app/src/components/FirstLoop.tsx`).
///
/// It travels only when the two faces are in two windows: the press is made on the board and the
/// face is in the other window, so it goes out to the host and comes back as the `terminal-open-in`
/// event (`crate::windows::talk_raise`). In one window the same pair is handed down the tree and
/// never comes here.
///
/// **Both halves travel, and neither is filled in at the far end.** A pane belongs to a project and
/// can never be moved to another, so a folder that arrived without its project is one the face would
/// have to guess at — and that guess put a pane under the wrong project for good (`AMB-T-3708`).
// Clone because Tauri's `emit` takes the payload by value and may hand it to more than one listener.
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct OpenInDto {
    /// The project the pane will belong to, named by the screen the press was made on.
    #[ts(type = "number")]
    pub(crate) project: i64,
    /// The folder to work in, or nothing where the ask names a pane and the record it came from
    /// holds no folder. The face checks it against that project's bindings before a pane is made,
    /// and opens nothing where the pair does not hold (`app/src/shell/WorkspaceFace.tsx`); an ask
    /// with no folder is answered on the face instead, by the question a pane is always made
    /// through (`app/src/shell/FolderChoice.tsx`).
    #[ts(optional)]
    pub(crate) dir: Option<String>,
    /// The pane the ask is about, where it is about one: the place a task or a decision was made in
    /// (`AMB-D-897`). The face goes to it where it is open, and opens it again under this same id
    /// where it is not — the id is what a provider's own home is named after, so a place opened
    /// again under a new one would be a different place (`crate::pane_home`).
    #[ts(optional)]
    pub(crate) pane: Option<String>,
    /// The run that pane is drawn for, where the ask came off the "running" tab. It says which of
    /// two things to do with `pane` when nothing stands under that id: a place a record was made in
    /// is opened as an ordinary empty pane, and a run's place is stood for the run — so the step it
    /// opens next lands in it rather than in a second pane under the same id
    /// (`app/src/talk/layout.ts`).
    #[ts(type = "number")]
    #[ts(optional)]
    pub(crate) run: Option<i64>,
    /// The launch `run` is a seat of, where it is one (`AMB-D-1123`). `pane` is then the launch's, and
    /// the face puts `run` in front in it — or stands it for the launch with `run` in front. With no
    /// `run`, it is a launch that has none yet — one waiting for a task to take — and its pane is
    /// stood with no seat in front.
    #[ts(type = "number")]
    #[ts(optional)]
    pub(crate) launch: Option<i64>,
}

/// One permanent comment on a decision record, for the GUI. Task comments ride in the per-task
/// `task_activity` (kind=comment), but decisions have no activity path, so they get a read DTO of
/// their own. The author's facet is resolved to a display name from config; the times are sent as
/// they are, for the front end to word.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DecisionCommentDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) at: String,
    pub(crate) author: ActorDto,
    pub(crate) text: String,
    /// When the body was later edited. Absent when it was never edited (same meaning and same
    /// treatment as [`ActivityItemDto::edited_at`] on task comments).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) edited_at: Option<String>,
}

/// One attachment on a task or decision record, for the GUI's viewer. The blob's bytes do not ride
/// along — only the metadata needed to branch on `mime` and to assemble the stream URL
/// (`blobHash`). `present` says whether the blob's bytes are on this machine (metadata survives
/// without them, and then it is false; there is no way to get them back, so the viewer cannot open
/// it). In `url` mode, `url` is set and the blob metadata is empty.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    #[ts(type = "\"blob\" | \"url\"")]
    pub(crate) kind: String,
    pub(crate) blob_hash: Option<String>,
    pub(crate) filename: Option<String>,
    pub(crate) mime: Option<String>,
    pub(crate) size_bytes: Option<i64>,
    pub(crate) url: Option<String>,
    /// Are the blob's bytes on this machine? (Meaningless in `url` mode, where it is always false.)
    pub(crate) present: bool,
    #[ts(type = "\"human\" | \"ai\" | null")]
    pub(crate) created_by_kind: Option<String>,
}

/// The session a task or a decision was made in, for the row its detail pane draws (`AMB-D-897`).
///
/// **The way back is not in it.** The row holds three values, and the third is the handle the pane's
/// provider is resumed from — which is the one thing a webview has no business carrying. What the
/// screen needs is what to draw and what to press; going back in is asked for by naming the record,
/// and the handle is read and used where it already lives
/// (`crate::commands::task_pane_opens_again`, `crate::pty`).
///
/// **`paneName` is what the pane was called when the record was made**, which is not always what it
/// is called now. A pane still open in this run has a live name, and the screen prefers it
/// (`crate::frames::frame_names`) — this is what is left when there is no live one to prefer.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct MadeInDto {
    /// The id of the pane it was made in (`crate::frames`).
    pub(crate) pane: String,
    /// What that pane was called at the time, or nothing for a pane nobody had named.
    pub(crate) pane_name: Option<String>,
}

/// One git commit SHA recorded on a task. Amenbo keeps the SHA as an opaque string — it
/// never reads git, verifies the commit, or knows which forge it lives on; the AI does that with
/// `git show <sha>`. `createdByKind` is who recorded it (the GUI's actor is always human).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskCommitDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// The full commit SHA, lower-case hex (40 for SHA-1, 64 for SHA-256).
    pub(crate) sha: String,
    #[ts(type = "\"human\" | \"ai\" | null")]
    pub(crate) created_by_kind: Option<String>,
}

/// Every task one task is directly tied to by a dependency, **ended or not** — what the detail pane
/// lists, read for the one task that is open and never carried on a card.
#[derive(Serialize, Default, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TaskDependenciesDto {
    /// The tasks this one waits on, in the order the dependencies were made.
    pub(crate) blockers: Vec<LinkedTaskRefDto>,
    /// The tasks that wait on this one, in the same order.
    pub(crate) dependents: Vec<LinkedTaskRefDto>,
}

/// The payload of the `data-progress` event: the camelCase DTO of core's
/// [`amenbo_core::progress::Progress`]. `phase` is the stable string from `phase_str`, which the
/// GUI localizes. The startup migration ([`crate::migrate`]) reports itself in the same shape — one
/// way of showing progress is enough.
#[derive(Debug, Serialize, Clone, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DataProgressDto {
    /// What it is doing (`snapshotting`, `verifying`, `copying`, ...; the GUI localizes it).
    pub(crate) phase: String,
    /// Units completed (from 0).
    pub(crate) done: u32,
    /// Total units, when known.
    pub(crate) total: Option<u32>,
}

/// What [`run_backup`](crate::commands::run_backup) returns: the camelCase DTO of core's
/// [`amenbo_core::archive::BackupReport`].
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct BackupReportDto {
    /// Path of the archive that was written.
    pub(crate) path: String,
    /// Size of the archive, in bytes.
    pub(crate) bytes: usize,
}

/// What [`run_restore`](crate::commands::run_restore) returns: the camelCase DTO of core's
/// [`amenbo_core::archive::RestoreReport`].
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct RestoreReportDto {
    /// Where the old source of truth was set aside when it was replaced. None when nothing was
    /// replaced (a fresh creation).
    pub(crate) previous_saved_to: Option<String>,
    /// How many attachment blobs were written (blobs the destination already had, by hash, are not
    /// counted).
    #[ts(type = "number")]
    pub(crate) blobs: u64,
    /// How many skin files were written beside the restored store (a skin the destination already
    /// held under that name is left alone, and is not counted).
    #[ts(type = "number")]
    pub(crate) skins: u64,
    /// How many older rollback points this restore's set-aside copy overtook and deleted. It is a
    /// report so that nothing is deleted silently, so the screen shows it only when it is non-zero.
    #[ts(type = "number")]
    pub(crate) superseded: usize,
    /// What the version chain did to the staged store. **Some only when it actually ran**, so a null
    /// check is all the front end needs to say "the archive you restored is not in the shape it was
    /// taken in".
    pub(crate) migration: Option<MigrationRunDto>,
}

/// The camelCase DTO of a version-chain run (core's
/// [`amenbo_core::store_engine::migrate::Run`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct MigrationRunDto {
    /// The format version the store carried before the run. `number` on the TS side (the default
    /// `bigint` cannot be interpolated into a sentence).
    #[ts(type = "number")]
    pub(crate) from: i64,
    /// The format version it carries now.
    #[ts(type = "number")]
    pub(crate) to: i64,
    /// Names of the steps that were applied, in order.
    pub(crate) applied: Vec<String>,
}

/// What [`run_export`](crate::commands::run_export) returns: the directory it wrote to, how big it is, and how many attachments
/// were carried out.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ExportReportDto {
    pub(crate) path: String,
    /// Total bytes of the directory that was written (`export.json` plus the attachment files). This
    /// is the number the completion message shows in KB — count only the JSON and a bundle carrying
    /// heavy attachments would claim to be far smaller than it is.
    pub(crate) bytes: usize,
    /// How many attachment files were written into `attachments/`.
    pub(crate) attachments: usize,
    /// How many attachments could not be carried out because their bytes are gone (we do not drop
    /// them silently).
    pub(crate) missing: usize,
}

/// One bound folder whose managed block is out of date. `version` is the version of that folder's
/// block; `current` is this binary's version ([`amenbo_core::agents::MANAGED_BLOCK_VERSION`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct StaleBlockDto {
    pub(crate) dir: String,
    pub(crate) file: String,
    pub(crate) version: u32,
    pub(crate) current: u32,
}

/// What `resync_managed_blocks` returns. `scanned` is how many folders that actually exist were
/// walked; `updated` lists the `(dir, file)` pairs rewritten to the current version — only the ones
/// whose content really changed.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ResyncReportDto {
    pub(crate) scanned: u32,
    pub(crate) updated: Vec<ResyncedDto>,
}

#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ResyncedDto {
    pub(crate) dir: String,
    pub(crate) file: String,
}

/// One issue on the doctor screen (the same shape as core's
/// [`amenbo_core::validate::DoctorIssue`]). **No prose sentence rides along**: core returns only a
/// `kind` (the id of a message template) and `params` (what differs), and the surface composes the
/// sentence a person reads (the GUI localizes it by `config.language`; the CLI is always English).
/// The GUI's message table, and the affordances for how to fix each issue, live in
/// `src/core/i18n/locales/`, and they point at affordances that really exist in the GUI (the repair button
/// under Settings > Integrity, the folder list in project settings).
#[derive(Serialize, Clone, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DoctorIssueDto {
    pub(crate) kind: String,
    pub(crate) severity: String,
    pub(crate) target: String,
    pub(crate) params: std::collections::BTreeMap<String, String>,
}

/// What `doctor_report` returns.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DoctorReportDto {
    pub(crate) ok: bool,
    pub(crate) errors: usize,
    pub(crate) warnings: usize,
    pub(crate) issues: Vec<DoctorIssueDto>,
}

/// The question waiting to be put to the user: may Amenbo wire its lint into your git hooks?
///
/// **There is one of it, ever** — not one per repository. It carries only what the wording needs, which is
/// the name of this build, and nothing about where an answer would land. Which repositories are bound,
/// which slots are empty, which a stranger holds, whether the hooks directory is one the whole team shares
/// — all of that is `amenbo_core::hooks::install`'s to act on, and none of it is a fork in the user's
/// road: nobody wants an AMB-T-… in their commits *here* but not *there*, so a screen that laid the
/// machinery out — or listed the folders — would be asking them to solve Amenbo's problem. What is still
/// unwired afterwards is the setup banner's to report ([`HookNoticeDto`]), where it is a statement rather
/// than a question.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct HookOfferDto {
    /// What this build of Amenbo is called on the command line, which is what its hooks will actually
    /// run and what its guidance tells the user to type. The dev channel answers `amenbo-dev`, so the
    /// name travels rather than being spelled into the wording.
    pub(crate) cmd: String,
}

/// One bound repository the banner has something to say about — the raw material for its wording, never
/// the sentence, as with [`HookOfferDto`].
///
/// Its two lists are two different things: [`HookNoticeDto::unwired`] is a standing state (the lint is not
/// running in these slots, and `hooks install` wires them — coexisting with another tool's hook where one
/// is there), while [`HookNoticeDto::restored`] is a transient event (a block of ours was found damaged or
/// stale this session and put back). A repository appears when either list is non-empty.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct HookNoticeDto {
    /// The project's name, so the banner can say which one it is about.
    pub(crate) project_name: String,
    /// The git repository this notice is about, which is also what identifies it.
    pub(crate) dir: String,
    /// What this build is called on the command line, for the same reason [`HookOfferDto::cmd`]
    /// carries it: the dev channel answers `amenbo-dev` and the wording must not spell either in.
    pub(crate) cmd: String,
    /// Slots with no block of ours (empty, or another tool's hook without Amenbo's block), which
    /// `hooks install` wires.
    pub(crate) unwired: Vec<String>,
    /// Slots whose block of ours was found damaged or stale this session and restored — something had
    /// changed or removed it (a tool regenerating its hook, a hand-edit). Empty in the ordinary case.
    pub(crate) restored: Vec<String>,
}

/// What the plugins became, for the band that says so once (`AMB-D-884` / [`amenbo_core::handover`]).
///
/// It carries the counts and the names, never the sentence — the wording is the screen's, in the
/// reader's own language, the way [`HookNoticeDto`] hands over its slots rather than its warning.
///
/// The Viewer's line is its own field rather than a name in [`HandoverDto::plugins`], because what is
/// said about it is not "it moved": a device that was carrying starts its next send by placing the whole
/// backlog again, and that is a fact about what happens next rather than about where a setting went.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct HandoverDto {
    /// Which of the four were installed on this device, in the order the migration takes them.
    pub(crate) plugins: Vec<String>,
    /// How many connections landed on this device's notification shelf.
    #[ts(type = "number")]
    pub(crate) targets: usize,
    /// How many projects came away with notification settings of their own.
    #[ts(type = "number")]
    pub(crate) projects: usize,
    /// Whether anything of the Viewer was taken in — its keys, or the switch.
    pub(crate) viewer: bool,
}

/// One AI harness a folder could start its session on `amenbo agent` with, and the text that would do it
/// ([`amenbo_core::harness`]).
///
/// The request travels with the row rather than being fetched on a click, because the surface it is on
/// both shows it and copies it: text fetched on the click would be text nobody read, and a button that
/// had to go and ask first could hand over an empty clipboard with no second chance to notice. It is a
/// few hundred bytes per unwired tool.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentHookToolDto {
    /// The catalog's own id for it (`claude-code`), which is also what `agent-hook snippet` takes.
    pub(crate) tool: String,
    /// The product's name for itself, for the sentence.
    pub(crate) label: String,
    /// The file the configuration goes into, relative to the folder.
    pub(crate) paste_into: String,
    /// What the reader is handed: the request to give the AI they work with, carrying the configuration
    /// and this build's launch command ([`amenbo_core::harness::request`]).
    pub(crate) request: String,
}

/// One harness a project is still waiting to be wired to, and the folders waiting for it — what the
/// project screen's standing row is drawn from (`AMB-D-459`).
///
/// **One text, many folders.** The request for a harness is the same wherever it is pasted; only the path
/// it goes into changes. So the tool is carried once and the folders are a list beside it, rather than the
/// text being repeated per folder — which is what kept the startup banner from being readable at four
/// folders.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentHookWiringDto {
    /// The harness, with the text that asks for its wiring.
    pub(crate) tool: AgentHookToolDto,
    /// This project's folders where that tool is not wired. Never empty — a tool nothing is waiting for
    /// is left out rather than carried with an empty list.
    pub(crate) dirs: Vec<String>,
}

/// The whole catalog and this project's folders — what the settings screen's "take the request" face is
/// drawn from (`AMB-D-670`).
///
/// **Two lists, not rows.** [`agent_hook_project_wiring`](crate::commands::agent_hook_project_wiring) answers with the tools a folder is waiting on,
/// so its unit is a pairing and a tool nothing waits for is left out. This one is the reader coming to
/// fetch text, so the tool is theirs to pick out of the whole catalog and the folders are the same
/// wherever they paste it — pairing them would be inventing an order the reader already knows.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentHookRequestsDto {
    /// Every harness Amenbo knows, in catalog order, each with the text that asks for its wiring.
    pub(crate) tools: Vec<AgentHookToolDto>,
    /// This project's bound folders — where the picked tool's request is pasted. Empty for a project
    /// nothing is bound to.
    pub(crate) dirs: Vec<String>,
}

/// Everything the screen that connects an AI draws (`AMB-D-681`): the projects a server can be
/// pointed at, and one row per app.
///
/// The two are asked for together because the screen reads them against each other — a row's ticks
/// are the projects whose folder that app already reaches, and neither half says that on its own.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct McpSetupDto {
    /// The projects that can be reached at all: the ones with a folder bound. A project with none
    /// has nowhere to point a server, and a tick beside it would write an entry naming nothing.
    pub(crate) projects: Vec<McpProjectDto>,
    /// Every app Amenbo knows, in the catalog's order.
    pub(crate) apps: Vec<McpAppDto>,
}

/// One project a reader can let an app reach.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct McpProjectDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// Its name as its owner wrote it — what the tick is labelled with.
    pub(crate) name: String,
    /// The folder a server would be pointed at. It is drawn beside the name because two projects can
    /// read alike and their folders never do, and because it is what the entry will actually carry.
    pub(crate) folder: String,
}

/// One app Amenbo can be reached from over MCP, as a screen draws its row (`AMB-D-672`,
/// `AMB-D-673`, `AMB-D-681`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct McpAppDto {
    /// The catalog's own id for it (`claude-desktop`).
    pub(crate) app: String,
    /// The product's name for itself, for the row.
    pub(crate) label: String,
    /// Whether Amenbo writes this one a file to open, rather than handing over a request
    /// (`AMB-D-672`). It is what decides which button the row draws.
    pub(crate) writes_file: bool,
    /// Whether this app already holds Amenbo's server (`AMB-D-673`).
    pub(crate) configured: bool,
    /// The folders those entries reach. Shown beside "set up", because set up for *which* folders is
    /// the half a reader cannot work out for themselves — and it is what the row's ticks open on.
    pub(crate) folders: Vec<String>,
    /// The entries this app still holds under a name Amenbo used to write (`AMB-D-679`), each with
    /// the request that clears it. They are drawn apart from the row's own state: an old entry is not
    /// this app being set up, it is something to take away.
    pub(crate) stale: Vec<McpStaleDto>,
}

/// One entry left behind under a name Amenbo no longer writes, as a row offers to clear it.
///
/// The request travels with it for the reason [`McpRequestDto`]'s do not have to: nothing the reader
/// picks changes it, so it is settled the moment the row is drawn.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct McpStaleDto {
    /// The name it is filed under — what tells two of these apart, and what the request names.
    pub(crate) name: String,
    /// The folder its arguments bind it to, where it names one.
    pub(crate) folder: Option<String>,
    /// The request that asks the reader's AI to delete it and nothing else.
    pub(crate) remove_request: String,
}

/// The two texts a row hands over, for the projects ticked on it right now.
///
/// They are fetched as the ticks move rather than when a button is pressed: the surface both shows a
/// text and copies it, and a button that had to go and ask first could hand over an empty clipboard
/// with no second chance to notice. Empty for the app Amenbo writes a file for — there is no request
/// to give anybody there, and the button beside it writes the file instead.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct McpRequestDto {
    pub(crate) add: String,
    pub(crate) remove: String,
}

/// What [`repair_pointers`](crate::commands::repair_pointers) returns: how many folders were fixed, and how many were left waiting on
/// a human's judgement.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts", rename_all = "camelCase")]
pub struct PointerRepairDto {
    /// Folders whose pointer was rewritten, or written back, in the current format.
    pub(crate) repaired: Vec<String>,
    /// Folders left untouched because their owner could not be determined uniquely (the human
    /// rebinds them through "open folder").
    pub(crate) unresolved: Vec<String>,
}

/// What `doctor_fix` returns: what was cleaned up, and how much of it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct DoctorFixDto {
    /// Attachment rows swept because the record they hung off is gone. Counted apart from
    /// `reclaimed_blobs`: that counts **files**, and a `url`-mode orphan frees none.
    pub(crate) swept_attachments: usize,
    pub(crate) reclaimed_blobs: usize,
    pub(crate) freed_bytes: usize,
    pub(crate) forgotten_bindings: usize,
}

/// One agent a folder's pane could be opened with, and what the folder and this machine say about
/// it (`crate::wake`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct WakeCandidateDto {
    /// The id, which is what a face hands back when the reader picks this one — a catalog row's, or
    /// one of this device's own registrations.
    pub(crate) id: String,
    /// The product's own name for itself, or what the reader called their own row.
    pub(crate) label: String,
    /// What it is started as — shown where it is missing, because that is the word to install. For a
    /// registered row it is the first word of `line`, which is the whole of what can be looked for.
    pub(crate) command: String,
    /// The command line as the reader wrote it — present **exactly** for a row they registered
    /// themselves (`AMB-D-794`), and absent for a catalogued one.
    ///
    /// Its presence is what tells a face which rows it may correct and delete, and its text is what
    /// the face shows before the row is pressed: a registered line runs in a terminal, so somebody
    /// choosing it should be able to read what that starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) line: Option<String>,
    /// Whether this folder shows a trace of the provider being used here. Always false for a
    /// registered row: a trace is left against a wiring catalog row, and a registration has none.
    pub(crate) traced: bool,
    /// Whether this machine can start it. Never more than that: see `amenbo_core::wake`.
    pub(crate) installed: bool,
}

/// One model an agent can be started on, as a face draws it (`AMB-D-865`).
///
/// **Two spellings, and both cross.** `id` is what the agent is started with and `label` is what the
/// reader is shown, and for Gemini CLI they are different words for the same model — so a face
/// drawing `id`, or a launch passing `label`, would each be showing or saying something nobody
/// recognises (`amenbo_core::agent_models`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentModelDto {
    /// The spelling the agent takes behind its model flag, exactly as the agent gave it.
    pub(crate) id: String,
    /// The agent's own name for it, for a person to read.
    pub(crate) label: String,
}

/// What an agent answered when it was asked what it can be started on (`AMB-D-865`).
///
/// **`current` is read and never written.** It is the model the agent comes up on when it is handed
/// no model flag, as the agent itself says — so a face can put a name where it would otherwise draw
/// "the agent's own default" and nothing more. Two of the six say which that is; for the rest it is
/// `null`, which is "the agent did not say" and never "there isn't one". Keeping it as this device's
/// choice would put the name on every launch and turn "whatever the agent is on" into "whatever it
/// was on the day this was read" (`amenbo_core::agent_models::Answer`).
#[derive(Default, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentModelListDto {
    /// Everything the agent offered, in the order it gave them.
    pub(crate) models: Vec<AgentModelDto>,
    /// The `id` of the one it is on now, or `null` where it did not say.
    pub(crate) current: Option<String>,
}

/// What a model choice this device has already made looks like to a face (`AMB-D-865`).
///
/// **Two lists, because they answer two different questions.** `chosen` is what the next pane opened
/// with this agent starts on, and `null` is the agent's own default — the state a person is in
/// before they have chosen and the one they go back to. `history` is what was chosen for it before,
/// newest first, and it is the whole of what a face has to offer for an agent whose command cannot
/// be asked for a list at all (`amenbo_core::config::Config::agent_model_history`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentModelKeptDto {
    /// What this agent comes up on, or `null` for the agent's own default.
    pub(crate) chosen: Option<AgentModelDto>,
    /// What was chosen for it before, newest first.
    pub(crate) history: Vec<AgentModelDto>,
    /// The flag this agent's command takes a model behind
    /// (`amenbo_core::harness::Launch::model_flag`), so a face can draw the line a press will run
    /// before it is pressed — the same thing the registration form draws before it saves
    /// (`AMB-D-794`). `null` for a command the reader registered themselves: that line is theirs as
    /// they wrote it and nothing is added to it.
    pub(crate) flag: Option<String>,
}

/// What a running pane is asked to change model with, and what a press would actually put into it
/// (`AMB-D-865`, `crate::wake::wake_switch`).
///
/// **The first three are drawn before the press and the last three are what the press does.** What is
/// typed, whether the model's name goes on that line, and where the machine keeps the change
/// afterwards are the whole of what a person needs to judge it — and two of the six read a named line
/// as a prompt and bill for it (`AMB-T-4581`).
///
/// **Where the name may go is answered here and nowhere else.** A face that composed the line itself
/// would be a second answer to the question this catalog exists to hold, and the two would drift on
/// the row where it costs money (`amenbo_core::harness::switching`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AgentSwitchDto {
    /// The provider's own command, as it is typed — `/model`, or `/models` for OpenCode.
    pub(crate) command: String,
    /// Whether the model's name may go on that command's line.
    pub(crate) carries: AgentSwitchCarriesDto,
    /// Where this machine keeps the change past the session — a path in the reader's home — or
    /// `null` where the provider changes only the session in front of them.
    pub(crate) keeps: Option<String>,
    /// What goes into the pane's input box and is submitted, as a person typing it would.
    pub(crate) line: String,
    /// What is pasted after that line has gone, submitting nothing — the picker's own search text —
    /// or `null` where there is no second half.
    pub(crate) then: Option<String>,
    /// Whether the line settles the model on its own. `false` is the provider's picker left standing
    /// open with the choosing still to do, which is a thing to say rather than a model to claim has
    /// moved.
    pub(crate) settles: bool,
}

/// Where a model's name may go when a running pane is moved (`amenbo_core::harness::Carries`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "snake_case")]
pub enum AgentSwitchCarriesDto {
    /// On the command's own line, and the return settles it: `/model sonnet`.
    Named,
    /// Nowhere. The line is the command alone and it opens the provider's picker, where the choosing
    /// is the person's — a name behind it would be sent to the model as a prompt.
    Picker,
    /// In the picker's search box, pasted after the command has opened it and submitted by nobody.
    Filter,
}

/// Whether what a row says about being installed was got from this machine at all (`AMB-D-792`).
///
/// **It is not `candidates` being empty, and it cannot be read off one.** The row is the whole
/// catalog whatever this machine has on it, so nothing in the list moves when the probe fails —
/// every row simply says `installed: false`, which is the same shape as a machine that really has
/// none. Drawn as that, a machine with four agents on it tells its owner they installed nothing.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "snake_case")]
pub enum WakeReachDto {
    /// This machine answered, so every row's `installed` is a fact about it — including a row that
    /// says false, and including an answer where none of them is true.
    Answered,
    /// This machine could not be asked: the probe's shell would not start, or was still reading the
    /// reader's profile when the deadline ran out (`crate::launch::installed`). **No row's
    /// `installed` means anything**, and what the reader is owed is that it could not be checked and
    /// a way to ask again — never the word "installed" in either direction.
    Unreachable,
}

/// Which agent a folder's pane opens with, and what to put to the reader when that is not settled.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct WakeDto {
    /// The folder this answers for, canonical — what the face opens the pane in, so that the pane
    /// and the answer are about the same folder.
    ///
    /// Absent where the question was asked about a project rather than about one folder
    /// (`crate::wake::wake_choices`): a project's folders are several, and none of them is the
    /// one a pane that has not been opened yet will run in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) folder: Option<String>,
    /// Every catalogued agent, in catalog order. The install notice is drawn from this, which is why
    /// the ones this machine does not have are here too.
    pub(crate) candidates: Vec<WakeCandidateDto>,
    /// The ids the row is drawn from, in catalog order — every catalogued agent (`AMB-D-792`).
    ///
    /// **Not the ids a press may open.** Which of them this machine can start is each row's own
    /// `installed`, and a face that opened one without reading it puts a pane on `command not
    /// found`. It is the whole catalog because a provider left off the row is one the reader cannot
    /// install their way onto.
    pub(crate) offered: Vec<String>,
    /// The id to open with, when nothing needs asking. `None` is the question — put to a person as a
    /// row with nothing on it, whether or not anything on that row can be pressed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) settled: Option<String>,
    /// What this project has settled on **as written** ([`amenbo_core::config::Config::agent_for`]),
    /// rather than what the rank arrives at.
    ///
    /// The two come apart on a machine with one agent installed, where `settled` names it and
    /// nothing was ever kept. A face asking the reader to change the answer draws this: "nothing
    /// kept" and "kept the only one there is" read the same off `settled` and are different answers
    /// to the question being put.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) kept: Option<String>,
    /// Whether this machine was reached at all, which is what every row's `installed` stands or
    /// falls on ([`WakeReachDto`]).
    pub(crate) reach: WakeReachDto,
}

/// One thing an AI said about the session it is running in, on its way to the pane drawing it.
///
/// It is the surface layer's record ([`amenbo_core::session::Said`]) in the shape the webview reads.
/// Every spoken verb carries one line, which is `text`; `briefed` is not spoken and carries none
/// (`AMB-D-805`), and `made` is not spoken either and carries the record it filed instead
/// (`AMB-D-897`).
// Clone for the same reason `PtyChunkDto` is: `emit_to` takes its payload by value.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SessionSaidDto {
    /// The pane it was said in — the same id the terminal was opened under.
    pub(crate) session: String,
    #[ts(type = "\"name\" | \"briefed\" | \"made\"")]
    pub(crate) verb: &'static str,
    /// When it was said (RFC3339 UTC).
    pub(crate) at: String,
    /// The folder the agent was in when it said it. It starts as the one the terminal was opened in
    /// and moves with every `cd`, so it is the agent's own rather than the pane's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) cwd: Option<String>,
    /// The line said.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) text: Option<String>,
    /// The record a `made` statement says was filed from this pane, and `None` on every other verb.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) made: Option<SessionMadeDto>,
}

/// A record a create left the pane a note about (`AMB-D-897`) — the two things it takes to open one.
///
/// **A pair rather than two fields beside the line**: the space and the number mean nothing apart,
/// and a verb carrying one of them would be a statement the band could count and not open.
// Clone for the same reason [`SessionSaidDto`] is: `emit_to` takes its payload by value.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct SessionMadeDto {
    /// Which of the two spaces it is in.
    #[ts(type = "\"task\" | \"decision\"")]
    pub(crate) kind: &'static str,
    /// Its number, which is what the press opens. `number` on the TS side, like every other id the
    /// webview draws: a `bigint` cannot be written into a ref or handed to the command that opens one.
    #[ts(type = "number")]
    pub(crate) id: i64,
}

/// What one frame of the talk window is called, and who called it that — which is what says whether
/// the next naming may replace it ([`amenbo_core::frames`]). It is this run's: a name is about a
/// place, and the places go when the app does (`crate::frames`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FrameNameDto {
    /// The frame it is the name of. Names belong to frames, never to the session running in one.
    pub(crate) frame: String,
    pub(crate) name: String,
    #[ts(type = "\"session\" | \"person\"")]
    pub(crate) by: &'static str,
}

/// A terminal this process has open, as a pane putting itself up is told about it.
///
/// It answers both of the pane's ways in: the terminal it just started, and the one it found already
/// running and adopted (`crate::pty::pty_sessions`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PtySessionDto {
    /// The id the terminal was opened under.
    pub(crate) session: String,
    /// The folder the terminal is running in, as the filesystem spells it — `None` for one opened
    /// without any.
    ///
    /// It is here for the pane that **adopts** this session: where a terminal runs was settled when it
    /// started, and a frame that took one over rather than starting it has no other way to learn it. A
    /// frame that does not know would have to ask the person for the folder again the next time it has
    /// a terminal to start, which is the one flow the face has asked for twice.
    pub(crate) folder: Option<String>,
    /// The id the agent in this terminal was started as — a catalog row
    /// (`amenbo_core::harness::LAUNCHES`) or a command the reader registered — or `None` for a plain
    /// prompt.
    ///
    /// It is here for the reason `folder` is, and for the same pane: what is running was settled when
    /// the terminal started, and a frame that adopted one has no other way to learn it. What reads it
    /// is the control that moves a running pane to another model — a question about the provider in
    /// the pane, so a pane that cannot name the provider draws no control (`AMB-D-865`).
    pub(crate) agent: Option<String>,
    /// **The frame this terminal was opened in**, or absent for one opened without any.
    ///
    /// It is what a face putting its panes back puts each session in by: a frame's id is its own
    /// across arrangements (`AMB-D-897`), where a folder is shared by every pane working in it and by
    /// ended ones too. A session whose frame is not in the arrangement is opened in a new place.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) frame: Option<String>,
    /// **The automation run this terminal carries a step of**, or absent for every other terminal
    /// (`crate::pty::open_step`). A step's terminal belongs to the run's own pane and to nothing
    /// else, so a face putting its panes back never hands it to an ordinary one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) run: Option<i64>,
    /// **When the terminal last wrote something a pane draws**, in milliseconds since the epoch, or
    /// absent for one that has written nothing yet (`crate::pty::Pane`). It moves on the bytes the
    /// terminal wrote, never on what the agent in it says, and not on a chunk that was only a
    /// cursor-position query.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) last_output: Option<i64>,
}

/// What a pane is handed when it adopts a session already running (`crate::pty::pty_attach`).
///
/// **Three things, because a pane that was not on the screen missed all three.** The bytes are the
/// screen to draw; the name is what the session called this frame; the records are what was filed
/// from it. Each of them also travels as it happens, to whichever window is drawing the pane — and a
/// window drawing no pane for this session is told with nothing listening, the drop box already read
/// past (`AMB-T-5196`). So the pane asks for all of it at the one moment it can ask.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PtyAdoptDto {
    /// The tail, in the runs it was written in.
    pub(crate) replay: Vec<PtyReplayDto>,
    /// The last name the session gave itself, or `None` where it never did. Whether it goes on the
    /// frame is the window's call: a name a person typed is not one a session may replace
    /// (`amenbo_core::frames`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) name: Option<String>,
    /// The records filed from this pane, in the order they were filed, each one once.
    pub(crate) made: Vec<SessionMadeDto>,
}

/// One run of a session's tail, as the pane adopting it is handed it (`crate::pty::pty_attach`).
///
/// **A run is as much of the tail as was written at one size**, and the tail is handed over as the
/// runs it was written in rather than as one stretch of bytes. Where a line ended was decided when
/// it was written, and an emulator told a different width folds it somewhere else — so a pane that
/// read the whole tail at one size would leave every part written before the last change folded in
/// the wrong places (`AMB-T-4514`, `AMB-T-4516`). Read run by run, each at its own size, every part
/// is folded where it was written and the reflow at the end moves all of it together.
///
/// A pane has no other way to find these sizes out. It measures the space it has been given, and
/// that is the size the tail is *going* to be drawn in: while nobody was drawing the session,
/// nothing told the host the pane had changed, so the program inside went on writing to the width
/// it was last told.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PtyReplayDto {
    /// The terminal's width in characters while these bytes were written.
    pub(crate) cols: u16,
    /// The terminal's height in characters while these bytes were written.
    pub(crate) rows: u16,
    /// The bytes, base64-encoded — the way a chunk is, and for the same reason.
    pub(crate) base64: String,
}

/// One chunk of a terminal's output, on its way to the pane drawing it (the payload of the talk
/// window's `pty://output` event).
///
/// The bytes travel base64-encoded because they are not text: an escape sequence is split wherever
/// the read ended, and a multi-byte character with it, and only the emulator that reassembles them
/// may decode. Anything that turned them into a string here would corrupt exactly the chunks that
/// crossed a boundary.
// Clone because Tauri's `emit_to` takes the payload by value and may hand it to more than one
// listener; the chunk is a string this thread just built and nothing else holds.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PtyChunkDto {
    /// The session whose terminal this came out of.
    pub(crate) session: String,
    /// The chunk, base64-encoded.
    pub(crate) base64: String,
}

/// A terminal's end, on its way to the pane that was drawing it (the payload of the `pty://closed`
/// event).
///
/// **`code` is here because some endings are Amenbo's fault and the screen cannot say which.** What
/// a program leaves on the screen is usually the whole of why it stopped, and a pane says no more
/// than that it ended. The exception is a provider that stopped over a file Amenbo redirected: it
/// names the per-pane home it was pointed at, which is thrown away with the pane, so a reader who
/// follows that message edits a file nobody will read again. A provider's own exit status tells the two
/// apart without anything reading its screen — the numbers are distinct per cause and measured, and
/// which of them is worth a word is the pane's (`app/src/talk/terminal.ts`).
///
/// It is `None` where the program was ended rather than ending — a signal, or Amenbo taking the
/// pane away — and where the status could not be collected at all.
// Clone for the same reason `PtyChunkDto` is: `emit_to` takes its payload by value.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct PtyClosedDto {
    /// The session whose terminal ended.
    pub(crate) session: String,
    /// What it exited with, where it exited on its own.
    #[ts(optional)]
    pub(crate) code: Option<i32>,
    /// Whether this pane was opened again on a way back a record had written down, and the way back
    /// led nowhere (`AMB-D-897`).
    ///
    /// The taking back of such a handle is not new — a program that ends within moments of starting
    /// never got as far as a session, so what was written down for it is cleared either way
    /// (`crate::frames::TalkFace::gave_up`). What is new is saying so: a person who pressed to go
    /// back into a conversation is owed the sentence that it is no longer there, where a pane that
    /// merely issued itself a handle has nothing to report.
    pub(crate) no_way_back: bool,
}


/// One name inside a folder, as the file face draws a row of its tree (`crate::folder`).
///
/// It says what the row is and nothing about what is under it: a folder answers for its own
/// children only when it is opened, so a tree that is still folded costs one directory read.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderEntryDto {
    /// The name on its own — one segment, never a path.
    pub(crate) name: String,
    /// Whether opening it lists more names.
    pub(crate) is_dir: bool,
    /// Whether the repository's own ignore rules cover it. The row is drawn either way and drawn
    /// faintly for this, since what git does not record is still something somebody wrote
    /// (`AMB-D-786`) — it is the watch, and the search, that leave these out.
    pub(crate) ignored: bool,
}

/// What a move or a copy got through, and what it stopped on (`crate::folder_write`).
///
/// A carry of several rows is not one act: it is that many, taken in order, and the first failure
/// ends it. So the answer is not a yes or a no but a line through the list — these arrived, this one
/// did not and here is what the machine said, and the rest were never touched. A refusal instead
/// would say the same word for "none of them moved" and "two of the three did", which is the word a
/// reader most needs not to hear (`AMB-D-782`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderCarriedDto {
    /// The names that are now in the folder they were carried into, in the order they got there.
    pub(crate) arrived: Vec<String>,
    /// The one it stopped on. Absent when the whole list arrived.
    pub(crate) stopped: Option<FolderStoppedDto>,
}

/// The row a run over several of them stopped on, and what stopped it (`crate::folder_write`,
/// `crate::trash`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderStoppedDto {
    /// The name the run was on when it stopped.
    pub(crate) name: String,
    /// What stopped it, where what stopped it was Amenbo. Absent where the machine did, and then
    /// `why` is the whole of the answer.
    pub(crate) code: Option<FolderStopDto>,
    /// What the machine said, in the machine's own words. It is not a code with a template behind
    /// it: what a disk that filled up or a permission that was not there has to say is its own, and
    /// a sentence written here would be a guess at which of them it was.
    ///
    /// Amenbo's own refusals fill it too, in English, and a face that knows the `code` draws from
    /// its own words instead. Keeping the sentence here is what leaves a face that does not know a
    /// code something to say rather than nothing.
    pub(crate) why: String,
}

/// Why a run stopped, where it was Amenbo that stopped it (`crate::folder_write`, `crate::trash`).
///
/// **Only Amenbo's own refusals are named.** They are decided before anything is written and they
/// are the same few every time, so a screen can put them in the reader's language — which the
/// machine's own sentences cannot be, and are not asked to be. Each of these was Amenbo's English
/// standing on a Japanese screen until it had a name.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "lowercase")]
pub enum FolderStopDto {
    /// The folder being carried into already holds that name.
    Taken,
    /// A folder was being carried into itself.
    Inside,
    /// The path has no last name, so there is nothing to carry it in under.
    Nameless,
    /// The drive the row is on has no bin, and the shell there would have deleted it instead of
    /// binning it (`crate::trash`). Only one operating system can answer this, and it is the only
    /// one that builds the code raising it — a wire value, not a branch every platform reaches.
    #[allow(dead_code)]
    NoBin,
    /// The row is not in the bin any more, so there is nothing left to bring back.
    Emptied,
}

/// What went to the machine's bin, and what it stopped on (`crate::trash`).
///
/// The same line through the list a carry answers with, for the same reason: the rows go one at a
/// time, and once one of them is in the bin no single word covers the press.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderTrashedDto {
    /// The names that are in the bin now, in the order they went there.
    pub(crate) gone: Vec<String>,
    /// The one it stopped on. Absent when the whole list went.
    pub(crate) stopped: Option<FolderStoppedDto>,
}

/// What came back out of the bin, and what it stopped on (`crate::trash`).
///
/// The names are in the order they were put back, which is the reverse of the order they went in:
/// undoing a press retraces it rather than replaying it, so a folder is back before what was inside
/// it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderRestoredDto {
    /// The names that are where they were again.
    pub(crate) back: Vec<String>,
    /// The one it stopped on. What is still in the bin stays undoable, so pressing undo again
    /// carries on from here.
    pub(crate) stopped: Option<FolderStoppedDto>,
}

/// One path git named inside the folder the file face is showing (`crate::folder_git`).
///
/// The two letters are git's own and are carried across as they came: the first is what the index
/// says about the path, the second what the working tree says, and a space in either is git saying
/// nothing about that half. Turning them into a word here would be deciding what a colour means,
/// which is the face's to decide and not the same question on every road.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitEntryDto {
    /// Where it is, as segments from the bound folder — the spelling a tree row is built from, with
    /// the repository's own front already taken off.
    pub(crate) path: Vec<String>,
    /// What the index says: git's `X`, one character.
    pub(crate) index: String,
    /// What the working tree says: git's `Y`, read the same way.
    pub(crate) worktree: String,
    /// Whether git named a folder as a whole rather than what is inside it, which is what it does
    /// with an untracked one. A folded folder is somewhere a colour still has to appear.
    pub(crate) is_dir: bool,
}

/// Where the branch the folder is on stands against the one it is measured by
/// (`crate::folder_git`).
///
/// It rides on the same `git status` the rows come from: the answer is one line of that call's own
/// output, so asking for it costs nothing over asking for the rows, where a `rev-list --count` to
/// find it would be a second process (`AMB-T-4899` measured 14ms for one).
#[derive(Default, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitBranchDto {
    /// The branch that is checked out — nothing where HEAD is not on one, which is a checkout made
    /// at a commit rather than at a branch.
    pub(crate) name: Option<String>,
    /// The branch it is measured against, spelled the way git spells it (`origin/main`) — nothing
    /// where it is measured against none, and where the one it named is gone.
    pub(crate) upstream: Option<String>,
    /// Commits this branch has that its upstream does not, and the other way round. Both are zero
    /// where there is no upstream to count against.
    pub(crate) ahead: u32,
    pub(crate) behind: u32,
}

/// What git says about one bound folder: where its branch stands, and every path it named
/// (`crate::folder_git`).
#[derive(Default, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderGitDto {
    /// Where the bound folder sits inside its repository, ending in `/` and empty where it is the
    /// repository's own root.
    ///
    /// **It is what turns a row of the tree into the name git knows it by.** The tree is drawn from
    /// the bound folder down and git answers about the repository, so a file history asked for from
    /// a tree row has to put this back on the front (`folder_git_log`).
    pub(crate) prefix: String,
    /// Nothing where the folder is no repository, and where git could not be run at all.
    pub(crate) branch: Option<GitBranchDto>,
    /// What git wrote in refusing to answer about this folder — nothing where it answered.
    ///
    /// **It is what tells a refusal apart from a folder that is no repository.** Both leave
    /// `branch` empty, and the face draws a sentence off that emptiness — so without this one, a
    /// `git status` that came back 128 is drawn as "this folder is not a repository", which is a
    /// thing nobody can act on (`AMB-T-4982`). It is git's own words and is drawn as git wrote
    /// them (`AMB-D-906`, 3-4).
    pub(crate) said: Option<String>,
    pub(crate) rows: Vec<GitEntryDto>,
    /// Whether a merge is under way here — git holding a commit it has been told to bring in, and
    /// waiting to be told the result is settled.
    ///
    /// **It is what turns the commit button into the one that ends the merge.** A commit made while
    /// this is on *is* the merge commit, and the message git has already written for it is the one
    /// it will use — so the box a reader types into is not drawn over it (`crate::folder_git`).
    pub(crate) merging: bool,
}

/// A question git or ssh is waiting on an answer to (`crate::folder_git_askpass`).
///
/// **`asked` is git's own sentence and is drawn as it came** (`AMB-D-913`) — in whatever language
/// git wrote it, and never said again in Amenbo's words. Everything else here is the frame the
/// window puts around it, which is the part that is translated.
// `Clone` is Tauri's: an event is handed to every window, so the payload is cloned per window.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitAskDto {
    /// Which question this is, so the answer reaches the call waiting on it. It names one question
    /// in this run of the app and nothing outside it.
    #[ts(type = "number")]
    pub(crate) id: u64,
    /// What is waiting, as a person would have typed it — `git push`. The question itself never says
    /// this, and a password box that does not say what asked for it is one nobody can place.
    pub(crate) doing: String,
    /// The question, word for word.
    pub(crate) asked: String,
    /// Whether what is typed is hidden while it is typed. False for git's first question, which asks
    /// who the credential is for.
    pub(crate) secret: bool,
    /// Whether "keep it" can be offered — whether this question names a credential complete enough
    /// for `git credential approve` to be handed one.
    pub(crate) savable: bool,
}

/// One commit, as a history list draws a row of it (`crate::folder_git`).
///
/// **The parents come across and the lines do not.** `--graph` costs git a commit-graph it does not
/// always have (20ms against 38ms without one, `AMB-T-4899`), and what it draws is characters the
/// face would have to read back anyway — so the face is handed what the shape is made of and draws
/// it itself.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDto {
    /// The whole of it, which is what everything else here is asked by.
    pub(crate) sha: String,
    /// The same commit as git abbreviates it, which is how long this repository needs it to be.
    pub(crate) short: String,
    /// What it was made on top of — two or more is a merge, and none is the first commit there was.
    pub(crate) parents: Vec<String>,
    /// Who wrote it, as the name on the commit.
    pub(crate) author: String,
    /// When it was written, ISO 8601 with the offset it was written at — the moment kept as it was
    /// read, since what a reader wants to see it in is the face's question.
    pub(crate) at: String,
    /// The first line of the message, which is the whole of what a row has room for.
    pub(crate) subject: String,
}

/// One stash, as the list a reader restores from draws a row of it (`crate::folder_git`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitStashDto {
    /// What git knows it by — `stash@{0}`. It is where the stash sits in the list rather than a name
    /// of its own: making another one moves every one of them down, which is why a row is restored
    /// by the name the list was just read with and not by one kept from an earlier read.
    pub(crate) name: String,
    /// The line git wrote on it — the branch it was made on and the message, together
    /// (`On main: what I was in the middle of`). It is git's own sentence and is carried across as
    /// it came, the way every other word from git here is.
    pub(crate) message: String,
    /// When it was made, ISO 8601 with the offset it was made at — the moment kept as it was read,
    /// the way a commit's is.
    pub(crate) at: String,
}

/// One path a commit touched, as the layer under a commit draws a row of it (`crate::folder_git`).
///
/// The path is the one git knows, from the repository's root: a commit is the repository's and
/// reaches files the bound folder does not hold.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct GitFileDto {
    /// Where it is after the commit.
    pub(crate) path: String,
    /// Where it was before, where the commit moved it — and nothing where it did not.
    pub(crate) from: Option<String>,
    /// Lines added and lines taken away. Both are nothing for a file git counts no lines in, which
    /// is what it says of one it reads as bytes rather than as text.
    pub(crate) added: Option<u32>,
    pub(crate) removed: Option<u32>,
}

/// One application a file could be opened with, as the file face draws a row of the chooser it has
/// to draw itself (`crate::open_with`).
///
/// It exists only where the operating system has no chooser of its own — macOS. The path is what
/// names the application when one is picked, and it is checked against this same list on the way
/// back: what the face was offered is the whole of what it may ask for.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderAppDto {
    /// What the machine calls it — the localised name, spelled the way a file manager spells it.
    pub(crate) name: String,
    /// The application bundle itself, which is what opening with it names.
    pub(crate) path: String,
    /// Whether this is the one the file would have opened with anyway, which is why it is first.
    pub(crate) usual: bool,
}

/// The word that one watched folder moved, and the two things about the watch itself that the face
/// cannot see for itself (`crate::folder_watch`).
///
/// **It carries nothing about what moved.** The face goes and asks — the tree for the names, git
/// for the colour beside them (`AMB-D-785`) — and what arrives here is the moment to ask, not the
/// answer. A list carried along would be a second copy of the truth to keep in step with the disk's.
///
/// `capped`, `unwatched` and `gone` are what is left, and none can be worked out from asking. Where
/// every folder needs a watch of its own the kernel's limit is per user, so some may be refused
/// while the rest work; drawn as a whole watch, that reads as "nothing has changed" in the half
/// nobody is watching. And a folder that was removed answers the same as one nobody has written in,
/// which is the one of the two worth telling a reader about.
///
/// **The two unwatched halves are separate answers, not one flag with two causes** (`AMB-D-778`).
/// A folder too big to walk to the end of and a machine whose watches have run out are different
/// things to have happened, and what a reader can do about them is different too — folded into one
/// sentence, neither of them can be acted on.
// Clone because the answer to the first call is also what the thread starts out holding.
#[derive(Clone, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderChangesDto {
    /// Which folder this is about, spelled the way the caller asked for it.
    ///
    /// A project can be bound to several folders and each is watched on its own, so an answer that
    /// did not name one would leave a face with several of them unable to say which of its
    /// sections had moved. It is the caller's own spelling rather than the canonical one because
    /// the caller is what has to match it against a folder it is already drawing.
    pub(crate) root: String,
    /// Whether the walk stopped at its cap before it reached the end of the folder
    /// ([`crate::folder_walk::Scan::capped`]). What was never walked is not watched either, and it is
    /// the size of the folder that decided which part that is.
    pub(crate) capped: bool,
    /// Whether the kernel refused a watch this folder needs — its per-user limit, which the
    /// reader's editor is drawing on at the same time.
    ///
    /// Which folders went unwatched is deliberately not carried: they are whichever ones the walk
    /// happened to reach last, so a reader told the names would be told nothing about their own
    /// project (`AMB-T-3753`).
    pub(crate) unwatched: bool,
    /// Whether the folder itself is no longer there. It can come back: a folder made again where
    /// this one was is watched again, and this goes back to false.
    pub(crate) gone: bool,
}

/// How a file's lines end — the wire form of [`crate::encoding::LineEnding`].
///
/// `mixed` is a value of its own rather than the commoner of the two rounded up, because an editor
/// hands back one kind of newline for both and nothing could tell them apart again: a file written
/// back in the commoner kind comes out changed on every line that was the other kind. What to do
/// about one is the reader's to say (`AMB-D-773`).
///
/// It is the one folder answer that travels **both** ways: a file is written back in the newline it
/// was read in, and this side remembers nothing between the two calls, so what the read handed the
/// panel is what the save takes back (`crate::folder_save`).
#[derive(Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "snake_case")]
pub enum FolderLineEndingDto {
    /// Every newline is `\n` — or there is none at all, which writes back the same either way.
    Lf,
    /// Every newline is `\r\n`.
    Crlf,
    /// Both, in the same file.
    Mixed,
}

/// What a file has to show for itself, as far as a panel can show it (`crate::folder`).
///
/// At most one of `text`, `image`, `pdf` and `oversize` is filled, and all four are empty for a
/// file that is none of them — what a reader is then told is that it cannot be read here, which is
/// the honest answer for a binary. Text is cut at a cap, because a panel is not a pager and a very
/// long file would be paid for in full to draw a screen of it.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderFileDto {
    /// The text, where the head of the file holds no NUL byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) text: Option<String>,
    /// True when `text` stops short of the file's end.
    pub(crate) truncated: bool,
    /// The picture, where the bytes say they are one and there are few enough of them to draw.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) image: Option<FolderImageDto>,
    /// The PDF, where the bytes say they are one and there are few enough of them to draw.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) pdf: Option<FolderPdfDto>,
    /// The file that was refused, where it is a picture or a PDF and there is too much of it to
    /// carry.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) oversize: Option<FolderOversizeDto>,
    /// What the bytes were read as (`UTF-8`, `Shift_JIS`, …), for a file that is text. It travels
    /// because a file is written back in what it was read in, and because a guess that went wrong is
    /// only visible to the reader — who cannot be asked about an encoding nobody named to them
    /// (`AMB-D-773`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) encoding: Option<String>,
    /// Whether the file began with a byte order mark. Encoding text does not put one back, so
    /// nothing but this remembers that 178 files in a real folder have one.
    pub(crate) bom: bool,
    /// How its lines end.
    pub(crate) line_ending: FolderLineEndingDto,
    /// Whether writing this text back would produce the bytes that were read. A file that is not
    /// clean — cut at the cap, not wholly decodable, or in an encoding nothing here writes — is one
    /// to read and not to save.
    pub(crate) clean: bool,
    /// The short mark of the bytes this was read from, for a file the panel draws
    /// (`crate::folder_bytes::digest`).
    ///
    /// **It is what the panel knows the file by while it has it open** (`AMB-D-784`). The folder
    /// says it moved and the panel reads again: a mark that came back the same is this file
    /// standing still, and one that came back different is somebody having written to it. The same
    /// mark travels back into the save, which refuses to write over a file that moved since — this
    /// side remembers nothing between the two calls, so what remembers is the panel.
    ///
    /// **A picture is marked too, over the whole of it** (`AMB-D-797`), and so is a PDF. Their bytes
    /// are not carried here, so the mark is also what makes the redraw happen: it rides on the
    /// door's URL, and an `<img>` whose address never changes is never fetched again however the
    /// file moved.
    ///
    /// Absent where there is nothing drawn to mark, or where marking it would mean reading a file
    /// with no cap on it: a file too large to draw, and a binary, both come back without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) digest: Option<String>,
}

/// A file the panel would not carry — a picture (`AMB-D-783`) or a PDF (`AMB-D-907`) — and what it
/// was measured against.
///
/// **The numbers travel because silence reads as a broken file.** A reader shown nothing where a
/// picture was concludes the file is damaged; one shown how large it is concludes it is large, and
/// goes on to open it in something built for that.
///
/// The pixels belong to a picture alone, and they are there because two caps are being kept and
/// they guard different things: the bytes stand for what the host would hold, the pixels for what
/// the webview would decode. They are absent where the front of the file did not say — a picture
/// whose size could not be read is let through on the bytes alone — and absent for a PDF, which is
/// refused on its bytes and nothing else. So a refusal with no size in it is always a refusal about
/// bytes.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderOversizeDto {
    /// The whole file, in bytes.
    #[ts(type = "number")]
    pub(crate) bytes: u64,
    /// How wide the picture says it is, where the front of the file said.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) width: Option<u32>,
    /// How tall it says it is, on the same terms as `width` — the two are always both there or both
    /// absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) height: Option<u32>,
}

/// A batch of what a folder-wide search has found so far (`crate::folder_search`).
///
/// **The answer arrives in pieces because it is found in pieces.** The first one percent of the
/// hits is ready in 5-9 ms and the last of them a second later (`AMB-T-4917`), so a face handed the
/// whole answer at the end would stand still through a search that was all but done at once.
///
/// `tag` is the face's own count of which search this is, handed to the command and given back on
/// every event: a batch from a search the reader has already typed past is dropped rather than
/// drawn.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchFoundDto {
    /// Which folder this is about, spelled the way the caller asked for it.
    pub(crate) root: String,
    /// Which search it belongs to.
    #[ts(type = "number")]
    pub(crate) tag: u64,
    /// The files in this batch. A file appears in one batch only, with all of its lines.
    pub(crate) files: Vec<FolderSearchFileDto>,
}

/// One file a search found something in.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchFileDto {
    /// The path under the searched folder, one name per segment - the same spelling the reading
    /// doors take (`crate::folder_bytes::folder_read`).
    pub(crate) path: Vec<String>,
    /// The mark of the bytes the search read (`crate::folder_bytes::digest`). A replacement hands
    /// it back, and a file that no longer answers to it is left alone rather than written at the
    /// places a search of the file as it was found them (`AMB-D-911`).
    pub(crate) digest: String,
    /// The matching lines, in the order they stand in the file.
    pub(crate) lines: Vec<FolderSearchLineDto>,
    /// Whether this file holds more than is carried here - more matching lines than one file's
    /// share, or more matches on one line than are marked. A minified bundle is one file and one
    /// line, and it can hold thousands of either.
    pub(crate) more: bool,
}

/// One matching line, and where on it the matches are.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchLineDto {
    /// Which line of the file, counted from one.
    pub(crate) line: u32,
    /// Where `text` starts in the line, in UTF-16 code units. Zero unless the line was too long to
    /// carry whole.
    pub(crate) from: u32,
    /// The line itself, or - where it was too long - a window of it holding the first match.
    pub(crate) text: String,
    /// Whether `text` is a window rather than the whole line.
    pub(crate) cut: bool,
    /// Every match on the line, counted from the start of the **line** and not of `text`.
    pub(crate) spans: Vec<FolderSearchSpanDto>,
}

/// Where one match sits on its line.
///
/// **Counted in UTF-16 code units**, which is what a webview counts a string in: the face slices
/// the line it is handed with these numbers, and a count in bytes or in characters would be wrong
/// by however much of the line is Japanese or an emoji respectively.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchSpanDto {
    /// Where the match starts.
    pub(crate) at: u32,
    /// How long it is.
    pub(crate) length: u32,
}

/// That a search is over, and how it ended (`crate::folder_search`).
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchDoneDto {
    /// Which folder this is about, spelled the way the caller asked for it.
    pub(crate) root: String,
    /// Which search it belongs to.
    #[ts(type = "number")]
    pub(crate) tag: u64,
    /// How many files were read and looked through.
    pub(crate) files: u32,
    /// How many matching lines were sent.
    pub(crate) hits: u32,
    /// Whether the search stopped at the ceiling on the answer rather than at the end of the
    /// folder. What is drawn is then a part of what is there, and a face that did not say so would
    /// be telling the reader there is no more.
    pub(crate) capped: bool,
    /// Whether it was called off - by the reader leaving, or by their next search taking over.
    pub(crate) stopped: bool,
}

/// One file a replacement is to be written into, named the way the search named it
/// (`crate::folder_replace`).
#[derive(Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderReplaceFileDto {
    /// The path under the searched folder, one name per segment.
    pub(crate) path: Vec<String>,
    /// The mark the search read this file by ([`FolderSearchFileDto::digest`]). A file that does not
    /// answer to it any more is left alone (`AMB-D-911`).
    pub(crate) seen: String,
    /// Which of the file's hits to write over. A file named with none is a file this run has
    /// nothing to do to, and it is dropped before anything is checked.
    pub(crate) at: Vec<FolderReplaceAtDto>,
}

/// Where one replacement goes, in the numbers the search gave for it.
#[derive(Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderReplaceAtDto {
    /// Which line of the file, counted from one.
    pub(crate) line: u32,
    /// Where on the line it starts, in UTF-16 code units ([`FolderSearchSpanDto`]).
    pub(crate) at: u32,
    /// How long it is, in the same units.
    pub(crate) length: u32,
}

/// What a replacement run came to (`crate::folder_replace`).
///
/// **Three lists rather than one answer**, because a run over many files has three outcomes and a
/// reader needs all of them: what was written, what was left alone and why, and — where the
/// filesystem stopped it part way — which file it stopped on. What was written before that stays
/// written; there is no undo of Amenbo's own (`AMB-D-911`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderReplacedDto {
    /// The files written, in the order they were.
    pub(crate) done: Vec<FolderReplacedFileDto>,
    /// The files left alone, each with why.
    pub(crate) skipped: Vec<FolderSkippedFileDto>,
    /// Where the run stopped, where it did not reach the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) stopped: Option<FolderStoppedFileDto>,
}

/// One file a replacement was written into.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderReplacedFileDto {
    /// The path under the searched folder.
    pub(crate) path: Vec<String>,
    /// How many places were written over.
    pub(crate) hits: u32,
    /// The mark of what was written, which is what a panel holding this file goes on knowing it by.
    pub(crate) digest: String,
}

/// One file a replacement was not written into, and why.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderSkippedFileDto {
    /// The path under the searched folder.
    pub(crate) path: Vec<String>,
    /// Which of the reasons it was.
    pub(crate) why: FolderSkippedDto,
}

/// Why one file of a replacement was left alone.
///
/// Every one of these is about that file alone, which is what separates them from the refusal that
/// stops a whole run before it starts: a file nothing may write to is the run's business, because a
/// run half applied over a folder is the thing this shape has to avoid (`AMB-D-911`).
#[derive(Clone, Copy, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub enum FolderSkippedDto {
    /// It moved between the search and the replacement, so the places found in it name something
    /// else now.
    Changed,
    /// It is no longer there, or no longer a file.
    Unreadable,
    /// Its bytes are not text — a picture put where a text file was.
    NotText,
    /// Its bytes and its text are not the same thing said twice, so writing the text back would
    /// change what was not replaced: a file cut at the read cap, or one in an encoding nothing here
    /// promises to write (`AMB-D-773`).
    NotClean,
    /// A place named does not land on this file, although its mark says it has not moved — a line
    /// past its end, a column inside a character, or two places over each other.
    Unplaced,
    /// The pattern the replacement was asked with no longer calls any of this file's places a match,
    /// so there are no groups to read out for them. It is the seam being checked rather than the
    /// file: the mark says the bytes have not moved, so this is a caller that looked with one
    /// pattern and wrote with another (`crate::folder_replace`).
    Unmatched,
    /// The replacement holds a character this file's encoding cannot write — a tick typed into a
    /// Shift_JIS file (`AMB-D-773`).
    Unwritable,
}

/// The file a replacement run stopped on, and what the machine said.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderStoppedFileDto {
    /// The path under the searched folder.
    pub(crate) path: Vec<String>,
    /// What the filesystem said, in its own words — a disk that filled up, a folder taken away. A
    /// sentence written here instead would be a guess at which it was.
    pub(crate) reason: String,
}

/// The rows a name filter found under one bound folder (`crate::folder::folder_names`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderNamesDto {
    /// What was found, in the order the tree reads them.
    pub(crate) rows: Vec<FolderNameDto>,
    /// Whether the walk stopped at a cap rather than at the end of the folder — either too many
    /// matches to draw, or too many names to look at. The face says so: a list that stopped and did
    /// not say would be telling the reader there is no more.
    pub(crate) capped: bool,
}

/// One name a filter found, wherever in the folder it stands.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderNameDto {
    /// Its path under the bound folder, one name per segment.
    pub(crate) path: Vec<String>,
    /// Whether it is a folder.
    pub(crate) is_dir: bool,
    /// Whether the repository ignores it — drawn all the same, and drawn as ignored
    /// (`AMB-D-786`).
    pub(crate) ignored: bool,
}

/// What a drop asked for, as the keys held at the moment it landed say it (`crate::dropped`).
///
/// It crosses on its own, out of a command of its own, because **no operating system puts the
/// modifier keys on the drag event** (`AMB-T-3740`). The keyboard is read where it can be read — the
/// host, at the instant of the drop — and the answer is this and nothing else.
///
/// `default` is neither key: what a plain drop means belongs to the face receiving it, not here. It
/// travels back the other way too — the face hands it to [`crate::folder_write::folder_import`] as
/// the whole of what the reader asked of the drop.
#[derive(Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "lowercase")]
pub enum DropEffectDto {
    /// Copy: Option on macOS, Ctrl on Windows and Linux.
    Copy,
    /// Move: Command on macOS, Shift on Windows and Linux.
    Move,
    /// Neither was held.
    Default,
}

/// A picture out of a folder, named rather than carried: the webview asks [`crate::fileproto`] for
/// the bytes at the path it already has in hand (`AMB-D-783`).
///
/// **The bytes used to come over this seam base64-encoded**, which cost a third again in size, put
/// the whole picture in one message, and held every byte of it in both processes before a single
/// pixel was drawn. The door that hands out a file by its path is fenced by the project's folders,
/// the same fence this answer was resolved through, so there is nothing left for the seam to carry.
/// A reader is meant to see the picture arrive top to bottom rather than all at once.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderImageDto {
    /// The type the bytes themselves say they are — read off the first of them, never off the name.
    ///
    /// It travels because the door is told what to serve as: the sniff happened here, and asking the
    /// webview to name the type of a file it has not read would be asking it to guess from the name.
    pub(crate) mime: String,
}

/// A PDF out of a folder, named rather than carried — the seam a picture crosses, on the same terms
/// and for the same reasons ([`FolderImageDto`], `AMB-D-907`).
///
/// **It is the one form judged before the text judgement.** A PDF written without compression holds
/// no NUL in its head, so the NUL test took it and the panel drew its insides as a document to read
/// and to write back over ([`crate::folder_bytes`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct FolderPdfDto {
    /// The type the bytes themselves say they are — `application/pdf`, read off the first of them.
    ///
    /// It travels rather than being written on the panel's side for the reason a picture's does: the
    /// door that hands out the bytes is told what to serve as, and the one place that has read them
    /// is this one.
    pub(crate) mime: String,
}

/// How much of a page one pane takes ([`amenbo_core::frames::PaneSize`]).
///
/// It crosses because it is the person's answer rather than a measurement: what a pane is drawn at is
/// chosen on the face and kept in the store, and the two windows hand it between themselves along
/// with the pane it is about.
#[derive(Clone, Copy, Default, Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "kebab-case")]
pub enum PaneSizeDto {
    /// The whole page.
    #[default]
    Whole,
    /// Half of it, side by side.
    Half,
    /// Half of it, one above the other.
    HalfDown,
    /// A quarter of it.
    Quarter,
    /// A sixth of it.
    Sixth,
    /// An eighth of it.
    Eighth,
}

impl From<amenbo_core::frames::PaneSize> for PaneSizeDto {
    fn from(size: amenbo_core::frames::PaneSize) -> Self {
        use amenbo_core::frames::PaneSize as Size;
        match size {
            Size::Whole => Self::Whole,
            Size::Half => Self::Half,
            Size::HalfDown => Self::HalfDown,
            Size::Quarter => Self::Quarter,
            Size::Sixth => Self::Sixth,
            Size::Eighth => Self::Eighth,
        }
    }
}

impl From<PaneSizeDto> for amenbo_core::frames::PaneSize {
    fn from(size: PaneSizeDto) -> Self {
        match size {
            PaneSizeDto::Whole => Self::Whole,
            PaneSizeDto::Half => Self::Half,
            PaneSizeDto::HalfDown => Self::HalfDown,
            PaneSizeDto::Quarter => Self::Quarter,
            PaneSizeDto::Sixth => Self::Sixth,
            PaneSizeDto::Eighth => Self::Eighth,
        }
    }
}

/// The talk window's arrangement, as the window drawing the face has it (`crate::frames`).
///
/// The shape only: the frames in the order they were opened, how much of a page each takes, and the
/// folder each was working in. **What was running is not here** — a session is a process, and a pane
/// drawn as though one were still in it would be the window saying something untrue (`AMB-T-3607`).
///
/// **Where a pane sits is not here either** (`AMB-D-939`). The window lays the panes down in order
/// and the pages fall out of that, so a place carried across would be a second answer to a question
/// the order already settles.
///
/// It is what the two windows hand the face between themselves with. What of it outlives the run is
/// the store's word (`amenbo_core::frames::SavedLayout`): the project, and a row a pane — so an
/// arrangement read at the start of a run comes with the places the reader left and nothing running
/// in any of them (`AMB-D-869`).
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TalkLayoutDto {
    /// The project whose panes the face was showing. It is what the window the terminal is split out
    /// into opens as, where the arrangement came with no panes to name one — which is every window
    /// that comes up after a run (`app/src/shell/WorkspaceFace.tsx`); absent where nothing has told
    /// the face of a project yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) project: Option<u32>,
    /// The frames, in slot order.
    pub(crate) frames: Vec<TalkFrameDto>,
    /// The pane being worked in when the arrangement was last written — the one the window split out
    /// of the board comes up on (`AMB-D-753`). Absent where nobody has worked in a pane in this run.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) split_out: Option<String>,
}

/// One frame of the arrangement: where it sits, and what it is working on.
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct TalkFrameDto {
    /// The id its name is held against (`FrameNameDto`).
    pub(crate) id: String,
    /// The project this pane is one of. Absent in an arrangement written before panes belonged to a
    /// project, which the window answers for (`app/src/talk/layout.ts`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) project: Option<u32>,
    /// How much of a page it takes ([`PaneSizeDto`]). It goes on to the store, because how much room
    /// a piece of work wants outlives the run (`amenbo_core::frames::SavedPane::size`).
    #[serde(default)]
    pub(crate) size: PaneSizeDto,
    /// The folder its terminal was working in, where it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) folder: Option<String>,
    /// The id the agent in it was started as, and absent for a plain prompt. It is read off the
    /// session rather than off what the pane asked for (`app/src/talk/layout.ts`), so a pane that
    /// took up a terminal somebody else started carries what is actually in it.
    ///
    /// It goes on to the store, because coming back to a pane means coming back to what was running
    /// in it (`amenbo_core::frames::SavedPane::agent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) agent: Option<String>,
    /// What has been written in the box under this pane and not sent yet (`AMB-D-864`). Absent where
    /// nothing is.
    ///
    /// **It rides the arrangement because the arrangement is how the two windows hand the face over**
    /// (`crate::frames`), and it stops there: a half-written sentence is the window's, so it is held
    /// for as long as the process is up and is never written down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) written: Option<String>,
    /// Whether this place came back with a way into what was running in it (`AMB-D-869`).
    ///
    /// **It travels one way only.** The host answers it as the arrangement comes back, and the
    /// window reads it to know which places to open without being pressed (`AMB-T-4641`); an
    /// arrangement sent the other way says nothing about it, because the handle it stands for is
    /// never a window's to hold (`crate::frames::TalkFace`).
    ///
    /// A place with no way back — a plain shell, a line the reader registered (`AMB-D-794`) — comes
    /// back false and is drawn as the place it is, with the way in on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) resumes: bool,
    /// Whether the box under this pane is open (`AMB-D-890`). Absent in an arrangement written before
    /// it was carried, which the window answers for.
    ///
    /// **It rides the arrangement for the reason the draft does** — that is how the two windows hand
    /// the face over — **and it goes on to the store as well**, which the draft does not: a
    /// half-written sentence is the moment's, and which panes a reader writes in outlives the run
    /// (`amenbo_core::frames::SavedPane::compose_open`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) compose_open: Option<bool>,
    /// The automation run this pane is drawing (`AMB-T-5251`), and absent for an ordinary pane.
    ///
    /// **It rides the arrangement for the draft's reason and stops where the draft stops.** The two
    /// windows hand the face over through this shape, so a run's pane has to cross with the rest —
    /// and nothing of it is written down, because a run does not outlive the app: one under way when
    /// the app ended is stopped when it comes back up (`AMB-T-5247`), so a place kept for it would
    /// come back holding a run that is over.
    ///
    /// On a launch's pane it is the seat in front — the run whose terminal the pane is drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) run: Option<i64>,
    /// The launch this pane is drawing (`AMB-D-1123`), and absent for any other pane. One launch is
    /// one pane, whose seats are swapped in front in it.
    ///
    /// **It crosses with the run and stops where the run stops.** The store keeps the place by its id,
    /// and the window reads the launch back off it (`app/src/talk/layout.ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) launch: Option<i64>,
}

/// **The store's identity, in the parts a reader has to tell apart** (`AMB-D-856`). It was one string
/// once, and one string can only answer "did anything move"; the screen's question is narrower — *what*
/// moved decides whether every query is re-read or one scope is.
///
/// - `file` is which file sits at the store's path (device and inode; on Windows the volume serial and
///   file index). A checkpoint rewrites the file in place and leaves it alone. It moves when the file is
///   **swapped out from under the app** — `fold`, `stage_and_swap`, a `backup` restore — and nothing the
///   feed holds survives that, so a reader that sees this move re-reads everything. A migration is not
///   one: it runs in place and puts the records it rewrote on the feed (`AMB-D-1166`).
/// - `config` is `config.json`'s mtime and size. That file is not in the database at all, so no row in
///   the feed will ever speak for it: a language, a theme or a default view set from the CLI moves this and
///   nothing else. A reader that sees it move re-reads everything too.
/// - `version` is `PRAGMA data_version` — the value SQLite guarantees answers "has another connection
///   committed?". It moves on every commit, ours included, and says nothing about **what** was committed;
///   that is the change feed's word.
///
/// All three are strings so the front end can compare them without knowing what is inside: a `u64` inode
/// or a `u128` mtime does not survive a JSON number, and nothing here is ever done arithmetic on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct StoreSignatureDto {
    /// Which file the main store file is — `"<device>:<inode>"` (`"<volume serial>:<file index>"` on
    /// Windows).
    pub(crate) file: String,
    /// `config.json`'s mtime and size — `"<mtime nanos>:<size>"`. Its contents are what this leg is
    /// for, and a hand edit made in place moves them without moving the file's identity.
    pub(crate) config: String,
    /// `PRAGMA data_version`, as text.
    pub(crate) version: String,
}

/// **One connection this device can send a notification through, under a name** (`AMB-D-885`) — a row on
/// the shelf, and what the form that opens over it starts filled in with.
///
/// **The credential is never here.** A Slack target's webhook URL and a mail target's SMTP password are
/// `secret` rows — the table no road out of the store walks — and reading one back into a webview would
/// put a copy of it in the place that decision keeps it out of. `secretSet` says whether one is held,
/// which is all the form needs to mask the box and all the shelf needs to say the row can send.
///
/// It is also why the shelf's line under a Slack target's name is not its URL: two Slack targets are told
/// apart by the name they were given (`amenbo_core::model::NotifyTarget::name`), and a mail target has a
/// server and an account that are not secret to show instead.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct NotifyTargetDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// What carries the message — and which of the fields below mean anything.
    #[ts(type = "\"slack\" | \"mail\"")]
    pub(crate) kind: &'static str,
    /// The name the person gave it, which is its whole identity on a project's screen.
    pub(crate) name: String,
    /// Does a newly created project start out pointing at this one? At most one row carries it.
    pub(crate) is_default: bool,
    /// The relay a mail target hands the message to. Absent on a Slack target, and on a mail one
    /// nobody has filled in yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) smtp_host: Option<String>,
    /// The port that relay listens on. Mail-mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) smtp_port: Option<i64>,
    /// The account to authenticate as. Mail-mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) smtp_user: Option<String>,
    /// The address the message is sent from. Mail-mode; absent falls back to the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) mail_from: Option<String>,
    /// Whether this target holds its credential — a Slack webhook URL, a mail password. The value
    /// itself never leaves core.
    pub(crate) secret_set: bool,
    /// How many projects have selected this target. It is read for the delete, which says what the
    /// press costs before it is made; afterwards there is nobody left to ask.
    #[ts(type = "number")]
    pub(crate) projects_using: usize,
}

/// **What a connection check found** (`AMB-D-885`) — and how much of it was actually asked.
///
/// A check either reads the settings or speaks to the server, and which of the two happened decides what
/// a screen may claim afterwards. A mail target is connected to and authenticated as, so "it works" is
/// honest; a Slack webhook has no door but posting, so all that was read is the URL's shape — and a
/// webhook revoked yesterday still has it. One `bool` rather than two commands, because the caller does
/// not choose: the target's kind does.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct NotifyCheckedDto {
    /// Was a server spoken to? False means the settings were read and nothing more.
    pub(crate) reached: bool,
}

/// **What one project does with the device's shelf** (`AMB-D-885`): whether it notifies at all, which
/// targets carry it, what it reports, and where its mail is addressed.
///
/// The four are read together because the screen draws them together, and because three of them are sets
/// rather than columns — which is what lets one project reach a Slack channel and an inbox at once.
///
/// **`enabled` is not "is a target selected".** They are deliberately apart: a fortnight away costs one
/// switch, and the selection is still standing on the way back.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ProjectNotifyDto {
    /// Does this project notify? Off keeps the targets and the events where they are.
    pub(crate) enabled: bool,
    /// Where a mail target's message is addressed — several addresses on one line, separated by commas,
    /// as the person typed them. Empty falls back to the target's own account.
    pub(crate) mail_to: String,
    /// The targets this project's notifications are carried by, as ids into the device's shelf.
    #[ts(type = "number[]")]
    pub(crate) target_ids: Vec<i64>,
    /// Which of the events below this project reports. A subset of `reportable`, and empty is an answer:
    /// a project that reports nothing stays on and reports nothing.
    pub(crate) events: Vec<String>,
    /// **The events a project may report**, in the catalog's own order — core's list rather than the
    /// screen's, so a name added there reaches the form without the form being told.
    ///
    /// `store.changed` is not among them: it says only that *something* moved, which is a signal for a
    /// mirror to re-read on and nothing a person can be told (`AMB-D-582`).
    pub(crate) reportable: Vec<String>,
}

// ───────────────────────── the Viewer (`AMB-D-884`) ─────────────────────────

/// **What a screen can say about the Viewer without asking the network** (`AMB-D-884`).
///
/// Everything here is read out of this device's own store, so it is what the settings screen draws on
/// first paint. Whether a phone may read is not here — only the server can answer that, and asking it
/// takes a round trip ([`ViewerPairingDto`]).
///
/// **None of the three secrets setup left behind is here**, and none of them is anywhere else on this
/// wire either: the address, the write token and the encryption key stay in the table no road out of the
/// store walks. `setUp` is the whole of what a screen needs from them.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerStateDto {
    /// Has a server been stood up on this device? Half a route is not a route — the address, the token
    /// and the key are read together, and absence of any of them is absence of the server.
    pub(crate) set_up: bool,
    /// Does this device carry to the Viewer at all? A device that has never touched the switch answers
    /// yes: standing a server up is the act of asking for this.
    pub(crate) carrying: bool,
    /// How many records have been read out and have not landed yet.
    #[ts(type = "number")]
    pub(crate) waiting: i64,
    /// When this device last placed anything. **An empty queue cannot answer this**: it is both "the
    /// phone is up to date" and "nothing has gone out since Tuesday". Absent where nothing ever landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) last_placed_at: Option<String>,
    /// Which build of the Worker the server last answered a write as being. **Zero is "nothing has been
    /// written yet"**, not "an old Worker" — the number travels on the answer to a write and nowhere
    /// else, so a device that has never sent has never been told one.
    #[ts(type = "number")]
    pub(crate) server_build: i64,
    /// The build this Amenbo carries. Pressing setup is what moves the one above onto it, and pressing it
    /// is the reader's to do — so the two are handed over side by side rather than compared here.
    #[ts(type = "number")]
    pub(crate) worker_build: i64,
    /// Cloudflare's token screen, with the permissions setup needs already ticked. It is the same link on
    /// every device and needs no server, so it is here for the screen that has none yet.
    pub(crate) token_link: String,
}

/// Where the phone's half of this is got — one row per kind of phone, in the order they are drawn.
///
/// **`phone` is a brand and is never translated**: it is the word a reader matches against the thing in
/// their hand.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerAppDto {
    pub(crate) phone: &'static str,
    pub(crate) link: &'static str,
}

/// **Whether a phone may read, as the server answers it** (`AMB-D-884`).
///
/// There is one read code and the server never learns which phone offered it, so this says whether any
/// phone may read — never how many do, and never which.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerPairingDto {
    /// Is the server holding a read code?
    pub(crate) paired: bool,
    /// When that code was issued, in the server's own words (RFC 3339). Absent when none is held.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) issued_at: Option<String>,
}

/// **A freshly drawn read code, for the screen to put in front of a camera** (`AMB-D-884`).
///
/// `carried` is the whole of what the phone reads, and **it carries the encryption key** — which is why
/// this is the one shape on this wire that holds one. It goes to the webview because that is what draws
/// the code; it belongs on a screen and nowhere a pipe or a log can take it.
///
/// Issuing replaces whatever code the server was holding, so whatever phone held the one before has
/// stopped reading.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerCodeDto {
    pub(crate) carried: String,
    /// When the server wrote the code down, in its own words (RFC 3339).
    pub(crate) issued_at: String,
}

/// **What one run of setup stood up** (`AMB-D-884`).
///
/// The account and the database are named because they are what the reader now owns in their own
/// Cloudflare account. The address is here for the same reason the CLI prints it — it is where their own
/// Worker answers, and it is not a secret — while the token and the key it was built with are not.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerStoodDto {
    /// Where the Worker answers.
    pub(crate) url: String,
    /// The account it was built in.
    pub(crate) account: String,
    /// The database it reads and writes.
    pub(crate) database: String,
    /// **Whether the keys already here were kept, or drawn afresh.** A key drawn now opens nothing already
    /// on the server, so every phone has to be paired again — which is the sentence a screen owes the
    /// reader after this press.
    #[ts(type = "\"kept\" | \"generated\"")]
    pub(crate) keys: &'static str,
}

/// **What one turn of carrying did** (`AMB-D-884`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerSentDto {
    /// How many records reached the server.
    #[ts(type = "number")]
    pub(crate) placed: usize,
    /// How many are still waiting behind them.
    #[ts(type = "number")]
    pub(crate) waiting: i64,
    /// Why the turn did nothing, where it did nothing on purpose. **Neither reason is a failure** and the
    /// queue is where it was under both: another run holds the turn, or this device is not carrying.
    /// Absent is a turn that ran — which may still have placed nothing, there having been nothing to place.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "\"another_turn\" | \"switched_off\"")]
    pub(crate) held_back: Option<&'static str>,
}

/// What the two ends differ by: the records this machine holds that the server is not holding, and the
/// keys the server is holding that this machine no longer has.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerDriftDto {
    #[ts(type = "number")]
    pub(crate) to_place: usize,
    #[ts(type = "number")]
    pub(crate) to_drop: usize,
}

/// **What one press of "put right what has drifted" did** (`AMB-T-4763`).
///
/// `outcome` is the whole branch, and the two fields below it are filled in as it names them:
///
/// | `outcome` | `drift` | `sent` | what happened |
/// |---|---|---|---|
/// | `not_set_up` | — | — | no server on this device. Not a failure — nothing to drift from |
/// | `level` | — | — | the server holds what this machine holds |
/// | `counted` | yes | — | the difference was counted and written down. **The next press places it** |
/// | `placed` | yes | yes | the difference went on the queue, and as much of it as the server would take has gone |
/// | `sending_elsewhere` | — | — | another run is carrying, so nothing was compared |
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct ViewerRepairedDto {
    #[ts(type = "\"not_set_up\" | \"level\" | \"counted\" | \"placed\" | \"sending_elsewhere\"")]
    pub(crate) outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) drift: Option<ViewerDriftDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) sent: Option<ViewerSentDto>,
}

// ───────────────────────── automation: the definition, as a screen reads it ─────────────────────────
//
// The ten definition tables answer as three shapes: a card for the list, a detail for the build screen,
// and the launch check's verdict. What a spot on the picture can be left by, takes in and is set to
// is read off the library action standing on it, and core is what resolves that
// (amenbo_core::ops::automation_view) — a screen that had to walk from the placement to the action
// to the step would be drawing the storage rather than the automation. What these shapes add is the
// naming.

/// **One automation in the list** — what the "automations" tab draws a row from.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationCardDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// What it is for, as written on the build screen. The row shows its first line under the name —
    /// two automations of like names are told apart by it.
    pub(crate) notes: String,
    /// How many actions are placed on it. The row says it because "what is this" and "is it built
    /// yet" are the two things a list is read for.
    #[ts(type = "number")]
    pub(crate) placements: usize,
    pub(crate) archived: bool,
    /// The newest saved version. Absent for an automation nobody has saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved: Option<AutomationSavedDto>,
    /// Does the draft hold anything the newest saved version does not? The row marks it, so a draft
    /// left unsaved is noticed from the list.
    pub(crate) unsaved: bool,
}

/// **One automation in the list that spans every project** — the row the sidebar's "automations"
/// tab draws, with whose it is.
///
/// The project comes by id as well as by name: the name is what the row says, and the id is where a
/// press on it goes — that project's build screen, and the folders its launch is asked about.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct EveryAutomationCardDto {
    #[ts(type = "number")]
    pub(crate) project_id: i64,
    pub(crate) project_name: String,
    pub(crate) card: AutomationCardDto,
}

/// **One library action in the list** — what the "actions" tab draws a row from.
///
/// `global` is the reach it is held at: an action in the device's own library is one every project on
/// this machine can place, and one in a project's library is that project's alone. It travels as that
/// fact rather than as the project id, because the screen drawing it is inside one project and would
/// only ever read an id back as "mine" or "the device's".
///
/// `used_by` is **how many automations place it**, not how many placements there are. One action
/// placed twice on one automation is one automation whose runs change when it is rewritten, and that
/// is the number a reader weighs before opening it.
///
/// **What is inside it is not on the row.** The steps, their prompts and what the action declares are
/// the action build screen's, which a press on the row opens (`AMB-T-5315`) — a library is tens of
/// rows, and the row says what a reader picks one out of the list by.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationActionCardDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// What it is for, as its author wrote it. It is on the row because it is what a reader tells two
    /// actions of like names apart by, and it never reaches a launch (`AMB-D-952`).
    pub(crate) note: String,
    /// How many steps it holds. One is the shape every action folded out of a v52 step has.
    #[ts(type = "number")]
    pub(crate) steps: usize,
    pub(crate) global: bool,
    #[ts(type = "number")]
    pub(crate) used_by: usize,
    /// The newest saved version. Absent for an action nobody has saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved: Option<AutomationSavedDto>,
    /// Does what is inside the action hold anything the newest saved version does not?
    pub(crate) unsaved: bool,
}

/// **One library action in the list that spans every project** — the row the sidebar's "actions" tab
/// draws with "every project" chosen, with whose shelf holds it (`AMB-D-992`).
///
/// The project is `null` for the device's own, which is no project's. It comes by id as well as by
/// name: the name is what the row's column says, and the id is what the row's owner is read from.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct EveryAutomationActionCardDto {
    #[ts(type = "number | null")]
    pub(crate) project_id: Option<i64>,
    pub(crate) project_name: Option<String>,
    pub(crate) card: AutomationActionCardDto,
}

/// **One built-in, as Amenbo defines it** (`AMB-D-964`) — what the library draws under its own head,
/// beside the device's actions and the project's, and what opening one reads.
///
/// It is read off the code's definition ([`amenbo_core::ops::automation_builtin::all`]) rather than off
/// a stored action, because the library action is only written the first time one is placed: a
/// built-in nobody has placed yet is still one a reader can pick. So nothing here carries an id —
/// `key` is what placing one names.
///
/// `used_by` is how many automations place it, counted off the library action where one was written —
/// the same number an action's row carries.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationBuiltinDto {
    pub(crate) key: String,
    pub(crate) name: String,
    /// What it does, in a sentence a person building with it reads.
    pub(crate) does: String,
    /// What it does, in the order it does it — a sentence a step.
    pub(crate) steps: Vec<String>,
    /// When it leaves by the error way out — a sentence a cause. With no line from that way out, the
    /// run halts there and calls a person.
    pub(crate) halts: Vec<String>,
    /// The settings it reads, answered where it is placed. None carries an answer.
    pub(crate) settings: Vec<AutomationCfgDto>,
    pub(crate) inputs: Vec<AutomationPortDto>,
    /// The ways out it leaves by, each with what it hands on. The error way out every step carries is
    /// not among them.
    pub(crate) exits: Vec<AutomationBuiltinExitDto>,
    #[ts(type = "number")]
    pub(crate) used_by: usize,
    /// Whether it can stand only where a role that starts with a task starts. The library offers it
    /// nowhere: the build screen places it with the role's own start button.
    pub(crate) starts_a_role_only: bool,
}

/// **A way out of a built-in**, and what leaving through it hands on — [`AutomationExitDto`] without
/// the row id, since the definition is not a row.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationBuiltinExitDto {
    pub(crate) name: String,
    pub(crate) outputs: Vec<AutomationPortDto>,
}

/// **One automation's whole definition** — every placement, every way out of each, and what joins
/// them.
///
/// It is fetched whole rather than paged: an automation is tens of rows, and the build screen's
/// picture, its launch check and its panel all read the same walk from where each role starts.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationDetailDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    #[ts(type = "number")]
    pub(crate) project_id: i64,
    pub(crate) name: String,
    pub(crate) notes: String,
    pub(crate) archived: bool,
    /// **What files a task on its own and starts a run with it**, every one of the automation's
    /// triggers in the order they are written in. Empty for an automation only a person starts.
    pub(crate) triggers: Vec<AutomationTriggerDto>,
    /// Who a failed round is filed to. Absent while nobody is chosen, which the launch check refuses.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) failures_to: Option<AutomationFailuresToDto>,
    /// **The classification a failed round's task is filed with**, by the ids of its values, at most
    /// one an axis (`AMB-D-1129`). Like `failures_to` it is kept apart from the saved versions. A
    /// required axis left without one is a reason in `save_blocks`.
    #[ts(type = "Array<number>")]
    pub(crate) failure_values: Vec<i64>,
    /// **The automation's roles, in the order they are defined in.** A placement names the one whose
    /// round reaches it (`AutomationPlacementDto::role_id`), and a step the one it falls back to
    /// (`AutomationCarrierDto::chosen_at`).
    pub(crate) roles: Vec<AutomationRoleDto>,
    /// **The most a role can have** ([`amenbo_core::model::MAX_ROLE_HEADCOUNT`], `AMB-D-1124`), so the
    /// build screen stops its "+" where core would refuse.
    pub(crate) max_headcount: u32,
    /// **The most runs that go at once across its roles** (`AMB-D-1145`), as written here. Absent for no
    /// limit, where as many go as the roles' headcounts come to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) run_limit: Option<u32>,
    /// **The run limit in the newest saved version** — what the next launch goes with. Absent for no
    /// limit, and for an automation nobody has saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved_run_limit: Option<u32>,
    /// **The most the run limit may be set to** ([`amenbo_core::model::MAX_RUN_LIMIT`]), so the build
    /// screen stops its "+" where core would refuse.
    pub(crate) max_run_limit: u32,
    /// **Whether its roles are ranked** (`AMB-D-1267`), as written here: where the run limit holds the
    /// runs back, the role ranked higher takes the next. Each role's place is its `priority`.
    pub(crate) prioritized: bool,
    pub(crate) placements: Vec<AutomationPlacementDto>,
    pub(crate) edges: Vec<AutomationEdgeDto>,
    pub(crate) wires: Vec<AutomationWireDto>,
    /// **The runs going on this definition** — its own that are running or paused. The definition is
    /// written all the same, and each run goes on from its snapshot (`AMB-D-1015`), so the build screen
    /// names these, each with the way to its pane. Empty while nothing is going.
    pub(crate) held_by: Vec<AutomationRunCardDto>,
    /// The newest saved version. Absent for an automation nobody has saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved: Option<AutomationSavedDto>,
    /// Does what is written here hold anything the newest saved version does not?
    pub(crate) unsaved: bool,
    /// **The roles what is left unsaved is on**, by id, in the order they are defined in
    /// ([`amenbo_core::ops::automation::unsaved_parts`]) — the roles the build screen marks with "●".
    #[ts(type = "Array<number>")]
    pub(crate) unsaved_roles: Vec<i64>,
    /// **Whether some of what is left unsaved is on no role** — the run limit, whether the roles are
    /// ranked and their ranking, a role taken off, a placement no round reaches. The build screen marks
    /// its Whole tab by it.
    pub(crate) unsaved_whole: bool,
    /// **Why a save would be refused** — the launch check asked the way the save asks it, without this
    /// machine's agents and models ([`amenbo_core::ops::automation::save`]). Empty when it would pass.
    pub(crate) save_blocks: Vec<AutomationLaunchBlockDto>,
    /// **Amenbo's own default agent** — what a step falls back to where neither it nor its role chose
    /// one (`AMB-D-960`), by its id. It has no model: a step that falls back to it runs on the agent's
    /// own default (`AMB-D-865`). Absent while nobody has chosen one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) default_agent: Option<String>,
}

/// **One role of an automation**: who works the placements its round reaches, and the agent their
/// steps fall back to where no step chose one (`AMB-D-960`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRoleDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// How many are in it — how many of its tasks may be under way at once, from 1 up to the cap.
    pub(crate) headcount: u32,
    /// **How many it has in the newest saved version** — what the next launch goes with. Absent for a
    /// role the version does not hold, and for every role of an automation nobody has saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved_headcount: Option<u32>,
    /// **What starts its round** ([`amenbo_core::model::RoleStart`]): a task of the role turning up, or
    /// a trigger aimed at it. A role a trigger starts takes no task, so it is offered nowhere a task or
    /// a failed round is filed to (`AMB-D-1142`).
    #[ts(type = "\"task\" | \"trigger\"")]
    pub(crate) starts_by: String,
    /// The icon it is drawn with, by the name the GUI knows it under. Absent for none chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) icon: Option<String>,
    /// The placement its round starts at. Absent while it starts nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) entry_placement_id: Option<i64>,
    /// The agent its steps fall back to. Absent for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) agent: Option<String>,
    /// The model beside `agent`. Absent leaves the agent's own default.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) model: Option<String>,
    /// **Its place in the ranking of the automation's roles**, 1 the top (`AMB-D-1267`), no two roles
    /// sharing one. Absent while the roles have never been ranked.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) priority: Option<u32>,
    /// **The tasks its round files for another role**, in the order the spots are
    /// ([`amenbo_core::ops::automation_run::passes_by_role`]) — what the build screen draws beside the
    /// role as what it passes on. Empty where it passes nothing, and its round ends with the task done.
    pub(crate) passes: Vec<AutomationRolePassDto>,
}

/// **One task a role's round files for another role** — the spot of the built-in that files it, and
/// the role it is filed under.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRolePassDto {
    /// The role it is filed under, by its id.
    #[ts(type = "number")]
    pub(crate) to_role: i64,
    /// The spot on the picture that files it, by the placement's id.
    #[ts(type = "number")]
    pub(crate) placement: i64,
    /// The action standing on that spot, by name — what the build screen labels the task by until a
    /// run has passed one on from there, the title being written only when a run files it.
    pub(crate) name: String,
    /// Whether the task it files is set to depend on another — what the build screen marks it with.
    pub(crate) depends: bool,
    /// **The reference of the task a run last passed on from that spot**
    /// ([`amenbo_core::ops::automation_run::RolePass::last_task_id`]). Absent where no run has passed
    /// one from there yet, or the ones it did have since been deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_ref: Option<String>,
    /// **The title of that task** — what the build screen names the task the role passes on by, in
    /// place of `name`. Absent where `task_ref` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_title: Option<String>,
}

/// **Who carries one step out at one spot, and where that was chosen** — the step at the spot, the
/// role whose round reaches it, or Amenbo as a whole ([`amenbo_core::ops::automation_run::Carrier`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationCarrierDto {
    pub(crate) agent: String,
    /// Absent leaves the agent's own default model.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) model: Option<String>,
    pub(crate) chosen_at: AutomationChosenAtDto,
    /// Is the agent the step's own, set apart from what it falls back to? The build screen marks it ●.
    pub(crate) agent_by_step: bool,
    /// Is the model the step's own, set apart from what it falls back to? The build screen marks it ●.
    pub(crate) model_by_step: bool,
}

/// **Where a step's agent was chosen** — the wire form of
/// [`amenbo_core::ops::automation_run::ChosenAt`]: `step` for the step at this spot, `role` for the
/// default of the role whose round reaches it, `amenbo` for Amenbo's own default. The words for each
/// are the GUI's (`AMB-D-396`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AutomationChosenAtDto {
    Step,
    Role {
        #[serde(rename = "roleId")]
        #[ts(type = "number")]
        role_id: i64,
    },
    Amenbo,
}

impl From<amenbo_core::ops::automation_run::ChosenAt> for AutomationChosenAtDto {
    fn from(at: amenbo_core::ops::automation_run::ChosenAt) -> Self {
        use amenbo_core::ops::automation_run::ChosenAt;
        match at {
            ChosenAt::Step => AutomationChosenAtDto::Step,
            ChosenAt::Role { role_id } => AutomationChosenAtDto::Role { role_id },
            ChosenAt::Amenbo => AutomationChosenAtDto::Amenbo,
        }
    }
}

/// **One saved version of an automation**: its number, and when it was saved.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationSavedDto {
    #[ts(type = "number")]
    pub(crate) version: i64,
    pub(crate) saved_at: String,
}

/// **One spot on the picture**: the library action standing there, with everything it is read under
/// already resolved.
///
/// `id` is the placement's, which is what an edge and a wire name; `action_id` and `step_id` are what
/// the panel writes through — a declaration is the action's, and a prompt is its step's. Who carries
/// each step out is this spot's own (`steps`, `AMB-D-960`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationPlacementDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// What the action standing here is called — the name the box is drawn with.
    pub(crate) name: String,
    #[ts(type = "number")]
    pub(crate) action_id: i64,
    /// **The role whose round reaches this spot** — the first defined, where two rounds reach it, and a
    /// role naming no agent included. Absent where no round reaches it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role_id: Option<i64>,
    /// The action standing here is held by the device rather than by this project — the reach the
    /// box says under its name, as the library list does. False where the action is gone.
    pub(crate) global: bool,
    /// **The built-in the action standing here is**, by its key (`AMB-D-964`) — what the box says under
    /// its name in place of the reach, and what opening it reads instead of an action to build.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) builtin: Option<String>,
    /// **The action standing here is still being written** (`AMB-D-1005`) — what the box is marked
    /// with. Absent on every other spot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) draft: bool,
    /// **The version of the action this spot stands on** (`AMB-D-1000`) — a built-in's off its record.
    /// Absent where it stands on none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) version: Option<i64>,
    /// The newest version of that action there is — for a built-in, the one this build defines; for
    /// another, its newest saved. Where it is above `version`, the spot stands on an older one, and
    /// moving it is a person's or an AI's to do. Absent where there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) latest_version: Option<i64>,
    /// **The way out this spot never leaves by**, as its settings stand — a built-in that leaves by one
    /// of two ways out as a setting chooses
    /// ([`amenbo_core::ops::automation_builtin::never_leaves_by`]). What it would hand on through that way
    /// out does not make the spot one that takes a task. Absent where it may leave by any of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) never_leaves_by: Option<String>,
    /// The step this spot opens first. Absent where the action holds no step yet, which the launch
    /// check names.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) step_id: Option<i64>,
    /// The prompt that step runs on — empty where there is no step.
    pub(crate) prompt: String,
    pub(crate) interactive: bool,
    /// The name of the setting or the input the working folder is taken from — a name, not a path.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) work_dir_ref: Option<String>,
    pub(crate) report_to_task: bool,
    pub(crate) show_history: bool,
    pub(crate) show_notes: bool,
    pub(crate) show_decisions: bool,
    pub(crate) show_comments: bool,
    pub(crate) exits: Vec<AutomationExitDto>,
    /// What this spot takes in, in declaration order.
    pub(crate) inputs: Vec<AutomationPortDto>,
    pub(crate) settings: Vec<AutomationCfgDto>,
    /// Every step of the action standing here, in display order, with who carries it out at this spot.
    pub(crate) steps: Vec<AutomationPlacementStepDto>,
}

/// **One step of the action standing on a spot**, and who is chosen to carry it out there
/// (`AMB-D-960`). `agent` and `model` are what the step itself chose here — absent is nobody chosen for
/// it; `carrier` is who carries it out once the role and Amenbo are fallen back to.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationPlacementStepDto {
    #[ts(type = "number")]
    pub(crate) step_id: i64,
    /// What the step is called, on the action's own screen.
    pub(crate) name: String,
    /// Whether the step may stop and ask a person (`automation_action_step.interactive`).
    pub(crate) interactive: bool,
    /// Whether a program runs the step in place of an agent (`AMB-D-1016`).
    pub(crate) script: bool,
    /// Whether the step is a built-in, which Amenbo itself carries out (`AMB-D-964`).
    pub(crate) builtin: bool,
    /// Whether the step's agent is run in a clean room (`AMB-D-1227`) — what the step's badge marks
    /// with a lock.
    pub(crate) clean_room: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) agent: Option<String>,
    /// Absent leaves the agent's own default model.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) model: Option<String>,
    /// **Who carries the step out, and where that was chosen.** Absent for a built-in or a script step,
    /// which no agent carries out, and where none of the step, the role and Amenbo names an agent —
    /// which the launch check names for a step a run could open.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) carrier: Option<AutomationCarrierDto>,
}

/// **One library action's whole definition** — the steps inside it, the lines drawn between them, and
/// what the action itself declares to the automations that place it.
///
/// It is the action build screen's one read (`AMB-T-5315`), fetched whole for [`AutomationDetailDto`]'s
/// reason: the picture, the step panel and the declarations are three readings of the same rows.
///
/// **The two layers are kept apart here.** `steps` carry their own ways out and inputs, which is what
/// the picture inside is drawn and wired with; `exits`, `inputs` and `settings` are the action's own,
/// which is what a placement of it is read by (`AMB-D-949`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationActionDetailDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    /// What it is for — drawn where it is built and on the library's row, never carried into a launch
    /// (`AMB-D-952`).
    pub(crate) note: String,
    /// Held by the device rather than by one project — the reach, as the library list draws it.
    pub(crate) global: bool,
    /// **The built-in this action is**, by its key (`AMB-D-964`). Its rows are Amenbo's own and are
    /// not edited, so the screen that opens it reads the definition rather than building it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) builtin: Option<String>,
    /// **Still being written** (`AMB-D-1005`): made on the spot where it was placed, and neither
    /// finished nor given up yet. Absent on every other action.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) draft: bool,
    /// **One run at a time**: a run reaching this action while another is inside it waits until that
    /// one leaves. The value drawn is the one being written — the draft's, or the saved version's.
    pub(crate) one_at_a_time: bool,
    /// How many automations place it: what a rewrite here reaches.
    #[ts(type = "number")]
    pub(crate) used_by: usize,
    /// The step a placement of this action opens first. Absent while it is still being built.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) entry_step_id: Option<i64>,
    pub(crate) steps: Vec<AutomationStepDto>,
    pub(crate) edges: Vec<AutomationEdgeDto>,
    pub(crate) wires: Vec<AutomationWireDto>,
    /// The ways out a placement of this action is left by.
    pub(crate) exits: Vec<AutomationExitDto>,
    pub(crate) inputs: Vec<AutomationPortDto>,
    /// The declarations alone — an action's rows carry no answer, which is the placement's
    /// (`automation_cfg_answer`).
    pub(crate) settings: Vec<AutomationCfgDto>,
    /// **The runs going on this action** — those of any automation that places it, whichever project
    /// that automation is in. Read for [`AutomationDetailDto::held_by`]'s reason.
    pub(crate) held_by: Vec<AutomationRunCardDto>,
    /// **The automations that place it**, each once, in id order — the ones `used_by` counts. Named
    /// rather than counted, so the panel shows where a rewrite here lands and goes to each of them.
    pub(crate) placed_on: Vec<AutomationPlacedOnDto>,
    /// The newest saved version. Absent for an action nobody has saved, and for a built-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) saved: Option<AutomationSavedDto>,
    /// Does what is inside the action hold anything the newest saved version does not?
    pub(crate) unsaved: bool,
    /// **Why a save would be refused** — the action's own check, as the save asks it
    /// ([`amenbo_core::ops::automation::action_save`]). Empty when it would pass.
    pub(crate) save_blocks: Vec<AutomationLaunchBlockDto>,
}

/// **One automation an action is placed on**, with the project it is in — a global action stands on
/// automations in more than one, and going to one is going to its project.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationPlacedOnDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    #[ts(type = "number")]
    pub(crate) project: i64,
    /// **The versions of the action its placements stand on**, each once, oldest first — more than
    /// one where it places the action more than once. Empty where none stands on a version.
    #[ts(type = "number[]")]
    pub(crate) versions: Vec<i64>,
}

/// **One step inside an action**: the terminal it stands up, and what it declares inside the picture.
///
/// The prompt and the three flags are the step's own, which is why they are read here rather than off
/// the action. Who carries it out is not: that is chosen where the action is placed
/// ([`AutomationPlacementStepDto`], `AMB-D-960`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) interactive: bool,
    /// The name of the setting or the input the working folder is taken from — a name, not a path.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) work_dir_ref: Option<String>,
    /// The program the step runs instead of an AI (`AMB-D-1016`), absent on a step an AI carries out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) script: Option<AutomationStepScriptDto>,
    pub(crate) report_to_task: bool,
    pub(crate) show_history: bool,
    pub(crate) show_notes: bool,
    pub(crate) show_decisions: bool,
    pub(crate) show_comments: bool,
    /// Whether an AI carries the step out in a clean room — handed only its files and its prompt.
    /// The `show_*` flags above keep what was written; a clean room turns them all off when it runs.
    pub(crate) clean_room: bool,
    pub(crate) exits: Vec<AutomationExitDto>,
    /// What this step takes in, in declaration order.
    pub(crate) inputs: Vec<AutomationPortDto>,
    /// The files a clean room step is handed to read, in their order. A step switched out of a clean
    /// room keeps them.
    pub(crate) files: Vec<AutomationStepFileDto>,
    /// The MCP servers a clean room step is handed, in declaration order. Empty on any other step.
    pub(crate) mcp: Vec<AutomationStepMcpDto>,
}

/// **One file a clean room step is handed to read**: the name it is defined by, where it is, relative
/// to the step's working folder, and where it is put inside the room's temporary folder.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepFileDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) path: String,
    /// Where the file is put inside a clean room's temporary folder, relative to it. Absent where it
    /// is not written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) room_path: Option<String>,
}

/// **An MCP server a clean room step is handed**: the name its tools are called by, the program it is
/// started as with that program's arguments, and the tools the agent is let use — all of them where
/// none is named.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepMcpDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) tools: Vec<String>,
}

/// **The program a script step starts**, by its full path, with the arguments handed to it as they
/// are and how long it may run.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepScriptDto {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    #[ts(type = "number")]
    pub(crate) timeout_minutes: i64,
}

/// **A script as a screen writes it** — [`AutomationStepScriptDto`] with the timeout left out where it
/// is the default ([`amenbo_core::ops::automation::NewScript`]).
#[derive(Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationScriptInputDto {
    pub(crate) program: String,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub(crate) timeout_minutes: Option<i64>,
}

impl From<AutomationScriptInputDto> for amenbo_core::ops::automation::NewScript {
    fn from(s: AutomationScriptInputDto) -> Self {
        amenbo_core::ops::automation::NewScript {
            program: s.program,
            args: s.args,
            timeout_minutes: s.timeout_minutes,
        }
    }
}

/// **An automation's trigger** — the wire form of [`amenbo_core::model::AutomationTrigger`]: whether
/// to file a task now (`when`, with its `condition` and `script`), what the task says (`task`), the
/// role it is worked under, and the classification, priority and folder of the task it files. The words
/// for each kind are the GUI's (`AMB-D-396`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerDto {
    /// What its rewriting, taking away and switching name it by.
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// Is it asked? One that is not files nothing.
    pub(crate) enabled: bool,
    pub(crate) name: String,
    /// The role of the same automation the task it files is worked under. Absent for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role_id: Option<i64>,
    pub(crate) when: AutomationTriggerWhenDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) condition: Option<AutomationTriggerConditionDto>,
    /// The program asked before filing a task. Absent where none is asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) script: Option<AutomationStepScriptDto>,
    pub(crate) task: AutomationTriggerTaskDto,
    /// **The classification of the task it files**, by the ids of its values, at most one an axis
    /// (`AMB-D-1136`). Empty where it gives none, as one aimed at a role started by a trigger does.
    #[ts(type = "Array<number>")]
    pub(crate) values: Vec<i64>,
    /// The priority of the task it files. Absent for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "\"high\" | \"medium\" | \"low\"")]
    pub(crate) priority: Option<&'static str>,
    /// **The folder the task it files is worked in** (`AMB-D-1284`), by the id of its binding
    /// ([`BoundFolderDto`]). Absent where none is chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) at_binding_id: Option<i64>,
    /// When it is next asked whether to file a task, as an RFC3339 instant. Read only: it is counted
    /// from the write.
    pub(crate) next_at: String,
    /// When it last filed a task, as an RFC3339 instant. Absent where it has filed none since it was
    /// written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) last_filed_at: Option<String>,
    /// The last time it was to start a run and could not, and why (`AMB-D-1136`). Absent where it has
    /// not failed since it last started one or its script last said no.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) last_refused: Option<AutomationTriggerRefusedDto>,
}

/// **When a trigger last could not start a run, and why** ([`amenbo_core::model::TriggerRefusal`]) —
/// the why in the shape a refusal travels in (`CmdError`): the code naming the sentence, the English it
/// falls back to, the values it is built from and the sentences it is composed of, so the screen writes
/// it from the same dictionary (`AMB-D-413`).
///
/// `message_en` keeps its snake spelling for the reason [`AutomationLaunchBlockDto`] gives.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
pub struct AutomationTriggerRefusedDto {
    /// When, as an RFC3339 instant.
    pub(crate) at: String,
    /// The code naming the sentence.
    pub(crate) code: String,
    /// The English sentence, for a code the front end holds no template for.
    pub(crate) message_en: String,
    /// The values the sentence is built from, under the names its template interpolates them by — and, for
    /// a trigger's script that gave no answer, the end of what it printed as `output_tail`, which no
    /// template reads.
    pub(crate) fields: std::collections::BTreeMap<String, String>,
    /// The sentences it is composed of, in reading order. Empty for nearly every refusal.
    pub(crate) parts: Vec<AutomationTriggerRefusedPartDto>,
}

/// **One of the sentences why a trigger could not start a run is composed of** — a refusal's part
/// (`CmdErrorPart`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
pub struct AutomationTriggerRefusedPartDto {
    /// The code naming the sentence, `error` where it names none.
    pub(crate) code: String,
    /// The English sentence.
    pub(crate) message_en: String,
    /// The values the sentence is built from.
    pub(crate) fields: std::collections::BTreeMap<String, String>,
}

impl From<amenbo_core::model::TriggerRefusal> for AutomationTriggerRefusedDto {
    fn from(r: amenbo_core::model::TriggerRefusal) -> Self {
        AutomationTriggerRefusedDto {
            at: r.at.to_rfc3339_z(),
            code: r.why.code,
            message_en: r.why.message,
            fields: r.why.fields,
            parts: r
                .why
                .parts
                .into_iter()
                .map(|p| AutomationTriggerRefusedPartDto { code: p.code, message_en: p.message, fields: p.fields })
                .collect(),
        }
    }
}

impl From<amenbo_core::model::AutomationTrigger> for AutomationTriggerDto {
    fn from(t: amenbo_core::model::AutomationTrigger) -> Self {
        AutomationTriggerDto {
            id: t.id,
            enabled: t.enabled,
            name: t.name,
            role_id: t.role_id,
            when: t.when.into(),
            condition: t.condition.map(Into::into),
            script: t.script.map(Into::into),
            task: t.task.into(),
            values: t.values.iter().map(|v| v.value_id).collect(),
            priority: t.priority.map(|p| p.as_str()),
            at_binding_id: t.at_binding_id,
            next_at: t.next_at.to_rfc3339_z(),
            last_filed_at: t.last_filed_at.map(|at| at.to_rfc3339_z()),
            last_refused: t.last_refused.map(Into::into),
        }
    }
}

impl From<amenbo_core::model::StepScript> for AutomationStepScriptDto {
    fn from(s: amenbo_core::model::StepScript) -> Self {
        AutomationStepScriptDto { program: s.program, args: s.args, timeout_minutes: s.timeout_minutes }
    }
}

/// **A trigger as a screen writes it** ([`amenbo_core::ops::automation::NewTrigger`]) —
/// [`AutomationTriggerDto`] without `nextAt`, which is counted from the write.
#[derive(Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerInputDto {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub(crate) role_id: Option<i64>,
    pub(crate) when: AutomationTriggerWhenDto,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) condition: Option<AutomationTriggerConditionDto>,
    #[serde(default)]
    #[ts(optional)]
    pub(crate) script: Option<AutomationScriptInputDto>,
    pub(crate) task: AutomationTriggerTaskInputDto,
    /// The classification of the task it files, by value ids, at most one an axis: exactly these, the
    /// ones it had and no longer names taken off. Left out for none, as one aimed at a role started by
    /// a trigger sends.
    #[serde(default)]
    #[ts(optional, type = "Array<number>")]
    pub(crate) values: Option<Vec<i64>>,
    /// The priority of the task it files. Left out for none.
    #[serde(default)]
    #[ts(optional, type = "\"high\" | \"medium\" | \"low\"")]
    pub(crate) priority: Option<amenbo_core::model::Priority>,
    /// The folder the task it files is worked in, by the id of its binding. Left out for none, which
    /// core refuses where the project has several.
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub(crate) at_binding_id: Option<i64>,
}

impl From<AutomationTriggerInputDto> for amenbo_core::ops::automation::NewTrigger {
    fn from(t: AutomationTriggerInputDto) -> Self {
        amenbo_core::ops::automation::NewTrigger {
            name: t.name,
            role_id: t.role_id,
            when: t.when.into(),
            condition: t.condition.map(Into::into),
            script: t.script.map(Into::into),
            task: t.task.into(),
            values: t.values.unwrap_or_default(),
            priority: t.priority,
            at_binding_id: t.at_binding_id,
        }
    }
}

/// **Whether a trigger files a task now** — the wire form of [`amenbo_core::model::TriggerWhen`]:
/// `every` so many minutes, `idle` whenever no run of it is under way, `tasks` whenever its condition
/// holds, `script` whenever its script says to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AutomationTriggerWhenDto {
    Every { minutes: u32 },
    Idle,
    Tasks,
    Script,
}

impl From<amenbo_core::model::TriggerWhen> for AutomationTriggerWhenDto {
    fn from(w: amenbo_core::model::TriggerWhen) -> Self {
        use amenbo_core::model::TriggerWhen;
        match w {
            TriggerWhen::Every { minutes } => AutomationTriggerWhenDto::Every { minutes },
            TriggerWhen::Idle => AutomationTriggerWhenDto::Idle,
            TriggerWhen::Tasks => AutomationTriggerWhenDto::Tasks,
            TriggerWhen::Script => AutomationTriggerWhenDto::Script,
        }
    }
}

impl From<AutomationTriggerWhenDto> for amenbo_core::model::TriggerWhen {
    fn from(w: AutomationTriggerWhenDto) -> Self {
        use amenbo_core::model::TriggerWhen;
        match w {
            AutomationTriggerWhenDto::Every { minutes } => TriggerWhen::Every { minutes },
            AutomationTriggerWhenDto::Idle => TriggerWhen::Idle,
            AutomationTriggerWhenDto::Tasks => TriggerWhen::Tasks,
            AutomationTriggerWhenDto::Script => TriggerWhen::Script,
        }
    }
}

/// **The tasks a trigger looks at before it files one** ([`amenbo_core::model::TriggerCondition`]): it
/// files one only while fewer than `below` tasks of the project match `filter` — and, where `roleId`
/// is given, are worked under that role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerConditionDto {
    pub(crate) filter: String,
    /// The role of the same automation the tasks counted are worked under. Absent to count them
    /// whatever their role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role_id: Option<i64>,
    pub(crate) below: u32,
}

impl From<amenbo_core::model::TriggerCondition> for AutomationTriggerConditionDto {
    fn from(c: amenbo_core::model::TriggerCondition) -> Self {
        AutomationTriggerConditionDto { filter: c.filter, role_id: c.role_id, below: c.below }
    }
}

impl From<AutomationTriggerConditionDto> for amenbo_core::model::TriggerCondition {
    fn from(c: AutomationTriggerConditionDto) -> Self {
        amenbo_core::model::TriggerCondition { filter: c.filter, role_id: c.role_id, below: c.below }
    }
}

/// **What a trigger hands on** — the wire form of [`amenbo_core::model::TriggerTask`]: `fixed` with its
/// title, notes, data (JSON text, absent for none), the full paths of its files (absent for none) and
/// its key (absent for none), `file` read from its full path, `script` written by a program, `asked`
/// written by the trigger's own script beside its say to start.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AutomationTriggerTaskDto {
    Fixed {
        title: String,
        notes: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        data: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        files: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        key: Option<String>,
    },
    File { path: String },
    Script { script: AutomationStepScriptDto },
    Asked,
}

impl From<amenbo_core::model::TriggerTask> for AutomationTriggerTaskDto {
    fn from(t: amenbo_core::model::TriggerTask) -> Self {
        use amenbo_core::model::TriggerTask;
        match t {
            TriggerTask::Fixed { title, notes, data, files, key } => AutomationTriggerTaskDto::Fixed {
                title,
                notes,
                data,
                files: (!files.is_empty()).then_some(files),
                key,
            },
            TriggerTask::File { path } => AutomationTriggerTaskDto::File { path },
            TriggerTask::Script { script } => AutomationTriggerTaskDto::Script { script: script.into() },
            TriggerTask::Asked => AutomationTriggerTaskDto::Asked,
        }
    }
}

/// **What a trigger is written to hand on** ([`amenbo_core::ops::automation::NewTriggerTask`]) —
/// [`AutomationTriggerTaskDto`] with the program's timeout left out where it is the default, and a
/// `fixed`'s data, files and key left out where it has none.
#[derive(Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AutomationTriggerTaskInputDto {
    Fixed {
        title: String,
        notes: String,
        #[serde(default)]
        #[ts(optional)]
        data: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        files: Option<Vec<String>>,
        #[serde(default)]
        #[ts(optional)]
        key: Option<String>,
    },
    File { path: String },
    Script { script: AutomationScriptInputDto },
    Asked,
}

impl From<AutomationTriggerTaskInputDto> for amenbo_core::ops::automation::NewTriggerTask {
    fn from(t: AutomationTriggerTaskInputDto) -> Self {
        use amenbo_core::ops::automation::NewTriggerTask;
        match t {
            AutomationTriggerTaskInputDto::Fixed { title, notes, data, files, key } => NewTriggerTask::Fixed {
                title,
                notes,
                data: data.unwrap_or_default(),
                files: files.unwrap_or_default(),
                key: key.unwrap_or_default(),
            },
            AutomationTriggerTaskInputDto::File { path } => NewTriggerTask::File { path },
            AutomationTriggerTaskInputDto::Script { script } => NewTriggerTask::Script(script.into()),
            AutomationTriggerTaskInputDto::Asked => NewTriggerTask::Asked,
        }
    }
}

/// **What a trigger's own parts said, tried as it is typed** — the wire form of
/// [`amenbo_core::ops::automation_run::TriggerTried`]: `condition` where its condition does not hold,
/// `program_said_no` where the program it asks first said not to file one, `said_nothing` where it
/// could say nothing that can be filed (`why` in core's sentence), and `files` with the title, notes and
/// data (JSON, `null` for none) it would hand on, the key its program wrote (`null` for none), and the
/// names the files it hands on would be attached by.
#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutomationTriggerTriedDto {
    Condition,
    ProgramSaidNo,
    SaidNothing { why: String },
    Files { title: String, notes: String, data: Option<String>, key: Option<String>, files: Vec<String> },
}

impl From<amenbo_core::ops::automation_run::TriggerTried> for AutomationTriggerTriedDto {
    fn from(t: amenbo_core::ops::automation_run::TriggerTried) -> Self {
        use amenbo_core::ops::automation_run::TriggerTried;
        match t {
            TriggerTried::Condition => AutomationTriggerTriedDto::Condition,
            TriggerTried::ProgramSaidNo => AutomationTriggerTriedDto::ProgramSaidNo,
            TriggerTried::SaidNothing { why } => AutomationTriggerTriedDto::SaidNothing { why },
            TriggerTried::Files { title, notes, data, key, files } => {
                AutomationTriggerTriedDto::Files { title, notes, data, key, files }
            }
        }
    }
}

// ───────────────────────── automation: every trigger, listed ─────────────────────────

/// **Every trigger as the "triggers" tab lists it** — the wire form of
/// [`amenbo_core::ops::automation_run::TriggerList`] (`AMB-D-1275`): one row a trigger, on or off,
/// project by project; what holds the triggers of every project and of each project listed; and the
/// count of them as a whole, which the line over the table and the tab's badge read.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerListDto {
    /// Each trigger, by project, then by automation, then in the order its automation's are written in.
    pub(crate) rows: Vec<AutomationTriggerRowDto>,
    /// The hold of every project's triggers in force. Absent where none holds now.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) all_projects_hold: Option<AutomationTriggerHoldDto>,
    /// Each project with a trigger listed, in the order of `rows` — and the project asked for, even
    /// where it carries none.
    pub(crate) projects: Vec<AutomationTriggerProjectDto>,
    /// The count of every row.
    pub(crate) tally: AutomationTriggerTallyDto,
}

/// **One project of the triggers listed**, with the hold of its own triggers.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerProjectDto {
    #[ts(type = "number")]
    pub(crate) project_id: i64,
    pub(crate) project_name: String,
    /// The hold of this project's own triggers in force. Absent where none holds now.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) hold: Option<AutomationTriggerHoldDto>,
    /// The count of its rows.
    pub(crate) tally: AutomationTriggerTallyDto,
}

/// **A hold of the triggers** ([`amenbo_core::model::AutomationTriggerHold`]) — of one project, or of
/// every project where it names none.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerHoldDto {
    /// The project whose triggers it holds. Absent for every project's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) project_id: Option<i64>,
    /// When the triggers began to be held, as an RFC3339 instant.
    pub(crate) held_at: String,
    /// When it stops holding them, as an RFC3339 instant. Absent where it holds until somebody resumes
    /// them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) until: Option<String>,
}

impl From<amenbo_core::model::AutomationTriggerHold> for AutomationTriggerHoldDto {
    fn from(h: amenbo_core::model::AutomationTriggerHold) -> Self {
        AutomationTriggerHoldDto {
            project_id: h.project_id,
            held_at: h.held_at.to_rfc3339_z(),
            until: h.until.map(|at| at.to_rfc3339_z()),
        }
    }
}

/// **How the triggers listed stand, counted** ([`amenbo_core::ops::automation_run::TriggerTally`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerTallyDto {
    /// The triggers switched on, whatever holds them back.
    #[ts(type = "number")]
    pub(crate) on: usize,
    /// Those of them held back by their launch paused.
    #[ts(type = "number")]
    pub(crate) paused: usize,
    /// The triggers switched off.
    #[ts(type = "number")]
    pub(crate) off: usize,
    /// The next time one starts, as an RFC3339 instant — the soonest of those switched on that start
    /// on time and are held back by nothing but their time (`AMB-D-1276`). Absent where there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) next_start_at: Option<String>,
    /// The pending starts waiting, every row's added up.
    #[ts(type = "number")]
    pub(crate) pending: usize,
    /// The triggers met while the triggers are held, which start once when the hold ends.
    #[ts(type = "number")]
    pub(crate) met_while_held: usize,
}

impl From<amenbo_core::ops::automation_run::TriggerTally> for AutomationTriggerTallyDto {
    fn from(t: amenbo_core::ops::automation_run::TriggerTally) -> Self {
        AutomationTriggerTallyDto {
            on: t.on,
            paused: t.paused,
            off: t.off,
            next_start_at: t.next_start_at.map(|at| at.to_rfc3339_z()),
            pending: t.pending,
            met_while_held: t.met_while_held,
        }
    }
}

/// **One trigger as the "triggers" tab draws it** ([`amenbo_core::ops::automation_run::TriggerListRow`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTriggerRowDto {
    #[ts(type = "number")]
    pub(crate) project_id: i64,
    pub(crate) project_name: String,
    #[ts(type = "number")]
    pub(crate) automation_id: i64,
    pub(crate) automation_name: String,
    /// The role it is aimed at — its own, or the automation's first where it names none. Absent where
    /// the automation has no role.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role_id: Option<i64>,
    /// The name of the role it is aimed at — its own, or the automation's first where it names none.
    /// Absent where the automation has no role.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) role_name: Option<String>,
    /// The name of the role its condition counts the tasks of. Absent where it counts no role's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) condition_role_name: Option<String>,
    /// The trigger as it is written.
    pub(crate) trigger: AutomationTriggerDto,
    /// Whether it starts at its `nextAt` (`AMB-D-1276`); where it does not, `nextAt` is only when its
    /// condition is next looked at.
    pub(crate) starts_on_time: bool,
    /// What holds it back now. Absent where nothing does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) held: Option<AutomationTriggerHeldDto>,
    /// The pending starts it wrote that wait to be taken.
    #[ts(type = "number")]
    pub(crate) pending: usize,
    /// What it started waits for the run limit (`AMB-D-1145`).
    pub(crate) at_run_limit: bool,
    /// The most runs of its automation that go at once. Absent for no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) run_limit: Option<u32>,
    /// Whether it was met while the triggers are held, so it starts once when the hold ends.
    pub(crate) met_while_held: bool,
}

/// **Why a trigger does not start now** — the wire form of
/// [`amenbo_core::ops::automation_run::TriggerHeld`]. Instants are RFC3339.
#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutomationTriggerHeldDto {
    Disabled,
    NotStartable,
    NeverSaved,
    TriggersHeld {
        #[serde(rename = "allProjects")]
        all_projects: bool,
        until: Option<String>,
    },
    Paused,
    RoleHeld,
    PendingLeft,
    Condition,
    NotYet {
        #[serde(rename = "nextAt")]
        next_at: String,
    },
    NoRoom {
        #[serde(rename = "underWay")]
        #[ts(type = "number")]
        under_way: usize,
        max: u32,
    },
}

impl From<amenbo_core::ops::automation_run::TriggerHeld> for AutomationTriggerHeldDto {
    fn from(h: amenbo_core::ops::automation_run::TriggerHeld) -> Self {
        use amenbo_core::ops::automation_run::TriggerHeld;
        match h {
            TriggerHeld::Disabled => AutomationTriggerHeldDto::Disabled,
            TriggerHeld::NotStartable => AutomationTriggerHeldDto::NotStartable,
            TriggerHeld::NeverSaved => AutomationTriggerHeldDto::NeverSaved,
            TriggerHeld::TriggersHeld { all_projects, until } => {
                AutomationTriggerHeldDto::TriggersHeld { all_projects, until: until.map(|at| at.to_rfc3339_z()) }
            }
            TriggerHeld::Paused => AutomationTriggerHeldDto::Paused,
            TriggerHeld::RoleHeld => AutomationTriggerHeldDto::RoleHeld,
            TriggerHeld::PendingLeft { .. } => AutomationTriggerHeldDto::PendingLeft,
            TriggerHeld::Condition => AutomationTriggerHeldDto::Condition,
            TriggerHeld::NotYet { next_at } => AutomationTriggerHeldDto::NotYet { next_at: next_at.to_rfc3339_z() },
            TriggerHeld::NoRoom { under_way, max } => AutomationTriggerHeldDto::NoRoom { under_way, max },
        }
    }
}

/// **How long the triggers are held** ([`amenbo_core::ops::automation::TriggerHoldFor`]): an hour,
/// the rest of today, or until somebody resumes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub enum AutomationTriggerHoldForDto {
    Hour,
    Today,
    UntilResumed,
}

impl From<AutomationTriggerHoldForDto> for amenbo_core::ops::automation::TriggerHoldFor {
    fn from(f: AutomationTriggerHoldForDto) -> Self {
        use amenbo_core::ops::automation::TriggerHoldFor;
        match f {
            AutomationTriggerHoldForDto::Hour => TriggerHoldFor::Hour,
            AutomationTriggerHoldForDto::Today => TriggerHoldFor::Today,
            AutomationTriggerHoldForDto::UntilResumed => TriggerHoldFor::UntilResumed,
        }
    }
}

/// **Who a failed round of an automation is filed to** — the wire form of
/// [`amenbo_core::model::FailuresTo`]: `human` for the person, `role` for a role of the same
/// automation. It is read and written in the same form.
#[derive(Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AutomationFailuresToDto {
    Human,
    Role {
        #[serde(rename = "roleId")]
        #[ts(type = "number")]
        role_id: i64,
    },
}

impl From<amenbo_core::model::FailuresTo> for AutomationFailuresToDto {
    fn from(to: amenbo_core::model::FailuresTo) -> Self {
        use amenbo_core::model::FailuresTo;
        match to {
            FailuresTo::Human => AutomationFailuresToDto::Human,
            FailuresTo::Role { role_id } => AutomationFailuresToDto::Role { role_id },
        }
    }
}

impl From<AutomationFailuresToDto> for amenbo_core::model::FailuresTo {
    fn from(to: AutomationFailuresToDto) -> Self {
        use amenbo_core::model::FailuresTo;
        match to {
            AutomationFailuresToDto::Human => FailuresTo::Human,
            AutomationFailuresToDto::Role { role_id } => FailuresTo::Role { role_id },
        }
    }
}

/// **A way out of a spot**, and what leaving through it hands on.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationExitDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    /// `*` is the error one, which every owner carries from birth beside
    /// [`amenbo_core::model::DONE_EXIT`].
    pub(crate) name: String,
    pub(crate) outputs: Vec<AutomationPortDto>,
}

/// **What a spot takes, or what a way out of it hands on.**
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationPortDto {
    pub(crate) name: String,
    #[ts(type = "\"value\" | \"file\" | \"task_take\" | \"task_make\"")]
    pub(crate) kind: &'static str,
    pub(crate) required: bool,
    /// Where a clean room step's file output is copied to, relative to the working folder. Absent
    /// where it is not copied anywhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) place_at: Option<String>,
    /// The extension a file output's file is named with, its dot included (`.json`). Absent where it
    /// is not written: the extension of `place_at` is used then, and `.md` without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) ext: Option<String>,
    /// Which of the three outputs Amenbo fills on an error way out this is (`AMB-D-1234`): the kind
    /// of failure, why, or the time the step can be tried again from. Absent on every output a person
    /// declared. One that is here is neither renamed nor removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "\"kind\" | \"reason\" | \"time\"")]
    pub(crate) fills: Option<&'static str>,
    /// Where the port's file is put inside a clean room's temporary folder, relative to it — an input
    /// carrying a value or a file, or a file output a person declared, of a clean room step. Absent
    /// where it is not written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) room_path: Option<String>,
    /// The file of the clean room this file output rewrites in place (`AMB-D-1245`): an input of the
    /// step carrying a file, or a file the step is handed, by its name. Such an output has no
    /// `room_path` of its own: it is the one of the file it names. Absent where it rewrites nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) rewrites: Option<AutomationRewriteDto>,
}

/// **Which file of the clean room a file output rewrites**: an input of the step (`input`) or a file
/// the step is handed (`file`), by its name. The two are told apart because they may share a name.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRewriteDto {
    #[ts(type = "\"input\" | \"file\"")]
    pub(crate) kind: &'static str,
    pub(crate) name: String,
}

/// **A setting, and the answer written for it while building.** An action declares and the placement
/// answers, so both are folded into one row here.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationCfgDto {
    pub(crate) name: String,
    #[ts(type = "\"taskfilter\" | \"folder\" | \"choice\" | \"number\" | \"text\"")]
    pub(crate) kind: &'static str,
    pub(crate) required: bool,
    /// The choices, as JSON, for `choice`. Absent for every other kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) options: Option<String>,
    /// The answer written while building, as JSON. Absent where nobody has answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) value: Option<String>,
}

/// **What happens after a way out is taken.**
///
/// `from_id` and `to_id` name a box of whichever picture this line is drawn on — a placement on an
/// automation, a step inside an action ([`amenbo_core::model::AutomationPictureOwner`]). The picture
/// is the answer it arrives in, so the line itself carries no word for which of the two it is.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationEdgeDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    #[ts(type = "number")]
    pub(crate) from_id: i64,
    pub(crate) exit_name: String,
    /// Where it goes, for `go`. Absent for the others, which open no box.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) to_id: Option<i64>,
    /// `exit` leaves the action a step is inside, by the way out of the action it returns to.
    #[ts(type = "\"go\" | \"exit\" | \"done\" | \"halt\"")]
    pub(crate) ends: &'static str,
    /// Which way out of the action an `exit` edge returns to. Absent for every edge that is not
    /// `exit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) exit_to: Option<String>,
    /// How often this edge may be taken for one task. Absent is no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) max_times: Option<i64>,
}

/// **What is handed from one box to the next**, on whichever picture it is drawn on —
/// [`AutomationEdgeDto`]'s two ends, read the same way.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationWireDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    #[ts(type = "number")]
    pub(crate) from_id: i64,
    /// The way out the value is handed on through. Absent on a wire from the action's own inputs,
    /// which is handed nothing by a way out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) from_exit_name: Option<String>,
    pub(crate) from_port_name: String,
    #[ts(type = "number")]
    pub(crate) to_id: i64,
    pub(crate) to_port_name: String,
}

/// **Whether this automation can be started, and what is in the way** — whether the build screen's
/// start press can be pressed, and what it lists under its head while it cannot.
///
/// It is core's own launch check ([`amenbo_core::ops::automation_run::check_launch`]) and not a second
/// reading of it. A definition that passes here can still be refused at the press, by a machine that
/// changed in between or by a workspace that is closed — that one is not about the definition, so it
/// is raised by the launch rather than listed here.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchCheckDto {
    pub(crate) ready: bool,
    pub(crate) blocks: Vec<AutomationLaunchBlockDto>,
}

/// **A launch that has not ended** — running or paused — and the project its pane stands in
/// ([`crate::automation::automation_launches_live`], `AMB-D-1154`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLiveLaunchDto {
    #[ts(type = "number")]
    pub(crate) launch: i64,
    #[ts(type = "number")]
    pub(crate) project: i64,
}

/// **A run, just launched** — what the press is answered with.
///
/// A run says nothing beyond its id: it starts on the spot, nothing being in line ahead of it
/// (`AMB-D-947`), and the pane arriving is what it looks like — that comes as an event
/// ([`AutomationStepOpenDto`]). No run (`null`) where the entry would have waited for a task with none
/// to take: the launch stands open, and a run is started in it once one turns up (`AMB-D-1126`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunStartedDto {
    #[ts(type = "number | null")]
    pub(crate) run: Option<i64>,
    /// **The launch the press started or joined** ([`amenbo_core::model::AutomationLaunch`]) — the
    /// runs it keeps going side by side, and where a run started once a task turns up goes. Set
    /// whether or not a run was made.
    #[ts(type = "number | null")]
    pub(crate) launch: Option<i64>,
}

/// **What a test run found** ([`amenbo_core::ops::automation_rehearse::Rehearsal`]) — every step it
/// opened, in order, and how it ended. Nothing it walked through was kept, so there is no run to go
/// to: this is the whole of what the build screen's test pane draws.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTestRunDto {
    pub(crate) steps: Vec<AutomationTestStepDto>,
    /// Where the run stood when the walk ended: `completed` where the picture ran out, `failed` where
    /// a real run would have been stopped, `running` where the walk was cut short (`cut`).
    #[ts(type = "\"running\" | \"paused\" | \"completed\" | \"failed\" | \"canceled\"")]
    pub(crate) status: &'static str,
    #[ts(type = "\"crashed\" | \"max_times\" | \"no_agent\" | \"no_input\" | \"no_way_on\" | \"halted\" | \"left_task_open\" | \"failed_check\" | null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) stopped_reason: Option<&'static str>,
    /// The required inputs the last step found nothing wired into. Empty otherwise.
    pub(crate) missing: Vec<String>,
    /// The agent the last step asked for that this machine cannot start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) no_agent: Option<String>,
    /// Why the walk ended before the run did: a step reached again with no way out left to try, or
    /// too many steps. Absent where the run ended on its own.
    #[ts(type = "\"looped\" | \"too_long\" | null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) cut: Option<&'static str>,
}

/// **One step a test run opened** ([`amenbo_core::ops::automation_rehearse::Rehearsed`]).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationTestStepDto {
    /// The box on the automation's picture it was opened from — the one the picture marks.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) placement: Option<i64>,
    pub(crate) name: String,
    /// The built-in it is, by its key. Absent for an agent's step.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) builtin: Option<String>,
    /// The agent that would have been started, and its model. Absent for a built-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) model: Option<String>,
    /// The whole text the agent would have been started on. Absent for a built-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) prompt: Option<String>,
    /// The folder its terminal would have been opened in, where the step names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) folder: Option<String>,
    /// The way out it was taken to leave by, as the version the step was read from names it.
    pub(crate) exit: String,
}

/// **What a launch asks the person starting it for** — the dialog every press opens asks for that and
/// nothing else (`AMB-D-970`).
///
/// `reads` is `"nothing"`: work is handed to an automation as a task with a role, filed before a run
/// rather than read by its entry at launch (`AMB-D-1123`), so `axes` is empty. `"task"` (a title, notes,
/// a value on each of `axes` and files, `AMB-D-981`) is no longer answered.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchAsksDto {
    #[ts(type = "\"task\" | \"nothing\"")]
    pub(crate) reads: String,
    pub(crate) axes: Vec<AutomationLaunchAxisDto>,
}

/// **An axis a launch asks a value on**, with the values open on it in the axis's own order.
/// `required` is the project's: a launch that gives it none is refused.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchAxisDto {
    pub(crate) name: String,
    pub(crate) values: Vec<String>,
    pub(crate) required: bool,
}

/// **A step of a run, opened** — what the workspace stands a terminal on
/// ([`amenbo_core::ops::automation_step::open`]).
///
/// It carries the outcomes opening a step has: the step is ready, a built-in is being or has been
/// carried out in place of it (`builtin`), or a required input had nothing standing in it and the run
/// was stopped instead. A run that was stopped has no terminal to open, so `step` is absent and
/// `missing` names the inputs, for the sentence a person reads.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepOpenDto {
    #[ts(type = "number")]
    pub(crate) run: i64,
    /// The project the run was launched from — which project's pane the terminal stands in.
    #[ts(type = "number")]
    pub(crate) project: i64,
    /// **The launch the run belongs to** ([`amenbo_core::model::AutomationLaunch`]) — which launch's
    /// pane draws it again. Absent for a run written before launches were kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) launch: Option<i64>,
    /// The step to open a terminal on, or absent where the run was stopped instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) step: Option<AutomationStepRunDto>,
    /// **A built-in Amenbo is carrying out, or has just carried out**, in place of a terminal
    /// (`AMB-D-964`). The pane draws what it is doing where a step's terminal would stand. Absent for
    /// an agent's step and for a run stopped instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) builtin: Option<AutomationBuiltinRunDto>,
    /// **The terminal a script step's program runs on** (`AMB-D-1016`), which nobody writes into —
    /// for the pane to take up the way it takes up an agent's step. Absent for every other step, and
    /// for a script whose program could not be started.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) session: Option<String>,
    /// The required inputs nothing filled, where the run was stopped. Empty otherwise.
    pub(crate) missing: Vec<String>,
}

/// **What is keeping a waiting run, or a role of a launch, waiting** (`AMB-D-999`) — the tasks its
/// filter matches that cannot be taken, counted by what stops them
/// (`amenbo_core::ops::automation_builtin::HeldBack`). A task stopped by two things is counted under
/// both, and once in `tasks`.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationHeldBackDto {
    /// The project the run or the launch is in — where a value holding tasks back is closed.
    #[ts(type = "number")]
    pub(crate) project: i64,
    /// How many tasks are held back.
    #[ts(type = "number")]
    pub(crate) tasks: usize,
    /// The values ordered before the task's own that are not closed yet, most tasks first.
    pub(crate) values: Vec<AutomationHeldByValueDto>,
    /// The unfinished tasks they depend on, most tasks first.
    pub(crate) blockers: Vec<AutomationHeldByRecordDto>,
    /// The linked decisions that are not live grounds, most tasks first.
    pub(crate) decisions: Vec<AutomationHeldByRecordDto>,
    /// How many wait for their start.
    #[ts(type = "number")]
    pub(crate) not_started: usize,
    /// The first of those starts — a day, or an instant (`AMB-D-1082`). Absent when none waits for one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) first_start: Option<ScheduleDto>,
    /// How many are still being created.
    #[ts(type = "number")]
    pub(crate) drafts: usize,
}

/// **How many runs, and rounds of them, an automation has behind it** — what deleting it, once
/// archived, takes away with it ([`amenbo_core::model::AutomationHistory`]). The delete's confirm
/// names both, read before the delete since afterwards there is nothing left to count.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationHistoryDto {
    #[ts(type = "number")]
    pub(crate) runs: usize,
    #[ts(type = "number")]
    pub(crate) rounds: usize,
}

impl From<amenbo_core::model::AutomationHistory> for AutomationHistoryDto {
    fn from(h: amenbo_core::model::AutomationHistory) -> Self {
        Self { runs: h.runs, rounds: h.rounds }
    }
}

/// One value holding tasks back: the axis's id, which is where closing it is done, and the words.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationHeldByValueDto {
    #[ts(type = "number")]
    pub(crate) dimension_id: i64,
    pub(crate) axis: String,
    pub(crate) value: String,
    #[ts(type = "number")]
    pub(crate) count: usize,
}

/// One task or decision holding tasks back, by its id and its title.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationHeldByRecordDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) title: String,
    #[ts(type = "number")]
    pub(crate) count: usize,
}

/// **A built-in step of a run, as its pane draws it** — the one card Amenbo puts up in place of a
/// terminal while it carries the step out itself (`AMB-D-964`).
///
/// It is told twice: once as the built-in is about to be carried out, and once as it has been. The
/// second replaces the first in the pane rather than stacking under it — what was done is kept on the
/// run, and read on the "running" and "history" tabs.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationBuiltinRunDto {
    /// **The automation the run was launched from**, by its id — what the picture the step's box
    /// stands on is read from, to number the step as that picture numbers it.
    #[ts(type = "number")]
    pub(crate) automation: i64,
    /// **The execution row this step is carried out under**, by its id — what the pane is keyed by,
    /// so the next step on the same spot is drawn as the next pane. Absent while it is about to be
    /// carried out, or waits for something to turn up, and nothing is written for it yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) run_step: Option<i64>,
    /// **The spot on the picture this step was opened from**, by the placement's id — the row numbers
    /// the step with the number the picture's box carries (`AMB-T-5538`). Absent where the version the
    /// step was read from names no spot.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) placement: Option<i64>,
    /// The automation the run was launched from, by the name it holds now. Empty where it has gone.
    pub(crate) automation_name: String,
    /// The built-in, by the name its step was written with.
    pub(crate) name: String,
    /// The built-in's key (`amenbo_core::ops::automation_builtin`).
    pub(crate) key: String,
    /// The action the spot this step was opened from stands on, where it is still there.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) action_name: Option<String>,
    /// The task the built-in is about — absent on one that takes a task, until it has taken one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task: Option<AutomationRunTaskDto>,
    /// Whether it has been carried out. False while Amenbo is still at it.
    pub(crate) finished: bool,
    /// **Whether it is waiting for something to turn up** rather than being carried out — the built-in
    /// that takes a task, with none yet for it to take (`AMB-D-969`, `AMB-D-1130`).
    pub(crate) waiting: bool,
    /// **What it waits for**, as the filter a person answered it with reads — `task list --filter`'s
    /// words. Absent while it is not waiting. What would match is neither listed nor counted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) looks_for: Option<String>,
    /// **The way out it left through**, once it has been carried out — by the name its step declared
    /// it under. Absent while Amenbo is still at it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) exit_name: Option<String>,
    /// **When a built-in that holds its step open stops waiting** — the built-in that waits
    /// (`AMB-D-983`), as an RFC3339 instant. Absent on every other built-in, and once it has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) held_until: Option<String>,
    /// **The program a script step runs** (`AMB-D-1016`), by the full path its step was written
    /// with. Absent on a built-in: a step that carries it is a script's, drawn as its read-only
    /// terminal rather than a card, and not one Amenbo carries out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) program: Option<String>,
    /// **The arguments the script is run with**, as its step was written with them. Absent on a
    /// built-in, beside `program`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) args: Option<Vec<String>>,
    /// **Whether a person writes into its terminal** — a clean-room step that may wait for a person,
    /// while its agent runs (`AMB-D-1227`): what is sent from the box under the pane goes to the agent
    /// as its next message. Absent on every other step, whose terminal nobody writes into.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) typed: bool,
    /// **Whether the step is an agent's run in a clean room** (`AMB-D-1227`) — drawn through this card
    /// rather than as an agent's step, and still an AI's step: what the bar over its terminal badges it
    /// as. Absent on every other step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) clean_room: bool,
    /// **How long a script step is expected to take, in minutes** (`automation_action_step.expected_minutes`
    /// on the version the step was read from, or the default where it says none). Absent on a built-in, beside `program`: a
    /// script runs in a terminal whose silence is marked on its card (`app/src/talk/moving.ts`), and a
    /// built-in has no terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) expected_minutes: Option<i64>,
    /// **When the step was opened**, as an RFC3339 instant. Absent while it is about to be carried out
    /// and nothing is written for it yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) started_at: Option<String>,
}

/// **One step of a run, as its pane draws it.**
///
/// The terminal is already running when this is told: the host started it on the whole text core
/// composed, as the agent's opening prompt (`crate::pty::open_step`). What the pane is handed is
/// that terminal's session and what the row above it says.
#[derive(Serialize, TS, Clone)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationStepRunDto {
    /// The execution row this terminal is running under — what a report or a value hangs off.
    #[ts(type = "number")]
    pub(crate) run_step: i64,
    /// **The automation the run was launched from**, by its id — what the picture the step's box
    /// stands on is read from, to number the step as that picture numbers it.
    #[ts(type = "number")]
    pub(crate) automation: i64,
    /// **The spot on the picture this step was opened from**, by the placement's id — the row numbers
    /// the step with the number the picture's box carries (`AMB-T-5538`). Absent where the version the
    /// step was read from names no spot.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) placement: Option<i64>,
    /// **The automation the run was launched from**, by the name it holds now. It is what heads the
    /// row above the pane: a run's pane stands for the run, not for a place a person named
    /// (`app/src/talk/plate.ts`). Empty where the automation has since been deleted.
    pub(crate) automation_name: String,
    /// What the step is called, as the row above its pane says it (`app/src/talk/nameplate.ts`).
    pub(crate) name: String,
    /// **The action the spot this step was opened from stands on** (`AMB-D-949`). A launch opens a
    /// placement into one column of steps, so the step's own name no longer says which of the
    /// automation's spots a reader is watching — this is that half.
    ///
    /// Absent where the placement or its action has since been taken away, and then the row says the
    /// step alone rather than a name nothing answers to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) action_name: Option<String>,
    /// The task this stretch of the run is working, where it is on one. Absent until a step takes
    /// one — a run whose first step has not reported is on no task yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task: Option<AutomationRunTaskDto>,
    /// **The terminal the host started for this step** (`crate::pty::open_step`). The run's pane takes
    /// it up whenever it is drawn, and never starts one of its own for the step.
    pub(crate) session: String,
    pub(crate) agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) model: Option<String>,
    /// Where the terminal runs, resolved from the name the step holds — or, where it names none, the
    /// folder the project is bound to. Absent where there is neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) folder: Option<String>,
    /// Whether this step may stop and wait for a person (`automation_action_step.interactive`).
    pub(crate) interactive: bool,
    /// **How long the step is expected to take, in minutes** (`automation_action_step.expected_minutes` on
    /// the version the step was read from, or the default where it says none). A silence in the step's terminal twice this long is
    /// marked on its card (`app/src/talk/moving.ts`).
    #[ts(type = "number")]
    pub(crate) expected_minutes: i64,
    /// **When the step was opened**, as an RFC3339 instant (`automation_run_step.started_at`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) started_at: Option<String>,
}

/// **The task a run is working**, as the row above its pane says so (`app/src/talk/nameplate.ts`).
///
/// Both halves are the ledger's own — the reference a person types to reach the task, and the title
/// on it — because what a run's pane says about a task is never the agent's word for it
/// (`AMB-D-858`).
#[derive(Serialize, TS, Clone, PartialEq)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunTaskDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) r#ref: String,
    pub(crate) title: String,
    /// **Which task of the run this is**, counted from 1 (`automation_run_task.seq`). A run works one
    /// stretch per task, so this and not the step count says how many tasks in a reader is.
    #[ts(type = "number")]
    pub(crate) seq: i64,
}

/// **The task a failed round was filed as**, and who it was filed to
/// (`amenbo_core::ops::automation_stop`): a role, which works it by the AI, or a person.
#[derive(Serialize, TS, Clone, PartialEq)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunIncidentDto {
    #[ts(type = "number")]
    pub(crate) id: i64,
    pub(crate) r#ref: String,
    /// The task's title.
    pub(crate) title: String,
    /// The role it was filed to, by its id. Absent where it went to a person, and where the role has
    /// since been taken off the task.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role: Option<i64>,
    /// Whether it went to a person — the human assignee rather than a role.
    pub(crate) person: bool,
    /// **When the round failed**, RFC 3339 — the end its stretch was closed with as the task was filed
    /// (`amenbo_core::ops::automation_stop`). Absent where the stretch holds no end.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) at: Option<String>,
    /// **The seat the round failed in**, counted from 1 among its role's runs under way then, oldest
    /// first — the number the launch's pane gave it while it sat there, written on the round as it
    /// failed ([`amenbo_core::model::AutomationRunTask::seat`]). Absent for a run started in no launch,
    /// and for a round that failed before the seat was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) seat: Option<u32>,
}

/// **One launch as its pane draws it, read at once** ([`amenbo_core::ops::automation_run::launch_state`])
/// — the launch, the automation it is of, and every role of it with its seats and the tasks waiting for
/// it. One pane is drawn per launch.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchStateDto {
    #[ts(type = "number")]
    pub(crate) launch: i64,
    #[ts(type = "number")]
    pub(crate) project: i64,
    #[ts(type = "number")]
    pub(crate) automation: i64,
    /// The automation's name as it stands now.
    pub(crate) automation_name: String,
    /// **The automation's newest saved version** — the one each run under way takes up when it goes back to
    /// its start for its next round (`AMB-D-1236`). A run on an older version switches to it then.
    #[ts(type = "number")]
    pub(crate) version: i64,
    /// **Where the launch stands** — `paused` once every run under way in it has been asked to pause
    /// before its next task (`AMB-D-1019`). Read apart from each role's [`AutomationLaunchRoleStateDto::held`]:
    /// a paused launch takes no task in any role, held or not.
    #[ts(type = "\"running\" | \"paused\" | \"ended\"")]
    pub(crate) status: &'static str,
    /// The most a role's headcount may be set to for the launch (`AMB-D-1124`).
    pub(crate) max_headcount: u32,
    /// **The most runs that go at once in the launch**, across its roles (`AMB-D-1145`). Absent for no
    /// limit. Back at `defined_run_limit` once the launch has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) run_limit: Option<u32>,
    /// The run limit the newest saved version gives — what the next launch starts with. Absent for no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) defined_run_limit: Option<u32>,
    /// The most the run limit may be set to for the launch ([`amenbo_core::model::MAX_RUN_LIMIT`]).
    pub(crate) max_run_limit: u32,
    /// **Whether the launch ranks its roles** (`AMB-D-1267`): where the run limit holds the runs back, the
    /// role ranked higher takes the next. Each role's place is its [`AutomationLaunchRoleStateDto::priority`].
    /// Back at `defined_prioritized` once the launch has ended.
    pub(crate) prioritized: bool,
    /// Whether the newest saved version ranks the roles — what the next launch starts with.
    pub(crate) defined_prioritized: bool,
    /// **The ranking the newest saved version gives**: every role by id, once each, the top first.
    #[ts(type = "Array<number>")]
    pub(crate) defined_priority_order: Vec<i64>,
    /// How many runs of the automation are under way, in every role — the ones the run limit counts.
    /// 0 once the launch has ended.
    #[ts(type = "number")]
    pub(crate) under_way: usize,
    /// Every role the newest saved version holds, in the order they are defined in — those with no task
    /// under way or waiting among them.
    pub(crate) roles: Vec<AutomationLaunchRoleStateDto>,
    /// **What needs a person's hand now** — the stopped tasks first, then the runs waiting for a
    /// person. Drawn under the launch's heading, and not at all where it is empty.
    pub(crate) attention: Vec<AutomationLaunchAttentionDto>,
}

/// **One thing in a launch that needs a person's hand now**
/// ([`amenbo_core::ops::automation_run::LaunchAttention`]): a task stopped until the task its round's
/// failure was filed as closes, or a run standing on a step that waits for a person.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchAttentionDto {
    /// `stopped` for a stopped task, `awaits_person` for a run waiting for a person.
    #[ts(type = "\"stopped\" | \"awaits_person\"")]
    pub(crate) kind: &'static str,
    /// The task it is about, by its id. Absent only for a run waiting while on no task.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) task: Option<i64>,
    /// The task's reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_ref: Option<String>,
    /// The task's title.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) title: Option<String>,
    /// The role whose seat it is in — the failed round's role, or the waiting run's — by its id. Absent
    /// where it had none, and where the role has since been taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role: Option<i64>,
    /// The run whose round failed, or the run waiting, by its id.
    #[ts(type = "number")]
    pub(crate) run: i64,
    /// The round, by its id (`automation_run_task`). Absent for a run waiting while on no round.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) run_task: Option<i64>,
    /// The task the failure was filed as, by its id — what the stopped task waits on. Absent for a
    /// waiting run.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) incident: Option<i64>,
    /// That task's reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) incident_ref: Option<String>,
    /// The step the run waits on. Absent for a stopped task.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) step_name: Option<String>,
    /// Since when, as RFC 3339: when the round failed and was filed, or when the step was opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) since: Option<String>,
}

/// **One role of a launch** ([`amenbo_core::ops::automation_run::LaunchRoleState`]): what it is, how many
/// are in it, the runs in its seats, and the tasks waiting for it to take.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchRoleStateDto {
    #[ts(type = "number")]
    pub(crate) role: i64,
    pub(crate) name: String,
    /// The icon it is drawn with, by the name the GUI knows it under. Absent for none chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) icon: Option<String>,
    /// The headcount the newest saved version gives it — what the next launch starts with.
    pub(crate) defined: u32,
    /// The headcount this launch holds for it. `defined` once the launch has ended.
    pub(crate) headcount: u32,
    /// How many of its runs are under way, a paused one among them. None once the launch has ended.
    #[ts(type = "number")]
    pub(crate) under_way: usize,
    /// **How many seats are still to go** after the headcount was lowered on the launch: each goes as
    /// its run finishes its task.
    pub(crate) to_let_go: u32,
    /// **Whether the role is stopped taking tasks for the launch** — its runs finish the task they are
    /// on and take no new one.
    pub(crate) held: bool,
    /// **The runs in its seats**, oldest first — one card for each of [`Self::under_way`].
    pub(crate) runs: Vec<AutomationRunCardDto>,
    /// How many of its tasks are waiting to be taken — not started, ready, and matching the filter of
    /// the automation's "take a task" entry — or, for a role started by a trigger, how many of its pending
    /// starts are (`AMB-D-1259`). None where no round of it starts there.
    #[ts(type = "number")]
    pub(crate) waiting: usize,
    /// The first three of them, in the order the role takes them in.
    pub(crate) first_waiting: Vec<AutomationWaitingTaskDto>,
    /// **What keeps its tasks from being taken** (`AMB-D-999`) — the values still open before theirs and
    /// the rest of what stops them, with how many tasks each holds back. Read only where none of its
    /// tasks is waiting to be taken; absent there too when nothing is held back.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) held_back: Option<AutomationHeldBackDto>,
    /// **How many of its tasks wait for a person's hand** (`AMB-D-1144`), read whether or not one is
    /// waiting to be taken. Absent where none does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) awaits_person: Option<AutomationAwaitsPersonDto>,
    /// **It waits for the run limit** (`AMB-D-1145`): a task or a pending start waits for it and a seat of
    /// it is free, but the launch has as many runs under way as it lets go at once.
    pub(crate) at_run_limit: bool,
    /// **Its place in the launch's ranking** (`AMB-D-1267`), 1 the top, no two roles sharing one — given
    /// whether or not the launch ranks its roles ([`AutomationLaunchStateDto::prioritized`]).
    pub(crate) priority: u32,
}

/// **A role's tasks that move only once a person has done something**
/// ([`amenbo_core::ops::automation_run::AwaitsPerson`]) — a value to close or a decision to settle. Only
/// how many is given (`AMB-D-1155`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationAwaitsPersonDto {
    /// How many tasks, each counted once.
    #[ts(type = "number")]
    pub(crate) tasks: usize,
}

/// **One task, or one pending start, waiting for a role to take it**
/// ([`amenbo_core::ops::automation_run::WaitingWork`]) — a task with [`Self::task`] and
/// [`Self::task_ref`], a pending start of a role started by a trigger with [`Self::pending_start`] and
/// [`Self::trigger`] (`AMB-D-1259`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationWaitingTaskDto {
    /// The task, by its id. Absent for a pending start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) task: Option<i64>,
    /// The task's reference. Absent for a pending start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_ref: Option<String>,
    /// The pending start, by its id. Absent for a task.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) pending_start: Option<i64>,
    /// The name of the trigger that wrote the pending start. Absent for a task.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) trigger: Option<String>,
    /// The task's title, or the title the pending start hands on — blank where it hands on none.
    pub(crate) title: String,
    /// **The role it was passed on from**, by its id. Absent where no round passed it on, and where
    /// that round had no role or the role has since been taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) from_role: Option<i64>,
}

/// **One failed round's task waiting in a launch for the role it was filed to**
/// ([`amenbo_core::ops::automation_run::LaunchIncident`]) — what makes that role's card in the run's
/// pane read "an incident has reached it", with or without a round of the role under way. A role's
/// incidents counted are the number on its card.
#[derive(Serialize, TS, Clone, PartialEq)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationLaunchIncidentDto {
    /// The task the round was filed as, by its id.
    #[ts(type = "number")]
    pub(crate) task: i64,
    /// The task's reference.
    pub(crate) task_ref: String,
    /// The task's title.
    pub(crate) title: String,
    /// The role it was filed to, by its id.
    #[ts(type = "number")]
    pub(crate) role: i64,
    /// The role of the round that failed, by its id — where the line to `role` is drawn from. Absent
    /// where the round had none, and where it has since been taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) from_role: Option<i64>,
    /// The run whose round failed, by its id.
    #[ts(type = "number")]
    pub(crate) run: i64,
    /// The round that failed, by its id (`automation_run_task`).
    #[ts(type = "number")]
    pub(crate) run_task: i64,
    /// When the round failed and was filed, as RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) filed_at: Option<String>,
}

/// **One task a round of a run passed to another role** — the role of the round that filed it, the
/// role it was filed under, and the task ([`amenbo_core::ops::automation_run::RunPass`]). What the
/// run's pane writes under the seat of the round that passed it, as the role it went to.
#[derive(Serialize, TS, Clone, PartialEq)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunPassDto {
    /// The role of the round that passed it, by its id. Absent where that role has since been taken
    /// out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) from_role: Option<i64>,
    /// The role it was filed under, by its id. Absent where that role has since been taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) to_role: Option<i64>,
    /// The task, by its id. Absent where it has since been deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) task: Option<i64>,
    /// The task's reference. Absent where it has since been deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_ref: Option<String>,
    /// The task's title. Absent where it has since been deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task_title: Option<String>,
    /// **Passed by the round the run is in now** — what the run's pane writes under that round's seat as
    /// "→ role". Absent for a task an earlier round passed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) current: bool,
}

/// **One thing standing in the way of a launch**, as core named it
/// ([`amenbo_core::ops::automation_run::Unmet`]) — written in the shape a refusal's own reasons travel
/// in (`CmdErrorPart`): the code naming the sentence, the values it is built from, and the English it
/// falls back to.
///
/// **The same shape because it is the same sentence.** This list is drawn before anybody presses; the
/// press answers with that list again where the machine changed in between, and it comes back as a
/// refusal's parts. Written in two shapes they would be two sets of words to keep in step, in nineteen
/// languages each — which they were, and which drifted the moment one of them was reworded
/// (`AMB-T-5287`). One shape means one dictionary entry per reason, and the front end writes both from
/// it (`app/src/core/i18n`).
///
/// `message_en` keeps its snake spelling where the rest of this file is camel, because the shape it
/// matches is the error contract's and not this file's — a front end holding one of these beside a
/// refusal's part must not have to tell them apart.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
pub struct AutomationLaunchBlockDto {
    /// The code naming this one sentence ([`amenbo_core::ops::automation_run::Unmet::code`]).
    pub(crate) code: String,
    /// The English sentence, for a reason whose code the front end holds no template for.
    pub(crate) message_en: String,
    /// The values the sentence is built from, under the names its template interpolates them by —
    /// `step`, `exit`, `port`, `cfg`, `agent`, `model`. Empty for a reason about the automation as a
    /// whole.
    ///
    /// Beside them, `builtin` is the key of the built-in `step` came from and `to_builtin` the one `to`
    /// came from (`AMB-D-964`): a built-in's names are the store's Japanese, and the front end writes
    /// them in the screen's language from the key (`app/src/core/i18n`'s `errSentence`).
    ///
    /// `placement` is the id of the placement the reason is about, where it is about one — every reason
    /// but the ones about the automation as a whole. A name cannot say which box a reason belongs to when
    /// the same action is placed twice; the id can, so a screen can open that box.
    pub(crate) fields: std::collections::BTreeMap<String, String>,
}

/// **One page of the "history" tab** — the runs that are over and need nobody (`AMB-D-955`).
#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
pub struct AutomationRunHistoryDto {
    /// The runs on this page, newest first.
    pub(crate) runs: Vec<AutomationRunCardDto>,
    /// How many runs the whole history holds under the narrowing asked for — the "of 115" in
    /// "21–40 of 115".
    #[ts(type = "number")]
    pub(crate) total: usize,
    /// How many runs a page holds. The screen counts pages with it rather than keeping its own.
    #[ts(type = "number")]
    pub(crate) page_size: usize,
    /// **How many runs each ending holds** in the same project, whichever one the page was
    /// narrowed to — the number each narrowing's chip carries, so an ending with none says 0
    /// before it is pressed.
    pub(crate) by_ending: AutomationRunEndingsDto,
}

/// How many runs of the history ended each way.
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
pub struct AutomationRunEndingsDto {
    #[ts(type = "number")]
    pub(crate) completed: usize,
    #[ts(type = "number")]
    pub(crate) failed: usize,
    #[ts(type = "number")]
    pub(crate) canceled: usize,
}

// ───────────────────────── automation: what is under way ─────────────────────────

/// **One run in the "running" tab** — what is going on right now, on one line.
///
/// It crosses projects, so it names the project each run is in: a run holds a terminal on this
/// machine, and this machine is not divided up per project. This tab is the one place a reader sees
/// everything that is under way at once.
///
/// **The name each row is read by is the automation's, not the run's.** A run has no name — what a
/// person recognises is the automation they started and the task it is on.
///
/// **The "history" tab's rows are read off the run's row and its rounds' rows alone.** There the
/// step, its action and spot, how far in, the way out, the version, and the steps that kept their
/// report off a closed task are left empty: what an ended run did step by step is read in its log
/// (`automation run-show`).
#[derive(Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/bindings.ts")]
#[serde(rename_all = "camelCase")]
pub struct AutomationRunCardDto {
    #[ts(type = "number")]
    pub(crate) run: i64,
    /// The project it was launched from — which project's panes its terminal stands among, and what
    /// the row says it is about.
    #[ts(type = "number")]
    pub(crate) project: i64,
    pub(crate) project_name: String,
    #[ts(type = "number")]
    pub(crate) automation: i64,
    /// **The launch it was started in** ([`amenbo_core::model::AutomationLaunch`]) — the runs of one
    /// press that go side by side, by its id. Absent on a run written before launches were kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) launch: Option<i64>,
    /// What the automation is called now. Empty where the automation has since been deleted.
    pub(crate) automation_name: String,
    /// Where the run stands (`AMB-D-955`). The "running" tab draws the first three — what is going,
    /// and a failure nobody has acknowledged — and the "history" tab the last three.
    #[ts(type = "\"running\" | \"paused\" | \"completed\" | \"failed\" | \"canceled\"")]
    pub(crate) status: &'static str,
    /// When it began, as RFC 3339. Absent only on a run written by a build that could leave one waiting.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) started_at: Option<String>,
    /// When it ended, as RFC 3339. Absent while it is going.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) ended_at: Option<String>,
    /// Whether a pause has been asked for and the action under way has not ended yet. The run is
    /// still `running` — this is the gap between the button and the pause
    /// ([`amenbo_core::ops::automation_stop::pause`]).
    pub(crate) pause_requested: bool,
    /// Whether it has been asked to pause before it takes its next task, and has not yet (`AMB-D-1019`).
    /// Still `running` — the gap between the ask and the pause
    /// ([`amenbo_core::ops::automation_stop::pause_run_before_next_task`]).
    pub(crate) pause_before_next_task: bool,
    /// **Whether asking it would do anything** — `running`, and asked for neither pause yet
    /// ([`amenbo_core::ops::automation_stop::pauses_before_next_task`]).
    pub(crate) pausable_before_next_task: bool,
    /// **Whether it stands before a built-in that is waiting** for something to turn up — still
    /// `running`, with nothing under way (`AMB-D-969`).
    pub(crate) waiting: bool,
    /// **Whether it stands before an action that takes one run at a time, waiting for room** — still
    /// `running`, with nothing under way, while another run is inside that action or came to it first
    /// ([`amenbo_core::ops::automation_run::waits_for_room`]). Never at once with [`Self::waiting`].
    pub(crate) waits_for_room: bool,
    #[ts(type = "\"crashed\" | \"max_times\" | \"no_agent\" | \"no_input\" | \"no_way_on\" | \"halted\" | \"left_task_open\" | \"failed_check\" | null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) stopped_reason: Option<&'static str>,
    /// **The saved version of the automation the run points at** (`AMB-D-1219`) — what it goes on
    /// from, and what it last moved to at its entry (`AMB-D-1015`); for an ended run, the one it ended
    /// on. The step it is on may still be on an earlier one, where the run has just moved on at its
    /// entry. Absent only on a run that had ended before runs pointed at a version (v154).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) version: Option<i64>,
    /// The step it is on, or the last one it ran. Absent before the first step has opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) step_name: Option<String>,
    /// **The step under way now may stop and wait for a person**, as the version it was read from
    /// says (`automation_action_step.interactive`) — what the run's pane marks the seat by. Whether it is
    /// waiting is not read (`AMB-D-858`). Absent where the run is not running, where its last step has
    /// ended, and where that step says no such thing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) interactive: bool,
    /// **Who carries that step out** — an agent (`ai`), a program (`script`, `AMB-D-1016`) or Amenbo
    /// itself (`builtin`, `AMB-D-964`), as the version it was read from says: what the seat's row
    /// badges the step with. Absent before the first step has opened.
    #[ts(type = "\"ai\" | \"script\" | \"builtin\" | null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) step_by: Option<&'static str>,
    /// **Whether that step's agent is run in a clean room** (`AMB-D-1227`), as the version it was read
    /// from says. Absent where it is not, and before the first step has opened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) clean_room: bool,
    /// **The built-in that step is**, by its key (`AMB-D-964`) — what the row turns its words into the
    /// screen's language by. Absent for an agent's step, and before the first step has opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) builtin: Option<String>,
    /// **The action that step's spot stands on** — [`AutomationStepRunDto::action_name`], on the row
    /// rather than over the pane. Absent for the same two reasons: no step has opened yet, or the
    /// spot it was opened from is no longer on the picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) action_name: Option<String>,
    /// **The spot on the picture that step was opened from**, by the placement's id — what the row
    /// numbers the step with, the number the picture's box carries. Absent before the first step has
    /// opened. A spot taken off the picture since still has its id here; it is the picture that no
    /// longer has a box to number it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) placement: Option<i64>,
    /// How many steps it has opened so far, the step it is on included — the "how far in is this"
    /// a reader asks of a run they are not watching.
    #[ts(type = "number")]
    pub(crate) steps_done: usize,
    /// **The way out the last step left through**, by the name the version it was read from declares it under.
    /// Absent while that step is still under way, and where it ended
    /// without leaving by one — a program that exited before it reported. On a failure it is the
    /// half of "where did it fail" the step's name does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) exit_name: Option<String>,
    /// The task it is working, where it is on one. A run walks a stretch per task
    /// ([`amenbo_core::model::AutomationRunTask`]), and this is the one it is in now — the same
    /// shape the row over its pane says it in.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) task: Option<AutomationRunTaskDto>,
    /// **The role the stretch it is in now is worked under**, by its id
    /// ([`amenbo_core::model::AutomationRunTask::role_id`]) — which role's card the run's pane draws.
    /// Absent where the automation defines no role, before the stretch has taken its task, and where
    /// the role has since been taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) role: Option<i64>,
    /// When the stretch it is in now began, as RFC 3339 — what the time on that role's card is counted
    /// from. Absent before the run has begun one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) role_started_at: Option<String>,
    /// **The task the round it is in now was filed as**, where that round failed
    /// ([`amenbo_core::model::AutomationRunTask::incident_task_id`]) — what the line under the run's
    /// pane names. Absent where the round has not failed, and where its task was closed by then, which
    /// files nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) incident: Option<AutomationRunIncidentDto>,
    /// **The tasks its rounds passed to another role**, in the order they were filed
    /// ([`amenbo_core::ops::automation_run::passes_of_run`]). Empty where no round passed one.
    pub(crate) passes: Vec<AutomationRunPassDto>,
    /// **The steps whose report was kept off the task**, by name, in the order they ran: each was
    /// built to carry its report onto the task, and the task was closed by then (`AMB-D-963`). Empty
    /// where every report went where it was owed.
    pub(crate) report_withheld: Vec<String>,
    /// **Whether somebody has said they saw the failure** — what moves a failed run off the
    /// "running" tab and onto the "history" one. Only a failure is ever acknowledged, so it is false
    /// on every other state.
    pub(crate) acknowledged: bool,
    /// **Who said it** — `human` or `ai`, since a person's AI may say it for them (`AMB-D-989`).
    /// Absent where nobody has.
    #[ts(type = "\"human\" | \"ai\" | null")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) acknowledged_by: Option<&'static str>,
    /// **What the last step left to be read** — what a script printed once it ended (`AMB-D-1016`), or
    /// the screen an agent's step had as it failed the run — kept on the step
    /// ([`amenbo_core::model::AutomationRunStep::output_tail`]), for the run's pane to show once the
    /// terminal it ran on is gone. Read only for the panes ([`crate::automation::automation_run_cards`],
    /// [`crate::automation::automation_run_of_incident`]); absent on the tabs' rows, and on every other
    /// step.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(crate) output_tail: Option<String>,
    /// **What the program of that last step exited with**, kept beside its screen where an agent's step
    /// failed the run by its program ending on its own
    /// ([`amenbo_core::model::AutomationRunStep::exit_code`]) — what the kept screen says its program
    /// ended with. Read where [`Self::output_tail`] is; absent everywhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub(crate) exit_code: Option<i64>,
}
