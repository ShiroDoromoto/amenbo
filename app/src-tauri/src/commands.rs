//! GUI ↔ core wiring. Every command opens the store, reads or writes, and drops it right away
//! (open-per-action). The lock is held for an instant only, so the CLI can touch the same store
//! concurrently. The shapes the answers take are declared in [`crate::dto`]; the shaping into them
//! — reading the store and filling one in — is here, in the command layer, beside the wiring that
//! needs it.

use crate::dto::*;
use crate::error::CmdError;
use amenbo_core::model::{ActorKind, DimensionCardinality, DimensionRole, Priority, TaskStatus};
use amenbo_core::time::Timestamp;
use amenbo_core::{query, Store};
use chrono::NaiveDate;

/// Fail with the reason if the startup migration ([`crate::migrate::run`]) is **still running** or
/// has **failed**. A store mid-migration sits between versions, and a failed migration is rolled
/// back whole — the store is intact but stuck at the old version, and nobody knows what this build
/// would do if it read that. So every path that opens the store comes through here and shows the
/// reason instead of the data — **a new command that opens the store must go through here**
/// (automatic via `open_store` / `open_store_read` / `with_store_read`).
fn ensure_migrated() -> Result<(), CmdError> {
    crate::migrate::gate()
}

/// Open the store for writing. There is exactly one store, so the target is always `resolve()`
/// (**directory-independent** — the GUI process has no `.amenbo` of its own).
///
/// The long-lived connections this process holds — this one's and the automation watch's — are let go
/// of first when they have been orphaned ([`release_orphaned_watch`],
/// [`crate::automation_watch::release_orphaned`]) — held on to, one would fail this write and every
/// write after it.
pub(crate) fn open_store() -> Result<Store, CmdError> {
    ensure_migrated()?;
    release_orphaned_watch();
    crate::automation_watch::release_orphaned();
    Store::open_at(amenbo_core::config::Paths::resolve()?).map_err(CmdError::from)
}

/// Lightweight read-only open: the same store as `open_store`, opened through the persistent
/// engine's back-projection instead of paying for a full hydrate (`Store::open_read_at`).
/// **Read commands only** — never call a write on the `Store` it hands back. Falls back to a full
/// open internally if the engine has not been primed yet.
pub(crate) fn open_store_read() -> Result<Store, CmdError> {
    ensure_migrated()?;
    Store::open_read_at(amenbo_core::config::Paths::resolve()?).map_err(CmdError::from)
}

/// Write side. Opens the store and hands out `&mut Store` to mutate (the write wrappers commit
/// per operation).
/// **Projection (build_snapshot) is done separately, after the lock is released** — it reopens the
/// same store, so projecting in here would collide re-entrantly with our own lock.
///
/// This is also the GUI's dispatch seam (`AMB-D-367`): mutating commands come through here, so the
/// observation dispatcher is driven here — once, after the mutation committed, on the store that is still
/// open ([`crate::delivery`]). It drains from the store's own cursor, shared with the CLI
/// (`AMB-D-380`), so there is nothing to start first. A command that errored rolled its mutation back and
/// has nothing to dispatch. The automation run's own writes (`crate::automation`) open the store
/// themselves and call the same drive after they commit.
pub(crate) fn with_store_mut<T>(
    f: impl FnOnce(&mut Store) -> Result<T, CmdError>,
) -> Result<T, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("store.write");
    let mut store = open_store()?;
    let out = f(&mut store);
    if out.is_ok() {
        crate::delivery::drive(&store);
    }
    drop(store);
    out
}

/// The read entry point. If there is no store yet (store file not created), nothing is opened and
/// `f` is never called — the GUI draws an empty state (we do not silently genesis one). Lightweight
/// read-only open (`Store::open_read_at`).
fn with_store_read(f: impl FnOnce(&Store) -> Result<(), CmdError>) -> Result<(), CmdError> {
    ensure_migrated()?;
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_some() || paths.store_file.exists() {
        let store = Store::open_read_at(paths)?;
        f(&store)?;
    }
    Ok(())
}

/// Value-returning flavour of [`with_store_read`]: `None` when there is no store.
fn find_in_store<T>(
    f: impl FnOnce(&Store) -> Result<Option<T>, CmdError>,
) -> Result<Option<T>, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_some() || paths.store_file.exists() {
        let store = Store::open_read_at(paths)?;
        return f(&store);
    }
    Ok(None)
}

/// The store-internal doctor's findings, computed by the first snapshot of this process and reused by
/// every snapshot after it. See [`StartupHealthDto::absorb`].
static STARTUP_DOCTOR: std::sync::OnceLock<Vec<DoctorIssueDto>> = std::sync::OnceLock::new();

impl StartupHealthDto {
    /// Absorb the startup integrity check of an opened store. **No open computes it** — neither the
    /// read open (`open_read_at`) nor the write one (`AMB-D-857`) — because the doctor pass is
    /// O(total) and per-click reads have to stay inside their budget. Nor does every snapshot: the
    /// snapshot is rebuilt on every store-changed tick, and a cold page cache makes one doctor pass
    /// cost about a second. So it runs **once per process**, on the first snapshot that finds a store,
    /// and every later snapshot carries those same issues, keeping the health banner as it was.
    /// A failed pass is not remembered, so the next snapshot tries again. Does nothing when the
    /// startup integrity check is disabled.
    fn absorb(&mut self, store: &Store) {
        if !store.config.startup_integrity_check {
            return;
        }
        let issues = match STARTUP_DOCTOR.get() {
            Some(issues) => issues,
            None => {
                let Ok(health) = store.compute_startup_health() else { return };
                STARTUP_DOCTOR
                    .get_or_init(|| health.doctor.issues.iter().map(DoctorIssueDto::from).collect())
            }
        };
        self.issues.extend(issues.iter().cloned());
    }
}

impl VersionStatusDto {
    /// Absorb this store's version state. `update_available` is raised when `upstream` (the
    /// published latest.json) names a version newer than the one running. `None` — update checking
    /// disabled, not fetched, or the fetch failed — means no update.
    fn absorb(&mut self, store: &Store, upstream: Option<&amenbo_core::update_check::LatestRelease>) {
        let vs = store.version_status().with_upstream(upstream);
        if self.app_version.is_empty() {
            self.app_version = vs.app_version.to_string();
        }
        if vs.update_available {
            self.update_available = true;
            if self.newer_version.is_none() {
                self.newer_version = vs.newer_version;
            }
        }
    }
}

/// Shape a facet (human / ai) into the GUI's [`ActorDto`]. A single local store has two facets —
/// "me (the human)" and "my AI" — and both belong to the same one person: me. `kind` separates human
/// from ai, and the display name is looked up in config (`human_name`/`ai_name`) — the read-model
/// carries no names. An [`ActorDto`] used as a label (assignee, author) gets no face: the roster is
/// the only thing that supplies avatars from config.
fn facet_actor(config: &amenbo_core::config::Config, kind: Option<ActorKind>) -> ActorDto {
    let kind = kind.unwrap_or(ActorKind::Human);
    let name = match kind {
        ActorKind::Ai => config.ai_display_name(),
        ActorKind::Human => config.human_display_name(),
    };
    ActorDto { name, kind: kind.as_str(), avatar: None }
}

/// Take a system event apart into the kind that names a sentence template and the values that fill
/// it, leaving the sentence itself to the GUI's dictionary (`eventText` in app/src/core/i18n). A
/// kind carries only the fields its own template asks for, so everything else stays absent; a kind
/// this build does not know keeps its name and reaches the reader through the generic template.
fn event_dto(ev: &serde_json::Value) -> EventDto {
    let kind = ev
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or("event")
        .to_string();
    let str_field = |field: &str| ev.get(field).and_then(|x| x.as_str()).map(str::to_string);
    let count = |field: &str| ev.get(field).and_then(|x| x.as_u64()).unwrap_or(0);
    let mut dto = EventDto { kind, status: None, to_kind: None, tasks: None, decisions: None };
    match dto.kind.as_str() {
        "task.status_changed" => dto.status = str_field("new"),
        // Absent `to_kind` is itself the answer here: the assignee was taken away.
        "task.assigned" => dto.to_kind = str_field("to_kind"),
        "project.deleted" => {
            dto.tasks = Some(count("tasks"));
            dto.decisions = Some(count("decisions"));
        }
        _ => {}
    }
    dto
}

/// Build a [`TaskCardDto`] from a read-model [`amenbo_core::store_engine::read::TaskCardRow`].
/// This is the card path: the row already carries the resolved project names, the actors' facets,
/// the open blockers and the comment count, read for the whole page at once. Actors are facet
/// one — the display name comes from `config` (`human_name`/`ai_name`). The top-level project id
/// comes from the placement.
fn task_card_from_row(store: &Store, row: amenbo_core::store_engine::read::TaskCardRow) -> TaskCardDto {
    let config = &store.config;
    let card_kind = |a: &amenbo_core::store_engine::read::CardActor| a.kind.as_deref().and_then(ActorKind::parse);

    let project_id = row.placement.as_ref().map(|p| p.project_id);

    let placement_dto = row.placement.as_ref().map(|p| PlacementDto {
        project: ProjectRefDto {
            id: p.project_id,
            name: p.project_name.clone().unwrap_or_default(),
        },
    });

    let assignee = row.assignee.as_ref().map(|a| facet_actor(config, card_kind(a)));
    let created_by = row.created_by.as_ref().map(|a| facet_actor(config, card_kind(a)));

    // The start is read through core's own predicate, so the card cannot drift from what the reserve
    // enforces — the GUI must not call a task startable that `task status` would refuse.
    let (today, now) = (amenbo_core::time::today(), Timestamp::now());
    let not_started_until = amenbo_core::view::not_started_until(row.start, today, now);
    // Core's own predicate rather than a fourth restatement of it: `ready` on a card and `ready` at the
    // reserve are the same question, and the only way they cannot drift is by being one call.
    let ready = amenbo_core::view::is_ready(
        !row.blocked_by.is_empty(),
        !row.blocked_by_decisions.is_empty(),
        row.start,
        today,
        now,
        row.draft,
        !row.waiting_on_values.is_empty(),
    );
    let waiting_on_values: Vec<WaitingOnValueDto> = row
        .waiting_on_values
        .into_iter()
        .map(|w| WaitingOnValueDto { dimension_id: w.dimension_id, axis: w.axis, value: w.value })
        .collect();
    let dimension_values: Vec<TaskDimensionAssignmentDto> = row
        .dimension_values
        .into_iter()
        .map(|(dimension_id, value_id)| TaskDimensionAssignmentDto { dimension_id, value_id })
        .collect();
    let blocked_by: Vec<LinkedTaskRefDto> = row
        .blocked_by
        .into_iter()
        .map(|b| LinkedTaskRefDto {
            r#ref: Some(amenbo_core::idref::task(b.id)),
            id: b.id,
            name: b.title,
            status: b.status,
        })
        .collect();

    let linked_decisions: Vec<DecisionRefDto> = row
        .linked_decisions
        .into_iter()
        .map(|r| DecisionRefDto { id: r.id, name: r.name, r#ref: r.display_ref })
        .collect();
    let blocked_by_decisions: Vec<DecisionRefDto> = row
        .blocked_by_decisions
        .into_iter()
        .map(|r| DecisionRefDto { id: r.id, name: r.name, r#ref: r.display_ref })
        .collect();

    let status = TaskStatus::parse(&row.status).unwrap_or_default();
    let premise_change = premise_change_dto(store, row.id, status);

    TaskCardDto {
        r#ref: amenbo_core::idref::task(row.id),
        id: row.id,
        title: row.title,
        notes: row.notes,
        project_id,
        status: status.as_str(),
        assignee,
        role_id: row.role_id,
        priority: row.priority.as_deref().and_then(Priority::parse).map(|p| p.as_str()),
        due: row.due.map(ScheduleDto::from),
        start: row.start.map(ScheduleDto::from),
        completed_at: row
            .completed_at
            .as_deref()
            .and_then(amenbo_core::time::Timestamp::parse_rfc3339)
            .map(|ts| ts.to_rfc3339_z()),
        comments: row.num_comments,
        ready,
        blocked_by,
        placement: placement_dto,
        created_by,
        linked_decisions,
        blocked_by_decisions,
        not_started_until: not_started_until.map(ScheduleDto::from),
        draft: row.draft,
        waiting_on_values,
        dimension_values,
        premise_change,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

/// The holder-side premise-change surface for a card (`AMB-D-366`): premises pinned on after the task was
/// reserved. Only an `in_progress` task carries the reservation at risk, so the read runs for that status
/// alone; every other status yields `None` without touching the store. A read error also yields `None` —
/// this is additive context, never a reason to fail the card — as does an in_progress task whose premises
/// have not shifted, so the field is `Some` exactly when the surface should draw.
fn premise_change_dto(store: &Store, task_id: i64, status: TaskStatus) -> Option<PremiseChangeDto> {
    if status != TaskStatus::InProgress {
        return None;
    }
    let change = store.premise_change_since(task_id).ok()?;
    if !change.any() {
        return None;
    }
    let decisions = |refs: Vec<amenbo_core::view::DecisionRef>| -> Vec<DecisionRefDto> {
        refs.into_iter()
            .map(|d| DecisionRefDto {
                r#ref: Some(amenbo_core::idref::decision(d.id)),
                id: d.id,
                name: d.name,
            })
            .collect()
    };
    Some(PremiseChangeDto {
        added_blockers: change
            .added_blockers
            .into_iter()
            .map(|b| TaskRefDto { id: b.id, name: b.name })
            .collect(),
        added_decisions: decisions(change.added_decisions),
        reopened_decisions: decisions(change.reopened_decisions),
        reopened_values: change
            .reopened_values
            .into_iter()
            .map(|w| WaitingOnValueDto { dimension_id: w.dimension_id, axis: w.axis, value: w.value })
            .collect(),
    })
}

/// Scratch accumulator for building the snapshot projection.
#[derive(Default)]
struct Acc {
    projects: Vec<ProjectDto>,
    activity: Vec<ActivityItemDto>,
}

/// Build a GUI [`DecisionDto`] from a read-model [`amenbo_core::store_engine::read::DecisionCardRow`] (the
/// decision twin of [`task_card_from_row`]). The row already carries every cross-ref's `D-n`/`#n`, so
/// the card costs one query and no scan of the decisions or the tasks. Timestamps are re-normalized
/// through `Timestamp` so the rendered rfc3339 is the one shape the GUI ever sees.
fn decision_card_from_row(row: amenbo_core::store_engine::read::DecisionCardRow) -> DecisionDto {
    use amenbo_core::time::Timestamp;
    let to_ref = |r: amenbo_core::store_engine::read::DecisionCardRef| DecisionRefDto {
        id: r.id,
        name: r.name,
        r#ref: r.display_ref,
    };
    let plain_ref = |r: amenbo_core::view::Ref| PlainRefDto { id: r.id, name: r.name };
    DecisionDto {
        r#ref: amenbo_core::idref::decision(row.id),
        id: row.id,
        title: row.title,
        body: row.body,
        status: row.status,
        draft: row.draft,
        project: row.project.map(|p| ProjectRefDto { id: p.id, name: p.name }),
        supersedes: row.supersedes.into_iter().map(to_ref).collect(),
        superseded_by: row.superseded_by.into_iter().map(to_ref).collect(),
        amends: row.amends.into_iter().map(to_ref).collect(),
        amended_by: row.amended_by.into_iter().map(to_ref).collect(),
        builds_on: row
            .builds_on
            .into_iter()
            .map(|p| PremiseRefDto {
                id: p.decision.id,
                name: p.decision.name,
                r#ref: p.decision.display_ref,
                superseded_by: p.superseded_by,
            })
            .collect(),
        built_on_by: row.built_on_by.into_iter().map(to_ref).collect(),
        decided_at: row
            .decided_at
            .as_deref()
            .and_then(Timestamp::parse_rfc3339)
            .map(|t| t.to_rfc3339_z()),
        decided_by: row.decided_by.map(plain_ref),
        linked_tasks: row
            .linked_tasks
            .into_iter()
            .map(|t| LinkedTaskRefDto {
                id: t.task.id,
                // A linked task is always live, so its title is always present — the `Option` on the
                // shared `DecisionCardRef` is only there for dangling decision edges, never for tasks.
                name: t.task.name.unwrap_or_default(),
                r#ref: t.task.display_ref,
                status: t.status,
            })
            .collect(),
        created_at: Timestamp::parse_rfc3339(&row.created_at).unwrap_or_default().to_rfc3339_z(),
        updated_at: Timestamp::parse_rfc3339(&row.updated_at).unwrap_or_default().to_rfc3339_z(),
    }
}

/// Build the store's projection into `acc` (projects + activity).
fn collect_store(store: &Store, acc: &mut Acc) -> Result<(), CmdError> {
    use amenbo_core::store_engine;

    let read_model = store.read_model();
    let conn = read_model.conn();

    let project_rows = store_engine::read::project_overview(conn, store.reach())?;
    for p in &project_rows {
        let dimensions: Vec<DimensionDto> = p
            .dimensions
            .iter()
            .map(|d| DimensionDto {
                id: d.id,
                name: d.name.clone(),
                slug: d.slug.clone(),
                notes: d.notes.clone(),
                cardinality: d.cardinality.clone(),
                role: d.role.clone(),
                ordered: d.ordered,
                show_on_card: d.show_on_card,
                required: d.required,
                applies_to: d.applies_to.clone(),
                sequential: d.sequential,
                values: d
                    .values
                    .iter()
                    .map(|v| DimensionValueDto {
                        id: v.id,
                        name: v.name.clone(),
                        slug: v.slug.clone(),
                        start_on: v.start_on.map(|d| d.to_string()),
                        end_on: v.end_on.map(|d| d.to_string()),
                        closed: v.closed,
                    })
                    .collect(),
            })
            .collect();
        acc.projects.push(ProjectDto {
            id: p.id,
            name: p.name.clone(),
            color: p.color.clone().unwrap_or_else(|| "#9aa7b2".to_string()),
            icon: p.icon.clone(),
            view: p.default_view.clone(),
            open_count: p.open_count,
            dimensions,
        });
    }

    let items = amenbo_core::activity::page(
        &amenbo_core::activity::Ledger::open(&store.paths.activity_file),
        conn,
        &amenbo_core::activity::Filter { limit: Some(100), ..Default::default() },
    )?;
    acc.activity.extend(items.into_iter().map(|it| activity_dto(it, &store.config)));
    Ok(())
}

/// The store's activity (the latest `limit` items, newest first), shaped into DTOs. This is what
/// `activity_page` reaches back with, over the same path as `collect_store`'s default read of 100
/// (the file ledger merged with `task_comment`).
fn store_activity_dtos(store: &Store, limit: usize) -> Result<Vec<ActivityItemDto>, CmdError> {
    let read_model = store.read_model();
    let items = amenbo_core::activity::page(
        &amenbo_core::activity::Ledger::open(&store.paths.activity_file),
        read_model.conn(),
        &amenbo_core::activity::Filter { limit: Some(limit), ..Default::default() },
    )?;
    Ok(items.into_iter().map(|it| activity_dto(it, &store.config)).collect())
}

/// Assemble the read data for every screen into one sheet. **Directory-independent**: what it opens
/// is the single store in this machine's app-data. If there is no store yet it returns an **empty
/// snapshot** (we never quietly create a default empty store — the empty state is explicit).
fn build_snapshot() -> Result<Snapshot, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("build_snapshot");
    // First, before any row is read: see `Snapshot::signature` for why it may not come later.
    let signature = store_signature_parts();
    let mut acc = Acc::default();

    let paths = amenbo_core::config::Paths::resolve().ok();
    let config = paths
        .as_ref()
        .map(|p| amenbo_core::config::Config::load(&p.config_file))
        .unwrap_or_default();
    let language = config.language.clone();
    let date_locale = config.date_locale.clone();

    let upstream = upstream_release(config.update_check, false);

    let mut startup_health = StartupHealthDto::default();
    let mut version_status = VersionStatusDto::default();
    with_store_read(|store| {
        startup_health.absorb(store);
        version_status.absorb(store, upstream.as_ref());
        collect_store(store, &mut acc)
    })?;

    Ok(Snapshot {
        language,
        date_locale,
        roster: config
            .roster()
            .into_iter()
            .map(|(kind, name)| ActorDto {
                name,
                kind: kind.as_str(),
                avatar: config.avatar_for(kind),
            })
            .collect(),
        projects: acc.projects,
        activity: acc.activity,
        startup_health,
        version_status,
        perf_log: config.perf_log.map(|p| p.as_config_str().to_string()),
        update_check: config.update_check,
        autostart: config.autostart,
        tick_consent: config.tick_consent.map(|c| c.as_str().to_string()),
        tick_removal_leaves_a_row: amenbo_core::tick::removal_leaves_a_row(),
        default_view: config.default_view.as_str().to_string(),
        signature,
    })
}

/// Return the read data for every screen in one sheet (the seam in adapter.ts receives it).
#[tauri::command]
pub fn snapshot() -> Result<Snapshot, CmdError> {
    let snap = build_snapshot()?;
    log::info!(
        "snapshot: projects={} activity={}",
        snap.projects.len(),
        snap.activity.len(),
    );
    Ok(snap)
}

impl WriteAck {
    pub(crate) fn new(scopes: &[&'static str]) -> WriteAck {
        WriteAck { scopes: scopes.to_vec(), ..Default::default() }
    }
    fn task(mut self, id: i64) -> WriteAck {
        self.tasks.push(id);
        self
    }
    fn decision(mut self, id: i64) -> WriteAck {
        self.decisions.push(id);
        self
    }
    /// Name the automation a write made, so the screen that pressed it can open it
    /// ([`crate::dto::WriteAck::automations`]).
    pub(crate) fn automation(mut self, id: i64) -> WriteAck {
        self.automations.push(id);
        self
    }
    /// Name the library action a write made, so the screen that pressed it can open it
    /// ([`crate::dto::WriteAck::actions`]).
    pub(crate) fn action(mut self, id: i64) -> WriteAck {
        self.actions.push(id);
        self
    }
    /// Name a placement the write put on for the reader rather than picked by them, where there is one
    /// ([`crate::dto::WriteAck::placements`]).
    pub(crate) fn placed(mut self, closer: Option<&amenbo_core::model::AutomationPlacement>) -> WriteAck {
        self.placements.extend(closer.map(|one| one.id));
        self
    }
}

/// The store file being watched (there is only one store). `None` when the path cannot be resolved.
/// Kept in one place so the watcher (change detection) and `store_signature` (deduping our own
/// writes) look at the same file.
fn store_file() -> Option<std::path::PathBuf> {
    amenbo_core::config::Paths::resolve().ok().map(|p| p.store_file)
}

/// The config file (`config.json`), which sits in the same directory as the store and so is already
/// covered by the watcher. It is a leg of the signature — see [`store_signature_parts`].
fn config_file() -> Option<std::path::PathBuf> {
    amenbo_core::config::Paths::resolve().ok().map(|p| p.config_file)
}

/// Which file sits at this path — the device and inode on Unix, the volume serial and file index on
/// Windows. **Not for detecting changes**: a checkpoint rewrites the store file in place and leaves this
/// where it was. Its only job is to tell whether the file itself was swapped out from under us (see
/// [`store_signature_parts`] below), and every swap is a rename of a staging file that sat beside the
/// live one until that moment (`AMB-D-164`), so the two can never share a number.
///
/// `(0, 0)` when the path cannot be asked — the same value whatever went wrong, so a file that comes
/// back after it reads as moved, and the connection is reopened.
#[cfg(unix)]
pub(crate) fn file_identity(p: &std::path::Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(p).map(|m| (m.dev(), m.ino())).unwrap_or((0, 0))
}

/// The same question where the standard library has no settled way to ask it: `MetadataExt`'s
/// `volume_serial_number` and `file_index` are still unstable, so a handle is opened and asked directly,
/// as [`crate::folder_save::shares_its_bytes`] does. The handle is std's default open, which shares
/// delete, so it never stands in the way of a swap (`AMB-D-704`), and it is closed before this returns.
#[cfg(windows)]
pub(crate) fn file_identity(p: &std::path::Path) -> (u64, u64) {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let Ok(file) = std::fs::File::open(p) else { return (0, 0) };
    let mut about: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is a file this process holds open for the length of the call, and the
    // structure is one the call fills in rather than reads.
    let answered = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut about) };
    if answered == 0 {
        return (0, 0);
    }
    let index = (u64::from(about.nFileIndexHigh) << 32) | u64::from(about.nFileIndexLow);
    (u64::from(about.dwVolumeSerialNumber), index)
}

/// A file's mtime and size — what the `config.json` leg compares. That leg is there to notice the
/// **contents** changing, and a hand edit made in place moves these without moving [`file_identity`].
fn file_stamp(p: &std::path::Path) -> (u128, u64) {
    let Ok(m) = std::fs::metadata(p) else { return (0, 0) };
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (mtime, m.len())
}

/// The **read connection we keep open** for change detection, plus the identity of the file it is
/// reading. `PRAGMA data_version` is a value SQLite guarantees will answer "**has another connection
/// committed?**" — but **it is only comparable against values read from the same connection** (SQLite
/// states outright that values from another connection cannot be compared). So we hold exactly one
/// connection for the life of the process: the watcher (which wakes the UI) and `store_signature`
/// (which dedupes our own writes) look at the **same connection**, so their verdicts on "did it
/// change?" can never disagree.
struct Watch {
    store: Option<Store>,
    path: std::path::PathBuf,
    file: (u64, u64),
}

static WATCH: std::sync::OnceLock<std::sync::Mutex<Watch>> = std::sync::OnceLock::new();

fn watch() -> &'static std::sync::Mutex<Watch> {
    WATCH.get_or_init(|| {
        // The one handle this process keeps across actions is also the one a swap trips over: Windows
        // refuses to replace a file anybody still has open (`AMB-D-704`). Core asks before it swaps, so
        // register the answer here, where the connection is born — not at a call site that would have to
        // remember.
        amenbo_core::swap_lock::release_before_swap(release_watch_for_swap);
        std::sync::Mutex::new(Watch { store: None, path: std::path::PathBuf::new(), file: (0, 0) })
    })
}

/// Let go of the watch connection so a `restore` or a migration can replace the store file underneath it.
/// The next signature read opens a fresh one against whatever is there then — the same recovery
/// [`release_orphaned_watch`] performs, arrived at before the swap instead of after it.
///
/// Reads the static directly rather than going through [`watch`]: this runs from core, mid-swap, and
/// re-entering the initialiser that registered it would be a way to deadlock. Nothing open yet means
/// nothing to let go of.
fn release_watch_for_swap() {
    let Some(watch) = WATCH.get() else { return };
    if let Ok(mut w) = watch.lock() {
        w.store = None;
    }
}

/// The WAL's shared-memory index beside the store file (`store.sqlite-shm`).
pub(crate) fn shm_file(store: &std::path::Path) -> std::path::PathBuf {
    let mut p = store.as_os_str().to_os_string();
    p.push("-shm");
    std::path::PathBuf::from(p)
}

/// Whether the connection we are holding is attached to a `-shm` that no longer exists on disk.
///
/// A live connection to a WAL store keeps `-shm` there, so its absence while we hold one says the
/// index we are attached to is an orphan — the file was unlinked (a `restore`/migration clears the
/// sidecars; so does anything else that reaches into the store directory), and we are the last
/// reference to an inode nobody will ever commit to again.
///
/// The orphan does not stay ours alone. SQLite shares one shared-memory node **per process**, so
/// every connection opened afterwards inherits the dead index: `open` still succeeds, reads still
/// answer, and only writes fail — with `disk I/O error`, until the process exits. That is exactly the
/// one guarantee open-per-action is supposed to give us (a broken connection costs one action, never
/// the session), and this single long-lived connection is the only thing standing in its way.
fn watch_is_orphaned(w: &Watch, store: &std::path::Path) -> bool {
    w.store.is_some() && !shm_file(store).exists()
}

/// Let go of an orphaned watch connection, so the open that follows attaches to the live index
/// instead of inheriting the dead one. The next signature read opens a fresh connection.
fn release_orphaned_watch() {
    let Some(path) = store_file() else { return };
    let Ok(mut w) = watch().lock() else { return };
    if watch_is_orphaned(&w, &path) {
        log::warn!("the store's -shm was deleted under the watch connection; reopening it");
        w.store = None;
    }
}

/// The store's change signature, on three legs: **`PRAGMA data_version`, the identity of the main
/// file, and the identity of `config.json`**. `data_version` is the value SQLite guarantees will
/// tell you that **some connection has
/// committed**; in WAL mode an external writer's commit lands only in `-wal` and never moves the
/// main file's mtime, so guessing from mtime/size would miss the arrival entirely (system events
/// number themselves in the same transaction — a DB commit — so there is no need to stat the ledger
/// separately). The GUI's own writes commit on another connection and move this value too, and
/// filtering those out is the front end's job: after a write, `loadSnapshot` records this signature,
/// and when `store-changed` arrives with a matching one, it does not refetch. We watch the file's
/// identity alongside it because `fold`, `stage_and_swap` and `restore` **swap the file out
/// wholesale** — the connection we are holding would go on reading a dead inode where nobody will ever
/// commit again, so when the file at the path is another file we reopen it. Which file it is, not its
/// mtime/size: a checkpoint folds the WAL into the main file and moves both, and reading that as a
/// swap would re-read every query on the screen for a write the feed had already spoken for. That
/// degrades cleanly into "the whole file changed → gap → refetch everything". The same reopen covers
/// a sidecar cleared without the main file moving ([`watch_is_orphaned`]), where the connection is
/// just as dead but nothing about the main file says so.
///
/// The third leg is `config.json`, which is not in the database at all: it is written straight to
/// disk (`Store::save_config`) and so moves neither `data_version` nor the store file. It needs a leg
/// of its own because the watcher already sees it — `config.json` shares the store's directory, so
/// the kernel wakes us for it, and this gate is the only thing that can tell that wake apart from a
/// spurious one. Without the leg, a language, a theme or a default view set from the CLI — the AI's
/// ordinary route, run beside a GUI somebody has open — would reach the screen only at the next
/// restart, and not even on focus return, since the focus catch-up asks this same question.
fn store_signature_parts() -> StoreSignatureDto {
    let empty = || StoreSignatureDto { file: String::new(), config: String::new(), version: String::new() };
    let Some(path) = store_file() else { return empty() };
    let Ok(mut w) = watch().lock() else { return empty() };

    let file = file_identity(&path);
    if w.store.is_none() || watch_is_orphaned(&w, &path) || w.file != file || w.path != path {
        w.store = amenbo_core::config::Paths::resolve().ok().and_then(|p| Store::open_read_at(p).ok());
        w.file = file;
        w.path = path;
    }
    let version = w
        .store
        .as_ref()
        .and_then(|s| amenbo_core::store_engine::read::data_version(s.read_model().conn()).ok())
        .unwrap_or(0);
    let config = config_file().map(|p| file_stamp(&p)).unwrap_or((0, 0));
    StoreSignatureDto {
        file: format!("{}:{}", file.0, file.1),
        config: format!("{}:{}", config.0, config.1),
        version: version.to_string(),
    }
}

/// The three legs as one string — what the **watcher** compares, since all it decides is whether to
/// wake the front end at all. The front end gets the legs apart ([`store_signature`]), because its
/// question is which of them moved.
fn store_signature_string() -> String {
    let s = store_signature_parts();
    format!("{}:{}:{}", s.file, s.version, s.config)
}

/// The signature as it stands now, which the GUI sets beside the one it holds on to — the one its last
/// snapshot came with ([`Snapshot::signature`]). It filters out the `store-changed` events its own
/// writes caused (all three legs unchanged), and reads which leg moved to decide between re-reading
/// everything and re-reading one scope (`AMB-D-856`).
#[tauri::command]
pub fn store_signature() -> StoreSignatureDto {
    store_signature_parts()
}

/// The published release this build measures itself against, or `None` when there is none to have.
/// Every update-available answer the GUI gives is computed from this, so it is the one place the
/// question "is this build even in the self-update business" is asked.
///
/// **A development build is not.** Its endpoint is production's manifest and its version is normally
/// *behind* what that manifest names, so an offer taken here would replace the bundle under test
/// with the production one — identifier, executable name and app-data all — and the developer would
/// be clicking production from then on. Withholding the material is what keeps the offer from ever
/// being raised: no banner to press, no "up to date" note claiming something this build cannot know,
/// and no traffic to fetch either. The plugin that would perform the swap is withheld too (`lib.rs`),
/// so the two halves fail closed independently.
///
/// `fresh` bypasses the TTL cache, and only the menu's manual check asks for it
/// (`AMB-D-710`) — exactly as [`amenbo_core::update_check::check_fresh`] describes. Every reading
/// nobody asked for, process start included, goes through the cache.
fn upstream_release(
    enabled: bool,
    fresh: bool,
) -> Option<amenbo_core::update_check::LatestRelease> {
    if amenbo_core::config::Paths::is_dev_channel() {
        return None;
    }
    if fresh {
        amenbo_core::update_check::check_fresh(enabled)
    } else {
        amenbo_core::update_check::check(enabled)
    }
}

/// Just the update-available state, without assembling a whole snapshot. The GUI asks this on every
/// focus return, which is the moment the user starts using the app again; the snapshot cannot serve
/// that, since it is only rebuilt when the store itself has moved, and someone who only reads never
/// moves it. Cheap by construction: the cache TTL lives in `update_check::check`, so a call inside
/// the window answers from the cache with no traffic at all, and only a stale one queries upstream
/// (timed out, silent on failure). Never `check_fresh` — bypassing the cache belongs to the menu's
/// manual check alone, not to a trigger the user can fire by alt-tabbing.
#[tauri::command]
pub fn version_status() -> Result<VersionStatusDto, CmdError> {
    let config = amenbo_core::config::Paths::resolve()
        .map(|p| amenbo_core::config::Config::load(&p.config_file))
        .unwrap_or_default();
    let upstream = upstream_release(config.update_check, false);
    let mut dto = VersionStatusDto::default();
    with_store_read(|store| {
        dto.absorb(store, upstream.as_ref());
        Ok(())
    })?;
    Ok(dto)
}

/// A **fresh** update check, for the app menu's manual "check for updates" action. Where
/// [`version_status`] answers from the TTL cache (so alt-tabbing stays cheap and never bypasses it),
/// this queries upstream every time (`check_fresh`) because the user explicitly asked "is there one
/// right now". It forces the check on regardless of the `update_check` config toggle — the same "an
/// explicit user action goes and fetches" stance as [`open_latest_installer`] and
/// `resolve_update_url` — so it still works for someone who turned automatic checking off, which is
/// the whole point of the manual action; only the env kill switch silences it. Returns the same
/// [`VersionStatusDto`]: the menu path shows the update banner when it reports one and an "up to
/// date" note when it does not.
///
/// The channel still decides, though ([`upstream_release`]) — which is why a development build does
/// not carry the menu item that calls this (`menu.rs`).
#[tauri::command]
pub fn check_updates_fresh() -> Result<VersionStatusDto, CmdError> {
    let upstream = upstream_release(true, true);
    let mut dto = VersionStatusDto::default();
    with_store_read(|store| {
        dto.absorb(store, upstream.as_ref());
        Ok(())
    })?;
    Ok(dto)
}

/// The skin this device has on, ready to wear, or `null` for the colours this build ships with.
///
/// Three ways to nothing, and the window treats them alike because there is nothing it could do
/// differently about any of them: no skin named, a name with no file behind it, and a file that no
/// longer passes the check. What to *say* about the last two is the settings screen's, which reads
/// the same files and can put a sentence beside them; a window coming up is not the place to be told.
#[tauri::command]
pub fn skin_in_use() -> Option<SkinTablesDto> {
    let paths = amenbo_core::config::Paths::resolve().ok()?;
    let config = amenbo_core::config::Config::load(&paths.config_file);
    let name = config.skin?;
    let (skin, materials) = amenbo_core::skin::Skin::installed(&paths, &name).ok()??;
    Some(worn(&paths, skin.check(&materials).ok()?, &materials))
}

/// One checked skin, as the window wears it. The font's bytes go back to base64 on the way out —
/// they came in as base64 with an author's line wrapping in them, and what leaves here is the same
/// bytes with nothing for the window to clean.
///
/// The materials are wanted as well as the check's answer: what the check left is the name of the
/// file each drawing is in, and the window is handed the drawing.
///
/// The pictures are the other way round. They are the big ones, so they stay in the zip and are
/// fetched one at a time through [`crate::skinproto`]: what goes out is the filename and the two
/// words that say how each one is laid — plus the stamp that makes the address change when the
/// file behind it does.
fn worn(
    paths: &amenbo_core::config::Paths,
    taken: amenbo_core::skin::Taken,
    materials: &amenbo_core::skin::Materials<'_>,
) -> SkinTablesDto {
    let font = font_of(&taken);
    let icons = drawings_of(&taken, materials);
    let stamp = stamp_of(paths, &taken.skin.name);
    SkinTablesDto {
        name: taken.skin.name,
        title: taken.skin.title,
        titles: taken.skin.titles,
        light: taken.skin.light.values,
        dark: taken.skin.dark.values,
        icons,
        font,
        backgrounds: taken
            .skin
            .backgrounds
            .into_iter()
            .map(|(place, laid)| {
                (place, SkinBackgroundDto { file: laid.file, fit: laid.fit, at: laid.at })
            })
            .collect(),
        stamp,
    }
}

/// What the file a skin is kept in was when it was read — how it was last written and how much of
/// it there is. Not a hash: the question is whether this is the same file as a moment ago, and two
/// readings of one file nobody touched have to answer the same for a picture to be drawn out of
/// what the webview already holds rather than fetched again.
///
/// `built-in` where the device keeps no file, which is the four that ship inside the build. Their
/// materials are in the binary and cannot move under a running window.
fn stamp_of(paths: &amenbo_core::config::Paths, name: &str) -> String {
    let Some((_, at)) = amenbo_core::skin::kept_file(paths, name) else {
        return "built-in".to_string();
    };
    let Ok(meta) = std::fs::metadata(&at) else {
        // It was there a moment ago and is not now. Saying so is an address of its own, which is
        // the honest answer: nothing the webview holds was fetched under it.
        return "unread".to_string();
    };
    let written = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{written}-{}", meta.len())
}

/// The drawings a skin hands over, by the name of the icon each one stands in for, each as the
/// `data:` URI the window lays as a mask.
///
/// A name whose file is not there, or whose bytes are no drawing a mask can be read off, is left
/// out rather than raised: this runs on the way to a window with nobody to tell, and what draws in
/// its place is this build's own icon. The reader was told on the way in, by the screen that read
/// the file over.
fn drawings_of(
    taken: &amenbo_core::skin::Taken,
    materials: &amenbo_core::skin::Materials<'_>,
) -> std::collections::BTreeMap<String, String> {
    use base64::Engine as _;
    taken
        .skin
        .icons
        .iter()
        .filter_map(|(name, file)| {
            let (drawing, bytes) = amenbo_core::skin::icon(materials, file).ok()?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            Some((name.clone(), format!("data:{};base64,{data}", drawing.mime())))
        })
        .collect()
}

/// What this device holds and what is on, for the settings screen's list.
#[tauri::command]
pub fn skin_list() -> SkinListDto {
    let Ok(paths) = amenbo_core::config::Paths::resolve() else {
        return SkinListDto { on: None, skins: Vec::new() };
    };
    let on = amenbo_core::config::Config::load(&paths.config_file).skin;
    let skins = amenbo_core::skin::Skin::installed_all(&paths)
        .into_iter()
        .map(|(name, read)| match read {
            Ok(s) => SkinRowDto {
                file_name: kept_file_name(&paths, &name),
                name,
                title: s.title,
                titles: s.titles,
                author: s.author,
                version: s.version,
                themes: s.themes,
                license: s.license,
                homepage: s.homepage,
                error: None,
                // Off the file as written rather than off the check: a face the check would set
                // aside is still a face the reader was handed, and the line is about where what
                // they were handed came from.
                font_family: s.font.as_ref().map(|f| f.family.clone()),
                font_license: s.font.as_ref().map(|f| f.license.clone()),
            },
            Err(e) => SkinRowDto {
                title: name.clone(),
                file_name: kept_file_name(&paths, &name),
                name,
                titles: Default::default(),
                author: None,
                version: None,
                themes: Vec::new(),
                license: None,
                homepage: None,
                error: Some(e.to_string()),
                font_family: None,
                font_license: None,
            },
        })
        .collect();
    SkinListDto { on, skins }
}

/// One held skin's tables, for trying it on before it is worn. Separate from [`skin_in_use`] because
/// the screen asks about a skin that is *not* on — which is the whole of a fitting.
#[tauri::command]
pub fn skin_tables(name: String) -> Option<SkinTablesDto> {
    let paths = amenbo_core::config::Paths::resolve().ok()?;
    let (skin, materials) = amenbo_core::skin::Skin::installed(&paths, &name).ok()??;
    Some(worn(&paths, skin.check(&materials).ok()?, &materials))
}

/// The licence of the font a held skin carries, in full.
///
/// Fetched when it is opened rather than carried in the listing: OFL's second condition is that
/// the notice and the licence travel with the font, and what the screen owes is that a reader can
/// **see** it — not that every list of skins has a licence document in it.
#[tauri::command]
pub fn skin_font_licence(name: String) -> Option<String> {
    let paths = amenbo_core::config::Paths::resolve().ok()?;
    let (skin, _) = amenbo_core::skin::Skin::installed(&paths, &name).ok()??;
    skin.font.map(|f| f.license_text)
}

/// Put a held skin on, or take whatever is on off (`None`). The name is checked against what is
/// actually held: a config naming a file that is not there says the device wears what it has not
/// got, and a screen is the last place that should be able to write one.
#[tauri::command]
pub fn skin_use(name: Option<String>) -> Result<(), CmdError> {
    let paths = amenbo_core::config::Paths::resolve().map_err(CmdError::from)?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    let value = match &name {
        Some(name) => {
            if amenbo_core::skin::Skin::installed(&paths, name).map_err(CmdError::from)?.is_none() {
                return Err(CmdError::from(format!("no skin is kept as '{name}'")));
            }
            name.as_str()
        }
        None => "",
    };
    config.set("skin", value).map_err(CmdError::from)?;
    config.save(&paths.config_file).map_err(CmdError::from)?;
    Ok(())
}

/// Read one file over, for the screen that is about to take it in. Nothing is written.
///
/// A file the check turns away comes back as this command failing rather than as a judgement with a
/// refusal in it: there is nothing of such a file to show and nothing for the reader to decide, and
/// the sentence is the one the terminal prints for the same file.
#[tauri::command]
pub fn skin_read(path: String) -> Result<SkinJudgementDto, CmdError> {
    let paths = amenbo_core::config::Paths::resolve().map_err(CmdError::from)?;
    let bytes = std::fs::read(&path).map_err(|e| CmdError::from(format!("{path}: {e}")))?;
    let yaml = amenbo_core::skin::arriving(&bytes).map_err(CmdError::from)?;
    let read = amenbo_core::skin::Skin::read(&yaml).map_err(CmdError::from)?;
    let taken = read
        .check(&amenbo_core::skin::Materials::of(&bytes))
        .map_err(|r| CmdError::from(refusal_sentence(&r)))?;
    // Turned away here rather than shown as a judgement: a file calling itself one of the names
    // this build ships cannot be taken in under any answer the reader could give, so there is
    // nothing on the panel for them to decide.
    if amenbo_core::skin_official::is_official(&taken.skin.name) {
        return Err(CmdError::from(amenbo_core::skin_official::name_is_ours(&taken.skin.name)));
    }
    let report = amenbo_core::skin_contrast::measure(&taken.skin);
    let there = amenbo_core::skin::Skin::installed(&paths, &taken.skin.name).map_err(CmdError::from)?;
    Ok(SkinJudgementDto {
        name: taken.skin.name.clone(),
        title: taken.skin.title.clone(),
        titles: taken.skin.titles.clone(),
        author: taken.skin.author.clone(),
        version: taken.skin.version.clone(),
        themes: taken.skin.themes.clone(),
        held: there.is_some(),
        held_version: there.and_then(|(s, _)| s.version),
        warnings: taken
            .warnings
            .iter()
            .map(|w| {
                use amenbo_core::skin::Warning;
                match w {
                    Warning::UnknownHeaderKey(key) => SkinWarningDto {
                        kind: "unknown".into(),
                        theme: None,
                        key: key.clone(),
                        detail: None,
                    },
                    Warning::UnknownToken { theme, key } => SkinWarningDto {
                        kind: "unknown".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: key.clone(),
                        detail: None,
                    },
                    Warning::ClosedToken { theme, key } => SkinWarningDto {
                        kind: "closed".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: key.clone(),
                        detail: None,
                    },
                    Warning::NotText { theme, key } => SkinWarningDto {
                        kind: "notText".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: key.clone(),
                        detail: None,
                    },
                    Warning::UnsafeValue { theme, key, why } => SkinWarningDto {
                        kind: "unsafeValue".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: key.clone(),
                        detail: Some(format!("the value {}", why.en())),
                    },
                    Warning::FontDropped(why) => SkinWarningDto {
                        kind: "font".into(),
                        theme: None,
                        key: "font_file".into(),
                        detail: Some(why.en()),
                    },
                    Warning::FontNotNamed { family } => SkinWarningDto {
                        kind: "font".into(),
                        theme: None,
                        key: "font_file".into(),
                        detail: Some(format!(
                            "neither font nor font-mono names '{family}', so nothing is set in it"
                        )),
                    },
                    Warning::Scale { theme, key, wrote, used } => SkinWarningDto {
                        kind: "scale".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: key.clone(),
                        detail: Some(match used {
                            Some(used) => format!("'{wrote}' — moved by {used}"),
                            None => format!("'{wrote}' is not a number"),
                        }),
                    },
                    Warning::Frame { theme, key, wrote, used } => SkinWarningDto {
                        kind: "frame".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: (*key).to_string(),
                        detail: Some(match used {
                            Some(used) => format!("'{wrote}' — drawn at {used}"),
                            None => format!("'{wrote}' is not one this build draws"),
                        }),
                    },
                    Warning::Choice { theme, key, wrote } => SkinWarningDto {
                        kind: "choice".into(),
                        theme: Some(theme.as_str().to_string()),
                        key: (*key).to_string(),
                        detail: Some(format!("'{wrote}' is not one this build draws")),
                    },
                    Warning::UnknownBackground { place } => SkinWarningDto {
                        kind: "unknown".into(),
                        theme: None,
                        key: format!("backgrounds.{place}"),
                        detail: Some("this Amenbo lays no background there".into()),
                    },
                    Warning::BackgroundDropped { place, why } => SkinWarningDto {
                        kind: "background".into(),
                        theme: None,
                        key: format!("backgrounds.{place}"),
                        detail: Some(format!("it {}", why.en())),
                    },
                    Warning::BackgroundChoice { place, key, wrote } => SkinWarningDto {
                        kind: "choice".into(),
                        theme: None,
                        key: format!("backgrounds.{place}.{key}"),
                        detail: Some(format!("'{wrote}' is not one this build draws")),
                    },
                    Warning::UnknownIcon { name } => SkinWarningDto {
                        kind: "unknown".into(),
                        theme: None,
                        key: format!("icons.{name}"),
                        detail: Some("this Amenbo draws no icon by that name".into()),
                    },
                    Warning::IconDropped { name, why } => SkinWarningDto {
                        kind: "icon".into(),
                        theme: None,
                        key: format!("icons.{name}"),
                        detail: Some(format!("it {}", why.en())),
                    },
                }
            })
            .collect(),
        short: report
            .short
            .iter()
            .map(|r| SkinReadingDto {
                theme: r.side.as_str().to_string(),
                ink: r.ink.to_string(),
                ground: r.ground.to_string(),
                ratio: (r.ratio * 100.0).round() / 100.0,
                floor: r.floor,
            })
            .collect(),
        unread: report.unread.iter().map(|u| format!("{}.{}", u.side, u.name)).collect(),
        covered: report.covered.iter().map(|g| (*g).to_string()).collect(),
        measured: report.measured as u32,
        font: font_of(&taken),
        carries: carried(&bytes, &taken),
    })
}

/// Every file the skin carries, with where its document points at each.
///
/// Two questions put side by side: the zip says what is in the file, and the document says what
/// each of those is for. A file nothing names comes back with nothing beside it rather than being
/// left out — what the reader is deciding about is everything that would land on their machine.
///
/// A zip this cannot read lists nothing. It has already been through `arriving` by the time this
/// is asked, so there is no second refusal to report here.
fn carried(
    bytes: &[u8],
    taken: &amenbo_core::skin::Taken,
) -> Vec<crate::dto::SkinMaterialDto> {
    let mut named: std::collections::BTreeMap<&str, String> = taken
        .skin
        .backgrounds
        .iter()
        .map(|(place, laid)| (laid.file.as_str(), format!("backgrounds.{place}")))
        .collect();
    for (name, file) in &taken.skin.icons {
        named.insert(file.as_str(), format!("icons.{name}"));
    }
    if let Some(font) = &taken.skin.font {
        named.insert(font.file.as_str(), "font_file".to_string());
    }
    amenbo_core::skin::carries(bytes)
        .unwrap_or_default()
        .into_iter()
        .map(|one| crate::dto::SkinMaterialDto {
            named_at: named.get(one.file.as_str()).cloned(),
            kind: one.is.word().map(str::to_string),
            file: one.file,
            bytes: one.bytes,
        })
        .collect()
}

/// The font a checked skin carries, on the way to the window. `None` where it carried none and
/// where the one it carried was set aside — the warnings say which.
fn font_of(taken: &amenbo_core::skin::Taken) -> Option<SkinFontDto> {
    use base64::Engine as _;
    let (file, bytes) = taken.skin.font.as_ref().zip(taken.font.as_ref())?;
    Some(SkinFontDto {
        family: file.family.clone(),
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

/// Take one file in, under the name it gives itself. `replace` is the answer to a name already
/// held, which [`skin_read`] reported before the reader was asked.
#[tauri::command]
pub fn skin_add(path: String, replace: bool) -> Result<String, CmdError> {
    let paths = amenbo_core::config::Paths::resolve().map_err(CmdError::from)?;
    let bytes = std::fs::read(&path).map_err(|e| CmdError::from(format!("{path}: {e}")))?;
    let yaml = amenbo_core::skin::arriving(&bytes).map_err(CmdError::from)?;
    let taken = amenbo_core::skin::Skin::read(&yaml)
        .map_err(CmdError::from)?
        .check(&amenbo_core::skin::Materials::of(&bytes))
        .map_err(|r| CmdError::from(refusal_sentence(&r)))?;
    let name = taken.skin.name;
    if !replace
        && amenbo_core::skin::Skin::installed(&paths, &name).map_err(CmdError::from)?.is_some()
    {
        return Err(CmdError::from(format!("a skin is already kept as '{name}'")));
    }
    amenbo_core::skin::Skin::install(&paths, &name, &bytes).map_err(CmdError::from)?;
    Ok(name)
}

/// Write a whole skin out to `path`, to start from: every name a skin may set, on both sides,
/// each with a line saying what it is for. Taken from the skin that is on where there is one — an
/// author editing what they are looking at starts from those values — and filled in from this
/// build for every name that skin left alone, so what lands is a complete file either way.
///
/// The name it gives itself is not the one it was taken from: a file calling itself what is already
/// held would replace that one on the way back in, which is not what writing your own from an
/// existing one is asking for.
#[tauri::command]
pub fn skin_template_to(path: String) -> Result<(), CmdError> {
    let paths = amenbo_core::config::Paths::resolve().map_err(CmdError::from)?;
    let on = match amenbo_core::config::Config::load(&paths.config_file).skin {
        Some(name) => amenbo_core::skin::Skin::installed(&paths, &name)
            .map_err(CmdError::from)?
            .and_then(|(s, materials)| s.check(&materials).ok())
            .map(|t| t.skin),
        None => None,
    };
    let yaml = amenbo_core::skin_contrast::template(
        &amenbo_core::skin_contrast::template_name(on.as_ref()),
        on.as_ref(),
    );
    // Packed, because that is the shape a skin is handed over in: what lands here goes straight
    // back in through `skin_add`, and an author who then puts a picture beside the document has
    // somewhere to put it (`AMB-D-936`).
    let bytes = amenbo_core::skin::pack_document(&yaml).map_err(CmdError::from)?;
    std::fs::write(&path, bytes).map_err(|e| CmdError::from(format!("{path}: {e}")))
}

/// The name of the file this device keeps a skin under, extension and all — `None` for the four
/// that ship inside the build, which are kept in no file.
fn kept_file_name(paths: &amenbo_core::config::Paths, name: &str) -> Option<String> {
    let (_, at) = amenbo_core::skin::kept_file(paths, name)?;
    Some(at.file_name()?.to_string_lossy().into_owned())
}

/// Write a held skin out to `path` — the file itself, byte for byte.
///
/// **Copied rather than rebuilt.** What the device holds is the file its author handed over, with
/// its materials, its licence text and its own wording in it; a skin written back out of what was
/// parsed would be a different file, and the names the check dropped would be gone from it
/// (`AMB-D-936`). So the one thing this does is hand the same bytes on.
///
/// One of the four shipped skins is refused: they are held in no file, so there is nothing of a
/// person's to hand on. `skin_template_to` is the road from those — it writes what this build
/// sets, which is a skin already.
#[tauri::command]
pub fn skin_write_out(name: String, path: String) -> Result<(), CmdError> {
    let paths = amenbo_core::config::Paths::resolve().map_err(CmdError::from)?;
    let Some((_, at)) = amenbo_core::skin::kept_file(&paths, &name) else {
        return Err(CmdError::from(format!("no skin is kept as '{name}'")));
    };
    std::fs::copy(&at, &path).map_err(|e| CmdError::from(format!("{path}: {e}")))?;
    Ok(())
}

/// The English sentence for a whole-skin refusal — the one the terminal prints for the same file, so
/// a reader who is told it on one face and reads it on the other is told the same thing.
fn refusal_sentence(refusal: &amenbo_core::skin::Refusal) -> String {
    use amenbo_core::skin::Refusal;
    match refusal {
        Refusal::SkinVAhead { declared, understood } => format!(
            "this skin is written for skin_v {declared}; this Amenbo reads {understood}"
        ),
        Refusal::UnknownSide(word) => {
            format!("'{word}' in themes is not a side; light and dark are the two there are")
        }
        Refusal::SideDeclaredEmpty(side) => {
            format!("themes says {side}, and the {side} table sets nothing")
        }
        Refusal::SideNotDeclared(side) => {
            format!("the {side} table sets colours, and themes does not say {side}")
        }
        Refusal::UnusableName(name) => {
            format!("'{name}' is not a name a skin can be kept under")
        }
        Refusal::FontWithoutLicenceText => {
            "the embedded font has no license_text; a font's terms have to travel with it".to_string()
        }
    }
}

/// Return the real path of the app-data root, for the "location" line under Settings > Data.
#[tauri::command]
pub fn store_locations() -> StoreLocationsDto {
    StoreLocationsDto {
        root: amenbo_core::config::Paths::data_root()
            .to_string_lossy()
            .into_owned(),
    }
}

/// Read the two license files `tauri.conf.json` bundles into the resource directory, for the credits
/// screen under Settings. They are read from the bundle rather than compiled in, so the app shows the
/// same files a reader finds beside the installed binary. `tauri dev` copies the resources next to the
/// debug build too, so the same lookup works there.
///
/// Async so the ~2 MB read runs on tokio rather than holding up the main thread.
#[tauri::command]
pub async fn licenses(app: tauri::AppHandle) -> Result<LicensesDto, CmdError> {
    use tauri::Manager;
    let dir = app
        .path()
        .resource_dir()
        .map_err(|e| CmdError::from(format!("cannot work out where the app's resources are: {e}")))?;
    let read = |name: &str| {
        let path = dir.join(name);
        std::fs::read_to_string(&path).map_err(|e| CmdError::from(format!("cannot read '{}': {e}", path.display())))
    };
    Ok(LicensesDto { license: read("LICENSE")?, third_party_notices: read("THIRD-PARTY-NOTICES")? })
}

/// What this build calls itself in the header, or `null` on production — production ships no badge
/// (`AMB-D-390`). Constant for the life of the process: the channel is fixed at build time by
/// `AMENBO_APP_NAME`, so the GUI asks once at startup and never again.
///
/// It exists because the three builds a developer runs side by side — production, the shared dev app,
/// one task's throwaway instance — are the same process under the same name, and the window title is
/// the only thing telling them apart until a screenshot crops it off.
#[tauri::command]
pub fn dev_badge() -> Option<String> {
    amenbo_core::config::Paths::dev_badge()
}

/// How this build's CLI is run where someone types it — `amenbo` in production, `amenbo-dev` on the
/// shared dev build, the path into the bundle on a macOS preview, and `None` on a Linux one, where
/// nothing on the machine reaches it at all
/// ([`amenbo_core::config::Paths::command_to_run`]). Asked once at startup for the reason
/// [`dev_badge`] is: the channel is stamped in at build time.
///
/// Every screen that hands over a command to run is the surface that needs it, and each of them has
/// to be able to say nothing rather than name something — a dev window spelling a command `amenbo`
/// names a CLI that is not installed beside it, and a preview window naming one at all, where the
/// build ships none a member can reach, is the same lie one step further on.
#[tauri::command]
pub fn cli_command_name() -> Option<&'static str> {
    amenbo_core::config::Paths::command_to_run()
}

/// Open the folder holding this machine's logs in the OS file manager — the one step between "please
/// attach your logs" and a file the user can drag onto an issue (`AMB-D-382`).
///
/// The **folder**, not a file: `amenbo.log`, `perf.log` and the Viewer's `viewer-send.log` live side by
/// side and a report usually wants more than one, so opening any one alone hands over part of the
/// answer. That is also why the log was put here rather than in the platform's own log directory — one
/// folder to ask for.
///
/// A folder that is not there yet is reported rather than created. The diagnostic log is on by default
/// and written from startup (`AMB-D-382`), so in practice it exists by the time anyone opens Settings;
/// creating an empty one to make the button always succeed would answer "here are your logs" with a
/// folder that holds none.
#[tauri::command]
pub fn open_logs_dir() -> Result<(), CmdError> {
    let dir = crate::diag::logs_dir()
        .ok_or_else(|| CmdError::from("cannot work out where the logs are kept".to_string()))?;
    if !dir.is_dir() {
        return Err(format!("there are no logs yet ({})", dir.display()).into());
    }
    os_open(&dir.to_string_lossy())
        .map_err(|e| format!("cannot open '{}': {e}", dir.display()).into())
}

/// The paged read behind history mode. Skips `offset` items newest-first and returns the next
/// `limit`. The default `snapshot` stays light by carrying only the latest 100; when the GUI's
/// virtual scroller reaches back past those, it calls this for its scroll window and nothing more.
#[tauri::command]
pub fn activity_page(offset: usize, limit: usize) -> Result<Vec<ActivityItemDto>, CmdError> {
    let need = offset.saturating_add(limit);
    let mut all: Vec<ActivityItemDto> = Vec::new();
    with_store_read(|store| {
        all.extend(store_activity_dtos(store, need)?);
        Ok(())
    })?;
    all.sort_by(|a, b| b.at.cmp(&a.at));
    Ok(all.into_iter().skip(offset).take(limit).collect())
}

/// The default page size. Bounds a single incremental read (if the feed piled up while the user was
/// away, the caller watches `more` and pages through it).
const CHANGES_PAGE: usize = 500;

/// Read the change feed from a cursor onward. Returns the rows after `cursor`, oldest first (just a
/// forward read of the feed table with `id > ?`). Passing 0 means "from the oldest the feed still
/// has", and `expired` is raised if that has been truncated away. **Not the same thing as activity's
/// `cur1_`/`cur2_` cursors** — those are a three-part cursor merging the file ledger and
/// `task_comment` in time order, whereas this is a single table with monotonic ids, where a plain
/// `id > ?` is all it takes.
///
/// The window is `None`: the GUI stands at the open reach and shows the whole device, so it reads every
/// change rather than one project's. Narrowing the same feed to a window is the carrier's road
/// (`Store::sync_changes`, `AMB-D-582`).
#[tauri::command]
pub fn changes_since(cursor: i64, limit: Option<usize>) -> Result<ChangesDto, CmdError> {
    use amenbo_core::store_engine::read::{self, FeedSlice};

    let _perf = amenbo_core::perf::Timer::start("changes_since");
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let limit = limit.unwrap_or(CHANGES_PAGE);
    match read::changes_since(conn, cursor, limit as i64, None)? {
        FeedSlice::Changes { rows, more } => Ok(ChangesDto {
            cursor: rows.last().map(|r| r.id).unwrap_or(cursor),
            rows: rows
                .into_iter()
                .map(|r| ChangeRowDto { dataset: r.dataset, row_id: r.row_id, op: r.op })
                .collect(),
            more,
            expired: false,
        }),
        FeedSlice::Gap => Ok(ChangesDto {
            rows: Vec::new(),
            cursor: read::change_feed_head(conn)?,
            more: false,
            expired: true,
        }),
    }
}

/// The feed's current head id. The starting cursor for a caller that has just read the store from
/// the source of truth and now wants to wait for "only the changes after this point". 0 on an empty
/// feed. **Take it before you read, not after** — take it first and then refetch, and any change
/// that lands in between stays ahead of the cursor (you see it twice, but you never lose it). Do it
/// the other way round and changes falling in the gap between the refetch and the read are lost for
/// good.
#[tauri::command]
pub fn change_cursor() -> Result<i64, CmdError> {
    let store = open_store_read()?;
    Ok(amenbo_core::store_engine::read::change_feed_head(store.read_model().conn())?)
}

/// Shape one row of the persistent read-model into a GUI DTO — timestamps and an event's parts, with
/// nothing worded. An unrecoverable target name arrives from core as an empty `title` and is passed
/// on empty: the stand-in a reader sees is a sentence, and sentences are the GUI's to write.
fn activity_dto(it: amenbo_core::activity::Item, config: &amenbo_core::config::Config) -> ActivityItemDto {
    // Read before `it` is taken apart below: the sequence is derived from the whole row.
    let seq = it.seq().rank();
    let event = it.event.as_ref().map(event_dto);
    let author = facet_actor(config, it.author_kind);
    ActivityItemDto {
        id: it.id,
        seq,
        at: it.at.to_rfc3339_z(),
        kind: it.kind.as_str().to_string(),
        author,
        target: ActivityTargetDto {
            target_type: it.target_type.as_str().to_string(),
            id: it.target_id,
            title: it.title,
            live: it.target_live,
        },
        event,
        text: it.text,
        edited_at: it.edited_at.as_ref().map(Timestamp::to_rfc3339_z),
    }
}

/// One task's activity (comments included), newest first, for the comment list in the detail pane.
/// The latest-100 window in `snapshot` is not enough: as the task count grows, an older task's
/// comments fall outside the window and go missing (the 💬 count stays right, since it comes from
/// num_comments, while the list below it goes empty). So this bypasses the window and queries the
/// persistent read-model directly, per task.
#[tauri::command]
pub fn task_activity(task_id: i64, limit: Option<usize>) -> Result<Vec<ActivityItemDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("task_activity");
    let collect_from = |store: &Store| -> Result<Vec<ActivityItemDto>, CmdError> {
        let read_model = store.read_model();
        let items = amenbo_core::activity::page(
            &amenbo_core::activity::Ledger::open(&store.paths.activity_file),
            read_model.conn(),
            &amenbo_core::activity::Filter { task_id: Some(task_id), limit, ..Default::default() },
        )?;
        Ok(items.into_iter().map(|it| activity_dto(it, &store.config)).collect())
    };

    let found = find_in_store(|store| {
        let items = collect_from(store)?;
        Ok((!items.is_empty()).then_some(items))
    })?;
    Ok(found.unwrap_or_default())
}

/// The **paged read** behind the task list. `store_engine::read::list_task_ids` gives back **one
/// page of task ids** through an indexed `WHERE`/`ORDER BY`/`LIMIT`/`OFFSET`, and only those ids are
/// hydrated, all at once, into `TaskCardDto` (no all-rows blob comes back — memory stays bounded). The
/// `filter` grammar is exactly that of `task list --filter` (they share `query::Filter`). The `Store`
/// opened here queries the persistent read-model directly, projects just the window, and is released
/// on return (it adds nothing resident). A read that goes straight to the engine **passes its reach
/// explicitly** (the GUI is the human's place — the whole machine): leave it to the default, and on
/// the day another surface appears, the reach could quietly fall back to All with nobody noticing.
///
/// `ids` narrows to what a word search found ([`task_search`]): left out it narrows nothing, and an
/// empty list matches nothing. `pin` is the task named by its number, let in beside `ids` and put
/// first; the filter holds it like any other task.
///
/// `sort` is one of the engine's, or `list`: the order of the board's list view
/// ([`amenbo_core::store_engine::grouped_list_page`]), which comes with the dependencies its lines are
/// drawn from. That order is one project's, so it needs `project_id`, and its page holds 50 tasks at
/// most, whatever `limit` says.
#[tauri::command]
pub fn task_page(
    project_id: Option<i64>,
    filter: Option<String>,
    sort: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    ids: Option<Vec<i64>>,
    pin: Option<i64>,
) -> Result<TaskPageDto, CmdError> {
    use amenbo_core::store_engine::{self, GroupedQuery, TaskQuery, GROUPED_PAGE};

    let _perf = amenbo_core::perf::Timer::start("task_page");
    let store = open_store_read()?;
    let today = amenbo_core::time::today();

    let filter_expr = filter.unwrap_or_default();
    let mut parsed = query::Filter::parse(&filter_expr, today)?;
    let sort = sort.unwrap_or_else(|| "order".to_string());
    let now = Timestamp::now();

    let read_model = store.read_model();

    parsed.resolve(read_model.conn())?;

    let mut query = TaskQuery {
        reach: store.reach(),
        project_id,
        filter: &parsed,
        ids: ids.as_deref(),
        text: None,
        pin,
        sort: &sort,
        today,
        now,
        limit,
        offset,
    };
    let (page_ids, total_matched, limit, dependencies) = if sort == "list" {
        let project_id = project_id.ok_or_else(|| CmdError::from("the list order needs a project"))?;
        let grouped = store_engine::grouped_list_page(
            read_model.conn(),
            &GroupedQuery {
                reach: store.reach(),
                project_id,
                filter: &parsed,
                ids: ids.as_deref(),
                text: None,
                pin,
                today,
                now,
                offset: offset.unwrap_or(0),
            },
        )?;
        // The grouped read does not count its matches, so they are counted apart.
        query.sort = "order";
        query.limit = Some(0);
        let total = store_engine::list_task_ids(read_model.conn(), &query)?.total_matched;
        (grouped.ids, total, Some(GROUPED_PAGE), grouped.dependencies)
    } else {
        let page = store_engine::list_task_ids(read_model.conn(), &query)?;
        (page.ids, page.total_matched, limit, Vec::new())
    };

    let mut rows = amenbo_core::store_engine::read::task_card_rows(read_model.conn(), &page_ids)?;
    let tasks: Vec<TaskCardDto> = page_ids
        .iter()
        .filter_map(|id| rows.remove(id))
        .map(|row| task_card_from_row(&store, row))
        .collect();

    let dependencies = dependency_ends(dependencies);
    Ok(TaskPageDto { tasks, total_matched, offset: offset.unwrap_or(0), limit, dependencies })
}

/// The board's three open columns, each with its first 50 cards at most, how many tasks it holds, and the
/// dependencies its lines are drawn from ([`amenbo_core::store_engine::board_column_page`]). `filter`,
/// `ids` and `pin` narrow as they do in [`task_page`]; the filter carries only what the reader chose, since
/// anything in it counts as narrowing and leaves the columns without dependencies.
///
/// The columns come in one answer read from one state of the store, so a task that is moving from one to
/// another is in exactly one of them.
#[tauri::command]
pub fn board_page(
    project_id: i64,
    filter: Option<String>,
    ids: Option<Vec<i64>>,
    pin: Option<i64>,
) -> Result<BoardPageDto, CmdError> {
    use amenbo_core::store_engine::{self, BoardColumn, BoardColumnPage, GroupedQuery, StoreEngineError};

    let _perf = amenbo_core::perf::Timer::start("board_page");
    let store = open_store_read()?;
    let today = amenbo_core::time::today();
    let mut parsed = query::Filter::parse(&filter.unwrap_or_default(), today)?;
    let snapshot = store.read_model().conn().unchecked_transaction().map_err(StoreEngineError::from)?;
    parsed.resolve(&snapshot)?;

    let query = GroupedQuery {
        reach: store.reach(),
        project_id,
        filter: &parsed,
        ids: ids.as_deref(),
        text: None,
        pin,
        today,
        now: Timestamp::now(),
        offset: 0,
    };
    let read = |column| store_engine::board_column_page(&snapshot, &query, column);
    let (todo, in_progress, blocked) =
        (read(BoardColumn::Todo)?, read(BoardColumn::InProgress)?, read(BoardColumn::Blocked)?);

    let shown: Vec<i64> =
        [&todo, &in_progress, &blocked].into_iter().flat_map(|c| c.page.ids.iter().copied()).collect();
    let mut rows = store_engine::read::task_card_rows(&snapshot, &shown)?;
    let mut column = |c: BoardColumnPage| BoardColumnDto {
        tasks: c
            .page
            .ids
            .iter()
            .filter_map(|id| rows.remove(id))
            .map(|row| task_card_from_row(&store, row))
            .collect(),
        total: c.total,
        dependencies: dependency_ends(c.page.dependencies),
    };
    Ok(BoardPageDto { todo: column(todo), in_progress: column(in_progress), blocked: column(blocked) })
}

fn dependency_ends(found: Vec<amenbo_core::store_engine::DependencyEnds>) -> Vec<TaskDependencyEndsDto> {
    found
        .into_iter()
        .map(|d| TaskDependencyEndsDto { task_id: d.task_id, blocked_by_id: d.blocked_by_id })
        .collect()
}

/// The first and the last day the matching tasks are due, or nothing when none of them has a deadline.
/// The timeline draws its axis from it, so it covers every match and not the page [`task_page`] is on;
/// a read apart, so turning a page does not count it again. `filter` and `ids` narrow as they do there.
#[tauri::command]
pub fn task_due_span(
    project_id: Option<i64>,
    filter: Option<String>,
    ids: Option<Vec<i64>>,
) -> Result<Option<TaskDueSpanDto>, CmdError> {
    use amenbo_core::store_engine::{self, TaskQuery};

    let _perf = amenbo_core::perf::Timer::start("task_due_span");
    let store = open_store_read()?;
    let today = amenbo_core::time::today();
    let mut parsed = query::Filter::parse(&filter.unwrap_or_default(), today)?;
    let read_model = store.read_model();
    parsed.resolve(read_model.conn())?;

    let span = store_engine::due_span(
        read_model.conn(),
        &TaskQuery {
            reach: store.reach(),
            project_id,
            filter: &parsed,
            ids: ids.as_deref(),
            text: None,
            pin: None,
            sort: "due",
            today,
            now: Timestamp::now(),
            limit: None,
            offset: None,
        },
    )?;
    Ok(span.map(|(first, last)| TaskDueSpanDto { first: first.to_string(), last: last.to_string() }))
}

/// The matching tasks due on each day from `from` to `to` (`YYYY-MM-DD`, both ends included): how many
/// there are, and the cards of the first few in list order. The calendar draws its grid from it. Core
/// caps the days asked for and the tasks named on each, so the cards read stay bounded however many
/// match. `filter`, `ids` and `pin` narrow as they do in [`task_page`].
#[tauri::command]
pub fn task_due_days(
    project_id: Option<i64>,
    filter: Option<String>,
    from: String,
    to: String,
    ids: Option<Vec<i64>>,
    pin: Option<i64>,
) -> Result<Vec<TaskDueDayDto>, CmdError> {
    use amenbo_core::store_engine::{self, TaskQuery};

    let _perf = amenbo_core::perf::Timer::start("task_due_days");
    let store = open_store_read()?;
    let today = amenbo_core::time::today();
    let from = amenbo_core::time::parse_date(&from, today)?;
    let to = amenbo_core::time::parse_date(&to, today)?;
    let mut parsed = query::Filter::parse(&filter.unwrap_or_default(), today)?;
    let read_model = store.read_model();
    parsed.resolve(read_model.conn())?;

    let days = store_engine::first_tasks_by_due_day(
        read_model.conn(),
        &TaskQuery {
            reach: store.reach(),
            project_id,
            filter: &parsed,
            ids: ids.as_deref(),
            text: None,
            pin,
            sort: "order",
            today,
            now: Timestamp::now(),
            limit: None,
            offset: None,
        },
        from,
        to,
    )?;

    let named: Vec<i64> = days.iter().flat_map(|d| d.first.iter().copied()).collect();
    let mut rows = amenbo_core::store_engine::read::task_card_rows(read_model.conn(), &named)?;
    Ok(days
        .into_iter()
        .map(|d| TaskDueDayDto {
            day: d.day.to_string(),
            total: d.total,
            first: d
                .first
                .iter()
                .filter_map(|id| rows.remove(id))
                .map(|row| task_card_from_row(&store, row))
                .collect(),
        })
        .collect())
}

/// The ids of a project's tasks matching a free-text search — the task twin of [`decision_search`],
/// and the board's own door to the match. The term is passed **structurally**, not spelled into a
/// filter expression: the grammar splits on whitespace, so a search box that hands over two words
/// would silently lose everything after the first (`AMB-D-449` takes `text:` out of the grammar for
/// exactly that kind of reason; the match itself stays).
///
/// It returns ids and not cards because the search is not a second listing: the list, the board, the
/// calendar and the timeline hand the ids to [`task_page`], [`board_page`] and [`task_due_days`], which read
/// only what they show. Both faces run the same match the read-model carries, so they cannot come to
/// disagree about what a word matches.
#[tauri::command]
pub fn task_search(project_id: i64, text: String) -> Result<Vec<i64>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("task_search");
    let store = open_store_read()?;
    let result = query::list(
        store.read_model().conn(),
        store.reach(),
        query::ListParams {
            project_id: Some(project_id),
            text: Some(text),
            // The ids are only what a listing is narrowed by, and the listing has its own order.
            sort: "order".to_string(),
            ..Default::default()
        },
    )?;
    Ok(result.tasks.into_iter().map(|t| t.id).collect())
}

/// Hydrate the given ids into `TaskCardDto` (input order preserved). `task_page` returns "the ids on
/// this page" and `tasks_by_ids` returns "any set of ids" — a pair of reads that lets the front end
/// get by without ever holding an array of every task. The detail pane fetches its task and the tasks it
/// waits on through it. The cost is bounded by the number of ids, not by the size of the store. Ids that
/// do not exist are dropped silently (the caller treats such a task as deleted or out of reach).
#[tauri::command]
pub fn tasks_by_ids(ids: Vec<i64>) -> Result<Vec<TaskCardDto>, CmdError> {
    use std::collections::HashMap;

    let _perf = amenbo_core::perf::Timer::start("tasks_by_ids");
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut found: HashMap<i64, TaskCardDto> = HashMap::new();

    let scan = |store: &Store| -> Result<(), CmdError> {
        let pending: Vec<i64> = ids.iter().copied().filter(|id| !found.contains_key(id)).collect();
        if pending.is_empty() {
            return Ok(());
        }
        let read_model = store.read_model();
        let rows = amenbo_core::store_engine::read::task_card_rows(read_model.conn(), &pending)?;
        for (id, row) in rows {
            found.insert(id, task_card_from_row(store, row));
        }
        Ok(())
    };

    with_store_read(scan)?;

    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// The **paged read** behind the decision list: core narrows, orders and cuts it, and only the decisions
/// on the page are hydrated into `DecisionDto`. The `filter` grammar is `decision list --filter`'s. It
/// names one status at a time, so the set of states the list narrows by comes apart from it, in `states`;
/// left out or empty, that narrows nothing.
///
/// `ids` narrows to what a word search found ([`decision_search`]): left out it narrows nothing, and an
/// empty list matches nothing. `pin` is the decision named by its number, let in beside `ids` and put
/// first; the filter and the states hold it like any other decision. Omitting `order` means newest created
/// first, and omitting `limit` means everything (from `offset` on).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn decision_page(
    project_id: i64,
    filter: Option<String>,
    states: Option<Vec<DecisionStateDto>>,
    ids: Option<Vec<i64>>,
    pin: Option<i64>,
    order: Option<DecisionOrderDto>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<DecisionPageDto, CmdError> {
    use amenbo_core::store_engine::{self, DecisionQuery, DecisionState};

    let _perf = amenbo_core::perf::Timer::start("decision_page");
    let store = open_store_read()?;
    let read_model = store.read_model();
    let conn = read_model.conn();
    let mut parsed =
        query::DecisionFilter::parse(&filter.unwrap_or_default(), amenbo_core::time::today())?;
    parsed.resolve(conn)?;
    let states: Vec<DecisionState> = states.unwrap_or_default().into_iter().map(Into::into).collect();

    let page = store_engine::decision_page(
        conn,
        &DecisionQuery {
            reach: store.reach(),
            project_id,
            filter: &parsed,
            states: &states,
            ids: ids.as_deref(),
            text: None,
            pin,
            order: order.unwrap_or(DecisionOrderDto::CreatedDesc).into(),
            limit,
            offset: offset.unwrap_or(0),
        },
    )?;
    let mut rows = store_engine::read::decision_card_rows(conn, &page.ids)?;
    let decisions = page.ids.iter().filter_map(|id| rows.remove(id)).map(decision_card_from_row).collect();
    Ok(DecisionPageDto { decisions, total_matched: page.total_matched })
}

/// The decisions an edge can be drawn to from `decision_id`, for the picker on its detail pane: the newest
/// ones, up to core's cap, narrowed by `text`, a part of the ref or the title. The decision itself and the
/// ones it already has an edge with are not among them.
#[tauri::command]
pub fn decision_edge_candidates(decision_id: i64, text: String) -> Result<Vec<DecisionDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("decision_edge_candidates");
    let store = open_store_read()?;
    let rows = amenbo_core::store_engine::decision_edge_candidates(
        store.read_model().conn(),
        store.reach(),
        decision_id,
        &text,
    )?;
    Ok(rows.into_iter().map(decision_card_from_row).collect())
}

impl From<DecisionStateDto> for amenbo_core::store_engine::DecisionState {
    fn from(state: DecisionStateDto) -> Self {
        use amenbo_core::store_engine::DecisionState;
        match state {
            DecisionStateDto::Draft => DecisionState::Draft,
            DecisionStateDto::Decided => DecisionState::Decided,
            DecisionStateDto::Rejected => DecisionState::Rejected,
            DecisionStateDto::Superseded => DecisionState::Superseded,
        }
    }
}

impl From<DecisionOrderDto> for amenbo_core::store_engine::DecisionOrder {
    fn from(order: DecisionOrderDto) -> Self {
        use amenbo_core::store_engine::DecisionOrder;
        match order {
            DecisionOrderDto::CreatedDesc => DecisionOrder::CreatedDesc,
            DecisionOrderDto::NumberDesc => DecisionOrder::NumberDesc,
            DecisionOrderDto::NumberAsc => DecisionOrder::NumberAsc,
            DecisionOrderDto::DecidedDesc => DecisionOrder::DecidedDesc,
            DecisionOrderDto::DecidedAsc => DecisionOrder::DecidedAsc,
        }
    }
}

/// The ids of a project's decisions matching a free-text search — title, body, **and any live comment
/// body**, which is the arm the client cannot reach on its own (comments are not on the page payload, and
/// loading every decision's thread to look through them is exactly what the bounded page exists to avoid).
///
/// It returns ids and not cards because the search is not a second listing: the screen hands the ids to
/// [`decision_page`], which reads only the page it shows. And it reads the same word index the CLI's
/// `search` does, so the two faces cannot come to disagree about what a word matches — the term is passed
/// structurally because the filter grammar carries no words, and splits on whitespace besides, whereas a
/// search box hands over phrases.
#[tauri::command]
pub fn decision_search(project_id: i64, text: String) -> Result<Vec<i64>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("decision_search");
    let store = open_store_read()?;
    let result = amenbo_core::query::decision_list(
        store.read_model().conn(),
        store.reach(),
        amenbo_core::query::DecisionListParams {
            project_id: Some(project_id),
            text: Some(text),
            ..Default::default()
        },
    )?;
    Ok(result.decisions.into_iter().map(|d| d.id).collect())
}

impl From<amenbo_core::query::HitFace> for SearchFaceDto {
    fn from(face: amenbo_core::query::HitFace) -> Self {
        use amenbo_core::query::HitFace;
        match face {
            HitFace::Title => Self::Title,
            HitFace::Body => Self::Body,
            HitFace::Comment => Self::Comment,
            HitFace::Label => Self::Label,
            HitFace::Attachment => Self::Attachment,
        }
    }
}

/// The GUI's side of `search` (`AMB-D-449`): every place the words are written, hit by hit, across
/// tasks, decisions and the comments on either.
///
/// It is not the board's narrowing under another name. Narrowing answers "which of the rows in front of
/// me match" and returns ids ([`decision_search`], and the task twin the board uses); this answers "where
/// is this written" and returns places, which is why it is a screen of its own rather than a filter on one.
///
/// **The reach is the store's, and the store's reach on this face is every project.** That is not a
/// property of being the GUI: [`amenbo_core::query::search`] takes the reach as an argument, so an AI
/// facet running the same read is held to its bound project by the same call. The window here is wide
/// because the human's is.
///
/// `filter` is read in the grammar of the side `kind` names (`AMB-D-563`), and so needs one: an
/// expression that does not parse — or one sent with no side to read it in — comes back as the error it
/// is, rather than as a silently unfiltered page.
///
/// `kind` and `face` are the two axes (`AMB-D-562`) and travel apart: which record the words are on, and
/// which face of it. Either left unnamed keeps everything on that axis.
///
/// `project_id` is an argument of its own and deliberately not a key of `filter` (`AMB-D-564`): a project
/// is an axis both sides carry, so putting it in the expression would drop the decisions from the answer
/// as the side effect of naming a project. `None` is every project the reach allows.
#[tauri::command]
pub fn search(
    text: String,
    kind: Option<String>,
    face: Option<String>,
    filter: Option<String>,
    project_id: Option<i64>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<SearchResultDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("search");
    let store = open_store_read()?;
    let result = store.search(amenbo_core::query::SearchParams {
        text,
        project_id,
        filter_expr: filter.filter(|f| !f.trim().is_empty()),
        kind: kind.as_deref().map(amenbo_core::query::SearchKind::parse).transpose()?,
        face: face.as_deref().map(amenbo_core::query::HitFace::parse).transpose()?,
        sort: amenbo_core::query::SearchSort::default(),
        limit,
        offset,
    })?;
    Ok(SearchResultDto {
        total_matched: result.total_matched,
        hits: result
            .hits
            .into_iter()
            .map(|h| SearchHitDto {
                face: h.face.into(),
                kind: h.kind,
                r#ref: h.r#ref,
                title: h.title,
                comment: h.comment,
                at: h.at.to_rfc3339_z(),
                snippet: h.snippet,
                matches: h
                    .matches
                    .into_iter()
                    .map(|m| SearchMatchDto { start: m.start, end: m.end })
                    .collect(),
                standing: h.standing.map(|s| SearchStandingDto {
                    status: s.status,
                    priority: s.priority,
                    draft: s.draft,
                    labels: s
                        .labels
                        .into_iter()
                        .map(|l| SearchLabelDto { axis: l.axis, value: l.value })
                        .collect(),
                }),
            })
            .collect(),
    })
}

/// Hydrate the given ids into `DecisionDto` (input order preserved). The decision twin of
/// `tasks_by_ids`; the decision detail pane uses it to fetch a single decision. Ids that do not
/// exist are dropped silently.
#[tauri::command]
pub fn decisions_by_ids(ids: Vec<i64>) -> Result<Vec<DecisionDto>, CmdError> {
    use std::collections::HashMap;

    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut found: HashMap<i64, DecisionDto> = HashMap::new();
    let scan = |store: &Store| -> Result<(), CmdError> {
        let pending: Vec<i64> = ids.iter().copied().filter(|id| !found.contains_key(id)).collect();
        if pending.is_empty() {
            return Ok(());
        }
        let read_model = store.read_model();
        let conn = read_model.conn();
        let present = amenbo_core::store_engine::read::present_decision_ids(conn, &pending)?;
        for id in present {
            if let Some(row) = amenbo_core::store_engine::read::decision_card_row(conn, id)? {
                found.insert(id, decision_card_from_row(row));
            }
        }
        Ok(())
    };

    with_store_read(scan)?;

    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

/// Resolve one conversational reference from a body (`#NNN`, `T-NN`, `D-NN`, ...) to the id of the
/// task or decision it names, so the GUI can turn it into a link. It is the GUI's way in to core's
/// `resolve_any_ref`, so the grammar is never defined twice. Numbers are **globally unique on the
/// machine**, so no project context is needed: `#NNN` names exactly one entity.
/// Ambiguous or unknown gives `Ok(None)` and the UI quietly no-ops (a false positive in link
/// detection must not raise an error dialog).
#[tauri::command]
pub fn resolve_ref(input: String) -> Result<Option<RefTargetDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("resolve_ref");
    let mut hit: Option<RefTargetDto> = None;
    with_store_read(|store| {
        if hit.is_some() {
            return Ok(());
        }
        if let Ok(r) = store.resolve_any_ref(input.trim()) {
            hit = Some(match r {
                amenbo_core::ops::Ref::Task(id) => RefTargetDto { kind: "task".into(), id },
                amenbo_core::ops::Ref::Decision(id) => {
                    RefTargetDto { kind: "decision".into(), id }
                }
            });
        }
        Ok(())
    })?;
    Ok(hit)
}

use amenbo_core::read_receipts::ReadReceipts;

/// Mark a task as seen (last viewed = now). Called when the detail pane opens. Returns the whole
/// updated state.
#[tauri::command]
pub fn mark_task_seen(task_id: i64) -> Result<ReadReceipts, CmdError> {
    let store = open_store()?;
    store.mark_task_seen(task_id, &Timestamp::now().to_rfc3339_z())?;
    Ok(store.read_receipts()?)
}

/// Mark the whole inbox as seen (advance the reference time for badge freshness to now). Called when
/// the inbox view opens.
#[tauri::command]
pub fn mark_mailbox_seen() -> Result<ReadReceipts, CmdError> {
    let store = open_store()?;
    store.mark_mailbox_seen(&Timestamp::now().to_rfc3339_z())?;
    Ok(store.read_receipts()?)
}

/// One page of the inbox: what is on the human to look at or act on, newest first. Who is in it, the
/// order and the unread mark are core's (`amenbo_core::store_engine::read::inbox_page`), and only the
/// page's cards are read. A page holds 50 tasks at most, whatever `limit` says.
#[tauri::command]
pub fn inbox_page(limit: usize, offset: usize) -> Result<InboxPageDto, CmdError> {
    use amenbo_core::store_engine::read;

    let _perf = amenbo_core::perf::Timer::start("inbox_page");
    let store = open_store_read()?;
    let read_model = store.read_model();
    let page = read::inbox_page(read_model.conn(), store.reach(), limit, offset)?;
    let ids: Vec<i64> = page.items.iter().map(|item| item.task_id).collect();
    let mut rows = read::task_card_rows(read_model.conn(), &ids)?;
    let items = page
        .items
        .into_iter()
        .filter_map(|item| {
            let row = rows.remove(&item.task_id)?;
            Some(InboxItemDto {
                task: task_card_from_row(&store, row),
                triggered_at: item.triggered_at,
                unread: item.unread,
            })
        })
        .collect();
    Ok(InboxPageDto { items, total: page.total })
}

/// One page of the tasks archived from the inbox on this machine, highest number first. A page holds 50
/// tasks at most, whatever `limit` says.
#[tauri::command]
pub fn inbox_archived_page(limit: usize, offset: usize) -> Result<TaskPageDto, CmdError> {
    use amenbo_core::store_engine::read;

    let _perf = amenbo_core::perf::Timer::start("inbox_archived_page");
    let store = open_store_read()?;
    let read_model = store.read_model();
    let page = read::inbox_archived_page(read_model.conn(), store.reach(), limit, offset)?;
    let mut rows = read::task_card_rows(read_model.conn(), &page.ids)?;
    let tasks: Vec<TaskCardDto> = page
        .ids
        .iter()
        .filter_map(|id| rows.remove(id))
        .map(|row| task_card_from_row(&store, row))
        .collect();
    Ok(TaskPageDto { tasks, total_matched: page.total, offset, limit: Some(limit), dependencies: Vec::new() })
}

/// How many tasks the inbox holds, and which of them this machine has yet to raise an OS notification for.
/// The sidebar's count and the arrival notification are read from it, with no card.
#[tauri::command]
pub fn inbox_standing() -> Result<InboxStandingDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("inbox_standing");
    let store = open_store_read()?;
    let read_model = store.read_model();
    let standing =
        amenbo_core::store_engine::read::inbox_standing(read_model.conn(), store.reach())?;
    Ok(InboxStandingDto { total: standing.total, arrivals: standing.arrivals })
}

/// Archive an inbox item (drop it from the list).
#[tauri::command]
pub fn inbox_archive(task_id: i64) -> Result<(), CmdError> {
    open_store()?.inbox_archive_add(task_id)?;
    Ok(())
}

/// Unarchive an inbox item (put it back in the inbox).
#[tauri::command]
pub fn inbox_unarchive(task_id: i64) -> Result<(), CmdError> {
    open_store()?.inbox_archive_remove(task_id)?;
    Ok(())
}

/// Record that these inbox items have now been notified. Idempotent and batched — the mailbox adds
/// the ids it just announced (one startup catch-up, or a live arrival) so they are never announced
/// again.
#[tauri::command]
pub fn mailbox_notified_add(task_ids: Vec<i64>) -> Result<(), CmdError> {
    open_store()?.mailbox_notified_add(&task_ids)?;
    Ok(())
}

/// GC for device state (read receipts, the inbox archive and the mailbox notified set). Each
/// accumulates a task id on every view, dismissal or notification, including ids of tasks that have
/// since been deleted. So we build **the complete set of live task ids** and DELETE any row whose id
/// is not in it. Writes only when
/// something actually changed. Does nothing if the store could not be opened — otherwise an empty
/// set would wipe everything. Meant to be called once, at startup. Failure is not fatal (the caller
/// only logs it).
pub fn gc_device_state() -> Result<(), CmdError> {
    use std::collections::HashSet;
    let mut live: HashSet<i64> = HashSet::new();
    let mut opened = false;
    let scan = |store: &Store| -> Result<(), CmdError> {
        opened = true;
        let read_model = store.read_model();
        for id in amenbo_core::store_engine::read::live_task_ids(read_model.conn())? {
            live.insert(id);
        }
        Ok(())
    };

    with_store_read(scan)?;

    if !opened {
        return Ok(());
    }

    let store = open_store()?;
    if store.retain_live_read_receipts(|id| live.contains(&id))? {
        log::info!("gc_device_state: pruned stale read_receipts entries");
    }
    if store.retain_live_inbox_archive(|id| live.contains(&id))? {
        log::info!("gc_device_state: pruned stale inbox_archive entries");
    }
    if store.retain_live_mailbox_notified(|id| live.contains(&id))? {
        log::info!("gc_device_state: pruned stale mailbox_notified entries");
    }
    Ok(())
}

/// The nudges to put to the person now, as the ids they are declared under (`AMB-D-542`). Judging them
/// is core's (`AMB-D-544`); what crosses back is only which ones are due, because the wording and the
/// look belong to the surface that shows them.
///
/// `open_stages` is the caller's half of that judgement: the stages it is currently in — "the setting
/// this nudge is about is still unanswered", say. A nudge that declares a stage not on the list is held
/// back, so a stage the caller cannot vouch for is one it leaves off and the nudge stays unput.
///
/// A machine with no store yet has no nudge: nothing is counted, and no store is genesised to count it.
#[tauri::command]
pub fn pending_nudges(open_stages: Vec<String>) -> Result<Vec<String>, CmdError> {
    Ok(find_in_store(|store| {
        let due = store.pending_nudges(|stage| open_stages.iter().any(|s| s == stage))?;
        Ok(Some(due.iter().map(|n| n.id.to_string()).collect::<Vec<_>>()))
    })?
    .unwrap_or_default())
}

/// Record that a nudge has been put to the person here.
///
/// The caller calls it **once the nudge is actually on screen**, never when it was judged due: a
/// once-only nudge marked put and never shown is one the person never saw, and the log would have closed
/// it for good.
#[tauri::command]
pub fn mark_nudge_put(nudge_id: String) -> Result<(), CmdError> {
    open_store()?.mark_nudge_put(&nudge_id)?;
    Ok(())
}

/// Count this launch of the app on this device — the tally the launch-shaped metrics are read from
/// (`amenbo_core::nudge::Metric::LaunchCount`, and the day of the first launch).
///
/// Counted here rather than by the front end because a launch is a launch of the *process*: the webview
/// runs its startup effects twice under React StrictMode, and a launch counted twice would carry every
/// threshold to its mark at half the use it was declared to stand for.
///
/// A machine with no store yet counts nothing. There is nowhere to put the tally, and genesising a store
/// to hold one would create the very thing its owner has not asked for; what that costs is the launches
/// before the first store, which is the stretch in which no nudge could be due anyway.
pub fn record_launch() -> Result<(), CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    // The same "is there a store to speak of" test the read entry point makes (`with_store_read`).
    if amenbo_core::env::home().is_none() && !paths.store_file.exists() {
        return Ok(());
    }
    open_store()?.record_launch()?;
    Ok(())
}

/// Tell the front end, via `store-changed`, that the app's data on disk (`store.sqlite` and its WAL
/// sidecar `-wal`, plus the `config.json` beside them) has moved — this is how writes from another
/// process (the AI, the CLI, another session) reach the GUI.
/// **Waking up is left to [`crate::store_watch`]**: the kernel's word on a write, plus a look of our
/// own every few seconds in case that word never comes. The OS-specific watching and coalescing live
/// there, and all that happens here is "once woken, check whether it really
/// changed, then emit", with `store_signature_string` answering from `PRAGMA data_version` plus the
/// file's identity (file watching also fires on things that mean nothing to us, such as SHM updates
/// from a read, and this gate drops those spurious emits). **There is no payload — it is a wake-up
/// signal saying "something changed", nothing more**: what changed is something the front end learns
/// by reading the **change feed** (`changes_since`, written at the same seam as the write
/// transaction) from its cursor onward, and it refetches only the queries touching those scopes (a
/// watcher looking at a file cannot say which dataset moved). It takes no lock on the store itself
/// (one `PRAGMA` on a read connection contends with no writer), and **this watcher is for rendering
/// only**. The GUI's own writes move the signature too, so the front end holds on to
/// `store_signature` and filters those out.
pub fn watch_store(app: tauri::AppHandle) {
    use tauri::Emitter;

    let mut last = store_signature_string();
    let mut emit_if_changed = move || {
        let cur = store_signature_string();
        if cur == last {
            return;
        }
        last = cur;
        let _ = app.emit("store-changed", ());
    };

    let dir = store_file().and_then(|f| f.parent().map(std::path::Path::to_path_buf));
    crate::store_watch::run(dir.as_deref(), &mut emit_if_changed);
}

/// Create a task (directly under a project, or in the inbox; stamped created_by=human).
/// Classification is added afterwards, on the dimension axes.
///
/// The two days are optional and normally absent — a task is registered with a title and filled in
/// afterwards — but they are taken here as well, so that someone who already knows when the work is due,
/// or when it may start, does not have to file the task and then go back into it to say so.
///
/// `at` is the folder the task is worked in, as [`project_bound_folders`] lists it; see
/// [`folder_to_file_in`] for what is filled in when it is left out.
///
/// `assignee` is the facet it is handed to (`"human"` / `"ai"`), left out for nobody, and `role_id`
/// the role it is worked under, one of [`project_roles`]'s. A create does not take an assignee, so the
/// task is handed over by a write of its own straight after, the way [`task_assign`] does it.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn task_add(
    project_id: Option<i64>,
    title: String,
    notes: Option<String>,
    due: Option<String>,
    start: Option<String>,
    at: Option<String>,
    assignee: Option<String>,
    role_id: Option<i64>,
) -> Result<WriteAck, CmdError> {
    let id = with_store_mut(|store| {
        let assignee = facet_arg(assignee.as_deref())?;
        let at_binding_id = folder_to_file_in(store, project_id, at.as_deref())?;
        let t = store.add_task(amenbo_core::ops::task::NewTask {
            title,
            project_id,
            due: day_arg(due.as_deref())?.map(amenbo_core::model::Schedule::Day),
            start: day_arg(start.as_deref())?.map(amenbo_core::model::Schedule::Day),
            priority: None,
            notes: notes.unwrap_or_default(),
            created_by_kind: Some(ActorKind::Human),
            at_binding_id,
            // No pane made this: the window is where a person files a task, not a session
            // (`AMB-D-897`). A GUI opened from inside a pane inherits that pane's variables, which
            // is exactly why the create is handed this rather than reading it.
            made_in: None,
            role_id,
            made_in_run_step_id: None,
        })?;
        if assignee.is_some() {
            store.set_task_assignee(t.id, assignee, ActorKind::Human)?;
        }
        Ok(t.id)
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// The folder a task filed from the window is worked in (`AMB-D-1012`). The window stands in no linked
/// folder, so nothing is read from where it was opened: a folder named is that one, and it has to be one
/// of the project's own; left out, it is the project's one folder when it has one and none when it has
/// none. With several, which one is not ours to pick (`AMB-D-531`) — the compose pane asks before it
/// gets here, so a create reaching this without one is refused rather than filed somewhere.
fn folder_to_file_in(store: &Store, project_id: Option<i64>, at: Option<&str>) -> Result<Option<i64>, CmdError> {
    let at = at.map(str::trim).filter(|a| !a.is_empty());
    let Some(project_id) = project_id else {
        return match at {
            Some(_) => Err(CmdError::from("a task in the inbox has no folder to be worked in".to_string())),
            None => Ok(None),
        };
    };
    let folders = store.bound_folders_of(project_id)?;
    if let Some(at) = at {
        return folders
            .iter()
            .find(|f| f.dir == at)
            .map(|f| Some(f.id))
            .ok_or_else(|| CmdError::from(format!("{at} is not a folder linked to this project")));
    }
    match folders.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.id)),
        several => Err(CmdError::from(format!(
            "this project has {} linked folders ({}) — choose the one the task is worked in",
            several.len(),
            several.iter().map(|f| f.dir.as_str()).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// Finish creating a task — the second stage of the creation [`task_add`] began (`AMB-D-554`). It clears
/// the fourth premise of `ready` and touches nothing else, so the task stops being held out of the mailbox
/// and out of a reservation, and keeps every edge drawn while it was being put together.
///
/// Already finished is a no-op rather than a refusal, and short-circuited here the way the CLI's
/// `task finish-creating` does it: core would write the same row back, and a ledger row saying nothing
/// changed is not worth keeping. It runs one way — a task filed by mistake ends at [`task_reject`] or
/// [`task_delete`].
#[tauri::command]
pub fn task_finish_creating(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        if store.task(id)?.is_some_and(|t| t.draft) {
            store.finish_task_creation(id, ActorKind::Human)?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Set the status explicitly (done keeps completed in step). Setting the same status again is a
/// no-op, with one exception: `in_progress → in_progress` is never waved through. It goes down to
/// `set_status` so the reservation CAS is not defused, and a second session trying to start the same
/// task is turned away with `AlreadyReserved` (same shape as the CLI; the collision surfaces as a
/// CmdError and reaches the front end's toast).
#[tauri::command]
pub fn task_status(id: i64, status: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let new_status = TaskStatus::parse(&status)
            .ok_or_else(|| format!("status '{status}' is not one of todo / in_progress / done / blocked / rejected"))?;
        let current = store.task(id)?.map(|t| t.status);
        if current != Some(new_status) || new_status == TaskStatus::InProgress {
            store.set_task_status(id, new_status, ActorKind::Human)?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Mark a task done with its completion report (`AMB-D-963`) — the same shape as the CLI's
/// `task done <id> --report <what was done>`, and [`task_reject`]'s sibling: the report is to `done`
/// what the reason is to `rejected`. It lands as a comment in the **same write** as the transition
/// (core's `complete_task_with_report`), written while the task is still open, so it is never left to a
/// comment after the task has closed.
///
/// Every surface that can reach `done` collects the report before it calls, so an empty one is a slip
/// rather than a choice: it is refused here, and nothing is written. `task_status` can still reach
/// `done`, as it can `rejected`; the GUI does not take that road.
#[tauri::command]
pub fn task_done(id: i64, report: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let report = report.trim();
        if report.is_empty() {
            return Err(amenbo_core::Error::invalid("a task is done with its report — say what was done").into());
        }
        let old = store.task(id)?.map(|t| t.status).unwrap_or_default();
        if old == TaskStatus::Done {
            // Idempotent, and the report is not piled on: re-marking changes nothing, so it has nothing
            // new to report (the CLI's `task done --report` behaves the same).
            return Ok(());
        }
        store.complete_task_with_report(id, report, ActorKind::Human)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// End a task that will not be done, with the reasoning kept (`AMB-D-397`) — the same shape as the
/// CLI's `task reject <id> --reason <why>`. `task_status` above can reach `rejected` too, and this
/// exists for what that path cannot ask for: **the reason, which is required**. It is the part worth
/// keeping when a task is closed unfinished, and it lands as a comment on the timeline rather than a
/// field of its own — free text keeps its one home, exactly as the CLI has it. The comment is written in
/// the **same write** as the transition (core's `reject_task_with_reason`), as [`task_done`]'s report is.
///
/// The pull-down is the GUI's only door to this status, and it collects the reason before it calls,
/// so an empty one is a slip rather than a choice: it is refused here as well, and nothing is written.
#[tauri::command]
pub fn task_reject(id: i64, reason: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(amenbo_core::Error::invalid("a rejection needs its reason — say why the task will not be done")
            .into());
        }
        let old = store.task(id)?.map(|t| t.status).unwrap_or_default();
        if old == TaskStatus::Rejected {
            // Idempotent, and the reason is not piled on: a re-reject changes nothing, so it has
            // nothing new to explain (the CLI's `task reject` and `decision reject` behave the same).
            return Ok(());
        }
        store.reject_task_with_reason(id, reason, ActorKind::Human)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Delete a task for good (core's rules decide how the subtree is swept). Same shape as the CLI's
/// `task delete`. The GUI's actor is always human, so the guardrail aimed at the AI — the limit on
/// deleting human-created tasks — never applies. The confirmation dialog is the UI's job.
#[tauri::command]
pub fn task_delete(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.delete_task(id, ActorKind::Human)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Add a comment (facet = human).
#[tauri::command]
pub fn comment_add(task_id: i64, text: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.add_task_comment(task_id, ActorKind::Human, &text)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Take back a comment posted by mistake — delete it for good (same shape as the CLI's
/// `comment rm`). Any attachments on it go with it (core's delete op sweeps them). The confirmation
/// dialog is the UI's job.
#[tauri::command]
pub fn comment_remove(id: i64, task_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.remove_task_comment(id, ActorKind::Human)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Rewrite a comment's body in place (same shape as the CLI's `comment edit`). It is not a repost,
/// so the id, the position in the timeline and the attachments all stay. Overwriting alone needs no
/// confirmation dialog (taking a comment back does).
#[tauri::command]
pub fn comment_edit(id: i64, task_id: i64, text: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.edit_task_comment(id, &text)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Shape one read-model row (`CommentRow`) into a decision comment DTO.
fn decision_comment_dto_from_row(
    row: amenbo_core::store_engine::read::CommentRow,
    config: &amenbo_core::config::Config,
) -> DecisionCommentDto {
    let normalize = |s: &str| Timestamp::parse_rfc3339(s).map(|ts| ts.to_rfc3339_z()).unwrap_or_default();
    let author_kind = row.author_kind.as_deref().and_then(ActorKind::parse);
    DecisionCommentDto {
        id: row.id,
        at: normalize(&row.created_at),
        author: facet_actor(config, author_kind),
        text: row.text,
        edited_at: row.edited_at.as_deref().map(normalize),
    }
}

/// One decision's live comments, oldest first, for the thread in the decision detail pane. Like
/// `task_activity`, it queries the read-model directly, per decision, bypassing the window. Empty if
/// the decision is not found.
#[tauri::command]
pub fn decision_comments(decision_id: i64) -> Result<Vec<DecisionCommentDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("decision_comments");
    let found = find_in_store(|store| {
        let read_model = store.read_model();
        let conn = read_model.conn();
        if amenbo_core::store_engine::read::decision_title(conn, decision_id)?.is_none() {
            return Ok(None);
        }
        let rows = amenbo_core::store_engine::read::decision_comment_list(conn, decision_id)?;
        let dtos = rows
            .into_iter()
            .map(|r| decision_comment_dto_from_row(r, &store.config))
            .collect::<Vec<_>>();
        Ok(Some(dtos))
    })?;
    Ok(found.unwrap_or_default())
}

/// Add a comment to a decision record (facet = human). The decision twin of the task's
/// [`comment_add`], writing to the dedicated `decision_comment` table. The reason comment attached
/// when accepting or rejecting is thin sugar over the same path — the front end composes it and adds
/// one comment here.
#[tauri::command]
pub fn decision_comment_add(decision_id: i64, text: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.add_decision_comment(decision_id, ActorKind::Human, &text)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id))
}

/// Take back a decision comment — delete it for good (the decision twin of [`comment_remove`]).
#[tauri::command]
pub fn decision_comment_remove(id: i64, decision_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.remove_decision_comment(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id))
}

/// Rewrite a decision comment's body in place (the decision twin of [`comment_edit`]).
#[tauri::command]
pub fn decision_comment_edit(id: i64, decision_id: i64, text: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.edit_decision_comment(id, &text)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id))
}

/// The live attachments of a target (task/decision), in the order they were attached. A direct
/// read-model query, O(result).
#[tauri::command]
pub fn attachments_for(target_type: String, target_id: i64) -> Result<Vec<AttachmentDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("attachments_for");
    let Some(target_type) = amenbo_core::model::AttachmentTarget::parse(&target_type) else {
        return Err(format!("attachment target '{target_type}' is not one of task / decision / task_comment / decision_comment").into());
    };
    let found = find_in_store(|store| {
        let read_model = store.read_model();
        let conn = read_model.conn();
        let rows = amenbo_core::store_engine::read::attachments_for_target(conn, target_type, target_id)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let blobs = store.blobs();
        let dtos = rows
            .into_iter()
            .map(|r| {
                let present = r.blob_hash.as_deref().is_some_and(|h| blobs.path(h).is_some());
                AttachmentDto {
                    id: r.id,
                    kind: r.kind,
                    blob_hash: r.blob_hash,
                    filename: r.filename,
                    mime: r.mime,
                    size_bytes: r.size_bytes,
                    url: r.url,
                    present,
                    created_by_kind: r.created_by_kind,
                }
            })
            .collect::<Vec<_>>();
        Ok(Some(dtos))
    })?;
    Ok(found.unwrap_or_default())
}

/// Ingest a file as a blob and attach it to a task or decision record. Same shape as the CLI's
/// `task/decision attach`: check the per-file size cap, ingest content-addressed, record the
/// metadata. The MIME type is guessed from the extension.
///
/// **Every attachment the screen adds comes through here**, whether it was picked or dragged in: the
/// host receives an outside drop and hands over the paths (`AMB-D-775`), so nothing has to read a
/// file into memory to pass it on. A file of any size is ingested as a stream.
#[tauri::command]
pub fn attachment_add(
    target_type: String,
    target_id: i64,
    path: String,
) -> Result<WriteAck, CmdError> {
    let target = amenbo_core::model::AttachmentTarget::parse(&target_type)
        .ok_or_else(|| format!("attachment target '{target_type}' is not one of task / decision / task_comment / decision_comment"))?;
    with_store_mut(|store| {
        let src = std::path::Path::new(&path);
        let meta = std::fs::metadata(src).map_err(|e| format!("cannot read the file '{path}': {e}"))?;
        if !meta.is_file() {
            return Err(format!("'{path}' is not a regular file").into());
        }
        let filename = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        let mime = amenbo_core::blob::mime_from_filename(&filename);
        store.config.attachment_limits.check_per_file(mime, meta.len())?;
        let blob = store.blobs().ingest_path(src)?;
        store.attach_blob(
            target,
            target_id,
            &blob.hash,
            &filename,
            mime,
            blob.size_bytes as i64,
            ActorKind::Human,
        )?;
        Ok(())
    })?;
    let scope: &[&'static str] = if target == amenbo_core::model::AttachmentTarget::Decision {
        &["decisions"]
    } else {
        &["tasks"]
    };
    let ack = WriteAck::new(scope);
    Ok(if target == amenbo_core::model::AttachmentTarget::Decision {
        ack.decision(target_id)
    } else {
        ack.task(target_id)
    })
}

/// Open a url-mode attachment in the OS's default application — "open externally". A url is the only
/// kind that has anywhere to be opened: a blob is a file, so it is written where the user asked for it
/// (`attachment_save`) rather than into a temp copy they cannot find again. The front end passes the
/// DTO's `url` through as it is (no need to resolve the id again). Even though the entry point
/// (`ops::attachment::add_url`) admits web schemes only, the scheme is checked again right before
/// opening: rows written before that validation existed still come through here, and an OS opener
/// will interpret whatever it is handed (`file:` is a local file; a leading `-` is an option to the
/// command).
#[tauri::command]
pub fn attachment_open(url: String) -> Result<(), CmdError> {
    let url = url.trim().to_string();
    if !amenbo_core::ops::attachment::is_web_url(&url) {
        return Err(format!("this URL cannot be opened (http, https and mailto only): {url}").into());
    }
    os_open(&url).map_err(|e| format!("cannot open '{url}': {e}").into())
}

/// Write a blob attachment to the path the user picked — "download", and the only way to take an
/// attachment out of the store as a file the user keeps (`export` writes the whole device, which is
/// data sovereignty, not "I want this one file"). The destination is the user's own choice — somewhere
/// they picked and can find again — so it is written with ordinary permissions. The front end passes
/// the DTO's `blobHash` through as it is, and has already resolved `dest` through the OS save dialog,
/// which is where overwrite confirmation happens.
#[tauri::command]
pub fn attachment_save(blob_hash: String, dest: String) -> Result<(), CmdError> {
    let bytes = blob_bytes(&blob_hash)?;
    std::fs::write(&dest, &bytes).map_err(|e| format!("cannot write to '{dest}': {e}").into())
}

/// A blob's contents, by hash, out of this device's blob store — the read both attachment faces
/// (open externally, download) start from. A hash whose bytes are not here is a miss, not an error
/// in the store: attachment rows travel while blobs are fetched separately.
fn blob_bytes(hash: &str) -> Result<Vec<u8>, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    let blobs =
        amenbo_core::blob::BlobStore::at(paths.base_dir.join(amenbo_core::blob::BLOBS_SUBDIR));
    blobs.read(hash).map_err(CmdError::from)
}

/// Open a path or URL in the OS's default application (macOS `open`, Windows `cmd /C start`,
/// otherwise `xdg-open`). Same shape as the CLI helper of the same name — a minimal copy, since the
/// GUI cannot reuse it.
fn os_open(target: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("open");
        c.arg(target);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("cmd");
        c.args(["/C", "start", "", target]);
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("xdg-open");
        c.arg(target);
        c
    };
    cmd.status().map(|_| ())
}

/// One of the "what next" affordances on the project-created screen: open the bound folder in the
/// OS's file manager (Finder on macOS, Explorer on Windows, the default file manager elsewhere).
/// Handing `os_open` a folder path opens that folder. If the folder is not there, fail with a
/// message that says so — it may have been dropped after we got hold of it.
#[tauri::command]
pub fn reveal_folder(path: String) -> Result<(), CmdError> {
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("folder not found: {path}").into());
    }
    os_open(&path).map_err(|e| format!("cannot open '{path}': {e}").into())
}

/// One of the "what next" affordances on the project-created screen: open the bound folder in a
/// terminal. Launches the terminal application per OS (`open -a Terminal` on macOS, `cmd start` on
/// Windows, `x-terminal-emulator` elsewhere). Where there is no terminal (on Linux, say, if none is
/// installed) this is best-effort — a failure to launch simply comes back as the error.
#[tauri::command]
pub fn open_terminal(path: String) -> Result<(), CmdError> {
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("folder not found: {path}").into());
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("open");
        c.args(["-a", "Terminal", &path]);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("cmd");
        c.args(["/C", "start", "", "cmd", "/K", "cd", "/d", &path]);
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = {
        let mut c = amenbo_core::sys::command("x-terminal-emulator");
        c.current_dir(&path);
        c
    };
    cmd.status()
        .map(|_| ())
        .map_err(|e| format!("cannot open a terminal: {e}").into())
}

/// Delete an attachment for good. The blob's bytes stay until nothing references them and are
/// reclaimed on a separate path (GC).
/// Invalidates the affected target (task/decision) so any open detail view refetches.
#[tauri::command]
pub fn attachment_remove(
    id: i64,
    target_type: String,
    target_id: i64,
) -> Result<WriteAck, CmdError> {
    let target = amenbo_core::model::AttachmentTarget::parse(&target_type)
        .ok_or_else(|| format!("attachment target '{target_type}' is not one of task / decision / task_comment / decision_comment"))?;
    with_store_mut(|store| {
        store.remove_attachment(id)?;
        Ok(())
    })?;
    let scope: &[&'static str] = if target == amenbo_core::model::AttachmentTarget::Decision {
        &["decisions"]
    } else {
        &["tasks"]
    };
    let ack = WriteAck::new(scope);
    Ok(if target == amenbo_core::model::AttachmentTarget::Decision {
        ack.decision(target_id)
    } else {
        ack.task(target_id)
    })
}

/// A task's recorded commit SHAs, oldest first. A direct read-model query; empty if the task has none.
#[tauri::command]
pub fn task_commits(task_id: i64) -> Result<Vec<TaskCommitDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("task_commits");
    let found = find_in_store(|store| {
        let rows = store.task_commits(task_id)?;
        if rows.is_empty() {
            return Ok(None);
        }
        let dtos = rows
            .into_iter()
            .map(|r| TaskCommitDto {
                id: r.id,
                sha: r.sha,
                created_by_kind: r.created_by_kind.map(|k| k.as_str().to_string()),
            })
            .collect::<Vec<_>>();
        Ok(Some(dtos))
    })?;
    Ok(found.unwrap_or_default())
}

/// The tasks this one waits on and the tasks that wait on it, ended ones included. A direct
/// read-model query for the one task the detail pane has open.
#[tauri::command]
pub fn task_dependencies(task_id: i64) -> Result<TaskDependenciesDto, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("task_dependencies");
    let to_dto = |t: amenbo_core::view::LinkedTaskRef| LinkedTaskRefDto {
        id: t.id,
        name: t.name,
        r#ref: Some(amenbo_core::idref::task(t.id)),
        status: t.status.as_str().to_string(),
    };
    let found = find_in_store(|store| {
        let deps = store.task_dependencies(task_id)?;
        Ok(Some(TaskDependenciesDto {
            blockers: deps.blockers.into_iter().map(to_dto).collect(),
            dependents: deps.dependents.into_iter().map(to_dto).collect(),
        }))
    })?;
    Ok(found.unwrap_or_default())
}

/// The session a task was made in, or nothing for one nobody made in a pane (`AMB-D-897`).
///
/// The handle the pane is resumed from is left behind here. It is read on this side, by the door the
/// press goes through ([`task_pane_opens_again`]), so a way back into somebody's conversation is
/// never something a webview holds — the same division the pane's own handle is kept under
/// (`crate::frames::TalkFace`).
#[tauri::command]
pub fn task_made_in(task_id: i64) -> Result<Option<MadeInDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("task_made_in");
    find_in_store(|store| {
        Ok(store
            .task_made_in(task_id)?
            .map(|row| MadeInDto { pane: row.pane, pane_name: row.pane_name }))
    })
}

/// The decision's side of [`task_made_in`].
#[tauri::command]
pub fn decision_made_in(decision_id: i64) -> Result<Option<MadeInDto>, CmdError> {
    let _perf = amenbo_core::perf::Timer::start("decision_made_in");
    find_in_store(|store| {
        Ok(store
            .decision_made_in(decision_id)?
            .map(|row| MadeInDto { pane: row.pane, pane_name: row.pane_name }))
    })
}

/// Put the way back into the pane this task was made in on that pane's own frame, for a face about
/// to open it again (`AMB-D-897`, `crate::frames::TalkFace::opens_again`).
///
/// **It is asked by naming the record, not by handing over the handle.** The screen knows which pane
/// a task was made in and whether that pane is still open; what it does not have, and is never given,
/// is the way back into it. So the press says which record it is about and this reads the row itself.
///
/// Nothing is opened here. The pane is the window's to make, under the id the row names, and this
/// only leaves the handle where the opening will find it (`crate::pty::pty_open`).
///
/// A task nothing was recorded for, and a row with no way back on it, are both nothing to put down —
/// and neither is a failure: the pane opens as a pane, with no conversation to come back into.
#[tauri::command]
pub fn task_pane_opens_again(
    face: tauri::State<'_, crate::frames::TalkFace>,
    task_id: i64,
) -> Result<(), CmdError> {
    let row = find_in_store(|store| Ok(store.task_made_in(task_id)?))?;
    if let Some(row) = row {
        if let Some(handle) = row.pane_resume {
            face.opens_again(&row.pane, handle);
        }
    }
    Ok(())
}

/// The decision's side of [`task_pane_opens_again`].
#[tauri::command]
pub fn decision_pane_opens_again(
    face: tauri::State<'_, crate::frames::TalkFace>,
    decision_id: i64,
) -> Result<(), CmdError> {
    let row = find_in_store(|store| Ok(store.decision_made_in(decision_id)?))?;
    if let Some(row) = row {
        if let Some(handle) = row.pane_resume {
            face.opens_again(&row.pane, handle);
        }
    }
    Ok(())
}

/// Record a commit SHA on a task. Same shape as the CLI's `task commit-add`: the SHA is validated
/// and normalised at the ops door (full-length lower-case hex only; case folded), and a SHA already
/// on the task is a no-op. Invalidates the task so any open detail view refetches.
#[tauri::command]
pub fn task_commit_add(task_id: i64, sha: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.add_task_commit(task_id, &sha, Some(ActorKind::Human))?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Forget a commit SHA on a task (a hard delete; idempotent — a SHA not recorded is a no-op). The
/// commit itself and the task are untouched.
#[tauri::command]
pub fn task_commit_remove(task_id: i64, sha: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.remove_task_commit(task_id, &sha)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Record a decision (Proposed), created under `project_id`. The GUI's actor is always human.
#[tauri::command]
pub fn decision_add(
    project_id: i64,
    title: String,
    body: Option<String>,
    dimension_value_ids: Option<Vec<i64>>,
) -> Result<WriteAck, CmdError> {
    let id = with_store_mut(|store| {
        // The classification rides in the create's own transaction, the way `task add --dim` does it:
        // a decision filed under an axis can never commit without it, and a refused create leaves no
        // half-classified decision behind.
        let d = store.add_decision_with_dimensions(amenbo_core::ops::decision::NewDecision {
            title, body: body.unwrap_or_default(), project_id,
            // No pane made this, for the reason written on `task_add` (`AMB-D-897`).
            made_in: None,
            proposed_by: Some(ActorKind::Human),
        }, &dimension_value_ids.unwrap_or_default())?;
        Ok(d.id)
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(id))
}

/// The ack of a write that moves whether decisions `ids` are settled — written, decided, not
/// superseded. A task linked to one of them is ready only while all of its decisions are, and its card
/// draws that from the "tasks" side, so the linked tasks go stale with the decisions. Read after the
/// write, in the same open store.
fn linked_tasks_ack(store: &Store, ids: &[i64]) -> Result<WriteAck, CmdError> {
    let mut ack = WriteAck::new(&["decisions", "tasks"]);
    for &id in ids {
        ack = ack.decision(id);
        for t in store.decision_detail(id)?.linked_tasks {
            ack = ack.task(t.id);
        }
    }
    Ok(ack)
}

/// End the writing of a decision (`AMB-D-918`) — the second stage of recording one, and the door the
/// pane draws while the draft flag is up. decided_by is me. Idempotent on a decision already written.
#[tauri::command]
pub fn decision_finish_writing(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let by = ActorKind::Human.as_str().to_string();
        store.finish_writing_decision(id, Some(by), ActorKind::Human)?;
        linked_tasks_ack(store, &[id])
    })
}

/// Reject a decision (Proposed → Rejected).
#[tauri::command]
pub fn decision_reject(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.reject_decision(id, ActorKind::Human)?;
        linked_tasks_ack(store, &[id])
    })
}

/// Put a settled decision back in hand — `draft` up again, `decided_*` cleared (`AMB-D-918`). The
/// sanctioned way to fix a minor flaw without dirtying the supersession chain. Non-destructive,
/// reversible, auditable.
#[tauri::command]
pub fn decision_reopen(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.reopen_decision(id)?;
        linked_tasks_ack(store, &[id])
    })
}

/// Edit a decision's title/body in place — still being written or settled alike (`AMB-D-363`); rejected is terminal.
#[tauri::command]
pub fn decision_edit(id: i64, title: Option<String>, body: Option<String>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.update_decision(id, amenbo_core::ops::decision::DecisionPatch { title, body })?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(id))
}

/// Have decision `new_id` replace `old_id` (the supersession chain).
#[tauri::command]
pub fn decision_supersede(new_id: i64, old_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.supersede_decision(new_id, old_id)?;
        linked_tasks_ack(store, &[new_id, old_id])
    })
}

/// Have decision `new_id` partially revise `old_id` (amends — the target stays current).
#[tauri::command]
pub fn decision_amend(new_id: i64, old_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.amend_decision(new_id, old_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(new_id).decision(old_id))
}

/// Record that decision `new_id` builds on `old_id` (builds_on). Both decisions stay current; all
/// that changes is the order they should be read in and the blast radius.
#[tauri::command]
pub fn decision_builds_on(new_id: i64, old_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.decision_builds_on(new_id, old_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(new_id).decision(old_id))
}

/// Remove one edge between decisions (all three kinds share this). The edge is named by its pair —
/// `decision_edge_pair` is UNIQUE, so the kind is not needed. This corrects wiring that was drawn by
/// mistake; it does not undo a decision — remove a `supersedes` edge and the target simply becomes
/// current again, since currency is a derived projection (there is nothing to clean up after).
#[tauri::command]
pub fn decision_unlink_edge(decision_id: i64, target_decision_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.unlink_decision_edge(decision_id, target_decision_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id).decision(target_decision_id))
}

/// Link a decision to a task, or unlink it (`link=false` unlinks). The editing affordance behind
/// cross-links.
#[tauri::command]
pub fn decision_set_link(decision_id: i64, task_id: i64, link: bool) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        if link {
            store.link_decision(decision_id, task_id)?;
        } else {
            store.unlink_decision(decision_id, task_id)?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions", "tasks"]).decision(decision_id).task(task_id))
}

/// Promote a task comment (task_comment) into a decision: the comment's text becomes the body, the
/// task's project becomes the decision's project, and the new decision is linked back to that task.
#[tauri::command]
pub fn decision_promote(comment_id: i64, title: String) -> Result<WriteAck, CmdError> {
    let (decision_id, task_id) = with_store_mut(|store| {
        let c = store.task_comment(comment_id)?
            .ok_or_else(|| format!("comment '{comment_id}' was not found"))?;
        let task_id = c.task_id;
        let body = c.text.clone();
        let project_id = store.task(task_id)?
            .and_then(|t| t.project_id)
            .ok_or_else(|| "the comment's task belongs to no project".to_string())?;
        let d = store.add_decision(amenbo_core::ops::decision::NewDecision {
            title, body, project_id,
            made_in: None,
            proposed_by: Some(ActorKind::Human),
        })?;
        let did = d.id;
        store.link_decision(did, task_id)?;
        Ok((did, task_id))
    })?;
    Ok(WriteAck::new(&["decisions", "tasks"]).decision(decision_id).task(task_id))
}

/// Set or edit a task's description (notes, Markdown); an empty string clears it. Like core's
/// `task::update`, it emits no system event (same shape as the CLI's `task update`). The watcher
/// picks the change up, so other sessions see it too.
#[tauri::command]
pub fn task_set_notes(id: i64, notes: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.update_task(id, amenbo_core::ops::task::TaskPatch {
            notes: Some(notes),
            ..Default::default()
        })?;
        Ok(())
    })?;
    Ok(WriteAck::new(&[]).task(id))
}

/// Set or edit a task's title. Like core's `task::update`, an empty title is refused by core, and no
/// system event is emitted (same shape as the CLI's `task update --title`). The title also shows on
/// the list cards, so we raise the tasks scope and let the board and list refetch too.
#[tauri::command]
pub fn task_set_title(id: i64, title: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.update_task(id, amenbo_core::ops::task::TaskPatch {
            title: Some(title),
            ..Default::default()
        })?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Read a day off this face: nothing at all, and the empty string a cleared date input sends, both mean
/// "no day"; anything else goes through core's own parser — a calendar day, or a relative form counted
/// from this machine's own today (`AMB-D-429`). Only `task_add` reads a day alone now: the task detail's
/// fields go through [`schedule_arg`], which takes a time on the day as well.
fn day_arg(input: Option<&str>) -> Result<Option<NaiveDate>, CmdError> {
    match input.map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => Ok(Some(amenbo_core::time::parse_date(s, amenbo_core::time::today())?)),
    }
}

/// Read a start or a due off this face (`AMB-D-1082`): the "no day" of [`day_arg`], or core's own
/// [`parse_schedule`](amenbo_core::time::parse_schedule) — a day stays a day, and one with a time on it
/// (`YYYY-MM-DD H:MM`, the shape the task detail sends once its time field is filled) is the instant that
/// time names on this machine's clock, the one the window that typed it reads too.
fn schedule_arg(input: Option<&str>) -> Result<Option<amenbo_core::model::Schedule>, CmdError> {
    match input.map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => Ok(Some(amenbo_core::time::parse_schedule(s, Timestamp::now())?)),
    }
}

/// Set the due date, a day or a day with a time; due=None (or the empty string) clears it. Same shape as the CLI's
/// `task update --due/--clear-due`. The date shows on the list cards, so the tasks scope is raised and
/// the board and list refetch too.
#[tauri::command]
pub fn task_set_due(id: i64, due: Option<String>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let patch = match schedule_arg(due.as_deref())? {
            None => amenbo_core::ops::task::TaskPatch {
                clear_due: true,
                ..Default::default()
            },
            Some(s) => amenbo_core::ops::task::TaskPatch {
                due: Some(s),
                ..Default::default()
            },
        };
        store.update_task(id, patch)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Set the start, a day or a day with a time; start=None (or the empty string) clears it. Same shape as the CLI's
/// `task update --start/--clear-start`. A day still ahead is the third premise of `ready`, so this write
/// moves whether the task can be reserved at all — the tasks scope is raised for that as much as for the
/// chip the cards draw from it.
#[tauri::command]
pub fn task_set_start(id: i64, start: Option<String>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let patch = match schedule_arg(start.as_deref())? {
            None => amenbo_core::ops::task::TaskPatch {
                clear_start: true,
                ..Default::default()
            },
            Some(s) => amenbo_core::ops::task::TaskPatch {
                start: Some(s),
                ..Default::default()
            },
        };
        store.update_task(id, patch)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Change the priority; priority=None clears it. Same shape as the CLI's
/// `task update --priority/--clear-priority`.
#[tauri::command]
pub fn task_set_priority(id: i64, priority: Option<String>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let patch = match priority.as_deref() {
            None | Some("") => amenbo_core::ops::task::TaskPatch {
                clear_priority: true,
                ..Default::default()
            },
            Some(p) => {
                let pri = match p {
                    "high" => Priority::High,
                    "medium" => Priority::Medium,
                    "low" => Priority::Low,
                    other => return Err(format!("priority '{other}' is not one of high / medium / low").into()),
                };
                amenbo_core::ops::task::TaskPatch {
                    priority: Some(pri),
                    ..Default::default()
                }
            }
        };
        store.update_task(id, patch)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// Create **one project row** in the store. What it brings into being is a project, not a store — it
/// doubles as genesis only on a machine that has no store yet (the GUI's first launch). The GUI raises
/// projects one way, [`project_add_folder`], and this is the row half of it. Returns `(the still-open,
/// already-saved store, project_id)`.
fn provision_project(name: &str) -> Result<(Store, i64), CmdError> {
    ensure_migrated()?;
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut store = if amenbo_core::store_engine::probe_is_populated(&paths.store_file) {
        amenbo_core::store::Store::open_at(paths)?
    } else {
        amenbo_core::store::Store::init(paths, None)?
    };
    let pname = {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            amenbo_core::config::default_project_name(store.config.language.as_deref())
        } else {
            trimmed.to_string()
        }
    };
    // The GUI's creation screen asks for a name and nothing else, so the view a new project opens on
    // is the configured `default_view` — the same answer the CLI gives when `--view` is omitted.
    let project = store.project_add(amenbo_core::ops::project::NewProject {
        name: pname,
        view: store.config.default_view,
        notes: String::new(),
        color: None,
    })?;
    let project_id = project.id;
    store.save_config()?;
    Ok((store, project_id))
}

/// Turn the chosen folder into **a new Amenbo project**. The flow: (1) if a `.amenbo` already exists
/// (in the folder or above it), refuse and respect what is there (`init_pointer_exists`); (2) if
/// there is no `.amenbo` but an Amenbo managed block is present, **do not refuse on the marker
/// alone** — look up living projects in the bindings registry and branch (the same shape as guard 2
/// in the CLI's `init`): exactly one living project means the pointer was lost and we **recover** it
/// (`recover_lost_pointer`); several means `init_ambiguous_owners`, offering the candidates; none
/// means carry on; (3) bring one project into being; (4) write the `.amenbo` pointer into the
/// folder, record it in the reference registry, and upsert the managed block in the AI guidance
/// files (AGENTS.md / CLAUDE.md). **The folder's own contents (the source) are never touched** — all
/// we place there is `.amenbo` and the managed block of guidance. The project's name is the `name`
/// the creation screen passes, falling back to the folder's basename if it is omitted. A marker is
/// thin and is no proof of ownership (it is a borrowed surface, carried along by clones, copies and
/// sync), so the truth about ownership is taken from Amenbo's own artifacts (`.amenbo` plus the
/// bindings registry) — and the reverse lookup counts **only the projects that still read back**: a
/// deleted project's rows are physically gone, while the teardown that forgets its bindings entry is
/// best-effort, so an entry can outlive the project it names. Recover onto one of those and the folder
/// is bound to an id that names nothing, leaving nothing at all in the sidebar. Once the pointer is
/// written, always call `claim_project_ref` (the project → folders index); forget it and the folder
/// you just bound goes missing from the list on the settings screen. It is a *claim* because the
/// pointer names one project: the records other projects held for this folder are retracted with it.
#[tauri::command]
pub fn project_add_folder(dir: String, name: Option<String>) -> Result<WriteAck, CmdError> {
    let path = std::path::Path::new(&dir);
    if let Some((bound_dir, _)) = amenbo_core::binding::find_upward(path) {
        return Err(CmdError::coded(
            "init_pointer_exists",
            format!(
                "this folder (or an ancestor) is already bound to an Amenbo project: {}",
                bound_dir.display()
            ),
            serde_json::json!({ "path": bound_dir.display().to_string() }),
        ));
    }
    if amenbo_core::agents::dir_has_managed_block(path) {
        let owners: Vec<i64> = match open_store_read() {
            Ok(store) => amenbo_core::binding::live_projects_claiming(&store, path),
            Err(_) => Vec::new(),
        };
        match owners.as_slice() {
            [project_id] => {
                return recover_lost_pointer(path, *project_id);
            }
            many if many.len() > 1 => return Err(ambiguous_owners(path, many)),
            _ => {}
        }
    }
    raise_project_in(path, name)
}

/// Bring a project into being for this folder and claim the folder for it: write the `.amenbo`
/// pointer, record the project → folder reverse lookup, and upsert the managed block in the AI
/// guidance files. The name is the one that was passed, falling back to the folder's basename.
///
/// It is the tail both roads into a new project share — [`project_add_folder`] once its guards have
/// let it past, and [`folder_open`] where the pointer it found names nothing at all. The pointer is
/// written unconditionally, so every caller owes its own guard on what is already in the folder.
fn raise_project_in(path: &std::path::Path, name: Option<String>) -> Result<WriteAck, CmdError> {
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        });
    let (store, project_id) = provision_project(&name)?;
    amenbo_core::binding::pointer_for(&store, project_id).write(path)?;
    let mut registry = store.bindings();
    registry.claim_project_ref(project_id, path.to_string_lossy());
    let _ = store.save_bindings(&registry);
    amenbo_core::agents::upsert_into_dir(
        path,
        store.config.language.as_deref(),
        amenbo_core::config::Paths::command_name(),
    );
    Ok(WriteAck::new(&["tasks", "projects"]))
}

/// Several living projects claim this folder, so which lost pointer to put back is not determined:
/// stop and hand the candidates over. Both roads that recover a pointer end here when the reverse
/// lookup answers with more than one owner.
fn ambiguous_owners(path: &std::path::Path, owners: &[i64]) -> CmdError {
    let candidates = owners.iter().map(|pid| pid.to_string()).collect::<Vec<_>>().join(", ");
    CmdError::coded(
        "init_ambiguous_owners",
        format!(
            "several living projects claim this folder, so the lost pointer can't be recovered unambiguously (candidates: {candidates}): {}",
            path.display()
        ),
        serde_json::json!({
            "path": path.display().to_string(),
            "candidates": candidates,
        }),
    )
}

/// **Make the chosen folder one a pane can be opened in** — the workspace's single way in.
///
/// Choosing a folder there is three things at once: the folder becomes a project's, the project comes
/// into being, and the terminal opens in it. The first two are here; where a pane opens is the face's
/// (`app/src/talk/agent.ts`).
///
/// **A folder that is already spoken for is not bound again, and is not refused either.** That is the
/// whole difference from [`project_add_folder`], which refuses one because a second pointer beneath an
/// existing one would shadow the binding above it. Here the answer to "something already owns this" is
/// that there is nothing left to do — the pane opens in the folder, under the project that owns it —
/// and a refusal would be a wall across the one flow the face has. The empty ack says as much: nothing
/// was written, so there is nothing to invalidate.
///
/// **But spoken for means by a project that is still there.** A `.amenbo` naming a project this store
/// no longer holds — the store was replaced, the project deleted — is a pointer into nothing, and
/// taking it as ownership left the one press this face has doing nothing at all: no project rose, so
/// the face had no pane to open and nothing to say (`AMB-T-4360`). Such a pointer is healed where it
/// stands, the same three ways [`project_add_folder`] heals a folder whose pointer went missing —
/// exactly one living project claiming it is recovered onto, several are an ambiguity to hand over,
/// and none means the folder is nobody's, so a project is raised for it and the dead pointer is
/// overwritten. It is healed at the folder **holding** the pointer, which is not always the one that
/// was chosen: that is the folder the binding is about, and the chosen one resolves upward into it
/// the same way it would have to a healthy pointer.
///
/// The one pointer left alone is another channel's (`AMB-D-685`): its `project_id` is a key in that
/// store's numbering, so there is nothing here to open and nothing here to heal, and overwriting it
/// would take the folder from the build it belongs to. That one is refused, so that the press says
/// something instead of doing nothing.
///
/// Nothing asks for a name, because the flow is a folder and nothing else: the project a new binding
/// raises is named after the folder ([`raise_project_in`] falls back to the basename when the name is
/// left out).
#[tauri::command]
pub fn folder_open(dir: String) -> Result<WriteAck, CmdError> {
    let path = std::path::Path::new(&dir);
    let Some((bound_dir, binding)) = amenbo_core::binding::find_upward(path) else {
        return project_add_folder(dir, None);
    };
    if let Some(recorded) = binding.mismatched_store() {
        let running = amenbo_core::config::Paths::APP_NAME;
        return Err(CmdError::coded(
            "pointer_other_store",
            format!(
                "the .amenbo in {} was written by '{recorded}', and this build is '{running}'",
                bound_dir.display()
            ),
            serde_json::json!({
                "path": bound_dir.display().to_string(),
                "recorded": recorded,
                "running": running,
            }),
        ));
    }
    // Asked of the same store the pointer would be resolved against, and dropped before anything is
    // written: the roads below open the store for themselves.
    let owners = {
        let store = open_store_read()?;
        if binding.project_id.is_some_and(|pid| store.project(pid).ok().flatten().is_some()) {
            return Ok(WriteAck::default());
        }
        amenbo_core::binding::live_projects_claiming(&store, &bound_dir)
    };
    match owners.as_slice() {
        [project_id] => recover_lost_pointer(&bound_dir, *project_id),
        many if many.len() > 1 => Err(ambiguous_owners(&bound_dir, many)),
        _ => raise_project_in(&bound_dir, None),
    }
}

/// When the `.amenbo` is gone but the bindings registry's reverse lookup names **exactly one living
/// project** as this folder's owner, **recover** the pointer rather than quietly creating a new
/// project — the same shape as the CLI `init` helper of the same name, equivalent to
/// `bind --project`. Rewrites the pointer and the bindings index, and upserts the managed block
/// idempotently (everything outside the markers is preserved).
fn recover_lost_pointer(path: &std::path::Path, project_id: i64) -> Result<WriteAck, CmdError> {
    let store = open_store()?;
    amenbo_core::binding::pointer_for(&store, project_id).write(path)?;
    {
        let mut reg = store.bindings();
        reg.claim_project_ref(project_id, path.to_string_lossy());
        let _ = store.save_bindings(&reg);
    }
    amenbo_core::agents::upsert_into_dir(
        path,
        store.config.language.as_deref(),
        amenbo_core::config::Paths::command_name(),
    );
    Ok(WriteAck::new(&["tasks"]))
}

/// Return one project's editable fields (name/notes/color/icon/view/archived) straight from the
/// read-model, to prefill the project settings screen. Archived projects are returned too (this
/// screen is where they get unarchived). A project that is not found (deleted, say) yields a coded
/// error.
#[tauri::command]
pub fn project_get(project_id: i64) -> Result<ProjectSettingsDto, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    let row = amenbo_core::store_engine::read::project_settings(read_model.conn(), project_id)?
        .ok_or_else(|| {
            amenbo_core::Error::not_found(format!("project '{project_id}' not found"))
        })?;
    Ok(ProjectSettingsDto {
        id: row.id,
        name: row.name,
        notes: row.notes,
        color: row.color.unwrap_or_else(|| "#9aa7b2".to_string()),
        icon: row.icon,
        view: row.default_view,
        archived: row.archived,
    })
}

/// Return the archived (but not deleted) projects straight from the read-model, for the sidebar's
/// "Archived" section. Complementary to the snapshot that supplies the active sidebar list
/// (`project_overview`, which is `archived = 0`): no project ever appears in both. Most recently
/// updated first, with id as a stable tiebreak.
#[tauri::command]
pub fn project_list_archived() -> Result<Vec<ArchivedProjectDto>, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    let rows = amenbo_core::store_engine::read::archived_projects(read_model.conn())?;
    Ok(rows
        .into_iter()
        .map(|r| ArchivedProjectDto {
            id: r.id,
            name: r.name,
            color: r.color.unwrap_or_else(|| "#9aa7b2".to_string()),
        })
        .collect())
}

/// Update a project's settings — rename, notes, color, icon, default view (same shape as the CLI's
/// `project update`, which has no icon). Only the fields that were passed are changed; None leaves a
/// field alone. `view` arrives as an enum string (list/board/calendar/timeline), and anything else is
/// an error.
///
/// The icon is three states in one argument, the way `set_facet_avatars` reads its avatars: absent
/// leaves it alone, the empty string clears it, and a `data:image/…` URL registers it. `icon_original`
/// carries the bytes that URL was baked from — the webview has the File and no OS path for it, so the
/// bytes come over the same way a dropped attachment's do — and they are ingested into the blob store
/// here, so the hash the project row records is one this store actually holds (`AMB-D-839`).
#[tauri::command]
pub fn project_update(
    project_id: i64,
    name: Option<String>,
    notes: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    icon_original: Option<Vec<u8>>,
    view: Option<String>,
) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let view = match view {
            Some(v) => Some(
                amenbo_core::model::View::parse(&v)
                    .ok_or_else(|| format!("view '{v}' is not one of list / board / calendar / timeline"))?,
            ),
            None => None,
        };
        let icon = match icon.as_deref().map(str::trim) {
            None => None,
            Some("") => Some(amenbo_core::ops::project::IconPatch::Clear),
            Some(display) => {
                // Ingested before the patch, so a store that cannot take the bytes fails before the
                // display version is written — the row never names an original that is not there.
                let source = match icon_original {
                    Some(bytes) if !bytes.is_empty() => Some(store.blobs().ingest_bytes(&bytes)?.hash),
                    _ => None,
                };
                Some(amenbo_core::ops::project::IconPatch::Set { display: display.to_string(), source })
            }
        };
        store.project_update(
            project_id,
            amenbo_core::ops::project::ProjectPatch { name, notes, view, color, icon },
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Reorder a project (the command/data layer the sidebar's drag-and-drop rests on). `position` is
/// one of `top`, `bottom`, `before`, `after`, and `before`/`after` need an `anchor_id` (the project
/// to sit next to) — drag-and-drop resolves its drop target mainly through those two. The order is
/// nothing but `project.order_key` in the single DB (the sidebar list draws in that order), and
/// `Store::project_move` (→ `ops::project::move_to`) resolves the anchor on `order_key` and computes
/// the key that goes between. The anchor is another project id in the same `project` table, and
/// always resolves.
#[tauri::command]
pub fn project_move(
    project_id: i64,
    position: String,
    anchor_id: Option<i64>,
) -> Result<WriteAck, CmdError> {
    let pos = match position.as_str() {
        "top" => amenbo_core::ops::Position::Top,
        "bottom" => amenbo_core::ops::Position::Bottom,
        "before" => amenbo_core::ops::Position::Before(
            anchor_id.ok_or("position 'before' needs an anchor_id to place against")?,
        ),
        "after" => amenbo_core::ops::Position::After(
            anchor_id.ok_or("position 'after' needs an anchor_id to place against")?,
        ),
        other => return Err(format!("position '{other}' is not one of top / bottom / before / after").into()),
    };
    with_store_mut(|store| {
        store.project_move(
            project_id, pos)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Archive or unarchive a project (same shape as the CLI's `project archive` / `unarchive`).
/// Archiving takes it out of the sidebar list (`project_overview` — live and not archived).
#[tauri::command]
pub fn project_set_archived(project_id: i64, archived: bool) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.project_set_archived(
            project_id, archived)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Delete a project **destructively** (same shape as the CLI's `project delete`). Its tasks, decisions
/// and dimensions are physically deleted with it — the op walks the subtree child-first, the schema
/// refusing to let a project go out from under a surviving child — and the `.amenbo`, the managed block
/// and the bindings entry of every folder **still pointing at it** are released (a folder re-pointed at
/// another project is that project's, and keeps all three). Keeping it around but out of sight
/// is archiving's job
/// ([`project_set_archived`]).
#[tauri::command]
pub fn project_delete(project_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.project_delete(project_id, ActorKind::Human)?;
        Ok(())
    })?;
    if let Ok(store) = open_store() {
        let _ = amenbo_core::project_teardown::teardown_deleted_project(&store, project_id);
    }
    Ok(WriteAck::new(&["tasks"]))
}

/// Folder management on the project settings screen: the folders bound to this project (folders
/// whose `.amenbo` points at it), found by reverse lookup — many folders to one project. Reads
/// `project_dirs` and flags each folder for existence (stale, moved or deleted folders come back
/// with `exists:false`). Same shape as `bound_folders` in the CLI's `project show`. Each row checks
/// its own `.amenbo` against the store, and carries a `mismatch` when the recorded slug disagrees
/// with reality — "this pointer belongs to a different store (its id may quietly name something
/// else)". **The listing is never blocked**; the id is authoritative. A folder with no pointer at
/// all comes back on the same row as `pointer_missing` (the registry still names this project, so it
/// shows up in the list, yet an AI started in that folder will not resolve here). That verdict comes
/// from core's shared path [`amenbo_core::binding::is_pointer_missing`], the same one behind the
/// CLI's `doctor` and `project show`. A pointer in the old format (`project_id` unreadable) comes
/// back as `legacy` on the same row: in the CLI, running a command in that folder lets
/// `resolve_upward` upgrade it automatically, but the GUI has no cwd and so the upgrade never gets
/// its chance. We surface it here and steer the user to a relink.
///
/// A pointer another store wrote comes back as `foreign` (`AMB-D-685`). It is read out of the
/// folder's own `.amenbo`, exactly as `mismatch` is, and not through
/// [`amenbo_core::binding::foreign_pointer`]: that one answers for a *starting point* and walks
/// upward, so a row whose own pointer is missing would be handed an ancestor's verdict and reported
/// as another store's when nothing here says so. The judgement itself is core's either way
/// ([`amenbo_core::binding::DirBinding::mismatched_store`]).
#[tauri::command]
pub fn project_bound_folders(project_id: i64) -> Result<Vec<BoundFolderDto>, CmdError> {
    let store = open_store_read()?;
    let mut folders = store.bound_folders_of(project_id)?;
    folders.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(folders
        .into_iter()
        .map(|folder| {
            let path = std::path::Path::new(&folder.dir);
            let exists = path.is_dir();
            let pointer = amenbo_core::binding::read_pointer(path);
            let mismatch = pointer
                .as_ref()
                .and_then(|b| amenbo_core::binding::slug_mismatch(&store, b))
                .map(|m| SlugMismatchDto {
                    project_id: m.project_id,
                    recorded: m.recorded,
                    actual: m.actual,
                });
            let foreign = pointer.as_ref().and_then(|b| b.mismatched_store()).map(|recorded| ForeignStoreDto {
                recorded: recorded.to_string(),
                running: amenbo_core::config::Paths::APP_NAME.to_string(),
            });
            let legacy = amenbo_core::binding::is_legacy_pointer(path);
            let pointer_missing = amenbo_core::binding::is_pointer_missing(path);
            BoundFolderDto { id: folder.id, path: folder.dir, exists, mismatch, legacy, pointer_missing, foreign }
        })
        .collect())
}

/// Folder management on the project settings screen: bind an existing folder to this **existing
/// project** (the Tauri path for `bind --project`). Places `.amenbo` in the folder, records it in
/// the store's binding table (project_dirs), and upserts the managed block in the
/// AI guidance files (AGENTS.md / CLAUDE.md). **The folder's own contents (the source) are never
/// touched.** The nested-binding guard — refuse when an ancestor is already a managed tree — is the
/// CLI `bind`'s same "respect the tree that is already there". Unlike `project_add_folder`, which
/// creates a new project, this binds a folder to a project that already exists — including a folder
/// that already named another one: re-pointing it here takes it off that project's books, because the
/// pointer this writes names one project (`Registry::claim_project_ref`).
#[tauri::command]
pub fn project_bind_folder(project_id: i64, dir: String) -> Result<WriteAck, CmdError> {
    use amenbo_core::binding::find_upward_ancestor;
    let path = std::path::Path::new(&dir);
    if !path.is_dir() {
        return Err(CmdError::from(amenbo_core::Error::not_found(format!("folder not found: {dir}"))));
    }
    let cwd = amenbo_core::binding::canonical_dir(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some((bound_dir, _)) = find_upward_ancestor(&cwd) {
        return Err(CmdError::coded(
            "binding_nested_tree",
            format!(
                "this folder is already inside an Amenbo-managed tree (bound at {}); binding a subfolder would shadow that pointer",
                bound_dir.display()
            ),
            serde_json::json!({ "path": bound_dir.display().to_string() }),
        ));
    }
    let store = open_store()?;
    amenbo_core::binding::pointer_for(&store, project_id).write(&cwd)?;
    let mut registry = store.bindings();
    registry.claim_project_ref(project_id, cwd.to_string_lossy());
    store.save_bindings(&registry)?;
    amenbo_core::agents::upsert_into_dir(
        &cwd,
        store.config.language.as_deref(),
        amenbo_core::config::Paths::command_name(),
    );
    Ok(WriteAck::new(&["projects"]))
}

/// Folder management on the project settings screen: unbind this folder (the Tauri path for
/// `unbind`). Removes only the folder's `.amenbo` pointer and Amenbo's managed block (AGENTS.md /
/// CLAUDE.md), and forgets the folder in the registry — many folders map to one project, so the
/// other folders pointing at the same project are left alone. **The store itself is never deleted**:
/// this severs a binding, it does not remove a store. Confirming the destructive part is the GUI's
/// job (plugin-dialog). For a stale folder (moved or deleted), cleaning up the registry entry still
/// works.
#[tauri::command]
pub fn project_unbind_folder(dir: String) -> Result<WriteAck, CmdError> {
    let target = std::path::PathBuf::from(&dir);
    let marker = target.join(".amenbo");
    if marker.is_file() {
        std::fs::remove_file(&marker)
            .map_err(|e| CmdError::from(format!("cannot remove {}: {e}", marker.display())))?;
    }
    let _ = amenbo_core::agents::remove_from_dir(&target);
    let mut store = open_store()?;
    let mut registry = store.bindings();
    // Read before the forgetting: these are the projects that are about to lose the folder, and after it
    // the registry can no longer say who held it.
    let owners = registry.projects_for_dir(&dir);
    let mut forgot = registry.forget_dir(&dir);
    if let Ok(canon) = amenbo_core::binding::canonical_dir(&target) {
        let canon_str = canon.to_string_lossy().to_string();
        if canon_str != dir {
            forgot += registry.forget_dir(&canon_str);
        }
    }
    if forgot > 0 {
        store.save_bindings(&registry)?;
        // The folder is gone, so the tasks and triggers that named it lose it (`AMB-D-648`,
        // `AMB-D-1284`) — the same move the CLI's `unbind` makes, and best-effort for the same reason.
        for project_id in owners {
            let _ = store.forget_gone_folders(project_id);
        }
    }
    Ok(WriteAck::new(&["projects"]))
}

/// Add a dimension (classification axis), scoped to the project and appended at the end. The GUI
/// creates it in its plain default form: single-select, unordered, no role — a generic user axis.
/// Same shape as the CLI's `dimension add`.
#[tauri::command]
pub fn dimension_add(project_id: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_add(
            project_id,
            amenbo_core::ops::dimension::NewDimension { name, ..Default::default() },
        )?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Rename a dimension — the name alone, which is the one edit the screen makes inline (the rest of the
/// axis is edited through `dimension_update`).
#[tauri::command]
pub fn dimension_rename(id: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_update(id, Some(&name), None, None, None, None, None, None, None, None, None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Rename a dimension's readable key (`AMB-D-735`) — the key alone, the slug's counterpart of
/// [`dimension_rename`]. A key is never cleared, only replaced, so there is no empty arm: core refuses
/// a shape it cannot carry outside (`invalid_dimension_slug_shape`) and a key another axis in the same
/// project already answers to (`invalid_dimension_slug_taken`), and the panel puts that refusal in
/// front of the reader rather than guessing a key of its own.
#[tauri::command]
pub fn dimension_set_slug(id: i64, slug: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_update(id, None, None, None, None, None, None, None, None, Some(&slug), None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Update a dimension's description (notes), whether one record may answer it with several values
/// (multi), whether its values are ordered (ordered), whether it is
/// the time axis (time_axis), whether it goes on the task card (show_on_card), whether it refuses
/// to be left empty (required), and which of the two entities it classifies (applies_to). Only the
/// fields passed are changed — same shape as the CLI's `dimension update`. Turning `multi` on lets a
/// record hold several of this axis's values at once (`AMB-D-826`), and core refuses the way back
/// down while any record still holds several, and refuses the pair `multi` × time axis at either
/// door; turning `ordered` on makes reordering values (`dimension_value_move`) take
/// effect; turning `time_axis` on makes that axis's values carry periods, and turning `closable` on
/// lets them be closed instead of deleted (`AMB-D-829`) — one role per axis, so the two switches are
/// the same field and never arrive together; turning `show_on_card` on
/// puts this axis on every task card, for everyone (`AMB-D-651` — the axis holds the answer, not the
/// device); turning `required` on makes a creation on this project wait until the axis is answered
/// (`AMB-D-734`), and core refuses it on an axis that offers no values; narrowing `applies_to` takes
/// the axis out of the side it no longer classifies, leaving the assignments already made there in
/// place, meaning nothing (`AMB-D-789`); turning `sequential` on makes a task on the axis wait for
/// the values ordered before its own (`AMB-D-990`), and core refuses it on an axis that is not ordered,
/// closable, single-select and classifying tasks — and, while it is on, a change taking one of those
/// away.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn dimension_update(
    id: i64,
    notes: Option<String>,
    multi: Option<bool>,
    ordered: Option<bool>,
    time_axis: Option<bool>,
    closable: Option<bool>,
    show_on_card: Option<bool>,
    required: Option<bool>,
    applies_to: Option<String>,
    sequential: Option<bool>,
) -> Result<WriteAck, CmdError> {
    // The two nominations are one field, and an axis holds one role, so the panel moves one switch at a
    // time and either arm alone says what the role becomes. Both at once is the screen's defect, not the
    // person's — refused here rather than silently letting one win.
    let role = match (time_axis, closable) {
        (Some(_), Some(_)) => {
            return Err(amenbo_core::Error::invalid(
                "an axis holds one role: pass time_axis or closable, not both",
            )
            .into())
        }
        (Some(on), None) => Some(if on { DimensionRole::TimeAxis } else { DimensionRole::None }),
        (None, Some(on)) => Some(if on { DimensionRole::Closable } else { DimensionRole::None }),
        (None, None) => None,
    };
    let cardinality = multi.map(|on| {
        if on { DimensionCardinality::Multi } else { DimensionCardinality::Single }
    });
    // A word this build does not know is the screen's defect, not the person's, so it is refused here
    // rather than silently read as `both` — the same door core's own parse holds.
    let applies_to = match applies_to.as_deref() {
        Some(word) => Some(
            amenbo_core::model::DimensionAppliesTo::parse(word)
                .ok_or_else(|| amenbo_core::Error::invalid(format!("unknown applies_to '{word}'")))?,
        ),
        None => None,
    };
    with_store_mut(|store| {
        store.dimension_update(id, None, notes.as_deref(), cardinality, ordered, role, show_on_card, required, applies_to, None, sequential)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// How many `todo` tasks raising `sequential` on this axis would hold back (`AMB-D-990`) — read before
/// the switch moves, so the confirmation the panel puts up carries the number. Counted whether or not the
/// setting is on, and over the axis as it stands: an axis the setting does not fit is refused at the
/// switch, not here.
#[tauri::command]
pub fn dimension_sequential_held(id: i64) -> Result<usize, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    let axis = amenbo_core::store_engine::read::dimension(read_model.conn(), id)?
        .ok_or_else(|| amenbo_core::Error::invalid(format!("no dimension {id}")))?;
    Ok(amenbo_core::ops::dimension::held_along_order(read_model.conn(), &axis)?)
}

/// Reorder a dimension (give the anchor dimension's id to exactly one of `before` / `after` — same
/// shape as the CLI's `dimension move`).
#[tauri::command]
pub fn dimension_move(id: i64, before: Option<i64>, after: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let pos = amenbo_core::ops::Position::from_flags(false, false, before, after)?;
        store.dimension_move(id, pos)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Delete a dimension permanently (the delete op takes its values and the task assignments on them
/// first, children before the row they hang on — same shape as the CLI's `dimension rm`).
#[tauri::command]
pub fn dimension_rm(id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_delete(id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Add a value (a choice) to a dimension, at the end (same shape as the CLI's
/// `dimension value-add`).
#[tauri::command]
pub fn dimension_value_add(dimension_id: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_value_add(dimension_id, &name, None, None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Rename a dimension value — the name alone, the value's counterpart of [`dimension_rename`].
#[tauri::command]
pub fn dimension_value_rename(value_id: i64, name: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_value_update(value_id, Some(&name), None, None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Rename a dimension value's readable key (`AMB-D-735`) — [`dimension_set_slug`] one value wide, and
/// checked for a collision within the axis, which is as far as a value's key has to be unique.
#[tauri::command]
pub fn dimension_value_set_slug(value_id: i64, slug: String) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_value_update(value_id, None, Some(&slug), None)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Replace a dimension value's period `[startOn, endOn]` wholesale (both ends inclusive,
/// `YYYY-MM-DD`) — the same landing place as the CLI's
/// `dimension value-update --start/--end/--clear-*`. `None` opens that end (`endOn: None` means
/// ongoing). The GUI's date fields always send both ends, so there is no partial-update merge to do
/// as in the CLI. A period is the payload of `role: time_axis`, so a value on a non-time_axis
/// dimension is **refused here** — following core's arrangement that the gatekeeper lives above it,
/// in the CLI and the GUI.
#[tauri::command]
pub fn dimension_value_set_period(
    value_id: i64,
    start_on: Option<String>,
    end_on: Option<String>,
) -> Result<WriteAck, CmdError> {
    let start = parse_iso_date(start_on.as_deref())?;
    let end = parse_iso_date(end_on.as_deref())?;
    with_store_mut(|store| {
        let value = store
            .dimension_value(value_id)?
            .ok_or_else(|| amenbo_core::Error::not_found(format!("dimension value '{value_id}' not found")))?;
        let role = store.dimension(value.dimension_id)?.map(|d| d.role);
        if !matches!(role, Some(amenbo_core::model::DimensionRole::TimeAxis)) {
            return Err(amenbo_core::Error::invalid("only a time-axis dimension's values carry a period")
            .into());
        }
        store.dimension_value_update(value_id, None, None, Some((start, end)))?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Close a dimension value, or open it again (`AMB-D-829`) — the panel's counterpart of the CLI's
/// `dimension value-close` / `value-reopen`. Closing retires the value from what a record is newly filed
/// under and takes nothing away: the records already on it keep it, its name, key and place stay, and a
/// filter naming it goes on resolving. Unlike a period, the role is checked by core rather than here —
/// closing *is* what the nomination means, so the refusal belongs at the door that writes it
/// (`invalid_dimension_close_not_closable`), together with the one keeping a required axis answerable
/// (`invalid_dimension_close_last_open`). Reopening asks for nothing.
#[tauri::command]
pub fn dimension_value_set_closed(value_id: i64, closed: bool) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_value_set_closed(value_id, closed)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Turn `YYYY-MM-DD` into a date. An empty string (a date field the user cleared) opens that end,
/// just as `None` does.
fn parse_iso_date(s: Option<&str>) -> Result<Option<NaiveDate>, CmdError> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d").map(Some).map_err(|_| {
            CmdError::from(amenbo_core::Error::invalid(format!("'{s}' is not a date (expected YYYY-MM-DD)")))
        }),
    }
}

/// Reorder a dimension value (give the anchor value's id to exactly one of `before` / `after` — same
/// shape as the CLI's `dimension value-move`).
#[tauri::command]
pub fn dimension_value_move(value_id: i64, before: Option<i64>, after: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let pos = amenbo_core::ops::Position::from_flags(false, false, before, after)?;
        store.dimension_value_move(value_id, pos)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Delete a dimension value permanently (the delete op takes the task assignments on it first — same
/// shape as the CLI's `dimension value-rm`). `reassign_to` names another value of the same axis to move
/// those assignments to, which a required axis demands whenever there are any.
#[tauri::command]
pub fn dimension_value_rm(value_id: i64, reassign_to: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.dimension_value_delete(value_id, reassign_to)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]))
}

/// Assign a dimension value to a task (on a single-select dimension this replaces whatever was
/// assigned on that axis — same shape as the CLI's `dimension set`).
#[tauri::command]
pub fn task_set_dimension_value(task_id: i64, value_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.set_task_dimension_value(task_id, value_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// Take a particular dimension value off a task (a no-op if it was not assigned — same shape as the
/// CLI's `dimension unset`).
#[tauri::command]
pub fn task_unset_dimension_value(task_id: i64, value_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.unset_task_dimension_value(task_id, value_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(task_id))
}

/// The dimension assignments a task currently carries (`dimensionId`→`valueId`), straight from the
/// read-model. The detail pane's assignment selects use it to reflect the current value.
#[tauri::command]
pub fn task_dimensions(task_id: i64) -> Result<Vec<TaskDimensionAssignmentDto>, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    let rows = amenbo_core::store_engine::read::task_dimension_assignments(read_model.conn(), task_id)?;
    Ok(rows
        .into_iter()
        .map(|(dimension_id, value_id)| TaskDimensionAssignmentDto { dimension_id, value_id })
        .collect())
}

/// Assign a dimension value to a decision — the decision side of [`task_set_dimension_value`]
/// (`AMB-D-781`). On a single-select dimension this replaces whatever was assigned on that axis.
#[tauri::command]
pub fn decision_set_dimension_value(decision_id: i64, value_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.set_decision_dimension_value(decision_id, value_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id))
}

/// Take a particular dimension value off a decision (a no-op if it was not assigned). Unconditional:
/// `required` bites where a creation is finished, and a decision has none (`AMB-D-781`).
#[tauri::command]
pub fn decision_unset_dimension_value(decision_id: i64, value_id: i64) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        store.unset_decision_dimension_value(decision_id, value_id)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["decisions"]).decision(decision_id))
}

/// The dimension assignments a decision currently carries (`dimensionId`→`valueId`), straight from
/// the read-model — [`task_dimensions`] on the decision side.
#[tauri::command]
pub fn decision_dimensions(decision_id: i64) -> Result<Vec<DecisionDimensionAssignmentDto>, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    let rows = amenbo_core::store_engine::read::decision_dimension_assignments(read_model.conn(), decision_id)?;
    Ok(rows
        .into_iter()
        .map(|(dimension_id, value_id)| DecisionDimensionAssignmentDto { dimension_id, value_id })
        .collect())
}

/// How many of a project's tasks answer one dimension with one value. The management panel reads it
/// before removing a value from a required axis, to know whether to ask where the tasks move to.
#[tauri::command]
pub fn dimension_value_task_count(project_id: i64, dimension_id: i64, value_id: i64) -> Result<usize, CmdError> {
    let store = open_store_read()?;
    let read_model = store.read_model();
    Ok(amenbo_core::store_engine::read::dimension_value_task_count(
        read_model.conn(),
        project_id,
        dimension_id,
        value_id,
    )?)
}

/// Assign the task to a facet (`kind=Some("ai")` means the person's AI — it lands in the mailbox),
/// or clear it (`kind=None`). Assignment is on the facet alone. Idempotent — same facet is a no-op —
/// because `set_task_assignee` commits in a transaction of its own, so calling it with an unchanged
/// value would still move `updated_at`. From the GUI, the path that actually gets used is "hand it
/// to my AI".
#[tauri::command]
pub fn task_assign(id: i64, kind: Option<String>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let kind_arg = facet_arg(kind.as_deref())?;
        let noop = store.task(id)?.is_some_and(|t| t.assignee_kind == kind_arg);
        if !noop {
            store.set_task_assignee(id, kind_arg, ActorKind::Human)?;
        }
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// A facet as the GUI names it (`"human"` / `"ai"`), or `None` for nobody.
fn facet_arg(kind: Option<&str>) -> Result<Option<ActorKind>, CmdError> {
    match kind {
        Some("ai") => Ok(Some(ActorKind::Ai)),
        Some("human") => Ok(Some(ActorKind::Human)),
        Some(other) => Err(format!("facet '{other}' is not one of human / ai").into()),
        None => Ok(None),
    }
}

/// Set the role the task is worked under; `role_id=None` takes it off. Same shape as the CLI's
/// `task update --role/--clear-role`, and refused the same way for a role of another project's
/// automation.
#[tauri::command]
pub fn task_set_role(id: i64, role_id: Option<i64>) -> Result<WriteAck, CmdError> {
    with_store_mut(|store| {
        let patch = match role_id {
            None => amenbo_core::ops::task::TaskPatch { clear_role: true, ..Default::default() },
            Some(role_id) => amenbo_core::ops::task::TaskPatch { role_id: Some(role_id), ..Default::default() },
        };
        store.update_task(id, patch)?;
        Ok(())
    })?;
    Ok(WriteAck::new(&["tasks"]).task(id))
}

/// **The roles a task of this project can be worked under**: every role defined in the project's
/// automations, automation by automation in the order they were placed in, each in the order it is
/// defined in. An archived automation's roles come too, marked as such: a run's picture still names
/// them, and a task already filed with one still shows it, but the task editor offers none of them as a
/// new choice (`taskRoleChoices`). Empty for a project with no role, which is what keeps the task
/// editor's role field off.
#[tauri::command]
pub fn project_roles(project_id: i64) -> Result<Vec<TaskRoleDto>, CmdError> {
    let store = open_store_read()?;
    let conn = store.read_model().conn();
    let mut out = Vec::new();
    for (automation_id, _) in amenbo_core::store_engine::read::automation_siblings(conn, project_id, None)? {
        let Some(automation) = amenbo_core::store_engine::read::automation(conn, automation_id)? else { continue };
        for role in amenbo_core::store_engine::read::automation_roles_of(conn, automation_id)? {
            out.push(TaskRoleDto {
                id: role.id,
                name: role.name,
                icon: role.icon,
                automation_id,
                automation_name: automation.name.clone(),
                automation_archived: automation.archived,
            });
        }
    }
    Ok(out)
}

/// Rewrite this person's facet display names (the roster — `config.human_name` / `ai_name`). `human`
/// and `ai` are each set only when they are `Some` and non-empty; `None` or empty leaves that facet
/// alone. Both None does nothing. Does nothing if there is no store yet (we never quietly genesis
/// one).
fn write_facet_names(human: Option<&str>, ai: Option<&str>) -> Result<(), CmdError> {
    let human = human.map(str::trim).filter(|s| !s.is_empty());
    let ai = ai.map(str::trim).filter(|s| !s.is_empty());
    if human.is_none() && ai.is_none() {
        return Ok(());
    }
    ensure_migrated()?;
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_none() && !paths.store_file.exists() {
        return Ok(());
    }
    let mut store = Store::open_at(paths)?;
    if let Some(h) = human {
        store.config.set("human_name", h)?;
    }
    if let Some(a) = ai {
        store.config.set("ai_name", a)?;
    }
    store.save_config()?;
    Ok(())
}

/// Change the user's language `config.language`. Nobody is asked for it on a first launch: the front
/// end settles it from the OS through this same command, and the settings screen changes it
/// afterwards. The language lives in the user-level global `config.json`, outside the store, so it
/// can be written whether or not a store exists. When the front end applies the `language` in the
/// snapshot we return, i18n switches over **without a restart**, with no help from `watch_store`. The change is also carried into the managed block of
/// AGENTS.md and CLAUDE.md in every bound directory — closing the gap where the GUI switched to
/// English while the AI kept being told Japanese. That part is best-effort and re-syncs only the
/// directories the registry knows about (unregistered ones fall into line at the next bind).
///
/// **The native menu is rebuilt here too** ([`crate::menu::build`]). It is assembled from the words
/// Rust holds rather than from the webview's dictionary (`AMB-D-396`) and was built once, as the app
/// came up — so a language changed afterwards left the menu bar in the language before it, on the one
/// surface the reader cannot refresh. Rebuilding is best-effort for the same reason the managed
/// blocks are: the language is already saved, and a menu that did not come back is a menu in the old
/// words rather than a setting that failed.
///
/// **It is posted to the main thread**, where menu items may be made at all on macOS and Linux — this
/// command touches the store, so it runs on the store thread ([`crate::store_worker`]).
#[tauri::command]
pub fn config_set_language(app: tauri::AppHandle, language: String) -> Result<WriteAck, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config
        .set("language", language.trim())
        ?;
    config.save(&paths.config_file)?;
    let lang_code = config.language.as_deref();
    let registry = open_store_read().map(|s| s.bindings()).unwrap_or_default();
    for dir in registry.all_dirs() {
        amenbo_core::agents::upsert_into_dir(
            std::path::Path::new(&dir),
            lang_code,
            amenbo_core::config::Paths::command_name(),
        );
    }
    let handle = app.clone();
    let posted = app.run_on_main_thread(move || match crate::menu::build(&handle) {
        // `build` reads the language back off the config file that was just saved, so nothing has to
        // be carried in here.
        Ok(menu) => {
            if let Err(e) = handle.set_menu(menu) {
                tracing::warn!(error = %e, "the menu was rebuilt but not put up; it stays in the old language");
            }
        }
        Err(e) => tracing::warn!(error = %e, "the menu was not rebuilt; it stays in the old language"),
    });
    if let Err(e) = posted {
        tracing::warn!(error = %e, "the menu rebuild was not posted; it stays in the old language");
    }
    Ok(WriteAck::new(&[]))
}

/// Switch the level of perf instrumentation (`config.perf_log`) from the settings screen. The values
/// are `off`, `budget-only` and `verbose`. Saves to config.json and then `reload`s the running
/// tracing filter, so it takes effect **without a restart** (if `AMENBO_PERF` is set in the
/// environment, it wins).
#[tauri::command]
pub fn config_set_perf_log(mode: String) -> Result<WriteAck, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config.set("perf_log", mode.trim())?;
    config.save(&paths.config_file)?;
    crate::perf::reload(config.perf_log);
    Ok(WriteAck::new(&[]))
}

/// Turn update checking on or off from the settings screen. A thin wrapper straight onto core's
/// `Config::set("update_check", …)` (on by default). The next snapshot reflects the new value in
/// `updateCheck`, and when it is off, upstream latest.json is no longer queried.
#[tauri::command]
pub fn config_set_update_check(enabled: bool) -> Result<WriteAck, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config.set("update_check", if enabled { "true" } else { "false" })?;
    config.save(&paths.config_file)?;
    Ok(WriteAck::new(&[]))
}

/// Change the view a new project opens in (`config.default_view`) from the settings screen. A thin
/// wrapper onto core's `Config::set("default_view", …)`, which is where a value outside
/// list|board|calendar|timeline is refused. What it moves is the answer for a project created
/// without a view of its own — every project that already exists keeps the one it carries, so
/// nothing on screen changes until the next project is made.
#[tauri::command]
pub fn config_set_default_view(view: String) -> Result<WriteAck, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config.set("default_view", view.trim())?;
    config.save(&paths.config_file)?;
    Ok(WriteAck::new(&[]))
}

/// Turn "start when I log in" on or off from the settings screen (`AMB-D-541`).
///
/// Two things move, and the order between them is the whole of the error handling: the OS
/// registration is written first ([`crate::autostart::set`]) and `config.autostart` only after it
/// came back. A registration that could not be written therefore leaves the config saying what is
/// true — off — rather than a switch that reads on over a login that starts nothing. There is no
/// `config set` key for the field for the same reason: the CLI cannot write the OS half, so it has
/// no honest way to move this one.
///
/// A development build never reaches here (the section holding the switch is not built on that
/// channel); if something calls it anyway, `autostart::set` refuses and nothing is saved.
#[tauri::command]
pub fn config_set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<WriteAck, CmdError> {
    crate::autostart::set(&app, enabled)?;
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config.autostart = enabled;
    config.save(&paths.config_file)?;
    Ok(WriteAck::new(&[]))
}

/// Write the roster's two avatars (human / AI): the display version into `config.human_avatar` /
/// `ai_avatar`, and the image the user picked into the blob store, named on that facet's
/// `*_avatar_source` (`AMB-D-839`). Each argument has three states: `None` leaves that facet alone,
/// `Some(("", _))` clears it (back to the identicon), and `Some((dataUrl, _))` sets it. Unlike display
/// names ([`write_facet_names`]), an avatar **can be cleared**, so an empty string and an absent key
/// mean different things. Format and size limits are checked by core's
/// [`amenbo_core::config::validate_avatar`] before anything is written, and the two halves go in
/// together through [`amenbo_core::config::Config::set_avatar`], so a display version never stands
/// beside the previous image's original. A facet handed no bytes keeps a display version alone —
/// which is what happens when the caller has no original to keep.
fn write_facet_avatars(
    human: Option<(&str, Option<&[u8]>)>,
    ai: Option<(&str, Option<&[u8]>)>,
) -> Result<(), CmdError> {
    if human.is_none() && ai.is_none() {
        return Ok(());
    }
    for (key, v) in [("human_avatar", human), ("ai_avatar", ai)] {
        if let Some(val) = v.map(|(display, _)| display.trim()).filter(|s| !s.is_empty()) {
            amenbo_core::config::validate_avatar(key, val)?;
        }
    }
    ensure_migrated()?;
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_none() && !paths.store_file.exists() {
        return Ok(());
    }
    let mut store = Store::open_at(paths)?;
    for (kind, arg) in [(ActorKind::Human, human), (ActorKind::Ai, ai)] {
        let Some((display, source)) = arg else { continue };
        let display = Some(display.trim()).filter(|s| !s.is_empty());
        // The original goes in only beside a display version: clearing takes both away.
        let hash = match (display, source) {
            (Some(_), Some(bytes)) => Some(store.blobs().ingest_bytes(bytes)?.hash),
            _ => None,
        };
        store.config.set_avatar(kind, display, hash.as_deref())?;
    }
    store.save_config()?;
    Ok(())
}

/// Set or clear the per-facet (human / AI) avatars from the settings screen. The counterpart of
/// [`write_facet_names`] for display names: the roster's two faces live in config. For each facet, an
/// absent key leaves it alone, an empty string clears it, and a data URL sets it. `human_source` /
/// `ai_source` carry the bytes of the image the user picked, kept as the original beside the display
/// version the front end shrank (`AMB-D-839`); a facet sent no bytes is registered with a display
/// version alone.
#[tauri::command]
pub fn set_facet_avatars(
    human_avatar: Option<String>,
    ai_avatar: Option<String>,
    human_source: Option<Vec<u8>>,
    ai_source: Option<Vec<u8>>,
) -> Result<WriteAck, CmdError> {
    write_facet_avatars(
        human_avatar.as_deref().map(|d| (d, human_source.as_deref())),
        ai_avatar.as_deref().map(|d| (d, ai_source.as_deref())),
    )?;
    Ok(WriteAck::new(&[]))
}

/// Rewrite the roster's two display names (human / AI) from the settings screen; config is
/// authoritative for display names. Only a facet given as `Some(non-empty)` is updated; the other is
/// left alone. Both None or empty is an error — a call that would change nothing is refused.
#[tauri::command]
pub fn set_facet_names(human_name: Option<String>, ai_name: Option<String>) -> Result<WriteAck, CmdError> {
    let human = human_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let ai = ai_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if human.is_none() && ai.is_none() {
        return Err("a display name cannot be empty".into());
    }
    write_facet_names(human, ai)?;
    Ok(WriteAck::new(&[]))
}

/// The cancellation flag for the whole-store operations (backup/restore/export). "Abort" in the
/// progress modal raises it through [`cancel_data_op`], and core's per-store progress callback reads
/// it at each boundary and `Break`s. Every operation resets it to false when it starts, so a
/// cancellation never carries over into the next one.
static DATA_OP_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Abort a running whole-store backup/restore at the next store boundary ("Abort" in the progress
/// modal). Core leaves nothing half-applied: a backup deletes its unfinished archive, and a restore
/// rolls back every swap it had completed.
#[tauri::command]
pub fn cancel_data_op() {
    DATA_OP_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Return `config.language` (or `None` when unset) **without opening the store**. Normally the UI
/// language rides in the snapshot — but a store that a newer build has moved past yields no
/// snapshot, and the restart screen still has to speak the user's language. `config.json` is a file
/// of its own, outside the store, and can be read without passing the version gate.
#[tauri::command]
pub fn ui_language() -> Option<String> {
    amenbo_core::config::Paths::resolve()
        .ok()
        .and_then(|p| amenbo_core::config::Config::load(&p.config_file).language)
}

/// Exit this process and launch the same executable again (the button on the restart screen). A
/// long-running GUI that a newer process has overtaken is nothing but **an old process still sitting
/// in memory**: the GUI and the CLI ship together, so the executable on disk is already the new
/// version, and relaunching `current_exe` simply becomes it (on Linux the updated AppImage takes
/// the same path, so only the running process is stale). This is not self-update: it touches no
/// network and fetches no new binary — it relaunches what is already there, and the user is the one
/// who presses it.
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

/// What the startup migration is doing. The front end asks **first thing** at startup and, if it is
/// `running`, goes to the migration screen without reading the store (`idle` is the normal case —
/// straight into the app). After that it follows the `migration-changed` / `migration-progress`
/// events — subscribing alone is not enough, because the phase can advance before the window is even
/// mounted.
#[tauri::command]
pub fn migration_status() -> crate::migrate::MigrationStatusDto {
    crate::migrate::status()
}

/// Retry a failed migration ("Retry" on the migration screen). A failure means it was rolled back
/// whole and the store still stands exactly as it did before it began (core's envelope), so once
/// whatever was in the way is cleared — freeing disk space, say — the same path can simply be walked
/// again. On success, the store's resident threads (watching, GC), which the first launch skipped,
/// are started here. Heavy I/O goes off the main thread via `spawn_blocking`.
#[tauri::command]
pub async fn migration_retry(app: tauri::AppHandle) -> Result<(), CmdError> {
    crate::migrate::begin();
    tauri::async_runtime::spawn_blocking(move || {
        if crate::migrate::run(&app) {
            crate::start_store_threads(app.clone());
        }
    })
    .await
    .map_err(|e| CmdError::from(format!("retrying the migration did not finish: {e}")))?;
    Ok(())
}

/// Map core's [`amenbo_core::progress::Phase`] to the stable string the GUI localizes.
fn phase_str(phase: amenbo_core::progress::Phase) -> &'static str {
    use amenbo_core::progress::Phase;
    match phase {
        Phase::Snapshotting => "snapshotting",
        Phase::Blobs => "blobs",
        Phase::Unpacking => "unpacking",
        Phase::Verifying => "verifying",
        Phase::Exporting => "exporting",
        Phase::Copying => "copying",
        Phase::Migrating => "migrating",
    }
}

/// A progress sink: it streams progress to the webview as `data-progress` events, and returns
/// `Break` to cancel when [`DATA_OP_CANCEL`] is raised. It owns its `window`, so it is `'static` and
/// can be handed to `spawn_blocking`.
fn progress_sink(
    window: tauri::Window,
) -> impl FnMut(&amenbo_core::progress::Progress) -> std::ops::ControlFlow<()> {
    use tauri::Emitter;
    move |p| {
        let _ = window.emit("data-progress", DataProgressDto::of(p));
        if DATA_OP_CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    }
}

impl DataProgressDto {
    /// Map a tick from core into the shape the webview can be fed.
    pub fn of(p: &amenbo_core::progress::Progress) -> Self {
        DataProgressDto {
            phase: phase_str(p.phase).to_string(),
            done: p.done as u32,
            total: p.total.map(|t| t as u32),
        }
    }
}

/// "Back up everything" under Settings > Data: write this machine's store out as a single, verified
/// archive (core's [`amenbo_core::archive::backup_from`]). The GUI is a thin wrapper, streaming
/// progress to the progress modal as `data-progress` events. The heavy I/O (VACUUM, verification)
/// goes off the main thread via `spawn_blocking` so the progress modal never freezes.
#[tauri::command]
pub async fn run_backup(window: tauri::Window, path: String) -> Result<BackupReportDto, CmdError> {
    DATA_OP_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || -> Result<BackupReportDto, CmdError> {
        let Some(source) = amenbo_core::archive::enumerate_store() else {
            return Err(CmdError::from(
                "this device holds no store to back up".to_string(),
            ));
        };
        let mut progress = progress_sink(window);
        let report =
            amenbo_core::archive::backup_from(&source, std::path::Path::new(&path), &mut progress)?;
        Ok(BackupReportDto { path: report.path, bytes: report.bytes as usize })
    })
    .await
    .map_err(|e| CmdError::from(format!("the backup did not finish: {e}")))?
}

/// "Restore everything" under Settings > Data (**destructive**). Swaps the whole store for the one
/// carried in a `.amenbo-backup` archive, migrating it forward to this build's generation on the way
/// (core's [`amenbo_core::archive::restore_into`]: stage-and-swap, rollback on failure, and the old
/// source of truth set aside under a timestamp). Progress goes to the progress modal as events, and
/// the heavy I/O goes off the main thread via `spawn_blocking`. On success the front end rebuilds
/// the screen by invalidating every query and refetching the snapshot.
#[tauri::command]
pub async fn run_restore(window: tauri::Window, path: String) -> Result<RestoreReportDto, CmdError> {
    DATA_OP_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || -> Result<RestoreReportDto, CmdError> {
        let stamp = Timestamp::now().0.format("%Y%m%dT%H%M%SZ").to_string();
        let mut progress = progress_sink(window);
        let report = amenbo_core::archive::restore_into(
            std::path::Path::new(&path),
            &stamp,
            &amenbo_core::archive::restore_dest(),
            &mut progress,
        )?;
        let m = report.migration;
        let migration = m.migrated().then(|| MigrationRunDto {
            from: m.from,
            to: m.to,
            applied: m.applied.iter().map(|s| s.to_string()).collect(),
        });
        Ok(RestoreReportDto {
            previous_saved_to: report.previous_saved_to,
            blobs: report.blobs,
            skins: report.skins,
            superseded: report.superseded.len(),
            migration,
        })
    })
    .await
    .map_err(|e| CmdError::from(format!("the restore did not finish: {e}")))?
}

/// The progress sink for export (the sibling of [`progress_sink`]). It emits `data-progress` only
/// for store-boundary ticks (those with `total` set to `Some`); export's in-row cancel-poll ticks
/// (`total` of `None`, once every 256 rows) are used for the cancellation check alone and never
/// reach the progress modal — so even on a huge store the modal does not flicker and the IPC channel
/// does not flood. It owns its `window`, so it is `'static` and can be handed to `spawn_blocking`.
fn boundary_progress_sink(
    window: tauri::Window,
) -> impl FnMut(&amenbo_core::progress::Progress) -> std::ops::ControlFlow<()> {
    use tauri::Emitter;
    move |p| {
        if p.total.is_some() {
            let _ = window.emit("data-progress", DataProgressDto::of(p));
        }
        if DATA_OP_CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    }
}

/// "Export" under Settings > Data: write everything on this machine out into an **export
/// directory** (core's [`amenbo_core::export::export_bundle`], bounded memory) — an `export.json`
/// plus an `attachments/` directory holding the attachment files themselves. There is no import, so
/// this bundle *is* the artifact you migrate with, and without the files themselves nothing has
/// really been carried out. The destination is the `path` chosen in the front end's dialog (an
/// existing path is refused). Progress is streamed to the progress modal as `data-progress` events,
/// and `cancel_data_op` can stop it partway (core builds the export aside and only renames it into
/// place once whole, so an abort or failure leaves no directory at all rather than a truncated one).
/// Heavy I/O goes off the main thread via `spawn_blocking`.
#[tauri::command]
pub async fn run_export(window: tauri::Window, path: String) -> Result<ExportReportDto, CmdError> {
    DATA_OP_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    let out = std::path::PathBuf::from(&path);
    let report = tauri::async_runtime::spawn_blocking(move || {
        let mut progress = boundary_progress_sink(window);
        amenbo_core::export::export_bundle(&out, &mut progress).map_err(CmdError::from)
    })
    .await
    .map_err(|e| CmdError::from(format!("the export did not finish: {e}")))??;

    Ok(ExportReportDto {
        path: report.path,
        bytes: report.bytes as usize,
        attachments: report.attachments as usize,
        missing: report.missing as usize,
    })
}

/// Raise an OS notification. macOS delivers it ourselves through UNUserNotificationCenter, Windows
/// through notify-rust, and Linux through `tauri-plugin-notification` (D-Bus). If the OS drops it —
/// permission not granted, say — that is not fatal (the app has no sound of its own; the sound is the
/// OS notification's).
///
/// A toast is only ever about one thing — something arrived in the inbox — so it carries nothing
/// besides its words, and a click on it lands on the board's inbox wherever one is answered at all.
#[tauri::command]
#[cfg_attr(target_os = "macos", allow(unused_variables))]
pub fn notify_os(app: tauri::AppHandle, title: String, body: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        crate::macos_notify::send(&title, &body);
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows_notify::send(&app, title, body);
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        // The plugin's toast carries no click of ours, so there is nowhere here for a click to land.
        use tauri_plugin_notification::NotificationExt;
        app.notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map_err(|e| e.to_string())
    }
}

/// After the binary is updated, the `CLAUDE.md` / `AGENTS.md` of a bound folder can be left holding
/// an older managed block. A read-only command that lists those for the GUI over **the same core
/// detection path** as the CLI's `doctor` (`agents::stale_bound_blocks`) — no side effects, nothing
/// rewritten.
#[tauri::command]
pub fn stale_managed_blocks() -> Result<Vec<StaleBlockDto>, CmdError> {
    let current = amenbo_core::agents::MANAGED_BLOCK_VERSION;
    Ok(amenbo_core::agents::stale_bound_blocks(&open_store_read()?.bindings())
        .into_iter()
        .map(|s| StaleBlockDto { dir: s.dir, file: s.file.to_string(), version: s.version, current })
        .collect())
}

/// Re-sync stale managed blocks to the current version, over **the same core path** as the CLI's
/// `sync-guide` (`agents::resync_bound_blocks`). Give it a `dir` for one folder; omit it for every
/// bound folder. Low churn — it writes only when the content actually changes — and each folder's
/// language label is preserved, never degraded. Nothing outside the markers is touched. It writes
/// `CLAUDE.md` / `AGENTS.md` on the filesystem and leaves the store alone, so there is no snapshot to
/// refetch (and no `WriteAck` to return).
#[tauri::command]
pub fn resync_managed_blocks(dir: Option<String>) -> Result<ResyncReportDto, CmdError> {
    let report = amenbo_core::agents::resync_bound_blocks(
        &open_store_read()?.bindings(),
        dir.as_deref(),
        amenbo_core::config::Paths::command_name(),
    );
    Ok(ResyncReportDto {
        scanned: report.scanned as u32,
        updated: report
            .updated
            .into_iter()
            .map(|(dir, file)| ResyncedDto { dir, file: file.to_string() })
            .collect(),
    })
}

/// A read-only command listing the bound-folder rows that no living project claims — the debris a
/// deleted project left behind in the index. Over **the same core detection path** as the CLI's
/// `doctor` (`binding::orphan_dirs`). No other GUI surface can show these, structurally: the folder
/// list ([`project_bound_folders`]) does its reverse lookup per project, so a row with no claimant
/// appears under no project at all. (`legacy` and `pointer_missing` show up in the folder list;
/// stale managed blocks in the [`stale_managed_blocks`] banner.)
#[tauri::command]
pub fn orphan_bindings() -> Result<Vec<String>, CmdError> {
    Ok(amenbo_core::binding::orphan_dirs(&open_store_read()?))
}

/// Forget the debris folder rows in the index (over **the same core path** as the CLI's
/// `doctor --fix`, `Store::forget_orphan_dirs`). It drops rows in the binding table and nothing
/// else — not the folder's contents, not its `.amenbo` — so it is not destructive and asks for no
/// confirmation (the CLI does not either). Returns how many were forgotten. Since the only rows it
/// touches are the ones no project claims, not a single row of a living project's reads (the
/// snapshot, the folder list) moves — so it returns no `WriteAck`: there is nothing to refetch.
#[tauri::command]
pub fn forget_orphan_bindings() -> Result<u32, CmdError> {
    let store = open_store()?;
    Ok(store.forget_orphan_dirs()? as u32)
}

impl From<&amenbo_core::validate::DoctorIssue> for DoctorIssueDto {
    fn from(i: &amenbo_core::validate::DoctorIssue) -> Self {
        Self {
            kind: i.kind.as_str().to_string(),
            severity: i.severity.to_string(),
            target: i.target.clone(),
            params: i.params.clone(),
        }
    }
}

/// A read-only command listing the issues where a bound folder's `.amenbo` is broken (old format, or
/// gone). The GUI calls it **once, at app startup**, and adds the rows to the startup health banner
/// (the fix, [`repair_pointers`], can be pressed right there in the banner). It is deliberately not
/// folded into the snapshot ([`StartupHealthDto`]), because the snapshot is rebuilt on every
/// store-changed tick, and inspecting the environment — an FS walk per bound folder — has no
/// business on that path. Detection goes through core's
/// [`amenbo_core::doctor::pointer_issues`] alone, so what surfaces here and what surfaces on the
/// doctor screen ([`doctor_report`]) always agree.
#[tauri::command]
pub fn pointer_issues() -> Result<Vec<DoctorIssueDto>, CmdError> {
    Ok(amenbo_core::doctor::pointer_issues(&open_store_read()?)
        .iter()
        .map(DoctorIssueDto::from)
        .collect())
}

/// Walk the bound git repositories and do what [`amenbo_core::hooks::reconcile`] says about each — the
/// GUI's half of it, where the CLI's is `lint_hook_setup`. Returns whether any of them left the one
/// question live.
///
/// The CLI acts on the repository it was run in. The GUI has no cwd, so it walks every bound folder,
/// taking each folder's own `.amenbo` as the answer to which project it belongs to — the same question an
/// AI started in that folder would resolve. A folder that is not a git repository has no hooks to have and
/// nothing to do.
///
/// This walk is what makes a `yes` device-wide: it reaches the folders bound long after the answer was
/// given, at the next startup, asking nothing. Judgment stays in core — this only carries
/// out what `reconcile` returns, and `Ask` is the only answer that needs a user. Installing is best-effort:
/// a hook is a convenience, and failing the startup over one would help no one.
fn sweep_bound_repos(store: &Store, consent: Option<amenbo_core::hooks::HookConsent>, can_ask: bool) -> bool {
    use amenbo_core::hooks::{self, HookAction};

    let cmd = amenbo_core::config::Paths::command_name();
    let mut question_is_live = false;
    for dir in store.bindings().all_dirs() {
        let path = std::path::Path::new(&dir);
        let Some(project_id) = amenbo_core::binding::read_pointer(path).and_then(|b| b.project_id) else {
            continue;
        };
        let Some(states) = hooks::probe(path) else { continue };
        let opted_out = store.hook_opted_out(project_id).unwrap_or(false);
        match hooks::reconcile(&hooks::HookContext { states: Some(states), consent, opted_out, can_ask }) {
            HookAction::Nothing => {}
            HookAction::Install => {
                let _ = hooks::install(path, cmd);
            }
            HookAction::Ask => question_is_live = true,
        }
        // Heal a block of ours left damaged or stale — the corruption reconcile steps past, since any
        // marker reads to it as a managed slot. It writes only when something is broken, and records what it
        // restored (in session_hook_repairs) so the banner can warn the block had been changed and is back.
        record_hook_repairs(&dir, &hooks::restore_blocks(path, cmd, consent, opted_out));
    }
    question_is_live
}

/// Per bound folder, the names of the slots restored there this session: `(dir, slot names)`.
type HookRepairLog = Vec<(String, Vec<String>)>;

/// What [`restore_blocks`](amenbo_core::hooks::restore_blocks) put back this session, per bound folder — a
/// transient the standing report ([`hook_notices`]) reads to warn about, since a healed block leaves no
/// damage on disk to detect after the fact. Accumulated (a second sweep that heals nothing does not erase
/// the first), and deduped, so [`hook_offer`]'s startup sweep firing twice under StrictMode still reports
/// each repair once.
fn session_hook_repairs() -> &'static std::sync::Mutex<HookRepairLog> {
    static REPAIRS: std::sync::OnceLock<std::sync::Mutex<HookRepairLog>> = std::sync::OnceLock::new();
    REPAIRS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Record the slots [`restore_blocks`](amenbo_core::hooks::restore_blocks) healed in `dir`, merged into any
/// already recorded for it. A no-op when nothing was restored.
fn record_hook_repairs(dir: &str, restored: &[amenbo_core::hooks::HookSlot]) {
    if restored.is_empty() {
        return;
    }
    let mut all = session_hook_repairs().lock().unwrap_or_else(|e| e.into_inner());
    let entry = match all.iter_mut().find(|(d, _)| d == dir) {
        Some(entry) => &mut entry.1,
        None => {
            all.push((dir.to_string(), Vec::new()));
            &mut all.last_mut().expect("just pushed").1
        }
    };
    for slot in restored {
        let name = slot.name().to_string();
        if !entry.contains(&name) {
            entry.push(name);
        }
    }
}

/// The slots restored in `dir` so far this session (empty when none).
fn hook_repairs_for(dir: &str) -> Vec<String> {
    session_hook_repairs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(d, _)| d == dir)
        .map(|(_, slots)| slots.clone())
        .unwrap_or_default()
}

/// The one question the GUI should ask about the lint hooks, or `None` when there is nothing to ask —
/// which is the overwhelmingly common case, since it can only ever be asked once on this device.
///
/// The GUI calls it **once, at app startup**, for the reason [`pointer_issues`] is called there and not on
/// the snapshot path: probing costs a `git` spawn per folder, and the environment does not change on a
/// store tick. The same call is what carries an answer already given out to the folders bound since.
///
/// The store is opened read-only ([`open_store_read`]) — the sweep reads the bindings and each
/// project's opt-out and writes nothing back to it (`AMB-D-857`). What it does write is on disk
/// beside the repositories: the hook blocks it installs and heals, and the in-process log of what it
/// restored ([`session_hook_repairs`]).
#[tauri::command]
pub fn hook_offer() -> Result<Option<HookOfferDto>, CmdError> {
    let store = open_store_read()?;
    let live = sweep_bound_repos(&store, store.config.hook_consent, true);
    Ok(live.then(|| HookOfferDto { cmd: amenbo_core::config::Paths::command_name().to_string() }))
}

/// Where the lint is not running — the GUI's third channel for it, alongside the CLI's `--json` field and
/// stderr line. This is the standing report ([`amenbo_core::hooks::setup_notice`]), not [`hook_offer`]'s
/// one-time question: it tells and offers no button, because the answer to it was either already given or
/// already declined.
///
/// The GUI calls it **once, after [`hook_offer`] has had its turn**, and that order is the point rather
/// than a detail of scheduling. `hook_offer`'s sweep both installs the hooks a yes wired and heals the
/// damaged blocks it found (recording them in [`session_hook_repairs`]); this then probes the disk that
/// sweep *changed*, so `unwired` names only slots still without a block, and `restored` names what the
/// sweep just put back. A notice computed before the sweep would report slots that are now wired, and would
/// miss the repairs entirely.
#[tauri::command]
pub fn hook_notices() -> Result<Vec<HookNoticeDto>, CmdError> {
    use amenbo_core::hooks;

    let store = open_store_read()?;
    let cmd = amenbo_core::config::Paths::command_name();
    let consent = store.config.hook_consent;
    let mut notices = Vec::new();
    for dir in store.bindings().all_dirs() {
        let path = std::path::Path::new(&dir);
        let Some(project_id) = amenbo_core::binding::read_pointer(path).and_then(|b| b.project_id) else {
            continue;
        };
        let opted_out = store.hook_opted_out(project_id).unwrap_or(false);
        let unwired: Vec<String> = hooks::setup_notice(hooks::probe(path), consent, opted_out)
            .map(|n| n.unwired.iter().map(|s| s.name().to_string()).collect())
            .unwrap_or_default();
        let restored = hook_repairs_for(&dir);
        if unwired.is_empty() && restored.is_empty() {
            continue;
        }
        let Ok(Some(project)) = store.project(project_id) else { continue };
        notices.push(HookNoticeDto { project_name: project.name, dir: dir.clone(), cmd: cmd.to_string(), unwired, restored });
    }
    Ok(notices)
}

/// Write down what the user answered to the [`HookOfferDto`], and carry it out. The answer is the
/// **device's** — one click, once, covering every repository Amenbo works in and the ones bound after —
/// so it lands in `config.hook_consent` and not against whichever project happened to be on screen.
///
/// The record is what decides whether the question is ever asked again, so it is written **only when an
/// answer was actually given**: a modal the user dismissed calls nothing at all, and the device stays
/// unanswered for the next startup to ask again. That is why this takes a `yes` rather than an "outcome" —
/// there is no third value to pass, because the third outcome is this command not running.
///
/// A yes is carried out by the same sweep the startup runs, rather than by a second install path here:
/// the answer's whole meaning is "whatever `reconcile` says, everywhere", and writing that out twice is
/// how the two would come to disagree. Recording comes first so the sweep reads the answer just given.
/// Installing is best-effort per repository — a stranger's slot is not a failure (the install steps around
/// it, and the setup banner says so afterwards), and one unwritable repository must not lose an answer that
/// was about all of them.
#[tauri::command]
pub fn hook_answer(yes: bool) -> Result<(), CmdError> {
    use amenbo_core::hooks::HookConsent;

    let mut store = open_store()?;
    store.config.hook_consent = Some(if yes { HookConsent::Yes } else { HookConsent::No });
    store.save_config()?;
    sweep_bound_repos(&store, store.config.hook_consent, false);
    Ok(())
}

/// Whether the tick's banner has a question to put on this device today (`AMB-D-718`).
///
/// Called **once, at app startup**, after `setup` has settled the answer against the scheduler
/// ([`crate::tick::reconcile`]) — a yes whose registration the user removed is back to unanswered by
/// then, which is exactly the state this is meant to catch. Core makes the whole judgement
/// ([`amenbo_core::tick::banner_shows`]); nothing is weighed here.
///
/// A machine with no store yet says no, the way [`record_launch`] counts nothing there: the question is
/// about work with days on it, and there is none until there is a store to hold it.
#[tauri::command]
pub fn tick_banner() -> Result<bool, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_none() && !paths.store_file.exists() {
        return Ok(false);
    }
    Ok(open_store_read()?.tick_banner_shows(amenbo_core::time::today())?)
}

/// Write down what the reader answered on the tick's banner — the device's one answer, given once
/// (`AMB-D-707` / `AMB-D-718`).
///
/// **On a yes the registration is written first, and the answer only after it came back.** A scheduler
/// that refused leaves the device unanswered, so the config never claims a timer that is not there — the
/// same order [`config_set_autostart`] and the CLI's `tick install` both keep, and for the same reason.
///
/// **And a no takes the registration away first, for the same reason.** The two are one act, the way
/// `tick install` and `tick uninstall` are: this is the road the settings switch takes as well as the
/// band's, and a switch moved to off over a timer that is still held would be the same lie the other way
/// round. Both writes are idempotent, so a no from the band — where the device is unanswered and holds
/// nothing — asks the scheduler for the state it is already in.
///
/// The ack is empty of ids and still worth returning: `config.json` is outside the store, so it is the
/// snapshot reload at the tail of the ack that carries the new answer to the settings switch. That is
/// what keeps the switch in step when the band is what was pressed.
#[tauri::command]
pub fn tick_answer(yes: bool) -> Result<WriteAck, CmdError> {
    use amenbo_core::tick::{self, TickConsent};

    if yes {
        tick::register()?;
    } else {
        tick::unregister()?;
    }
    let paths = amenbo_core::config::Paths::resolve()?;
    let mut config = amenbo_core::config::Config::load(&paths.config_file);
    config.tick_consent = Some(if yes { TickConsent::Yes } else { TickConsent::No });
    config.save(&paths.config_file)?;
    Ok(WriteAck::new(&[]))
}

/// Put the tick's banner off until tomorrow — what **later** records, and the whole of what it records.
///
/// It is not an answer: the question stays open, and the banner comes back the next day the conditions
/// hold. The day is written because this banner spans the whole app and outlives any one screen — held in
/// the webview alone, "later" would be a button that changes nothing past the next launch.
#[tauri::command]
pub fn tick_banner_later() -> Result<(), CmdError> {
    let day = amenbo_core::time::date_to_string(amenbo_core::time::today());
    open_store()?.defer_tick_banner(&day)?;
    Ok(())
}

/// What this window still owes the reader about the plugins becoming part of Amenbo, or `None` when
/// there is nothing to say (`AMB-D-884` / [`amenbo_core::handover`]).
///
/// Read **once, at app startup**, beside the tick's question and for the same reason: the migration that
/// took the plugins in has already run by the time anything mounts, so the answer cannot change under the
/// window. A machine with no store yet says nothing — the account is written by a migration, and a store
/// that was never carried has had none.
///
/// **A record naming no plugin says nothing either.** The migration writes its account whenever anything
/// came across, and a device that held a connection without having the plugin's body on disk leaves the
/// list empty; a band opening "the plugins are part of Amenbo now" over a device that had none names
/// something the reader never installed. The command line takes the same turning
/// (`announce_the_handover`).
///
/// Core's `handover` is what this reads. It is not [`crate::handover`], which is the agent's opening
/// instruction and has nothing to do with plugins.
#[tauri::command]
pub fn handover_notice() -> Result<Option<crate::dto::HandoverDto>, CmdError> {
    let paths = amenbo_core::config::Paths::resolve()?;
    if amenbo_core::env::home().is_none() && !paths.store_file.exists() {
        return Ok(None);
    }
    let held = open_store_read()?.handover_waiting(amenbo_core::handover::surface::GUI)?;
    Ok(held.filter(|h| !h.plugins.is_empty()).map(|h| crate::dto::HandoverDto {
        plugins: h.plugins,
        targets: h.targets,
        projects: h.projects,
        viewer: h.viewer,
    }))
}

/// Write down that this window has said it — what putting the band away records, and the whole of what it
/// records (`AMB-D-884`).
///
/// **The command line's turn is untouched.** The account holds one mark per surface, so a reader who
/// upgraded from a terminal and never saw the sentence there is still told here, and the reverse.
///
/// Marked on the dismiss rather than on the mount, the way the command line marks it after the sentence
/// has actually been written: a band nobody has read yet is a turn nobody has taken.
#[tauri::command]
pub fn handover_told() -> Result<(), CmdError> {
    open_store()?.handover_told(amenbo_core::handover::surface::GUI)?;
    Ok(())
}

/// What is written on this project's draft page ([`amenbo_core::memo`]).
///
/// It is the one place in Amenbo that is not a record: where a long request is put together before
/// it is sent. It stays and it does not grow — what is worth keeping moves to a task or a decision.
#[tauri::command]
pub fn project_memo(project_id: i64) -> Result<String, CmdError> {
    Ok(open_store_read()?.memo(project_id)?)
}

/// Write this project's draft page. Blank erases it — a page nobody wrote on is not a page.
///
/// No `WriteAck`: nothing reads the page but the panel it is typed in, so there is no view to
/// invalidate and no other screen to catch up.
#[tauri::command]
pub fn set_project_memo(project_id: i64, text: String) -> Result<(), CmdError> {
    open_store()?.set_memo(project_id, &text)?;
    Ok(())
}

/// The row for one catalog entry.
fn agent_hook_tool(harness: &amenbo_core::harness::Harness, cmd: &str) -> AgentHookToolDto {
    AgentHookToolDto {
        tool: harness.id.to_string(),
        label: harness.label.to_string(),
        paste_into: harness.paste_into.to_string(),
        request: amenbo_core::harness::request(harness, cmd),
    }
}

/// Write down what the user answered about this project's session-start hook. It is **per project**
/// (`AMB-D-440`), so it takes the project the answer was given about rather than landing on the device.
///
/// **On this surface the answer is a no** (`AMB-D-460`): the standing row is the GUI's only face for this,
/// and the one button on it that records anything is the refusal — which is what silences the row
/// ([`amenbo_core::harness::setup_notice`]). A yes reaches the record from the CLI, where the question is
/// still put; both are read back by [`agent_hook_consent`].
///
/// Whether this was the first asking or the one re-ask is not passed in but read off the record: a
/// consent row already there means the question had been answered before, which is the only occasion
/// [`amenbo_core::harness::reconcile`] puts it again. Recording it as spent
/// ([`Consent::answered_again`](amenbo_core::harness::Consent::answered_again)) is what keeps the re-ask
/// to one — a caller cannot get that wrong, because it never says.
///
/// **Nothing is wired by answering.** Amenbo writes no provider settings file, so a yes buys the text and
/// not the wiring, and the row keeps reporting until the wiring lands.
///
/// Call it **only when there is an answer**: the row's "close" records nothing, and the project stays
/// unanswered for the next opening of it to report again.
#[tauri::command]
pub fn agent_hook_answer(project_id: i64, yes: bool) -> Result<(), CmdError> {
    use amenbo_core::harness::Consent;

    let store = open_store()?;
    let asked_before = store.harness_consent(project_id)?.is_some();
    let answer =
        if asked_before { Consent::answered_again(yes) } else { Consent::answered(yes) };
    store.set_harness_consent(project_id, answer)?;
    Ok(())
}

/// What this project answered about starting its AI on Amenbo: `true` for yes, `false` for no, and
/// `None` for a project that has never been asked. Three values and not two — a screen that folded
/// "never asked" into "no" would report a refusal nobody gave, and a refusal is the one answer that
/// silences the standing row (`AMB-D-459`, `AMB-D-460`).
///
/// This is the settings screen reading the record, so it says only what was answered. Whether the
/// wiring is actually in place is a different fact, read from the folder every time and reported by
/// [`agent_hook_project_wiring`].
#[tauri::command]
pub fn agent_hook_consent(project_id: i64) -> Result<Option<bool>, CmdError> {
    let store = open_store_read()?;
    Ok(store.harness_consent(project_id)?.map(|had| had.allowed))
}

/// Take this project's answer off the record, back to never having been asked — the way out of a
/// refusal, which silences the standing row on its own (`AMB-D-459`). Opening the project again brings
/// the row back, since the state it reads is the one a project starts in.
///
/// Clearing a project that never answered is the state asked for rather than an error.
#[tauri::command]
pub fn agent_hook_consent_clear(project_id: i64) -> Result<(), CmdError> {
    let store = open_store()?;
    store.clear_harness_consent(project_id)?;
    Ok(())
}

/// What this project still has to wire, folder by folder — the standing row on the project screen, which
/// is the GUI's only face for this at all: it reports the work, hands over the text, and carries the
/// refusal that ends it (`AMB-D-459`, `AMB-D-460`).
///
/// **It answers for one project, because that is where it is read.** Consent is recorded per project and
/// the wiring lands per folder, so a reader who pasted into one of four folders is answered as done and
/// told nothing about the other three. This walks that project's folders and reports each one that is
/// still waiting, which is what lets the row stand until the last of them is wired and then go by itself.
///
/// **Grouped by harness, in catalog order** ([`amenbo_core::harness::HARNESSES`]), so the surface can put
/// the text up once and list its folders under it. A folder that traces no provider is offered the whole
/// catalog — it appears under every tool, and whichever one the reader picks is the one they are handed.
///
/// A folder that is not there is skipped: nothing can be pasted into it, so a row naming it would be one
/// the reader cannot end. So is one reached over MCP with no sign of an AI being worked with in it
/// ([`mcp_reaches`], [`amenbo_core::harness::ai_in_use`]) — the hook this asks for runs in a shell, and
/// nothing there opens one (`AMB-D-680`). What silences the report otherwise is core's
/// ([`amenbo_core::harness::setup_notice`]) — a refusal, or the wiring landing. A standing yes is not
/// among them: consent is not wiring.
///
/// Which folders are waiting is the whole of what this answers; when the row is drawn is the surface's
/// own (`AMB-D-516`). A project with no task in it holds the first loop, and the board keeps this row
/// back until a task lands — so an answer with folders in it is not on its own a row on screen.
#[tauri::command]
pub fn agent_hook_project_wiring(project_id: i64) -> Result<Vec<AgentHookWiringDto>, CmdError> {
    use amenbo_core::harness;

    let store = open_store_read()?;
    let cmd = amenbo_core::config::Paths::command_name();
    let consent = store.harness_consent(project_id).unwrap_or(None);
    let mut waiting: Vec<Vec<String>> = vec![Vec::new(); harness::HARNESSES.len()];
    let registry = store.bindings();
    for dir in registry.dirs_for_project(project_id) {
        let path = std::path::Path::new(dir);
        if !path.is_dir() {
            continue;
        }
        let found = harness::probe(path, cmd);
        // Asked in this order because the cheap half answers nearly every folder: a folder anybody works
        // an AI in is reported whatever MCP holds, and only a traceless one is worth reading settings
        // files for.
        if !harness::ai_in_use(path, &found) && mcp_reaches(path) {
            continue;
        }
        let Some(notice) = harness::setup_notice(&found, consent) else {
            continue;
        };
        for one in harness::offered(&notice) {
            if let Some(at) = harness::HARNESSES.iter().position(|row| row.id == one.id) {
                waiting[at].push(dir.to_string());
            }
        }
    }
    Ok(harness::HARNESSES
        .iter()
        .zip(waiting)
        .filter(|(_, dirs)| !dirs.is_empty())
        .map(|(one, dirs)| AgentHookWiringDto { tool: agent_hook_tool(one, cmd), dirs })
        .collect())
}

/// Whether an app already reaches **this folder** over MCP (`AMB-D-680`) — the same read-back the
/// settings screen draws its rows from ([`amenbo_core::mcp_probe`]), asked here of one folder rather
/// than of a project. There is no second way of reading it: an entry Amenbo would not report as set up
/// is not one this may act on either.
///
/// **The entry has to name this folder**, and not merely be there — which is why the folders it reaches
/// are read rather than [`Setup::set`](amenbo_core::mcp_probe::Setup::set). Most of the catalog keeps
/// one settings file for the whole machine, so an entry a reader wrote for some other project sits in
/// the same file as this one's would, and "there is an entry" would silence the report for every
/// traceless folder on the device. `AMB-D-680` says which way to fall when the answer is unclear: a
/// notice shown to somebody who did not need it is noise they can close, and one withheld is a setup
/// they never learn is unfinished.
fn mcp_reaches(dir: &std::path::Path) -> bool {
    use amenbo_core::{mcp::Server, mcp_probe};

    let folders = [dir.to_path_buf()];
    let exe = mcp_exe();
    let server = Server { folders: &folders, exe: &exe };
    mcp_probe::probe(&server).iter().any(|found| found.folders.iter().any(|at| at == dir))
}

/// The request for any tool in the catalog, whatever this project has already wired (`AMB-D-670`).
///
/// **It hangs on nothing.** [`agent_hook_project_wiring`] reads the folders through
/// [`amenbo_core::harness::setup_notice`], which falls silent once the wiring lands or a refusal is
/// recorded — and the standing row and the waiting-folders list go with it. That silence is right for a
/// report of work left and wrong for a face someone pressed: a reader who wired Claude Code and then
/// moved to Codex CLI had no way to the text at all. So this reads no notice and no consent, and answers
/// the same before and after.
///
/// **The whole catalog, not the traces.** A tool being moved to has left nothing in the folder yet, which
/// is the same reasoning that makes [`amenbo_core::harness::offered`] hand a traceless folder every row.
/// Picking is the reader's.
///
/// **Every bound folder, including one that is not on disk.** What is answered is where this project is,
/// and a folder gone missing is a fact the settings screen already reports beside this. Skipping it here
/// would take a paste target off the list for a reason the reader is being told about a section away.
#[tauri::command]
pub fn agent_hook_requests(project_id: i64) -> Result<AgentHookRequestsDto, CmdError> {
    use amenbo_core::harness;

    let store = open_store_read()?;
    let cmd = amenbo_core::config::Paths::command_name();
    let dirs = store.bindings().dirs_for_project(project_id).iter().map(|d| d.to_string()).collect();
    let tools = harness::HARNESSES.iter().map(|one| agent_hook_tool(one, cmd)).collect();
    Ok(AgentHookRequestsDto { tools, dirs })
}

/// The Amenbo a host will run: the command shipped beside this build's own binary.
///
/// A bundle and a request both name a path rather than a command word, because the host that runs it
/// is not a shell and has no `PATH` of the reader's to look one up in. The CLI ships as a sidecar next
/// to the app's binary, so that is where it is looked for; where it is not found — an unusual install,
/// or a run out of a build tree — the command's own name is the best that can be said, and a reader
/// whose `PATH` carries it is still reached.
///
/// One name is looked for, because the bundle carries the CLI under this build's own name and that
/// is the same word this build's guidance tells someone to type (`Paths::sidecar_file_name`). Where
/// it is not found the bare name is still the best that can be said, and a reader whose `PATH`
/// carries it is reached anyway.
fn mcp_exe() -> std::path::PathBuf {
    let named = amenbo_core::config::Paths::sidecar_file_name();
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|at| at.to_path_buf()));
    if let Some(at) = beside {
        let file = at.join(&named);
        if file.is_file() {
            return file;
        }
    }
    std::path::PathBuf::from(named)
}

/// The folders every project a server could be pointed at is worked in, in the store's own order.
///
/// One folder per project — the first it has bound. A server answers about the folder it is sent to
/// rather than about a project (the Amenbo it starts works the project out from where it stands), so
/// where a project has several, any one of them reaches the same backlog; the one named is written
/// into the text the reader is handed, so nothing about which is silent. A project with none is not
/// here at all: there is nowhere to point a server, and a row offering to would write an entry naming
/// nothing.
fn mcp_projects(
    store: &amenbo_core::store::Store,
) -> Result<Vec<(i64, String, std::path::PathBuf)>, CmdError> {
    let registry = store.bindings();
    let read_model = store.read_model();
    Ok(amenbo_core::store_engine::read::project_overview(read_model.conn(), store.reach())?
        .into_iter()
        .filter_map(|project| {
            let dir = registry.dirs_for_project(project.id).into_iter().next()?;
            Some((project.id, project.name, std::path::PathBuf::from(dir)))
        })
        .collect())
}

/// The folders a set of projects is worked in, for the selection a row was ticked with.
///
/// A project the store no longer holds is dropped rather than refused: the screen and the store move
/// apart the moment somebody deletes one in another window, and a request built from what is left is
/// the answer that still means something.
fn mcp_folders_of(
    store: &amenbo_core::store::Store,
    project_ids: &[i64],
) -> Result<Vec<std::path::PathBuf>, CmdError> {
    let known = mcp_projects(store)?;
    Ok(project_ids
        .iter()
        .filter_map(|id| known.iter().find(|(known, _, _)| known == id))
        .map(|(_, _, folder)| folder.clone())
        .collect())
}

/// Everything the screen that connects an AI draws (`AMB-D-681`): the projects that can be reached,
/// and every app in catalog order with what it already holds (`AMB-D-673`).
///
/// It asks about **every** project's folder, not one — half the listed apps keep their settings inside
/// a folder, so an entry written beside one project cannot be seen from another
/// ([`amenbo_core::mcp_probe`]).
#[tauri::command]
pub fn mcp_setup() -> Result<McpSetupDto, CmdError> {
    use amenbo_core::{mcp::Server, mcp_apps, mcp_probe, mcp_request};

    let store = open_store_read()?;
    let projects = mcp_projects(&store)?;
    let folders: Vec<std::path::PathBuf> =
        projects.iter().map(|(_, _, folder)| folder.clone()).collect();
    let exe = mcp_exe();
    let asking = Server { folders: &folders, exe: &exe };

    let apps = mcp_apps::MCP_APPS
        .iter()
        .zip(mcp_probe::probe(&asking))
        .map(|(app, found)| McpAppDto {
            app: app.id.to_string(),
            label: app.label.to_string(),
            writes_file: app.amenbo_writes,
            configured: found.set,
            folders: found.folders.iter().map(|at| at.display().to_string()).collect(),
            stale: found
                .stale
                .into_iter()
                .map(|old| {
                    // The request has to name the file the old entry actually sits in, which for an
                    // app that keeps its settings inside a folder is the folder it was found in.
                    let at: Vec<std::path::PathBuf> = old.at.into_iter().collect();
                    let where_it_is = Server { folders: &at, exe: &exe };
                    McpStaleDto {
                        remove_request: mcp_request::remove_stale(app, &where_it_is, &old.name),
                        name: old.name,
                        folder: old.folder.map(|at| at.display().to_string()),
                    }
                })
                .collect(),
        })
        .collect();

    Ok(McpSetupDto {
        projects: projects
            .into_iter()
            .map(|(id, name, folder)| McpProjectDto {
                id,
                name,
                folder: folder.display().to_string(),
            })
            .collect(),
        apps,
    })
}

/// The two texts one app's row hands over, for the projects ticked on it (`AMB-D-681`).
///
/// The whole selection is what they carry, every time: the request asks for the entry to be replaced
/// rather than added to, so the second time round is the same move as the first. An empty selection
/// still answers — with the request to take the entry out, which is what "none of them" means.
///
/// **The two are addressed to different files.** What the add names is where the entry is to be
/// written, which the ticks decide. What the removal names is where the entry already is, which they do
/// not: a reader who unticks one folder and ticks another is asking for the entry they have to go, and
/// a request built from the new ticks would send their AI to a file that entry was never in. So the
/// removal is addressed off the read-back ([`amenbo_core::mcp_probe::Setup::at`]), asked of every
/// project's folder the way the screen asks it.
#[tauri::command]
pub fn mcp_request_for(app: String, project_ids: Vec<i64>) -> Result<McpRequestDto, CmdError> {
    use amenbo_core::{mcp::Server, mcp_apps, mcp_probe, mcp_request};

    let Some(app) = mcp_apps::find(&app) else {
        return Err(CmdError::coded(
            "mcp.no_app",
            "no app is listed under that name",
            serde_json::Value::Null,
        ));
    };
    if app.amenbo_writes {
        // Nothing to hand anybody: this one takes a file, and the button beside it writes one.
        return Ok(McpRequestDto { add: String::new(), remove: String::new() });
    }
    let store = open_store_read()?;
    let ticked = mcp_folders_of(&store, &project_ids)?;
    let exe = mcp_exe();
    let chosen = Server { folders: &ticked, exe: &exe };

    // Where the entry actually sits, read across every project's folder — an entry written beside one
    // project cannot be seen from another, so asking only the ticked ones would miss the very folder
    // the reader has just unticked.
    let everywhere: Vec<std::path::PathBuf> =
        mcp_projects(&store)?.into_iter().map(|(_, _, folder)| folder).collect();
    let holding = mcp_probe::read(app, &Server { folders: &everywhere, exe: &exe }).at;
    // Nothing held anywhere is either an app that is not set up — whose row draws no removal at all —
    // or one whose settings are the machine's, where the folder is not read in resolving that path.
    // Either way the ticks are as good an answer as there is.
    let holding = if holding.is_empty() { ticked.clone() } else { holding };
    let standing = Server { folders: &holding, exe: &exe };

    Ok(McpRequestDto {
        add: mcp_request::add(app, &chosen),
        remove: mcp_request::remove(app, &standing),
    })
}

/// Write the bundle for the projects ticked into `into_dir`, and hand back the file that was written
/// (`AMB-D-672`).
///
/// The folder is the reader's to choose, asked for on the surface: what happens to this file next is
/// that they open it, so it has to land somewhere they can find. Amenbo writes nothing into the app's
/// own settings — the file is the hand-over, and the app is the thing that reads it.
#[tauri::command]
pub fn mcp_bundle_write(project_ids: Vec<i64>, into_dir: String) -> Result<String, CmdError> {
    use amenbo_core::{mcp::Server, mcp_bundle};

    let store = open_store_read()?;
    let folders = mcp_folders_of(&store, &project_ids)?;
    if folders.is_empty() {
        return Err(CmdError::coded(
            "mcp.no_folder",
            "no project was chosen for a server to be pointed at",
            serde_json::Value::Null,
        ));
    }
    let exe = mcp_exe();
    let server = Server { folders: &folders, exe: &exe };
    let written = mcp_bundle::write_into(&server, std::path::Path::new(&into_dir))
        .map_err(|e| CmdError::coded("mcp.bundle_write", e.to_string(), serde_json::Value::Null))?;
    Ok(written.display().to_string())
}

/// Fix a broken `.amenbo` (old format, or gone) **right there**. The repair button on the startup
/// health banner calls it. Core already knows how — run Amenbo in that folder and `resolve_upward`
/// quietly fixes it — so we put the same fix within reach in the banner, and the user does not have
/// to go hunting through the settings screen. All it writes is each folder's `.amenbo`; the store is
/// untouched, so there is no snapshot to refetch.
#[tauri::command]
pub fn repair_pointers() -> Result<PointerRepairDto, CmdError> {
    let repair = amenbo_core::binding::repair_pointers(&open_store_read()?);
    Ok(PointerRepairDto { repaired: repair.repaired, unresolved: repair.unresolved })
}

/// The read-only command the GUI's doctor screen (Settings > Integrity) reads. It goes over **the
/// same core path** as the CLI's `doctor` (`doctor::report` — the store's internal consistency plus
/// this machine's environment), so the issues raised on the two surfaces never diverge (only the
/// prose differs: the GUI's UI language, the CLI's English). The startup health banner
/// ([`StartupHealthDto`]) sees only the store-internal doctor and the binding pointers
/// ([`pointer_issues`]); stale managed blocks and debris folder rows have banners of their own. So
/// this screen is the only place that shows **all of it together**.
///
/// **Off the main thread.** A command with no `async` on it is run where the webview is drawn
/// ([`crate::agent_models`]), and the webview asks that thread for an answer on every frame it
/// draws — so while this one is running, nothing anywhere in the window moves: no other screen
/// updates, no animation, not the cursor's blink. What it waits on is git, started three times for
/// each bound folder (`amenbo_core::doctor`), which over eighteen bound folders held the window
/// still for 2318 ms (`AMB-T-5200`).
#[tauri::command]
pub async fn doctor_report() -> Result<DoctorReportDto, CmdError> {
    tauri::async_runtime::spawn_blocking(looked_over)
        .await
        .map_err(|e| -> CmdError { format!("the check did not finish: {e}").into() })?
}

/// The check itself, on whichever thread asked for it — [`doctor_report`] without the door.
fn looked_over() -> Result<DoctorReportDto, CmdError> {
    let store = open_store_read()?;
    let result = amenbo_core::doctor::report(&store)?;
    Ok(DoctorReportDto {
        ok: result.ok,
        errors: result.summary.error,
        warnings: result.summary.warning,
        issues: result.issues.iter().map(DoctorIssueDto::from).collect(),
    })
}

/// Run the repair from the GUI, calling **the same core cleanup entry points** as the CLI's
/// `doctor --fix`, in the same order. Every one of them is **non-destructive** (attachment rows whose
/// record is gone; blobs nothing references; folder rows nobody claims), so the surface may run it
/// without asking for
/// confirmation. And since nothing it cleans up is referenced by a single row of any live read,
/// there is no snapshot and no query to refetch — hence no `WriteAck`.
///
/// **Off the main thread**, for the reason [`doctor_report`] is: this one sweeps rows and walks the
/// blobs on disk, and the thread it would run on is the one the webview asks for every frame.
#[tauri::command]
pub async fn doctor_fix() -> Result<DoctorFixDto, CmdError> {
    tauri::async_runtime::spawn_blocking(swept)
        .await
        .map_err(|e| -> CmdError { format!("the repair did not finish: {e}").into() })?
}

/// The repair itself, on whichever thread asked for it — [`doctor_fix`] without the door.
fn swept() -> Result<DoctorFixDto, CmdError> {
    let mut store = open_store()?;
    // Ahead of the blob sweep, as on the CLI: an orphaned attachment holds its hash in the GC root set,
    // so its bytes are not collectible until the row is.
    let swept_attachments = store.sweep_orphan_attachments()?;
    let gc = store.gc_blobs(amenbo_core::blob::GC_MIN_AGE)?;
    let forgotten_bindings = store.forget_orphan_dirs()?;
    Ok(DoctorFixDto {
        swept_attachments,
        reclaimed_blobs: gc.removed as usize,
        freed_bytes: gc.freed_bytes as usize,
        forgotten_bindings,
    })
}

/// The shortest path to an update: open this OS's all-in-one installer (GUI and CLI together) in the
/// OS's default browser. Core resolves the installer URL for the current platform from the published
/// `latest.json` and `os_open` opens it. There is no self-update; it only opens. Because this is an
/// explicit user action (the button on the update banner), it goes and fetches regardless of the
/// update_check toggle in config. Returns the URL it opened, which the front end can display or log.
/// The store is untouched: the only side effect is launching an external browser.
///
/// **Nothing to open is an error, and not a page picked out here.** The manifest was unreadable —
/// unfetched, switched off by the environment — or it named no installer for this machine, and a
/// build in that state does not know where the release is hosted (`AMB-D-849`). The banner keeps the
/// button, so the reader can ask again once whatever stopped it is gone.
#[tauri::command]
pub fn open_latest_installer() -> Result<String, CmdError> {
    let url = amenbo_core::update_check::resolve_update_url().ok_or_else(|| -> CmdError {
        "no installer address to open: the release manifest could not be read, or names none for this platform".into()
    })?;
    os_open(&url).map_err(|e| -> CmdError { format!("cannot open the installer URL: {e}").into() })?;
    Ok(url)
}

// ───────────────────────────── the device's notification shelf ─────────────────────────────

/// Shape one target into the row a screen draws (`AMB-D-885`), asking the store the two things the row
/// itself does not carry: whether the credential is held, and how many projects have selected it.
///
/// The plaintext is read and thrown away here. It is the one place a face's answer is built from it, and
/// what crosses is the `bool` — the value stays in core, where `AMB-D-884` keeps it.
fn notify_target_row(
    store: &Store,
    target: &amenbo_core::model::NotifyTarget,
) -> Result<NotifyTargetDto, CmdError> {
    use amenbo_core::model::SecretArea;
    Ok(NotifyTargetDto {
        id: target.id,
        kind: target.kind.as_str(),
        name: target.name.clone(),
        is_default: target.is_default,
        smtp_host: target.smtp_host.clone(),
        smtp_port: target.smtp_port,
        smtp_user: target.smtp_user.clone(),
        mail_from: target.mail_from.clone(),
        secret_set: store
            .secret_value(None, SecretArea::Notify, Some(target.id), notify_secret_key(target.kind))?
            .is_some(),
        projects_using: store.projects_using_notify_target(target.id)?.len(),
    })
}

/// Which `secret` field a target of this kind keeps its credential under. The kind decides it, so no
/// caller passes a key in and no face ever names one.
fn notify_secret_key(kind: amenbo_core::model::NotifyKind) -> &'static str {
    use amenbo_core::model::{NotifyKind, NotifyTarget};
    match kind {
        NotifyKind::Slack => NotifyTarget::SLACK_WEBHOOK_URL,
        NotifyKind::Mail => NotifyTarget::SMTP_PASSWORD,
    }
}

/// The row the shelf is drawn from, read after a write so the screen redraws from the store rather than
/// from what it hoped it had written.
fn notify_target_after_write(store: &Store, id: i64) -> Result<NotifyTargetDto, CmdError> {
    let target = store
        .notify_target(id)?
        .ok_or_else(|| amenbo_core::Error::not_found(format!("notification target {id}")))?;
    notify_target_row(store, &target)
}

/// **The device's shelf** (`AMB-D-885`) — every notification target, in the order they were raised.
///
/// It belongs to the device and to no project, so it is asked for without one and answers the same
/// wherever the screen is standing. The connection a row shows is only the part that is not a
/// credential; [`NotifyTargetDto`] says why.
#[tauri::command]
pub fn notify_targets() -> Result<Vec<NotifyTargetDto>, CmdError> {
    let store = open_store_read()?;
    store.notify_targets()?.iter().map(|t| notify_target_row(&store, t)).collect()
}

/// Raise a target on the shelf under a name (`AMB-D-885`). The connection is written afterwards, through
/// [`notify_target_save`] — which is what gives the credential a row to hang off.
///
/// **The first one ever raised carries the default mark**, core's doing: there is nothing else it could
/// point at. `kind` is one of the two the model declares; anything else is refused here rather than
/// stored, so no row can exist whose kind nothing knows how to send through.
#[tauri::command]
pub fn notify_target_add(kind: String, name: String) -> Result<NotifyTargetDto, CmdError> {
    let parsed = amenbo_core::model::NotifyKind::parse(&kind).ok_or_else(|| {
        amenbo_core::Error::invalid(format!(
            "'{kind}' is not a kind a notification target can be (slack, mail)"
        ))
    })?;
    with_store_mut(|store| {
        let target = store.notify_target_add(parsed, &name)?;
        notify_target_row(store, &target)
    })
}

/// Save one target's connection — the form is filled in whole, so it is written whole.
///
/// **The kind is the row's, never the caller's.** A mail target takes the SMTP fields and a Slack one has
/// none, so the four are not even looked at for a Slack row: core refuses them there, and sending them
/// anyway would make the refusal depend on what a screen happened to leave in its state.
///
/// `secret` is the credential — a Slack webhook URL, a mail password — and the three answers it can
/// carry are deliberately three: absent leaves what is held alone (which is what a form full of masked
/// boxes means when nobody typed in one), empty clears it, and a value replaces it. Where it goes is
/// [`notify_secret_key`]'s to say.
#[tauri::command]
pub fn notify_target_save(
    id: i64,
    name: String,
    smtp_host: Option<String>,
    smtp_port: Option<i64>,
    smtp_user: Option<String>,
    mail_from: Option<String>,
    secret: Option<String>,
) -> Result<NotifyTargetDto, CmdError> {
    use amenbo_core::model::{NotifyKind, SecretArea};
    with_store_mut(|store| {
        let kind = store
            .notify_target(id)?
            .ok_or_else(|| amenbo_core::Error::not_found(format!("notification target {id}")))?
            .kind;
        store.notify_target_rename(id, &name)?;
        if kind == NotifyKind::Mail {
            store.notify_target_set_mail_connection(
                id,
                amenbo_core::ops::notify::MailConnection {
                    smtp_host: blank_is_unset(smtp_host),
                    smtp_port,
                    smtp_user: blank_is_unset(smtp_user),
                    mail_from: blank_is_unset(mail_from),
                },
            )?;
        }
        if let Some(value) = secret {
            let trimmed = value.trim();
            let write = if trimmed.is_empty() { None } else { Some(trimmed) };
            store.set_secret(None, SecretArea::Notify, Some(id), notify_secret_key(kind), write)?;
        }
        notify_target_after_write(store, id)
    })
}

/// A box a person left empty is an unset field and not an empty one — the same reading the rest of the
/// settings face takes, and what keeps `smtp_user: Some("")` (which means "authenticate as nobody") out
/// of a row that was simply never filled in.
fn blank_is_unset(field: Option<String>) -> Option<String> {
    field.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Move the default mark onto this target — where a **newly created** project starts out pointing
/// (`AMB-D-885`). The projects already standing keep the selection they made, which is what keeps the
/// mark from becoming a tier.
#[tauri::command]
pub fn notify_target_set_default(id: i64) -> Result<NotifyTargetDto, CmdError> {
    with_store_mut(|store| {
        let target = store.notify_target_set_default(id)?;
        notify_target_row(store, &target)
    })
}

/// **Whether this target's connection is usable**, without a message being posted to prove it
/// (`AMB-D-885`).
///
/// What "usable" can mean is the kind's to say, and the answer carries which one it was
/// ([`NotifyCheckedDto`]). A mail relay is connected to, upgraded, and asked to accept the account — the
/// whole conversation up to the message, which is where nearly every real failure is. A Slack webhook
/// has no door but posting, so its URL's shape is read and nothing else; saying more would mean putting
/// a line in the channel every time somebody pressed Check.
///
/// It is a read and not a write: nothing in the store moves, and the credential is read here and
/// nowhere above.
#[tauri::command]
pub fn notify_target_check(id: i64) -> Result<NotifyCheckedDto, CmdError> {
    use amenbo_core::model::NotifyKind;
    let store = open_store_read()?;
    match target_kind(&store, id)? {
        NotifyKind::Slack => {
            amenbo_core::notify_slack::check(&amenbo_core::notify_slack::webhook_for(&store, id)?)?;
            Ok(NotifyCheckedDto { reached: false })
        }
        NotifyKind::Mail => {
            amenbo_core::notify_mail::check(&amenbo_core::notify_mail::settings_for(&store, id, None)?)?;
            Ok(NotifyCheckedDto { reached: true })
        }
    }
}

/// **Send one message through this target**, which is the only thing that answers whether it still
/// works (`AMB-D-885`).
///
/// It is asked of the shelf rather than of a project, so it carries no project's name and no project's
/// address: a mail target sends to the account it authenticates as, which is the mailbox its owner
/// reads. The line itself is the reader's own language's ([`amenbo_core::notify_wording::test_line`]) —
/// it lands in the same channel as every other, so it is worded with them.
#[tauri::command]
pub fn notify_target_test(id: i64) -> Result<(), CmdError> {
    use amenbo_core::model::NotifyKind;
    let store = open_store_read()?;
    let language = store.config.language.clone().unwrap_or_else(|| "en".to_string());
    let said = amenbo_core::notify_wording::test_line(&language);
    match target_kind(&store, id)? {
        NotifyKind::Slack => {
            let webhook = amenbo_core::notify_slack::webhook_for(&store, id)?;
            amenbo_core::notify_slack::send_test(&webhook, "", &language)?;
        }
        NotifyKind::Mail => {
            let settings = amenbo_core::notify_mail::settings_for(&store, id, None)?;
            let thread = amenbo_core::notify_mail::Thread::of(&settings, 0, id);
            amenbo_core::notify_mail::send(&settings, &thread, "", &said, &said)?;
        }
    }
    Ok(())
}

/// The kind a target is, or the refusal that says there is no such target. Both doors above branch on it
/// and neither takes it from the caller: a kind passed in is a kind that can disagree with the row.
fn target_kind(store: &Store, id: i64) -> Result<amenbo_core::model::NotifyKind, CmdError> {
    Ok(store
        .notify_target(id)?
        .ok_or_else(|| amenbo_core::Error::not_found(format!("notification target {id}")))?
        .kind)
}

/// Delete a target, and with it every project's selection of it and the credential it held. Answers with
/// the projects that lost it, in id order — the same count the screen showed in front of the press, read
/// once more on the way out so what is reported is what actually went.
#[tauri::command]
pub fn notify_target_delete(id: i64) -> Result<Vec<i64>, CmdError> {
    with_store_mut(|store| Ok(store.notify_target_delete(id)?))
}

// ───────────────────────── one project's notifications ─────────────────────────

/// **What one project does with the device's shelf** (`AMB-D-885`) — the switch, the targets it is carried
/// by, what it reports, and where its mail is addressed, read in one go because the screen draws them in
/// one go.
///
/// A project that predates the feature has no row yet, and that is answered as the settings a project is
/// born with rather than as an error: on, carrying nothing, reporting nothing. The row itself is raised by
/// the first write, so reading this never writes.
#[tauri::command]
pub fn project_notify(project_id: i64) -> Result<ProjectNotifyDto, CmdError> {
    let store = open_store_read()?;
    let row = store.project_notify(project_id)?;
    Ok(ProjectNotifyDto {
        enabled: row.as_ref().map_or(true, |r| r.enabled),
        mail_to: row.map(|r| r.mail_to).unwrap_or_default(),
        target_ids: store
            .project_notify_targets(project_id)?
            .into_iter()
            .map(|r| r.target_id)
            .collect(),
        events: store
            .project_notify_events(project_id)?
            .into_iter()
            .map(|r| r.event)
            .collect(),
        reportable: reportable_events(),
    })
}

/// The events a project may report, in the catalog's own order. Read off core's list and filtered by
/// core's own test, so the screen never carries a second copy of the catalog to drift from it.
fn reportable_events() -> Vec<String> {
    amenbo_core::lifecycle::V1_EVENTS
        .iter()
        .filter(|e| amenbo_core::ops::notify::is_reportable(e))
        .map(|e| e.to_string())
        .collect()
}

/// Turn one project's notifications on or off. Off keeps the targets and the events where they are — the
/// two are apart so that a fortnight away costs one switch rather than a screen rebuilt on the way back.
#[tauri::command]
pub fn project_notify_set_enabled(project_id: i64, enabled: bool) -> Result<(), CmdError> {
    with_store_mut(|store| {
        store.project_notify_set_enabled(project_id, enabled)?;
        Ok(())
    })
}

/// Write where this project's mail is addressed — several addresses on one line, separated by commas, as
/// the person typed them. Empty falls back to the mail target's own account.
///
/// It is the project's and not the target's because it answers *who is told* while the target answers what
/// carries it, so it is not one setting kept in two tiers (`AMB-D-434`).
#[tauri::command]
pub fn project_notify_set_mail_to(project_id: i64, mail_to: String) -> Result<(), CmdError> {
    with_store_mut(|store| {
        store.project_notify_set_mail_to(project_id, &mail_to)?;
        Ok(())
    })
}

/// Carry this project's notifications through one more target, or stop carrying them through it. The
/// target itself is untouched either way — it stays on the shelf for the other projects that chose it.
///
/// One door rather than two, because the screen has one control: a chip is put on or taken off, and which
/// of the two happened is the state the press came from.
#[tauri::command]
pub fn project_notify_select_target(
    project_id: i64,
    target_id: i64,
    selected: bool,
) -> Result<(), CmdError> {
    with_store_mut(|store| {
        if selected {
            store.project_notify_select_target(project_id, target_id)?;
        } else {
            store.project_notify_deselect_target(project_id, target_id)?;
        }
        Ok(())
    })
}

/// Tick or untick one of the thirteen events this project reports. A name core does not carry — including
/// `store.changed`, which says only that something moved — is refused there rather than stored.
///
/// **Unticking them all is an answer**, and it is kept: the row is what says the project has been set up,
/// so a project reporting nothing stays on and reports nothing.
#[tauri::command]
pub fn project_notify_set_event(
    project_id: i64,
    event: String,
    on: bool,
) -> Result<(), CmdError> {
    with_store_mut(|store| {
        store.project_notify_set_event(project_id, &event, on)?;
        Ok(())
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use amenbo_core::model::View;
    use std::sync::Mutex;

    /// These tests all swap out AMENBO_HOME, which is shared across the process, so they are
    /// serialized to keep parallel runs from treading on each other.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Finish creating a task — the second stage every creation has (`AMB-D-554`), without which the
    /// task cannot be reserved. It goes through the command the pane's button calls, so every test that
    /// needs a task nobody is still writing crosses that path too.
    fn finish_creating(id: i64) {
        task_finish_creating(id).unwrap();
    }

    /// When the target is gone and no ledger row carrying its name can be recovered either (dropped
    /// in compaction, or beyond the lookback budget), core returns an empty title. It is passed on
    /// empty: the stand-in a reader sees is a sentence in their language, so it is the GUI that puts
    /// one there, and a DTO that filled the blank here would hide the emptiness from it.
    #[test]
    fn a_subject_whose_name_is_gone_is_passed_on_empty() {
        let nameless = |title: &str| amenbo_core::activity::Item {
            id: 1,
            at: Timestamp::now(),
            kind: amenbo_core::activity::Kind::System,
            author_kind: Some(ActorKind::Ai),
            target_type: amenbo_core::activity::TargetType::Task,
            target_id: 42,
            title: title.to_string(),
            target_live: false,
            event: Some(serde_json::json!({"kind": "task.status_changed", "new": "done"})),
            text: None,
            edited_at: None,
        };
        let config = amenbo_core::config::Config::default();

        let gone = activity_dto(nameless(""), &config);
        assert_eq!(gone.target.title, "");
        let event = gone.event.unwrap();
        assert_eq!(event.kind, "task.status_changed");
        assert_eq!(event.status.as_deref(), Some("done"));

        let alive = activity_dto(nameless("生きているタスク"), &config);
        assert_eq!(alive.target.title, "生きているタスク");
    }

    /// Each event kind carries the values its own sentence asks for, and nothing else. A field left
    /// behind here cannot be recovered on the other side, and one sent for a kind that has no use
    /// for it invites a sentence built on a value that means nothing there.
    #[test]
    fn an_event_carries_the_values_its_own_sentence_needs() {
        let project = |tasks: u64, decisions: u64| {
            serde_json::json!({"kind": "project.deleted", "name": "旧サイト", "tasks": tasks, "decisions": decisions})
        };

        let deleted = event_dto(&project(4, 1));
        assert_eq!(deleted.kind, "project.deleted");
        assert_eq!((deleted.tasks, deleted.decisions), (Some(4), Some(1)));
        // Zero is a count, not an absence: the sentence for "nothing went with it" is chosen from
        // the numbers, so they are sent even when both are nought.
        let empty = event_dto(&project(0, 0));
        assert_eq!((empty.tasks, empty.decisions), (Some(0), Some(0)));

        // An assignment that was taken away sends no facet — that absence is what says so.
        let unassigned = event_dto(&serde_json::json!({"kind": "task.assigned"}));
        assert_eq!(unassigned.to_kind, None);
        let delegated = event_dto(&serde_json::json!({"kind": "task.assigned", "to_kind": "ai"}));
        assert_eq!(delegated.to_kind.as_deref(), Some("ai"));

        // A kind with no values of its own carries none, and one this build never heard of keeps
        // its name rather than being flattened into a known kind.
        let moved = event_dto(&serde_json::json!({"kind": "task.moved"}));
        assert_eq!(moved.kind, "task.moved");
        assert_eq!((moved.status, moved.to_kind, moved.tasks, moved.decisions), (None, None, None, None));
        assert_eq!(event_dto(&serde_json::json!({"kind": "task.hatched"})).kind, "task.hatched");
    }

    /// The tests' env guard. It takes ENV_LOCK to serialize, and disables the update check so the
    /// `build_snapshot` path talks to no upstream and touches no real OS cache — hermetic. Every
    /// test that goes through a snapshot goes through this.
    ///
    /// **The lock is one lock for the whole crate.** `AMENBO_HOME` is the process's, so a test in
    /// another module that swaps it while these are running moves the store out from under them — which
    /// is why this is reachable from there rather than copied there.
    pub(crate) fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        let g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("AMENBO_UPDATE_CHECK", "0");
        g
    }

    /// Write the account a handover migration would have left, straight onto the store's `store_meta` —
    /// the migration itself runs on a store carried from an older version, which no test here stands up.
    fn seed_handover(raw: &str) {
        drop(Store::open().unwrap()); // bring the store into being, as the first surface to open it would.
        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let conn = rusqlite::Connection::open(&paths.store_file).unwrap();
        conn.execute(
            "INSERT INTO store_meta(key, value) VALUES('plugins_carried_in', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [raw],
        )
        .unwrap();
    }

    /// The window owes the sentence on its own, and putting the band away is what takes its turn — the
    /// command line's is untouched, so a reader who upgraded from a terminal is still told here.
    #[test]
    fn the_window_owes_the_handover_until_the_band_is_put_away() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-handover");
        std::env::set_var("AMENBO_HOME", &tmp);
        seed_handover(
            r#"{"plugins":["slack","worktree"],"targets":2,"projects":3,"viewer":true,"told":[]}"#,
        );

        let owed = handover_notice().unwrap().expect("the window has not said it yet");
        assert_eq!(owed.plugins, vec!["slack".to_string(), "worktree".to_string()]);
        assert_eq!(owed.targets, 2);
        assert_eq!(owed.projects, 3);
        assert!(owed.viewer);

        handover_told().unwrap();
        assert!(handover_notice().unwrap().is_none(), "said once is said");
        // The account stays, and the command line's turn with it.
        let store = Store::open().unwrap();
        assert!(
            store.handover_waiting(amenbo_core::handover::surface::CLI).unwrap().is_some(),
            "the terminal has still not said it",
        );
    }

    /// An account naming no plugin is not a band: it would open with "the plugins are part of Amenbo
    /// now" over a device that never installed one.
    #[test]
    fn an_account_that_names_no_plugin_puts_no_band_up() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-handover-empty");
        std::env::set_var("AMENBO_HOME", &tmp);
        seed_handover(r#"{"plugins":[],"targets":1,"projects":1,"viewer":false,"told":[]}"#);
        assert!(handover_notice().unwrap().is_none());
    }

    /// A device no migration ever ran on has nothing to say, and asking costs it no store.
    #[test]
    fn a_device_that_was_never_carried_says_nothing() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-handover-none");
        std::env::set_var("AMENBO_HOME", &tmp);
        assert!(handover_notice().unwrap().is_none());
    }

    /// The GUI's creation screen asks for a name and nothing else, so the view a new project opens on
    /// has one source: the configured `default_view`. It is the same answer the CLI gives when `--view`
    /// is omitted, and the reason the setting is a setting rather than a value nothing acts on.
    #[test]
    fn a_project_the_gui_creates_opens_on_the_configured_view() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("project-default-view");
        std::env::set_var("AMENBO_HOME", &tmp);
        {
            let mut store = Store::open().unwrap();
            store.config.set("default_view", "timeline").unwrap();
            store.save_config().unwrap();
        }

        let (_store, project_id) = provision_project("SCENARIO PJ").unwrap();

        let store = Store::open().unwrap();
        let detail = store.project_detail(project_id).unwrap();
        assert_eq!(
            detail.default_view,
            amenbo_core::model::View::Timeline,
            "the creation screen names no view, so the setting is what answered"
        );
    }

    /// In WAL mode, an external writer's commit (the CLI, the AI) lands only in `store.sqlite-wal`,
    /// and the mtime of `store.sqlite` itself does not move until a checkpoint. The change signature
    /// rests on **`PRAGMA data_version`**, so a write from another process always moves it, even
    /// though the main file was never touched — pinned here against a real store.
    #[test]
    fn store_signature_moves_on_an_external_writers_wal_only_commit() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("wal-sig");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let before = store_signature_string();
        let parts_before = store_signature_parts();
        assert!(!before.is_empty(), "a signature is produced when a store exists");

        {
            let mut writer = Store::open().unwrap();
            writer
                .add_task(amenbo_core::ops::task::NewTask {
                    title: "外から届いたタスク".into(),
                    project_id: Some(project_id),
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
        }

        assert_ne!(before, store_signature_string(), "an external writer's commit moves the signature");

        assert!(!store_signature_string().contains('|'), "does not mix in the `|` separator");

        // And it moves **one leg**. That is what the front end reads the signature apart for
        // (`AMB-D-856`): a commit is the case where the change feed can say what moved, so the screen
        // re-reads one scope; a main file that moved is the case where nothing the feed held survived,
        // and it re-reads everything. A commit that moved the file leg would send it down the second
        // road on every ordinary write from the CLI.
        let after = store_signature_parts();
        assert_eq!(after.file, parts_before.file, "a WAL commit leaves the main file where it was");
        assert_eq!(after.config, parts_before.config, "and touches config.json not at all");
        assert_ne!(after.version, parts_before.version, "what moved is the commit counter");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A checkpoint folds the WAL into the main file, which moves its mtime and usually its size — but
    /// it is the same file, and everything the checkpoint carried was already on the feed. Reading
    /// that as a swap sent the screen down the re-read-everything road (`AMB-D-856`) every time
    /// SQLite tidied up, so the file leg asks which file sits at the path, not how it was last
    /// touched.
    #[test]
    fn store_signature_keeps_the_file_leg_through_a_checkpoint() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("checkpoint-sig");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let before = store_signature_parts();
        let path = store_file().expect("the store path resolves");
        let stamp_before = file_stamp(&path);

        {
            let mut writer = Store::open().unwrap();
            writer
                .add_task(amenbo_core::ops::task::NewTask {
                    title: "チェックポイントで本体へ移るタスク".into(),
                    project_id: Some(project_id),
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
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        drop(conn);
        assert_ne!(file_stamp(&path), stamp_before, "the checkpoint rewrote the main file");

        let after = store_signature_parts();
        assert_eq!(after.file, before.file, "a checkpoint leaves the file leg where it was");
        assert_ne!(after.version, before.version, "the commit it carried still moved the counter");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `fold`, `stage_and_swap` and a `restore` put a new file in place by renaming a staging copy over
    /// the store (`AMB-D-164`). Nothing on the feed speaks for that, so the file leg has to move — the
    /// one signal the screen has to re-read everything (`AMB-D-172`). The copy here holds the very
    /// same bytes, so nothing but the file's identity is left to tell the two apart.
    #[test]
    fn store_signature_moves_the_file_leg_when_the_store_is_renamed_over() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("swap-sig");
        std::env::set_var("AMENBO_HOME", &tmp);

        drop(Store::open().unwrap());
        let before = store_signature_parts();
        assert!(!before.file.is_empty(), "a signature is produced when a store exists");

        let path = store_file().expect("the store path resolves");
        let mut staging = path.as_os_str().to_os_string();
        staging.push(".staging");
        let staging = std::path::PathBuf::from(staging);
        std::fs::copy(&path, &staging).unwrap();
        // Core lets go of this connection before it swaps; Windows refuses the rename otherwise.
        release_watch_for_swap();
        std::fs::rename(&staging, &path).unwrap();

        let after = store_signature_parts();
        assert_ne!(after.file, before.file, "a file renamed over the store moves the file leg");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The store's `-wal`/`-shm` can be cleared while this process holds the watch connection — a
    /// `restore` and a migration both do it deliberately, and they cannot reach a connection that was
    /// already open. What is left is an orphan, and SQLite shares one shared-memory node per process,
    /// so it takes every later connection down with it: opens succeed, reads answer, writes come back
    /// `disk I/O error` — for the life of the process, which is why restarting the app was the only
    /// way out. Pinned here at the write open: the sidecars go, and the next write still lands.
    ///
    /// Unix only, because the scene this sets is one Windows will not let anyone build: a delete
    /// there is refused outright while another handle holds the file open, so the sidecars cannot go
    /// out from under a live connection and the orphan this guards against cannot arise.
    #[cfg(unix)]
    #[test]
    fn a_write_survives_the_sidecars_being_cleared_under_the_watch_connection() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("orphaned-shm");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };

        // Take the watch connection, and leave committed frames in the WAL for it to be holding an
        // index of — an empty WAL leaves nothing to go stale.
        assert!(!store_signature_string().is_empty(), "the watch connection is open");
        {
            let mut writer = Store::open().unwrap();
            writer
                .add_task(amenbo_core::ops::task::NewTask {
                    title: "先に届いたタスク".into(),
                    project_id: Some(project_id),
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
        }

        let store_path = store_file().expect("the store path resolves");
        assert!(shm_file(&store_path).exists(), "a live WAL connection keeps -shm on disk");
        for ext in ["-wal", "-shm"] {
            let mut side = store_path.as_os_str().to_os_string();
            side.push(ext);
            std::fs::remove_file(std::path::PathBuf::from(side)).expect("the sidecar is cleared");
        }

        let mut store = open_store().expect("the store opens");
        store
            .add_task(amenbo_core::ops::task::NewTask {
                title: "巻き添えを免れたタスク".into(),
                project_id: Some(project_id),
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
            .expect("a write still lands after the sidecars were cleared");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `config.json` is written straight to disk, never through a write transaction, so it moves
    /// neither `data_version` nor the store file. The signature has to carry it on a leg of its own:
    /// the watcher is woken for the file already (it shares the store's directory), and with nothing
    /// in the signature to show for it that wake is dropped as spurious — which is a language set
    /// from the CLI sitting unread in a GUI somebody has open, until the next restart.
    #[test]
    fn store_signature_moves_when_the_config_file_is_written_from_outside() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("config-sig");
        std::env::set_var("AMENBO_HOME", &tmp);

        Store::open().unwrap();
        let before = store_signature_string();
        assert!(!before.is_empty(), "a signature is produced when a store exists");

        let paths = amenbo_core::config::Paths::resolve().unwrap();
        let mut config = amenbo_core::config::Config::load(&paths.config_file);
        config.set("language", "de").unwrap();
        config.save(&paths.config_file).unwrap();

        assert_ne!(
            before,
            store_signature_string(),
            "a config written outside the database moves the signature"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `decision_search` **against a real store**, because a command whose only exercise is a mocked
    /// frontend is a command nobody has run. This one shipped broken: it built its params with
    /// `..Default::default()`, whose empty sort string reached core as an unknown sort key, so every call
    /// failed — and the screen, reading "no answer" as "nothing was asked", answered a search by showing
    /// every decision. Every layer's own tests were green.
    ///
    /// So this asserts the thing the mocks cannot: that calling it returns the ids, and that the match
    /// reaches a **comment body** — the arm the whole command exists for, since the page payload does not
    /// carry one.
    #[test]
    fn decision_search_runs_against_a_real_store_and_reaches_comment_bodies() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("decision-search");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let new = |title: &str, body: &str| amenbo_core::ops::decision::NewDecision {
            proposed_by: None,
            title: title.to_string(),
            body: body.to_string(),
            project_id,
            made_in: None,
        };
        // The term is in neither title nor body — only in a comment, which is what the client-side search
        // could not see.
        let commented = store.add_decision(new("カタログの署名", "公開鍵は同梱する")).unwrap();
        store.add_decision_comment(commented.id, ActorKind::Ai, "ここには出るはず").unwrap();
        let other = store.add_decision(new("別の決定", "無関係な本文")).unwrap();
        drop(store);

        let hits = decision_search(project_id, "出るはず".to_string()).expect("the command runs");
        assert_eq!(hits, vec![commented.id], "the comment arm hits, and narrows to it");
        assert!(!hits.contains(&other.id));

        // A term nowhere is an empty answer, not an error — the screen shows nothing rather than everything.
        assert!(decision_search(project_id, "どこにも無い語".to_string()).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `decision_page` against a real store: every argument the list sends reaches the read, by the name
    /// the screen spells it with, and leaving them all out answers with the project whole.
    #[test]
    fn decision_page_narrows_orders_and_cuts_by_what_the_screen_sends() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("decision-page");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let axis = store
            .dimension_add(
                project_id,
                amenbo_core::ops::dimension::NewDimension { name: "テーマ".into(), ..Default::default() },
            )
            .unwrap();
        let value = store.dimension_value_add(axis.id, "メイン", None, None).unwrap();
        let made: Vec<i64> = (0..4)
            .map(|n| {
                store
                    .add_decision(amenbo_core::ops::decision::NewDecision {
                        proposed_by: None,
                        title: format!("決定{n}"),
                        body: String::new(),
                        project_id,
                        made_in: None,
                    })
                    .unwrap()
                    .id
            })
            .collect();
        store.set_decision_dimension_value(made[1], value.id).unwrap();
        store.set_decision_dimension_value(made[2], value.id).unwrap();
        store.reject_decision(made[2], ActorKind::Human).unwrap();
        drop(store);

        let answer = |page: DecisionPageDto| {
            (page.decisions.iter().map(|d| d.id).collect::<Vec<_>>(), page.total_matched)
        };
        let order = |name: &str| serde_json::from_value::<DecisionOrderDto>(serde_json::json!(name)).unwrap();
        let states = |names: &[&str]| {
            serde_json::from_value::<Vec<DecisionStateDto>>(serde_json::json!(names)).unwrap()
        };

        let whole = decision_page(project_id, None, None, None, None, None, None, None).unwrap();
        assert_eq!(answer(whole), (vec![made[3], made[2], made[1], made[0]], 4));

        let second = decision_page(
            project_id, None, None, None, None, Some(order("numberAsc")), Some(2), Some(2),
        );
        assert_eq!(answer(second.unwrap()), (vec![made[2], made[3]], 4), "the total is not the page's");

        let on_axis = Some(format!("dim:{}={}", axis.id, value.id));
        let filed = decision_page(
            project_id, on_axis.clone(), None, None, None, Some(order("numberDesc")), Some(50), None,
        );
        assert_eq!(answer(filed.unwrap()), (vec![made[2], made[1]], 2));
        let rejected = decision_page(
            project_id, on_axis, Some(states(&["rejected", "superseded"])), None, None, None, Some(50), None,
        );
        assert_eq!(answer(rejected.unwrap()), (vec![made[2]], 1));

        let found = decision_page(
            project_id, None, None, Some(vec![made[3]]), Some(made[0]), None, Some(50), None,
        );
        assert_eq!(answer(found.unwrap()), (vec![made[0], made[3]], 2), "the pinned one comes first");
        let nothing = decision_page(project_id, None, None, Some(vec![]), None, None, Some(50), None);
        assert_eq!(answer(nothing.unwrap()), (vec![], 0));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `decision_edge_candidates` against a real store: a project well past the cap answers with the newest
    /// ones up to it, the text reaches the read, and neither the decision itself nor one it already has an
    /// edge with comes back.
    #[test]
    fn decision_edge_candidates_are_capped_and_narrowed_against_a_real_store() {
        const CAP: usize = 50;
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("decision-edge-candidates");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let made: Vec<i64> = (0..CAP * 3)
            .map(|n| {
                store
                    .add_decision(amenbo_core::ops::decision::NewDecision {
                        proposed_by: None,
                        title: if n == 0 { "台帳を末尾から読む".into() } else { format!("決定{n}") },
                        body: String::new(),
                        project_id,
                        made_in: None,
                    })
                    .unwrap()
                    .id
            })
            .collect();
        drop(store);

        let newest = made[made.len() - 1];
        let linked = made[made.len() - 2];
        decision_builds_on(newest, linked).unwrap();
        let ids = |decision_id: i64, text: &str| -> Vec<i64> {
            decision_edge_candidates(decision_id, text.to_string()).unwrap().iter().map(|d| d.id).collect()
        };

        let expected: Vec<i64> = made.iter().rev().skip(2).take(CAP).copied().collect();
        assert_eq!(ids(newest, ""), expected);
        assert!(!ids(linked, "").contains(&newest), "the edge counts from its other end too");

        assert_eq!(ids(newest, "台帳"), vec![made[0]], "the text reaches past the first ones");
        assert!(ids(newest, "どこにも無い語").is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_search` against a real store, for the reason its decision twin above is: the board's search
    /// is one call, and a call that only ever runs against a mock is a call nobody has run.
    ///
    /// The two things the mocks cannot say: that a **phrase** reaches core intact — the door the board
    /// gained by handing the term over structurally instead of through a filter expression the grammar
    /// splits on whitespace — and that the words may land on different faces of the same task.
    #[test]
    fn task_search_runs_against_a_real_store_and_takes_a_phrase() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("task-search");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let mut add = |title: &str, notes: &str| {
            store
                .add_task(amenbo_core::ops::task::NewTask {
                    title: title.into(),
                    project_id: Some(project_id),
                    due: None,
                    start: None,
                    priority: None,
                    notes: notes.into(),
                    created_by_kind: Some(ActorKind::Ai),
                    at_binding_id: None,
                    role_id: None,
                    made_in_run_step_id: None,
                    made_in: None,
                })
                .unwrap()
                .id
        };
        let both = add("配送の見直し", "計測してから決める");
        let title_only = add("配送の値付け", "");
        let commented = add("無関係な題", "");
        store.add_task_comment(commented, ActorKind::Ai, "ここには出るはず").unwrap();
        drop(store);

        // Two words, each landing on a different face of the same task — the query that had no way of
        // being written in the filter grammar at all.
        let hits = task_search(project_id, "配送 計測".to_string()).expect("the command runs");
        assert_eq!(hits, vec![both], "both terms must land, though not on the same face");
        assert!(!hits.contains(&title_only), "one of the two words is not enough");

        // The comment arm, as on the decision side: the board's cards carry a comment count, not bodies.
        assert_eq!(task_search(project_id, "出るはず".to_string()).unwrap(), vec![commented]);

        // A term nowhere is an empty answer, not an error.
        assert!(task_search(project_id, "どこにも無い語".to_string()).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The card dates the task: both stamps ride the wire, so the detail pane can say when a task was
    /// filed and whether anything has written to it since. Pinned here because the two are the row's own
    /// columns forwarded untouched — a drop between the read and the DTO would leave the pane silently
    /// dateless rather than failing.
    #[test]
    fn the_card_carries_when_the_task_was_written() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("card-stamps");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let id = store
            .add_task(amenbo_core::ops::task::NewTask {
                title: "いつ書かれたか".into(),
                project_id: Some(project_id),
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
            .unwrap()
            .id;

        let card = {
            let read_model = store.read_model();
            let row = amenbo_core::store_engine::read::task_card_row(read_model.conn(), id).unwrap().unwrap();
            task_card_from_row(&store, row)
        };
        // The stamps core wrote, forwarded as they are stored. A task nobody has written to since carries
        // them equal, which is what lets the pane drop the second one.
        let detail = store.task_detail(id).unwrap();
        assert_eq!(card.created_at, detail.created_at.to_rfc3339_z(), "the card dates the task");
        assert_eq!(card.updated_at, detail.updated_at.to_rfc3339_z(), "and says when it was last written to");
        assert_eq!(card.created_at, card.updated_at, "nothing has written to it since it was filed");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The card gates the holder-side premise surface (`AMB-D-366`) on `in_progress`: a task that was never
    /// reserved carries no `premise_change` even with a blocker on it, and a premise that was already there
    /// *before* the reservation is not a change *after* it. (Detection of a premise pinned on after the
    /// status began — the `Some` path — is core's, pinned in `store_engine::read`'s own tests; here we pin
    /// that `task_card_from_row` runs the read only for the holder and forwards a no-change as `None`.)
    #[test]
    fn the_card_reads_the_premise_surface_only_for_an_in_progress_holder() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("premise-card");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project_id = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "テストPJ".into(),
                view: View::List,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        let mk = |store: &mut Store, title: &str| {
            let id = store
                .add_task(amenbo_core::ops::task::NewTask {
                    title: title.into(),
                    project_id: Some(project_id),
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
                .unwrap()
                .id;
            store.finish_task_creation(id, ActorKind::Human).unwrap();
            id
        };
        let held = mk(&mut store, "タスク");
        let blocker = mk(&mut store, "ブロッカー");

        let card = |store: &Store, id: i64| {
            let read_model = store.read_model();
            let row = amenbo_core::store_engine::read::task_card_row(read_model.conn(), id)
                .unwrap()
                .unwrap();
            task_card_from_row(store, row)
        };

        // A blocker on a task that is still `todo` (never reserved): only a holder is at risk, so no surface.
        store.depend_task(held, blocker, Some(ActorKind::Ai)).unwrap();
        assert!(
            card(&store, held).premise_change.is_none(),
            "a task that was never reserved carries no holder-side surface, blocker or not"
        );

        // Drop the blocker so the task is ready, then reserve it. The blocker was there *before* the
        // reservation and is now gone, so nothing was pinned on *after* the status began → no change.
        store.undepend_task(held, blocker).unwrap();
        store.set_task_status(held, TaskStatus::InProgress, ActorKind::Ai).unwrap();
        assert_eq!(card(&store, held).status, "in_progress", "the task is reserved");
        assert!(
            card(&store, held).premise_change.is_none(),
            "with no premise pinned on after the reservation, the holder sees no change"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Pins that one wing of the reservation guard — **a reservation is refused while its premises
    /// are unmet** — holds on the GUI path too. `task_status` **passes core's error straight
    /// through**, and the front end's mutator puts the exception in a toast (`run` in `store.tsx`),
    /// so as long as `code` stays `not_ready` and `message_en` states **the reason and the way
    /// out**, a drop on the kanban board becomes a toast that says why. Let that slip and,
    /// from the GUI, it turns into "I dragged it and it silently snapped back". A card's column is
    /// drawn from the source of truth (`status`), so a refused reservation never moved the column in
    /// the first place — no optimistic-update rollback is needed. Also pins that the status does not
    /// regress.
    #[test]
    fn task_status_surfaces_not_ready_with_its_reason() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("notready");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };

        let blocker = task_add(Some(project_id), "先行".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let dependent = task_add(Some(project_id), "後続".into(), None, None, None, None, None, None).unwrap().tasks[0];
        finish_creating(blocker);
        finish_creating(dependent);
        {
            let mut store = Store::open().unwrap();
            store.depend_task(dependent, blocker, Some(ActorKind::Human)).unwrap();
        }

        let err = task_status(dependent, "in_progress".into())
            .err()
            .expect("reservation is rejected when the premise is unmet");
        assert_eq!(err.code, "not_ready", "code reaches the webview as not_ready");
        assert!(err.message_en.contains("blocker"), "the reason names the blocker: {}", err.message_en);

        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();
        assert_eq!(card(dependent).status, "todo", "a rejected reservation does not move the column (no rollback needed)");

        task_status(blocker, "done".into()).unwrap();
        task_status(dependent, "in_progress".into()).expect("reservation succeeds once the premise clears");
        assert_eq!(card(dependent).status, "in_progress");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The detail pane lists both ends of a task's dependencies, and an ended task stays on the list
    /// with the status it ended in — where the card's own `blocked_by` lets go of it.
    #[test]
    fn task_dependencies_reads_both_ends_with_ended_tasks_kept() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("taskdeps");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let add = |name: &str| {
            let id = task_add(Some(project_id), name.into(), None, None, None, None, None, None).unwrap().tasks[0];
            finish_creating(id);
            id
        };
        let (finished, dropped, open) = (add("完了した先行"), add("却下した先行"), add("未完了の先行"));
        let (task, after) = (add("本体"), add("後続"));
        {
            let mut store = Store::open().unwrap();
            for blocker in [finished, dropped, open] {
                store.depend_task(task, blocker, Some(ActorKind::Human)).unwrap();
            }
            store.depend_task(after, task, Some(ActorKind::Human)).unwrap();
        }
        task_status(finished, "done".into()).unwrap();
        task_status(dropped, "rejected".into()).unwrap();

        let rows = |list: Vec<LinkedTaskRefDto>| {
            list.into_iter().map(|t| (t.id, t.name, t.r#ref, t.status)).collect::<Vec<_>>()
        };
        let row = |id: i64, name: &str, status: &str| {
            (id, name.to_string(), Some(amenbo_core::idref::task(id)), status.to_string())
        };
        let deps = task_dependencies(task).unwrap();
        assert_eq!(
            rows(deps.blockers),
            [
                row(finished, "完了した先行", "done"),
                row(dropped, "却下した先行", "rejected"),
                row(open, "未完了の先行", "todo"),
            ]
        );
        assert_eq!(rows(deps.dependents), [row(after, "後続", "todo")]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The fifth premise (`AMB-D-990`) reaches the card by name, so the chip that says a task waits on
    /// a value to close can name the value; and the count the panel asks before raising the setting is
    /// the one raising it then holds.
    #[test]
    fn task_card_names_the_values_it_waits_on_and_the_panel_reads_the_count_beforehand() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("waitalong");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, axis, v1, v2) = {
            let mut store = Store::open().unwrap();
            let p = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id;
            let axis = store
                .dimension_add(
                    p,
                    amenbo_core::ops::dimension::NewDimension {
                        name: "リリース".into(),
                        ordered: true,
                        role: DimensionRole::Closable,
                        ..Default::default()
                    },
                )
                .unwrap()
                .id;
            let v1 = store.dimension_value_add(axis, "v1", None, None).unwrap().id;
            let v2 = store.dimension_value_add(axis, "v2", None, None).unwrap().id;
            (p, axis, v1, v2)
        };
        let task = task_add(Some(project_id), "後の段".into(), None, None, None, None, None, None).unwrap().tasks[0];
        finish_creating(task);
        task_set_dimension_value(task, v2).unwrap();
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        assert!(card(task).waiting_on_values.is_empty(), "an axis without the setting holds nobody");
        assert_eq!(dimension_sequential_held(axis).unwrap(), 1, "but the panel reads who raising it would hold");

        dimension_update(axis, None, None, None, None, None, None, None, None, Some(true)).unwrap();
        let c = card(task);
        assert!(!c.ready, "v1 is still open ahead of v2");
        let named: Vec<(&str, &str)> =
            c.waiting_on_values.iter().map(|w| (w.axis.as_str(), w.value.as_str())).collect();
        assert_eq!(named, vec![("リリース", "v1")], "and the card names it");

        dimension_value_set_closed(v1, true).unwrap();
        let c = card(task);
        assert!(c.ready && c.waiting_on_values.is_empty(), "closing v1 lets the task be picked up");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The card derives `ready` itself, so it can drift from what the reserve enforces. A start day
    /// still ahead holds a reservation down in core; if the card ignored it, the GUI would offer a
    /// task that `task status` then refuses. It names the day too, so the `ready: false` it draws is
    /// never one without a reason on screen.
    #[test]
    fn task_card_holds_ready_down_until_the_declared_start_day_arrives() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("startday");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };

        let task = task_add(Some(project_id), "実装".into(), None, None, None, None, None, None).unwrap().tasks[0];
        finish_creating(task);
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let c = card(task);
        assert!(c.ready, "nothing declared, nothing in the way");
        assert!(c.not_started_until.is_none(), "no start day is no reason");

        let set_start = |d: chrono::NaiveDate| {
            let mut store = Store::open().unwrap();
            store
                .update_task(task, amenbo_core::ops::task::TaskPatch {
                    start: Some(amenbo_core::model::Schedule::Day(d)),
                    ..Default::default()
                })
                .unwrap();
        };

        let today = amenbo_core::time::today();
        set_start(today + chrono::Duration::days(7));
        let c = card(task);
        assert!(!c.ready, "a start day still ahead holds the reservation down");
        assert_eq!(
            c.not_started_until,
            Some(ScheduleDto::Day { day: (today + chrono::Duration::days(7)).to_string() }),
            "and the card names the day, so the reason is on screen"
        );

        set_start(today);
        let c = card(task);
        assert!(c.ready, "the day arrives and the task is startable");
        assert!(c.not_started_until.is_none(), "a day that has come is no longer a reason");

        // A start at an instant crosses as the instant, not as the day it falls on (`AMB-D-1082`).
        let at = Timestamp::parse_rfc3339("2099-01-01T09:30:00Z").unwrap();
        Store::open()
            .unwrap()
            .update_task(task, amenbo_core::ops::task::TaskPatch {
                start: Some(amenbo_core::model::Schedule::At(at)),
                ..Default::default()
            })
            .unwrap();
        let c = card(task);
        assert!(!c.ready, "an instant still ahead holds the reservation down");
        assert_eq!(c.not_started_until, Some(ScheduleDto::At { at: at.to_rfc3339_z() }), "and is named with its time");
        assert_eq!(c.start, Some(ScheduleDto::At { at: at.to_rfc3339_z() }), "as is the field itself");
    }

    /// The reason a reservation was refused shows up only in a toast that vanishes in seconds. The
    /// card holds the same fact permanently and names **which decision is holding it down** — the
    /// detail pane draws that as a clickable affordance, and the ref leads somewhere from the card,
    /// not from the toast. The unsettled premises are a subset of `linked_decisions`; settle them
    /// and they disappear and `ready` goes up.
    #[test]
    fn task_card_names_the_unsettled_premise_that_holds_ready_down() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("premise");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };

        let task = task_add(Some(project_id), "実装".into(), None, None, None, None, None, None).unwrap().tasks[0];
        finish_creating(task);
        let did = decision_add(project_id, "決めごと".into(), Some("結論".into()), None).unwrap().decisions[0];
        decision_set_link(did, task, true).unwrap();

        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let c = card(task);
        assert!(!c.ready, "ready stays false while the basis is unsettled");
        assert_eq!(c.blocked_by_decisions.len(), 1, "names the decision it is held on");
        assert_eq!(c.blocked_by_decisions[0].id, did, "the detail pane can navigate by that decision's id");
        assert!(c.blocked_by_decisions[0].r#ref.is_some(), "the conversational ref (D-n) is carried too");
        assert_eq!(c.linked_decisions.len(), 1, "an unsettled premise is a subset of linked_decisions");
        assert!(task_status(task, "in_progress".into()).is_err(), "reservation is rejected");

        decision_finish_writing(did).unwrap();
        let c = card(task);
        assert!(c.ready, "ready once the basis is settled");
        assert!(c.blocked_by_decisions.is_empty(), "a settled premise no longer holds it back");
        assert_eq!(c.linked_decisions.len(), 1, "the link itself remains (traceability)");
        task_status(task, "in_progress".into()).expect("reservation succeeds once the premise settles");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_done` carries the completion report (`AMB-D-963`): it lands on the timeline in the same
    /// write as the transition, an empty one is refused with nothing written, and re-marking a done task
    /// does not pile a second copy on.
    #[test]
    fn task_done_keeps_the_report_and_refuses_an_empty_one() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("done-report");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let task = task_add(Some(project_id), "やり終えた作業".into(), None, None, None, None, None, None).unwrap().tasks[0];
        finish_creating(task);
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let err = task_done(task, "   ".into()).err().expect("an empty report must be refused");
        assert_eq!(err.code, "invalid_value", "the refusal carries core's code, not a GUI-local one");
        assert_eq!(card(task).status, "todo", "and nothing was written — the status did not move");
        assert_eq!(card(task).comments, 0, "nor was a blank comment left behind");

        let ack = task_done(task, "  入口を足して、テストで押さえた  ".into()).unwrap();
        assert_eq!(ack.tasks, vec![task], "the done acks its task");
        let c = card(task);
        assert_eq!(c.status, "done");
        assert!(c.completed_at.is_some(), "carried out — the completion time is set");
        assert_eq!(c.comments, 1, "the report is kept, as a comment");
        let body = {
            let store = Store::open().unwrap();
            store.comment_list(task, None, None).unwrap().comments[0].text.clone()
        };
        assert_eq!(body, "入口を足して、テストで押さえた", "trimmed, and otherwise as it was given");

        task_done(task, "二度目の報告".into()).unwrap();
        assert_eq!(card(task).comments, 1, "re-marking changes nothing, so it reports nothing twice");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_reject` exists for the one thing `task_status` cannot ask for — the reason — so what is
    /// under test is that the reason is **kept and required**: it lands on the timeline, an empty one
    /// is refused with nothing written, and re-rejecting does not pile a second copy on.
    #[test]
    fn task_reject_keeps_the_reason_and_refuses_an_empty_one() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("reject");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let task = task_add(Some(project_id), "やらないと決めた作業".into(), None, None, None, None, None, None).unwrap().tasks[0];
        // A creation still open has no status to close (`AMB-D-846`), and the reason is what is under test.
        finish_creating(task);
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let err = task_reject(task, "   ".into()).err().expect("an empty reason must be refused");
        assert_eq!(err.code, "invalid_value", "the refusal carries core's code, not a GUI-local one");
        assert_eq!(card(task).status, "todo", "and nothing was written — the status did not move");
        assert_eq!(card(task).comments, 0, "nor was a blank comment left behind");

        let ack = task_reject(task, "  測っても何も変わらなかった  ".into()).unwrap();
        assert_eq!(ack.tasks, vec![task], "the reject acks its task");
        let c = card(task);
        assert_eq!(c.status, "rejected");
        assert!(c.completed_at.is_none(), "a terminal, but not an achievement — no completion time");
        assert_eq!(c.comments, 1, "the reasoning is kept, as a comment");
        let body = {
            let store = Store::open().unwrap();
            store.comment_list(task, None, None).unwrap().comments[0].text.clone()
        };
        assert_eq!(body, "測っても何も変わらなかった", "trimmed, and otherwise as it was given");

        task_reject(task, "同じことを繰り返す".into()).unwrap();
        assert_eq!(card(task).comments, 1, "re-rejecting changes nothing, so it explains nothing twice");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Round-trips the write commands against an isolated store and checks that they land in the
    /// snapshot. What is under test is the wiring — args, emit, save, projection; the core ops
    /// themselves are already tested in core.
    #[test]
    fn write_commands_round_trip() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-test");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            p.id
        };

        let ack = task_add(Some(project_id), "結線テスト".into(), None, None, None, None, None, None).unwrap();
        assert_eq!(ack.tasks.len(), 1, "task_add returns the new task id");
        assert!(ack.scopes.contains(&"tasks"), "task_add invalidates the task lists");
        let id = ack.tasks[0];
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next();
        let t = card(id).expect("task added");
        assert_eq!(t.project_id, Some(project_id));
        assert_eq!(t.status, "todo");
        assert_eq!(t.created_by.as_ref().map(|a| a.kind), Some("human"));
        assert_eq!(t.id, 1, "the id is the conversational number");
        assert_eq!(t.r#ref, "AMB-T-1", "ref is the namespaced form");

        finish_creating(id);
        let ack = task_status(id, "in_progress".into()).unwrap();
        assert_eq!(ack.tasks, vec![id], "status acks the task");
        assert!(ack.scopes.contains(&"tasks"), "status invalidates the task lists");
        let t = card(id).unwrap();
        assert_eq!(t.status, "in_progress", "todo→in_progress reserves it");

        let err = task_status(id, "in_progress".into())
            .err()
            .expect("re-reserving an already in_progress task must be rejected");
        assert_eq!(err.code, "already_reserved", "GUI double-reserve is rejected via the core CAS");
        assert_eq!(card(id).unwrap().status, "in_progress", "rejected reserve does not regress the status");

        let _ = task_status(id, "blocked".into()).unwrap();
        assert_eq!(card(id).unwrap().status, "blocked");

        let ack = comment_add(id, "コメント".into()).unwrap();
        assert_eq!(ack.tasks, vec![id], "comment acks its task");
        assert_eq!(card(id).unwrap().comments, 1);

        let comment_id = {
            let store = Store::open().unwrap();
            store.comment_list(id, None, None).unwrap().comments[0].id
        };
        let ack = decision_promote(comment_id, "昇格した決定".into()).unwrap();
        let did = ack.decisions[0];
        let promoted = decisions_by_ids(vec![did]).unwrap().into_iter().next().unwrap();
        assert_eq!(promoted.body, "コメント", "promoted decision body is the task_comment text");
        assert!(promoted.linked_tasks.iter().any(|l| l.id == id), "promoted decision links its task");

        task_status(id, "done".into()).unwrap();
        assert_eq!(card(id).unwrap().status, "done");

        let snap = snapshot().unwrap();
        assert!(snap.activity.iter().any(|a| a.kind == "system"), "system events emitted");
        assert!(snap.activity.iter().any(|a| a.kind == "comment"), "comment in activity");

        let ack = dimension_add(project_id, "軸2".into()).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "dimension change invalidates the board lists");
        let proj_snap = snapshot().unwrap();
        let proj = proj_snap.projects.iter().find(|p| p.id == project_id).unwrap();
        assert!(proj.dimensions.iter().any(|d| d.name == "軸2"), "dimension added");

        let del_id = task_add(Some(project_id), "消す対象".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let ack = task_delete(del_id).unwrap();
        assert_eq!(ack.tasks, vec![del_id], "delete acks the removed task");
        assert!(card(del_id).is_none(), "deleted task drops from the list");
        let snap = snapshot().unwrap();
        let deleted = snap
            .activity
            .iter()
            .find(|a| a.event.as_ref().is_some_and(|e| e.kind == "task.deleted"))
            .expect("the deletion is on the timeline");
        assert_eq!(deleted.kind, "system");
        assert_eq!(deleted.target.id, del_id);
        assert_eq!(
            deleted.target.title, "消す対象",
            "a deleted row's name lives only in the ledger payload (the DB cannot join to it)"
        );

        let ack = task_assign(id, Some("ai".into())).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "assign invalidates the assignee-filtered lists");
        let t = card(id).unwrap();
        assert_eq!(t.assignee.as_ref().map(|a| a.kind), Some("ai"), "delegated to my AI");
        let _ = task_assign(id, None).unwrap();
        assert!(card(id).unwrap().assignee.is_none(), "unassigned");
        let snap = snapshot().unwrap();
        assert!(snap.activity.iter().any(|a| a.kind == "system" && a.event.as_ref().map(|e| e.kind == "task.assigned").unwrap_or(false)), "assigned event emitted");

        let sig_before = store_signature();
        let _ = task_add(Some(project_id), "シグネチャ確認".into(), None, None, None, None, None, None).unwrap();
        assert!(!sig_before.version.is_empty(), "store signature is answered when a store exists");
        assert_ne!(store_signature(), sig_before, "a write advances the store signature");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The two days a task can carry, from the face that had no way of writing them. Each one is set,
    /// read back off the card, and cleared — and clearing is asked for on its own, because a day that
    /// will not come off is a day the person cannot take back. The start day is asked one more thing:
    /// it is a premise of `ready`, so writing it has to move whether the task can be reserved at all.
    #[test]
    fn the_two_days_are_written_read_back_and_taken_away() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-days");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "期日PJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().expect("task");
        let on = |day: &str| Some(ScheduleDto::Day { day: day.into() });

        // Given at creation, both days are on the card the board draws from — no second visit needed.
        let id = task_add(
            Some(project_id),
            "日付つきで登録".into(),
            None,
            Some("2099-12-31".into()),
            Some("2099-01-01".into()),
            None,
            None,
            None,
        )
        .unwrap()
        .tasks[0];
        finish_creating(id);
        assert_eq!(card(id).due, on("2099-12-31"));
        assert_eq!(card(id).start, on("2099-01-01"));
        assert!(!card(id).ready, "a start day still ahead holds the task unready");
        assert_eq!(
            card(id).not_started_until,
            on("2099-01-01"),
            "and says so as the premise, beside the field itself"
        );

        // Edited afterwards, one field at a time.
        task_set_due(id, Some("2099-06-30".into())).unwrap();
        assert_eq!(card(id).due, on("2099-06-30"));

        // A day that has come is still the value the person put there, so the card carries it even
        // though it is no longer a reason to wait.
        task_set_start(id, Some("2000-01-01".into())).unwrap();
        let c = card(id);
        assert_eq!(c.start, on("2000-01-01"), "the field holds what was written");
        assert!(c.not_started_until.is_none(), "a day that has come is no longer a premise");
        assert!(c.ready, "and the task is reservable again");

        // Relative forms are read the way the CLI reads them, off this machine's own today
        // (`AMB-D-429`) — the GUI's date input sends `YYYY-MM-DD`, but the face does not narrow to it.
        task_set_due(id, Some("today".into())).unwrap();
        assert_eq!(card(id).due, on(&amenbo_core::time::date_to_string(amenbo_core::time::today())));

        // With a time on it, the value is the instant that time names on this machine's clock
        // (`AMB-D-1082`), and it replaces the day rather than sitting beside it.
        task_set_due(id, Some("2099-06-30 17:00".into())).unwrap();
        let five_pm = amenbo_core::time::parse_schedule("2099-06-30 17:00", Timestamp::now()).unwrap();
        assert!(matches!(five_pm, amenbo_core::model::Schedule::At(_)), "a time makes it an instant");
        assert_eq!(card(id).due, Some(ScheduleDto::from(five_pm)));
        task_set_start(id, Some("2099-01-01 09:00".into())).unwrap();
        assert!(matches!(card(id).start, Some(ScheduleDto::At { .. })), "the start takes a time too");
        assert!(!card(id).ready, "and an instant still ahead holds the task unready as a day does");
        task_set_start(id, Some("2000-01-01".into())).unwrap();
        assert_eq!(card(id).start, on("2000-01-01"), "taking the time off is the day alone again");

        // Both ways of saying "no day": nothing at all, and the empty string a cleared date input sends.
        let ack = task_set_due(id, None).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "the cards draw the due date, so they refetch");
        assert!(card(id).due.is_none(), "the due date comes off");
        task_set_start(id, Some(String::new())).unwrap();
        assert!(card(id).start.is_none(), "and so does the start day");

        // A date that is not one is refused rather than quietly ignored.
        let err = task_set_due(id, Some("31/12/2099".into())).err().expect("not a date");
        assert_eq!(err.code, "invalid_value");
        let err = task_set_due(id, Some("2099-12-31 25:00".into())).err().expect("not a time");
        assert_eq!(err.code, "invalid_value");
        assert!(card(id).due.is_none(), "and the refusal wrote nothing");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The two stages of a creation on the GUI's face (`AMB-D-554`): what `task_add` hands back is still
    /// being created — drawn on the board like any other card, but refused a reservation — and
    /// `task_finish_creating` is what ends that. Finishing one already finished is a no-op, and it is
    /// short-circuited rather than written, so nothing lands on the ledger saying nothing changed.
    #[test]
    fn a_creation_is_two_stages_here_too() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-finish-creating");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "作成PJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let id = task_add(Some(project_id), "作りかけ".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let t = card(id);
        assert!(t.draft, "a creation lands unfinished");
        assert!(!t.ready, "which is the fourth premise holding the reservation back");
        let err = task_status(id, "in_progress".into())
            .err()
            .expect("a task still being created cannot be reserved");
        assert_eq!(err.code, "not_ready", "and it is the premise, not the CAS, that turns it away");

        let ack = task_finish_creating(id).unwrap();
        assert_eq!(ack.tasks, vec![id], "finishing acks the task");
        assert!(ack.scopes.contains(&"tasks"), "and invalidates the lists it now belongs in");
        let t = card(id);
        assert!(!t.draft, "the creation is finished");
        assert!(t.ready, "so nothing holds the reservation back");
        assert_eq!(t.status, "todo", "and ending a creation moves nothing else");

        let before = store_signature();
        task_finish_creating(id).unwrap();
        assert_eq!(store_signature(), before, "finishing an already finished creation writes nothing");

        let _ = task_status(id, "in_progress".into()).unwrap();
        assert_eq!(card(id).status, "in_progress", "and now it can be picked up");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Checks the decision-comment wiring end to end against an isolated store.
    /// `decision_comment_add` writes to the dedicated `decision_comment` table, and
    /// `decision_comments` reads back DTOs, oldest first, carrying the author's facet and the
    /// relative time. The ack invalidates the decisions scope and the target decision — what makes
    /// the GUI refetch the thread. Reading an unknown decision is empty; posting to one is an error.
    #[test]
    fn decision_comment_commands_round_trip() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-deccomment");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "決定PJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            p.id
        };
        let did = decision_add(project_id, "決めごと".into(), Some("結論".into()), None)
            .unwrap()
            .decisions[0];

        assert!(decision_comments(did).unwrap().is_empty(), "no comments initially");

        let ack = decision_comment_add(did, "一言目".into()).unwrap();
        assert_eq!(ack.decisions, vec![did], "comment_add acks its decision");
        assert!(ack.scopes.contains(&"decisions"), "invalidates the decision views");
        let _ = decision_comment_add(did, "二言目".into()).unwrap();

        let comments = decision_comments(did).unwrap();
        assert_eq!(comments.len(), 2, "both comments read back");
        assert_eq!(comments[0].text, "一言目", "oldest first");
        assert_eq!(comments[1].text, "二言目");
        assert_eq!(comments[0].author.kind, "human", "human facet author");
        assert!(!comments[0].at.is_empty(), "the time the front end words is carried");

        let rm = decision_comment_remove(comments[0].id, did).unwrap();
        assert_eq!(rm.decisions, vec![did], "comment_remove acks its decision");
        assert!(rm.scopes.contains(&"decisions"), "invalidates the decision views");
        let left = decision_comments(did).unwrap();
        assert_eq!(left.len(), 1, "only the deleted comment is gone");
        assert_eq!(left[0].text, "二言目");
        assert!(decision_comment_remove(9999, did).is_ok(), "removing a gone comment is a noop");

        assert!(decision_comments(9999).unwrap().is_empty(), "unknown decision reads empty");
        assert!(decision_comment_add(9999, "x".into()).is_err(), "unknown decision rejects a comment");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Pins that the decision card (`decisions_by_ids` → `decision_card_row` →
    /// `decision_card_from_row`) carries every one of its cross-link fields. Everything the decision
    /// detail pane draws — the supersession chain, amendments, premises and their rot, the status of
    /// the work it spawned — rides on this one DTO.
    #[test]
    fn decision_card_carries_every_cross_link() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-deccard");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "決定PJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let add = |title: &str| decision_add(project_id, title.into(), Some("結論".into()), None).unwrap().decisions[0];
        let card = |id: i64| decisions_by_ids(vec![id]).unwrap().into_iter().next().unwrap();

        let old = add("UTC で保存する");
        let partial = add("端では現地時刻で出す");
        let premise = add("台帳は末尾から読む");
        let head = add("整数キーで持つ");

        decision_finish_writing(head).unwrap();
        decision_supersede(head, old).unwrap();
        decision_amend(head, partial).unwrap();
        decision_builds_on(head, premise).unwrap();
        let shipped = task_add(Some(project_id), "整数キーへ移行".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let pending = task_add(Some(project_id), "GUI を追従させる".into(), None, None, None, None, None, None).unwrap().tasks[0];
        decision_set_link(head, shipped, true).unwrap();
        decision_set_link(head, pending, true).unwrap();
        // A creation still open has no status to close (`AMB-D-846`); what the card reads is the link.
        finish_creating(shipped);
        task_status(shipped, "done".into()).unwrap();

        let c = card(head);
        assert_eq!(c.r#ref, amenbo_core::idref::decision(head), "the conversational ref is the display form of the id");
        assert_eq!(c.status, "decided", "the verdict a saved decision carries");
        assert!(!c.draft, "the writing ended, so the card reads it as settled");
        assert!(c.decided_at.is_some(), "a settled decision has a decided-on date");
        assert!(!c.decided_by.as_ref().unwrap().name.is_empty(), "who decided is carried too");
        assert_eq!(c.supersedes.len(), 1, "the decision it superseded");
        assert_eq!(c.supersedes[0].id, old);
        assert_eq!(c.supersedes[0].r#ref, Some(amenbo_core::idref::decision(old)), "carries the other side's ref too");
        assert_eq!(c.amends.len(), 1, "the decision it partly amended");
        assert_eq!(c.amends[0].id, partial);
        assert_eq!(c.builds_on.len(), 1, "the decision it builds on");
        assert_eq!(c.builds_on[0].id, premise);
        assert!(c.builds_on[0].superseded_by.is_none(), "no rot note when nothing replaced the premise");
        assert!(c.superseded_by.is_empty(), "the reverse lookup is still empty");
        assert!(c.amended_by.is_empty());
        assert!(c.built_on_by.is_empty());

        let mut linked: Vec<_> = c.linked_tasks.iter().map(|t| (t.id, t.status.as_str())).collect();
        linked.sort();
        assert_eq!(linked, vec![(shipped, "done"), (pending, "todo")], "remaining work and finished work");
        assert!(c.linked_tasks[0].r#ref.is_some(), "the task's conversational ref is carried too (the detail pane uses it to navigate)");

        let c_old = card(old);
        assert_eq!(c_old.superseded_by.iter().map(|r| r.id).collect::<Vec<_>>(), vec![head]);
        assert_eq!(card(partial).amended_by.iter().map(|r| r.id).collect::<Vec<_>>(), vec![head]);
        assert!(card(partial).superseded_by.is_empty(), "amending draws no supersedes edge at the target");
        assert_eq!(card(premise).built_on_by.iter().map(|r| r.id).collect::<Vec<_>>(), vec![head], "the radius of impact");

        let killer = add("台帳は先頭から読む");
        decision_supersede(killer, premise).unwrap();
        let c = card(head);
        assert_eq!(
            c.builds_on[0].superseded_by,
            Some(amenbo_core::idref::decision(killer)),
            "surfaces the decision standing on the rotted premise",
        );

        decision_unlink_edge(head, old).unwrap();
        assert!(card(head).supersedes.is_empty(), "an unlinked edge disappears from the card");
        assert!(card(old).superseded_by.is_empty(), "unlinking supersedes takes the edge off the target (no cleanup)");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Checks taking back a task comment (deleting it for good) at the GUI command layer. A comment
    /// added with `comment_add` is removed by `comment_remove` and drops out of the task's activity,
    /// which is where the GUI's comment list comes from. The ack has the same scope as `comment_add`
    /// (tasks plus the target task), so the card's comment count is refetched too.
    #[test]
    fn comment_remove_drops_it_from_the_task_activity() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-commentrm");
        std::env::set_var("AMENBO_HOME", &tmp);

        provision_project("PJ").unwrap();
        let project_id = snapshot().unwrap().projects[0].id;
        let tid = task_add(Some(project_id), "コメントを消す".into(), None, None, None, None, None, None).unwrap().tasks[0];

        let _ = comment_add(tid, "誤投稿".into()).unwrap();
        let _ = comment_add(tid, "残すコメント".into()).unwrap();
        let comments = |id: i64| -> Vec<ActivityItemDto> {
            task_activity(id, None).unwrap().into_iter().filter(|a| a.kind == "comment").collect()
        };
        let before = comments(tid);
        assert_eq!(before.len(), 2, "both comments are on the timeline");
        let mistaken = before.last().unwrap();
        assert_eq!(mistaken.text.as_deref(), Some("誤投稿"));

        let ack = comment_remove(mistaken.id, tid).unwrap();
        assert_eq!(ack.tasks, vec![tid], "comment_remove acks its task (the card's comment count moves)");
        assert!(ack.scopes.contains(&"tasks"), "invalidates the lists");

        let left = comments(tid);
        assert_eq!(left.len(), 1, "only the deleted comment is gone");
        assert_eq!(left[0].text.as_deref(), Some("残すコメント"));
        assert!(comment_remove(9999, tid).is_ok(), "removing a gone comment is a noop");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A comment can be fixed in place — not deleted and reposted. The id does not change, and its
    /// position on the timeline does not move. The ack has the same scope as `comment_add`.
    #[test]
    fn comment_edit_rewrites_the_body_in_place() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-commentedit");
        std::env::set_var("AMENBO_HOME", &tmp);

        provision_project("PJ").unwrap();
        let project_id = snapshot().unwrap().projects[0].id;
        let tid = task_add(Some(project_id), "コメントを直す".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let _ = comment_add(tid, "誤字のある投稿".into()).unwrap();

        let posted: Vec<ActivityItemDto> =
            task_activity(tid, None).unwrap().into_iter().filter(|a| a.kind == "comment").collect();
        let cid = posted[0].id;

        let ack = comment_edit(cid, tid, "直した投稿".into()).unwrap();
        assert_eq!(ack.tasks, vec![tid], "comment_edit acks its task");
        assert!(ack.scopes.contains(&"tasks"), "invalidates the lists");

        let after: Vec<ActivityItemDto> =
            task_activity(tid, None).unwrap().into_iter().filter(|a| a.kind == "comment").collect();
        assert_eq!(after.len(), 1, "editing does not post a second comment");
        assert_eq!(after[0].id, cid, "the id survives the edit");
        assert_eq!(after[0].text.as_deref(), Some("直した投稿"));
        assert!(comment_edit(9999, tid, "x".into()).is_err(), "editing a gone comment is an error");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Round-trips the project settings commands: `project_get` returns the fields for the prefill,
    /// `project_update` applies the delta (name/notes/color/icon/view), `project_set_archived` takes the
    /// project out of the snapshot (`project_overview` — live and not archived) and brings it back,
    /// and `project_delete` destroys it for good. The evidence that the wiring holds.
    #[test]
    fn project_settings_round_trip_via_command() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-projset");
        std::env::set_var("AMENBO_HOME", &tmp);

        provision_project("設定PJ").unwrap();
        let project_id = snapshot()
            .unwrap()
            .projects
            .iter()
            .find(|p| p.name == "設定PJ")
            .expect("created project is visible")
            .id;

        let got = project_get(project_id).unwrap();
        assert_eq!(got.name, "設定PJ");
        assert_eq!(got.notes, "");
        assert!(!got.archived);

        let ack = project_update(
            project_id,
            Some("改名PJ".into()),
            Some("メモ本文".into()),
            None,
            None,
            None,
            Some("list".into()),
        )
        .unwrap();
        assert!(ack.scopes.contains(&"tasks"), "project_update invalidates the board/project lists");
        let got = project_get(project_id).unwrap();
        assert_eq!(got.name, "改名PJ", "rename persisted");
        assert_eq!(got.notes, "メモ本文", "notes persisted");
        assert_eq!(got.view, "list", "default view persisted");

        assert!(
            project_update(project_id, None, None, None, None, None, Some("kanban".into())).is_err(),
            "an invalid view is rejected"
        );

        // The icon is registered as a pair (`AMB-D-839`): the display version comes back on the prefill,
        // and the original the webview handed over is in the blob store under the hash the row records.
        let original = b"the file the human chose".to_vec();
        project_update(
            project_id,
            None,
            None,
            None,
            Some("data:image/png;base64,AAAA".into()),
            Some(original.clone()),
            None,
        )
        .unwrap();
        assert_eq!(project_get(project_id).unwrap().icon.as_deref(), Some("data:image/png;base64,AAAA"));
        let store = open_store_read().unwrap();
        let sources = {
            let read_model = store.read_model();
            amenbo_core::store_engine::read::project_icon_sources(read_model.conn()).unwrap()
        };
        let hash = sources.iter().next().expect("the row names its original").clone();
        assert_eq!(
            store.blobs().read(&hash).unwrap(),
            original,
            "the original was ingested under the hash the project row names"
        );
        drop(store);

        // The empty string is the clear, the way it is for a facet avatar.
        project_update(project_id, None, None, None, Some(String::new()), None, None).unwrap();
        assert_eq!(project_get(project_id).unwrap().icon, None, "clearing takes the display version away");

        project_set_archived(project_id, true).unwrap();
        assert!(
            !snapshot().unwrap().projects.iter().any(|p| p.id == project_id),
            "archived project drops out of the sidebar projection"
        );
        assert!(
            project_list_archived().unwrap().iter().any(|p| p.id == project_id),
            "archived project appears in the archived read path"
        );
        assert!(project_get(project_id).unwrap().archived, "get still reads the archived project");

        project_set_archived(project_id, false).unwrap();
        assert!(
            snapshot().unwrap().projects.iter().any(|p| p.id == project_id),
            "unarchived project returns to the sidebar projection"
        );
        assert!(
            !project_list_archived().unwrap().iter().any(|p| p.id == project_id),
            "unarchived project leaves the archived read path"
        );

        project_delete(project_id).unwrap();
        assert!(
            !snapshot().unwrap().projects.iter().any(|p| p.id == project_id),
            "deleted project is gone from the projection"
        );
        assert!(project_get(project_id).is_err(), "get of a deleted project errors");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The `project_move` command wires through to `project.order_key` (`Store::project_move`) and
    /// changes the order of the sidebar projection (`build_snapshot` stacks projects in `order_key`
    /// order). Creates three projects — appended at the bottom, so they come out in creation
    /// order — reorders them with `before`, `top` and `bottom`, and checks that the snapshot's order
    /// moves with them. This is what drag-and-drop rests on. An invalid position, or a missing
    /// anchor, is refused.
    #[test]
    fn project_move_reorders_via_command() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-projmove");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (a, b, c) = {
            let mut store = Store::open().unwrap();
            let mk = |store: &mut Store, name: &str| {
                store.project_add(
                    amenbo_core::ops::project::NewProject {
                        name: name.into(),
                        view: View::List,
                        notes: String::new(),
                        color: None,
                    },
                )
                .unwrap()
                .id
            };
            let a = mk(&mut store, "A");
            let b = mk(&mut store, "B");
            let c = mk(&mut store, "C");
            (a, b, c)
        };

        let order = || -> Vec<i64> { snapshot().unwrap().projects.iter().map(|p| p.id).collect() };
        assert_eq!(order(), vec![a, b, c], "initial order is creation (bottom) order");

        let ack = project_move(c, "before".into(), Some(a)).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "project_move invalidates the board/project lists");
        assert_eq!(order(), vec![c, a, b], "C moved before A");

        project_move(a, "bottom".into(), None).unwrap();
        assert_eq!(order(), vec![c, b, a], "A moved to the bottom");

        project_move(b, "top".into(), None).unwrap();
        assert_eq!(order(), vec![b, c, a], "B moved to the top");

        assert!(project_move(a, "sideways".into(), None).is_err(), "an invalid position is rejected");
        assert!(project_move(a, "before".into(), None).is_err(), "before without an anchor is rejected");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Round-trips per-comment attachments at the command layer. `attachment_add` with
    /// `target_type="task_comment"` hangs an attachment off a comment id, `attachments_for` reads it
    /// back by the same id, and it **never bleeds into the task body's attachments** — they are
    /// different targets. The ack puts the comment id in `tasks` so the attachments query gets
    /// invalidated (`applyAck` matches on `["attachments", type, id]`).
    #[test]
    fn comment_attachment_round_trips_via_command() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-cattach");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "添付PJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            p.id
        };
        let task_id = task_add(Some(project_id), "添付親タスク".into(), None, None, None, None, None, None).unwrap().tasks[0];
        comment_add(task_id, "添付を付けるコメント".into()).unwrap();
        let comment_id = {
            let store = Store::open().unwrap();
            store.comment_list(task_id, None, None).unwrap().comments[0].id
        };

        let file = tmp.join("note.txt");
        std::fs::write(&file, b"hello").unwrap();
        let ack = attachment_add(
            "task_comment".into(),
            comment_id,
            file.to_string_lossy().into_owned(),
        )
        .unwrap();
        assert!(
            ack.tasks.contains(&comment_id),
            "comment attach acks the comment id for attachments invalidation"
        );

        let on_comment = attachments_for("task_comment".into(), comment_id).unwrap();
        assert_eq!(on_comment.len(), 1, "the comment carries its own attachment");
        assert_eq!(on_comment[0].filename.as_deref(), Some("note.txt"));
        let on_body = attachments_for("task".into(), task_id).unwrap();
        assert!(on_body.is_empty(), "the comment attachment does not bleed into the task body");

        attachment_remove(on_comment[0].id, "task_comment".into(), comment_id).unwrap();
        assert!(attachments_for("task_comment".into(), comment_id).unwrap().is_empty(), "removed comment attachment is gone");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `project_add_folder` turns the chosen folder into a new project: (1) on a machine with no store
    /// yet it brings one into being, (2) the project row, named after the folder, appears in the
    /// snapshot, (3) a `.amenbo` pointer is written into the folder, and (4) a folder that already has
    /// a `.amenbo` is refused with `init_pointer_exists`. It is the GUI's only way to raise a project
    /// (`AMB-D-532`), so the first of those is the genesis path for the whole app. The native folder
    /// picker cannot be driven from a Rust test, so the command itself (which takes a dir argument) is
    /// called directly to check the wiring: guard, creation, pointer.
    #[test]
    fn project_add_folder_inits_visible_project_and_guards() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-projfolder-home");
        let dir = amenbo_scratch::scratch("app-projfolder-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        project_add_folder(dir.to_string_lossy().to_string(), None).unwrap();

        let engine = amenbo_core::config::Paths::resolve().unwrap().store_file;
        assert!(engine.is_file(), "the store is created on disk at {}", engine.display());
        assert!(dir.join(".amenbo").is_file(), ".amenbo pointer is written into the folder");

        let folder_name = dir.file_name().unwrap().to_string_lossy().to_string();
        let snap = snapshot().unwrap();
        assert!(
            snap.projects.iter().any(|p| p.name == folder_name),
            "the folder-init project (named after the folder) is visible"
        );

        match project_add_folder(dir.to_string_lossy().to_string(), None) {
            Ok(_) => panic!("re-init on a bound folder must be rejected"),
            Err(e) => assert_eq!(e.code, "init_pointer_exists", "re-init on a bound folder is rejected"),
        }

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder with no `.amenbo` but an Amenbo managed block — a stale marker left by a clone, a
    /// copy, or debris — is **not hard-blocked**. A marker is no proof of ownership, so when no
    /// living project in the registry claims it, init carries on: it brings a project into being and
    /// writes the pointer.
    #[test]
    fn project_add_folder_marker_only_continues_and_recovers_the_pointer() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-markeronly-home");
        let dir = amenbo_scratch::scratch("app-markeronly-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        amenbo_core::agents::upsert_into_dir(&dir, None, amenbo_core::config::Paths::command_name());
        assert!(amenbo_core::agents::dir_has_managed_block(&dir), "precondition: a borrowed managed block is present");
        assert!(!dir.join(".amenbo").is_file(), "precondition: no owning pointer yet");

        project_add_folder(dir.to_string_lossy().to_string(), None).unwrap();
        assert!(dir.join(".amenbo").is_file(), "the pointer is written after continuing init");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The input step of the creation screen is "name required, folder optional". Checks that when a
    /// folder is bound, the `name` the front end passes is what the project is named — **not the
    /// folder's name** — with surrounding whitespace trimmed.
    #[test]
    fn project_add_folder_uses_provided_name_over_basename() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-projfolder-name-home");
        let dir = amenbo_scratch::scratch("app-projfolder-name-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        project_add_folder(dir.to_string_lossy().to_string(), Some("  マイPJ  ".to_string())).unwrap();

        let folder_name = dir.file_name().unwrap().to_string_lossy().to_string();
        let snap = snapshot().unwrap();
        assert!(
            snap.projects.iter().any(|p| p.name == "マイPJ"),
            "the project is named after the provided name (trimmed), not the folder"
        );
        assert!(
            !snap.projects.iter().any(|p| p.name == folder_name),
            "the folder basename is not used when a name is provided"
        );

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Folder management in project settings, round-tripped: bind an existing folder to an existing
    /// project (`project_bind_folder`), list it by reverse lookup (`project_bound_folders`), then
    /// unbind it (`project_unbind_folder`). The native folder picker cannot be driven from Rust, so
    /// the commands themselves (taking a dir argument) are called directly to check that (1) bind
    /// places `.amenbo` and the AI guidance managed block and one row appears in the reverse lookup,
    /// (2) a nested binding is refused, (3) a folder that does not exist is refused, and (4) unbind
    /// removes the pointer and the managed block and the row leaves the reverse lookup, while the
    /// store itself remains.
    #[test]
    fn project_bind_unbind_folder_round_trips() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-bindfolder-home");
        let dir = amenbo_scratch::scratch("app-bindfolder-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "紐付けPJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            p.id
        };

        match project_bind_folder(project_id, dir.join("does-not-exist").to_string_lossy().to_string()) {
            Ok(_) => panic!("binding a non-existent folder must be rejected"),
            Err(e) => assert_eq!(e.code, "not_found", "a missing folder is rejected"),
        }

        project_bind_folder(project_id, dir.to_string_lossy().to_string()).unwrap();
        assert!(dir.join(".amenbo").is_file(), ".amenbo pointer is written into the bound folder");
        assert!(amenbo_core::agents::dir_has_managed_block(&dir), "bind upserts the AI guidance managed block");
        let listed = project_bound_folders(project_id).unwrap();
        assert_eq!(listed.len(), 1, "the reverse lookup shows exactly the bound folder");
        assert!(listed[0].exists, "an existing bound folder is flagged AI-ready (exists)");
        let bound = Store::open().unwrap().bound_folders_of(project_id).unwrap();
        assert_eq!(listed[0].id, bound[0].id, "it is named by its binding row's id");

        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        match project_bind_folder(project_id, sub.to_string_lossy().to_string()) {
            Ok(_) => panic!("binding a subfolder of a managed tree must be rejected"),
            Err(e) => assert_eq!(e.code, "binding_nested_tree", "a nested binding is rejected"),
        }

        project_unbind_folder(dir.to_string_lossy().to_string()).unwrap();
        assert!(!dir.join(".amenbo").is_file(), "unbind removes the .amenbo pointer");
        assert!(!amenbo_core::agents::dir_has_managed_block(&dir), "unbind strips the managed block");
        assert!(project_bound_folders(project_id).unwrap().is_empty(), "the folder is gone from the reverse lookup");
        assert!(
            snapshot().unwrap().projects.iter().any(|p| p.id == project_id),
            "unbind keeps the project (store) — it only detaches the folder"
        );

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When a bound folder loses its `.amenbo`, the list says so (`pointer_missing`). The registry
    /// still names this project, so the row stays, but an AI in that folder no longer resolves here.
    /// Round-trips all the way through a relink (`project_bind_folder`), which writes the pointer
    /// back and clears the flag.
    #[test]
    fn a_bound_folder_that_lost_its_pointer_says_so() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-nopointer-home");
        let dir = amenbo_scratch::scratch("app-nopointer-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "ポインタ喪失PJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        project_bind_folder(project_id, dir.to_string_lossy().to_string()).unwrap();
        let bound = project_bound_folders(project_id).unwrap();
        assert!(!bound[0].pointer_missing, "a freshly bound folder has its pointer");

        std::fs::remove_file(dir.join(".amenbo")).unwrap();
        let lost = project_bound_folders(project_id).unwrap();
        assert_eq!(lost.len(), 1, "the folder still shows up (the registry still points here)");
        assert!(lost[0].exists, "the folder itself is not stale — only the pointer is gone");
        assert!(lost[0].pointer_missing, "the missing pointer is reported instead of passing as AI-ready");
        assert!(lost[0].mismatch.is_none() && !lost[0].legacy, "with no pointer there is nothing to inspect");

        project_bind_folder(project_id, dir.to_string_lossy().to_string()).unwrap();
        let relinked = project_bound_folders(project_id).unwrap();
        assert!(dir.join(".amenbo").is_file(), "relink writes the pointer back");
        assert!(!relinked[0].pointer_missing, "the relinked folder is AI-ready again");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every row of the list inspects its own `.amenbo` (`mismatch` and `legacy`). The verdicts
    /// themselves (core's `slug_mismatch` and `is_legacy_pointer`) are covered by core's own tests,
    /// so what is pinned here is **whether the command assembles the row correctly**: a current
    /// pointer written by bind says nothing, a pointer carried over from another store reports the
    /// disagreement along with the recorded slug and the real one, and an old-format pointer comes
    /// back as `legacy`. In none of these cases does the listing stop — the id is authoritative.
    #[test]
    fn bound_folder_rows_inspect_their_pointer() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-pointerscan-home");
        let dir = amenbo_scratch::scratch("app-pointerscan-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, slug) = {
            let mut store = Store::open().unwrap();
            let id = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "検分PJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id;
            (id, store.project(id).unwrap().unwrap().slug)
        };
        assert!(slug.is_some(), "a project carries a slug — it is the material the pointer is checked against");
        project_bind_folder(project_id, dir.to_string_lossy().to_string()).unwrap();

        let row = project_bound_folders(project_id).unwrap().remove(0);
        assert!(row.mismatch.is_none(), "a pointer written by bind matches the store");
        assert!(!row.legacy, "a pointer written by bind is the current format");
        assert!(!row.pointer_missing, "the pointer is there");
        assert!(row.foreign.is_none(), "a pointer written by bind names the store that wrote it");

        amenbo_core::binding::DirBinding::new(Some(project_id), Some("wharfy".into())).write(&dir).unwrap();
        let row = project_bound_folders(project_id).unwrap().remove(0);
        let mismatch = row.mismatch.expect("a pointer from another store is reported");
        assert_eq!(mismatch.project_id, project_id);
        assert_eq!(mismatch.recorded, "wharfy", "the row carries the slug the pointer recorded");
        assert_eq!(mismatch.actual, slug, "the row carries the slug the id actually resolves to");
        assert!(!row.legacy, "a mismatched pointer is still the current format");
        assert!(row.exists, "the folder is listed as before — the mismatch does not hide it");

        // A pointer another channel's build wrote: the CLI refuses to run in that folder at all
        // (`pointer_other_store`), so the row has to say so rather than look healthy (`AMB-D-685`).
        amenbo_core::binding::DirBinding {
            v: amenbo_core::binding::POINTER_VERSION,
            store: Some("amenbo-dev".into()),
            project_id: Some(project_id),
            slug: slug.clone(),
        }
        .write(&dir)
        .unwrap();
        let row = project_bound_folders(project_id).unwrap().remove(0);
        let foreign = row.foreign.expect("a pointer naming another store is reported");
        assert_eq!(foreign.recorded, "amenbo-dev", "the row carries the store the pointer names");
        assert_eq!(
            foreign.running,
            amenbo_core::config::Paths::APP_NAME,
            "and the store of the build listing it — the sentence needs both names"
        );
        assert!(row.mismatch.is_none(), "the slug agrees; it is the store that does not");
        assert!(row.exists, "the folder is listed as before — being another store's does not hide it");

        std::fs::write(dir.join(".amenbo"), r#"{"v":1,"project_id":"01LEGACY","slug":"wharfy"}"#).unwrap();
        let row = project_bound_folders(project_id).unwrap().remove(0);
        assert!(row.legacy, "a pointer whose project_id cannot be read is reported as legacy");
        assert!(row.mismatch.is_none(), "with no readable id there is nothing to check the slug against");
        assert!(!row.pointer_missing, "the pointer is there — it is just old");
        assert!(row.foreign.is_none(), "a pointer that predates the store field is read, not refused");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The GUI can see the folder rows nobody claims and clean them up itself, over the same core
    /// path as the CLI's `doctor` / `doctor --fix`. Detection is covered by core's own tests, so what
    /// is pinned here is **the command's wiring**: only the debris is raised, forgetting it leaves a
    /// living project's folder in the index, and neither the folder's contents nor its `.amenbo` are
    /// touched.
    #[test]
    fn the_gui_sees_and_forgets_folder_bindings_no_project_claims() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-orphanbind-home");
        let dir = amenbo_scratch::scratch("app-orphanbind-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "残骸PJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        project_bind_folder(project_id, dir.to_string_lossy().to_string()).unwrap();
        assert!(orphan_bindings().unwrap().is_empty(), "a folder claimed by a live project is not an orphan");

        let orphan = amenbo_scratch::scratch("app-orphanbind-left");
        {
            let store = Store::open().unwrap();
            let mut reg = store.bindings();
            reg.record_project_ref(project_id + 1_000, orphan.to_string_lossy());
            store.save_bindings(&reg).unwrap();
        }

        assert_eq!(
            orphan_bindings().unwrap(),
            vec![orphan.to_string_lossy().to_string()],
            "only rows with no claimant are surfaced to the GUI"
        );
        assert_eq!(forget_orphan_bindings().unwrap(), 1, "the cleanup drops it from the index");
        assert!(orphan_bindings().unwrap().is_empty(), "no orphans remain after the cleanup");
        assert!(orphan.is_dir(), "only the index row was dropped (the folder is untouched)");
        let bound = project_bound_folders(project_id).unwrap();
        assert_eq!(bound.len(), 1, "a live project's folder stays in the index");
        assert!(dir.join(".amenbo").is_file(), "that folder's pointer is intact too");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&orphan);
    }

    /// Re-pointing a folder from the settings screen takes it off the folder list of the project it
    /// named before — the same claim the CLI's `bind` makes, over the same core path. Leave the old row
    /// standing and that project's screen goes on offering a folder that no longer leads to it.
    #[test]
    fn the_gui_re_pointing_a_folder_takes_it_off_the_former_projects_list() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-repoint-home");
        let dir = amenbo_scratch::scratch("app-repoint-dir");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let former = project("元PJ");
        let keeper = project("移り先PJ");

        project_bind_folder(former, dir.to_string_lossy().to_string()).unwrap();
        assert_eq!(project_bound_folders(former).unwrap().len(), 1, "premise: the folder is the former project's");

        project_bind_folder(keeper, dir.to_string_lossy().to_string()).unwrap();
        assert!(project_bound_folders(former).unwrap().is_empty(), "the former project stops listing it");
        let now = project_bound_folders(keeper).unwrap();
        assert_eq!(now.len(), 1, "and the keeper lists it");
        // The bind records the resolved path (`binding::canonical_dir` — symlinks, and the verbatim
        // spelling Windows answers in), which is what comes back here.
        let canon = amenbo_core::binding::canonical_dir(&dir).unwrap();
        assert_eq!(now[0].path, canon.to_string_lossy(), "that folder, and not another");
        assert!(!now[0].pointer_missing, "whose pointer is the one the bind just wrote");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The GUI's doctor screen sees **the same issues** as the CLI and repairs them through **the
    /// same cleanup entry points**. What is pinned here is the command's wiring: detection (core's
    /// `doctor::report`) carries the environment's issues through to the GUI, and the repair
    /// (`doctor_fix`) clears them.
    ///
    /// Walked through the work rather than the door ([`looked_over`], [`swept`]): what the doors add
    /// is the thread the work runs on, and this is about what the work answers.
    #[test]
    fn the_gui_doctor_face_shows_the_same_issues_and_repairs_them() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-doctor-home");
        let orphan = amenbo_scratch::scratch("app-doctor-left");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&orphan);
        std::fs::create_dir_all(&orphan).unwrap();
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "整合PJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        // A folder leads to that project, the way one does after `init`, and the question about starting
        // its AI on Amenbo is answered with a no. Both are issues of their own — a project no folder leads
        // to, and a folder whose AI does not start on Amenbo — so without them the "plain store" below
        // would start two warnings down.
        let home_dir = amenbo_scratch::scratch("app-doctor-dir");
        {
            let store = Store::open().unwrap();
            amenbo_core::binding::pointer_for(&store, project_id).write(&home_dir).unwrap();
            let mut reg = store.bindings();
            reg.record_project_ref(project_id, home_dir.to_string_lossy());
            store.save_bindings(&reg).unwrap();
            store
                .set_harness_consent(project_id, amenbo_core::harness::Consent::answered(false))
                .unwrap();
        }
        let clean = looked_over().unwrap();
        assert!(clean.ok && clean.issues.is_empty(), "a plain store has no issues");

        {
            let store = Store::open().unwrap();
            let mut reg = store.bindings();
            reg.record_project_ref(project_id + 1_000, orphan.to_string_lossy());
            store.save_bindings(&reg).unwrap();
        }

        let dirty = looked_over().unwrap();
        assert_eq!(dirty.issues.len(), 1, "an environment issue reaches the GUI surface");
        assert_eq!(dirty.issues[0].kind, "orphan_binding");
        assert_eq!(dirty.warnings, 1);
        assert_eq!(
            dirty.issues[0].params.get("dir").map(String::as_str),
            Some(orphan.to_string_lossy().as_ref()),
            "the GUI receives the details it needs (which folder) to compose a sentence in its own language",
        );

        let fixed = swept().unwrap();
        assert_eq!(fixed.forgotten_bindings, 1, "the GUI's repair drops it from the index");
        assert!(looked_over().unwrap().issues.is_empty(), "the re-check after repair is clean");
        assert!(orphan.is_dir(), "only the index row was dropped (the folder is untouched)");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&orphan);
        let _ = std::fs::remove_dir_all(&home_dir);
    }

    /// The "what next" affordances on the completion screen (reveal_folder / open_terminal) refuse a
    /// folder that does not exist, with an error that says so. The success path would really launch
    /// Finder or a terminal, so it is left untested; only the guard (the is_dir check) is checked.
    #[test]
    fn reveal_and_terminal_reject_missing_folder() {
        // One level below a scratch directory, so the name exists nowhere: `scratch` creates what it hands back.
        let missing = amenbo_scratch::scratch("app-missing").join("gone");
        let path = missing.to_string_lossy().to_string();
        assert!(reveal_folder(path.clone()).is_err(), "reveal_folder rejects a non-existent folder");
        assert!(open_terminal(path).is_err(), "open_terminal rejects a non-existent folder");
    }

    /// Round-trips the axis (dimension) assignment commands driven from the task detail view. The
    /// wiring — args, save, projection — is checked through per-task hydration and `task_dimensions`
    /// (the core ops themselves are already tested in core).
    #[test]
    fn axis_commands_round_trip() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-axis");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, dim_id, v1, v2) = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "AxisPJ".into(), view: View::List, notes: String::new(), color: None,                },
            ).unwrap();
            let d = store.dimension_add(
                p.id,
                amenbo_core::ops::dimension::NewDimension { name: "軸".into(), ..Default::default() },
            ).unwrap();
            let v1 = store.dimension_value_add(d.id, "V1", None, None).unwrap();
            let v2 = store.dimension_value_add(d.id, "V2", None, None).unwrap();
            (p.id, d.id, v1.id, v2.id)
        };
        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next();

        let id = task_add(Some(project_id), "軸テスト".into(), None, None, None, None, None, None).unwrap().tasks[0];
        assert_eq!(card(id).unwrap().project_id, Some(project_id));

        let ack = task_set_dimension_value(id, v1).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "dimension change invalidates the board lists");
        assert_eq!(
            task_dimensions(id).unwrap().into_iter().map(|a| a.value_id).collect::<Vec<_>>(),
            vec![v1],
            "assigned V1"
        );
        let _ = task_set_dimension_value(id, v2).unwrap();
        assert_eq!(
            task_dimensions(id).unwrap().into_iter().map(|a| (a.dimension_id, a.value_id)).collect::<Vec<_>>(),
            vec![(dim_id, v2)],
            "single-select axis replaced V1 with V2"
        );
        let _ = task_unset_dimension_value(id, v2).unwrap();
        assert!(task_dimensions(id).unwrap().is_empty(), "cleared the axis assignment");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A task can be added straight into an empty project by passing `project_id` to `task_add` —
    /// what the + in the "To do" column of the GUI's status board does. The task is placed there, so it
    /// shows up in a project-scoped `task_page`, which is the board's read path.
    #[test]
    fn task_add_into_empty_project_places_the_task() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-emptypj");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "空PJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            p.id
        };

        let ack = task_add(Some(project_id), "空PJタスク".into(), None, None, None, None, None, None).unwrap();
        assert!(ack.scopes.contains(&"tasks"), "task_add invalidates the board lists");
        let task_id = ack.tasks[0];

        let page = task_page(Some(project_id), Some(String::new()), None, None, None, None, None).unwrap();
        assert_eq!(page.total_matched, 1, "the task belongs to the project");
        assert!(page.tasks.iter().any(|t| t.id == task_id), "the new task shows on the project board");

        let card = tasks_by_ids(vec![task_id]).unwrap().into_iter().next().unwrap();
        assert_eq!(card.project_id, Some(project_id), "belongs to the project");
        assert_eq!(card.r#ref, "AMB-T-1", "the task is numbered");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The folder a task filed from the window is worked in (`AMB-D-1012`): a project's one folder is
    /// filled in unasked, a project with several refuses the create until one is named, and the one named
    /// is the one the task gets — as long as it is the project's own.
    #[test]
    fn task_add_fills_in_the_folder_only_when_there_is_one_to_fill_in() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-task-at");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (one, two, _) = {
            let mut store = Store::open().unwrap();
            let mut add = |name: &str| {
                store
                    .project_add(amenbo_core::ops::project::NewProject {
                        name: name.into(),
                        view: View::Board,
                        notes: String::new(),
                        color: None,
                    })
                    .unwrap()
                    .id
            };
            let ids = (add("一つ"), add("二つ"), add("よそ"));
            let mut reg = store.bindings();
            reg.record_project_ref(ids.0, "/work/one");
            reg.record_project_ref(ids.1, "/work/app");
            reg.record_project_ref(ids.1, "/work/mobile");
            reg.record_project_ref(ids.2, "/work/other");
            store.save_bindings(&reg).unwrap();
            ids
        };
        let at = |id: i64| Store::open().unwrap().task_detail(id).unwrap().at.map(|f| f.dir);

        let id = task_add(Some(one), "一つの方".into(), None, None, None, None, None, None).unwrap().tasks[0];
        assert_eq!(at(id).as_deref(), Some("/work/one"), "the one folder is filled in unasked");

        assert!(
            task_add(Some(two), "選ばずに".into(), None, None, None, None, None, None).is_err(),
            "with two folders, which one is not ours to pick"
        );
        let id = task_add(Some(two), "選んで".into(), None, None, None, Some("/work/mobile".into()), None, None).unwrap().tasks[0];
        assert_eq!(at(id).as_deref(), Some("/work/mobile"), "the folder named is the one the task gets");

        assert!(
            task_add(Some(two), "よその".into(), None, None, None, Some("/work/other".into()), None, None).is_err(),
            "another project's folder is no place of this task's"
        );
        assert!(
            task_add(None, "受信箱".into(), None, None, None, Some("/work/one".into()), None, None).is_err(),
            "a task in the inbox has no folder"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The role field of the task editor: the project's roles are listed automation by automation, a
    /// task filed with a role and an assignee carries both on its card, and the role can be changed
    /// and taken off again.
    #[test]
    fn a_task_takes_a_role_of_its_projects_automations() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-task-role");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, bare, first, second) = {
            let mut store = Store::open().unwrap();
            let mut add = |name: &str| {
                store
                    .project_add(amenbo_core::ops::project::NewProject {
                        name: name.into(),
                        view: View::Board,
                        notes: String::new(),
                        color: None,
                    })
                    .unwrap()
                    .id
            };
            let (project_id, bare) = (add("役割あり"), add("役割なし"));
            let automation = store
                .automation_add(
                    project_id,
                    amenbo_core::ops::automation::NewAutomation { name: "開発".into(), ..Default::default() },
                )
                .unwrap();
            let role = |store: &mut Store, name: &str| {
                store
                    .automation_role_add(
                        automation.id,
                        amenbo_core::ops::automation::NewRole { name: name.into(), ..Default::default() },
                    )
                    .unwrap()
                    .id
            };
            let first = role(&mut store, "実装係");
            let second = role(&mut store, "レビュー係");
            (project_id, bare, first, second)
        };

        let roles = project_roles(project_id).unwrap();
        let names: Vec<(&str, &str)> =
            roles.iter().map(|r| (r.name.as_str(), r.automation_name.as_str())).collect();
        assert_eq!(
            names,
            [("開発の係", "開発"), ("実装係", "開発"), ("レビュー係", "開発")],
            "in the order they are defined in, the one it was born with first"
        );
        assert!(project_roles(bare).unwrap().is_empty(), "a project with no automation has no role");

        let card = |id: i64| tasks_by_ids(vec![id]).unwrap().into_iter().next().expect("task");
        let id = task_add(Some(project_id), "役割つき".into(), None, None, None, None, Some("ai".into()), Some(first))
            .unwrap()
            .tasks[0];
        assert_eq!(card(id).role_id, Some(first), "the role is filed with the task");
        assert_eq!(card(id).assignee.map(|a| a.kind), Some("ai"), "and so is the assignee");

        task_set_role(id, Some(second)).unwrap();
        assert_eq!(card(id).role_id, Some(second));
        task_set_role(id, None).unwrap();
        assert_eq!(card(id).role_id, None, "no role is the task worked in a session");

        assert!(
            task_add(Some(bare), "よその役割".into(), None, None, None, None, None, Some(first)).is_err(),
            "a role of another project's automation is refused"
        );

        assert!(roles.iter().all(|r| !r.automation_archived), "none is archived yet");
        Store::open().unwrap().automation_update(roles[0].automation_id, None, None, Some(true), None, None).unwrap();
        let archived = project_roles(project_id).unwrap();
        assert_eq!(archived.len(), roles.len(), "an archived automation's roles are still read");
        assert!(archived.iter().all(|r| r.automation_archived), "and each is marked archived");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Checks the wiring by which `task_page` returns "the total number of matches, plus just that
    /// window", over a SQLite projection and a paged read: the filter grammar is shared with
    /// task list, per-task hydration carries the id, the number and the status, limit/offset take
    /// effect, and the filter narrows. The semantics of the indexed read itself (WHERE/ORDER
    /// BY/LIMIT) are covered by the tests on core's read layer.
    #[test]
    fn task_page_pages_and_filters() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-taskpage");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "PagePJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            let mut done_id = None;
            for i in 0..5 {
                let t = store.add_task(amenbo_core::ops::task::NewTask {
                    title: format!("T{i}"),
                    project_id: Some(p.id),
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
                if i == 4 {
                    done_id = Some(t.id);
                }
            }
            // A creation still open has no status to close (`AMB-D-846`), and paging is the subject here.
            store.finish_task_creation(done_id.unwrap(), ActorKind::Human).unwrap();
            store.set_task_completed(done_id.unwrap(), true, ActorKind::Human).unwrap();
            p.id
        };

        let p1 = task_page(None, Some(String::new()), Some("created".into()), Some(2), Some(0), None, None).unwrap();
        assert_eq!(p1.total_matched, 5, "total counts every match before paging");
        assert_eq!(p1.tasks.len(), 2, "page returns only the window");
        assert_eq!(p1.offset, 0);
        assert_eq!(p1.limit, Some(2));
        assert!(p1.tasks[0].r#ref.starts_with("AMB-T-"), "hydrated card carries its ref");

        let p2 = task_page(None, Some(String::new()), Some("created".into()), Some(2), Some(2), None, None).unwrap();
        let p3 = task_page(None, Some(String::new()), Some("created".into()), Some(2), Some(4), None, None).unwrap();
        assert_eq!(p2.tasks.len(), 2);
        assert_eq!(p3.tasks.len(), 1, "last page holds the remainder");
        let mut titles: Vec<String> = p1.tasks.iter().chain(&p2.tasks).chain(&p3.tasks).map(|t| t.title.clone()).collect();
        titles.sort();
        titles.dedup();
        assert_eq!(titles, vec!["T0", "T1", "T2", "T3", "T4"], "paging covers every task exactly once");

        let todo = task_page(None, Some("status:todo".into()), Some("created".into()), None, None, None, None).unwrap();
        assert_eq!(todo.total_matched, 4, "status:todo excludes the done task");
        assert_eq!(todo.tasks.len(), 4, "no limit returns all matches");
        assert!(todo.tasks.iter().all(|t| t.status == "todo"));

        let scoped = task_page(Some(project_id), Some(String::new()), None, None, None, None, None).unwrap();
        assert_eq!(scoped.total_matched, 5, "project scope matches the whole set");

        let narrowed = |filter: &str, ids: Option<Vec<i64>>, pin: Option<i64>| {
            let page =
                task_page(Some(project_id), Some(filter.into()), Some("created".into()), Some(2), Some(0), ids, pin)
                    .unwrap();
            (page.tasks.iter().map(|t| t.id).collect::<Vec<i64>>(), page.total_matched)
        };
        let done = scoped.tasks.iter().find(|t| t.status == "done").unwrap().id;
        let open = todo.tasks[0].id;
        assert_eq!(narrowed("", Some(vec![open]), None), (vec![open], 1), "ids narrow the page and the total");
        assert_eq!(narrowed("", Some(Vec::new()), None), (Vec::new(), 0), "no ids found matches nothing");
        assert_eq!(narrowed("", None, None).1, 5, "no ids given narrows nothing");
        assert_eq!(narrowed("", Some(vec![open]), Some(done)), (vec![done, open], 2), "the pin is added, and first");
        assert_eq!(
            narrowed("status:todo", Some(vec![open]), Some(done)),
            (vec![open], 1),
            "the filter holds the pin too"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The `list` sort lays the page out in groups and gives the dependencies with it, counts every match, and
    /// gives no dependency once something narrows it. The order itself is covered by the tests on core's read layer.
    #[test]
    fn task_page_in_list_order_comes_with_its_dependencies() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-tasklist");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, ids) = {
            let mut store = Store::open().unwrap();
            let p = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "ListPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let ids: Vec<i64> = (0..4)
                .map(|i| {
                    let id = store
                        .add_task(amenbo_core::ops::task::NewTask {
                            title: format!("T{i}"),
                            project_id: Some(p.id),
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
                        .unwrap()
                        .id;
                    store.finish_task_creation(id, ActorKind::Human).unwrap();
                    id
                })
                .collect();
            store.depend_task(ids[3], ids[0], Some(ActorKind::Human)).unwrap();
            store.set_task_completed(ids[2], true, ActorKind::Human).unwrap();
            (p.id, ids)
        };

        let list = |filter: &str, offset: usize, found: Option<Vec<i64>>, pin: Option<i64>| {
            task_page(Some(project_id), Some(filter.into()), Some("list".into()), Some(50), Some(offset), found, pin)
                .unwrap()
        };
        let shown = |page: &TaskPageDto| page.tasks.iter().map(|t| t.id).collect::<Vec<i64>>();

        let page = list("", 0, None, None);
        assert_eq!(shown(&page), vec![ids[1], ids[0], ids[3], ids[2]], "newest ready first, then what waits on it");
        assert_eq!((page.total_matched, page.offset, page.limit), (4, 0, Some(50)));
        let ends: Vec<(i64, i64)> = page.dependencies.iter().map(|d| (d.task_id, d.blocked_by_id)).collect();
        assert_eq!(ends, vec![(ids[3], ids[0])]);

        let past = list("", 50, None, None);
        assert_eq!((shown(&past), past.total_matched), (Vec::new(), 4), "the total does not depend on the page");

        for (narrowed, total) in [
            (list("done:false", 0, None, None), 3),
            (list("", 0, Some(vec![ids[0], ids[3]]), None), 2),
            (list("", 0, Some(vec![ids[0]]), Some(ids[3])), 2),
        ] {
            assert_eq!((narrowed.tasks.len(), narrowed.total_matched), (total, total));
            assert!(narrowed.dependencies.is_empty(), "a narrowed page may hold one end alone");
        }

        assert!(
            task_page(None, None, Some("list".into()), None, None, None, None).is_err(),
            "the order is one project's"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `board_page` gives each open column its first cards, its own total and the dependencies that join
    /// them, takes the narrowing, and leaves the closed out. The order is covered by the tests on core's
    /// read layer.
    #[test]
    fn board_page_gives_each_open_column_its_head_and_its_total() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-boardpage");
        std::env::set_var("AMENBO_HOME", &tmp);

        // Two past a full todo column, beside one task in each other column and a closed one.
        let (project_id, moving, stopped, closed, todo) = {
            let mut store = Store::open().unwrap();
            let p = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "BoardPJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let ids: Vec<i64> = (0..55)
                .map(|i| {
                    let id = store
                        .add_task(amenbo_core::ops::task::NewTask {
                            title: format!("T{i}"),
                            project_id: Some(p.id),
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
                        .unwrap()
                        .id;
                    store.finish_task_creation(id, ActorKind::Human).unwrap();
                    id
                })
                .collect();
            let (moving, stopped, closed, todo) = (ids[0], ids[1], ids[2], ids[3..].to_vec());
            store.set_task_status(moving, TaskStatus::InProgress, ActorKind::Human).unwrap();
            store.set_task_status(stopped, TaskStatus::Blocked, ActorKind::Human).unwrap();
            store.set_task_completed(closed, true, ActorKind::Human).unwrap();
            // The second waits on the first and on a task of another column; the last waits on the 50th.
            store.depend_task(todo[1], todo[0], Some(ActorKind::Human)).unwrap();
            store.depend_task(todo[1], moving, Some(ActorKind::Human)).unwrap();
            store.depend_task(todo[51], todo[49], Some(ActorKind::Human)).unwrap();
            (p.id, moving, stopped, closed, todo)
        };

        let shown = |c: &BoardColumnDto| c.tasks.iter().map(|t| t.id).collect::<Vec<i64>>();
        let ends = |c: &BoardColumnDto| {
            c.dependencies.iter().map(|d| (d.task_id, d.blocked_by_id)).collect::<Vec<(i64, i64)>>()
        };

        let board = board_page(project_id, None, None, None).unwrap();
        assert_eq!(shown(&board.todo), todo[..50].to_vec(), "a full column and no more");
        assert_eq!(board.todo.total, 52, "the total counts the ones not given too");
        assert_eq!(
            ends(&board.todo),
            vec![(todo[1], todo[0]), (todo[51], todo[49])],
            "one inside the column, one going on past its head, and none to another column"
        );
        let waits_on: Vec<(i64, &str)> =
            board.todo.tasks[1].blocked_by.iter().map(|b| (b.id, b.status.as_str())).collect();
        assert_eq!(waits_on, vec![(todo[0], "todo"), (moving, "in_progress")], "the card names them all");
        assert_eq!((shown(&board.in_progress), board.in_progress.total), (vec![moving], 1));
        assert_eq!((shown(&board.blocked), board.blocked.total), (vec![stopped], 1));

        let found = vec![todo[0], todo[1], stopped, closed];
        let searched = board_page(project_id, None, Some(found), Some(todo[51])).unwrap();
        assert_eq!(shown(&searched.todo), vec![todo[51], todo[0], todo[1]], "the pin is added, and first");
        assert_eq!(searched.todo.total, 3);
        assert!(searched.todo.dependencies.is_empty(), "a narrowed column may hold one end alone");
        assert_eq!((shown(&searched.in_progress), searched.in_progress.total), (Vec::new(), 0));
        assert_eq!(shown(&searched.blocked), vec![stopped]);

        let filtered = board_page(project_id, Some("status:in_progress".into()), None, None).unwrap();
        assert_eq!((shown(&filtered.todo), filtered.todo.total), (Vec::new(), 0));
        assert_eq!(shown(&filtered.in_progress), vec![moving]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_due_span` answers for every match, whatever page is up, and takes the project, the filter
    /// and the ids of a search. How the two due columns make one span is covered by the tests on core's
    /// read layer.
    #[test]
    fn task_due_span_covers_every_match_and_takes_the_narrowing() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-duespan");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (project_id, ids) = {
            let mut store = Store::open().unwrap();
            let p = store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "SpanPJ".into(),
                    view: View::Timeline,
                    notes: String::new(),
                    color: None,
                })
                .unwrap();
            let ids: Vec<i64> = [Some("2026-07-10"), None, Some("2026-07-01"), Some("2026-08-20")]
                .into_iter()
                .map(|due| {
                    store
                        .add_task(amenbo_core::ops::task::NewTask {
                            title: "T".into(),
                            project_id: Some(p.id),
                            due: day_arg(due).unwrap().map(amenbo_core::model::Schedule::Day),
                            start: None,
                            priority: None,
                            notes: String::new(),
                            created_by_kind: Some(ActorKind::Human),
                            at_binding_id: None,
                            role_id: None,
                            made_in_run_step_id: None,
                            made_in: None,
                        })
                        .unwrap()
                        .id
                })
                .collect();
            store.finish_task_creation(ids[3], ActorKind::Human).unwrap();
            store.set_task_completed(ids[3], true, ActorKind::Human).unwrap();
            (p.id, ids)
        };

        let span = |project: i64, filter: &str, ids: Option<Vec<i64>>| {
            task_due_span(Some(project), Some(filter.into()), ids).unwrap().map(|s| (s.first, s.last))
        };
        let days = |first: &str, last: &str| Some((first.to_string(), last.to_string()));
        assert_eq!(span(project_id, "", None), days("2026-07-01", "2026-08-20"));
        assert_eq!(span(project_id, "status:todo", None), days("2026-07-01", "2026-07-10"), "the filter narrows it");
        assert_eq!(span(project_id, "", Some(vec![ids[0], ids[1]])), days("2026-07-10", "2026-07-10"), "so do the ids");
        assert_eq!(span(project_id, "", Some(vec![ids[1]])), None, "no deadline spans nothing");
        assert_eq!(span(project_id, "", Some(Vec::new())), None, "nothing found spans nothing");
        assert_eq!(span(project_id + 1, "", None), None, "another project's deadlines are not this one's");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_due_days` hands over the same few cards of a day however many are due on it, counts them
    /// all, and takes the filter, the ids of a search and the pin. Which day a deadline falls on is
    /// covered by the tests on core's read layer.
    #[test]
    fn task_due_days_caps_the_cards_of_a_day_and_counts_them_all() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-duedays");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "DaysPJ".into(),
                    view: View::Calendar,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let add = |due: &str, count: usize| -> Vec<i64> {
            let mut store = Store::open().unwrap();
            (0..count)
                .map(|_| {
                    store
                        .add_task(amenbo_core::ops::task::NewTask {
                            title: "T".into(),
                            project_id: Some(project_id),
                            due: day_arg(Some(due)).unwrap().map(amenbo_core::model::Schedule::Day),
                            start: None,
                            priority: None,
                            notes: String::new(),
                            created_by_kind: Some(ActorKind::Human),
                            at_binding_id: None,
                            role_id: None,
                            made_in_run_step_id: None,
                            made_in: None,
                        })
                        .unwrap()
                        .id
                })
                .collect()
        };
        let read = |filter: &str, ids: Option<Vec<i64>>, pin: Option<i64>| {
            task_due_days(Some(project_id), Some(filter.into()), "2026-06-28".into(), "2026-08-01".into(), ids, pin)
                .unwrap()
                .into_iter()
                .map(|d| (d.day, d.total, d.first.iter().map(|t| t.id).collect::<Vec<i64>>()))
                .collect::<Vec<_>>()
        };
        let on = |day: &str, total: usize, first: &[i64]| (day.to_string(), total, first.to_vec());

        add("2026-06-27", 1);
        add("2026-08-02", 1);
        let last = add("2026-08-01", 1);
        let busy = add("2026-07-10", 4);
        let few = read("", None, None);
        assert_eq!(few.len(), 2, "only the days asked for that hold a task");
        assert_eq!((few[0].0.as_str(), few[0].1, few[0].2.len()), ("2026-07-10", 4, 3));
        assert_eq!(few[1], on("2026-08-01", 1, &last));

        add("2026-07-10", 30);
        let many = read("", None, None);
        assert_eq!((many[0].1, many[0].2.len()), (34, 3), "the total grows, the cards do not");

        {
            let mut store = Store::open().unwrap();
            store.finish_task_creation(busy[0], ActorKind::Human).unwrap();
            store.set_task_completed(busy[0], true, ActorKind::Human).unwrap();
        }
        assert_eq!(read("status:done", None, None), vec![on("2026-07-10", 1, &busy[..1])], "the filter narrows it");
        assert_eq!(read("", Some(vec![busy[1]]), None), vec![on("2026-07-10", 1, &busy[1..2])], "so do the ids");
        assert_eq!(read("", Some(Vec::new()), None), vec![], "nothing found is due on no day");
        assert_eq!(
            read("", Some(vec![busy[1]]), Some(busy[3])),
            vec![on("2026-07-10", 2, &[busy[3], busy[1]])],
            "the pin is added, and first"
        );

        assert!(
            task_due_days(Some(project_id), None, "2026-06-28".into(), "2026-08-09".into(), None, None).is_err(),
            "more days than a month's grid draws are refused"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `tasks_by_ids` hydrates the given ids in input order and drops silently any that do not
    /// exist. It is what the detail pane's fetch of its task and of the tasks it waits on rests on.
    #[test]
    fn tasks_by_ids_hydrates_in_input_order_and_drops_missing() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-byids");
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut ids = Vec::new();
        {
            let mut store = Store::open().unwrap();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "ByIdsPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            for i in 0..3 {
                let t = store.add_task(amenbo_core::ops::task::NewTask {
                    title: format!("B{i}"),
                    project_id: Some(p.id),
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
                ids.push(t.id);
            }
        }

        let req = vec![ids[2], 999_999, ids[0]];
        let cards = tasks_by_ids(req).unwrap();
        assert_eq!(cards.len(), 2, "missing id is dropped");
        assert_eq!(cards[0].id, ids[2], "preserves input order");
        assert_eq!(cards[1].id, ids[0]);
        assert_eq!(cards[0].title, "B2");
        assert!(cards[0].r#ref.starts_with("AMB-T-"), "hydrated card carries its ref");

        assert!(tasks_by_ids(Vec::new()).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `task_activity` queries the persistent read-model directly
    /// (`store_engine::read::task_activity`) and returns comments and system events newest first.
    /// Checks the comment bodies, the wording of the system events, and that other tasks' rows are
    /// left out.
    #[test]
    fn task_activity_reads_newest_first_from_read_model() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-activity");
        std::env::set_var("AMENBO_HOME", &tmp);

        let (task_id, other_id) = {
            let mut store = Store::open().unwrap();
            let add_task = |store: &mut Store, title: &str| {
                store.add_task(amenbo_core::ops::task::NewTask {
                    title: title.into(),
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
                .unwrap()
                .id
            };
            let task_id = add_task(&mut store, "Subject");
            let other_id = add_task(&mut store, "Other");

            store
                .add_system_event(
                    ActorKind::Human,
                    task_id,
                    amenbo_core::activity_log::event::task_status_changed("todo", "in_progress"),
                )
                .unwrap();
            store.add_task_comment(task_id, ActorKind::Human, "進めます").unwrap();
            store.add_task_comment(other_id, ActorKind::Human, "別件").unwrap();
            (task_id, other_id)
        };

        let items = task_activity(task_id, None).unwrap();
        assert_eq!(items.len(), 3, "only this task's stories (created, the event, the comment), not the other task's");
        assert!(
            items.iter().all(|it| it.target.id == task_id),
            "every row targets the queried task"
        );
        assert!(items.iter().all(|it| it.target.title == "Subject"), "title resolved by join");

        let oracle_ids: Vec<i64> = {
            let store = Store::open().unwrap();
            store
                .activity(query::ActivityParams { task_id: Some(task_id), ..Default::default() })
                .unwrap()
                .items
                .into_iter()
                .map(|it| it.id)
                .collect()
        };
        assert_eq!(
            items.iter().map(|it| it.id).collect::<Vec<_>>(),
            oracle_ids,
            "the direct-SQL ordering matches core's own activity reader"
        );

        let comment = items.iter().find(|it| it.kind == "comment").expect("comment present");
        assert_eq!(comment.text.as_deref(), Some("進めます"));
        assert!(comment.event.is_none(), "comments carry no rendered event");
        let system = items.iter().find(|it| it.kind == "system").expect("system event present");
        assert!(system.event.is_some(), "system stories carry a rendered event");

        let one = task_activity(task_id, Some(1)).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, oracle_ids[0], "limit keeps the newest, matching the oracle");

        assert!(task_activity(999_999, None).unwrap().is_empty());
        let _ = other_id;

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Read state: mark_task_seen / mark_mailbox_seen persist across calls — that is, across rereading
    /// the file.
    #[test]
    fn read_receipts_round_trip() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-rr");
        std::env::set_var("AMENBO_HOME", &tmp);

        let read_receipts = || open_store_read().unwrap().read_receipts().unwrap();
        let rr = read_receipts();
        assert!(rr.tasks.is_empty() && rr.mailbox_last_seen.is_none(), "empty to start");

        let after = mark_task_seen(12345).unwrap();
        assert!(after.tasks.contains_key(&12345), "mark_task is reflected");
        let reloaded = read_receipts();
        assert!(reloaded.tasks.contains_key(&12345), "it persists across a separate call");

        let mb = mark_mailbox_seen().unwrap();
        assert!(mb.mailbox_last_seen.is_some(), "mark_mailbox is reflected");
        assert!(read_receipts().mailbox_last_seen.is_some(), "it persists across a separate call");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The inbox through its commands: an AI's comment on a task assigned to me puts it there, unread and to
    /// be announced. Looking at it clears the mark and nothing else; archiving moves it to the archive, and
    /// handing it to the AI takes it out.
    #[test]
    fn the_inbox_commands_follow_one_task_through() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-inbox");
        std::env::set_var("AMENBO_HOME", &tmp);

        let id = task_add(None, "受信箱".into(), None, None, None, None, None, None).unwrap().tasks[0];
        task_assign(id, Some("human".into())).unwrap();
        let read = || {
            let page = inbox_page(50, 0).unwrap();
            assert_eq!(page.total, page.items.len());
            page.items
        };
        let standing = || {
            let s = inbox_standing().unwrap();
            (s.total, s.arrivals)
        };
        assert!(read().is_empty(), "my own task with no comment is not in it");
        assert_eq!(standing(), (0, vec![]));

        Store::open().unwrap().add_task_comment(id, ActorKind::Ai, "AIからの確認").unwrap();
        let items = read();
        assert_eq!((items[0].task.id, items[0].unread), (id, true));
        assert!(items[0].triggered_at.is_some());
        assert_eq!(standing(), (1, vec![id]));

        mailbox_notified_add(vec![id]).unwrap();
        assert_eq!(standing(), (1, vec![]), "announced once");

        mark_task_seen(id).unwrap();
        comment_add(id, "了解".into()).unwrap();
        assert!(!read()[0].unread, "seen, it stays and is read; my own remark changes neither");

        inbox_archive(id).unwrap();
        assert!(read().is_empty());
        let archived = inbox_archived_page(50, 0).unwrap();
        assert_eq!((archived.total_matched, archived.tasks[0].id), (1, id));
        inbox_unarchive(id).unwrap();
        assert_eq!(read().len(), 1);
        assert_eq!(inbox_archived_page(50, 0).unwrap().total_matched, 0);

        task_assign(id, Some("ai".into())).unwrap();
        assert!(read().is_empty(), "a task the AI is carrying is out, whatever it has said on it");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The lightweight read-only open (`Store::open_read_at`) reads the same thing as a full open
    /// (`Store::open_at`). Checks that (1) startup health (doctor) agrees on the read and the write
    /// path, and (2) a read open never writes a single byte to the source-of-truth file.
    #[test]
    fn read_open_matches_full_open() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-readopen");
        std::env::set_var("AMENBO_HOME", &tmp);

        let _seeded = {
            let mut store = Store::open().unwrap();
            let me = ActorKind::Human.as_str().to_string();
            let p = store.project_add(
                amenbo_core::ops::project::NewProject {
                    name: "読みPJ".into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                },
            )
            .unwrap();
            let mk = |store: &mut Store, title: &str| {
                let id = store
                    .add_task(amenbo_core::ops::task::NewTask {
                        title: title.into(),
                        project_id: Some(p.id),
                        due: None,
                        start: None,
                        priority: Some(amenbo_core::model::Priority::High),
                        notes: "本文".into(),
                        created_by_kind: Some(ActorKind::Human),
                        at_binding_id: None,
                        role_id: None,
                        made_in_run_step_id: None,
                        made_in: None,
                    })
                    .unwrap()
                    .id;
                store.finish_task_creation(id, ActorKind::Human).unwrap();
                id
            };
            let a = mk(&mut store, "親");
            let b = mk(&mut store, "ブロッカー");
            store.set_task_assignee(a, Some(ActorKind::Ai), ActorKind::Human).unwrap();
            store.set_task_status(a, TaskStatus::InProgress, ActorKind::Human).unwrap();
            store.depend_task(a, b, Some(ActorKind::Human)).unwrap();
            store.add_task_comment(a, ActorKind::Human, "確認").unwrap();
            let d = store
                .add_decision(amenbo_core::ops::decision::NewDecision {
                    proposed_by: None,
                    title: "方針X".into(),
                    body: "理由".into(),
                    project_id: p.id,
                    made_in: None,
                })
                .unwrap();
            store.link_decision(d.id, a).unwrap();
            store.finish_writing_decision(d.id, Some(me.clone()), ActorKind::Human).unwrap();
            let d2 = store
                .add_decision(amenbo_core::ops::decision::NewDecision {
                    proposed_by: None,
                    title: "方針Y".into(),
                    body: "改訂".into(),
                    project_id: p.id,
                    made_in: None,
                })
                .unwrap();
            store.finish_writing_decision(d2.id, Some(me.clone()), ActorKind::Human).unwrap();
            store.supersede_decision(d2.id, d.id).unwrap();
            let d3 = store
                .add_decision(amenbo_core::ops::decision::NewDecision {
                    proposed_by: None,
                    title: "方針Y改".into(),
                    body: "一部改訂".into(),
                    project_id: p.id,
                    made_in: None,
                })
                .unwrap();
            store.amend_decision(d3.id, d2.id).unwrap();
            (vec![a, b], vec![d.id, d2.id, d3.id])
        };

        let paths = amenbo_core::config::Paths::resolve().unwrap();
        drop(Store::open_at(paths.clone()).unwrap());

        let store_file = paths.store_file.clone();
        let mtime_before = std::fs::metadata(&store_file).and_then(|m| m.modified()).unwrap();

        let full = Store::open_at(paths.clone()).unwrap();
        let read = Store::open_read_at(paths.clone()).unwrap();

        let mtime_after = std::fs::metadata(&store_file).and_then(|m| m.modified()).unwrap();
        assert_eq!(mtime_before, mtime_after, "read/full open must not rewrite the truth-source file");

        let full_health = serde_json::to_value(full.compute_startup_health().unwrap()).unwrap();
        let read_health = serde_json::to_value(read.compute_startup_health().unwrap()).unwrap();
        assert_eq!(full_health, read_health, "startup health diverged between full (doctor) and read (doctor) open");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The GUI can read the feed forward by cursor: **only the changes after the store was read**
    /// come back, and what has been read never comes back again. Let that slip and either
    /// invalidations go missing and the screen freezes on stale data, or everything comes back every
    /// time and it degrades into refetching the world. Also pins that the rows a delete takes with it
    /// are caught: deleting a task deletes its comment rows too, and the feed learns of those from
    /// `update_hook` rather than from anything the ops layer says.
    #[test]
    fn changes_since_advances_with_the_cursor() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("feed");
        std::env::set_var("AMENBO_HOME", &tmp);

        let project_id = {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: "テストPJ".into(),
                    view: View::List,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };

        let start = change_cursor().unwrap();
        let empty = changes_since(start, None).unwrap();
        assert!(empty.rows.is_empty() && !empty.expired, "empty when unchanged (not expired)");
        assert_eq!(empty.cursor, start, "when empty, the cursor stays as passed");

        let task = task_add(Some(project_id), "実装".into(), None, None, None, None, None, None).unwrap().tasks[0];
        let after_add = changes_since(start, None).unwrap();
        assert!(
            after_add.rows.iter().any(|r| r.dataset == "task" && r.row_id == task && r.op == "insert"),
            "the added task's row is included: {:?}",
            after_add.rows
        );
        assert!(!after_add.more && !after_add.expired);
        assert!(after_add.cursor > start, "the cursor advances");

        let drained = changes_since(after_add.cursor, None).unwrap();
        assert!(drained.rows.is_empty(), "no new changes after the cursor: {:?}", drained.rows);

        comment_add(task, "ひとこと".into()).unwrap();
        let before_delete = changes_since(drained.cursor, None).unwrap().cursor;
        task_delete(task).unwrap();
        let after_delete = changes_since(before_delete, None).unwrap();
        assert!(
            after_delete.rows.iter().any(|r| r.dataset == "task" && r.op == "delete"),
            "the task deletion is included: {:?}",
            after_delete.rows
        );
        assert!(
            after_delete.rows.iter().any(|r| r.dataset == "task_comment" && r.op == "delete"),
            "comment rows deleted along with it are included too (a deletion only update_hook sees): {:?}",
            after_delete.rows
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Make `dir` a git repository, so `hooks::probe` has a hook directory to answer with.
    fn git_init(dir: &std::path::Path) {
        let out = std::process::Command::new("git").arg("init").arg("-q").current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git init failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// Which folders the walk even looks at. Core decides what to do per folder, but the GUI has no cwd,
    /// so it is here that a folder gets skipped: one that is not a git repository has no hooks to have,
    /// and one whose `.amenbo` is gone names no project whose opt-out could be read. Neither raises the
    /// question, and the folder that does raises it **once for the device**, not once for itself.
    #[test]
    fn hook_offer_is_raised_only_by_a_bound_git_folder_and_only_once() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-hookoffers-home");
        let base = amenbo_scratch::scratch("app-hookoffers-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        // Canonicalized, because binding records the folder that way and the walk reads it back.
        let dir_of = |leaf: &str| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            amenbo_core::binding::canonical_dir(&d).unwrap()
        };

        let plain = new_project("素のPJ");
        let lost = new_project("ポインタを失うPJ");

        // Not a git repository: bound and pointing at a project, but there are no hooks to have.
        let plain_dir = dir_of("plain");
        project_bind_folder(plain, plain_dir.to_string_lossy().to_string()).unwrap();

        // A git repository the registry still names, whose pointer has been removed by hand.
        let lost_dir = dir_of("lost");
        git_init(&lost_dir);
        project_bind_folder(lost, lost_dir.to_string_lossy().to_string()).unwrap();
        std::fs::remove_file(lost_dir.join(".amenbo")).unwrap();

        assert!(hook_offer().unwrap().is_none(), "a non-git folder and a folder with no pointer raise no question");

        // A git repository with no hooks and nothing answered: the one live question.
        let asked = new_project("問われるPJ");
        let asked_dir = dir_of("asked");
        git_init(&asked_dir);
        project_bind_folder(asked, asked_dir.to_string_lossy().to_string()).unwrap();

        let offer = hook_offer().unwrap().expect("an unwired git repository raises the question");
        assert_eq!(offer.cmd, amenbo_core::config::Paths::command_name(), "the wording gets the command name this build's channel installs");

        // A second unwired repository does not make a second question: the answer is the device's, so the
        // number of folders is not the number of clicks. That is the whole of the one-question design.
        let second = new_project("2つめのPJ");
        let second_dir = dir_of("second");
        git_init(&second_dir);
        project_bind_folder(second, second_dir.to_string_lossy().to_string()).unwrap();
        assert!(hook_offer().unwrap().is_some(), "still exactly one question, whatever the folder count");

        // Answering it once settles it for both, and wires both without a second question.
        hook_answer(true).unwrap();
        assert!(hook_offer().unwrap().is_none(), "answered once, never asked again");
        for dir in [&asked_dir, &second_dir] {
            assert!(
                amenbo_core::hooks::probe(dir).unwrap().all_managed(),
                "one yes reached {dir:?}, which was never asked about on its own",
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The nudge port over a live store, in the state a shipping build is in today: core declares no
    /// nudge, so nothing is due whatever stages this surface reports open, and the two writes behind it
    /// (the launch tally, and recording one as put) go through rather than erroring on a store the GUI
    /// opened this way. It is the passthrough that is under test — which nudge is due, and when, is
    /// pinned in core (`amenbo_core::nudge`).
    #[test]
    fn the_nudge_port_answers_over_a_store_with_none_declared() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-nudgeport-home");
        let _ = std::fs::remove_dir_all(&tmp);
        std::env::set_var("AMENBO_HOME", &tmp);
        Store::open().unwrap(); // The store this launch is tallied against.

        record_launch().unwrap();
        assert!(pending_nudges(Vec::new()).unwrap().is_empty(), "nothing is declared, so nothing is due");
        assert!(
            pending_nudges(vec!["some_stage_this_surface_is_in".into()]).unwrap().is_empty(),
            "a stage the caller is in raises no nudge on its own",
        );

        // Recording one is the caller's report that it drew it, and the log takes the same id twice
        // (a repeating nudge writes it on each showing).
        mark_nudge_put("test.put".into()).unwrap();
        mark_nudge_put("test.put".into()).unwrap();

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// What the walk carries out without asking, once the device has answered: a folder bound **after**
    /// the answer is wired at the next startup, and one that was opted out is left exactly as its
    /// `hooks uninstall` left it. The second is what makes the escape hatch an escape hatch — without it a
    /// yes on record would undo the uninstall on the next launch.
    #[test]
    fn a_yes_reaches_folders_bound_later_but_never_an_opted_out_one() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-hooksettle-home");
        let base = amenbo_scratch::scratch("app-hooksettle-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);
        std::fs::create_dir_all(&base).unwrap();

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let git_dir = |leaf: &str| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            let d = amenbo_core::binding::canonical_dir(&d).unwrap();
            git_init(&d);
            d
        };

        // The device says yes, with nothing bound yet: an answer given before the folders exist.
        {
            let mut store = Store::open().unwrap();
            store.config.hook_consent = Some(amenbo_core::hooks::HookConsent::Yes);
            store.save_config().unwrap();
        }

        let later = new_project("あとで bind する PJ");
        let later_dir = git_dir("later");
        project_bind_folder(later, later_dir.to_string_lossy().to_string()).unwrap();

        let refused = new_project("ここだけ要らない PJ");
        let refused_dir = git_dir("refused");
        project_bind_folder(refused, refused_dir.to_string_lossy().to_string()).unwrap();
        Store::open().unwrap().set_hook_optout(refused, true).unwrap();

        assert!(hook_offer().unwrap().is_none(), "the device has answered, so there is nothing to ask");
        assert!(
            amenbo_core::hooks::probe(&later_dir).unwrap().all_managed(),
            "a folder bound after the yes is wired by it, with no second question",
        );
        assert!(
            !amenbo_core::hooks::probe(&refused_dir).unwrap().any_managed(),
            "`hooks uninstall` said not this one, and a device-wide yes does not overrule it",
        );

        // The slot an upgrade added, in a repository an older build wired: filled under the same answer.
        let hooks = amenbo_core::hooks::hooks_dir(&later_dir).unwrap();
        std::fs::remove_file(hooks.join("commit-msg")).unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\n# amenbo:hook (managed v1)\nexit 0\n").unwrap();
        assert!(hook_offer().unwrap().is_none(), "completing a consented install is not a question");
        let states = amenbo_core::hooks::probe(&later_dir).unwrap();
        assert!(states.all_managed(), "the missing slot was wired under the answer already given: {states:?}");

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A folder with Claude Code's settings directory in it, so the probe traces the provider. `wired`
    /// writes the two tokens `harness::probe` reads for — this build's `<cmd> agent` call and the
    /// provider's session-start event — rather than the real configuration, which is core's to compose.
    fn claude_folder(dir: &std::path::Path, wired: bool) {
        let cmd = amenbo_core::config::Paths::command_name();
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        let text = if wired {
            format!("{{ \"SessionStart\": \"{cmd} agent\" }}")
        } else {
            "{ }".to_string()
        };
        std::fs::write(dir.join(".claude/settings.json"), text).unwrap();
    }

    /// What the GUI writes on the session-start record (`AMB-D-440`, `AMB-D-460`). The question itself is
    /// the CLI's; what reaches here from the standing row is the refusal that ends the row.
    ///
    /// Two things are this door's own, and neither is core's `reconcile` (tested there, row by row): the
    /// answer belongs to a **project** and so is written against one, and whether it is the first answer
    /// or the one re-ask is read off the record rather than passed in — which is what keeps the re-ask
    /// to one.
    #[test]
    fn an_answer_is_written_against_its_project_and_the_re_ask_is_spent_once() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-agenthook-home");
        let _ = std::fs::remove_dir_all(&tmp);
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "答えを持つPJ".into(),
                view: View::Board,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        drop(store);

        agent_hook_answer(project, true).unwrap();
        let first = Store::open()
            .unwrap()
            .harness_consent(project)
            .unwrap()
            .expect("the answer is recorded against the project it was given about");
        assert!(first.allowed, "a yes, as the CLI's question would have taken it");
        assert!(!first.asked_again, "the first asking, with the one re-ask still unspent");

        // The row's refusal, landing on a standing yes: the reader changed their mind, which is the whole
        // reason the no is on the row rather than behind a question asked once.
        agent_hook_answer(project, false).unwrap();
        let again = Store::open().unwrap().harness_consent(project).unwrap().unwrap();
        assert!(!again.allowed, "the later answer is the one on the record");
        assert!(again.asked_again, "and it spends the re-ask, so nothing is put a third time");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// What the standing row is left with, folder by folder.
    ///
    /// A folder somebody wired by hand has nothing left, so it draws nothing. The report that does follow
    /// names **only what the folder points at**, with the request attached: a warning about a tool there
    /// is no sign of is one a person cannot act on, and a copy button with nothing behind it would leave
    /// a setup that reads as finished and is not.
    #[test]
    fn a_wired_folder_has_nothing_left_and_the_report_carries_the_text_that_asks_for_the_wiring() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-agenthooknotice-home");
        let base = amenbo_scratch::scratch("app-agenthooknotice-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let bound = |project: i64, leaf: &str, wired: bool| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            let d = amenbo_core::binding::canonical_dir(&d).unwrap();
            claude_folder(&d, wired);
            project_bind_folder(project, d.to_string_lossy().to_string()).unwrap();
            d
        };

        let wired = new_project("自分で配線したPJ");
        let wired_dir = bound(wired, "wired", true);
        // Traced by no provider at all: nothing here a person could be pointed at.
        let bare = new_project("痕跡の無いPJ");
        let bare_dir = base.join("bare");
        std::fs::create_dir_all(&bare_dir).unwrap();
        let bare_dir = amenbo_core::binding::canonical_dir(&bare_dir).unwrap();
        project_bind_folder(bare, bare_dir.to_string_lossy().to_string()).unwrap();

        // One folder is wired and has nothing left to finish; the other points at no tool, and is the
        // case this surface exists for — it is offered the catalog to pick from rather than nothing,
        // since a reader who has just said yes there would otherwise be handed no text at all.
        assert!(
            agent_hook_project_wiring(wired).unwrap().is_empty(),
            "the wired folder is done, so its project's row has nothing to stand for",
        );
        let waiting = agent_hook_project_wiring(bare).unwrap();
        assert_eq!(
            waiting.len(),
            amenbo_core::harness::HARNESSES.len(),
            "a folder pointing at nothing waits on every tool, not none",
        );
        assert_eq!(
            waiting[0].dirs,
            [bare_dir.to_string_lossy()],
            "the one folder that still has to be handed something",
        );

        // Now a folder that says which tool it uses, and does not run it at session start.
        let traced = new_project("痕跡はあるが未配線のPJ");
        let traced_dir = bound(traced, "traced", false);
        let waiting = agent_hook_project_wiring(traced).unwrap();
        assert_eq!(
            waiting.iter().map(|one| one.tool.tool.as_str()).collect::<Vec<_>>(),
            ["claude-code"],
            "a folder that points somewhere waits on that, not the whole catalog",
        );
        assert_eq!(
            waiting[0].dirs,
            [traced_dir.to_string_lossy()],
            "and the folder listed is the one that points there",
        );
        let tool = &waiting[0].tool;
        assert_eq!(tool.tool, "claude-code");
        assert_eq!(tool.paste_into, ".claude/settings.json", "where the text goes");
        assert!(
            tool.request.contains(amenbo_core::config::Paths::command_name()),
            "the text carries the command this build answers to: {}",
            tool.request,
        );
        // And it is a request rather than the settings on their own, which is what lets the AI it is
        // given to merge into a file that already holds something.
        assert!(
            tool.request.contains(&tool.paste_into) && tool.request.contains("Merge"),
            "the text does not ask for a merge into a named file: {}",
            tool.request,
        );

        // A refusal ends the report — for the project that gave it, and no other. Nothing is forbidden by
        // it, the text stays there for the asking, but a reader with no setup pending is not warned.
        agent_hook_answer(traced, false).unwrap();
        assert!(
            agent_hook_project_wiring(traced).unwrap().is_empty(),
            "a no is silence, not a standing warning",
        );

        let _ = std::fs::remove_dir_all(&wired_dir);
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The request is there for the asking whatever the report says (`AMB-D-670`).
    ///
    /// Everything else about the session-start hook is drawn from `harness::setup_notice`, which goes
    /// quiet on the wiring landing and on a refusal — and that silence took the GUI's only way to the text
    /// with it, leaving the reader who wired one tool and then moved to another with nothing to press.
    /// So this reads neither, and the two folders below are the two states that silence it.
    #[test]
    fn the_request_face_hands_over_the_whole_catalog_whatever_the_report_has_gone_quiet_about() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-agenthookreq-home");
        let base = amenbo_scratch::scratch("app-agenthookreq-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let mut store = Store::open().unwrap();
        let project = store
            .project_add(amenbo_core::ops::project::NewProject {
                name: "配線済みのPJ".into(),
                view: View::Board,
                notes: String::new(),
                color: None,
            })
            .unwrap()
            .id;
        drop(store);
        let dir = base.join("wired");
        std::fs::create_dir_all(&dir).unwrap();
        let dir = amenbo_core::binding::canonical_dir(&dir).unwrap();
        claude_folder(&dir, true);
        project_bind_folder(project, dir.to_string_lossy().to_string()).unwrap();

        assert!(
            agent_hook_project_wiring(project).unwrap().is_empty(),
            "the report has nothing to say here — which is the state this face is for",
        );

        let taken = agent_hook_requests(project).unwrap();
        assert_eq!(
            taken.tools.iter().map(|one| one.tool.as_str()).collect::<Vec<_>>(),
            amenbo_core::harness::HARNESSES.iter().map(|one| one.id).collect::<Vec<_>>(),
            "the whole catalog in its own order — the tool being moved to has left no trace yet",
        );
        assert_eq!(
            taken.dirs,
            [dir.to_string_lossy().to_string()],
            "and this project's folders, which is where any of them would be pasted",
        );
        let codex = taken.tools.iter().find(|one| one.tool == "codex-cli").expect("in the catalog");
        assert!(
            codex.request.contains(&codex.paste_into) && codex.request.contains("Merge"),
            "each row carries its own request, not the one the folder traces: {}",
            codex.request,
        );

        // A refusal is the other way the report falls silent, and it is not a way out of this one: it
        // ends a warning nobody asked for, while this is a face somebody pressed.
        agent_hook_answer(project, false).unwrap();
        let after = agent_hook_requests(project).unwrap();
        assert_eq!(after.tools.len(), taken.tools.len(), "a no does not take the text away");
        assert_eq!(after.dirs, taken.dirs, "nor the folders it is pasted into");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The project screen's standing row (`AMB-D-459`): it answers for **one project**, carries the text
    /// **once** with its folders listed under it, and empties as the wiring lands — which is the only way
    /// a row with no close button ever goes.
    ///
    /// The gap it closes is that consent is per project while wiring is per folder: a reader who pasted
    /// into one of several folders is, on the record, answered — so nothing but this counts the rest.
    #[test]
    fn the_project_row_carries_one_text_for_its_own_folders_and_empties_as_they_are_wired() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-agenthookrow-home");
        let base = amenbo_scratch::scratch("app-agenthookrow-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let bound = |project: i64, leaf: &str, wired: bool| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            let d = amenbo_core::binding::canonical_dir(&d).unwrap();
            claude_folder(&d, wired);
            project_bind_folder(project, d.to_string_lossy().to_string()).unwrap();
            d
        };

        let mine = new_project("4フォルダのPJ");
        let one = bound(mine, "row-one", false);
        let two = bound(mine, "row-two", false);
        // Another project's folder, equally unwired: it belongs to that project's screen, not this one.
        let theirs = new_project("隣のPJ");
        let elsewhere = bound(theirs, "row-elsewhere", false);

        let waiting = agent_hook_project_wiring(mine).unwrap();
        assert_eq!(
            waiting.iter().map(|w| w.tool.tool.as_str()).collect::<Vec<_>>(),
            ["claude-code"],
            "the folders point at one tool, so there is one text to hand over",
        );
        assert_eq!(
            waiting[0].dirs,
            [one.to_string_lossy(), two.to_string_lossy()],
            "both of this project's folders wait on that one text — and only this project's",
        );
        assert!(
            !waiting[0].dirs.contains(&elsewhere.to_string_lossy().to_string()),
            "another project's folder is answered on its own screen",
        );
        assert!(waiting[0].tool.request.contains(".claude/settings.json"), "the text says where it goes");

        // The reader pastes into one of the two. The record already said yes — this is the state where the
        // question is spent and the remaining folder would otherwise go unmentioned.
        claude_folder(&one, true);
        agent_hook_answer(mine, true).unwrap();
        let waiting = agent_hook_project_wiring(mine).unwrap();
        assert_eq!(
            waiting[0].dirs,
            [two.to_string_lossy()],
            "a standing yes does not end it: what is left is the folder still unwired",
        );

        // The last one lands, and the row has nothing to say — it goes by itself, having no other ending.
        claude_folder(&two, true);
        assert!(
            agent_hook_project_wiring(mine).unwrap().is_empty(),
            "wiring the last folder is what ends the row",
        );

        // A folder that is no longer there cannot be pasted into, so it is not reported: a row naming it
        // would be one the reader has no way to end.
        let gone = bound(mine, "row-gone", false);
        assert!(!agent_hook_project_wiring(mine).unwrap().is_empty(), "while it is there, it is reported");
        std::fs::remove_dir_all(&gone).unwrap();
        assert!(
            agent_hook_project_wiring(mine).unwrap().is_empty(),
            "a folder that is gone is not work left",
        );

        // A refusal is silence here too, as it is for the banner — core decides that, and this reads it.
        let refused = new_project("断ったPJ");
        bound(refused, "row-refused", false);
        agent_hook_answer(refused, false).unwrap();
        assert!(
            agent_hook_project_wiring(refused).unwrap().is_empty(),
            "a no is silence, not a standing row",
        );

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A folder an app reaches over MCP, showing no sign that an AI is worked with in it, is not counted
    /// as waiting on the session-start hook (`AMB-D-680`). What that hook wires is a shell command, and
    /// nothing opens a shell there — the same duty is already done by the server's own `agent` tool.
    ///
    /// The three folders below are the three ways out of it, and each one is a way the report stands:
    /// the folder says which provider it uses, it leaves instructions for whichever AI opens it, or the
    /// entry is not about this folder at all.
    #[test]
    fn a_folder_reached_only_over_mcp_is_not_waiting_on_the_hook() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-agenthookmcp-home");
        let base = amenbo_scratch::scratch("app-agenthookmcp-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        // Bound the way the GUI binds one — which writes Amenbo's own managed block into this folder's
        // `CLAUDE.md` and `AGENTS.md`. That is the state every folder here starts in, and it is not a
        // sign of anyone: what follows is about what the reader adds to it.
        let bound = |project: i64, leaf: &str| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            let d = amenbo_core::binding::canonical_dir(&d).unwrap();
            project_bind_folder(project, d.to_string_lossy().to_string()).unwrap();
            d
        };
        // An entry as an app that keeps its settings inside the folder writes one. `.mcp.json` is the
        // catalog's one place that is neither a harness's own directory nor inside one, so what silences
        // the report here is this rule rather than a trace the entry brought with it.
        let mcp_entry = |dir: &std::path::Path, bound_to: &[&std::path::Path]| {
            let mut args = vec!["mcp".to_string(), "--dir".to_string()];
            args.extend(bound_to.iter().map(|at| at.to_string_lossy().to_string()));
            let mut servers = serde_json::Map::new();
            servers.insert(
                amenbo_core::mcp::name().to_string(),
                serde_json::json!({ "command": "amenbo", "args": args }),
            );
            let document = serde_json::json!({ "mcpServers": servers });
            std::fs::write(dir.join(".mcp.json"), document.to_string()).unwrap();
        };

        let only = new_project("MCPからだけ届くPJ");
        let only_dir = bound(only, "mcp-only");
        // Named second in an entry that carries two folders — one server reaches a set of them, and a
        // folder is no less reached for not being the one the reader started from.
        mcp_entry(&only_dir, &[&base.join("somebody-elses-folder"), &only_dir]);
        assert!(
            agent_hook_project_wiring(only).unwrap().is_empty(),
            "a hook nothing would ever run is not work left",
        );

        // The same folder, once the reader has written instructions of their own beside Amenbo's block.
        // That is an AI being worked with here, so the report is back — and it is the whole catalog, the
        // folder still pointing at no one provider.
        let claude = only_dir.join("CLAUDE.md");
        let managed = std::fs::read_to_string(&claude).unwrap();
        std::fs::write(&claude, format!("# how to work here\n\n{managed}")).unwrap();
        assert_eq!(
            agent_hook_project_wiring(only).unwrap().len(),
            amenbo_core::harness::HARNESSES.len(),
            "a folder that instructs an AI is worked in, whatever else reaches it",
        );

        // A folder that says which provider it uses is worked in too, and waits on that one.
        let traced = new_project("MCPもシェルも使うPJ");
        let traced_dir = bound(traced, "mcp-traced");
        mcp_entry(&traced_dir, &[&traced_dir]);
        claude_folder(&traced_dir, false);
        assert_eq!(
            agent_hook_project_wiring(traced)
                .unwrap()
                .iter()
                .map(|one| one.tool.tool.as_str())
                .collect::<Vec<_>>(),
            ["claude-code"],
            "a traced folder waits on its provider, MCP or no MCP",
        );

        // And an entry that names some other folder is not this folder's. Most of the catalog keeps one
        // settings file for the whole machine, so reading "an entry exists" as "this folder is reached"
        // would silence every traceless folder on the device.
        let elsewhere = new_project("隣のフォルダのエントリしか無いPJ");
        let elsewhere_dir = bound(elsewhere, "mcp-elsewhere");
        mcp_entry(&elsewhere_dir, &[&base.join("somebody-elses-folder")]);
        assert!(
            !agent_hook_project_wiring(elsewhere).unwrap().is_empty(),
            "an entry about another folder says nothing about this one",
        );

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The removal a row hands over is addressed to the file the entry is actually in, and does not
    /// move with what is ticked. Unticking one project and ticking another is the very move that asks
    /// for the entry already there to go: a request built from the new ticks would send the reader's AI
    /// to a file that entry was never written into, and they would be told there was nothing to delete.
    ///
    /// The add is read beside it, because the two are addressed to different files on purpose — what is
    /// ticked is where the entry is to be written next, and that half must keep following the ticks.
    #[test]
    fn a_removal_names_the_file_the_entry_is_in_whatever_is_ticked() {
        let _env = env_guard();
        let tmp = amenbo_scratch::scratch("app-mcpremove-home");
        let base = amenbo_scratch::scratch("app-mcpremove-dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
        std::env::set_var("AMENBO_HOME", &tmp);

        let new_project = |name: &str| -> i64 {
            let mut store = Store::open().unwrap();
            store
                .project_add(amenbo_core::ops::project::NewProject {
                    name: name.into(),
                    view: View::Board,
                    notes: String::new(),
                    color: None,
                })
                .unwrap()
                .id
        };
        let bound = |project: i64, leaf: &str| -> std::path::PathBuf {
            let d = base.join(leaf);
            std::fs::create_dir_all(&d).unwrap();
            let d = amenbo_core::binding::canonical_dir(&d).unwrap();
            project_bind_folder(project, d.to_string_lossy().to_string()).unwrap();
            d
        };

        let greenhouse = new_project("温室");
        let greenhouse_dir = bound(greenhouse, "greenhouse");
        let shop = new_project("店");
        let shop_dir = bound(shop, "shop");

        // The entry, in the folder of the project that is about to be unticked — written the way an
        // app that keeps its settings inside a folder holds one, and naming a folder that is not the
        // one it sits in, so the file it is in cannot be mistaken for the folder it reaches.
        let mut servers = serde_json::Map::new();
        servers.insert(
            amenbo_core::mcp::name().to_string(),
            serde_json::json!({"command": "amenbo", "args": ["mcp", "--dir", "/work/elsewhere"]}),
        );
        let entry = serde_json::json!({ "mcpServers": servers });
        std::fs::write(greenhouse_dir.join(".mcp.json"), entry.to_string()).unwrap();

        let said = mcp_request_for("claude-code".to_string(), vec![shop]).unwrap();
        let holds = greenhouse_dir.join(".mcp.json").display().to_string();
        let ticked = shop_dir.join(".mcp.json").display().to_string();
        assert!(said.add.contains(&ticked), "the add is written where the ticks say: {}", said.add);
        assert!(said.remove.contains(&holds), "the removal names the file it is in: {}", said.remove);
        assert!(!said.remove.contains(&ticked), "and not the ticked one: {}", said.remove);

        // Nothing ticked at all is the plainest way to ask for it to go, and it is addressed the same.
        let none = mcp_request_for("claude-code".to_string(), Vec::new()).unwrap();
        assert!(none.remove.contains(&holds), "{}", none.remove);

        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A store with nothing in it, and a folder beside it to choose — the shape the workspace's
    /// way in is walked on, which is a machine that has no project yet.
    fn a_machine_with_no_project(tag: &str) -> std::path::PathBuf {
        let tmp = amenbo_scratch::scratch(tag);
        std::env::set_var("AMENBO_HOME", &tmp);
        Store::open().unwrap();
        let dir = tmp.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Plant a `.amenbo` naming `project_id` in the store this build belongs to — what a folder that
    /// was somebody's is left holding once the project it named is gone.
    fn plant_pointer(dir: &std::path::Path, project_id: i64) {
        amenbo_core::binding::DirBinding::new(Some(project_id), None).write(dir).unwrap();
    }

    /// How many projects the store holds, and which one the folder's own pointer names — the pair
    /// every one of these is written against.
    fn projects_and_pointer(dir: &std::path::Path) -> (usize, Option<i64>) {
        let store = Store::open().unwrap();
        let count = store.project_list(true).unwrap().count;
        (count, amenbo_core::binding::read_pointer(dir).and_then(|b| b.project_id))
    }

    /// The face has one press, and a marker naming a project that is gone used to answer it with
    /// nothing at all: the pointer was read as ownership, no project rose, and there was neither a
    /// pane to open nor a word on the screen (`AMB-T-4360`). Nothing living claims this folder, so
    /// the folder is nobody's and the press raises the project it belongs to.
    #[test]
    fn a_marker_naming_a_project_that_is_gone_raises_one() {
        let _env = env_guard();
        let dir = a_machine_with_no_project("folder-open-dead-marker");
        plant_pointer(&dir, 4360);

        folder_open(dir.to_string_lossy().to_string()).unwrap();

        let raised = Store::open().unwrap().project_list(true).unwrap();
        assert_eq!(raised.count, 1, "the press has to leave a project behind, or there is no pane to open");
        let (_, named) = projects_and_pointer(&dir);
        assert_eq!(named, Some(raised.projects[0].id), "and the dead marker now names it");
    }

    /// The other half of the same heal. The reverse lookup still names one living project as this
    /// folder's owner, so the pointer is put back onto **that** project rather than a second one
    /// being raised beside it — the answer `project_add_folder` already gives a folder whose marker
    /// went missing.
    #[test]
    fn a_marker_naming_a_project_that_is_gone_is_recovered_onto_the_one_still_claiming_it() {
        let _env = env_guard();
        let dir = a_machine_with_no_project("folder-open-recover");
        let (_store, project_id) = provision_project("となりのPJ").unwrap();
        {
            let store = Store::open().unwrap();
            let mut reg = store.bindings();
            reg.claim_project_ref(project_id, dir.to_string_lossy());
            store.save_bindings(&reg).unwrap();
        }
        plant_pointer(&dir, project_id + 4360);

        folder_open(dir.to_string_lossy().to_string()).unwrap();

        assert_eq!(
            projects_and_pointer(&dir),
            (1, Some(project_id)),
            "recovering is putting the pointer back, not raising a project beside the owner",
        );
    }

    /// The case that has always worked, and must keep working: a folder a living project owns is not
    /// bound again and not refused either. Nothing is written, and the empty ack says so.
    #[test]
    fn a_folder_a_living_project_owns_is_opened_with_nothing_written() {
        let _env = env_guard();
        let dir = a_machine_with_no_project("folder-open-owned");
        let (_store, project_id) = provision_project("いまのPJ").unwrap();
        plant_pointer(&dir, project_id);

        let ack = folder_open(dir.to_string_lossy().to_string()).unwrap();

        assert!(ack.scopes.is_empty(), "nothing was written, so there is nothing to invalidate");
        assert_eq!(projects_and_pointer(&dir), (1, Some(project_id)));
    }

    /// The one marker that is not healed. Another channel's build wrote it, so its `project_id` is a
    /// key in that store's numbering (`AMB-D-685`): there is nothing here to open, and overwriting it
    /// would take the folder from the build it belongs to. It is refused instead — which is what puts
    /// a sentence under the way in, rather than leaving the press silent.
    #[test]
    fn a_marker_another_build_wrote_is_refused_rather_than_overwritten() {
        let _env = env_guard();
        let dir = a_machine_with_no_project("folder-open-other-store");
        let elsewhere = format!("{}-elsewhere", amenbo_core::config::Paths::APP_NAME);
        amenbo_core::binding::DirBinding {
            v: amenbo_core::binding::POINTER_VERSION,
            store: Some(elsewhere.clone()),
            project_id: Some(7),
            slug: None,
        }
        .write(&dir)
        .unwrap();

        let refused = match folder_open(dir.to_string_lossy().to_string()) {
            Ok(_) => panic!("another build's folder is not this one's to claim"),
            Err(e) => e,
        };

        assert_eq!(refused.code, "pointer_other_store");
        assert!(
            refused.message_en.contains(&elsewhere),
            "the refusal names whose the folder is: {}",
            refused.message_en,
        );
        assert_eq!(
            projects_and_pointer(&dir),
            (0, Some(7)),
            "nothing is raised over another build's folder, and its marker is left as it was",
        );
    }
}
