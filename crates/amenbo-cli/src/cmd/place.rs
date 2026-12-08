//! Which project a command works in, and where this invocation stands — the binding, the
//! explicit override, and resolving the names a caller writes against them.

use amenbo_core::Store;
use amenbo_core::config::Paths;
use amenbo_core::env;
use amenbo_core::model::ClassifiedSide;
use amenbo_core::ops::MadeIn;
use amenbo_core::view::MadeInView;

use crate::PROJECT_OVERRIDE;
use crate::cli::*;
use crate::output::CliError;

/// The quiet first line of `status`/`whoami`: which project, and which folder, this run is operating in.
/// Searches upward for `.amenbo` and returns `Project: <name>  (this folder: <the folder holding
/// .amenbo>)` — anchored on the bound folder, exactly as `bind` displays it. With no binding (an
/// `AMENBO_HOME` sandbox store, say) it is None and no header is printed.
pub(crate) fn location_header(store: &Store) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let (dir, binding) = amenbo_core::binding::resolve_upward(store, &cwd)?;
    let name = binding
        .project_id
        .and_then(|pid| {
            store
                .project(pid)
                .ok()
                .flatten()
                
                .map(|p| p.name)
        })
        .unwrap_or_else(|| "(no project set)".to_string());
    let header = format!("Project: {}  (this folder: {})", name, dir.to_string_lossy());
    // Report a mismatch in the cross-check right here, so it is seen at the very start of a session.
    Some(match slug_mismatch_warning(store, &binding) {
        Some(warning) => format!("{header}\n{warning}"),
        None => header,
    })
}

/// Use the binding's (`.amenbo`) default project as the context for ref resolution — but only while that
/// project is live. A legacy pointer is read compatibly by `resolve_upward`, which rewrites it into the
/// current form on the spot.
///
pub(crate) fn bound_project(store: &Store) -> Option<i64> {
    // An explicit override (`--project`) wins. It was validated as live against this store when it was set,
    // so return it as is.
    if let Some(pid) = PROJECT_OVERRIDE.get() {
        return Some(*pid);
    }
    binding_project(store)
}

/// Does this invocation name a project with `--project` — either the global flag or a sub-command that
/// carries one? What an AI is forbidden is the naming itself, so which project it names is not looked at:
/// naming the bound project is refused just the same.
pub(crate) fn named_project_flag(cli: &Cli) -> Option<&'static str> {
    let named = cli.project.is_some()
        || match &cli.command {
            Some(Command::Bind { project, .. })
            | Some(Command::Activity { project, .. })
            | Some(Command::Search { project, .. }) => project.is_some(),
            Some(Command::Task { sub }) => matches!(
                sub,
                TaskCmd::Add { project: Some(_), .. }
                    | TaskCmd::List { project: Some(_), .. }
                    | TaskCmd::Move { project: Some(_), .. }
            ),
            Some(Command::Decision { sub }) => matches!(
                sub,
                DecisionCmd::Add { project: Some(_), .. }
                    | DecisionCmd::List { project: Some(_), .. }
                    | DecisionCmd::Promote { project: Some(_), .. }
            ),
            Some(Command::Dimension { sub }) => matches!(
                sub,
                DimensionCmd::Add { project: Some(_), .. } | DimensionCmd::List { project: Some(_), .. }
            ),
            Some(Command::Automation { sub }) => matches!(sub, AutomationCmd::TriggerList { project: Some(_) }),
            _ => false,
        };
    named.then_some("--project")
}

/// Resolve an explicit `--project`, and fill the slot from the binding when none is given. With neither,
/// fail loud rather than guess — nothing gets created without a project. An AI cannot pass `--project`
/// ([`named_project_flag`]), so for an AI this is the only route: the binding decides where things land.
pub(crate) fn project_or_bound(store: &Store, project: Option<String>) -> Result<i64, CliError> {
    match project {
        Some(p) => store.resolve_project_ref(&p).map_err(CliError::from),
        None => bound_project(store).ok_or_else(|| project_required(store)),
    }
}

/// The error for "there is nowhere to put this". Lists the existing projects, so the answer is to pick one.
pub(crate) fn project_required(store: &Store) -> CliError {
    let projects = store.project_list(false).map(|r| r.projects).unwrap_or_default();
    if projects.is_empty() {
        return CliError::from(amenbo_core::Error::invalid(
            "--project is required, but no projects exist yet — create one first",
        ));
    }
    let en = projects.iter().map(|p| format!("{} ({})", p.name, p.id)).collect::<Vec<_>>().join(", ");
    CliError::from(amenbo_core::Error::invalid(
        format!("--project is required. existing projects: {en}. pass --project <id|name>"),
    ))
}

/// Resolve `--at <folder>` to one of `project_id`'s bound folders (`AMB-D-648`), as the binding id a task
/// carries. The candidates are that project's folders and no others: a task's folder is one of its own
/// project's, which is what keeps a place from pointing outside the project the task lives in — and, for an
/// AI, outside its reach.
///
/// Three spellings are accepted, in order, because all three are what a person has in hand: the path as the
/// registry recorded it, the path as this machine canonicalises what was typed (so `.` and a relative path
/// work), and the folder's own name (`--at amenbo-worker`, which is how the folders of one project
/// usually differ). A name that lands on several is refused with them listed rather than one being picked;
/// a name that lands on none is refused with the project's folders listed, since that is the answer.
pub(crate) fn resolve_bound_folder(store: &Store, project_id: i64, token: &str) -> Result<i64, CliError> {
    let folders = store.bound_folders_of(project_id).map_err(CliError::from)?;
    let listed = || folders.iter().map(|f| f.dir.as_str()).collect::<Vec<_>>().join(", ");
    if folders.is_empty() {
        return Err(CliError::from(amenbo_core::Error::invalid(format!(
            "--at names one of the project's linked folders, and this project has none. Link one first (`{} bind --project <name or ID>`)",
            Paths::command_name()
        ))));
    }
    let canonical = amenbo_core::binding::canonical_dir(token).map(|p| p.to_string_lossy().to_string());
    let mut hits: Vec<&amenbo_core::binding::BoundFolder> =
        folders.iter().filter(|f| f.dir == token).collect();
    if hits.is_empty() {
        if let Ok(ref canon) = canonical {
            hits = folders.iter().filter(|f| &f.dir == canon).collect();
        }
    }
    if hits.is_empty() {
        hits = folders
            .iter()
            .filter(|f| std::path::Path::new(&f.dir).file_name().is_some_and(|n| n == token))
            .collect();
    }
    match hits.as_slice() {
        [one] => Ok(one.id),
        [] => Err(CliError::from(amenbo_core::Error::invalid(format!(
            "--at `{token}` is not one of this project's linked folders: {}",
            listed()
        )))),
        several => Err(CliError::from(amenbo_core::Error::invalid(format!(
            "--at `{token}` names {} of this project's linked folders ({}) — say which by its path",
            several.len(),
            several.iter().map(|f| f.dir.as_str()).collect::<Vec<_>>().join(", ")
        )))),
    }
}

/// The folder a new task is worked in when `task add` names none (`AMB-D-1012`), as the binding id it
/// carries. Typed inside one of `project_id`'s linked folders, it is that folder: the one who filed it is
/// standing in the repository the work belongs to. Typed anywhere else — outside every binding, or in a
/// folder linked to another project, which is never a place for this project's task — it is the
/// project's one folder when it has one, and none when it has none. With several, which one is not ours
/// to pick (`AMB-D-531`), so the create is refused and asks for `--at` with the folders listed.
pub(crate) fn default_bound_folder(store: &Store, project_id: i64) -> Result<Option<i64>, CliError> {
    let folders = store.bound_folders_of(project_id).map_err(CliError::from)?;
    if let Some((dir, pid)) = binding_folder(store) {
        if pid == project_id {
            let typed = dir.to_string_lossy().to_string();
            let canonical = amenbo_core::binding::canonical_dir(&dir).map(|p| p.to_string_lossy().to_string());
            let here = folders
                .iter()
                .find(|f| f.dir == typed || canonical.as_ref().is_ok_and(|c| &f.dir == c));
            if let Some(here) = here {
                return Ok(Some(here.id));
            }
        }
    }
    match folders.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.id)),
        several => Err(CliError::from(amenbo_core::Error::invalid(format!(
            "this project has {} linked folders ({}) — pass --at <folder> to say which one the task is worked in",
            several.len(),
            several.iter().map(|f| f.dir.as_str()).collect::<Vec<_>>().join(", ")
        )))),
    }
}

/// Resolve `--dim <axis>=<value>` pairs into the value ids to file a new record under, in the order
/// given. The axis is looked up **inside the record's own project** — axes are per-project, so a name two
/// projects share must not resolve to the neighbour's — and the value inside that axis, the same rules
/// `dimension set` uses. `side` is which of the two classified entities is being created, tasks and
/// decisions taking the same flag through here (`AMB-D-781`).
///
/// Three refusals, all before anything is written:
/// - a pair that is not `<axis>=<value>` (split on the first `=`, so a value may contain one);
/// - an axis that does not classify this side (`applies_to`, `AMB-D-789`) — a value written on the side
///   its axis does not run on classifies nothing, so it is refused the way `dim:` refuses it rather than
///   filed as a row that means nothing;
/// - the same axis named twice, **on an axis that holds one value at a time**. There the second would
///   silently replace the first, and which one the caller meant is not ours to pick. An axis that admits
///   several takes both, which is what naming it twice asks for (`AMB-D-826`) — the same reading
///   `dim:A=x dim:A=y` already has on the filter side.
///
/// `=none` is not accepted here, unlike the `dim:` filter: there it selects the records with no value on
/// that axis, and clearing an axis that was never set is what a new record already is.
pub(crate) fn resolve_dim_pairs(
    store: &Store,
    project_id: i64,
    pairs: &[String],
    side: ClassifiedSide,
) -> Result<Vec<i64>, CliError> {
    let mut value_ids = Vec::with_capacity(pairs.len());
    let mut axes: Vec<i64> = Vec::new();
    for pair in pairs {
        let Some((axis, value)) = pair.split_once('=') else {
            return Err(CliError::from(amenbo_core::Error::invalid(
                format!("--dim takes <axis>=<value> (e.g. --dim \"Category=bug\"), got `{pair}`"),
            )));
        };
        let dimension_id = store.resolve_dimension(Some(project_id), axis).map_err(CliError::from)?;
        // One read of the axis answers both questions below — which side it classifies, and how many of
        // its values one record may hold.
        let declared = store.dimension(dimension_id).map_err(CliError::from)?;
        let classifies = declared.as_ref().is_some_and(|d| side.accepted().contains(&d.applies_to));
        if !classifies {
            return Err(CliError::from(amenbo_core::Error::invalid(format!(
                "dimension '{axis}' does not classify {}, so `--dim` cannot file one under it",
                side.plural()
            ))));
        }
        let holds_several = declared
            .is_some_and(|d| d.cardinality == amenbo_core::model::DimensionCardinality::Multi);
        if !holds_several && axes.contains(&dimension_id) {
            return Err(CliError::from(amenbo_core::Error::invalid(
                format!("--dim names the axis `{axis}` twice — an axis holds one value, so pass it once"),
            )));
        }
        axes.push(dimension_id);
        value_ids.push(store.resolve_dimension_value(dimension_id, value).map_err(CliError::from)?);
    }
    Ok(value_ids)
}

/// The live project this CWD's `.amenbo` points at — the binding itself, with no override folded in. An AI
/// facet's reach is drawn from here: if `--project` could widen it, the binding would decay into decoration
/// that merely says which store to open.
pub(crate) fn binding_project(store: &Store) -> Option<i64> {
    binding_folder(store).map(|(_, pid)| pid)
}

/// [`binding_project`] together with the folder that holds the `.amenbo` — the bound folder, which is the
/// CWD only when the command was run at its top. What is read off the project's folder (a harness's
/// settings, say) is read from here: a subfolder carries none of it.
pub(crate) fn binding_folder(store: &Store) -> Option<(std::path::PathBuf, i64)> {
    let cwd = std::env::current_dir().ok()?;
    let (dir, binding) = amenbo_core::binding::resolve_upward(store, &cwd)?;
    let pid = binding.project_id?;
    store
        .project(pid)
        .ok()
        .flatten()
        .is_some()
        .then_some((dir, pid))
}

/// The warning for when the slug recorded in `.amenbo` disagrees with the project its `project_id` names.
/// Resolution is not stopped: the id is authoritative and the slug is only a cross-check. What the
/// disagreement means is that the pointer came from another store — the folder was copied, or imported from
/// another environment — and that the id may now quietly name something else entirely. This warning is the
/// only sign of it, so it goes on the surfaces every session passes through first: the location header of
/// `status`/`whoami`, and what `bind` displays.
pub(crate) fn slug_mismatch_warning(store: &Store, binding: &amenbo_core::binding::DirBinding) -> Option<String> {
    Some(slug_mismatch_sentence(&amenbo_core::binding::slug_mismatch(store, binding)?))
}

/// The sentence itself, made from the mismatch alone — so what it says can be read back without a store
/// to stand it up in. Every slot is **named**: the four it holds are two slugs, a ref and a command
/// name, and positional arguments let them be written in an order that reads perfectly well while
/// saying something else entirely.
fn slug_mismatch_sentence(m: &amenbo_core::binding::SlugMismatch) -> String {
    format!(
        "warning: this folder's .amenbo names project '{recorded}', but {project} is '{actual}' — the \
         pointer looks like it came from another store. Re-link it with `{cmd} bind --project <name or ID>`.",
        recorded = m.recorded,
        project = amenbo_core::idref::project(m.project_id),
        actual = m.actual.as_deref().unwrap_or("(no slug)"),
        cmd = Paths::command_name(),
    )
}

/// The project name shown alongside a binding. `None` when the id names no record — a `.amenbo` can go on
/// pointing at a project that is gone.
pub(crate) fn project_name(store: &Store, project_id: Option<i64>) -> Result<Option<String>, CliError> {
    let Some(pid) = project_id else { return Ok(None) };
    Ok(store.project(pid).map_err(CliError::from)?.map(|p| p.name))
}

/// The pane this command was typed in, as a create takes it (`AMB-D-897`), or `None` for an `amenbo`
/// typed anywhere else — which writes no row at all.
///
/// **Two of the three come off the environment and the third does not.** The window sets the pane's id
/// and the way back into its conversation on every terminal it opens, and they are inherited however
/// many processes deep this one is ([`amenbo_core::session::PANE_VAR`]). What the pane is *called* is
/// set by whoever named it and is kept on the pane's own row, so it is read from there by the id.
pub(crate) fn made_in(store: &Store) -> Option<MadeIn> {
    let mut made_in = MadeIn::from_pane(env::pane(), None, env::pane_resume())?;
    made_in.pane_name = pane_name(store, &made_in.pane);
    Some(made_in)
}

/// The step of an automation run this command was typed in, as a create takes it, or `None` outside
/// every run. Read off the environment here and handed to the create, never read inside it
/// (`AMB-D-897`).
///
/// An AI step's terminal names its step in [`amenbo_core::session::STEP_VAR`]. A script step's program is
/// started without that one, and names its step in [`amenbo_core::session::RUN_STEP_VAR`] instead.
pub(crate) fn made_in_run_step() -> Option<i64> {
    env::automation_step().or_else(env::run_step)
}

/// What the pane `pane` is called, or `None` where the row cannot say.
///
/// **A name that cannot be read costs the name and nothing else**: the id and the way back still go
/// down, which is what takes a reader back to the session. There are two ways to get nothing here and
/// they read alike — a pane nobody has named, and a name given in this very run that the window has
/// not written down yet ([`amenbo_core::frames::FrameNames`]).
fn pane_name(store: &Store, pane: &str) -> Option<String> {
    let layout = store.saved_layout().ok().flatten()?;
    let row = layout.panes.into_iter().find(|p| p.id == pane)?;
    Some(row.name?.name)
}

/// One line naming the session a record was made in, for the pages that print one (`AMB-D-897`).
///
/// **The name leads and the id follows it in brackets**: the name is what a reader recognises the
/// session by, and the id is what takes them back to it. A pane nobody named, or one the arrangement
/// no longer holds a row for, has only the id — so the id is what is always there, and the name is
/// what is added where there is one.
///
/// The handle the session is resumed from is left to `--json`. It is the provider's own word for the
/// conversation and means nothing to a person reading a terminal; what it is for is opening the
/// session again, which is a thing a face does and not a thing a line says.
pub(crate) fn made_in_line(made_in: &MadeInView) -> String {
    match &made_in.pane_name {
        Some(name) => format!("{name} ({})", made_in.pane),
        None => made_in.pane.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amenbo_core::binding::SlugMismatch;
    use amenbo_core::frames::{FrameName, NamedBy, SavedLayout, SavedPane};

    /// The warning names each side where the reader expects it: the slug the pointer carries as the
    /// project it claims to name, the project its id really names, and that project's own slug. Getting
    /// the three the wrong way round costs nothing at compile time and leaves a sentence that reads
    /// fluently while telling the reader the opposite of what happened.
    #[test]
    fn the_slug_warning_puts_each_side_where_the_reader_expects_it() {
        let w = slug_mismatch_sentence(&SlugMismatch {
            project_id: 1,
            recorded: "greenhouse".into(),
            actual: Some("workshop".into()),
        });
        assert!(w.contains("names project 'greenhouse'"), "the slug the pointer carries: {w}");
        assert!(w.contains("but AMB-P-1 is 'workshop'"), "and what that id really names: {w}");
        assert!(
            w.contains(&format!("`{} bind --project", Paths::command_name())),
            "the way out is a command to type, not a slug: {w}",
        );

        // The project the id names may have no slug of its own, and the sentence still has to say which
        // side is empty rather than leaving a blank pair of quotes.
        let none = slug_mismatch_sentence(&SlugMismatch {
            project_id: 2,
            recorded: "greenhouse".into(),
            actual: None,
        });
        assert!(none.contains("but AMB-P-2 is '(no slug)'"), "{none}");
    }

    /// One store of this test's own, with `panes` laid out in it.
    fn store_with_panes(panes: Vec<SavedPane>) -> Store {
        let store = Store::open_at(Paths::at(amenbo_scratch::scratch("place"))).expect("a store");
        store
            .save_layout(&SavedLayout { project: None, panes })
            .expect("the arrangement");
        store
    }

    /// A pane as the window writes one down, named or not.
    fn pane(id: &str, name: Option<&str>) -> SavedPane {
        SavedPane {
            id: id.to_string(),
            project: 1,
            // Nothing here reads how much of a page a pane takes; a name is held against the id.
            size: Default::default(),
            folder: None,
            agent: None,
            name: name.map(|name| FrameName { name: name.to_string(), by: NamedBy::Session }),
            resume: None,
            model: None,
            compose_open: None,
        }
    }

    /// The name goes on the record by the id the environment carried, and the three ways to have no
    /// name read alike — an unnamed pane, an id no row holds, and a machine with no arrangement kept
    /// at all. None of them is a refusal: the id and the way back are what take a reader back to the
    /// session, and they go down either way (`AMB-D-897`).
    #[test]
    fn a_panes_name_is_read_off_its_own_row() {
        let store = store_with_panes(vec![pane("pane-a", Some("移行を書いている窓")), pane("pane-b", None)]);
        assert_eq!(pane_name(&store, "pane-a").as_deref(), Some("移行を書いている窓"));
        assert_eq!(pane_name(&store, "pane-b"), None, "a pane nobody has named");
        assert_eq!(pane_name(&store, "pane-c"), None, "an id no row holds");
        assert_eq!(
            pane_name(&store_with_panes(Vec::new()), "pane-a"),
            None,
            "a machine that has kept no arrangement",
        );
    }

    /// The line names the session by what a reader recognises it by, and carries the id that takes
    /// them back to it. With no name there is still the id — the line never comes out empty.
    #[test]
    fn the_line_leads_with_the_name_and_keeps_the_id_either_way() {
        let line = made_in_line(&MadeInView {
            pane: "pane-a".into(),
            pane_name: Some("移行を書いている窓".into()),
            pane_resume: Some("0f9c".into()),
        });
        assert_eq!(line, "移行を書いている窓 (pane-a)");

        let unnamed =
            made_in_line(&MadeInView { pane: "pane-a".into(), pane_name: None, pane_resume: None });
        assert_eq!(unnamed, "pane-a", "a pane nobody named is still named by its id");
    }
}
