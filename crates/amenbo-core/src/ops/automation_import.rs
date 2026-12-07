//! **One automation read in from a file** ([`crate::ops::automation_export`]) — always as new, never
//! matched against what is already here (`AMB-D-1033`). Names are not unique, and a file may come from
//! another person's Amenbo, so nothing in it is taken to be anything already in this store.
//!
//! **What the file names by place and by name is given new ids here.** A placement, an action and a
//! step are the place they stand in their list, and a way out, a port and a setting their name on the
//! box that declares them, so each is looked up in what this import has just written.
//!
//! **The actions are saved, the automation is not.** Each action a person wrote comes in as its version
//! 1, without the check a save asks (`AMB-D-1005`), and the placements stand on it; the automation is
//! left with no saved version, for whoever imported it to look over and save. A model, a path or a
//! script this machine does not have is taken in as written — the launch check is what finds it
//! (`AMB-D-987`).
//!
//! **A built-in is not read in.** The file names its key and the version it was placed at, and the
//! placement stands on this build's version of it (`AMB-D-1000`): a file written by an older build is
//! brought up to this one, and one written by a newer build is refused. The built-in that splits by an
//! axis takes the axis of the same name in the project imported into (`AMB-D-973`). The one that splits
//! by its input comes in as a new action of the project's, under the name and with the ways out the
//! file gives, and saved — nothing is matched against an action already there, as for any
//! action a person wrote (`AMB-D-1234`). A line or an answer
//! on a built-in naming a way out, a port or a setting this build's version does not declare is left
//! out, for the person to draw again.
//!
//! **The picture is put down as it was drawn**, and nothing is added after a filed task. Each role
//! starts where the file says it does (`AMB-D-1123`).
//!
//! **A file of the older shape names an entry for the whole automation**, and it is read as where the
//! roles start: where it is the built-in that takes a task and no role in the file starts anywhere, the
//! first role starts there. Otherwise the roles already say where they start, or the entry is one a role
//! cannot start at, and it is left out.

use rusqlite::Connection;

use crate::error::{Error, Result};
use crate::model::{
    Automation, AutomationAction, AutomationEnds, AutomationOwner, AutomationPictureOwner,
    AutomationPortDirection, AutomationPortOwner, AutomationRewrite, ACTION_BOUNDARY, DONE_EXIT,
};
use crate::ops::automation::{self, ActionDef, EdgeTarget, NewAutomation, NewRole, NewScript, NewStep};
use crate::ops::automation_builtin;
use crate::ops::automation_builtin_split::{SPLIT_BY_DIM, SPLIT_BY_VALUE};
use crate::ops::automation_builtin_take::TAKE_TASK;
use crate::ops::automation_export::{
    ActionFile, AutomationFile, BuiltinFile, EdgeFile, ExitFile, PortFile, RewriteFile, StandsOn, FORMAT,
};
use crate::store_engine::{read, WriteTx};

/// **Read a file's text** as an automation written out, refusing one that is not JSON of that shape.
/// Which format it says it is, is [`import`]'s to ask.
pub fn parse(text: &str) -> Result<AutomationFile> {
    serde_json::from_str(text)
        .map_err(|e| Error::invalid(format!("the file is not an automation written out by Amenbo: {e}")))
}

/// **Take one automation in as new**, into `project_id`: the actions a person wrote, then the
/// automation with its placements, the answers and choices written on them, the lines between them,
/// and the roles defined in it.
///
/// Refused for a file of another format, for a built-in this build does not have or has at an older
/// version than the file, for an axis the project has no axis of that name for, for a role whose
/// headcount is outside 1 to [`crate::model::MAX_ROLE_HEADCOUNT`], for a run limit outside 1 to
/// [`crate::model::MAX_RUN_LIMIT`], for a ranking that numbers only some of the roles or two of them
/// the same, and for a file whose places and names do not hold together. The caller's transaction takes
/// the refusal back whole.
pub fn import(tx: &WriteTx<'_>, project_id: i64, file: &AutomationFile) -> Result<Automation> {
    if file.format != FORMAT {
        return Err(Error::invalid(format!(
            "the file is '{}', and this Amenbo reads '{FORMAT}'",
            file.format
        )));
    }
    let actions = file
        .actions
        .iter()
        .map(|action| action_in(tx, project_id, action))
        .collect::<Result<Vec<_>>>()?;

    // Where a failed round is filed is the automation's, and a file does not carry it: the new
    // automation names nobody until somebody says. How many runs go at once comes in with the roles and
    // the run limit.
    let new = NewAutomation { name: file.name.clone(), notes: file.notes.clone(), failures_to: None };
    // Born with no role: the file's roles are its roles, and only a file with none (one written before
    // roles existed) leaves it the role an automation is born with, so that it has one.
    let automation = automation::add_with_no_role(tx, project_id, new)?;
    let mut placed: Vec<Placed> = Vec::new();
    for placement in &file.placements {
        let (action_id, steps, builtin) = match &placement.stands_on {
            StandsOn::Action(at) => {
                let action = actions.get(*at).ok_or_else(|| no_such("action", *at))?;
                (action.id, action.steps.as_slice(), false)
            }
            StandsOn::Builtin(b) => (builtin_action(tx, project_id, b)?.id, &[][..], true),
        };
        let row = automation::placement_add(tx, automation.id, action_id)?;
        let def = ActionDef::placed(tx.conn(), &row)?;
        for answer in &placement.settings {
            if builtin && !def.cfgs.iter().any(|c| c.name == answer.name) {
                continue;
            }
            let value = answer.value.as_ref().map(serde_json::to_string).transpose()?;
            automation::cfg_set(tx, row.id, &answer.name, value.as_deref())?;
        }
        // A built-in's step is carried out by Amenbo itself, so nobody is chosen for it.
        if !builtin {
            for chosen in &placement.agents {
                let step = *steps.get(chosen.step).ok_or_else(|| no_such("step", chosen.step))?;
                automation::placement_step_set(tx, row.id, step, &chosen.agent, chosen.model.as_deref())?;
            }
        }
        placed.push(Placed { id: row.id, def, builtin });
    }

    let at = |place: usize| placed.get(place).ok_or_else(|| no_such("placement", place));
    let mut old_start = old_entry_as_start(file)?.map(|place| at(place).map(|p| p.id)).transpose()?;
    let on = AutomationPictureOwner::Automation;
    for edge in &file.edges {
        let from = at(edge.from)?;
        if from.builtin && from.exit(&edge.exit).is_none() {
            continue;
        }
        let target = target(edge, |to| Ok(at(to)?.id))?;
        automation::edge_add(tx, on, from.id, Some(&edge.exit), target, edge.max_times)?;
    }
    for wire in &file.wires {
        let (from, to) = (at(placement_end(wire.from)?)?, at(placement_end(wire.to)?)?);
        let from_exit = wire.from_exit.as_deref().unwrap_or(DONE_EXIT);
        let hands_on = from.exit(from_exit).is_some_and(|exit| {
            from.def.port_by_name(AutomationPortOwner::Exit, exit, AutomationPortDirection::Out, &wire.from_port).is_some()
        });
        let takes_in = to.def.port_by_name(
            AutomationPortOwner::Action,
            to.def.action_id,
            AutomationPortDirection::In,
            &wire.to_port,
        );
        if (from.builtin && !hands_on) || (to.builtin && takes_in.is_none()) {
            continue;
        }
        automation::wire_add(tx, on, from.id, Some(from_exit), &wire.from_port, to.id, &wire.to_port)?;
    }
    let ranking = ranking(file)?;
    let mut roles = Vec::with_capacity(file.roles.len());
    for role in &file.roles {
        let entry_placement_id = match role.entry {
            Some(place) => Some(at(place)?.id),
            None => old_start.take(),
        };
        let new = NewRole {
            name: role.name.clone(),
            headcount: Some(role.headcount),
            take_order: Some(role.take_order),
            starts_by: Some(role.starts_by),
            icon: role.icon.clone(),
            entry_placement_id,
            agent: role.agent.clone(),
            model: role.model.clone(),
        };
        roles.push(automation::role_add(tx, automation.id, new)?.id);
    }
    if let Some(ranking) = ranking {
        let ranked: Vec<i64> = ranking.into_iter().map(|place| roles[place]).collect();
        automation::priority_order_set(tx, automation.id, &ranked)?;
    }
    if file.roles.is_empty() {
        let born = NewRole { entry_placement_id: old_start, ..automation::born_role(&automation) };
        automation::role_add(tx, automation.id, born)?;
    }
    automation::run_limit_set(tx, automation.id, file.run_limit)?;
    automation::prioritized_set(tx, automation.id, file.prioritized)?;
    read::automation(tx.conn(), automation.id)?
        .ok_or_else(|| Error::not_found(format!("automation '{}' not found", automation.id)))
}

/// **The file's roles in their ranking**, each by its place in `roles`, the top first — or `None` where
/// the file numbers none of them. Numbers with a gap between them are closed up as they come in. A file
/// that numbers only some of its roles, or two of them the same, is refused: which of them goes higher
/// is not the import's to guess.
fn ranking(file: &AutomationFile) -> Result<Option<Vec<usize>>> {
    if file.roles.iter().all(|r| r.priority.is_none()) {
        return Ok(None);
    }
    let mut numbered: Vec<(u32, usize)> = Vec::with_capacity(file.roles.len());
    for (place, role) in file.roles.iter().enumerate() {
        let Some(priority) = role.priority else {
            return Err(Error::invalid(format!(
                "role '{}' has no place in the ranking, though other roles in the file do — number every \
                 role, or none",
                role.name
            )));
        };
        if let Some(&(_, other)) = numbered.iter().find(|&&(n, _)| n == priority) {
            return Err(Error::invalid(format!(
                "roles '{}' and '{}' are both ranked {priority} — no two roles share a place",
                file.roles[other].name, role.name
            )));
        }
        numbered.push((priority, place));
    }
    numbered.sort_unstable();
    Ok(Some(numbered.into_iter().map(|(_, place)| place).collect()))
}

/// **Where the first role starts, read off the entry a file of the older shape names** for the whole
/// automation, by its place in `placements`: the entry, where it is the built-in that takes a task and
/// no role in the file starts anywhere. `None` for a file that names no entry, and for one whose roles
/// already say where they start or whose entry is not where a role can start.
fn old_entry_as_start(file: &AutomationFile) -> Result<Option<usize>> {
    let Some(place) = file.entry else { return Ok(None) };
    let placement = file.placements.get(place).ok_or_else(|| no_such("placement", place))?;
    let takes_a_task = matches!(&placement.stands_on, StandsOn::Builtin(b) if b.key == TAKE_TASK.key);
    let a_role_starts = file.roles.iter().any(|r| r.entry.is_some());
    Ok((takes_a_task && !a_role_starts).then_some(place))
}

/// One placement this import has put down, with what it stands on as it stands on it.
struct Placed {
    id: i64,
    def: ActionDef,
    builtin: bool,
}

impl Placed {
    /// The id of the way out of the action standing here under this name.
    fn exit(&self, name: &str) -> Option<i64> {
        self.def.exit_by_name(AutomationOwner::Action, self.def.action_id, Some(name)).map(|x| x.id)
    }
}

/// An action this import has written, with its steps' ids in the file's order.
struct Written {
    id: i64,
    steps: Vec<i64>,
}

/// **Write one action a person wrote, and save it as its version 1** — without the check a save asks,
/// so that one naming what this machine does not have still comes in (`AMB-D-987`).
fn action_in(tx: &WriteTx<'_>, project_id: i64, file: &ActionFile) -> Result<Written> {
    let shelf = if file.global { None } else { Some(project_id) };
    let action = automation::action_add(tx, shelf, &file.name, &file.note)?;
    for setting in &file.settings {
        let options = setting.options.as_ref().map(serde_json::to_string).transpose()?;
        automation::cfg_add(tx, action.id, &setting.name, setting.kind, setting.required, options.as_deref())?;
    }
    inputs(tx, AutomationPortOwner::Action, action.id, &file.inputs)?;
    exits(tx, AutomationOwner::Action, action.id, &file.exits)?;

    let mut steps = Vec::new();
    for step in &file.steps {
        let written = automation::step_add(
            tx,
            action.id,
            NewStep {
                name: step.name.clone(),
                prompt: step.prompt.clone(),
                interactive: step.interactive,
                work_dir_ref: step.work_dir_ref.clone(),
                report_to_task: step.report_to_task,
                show_history: step.show_history,
                show_notes: step.show_notes,
                show_decisions: step.show_decisions,
                show_comments: step.show_comments,
                expected_minutes: step.expected_minutes,
                script: step.script.clone().map(|s| NewScript {
                    program: s.program,
                    args: s.args,
                    timeout_minutes: Some(s.timeout_minutes),
                }),
                clean_room: step.clean_room,
            },
        )?;
        for read in &step.files {
            let added = automation::step_file_add(tx, written.id, &read.name, &read.path)?;
            if let Some(room_path) = read.room_path.as_deref() {
                automation::step_file_update(tx, added.id, None, None, Some(Some(room_path)))?;
            }
        }
        for server in &step.mcp {
            automation::step_mcp_add(tx, written.id, &server.name, &server.command, &server.args, &server.tools)?;
        }
        inputs(tx, AutomationPortOwner::Step, written.id, &step.inputs)?;
        exits(tx, AutomationOwner::Step, written.id, &step.exits)?;
        steps.push(written.id);
    }
    let entry = file.entry_step.map(|at| steps.get(at).copied().ok_or_else(|| no_such("step", at))).transpose()?;
    automation::action_set_entry(tx, action.id, entry)?;
    if file.one_at_a_time {
        automation::action_set_one_at_a_time(tx, action.id, true)?;
    }

    let step_at = |place: usize| steps.get(place).copied().ok_or_else(|| no_such("step", place));
    let on = AutomationPictureOwner::Action;
    for edge in &file.edges {
        automation::edge_add(tx, on, step_at(edge.from)?, Some(&edge.exit), target(edge, step_at)?, edge.max_times)?;
    }
    for wire in &file.wires {
        let end = |place: Option<usize>| place.map_or(Ok(ACTION_BOUNDARY), step_at);
        automation::wire_add(
            tx,
            on,
            end(wire.from)?,
            wire.from_exit.as_deref(),
            &wire.from_port,
            end(wire.to)?,
            &wire.to_port,
        )?;
    }
    automation::action_version_add(tx, action.id)?;
    Ok(Written { id: action.id, steps })
}

/// Declare the inputs one step or the action itself takes, each with its path inside the clean room
/// where the file says one.
fn inputs(tx: &WriteTx<'_>, owner: AutomationPortOwner, owner_id: i64, ports: &[PortFile]) -> Result<()> {
    for port in ports {
        let into = AutomationPortDirection::In;
        let added = automation::port_add(tx, owner, owner_id, into, &port.name, port.kind, port.required)?;
        if let Some(room_path) = port.room_path.as_deref() {
            automation::port_update(tx, added.id, None, None, None, None, None, Some(Some(room_path)), None)?;
        }
    }
    Ok(())
}

/// **Declare the ways out of one step or the action itself**, with what each hands on. The two every
/// box is born with are there already: [`DONE_EXIT`] is taken away where the file leaves it out, and
/// the error one, which nobody can take away, is always there.
fn exits(tx: &WriteTx<'_>, owner: AutomationOwner, owner_id: i64, exits: &[ExitFile]) -> Result<()> {
    if !exits.iter().any(|x| x.name == DONE_EXIT) {
        if let Some(done) = read::automation_exit_by_name(tx.conn(), owner, owner_id, Some(DONE_EXIT))? {
            automation::exit_delete(tx, done.id)?;
        }
    }
    for exit in exits {
        let row = match read::automation_exit_by_name(tx.conn(), owner, owner_id, Some(&exit.name))? {
            Some(born) => born,
            None => automation::exit_add(tx, owner, owner_id, Some(&exit.name))?,
        };
        for port in &exit.outputs {
            let out = AutomationPortDirection::Out;
            // An output Amenbo fills on the error way out is there already, born with it (`AMB-D-1234`).
            let born = read::automation_port_by_name(tx.conn(), AutomationPortOwner::Exit, row.id, out, &port.name)?;
            if born.is_some_and(|p| p.fills.is_some()) {
                continue;
            }
            // The file it rewrites is there already: a step's files and inputs are written before its ways out.
            let rewrites =
                port.rewrites.as_ref().map(|source| rewrite_in(tx, owner, owner_id, &port.name, source)).transpose()?;
            let added =
                automation::port_add(tx, AutomationPortOwner::Exit, row.id, out, &port.name, port.kind, port.required)?;
            if port.place_at.is_some() || port.ext.is_some() || port.room_path.is_some() || rewrites.is_some() {
                let (place_at, ext, room_path) =
                    (port.place_at.as_deref(), port.ext.as_deref(), port.room_path.as_deref());
                let rewrites = Some(rewrites);
                automation::port_update(tx, added.id, None, None, None, Some(place_at), Some(ext), Some(room_path), rewrites)?;
            }
        }
    }
    Ok(())
}

/// **The file of the room the output `output` of `owner_id`'s way out rewrites**, given its id among
/// the inputs and files the step was written with just before. The action's own ways out rewrite none.
fn rewrite_in(
    tx: &WriteTx<'_>,
    owner: AutomationOwner,
    owner_id: i64,
    output: &str,
    source: &RewriteFile,
) -> Result<AutomationRewrite> {
    if owner == AutomationOwner::Action {
        return Err(Error::invalid(format!(
            "the file says output '{output}' of the action's own way out rewrites a file — only an output of a \
             step's way out does"
        )));
    }
    let found = match source {
        RewriteFile::Input(name) => {
            let into = AutomationPortDirection::In;
            read::automation_port_by_name(tx.conn(), AutomationPortOwner::Step, owner_id, into, name)?
                .map(|p| AutomationRewrite::Input(p.id))
        }
        RewriteFile::File(name) => read::automation_step_files_of(tx.conn(), owner_id)?
            .into_iter()
            .find(|f| &f.name == name)
            .map(|f| AutomationRewrite::File(f.id)),
    };
    found.ok_or_else(|| {
        let (what, name) = match source {
            RewriteFile::Input(name) => ("input", name),
            RewriteFile::File(name) => ("file", name),
        };
        Error::invalid(format!(
            "the file says output '{output}' rewrites the {what} '{name}', and the step has no {what} of that name"
        ))
    })
}

/// What an edge does once its way out is taken, its `to` given an id by `box_at`.
fn target(edge: &EdgeFile, box_at: impl Fn(usize) -> Result<i64>) -> Result<EdgeTarget> {
    Ok(match edge.ends {
        AutomationEnds::Go => {
            let to = edge.to.ok_or_else(|| Error::invalid(format!("the line out of '{}' goes nowhere", edge.exit)))?;
            EdgeTarget::Go(box_at(to)?)
        }
        AutomationEnds::Exit => EdgeTarget::Exit(edge.exit_to.clone()),
        AutomationEnds::Done => EdgeTarget::Done,
        AutomationEnds::Halt => EdgeTarget::Halt,
    })
}

/// A wire on an automation's picture joins two placements: there is no action around it to reach.
fn placement_end(place: Option<usize>) -> Result<usize> {
    place.ok_or_else(|| {
        Error::invalid("a wire on an automation joins two placements — the file names an end that is none")
    })
}

/// **The action this build has for a built-in the file names**, refused where it has none or has it at
/// an older version than the file was written at. The one that splits by an axis takes the project's
/// axis of the name the file gives.
fn builtin_action(tx: &WriteTx<'_>, project_id: i64, file: &BuiltinFile) -> Result<AutomationAction> {
    let here = automation_builtin::find(&file.key)
        .ok_or_else(|| Error::invalid(format!("this Amenbo has no built-in '{}'", file.key)))?;
    if file.version > here.version {
        return Err(Error::invalid(format!(
            "the built-in '{}' is at version {} in the file, newer than this Amenbo's {} — update Amenbo \
             before importing it",
            file.key, file.version, here.version
        )));
    }
    if file.key == SPLIT_BY_VALUE.key {
        return value_action(tx, project_id, file);
    }
    if file.key != SPLIT_BY_DIM.key {
        return automation_builtin::action(tx, &file.key);
    }
    let name = file.dimension.as_deref().ok_or_else(|| {
        Error::invalid(format!("the built-in '{}' in the file names no axis to split by", file.key))
    })?;
    let axis = axis_named(tx.conn(), project_id, name)?.ok_or_else(|| {
        Error::invalid(format!(
            "the built-in '{}' splits by '{name}', and this project has no axis called that",
            file.key
        ))
    })?;
    automation_builtin::action_on(tx, &file.key, Some(axis))
}

/// **A new action of the built-in that splits by its input**, in the project imported into: the name the
/// file gives, a way out for each value it lists, saved so a placement stands on what it lists.
fn value_action(tx: &WriteTx<'_>, project_id: i64, file: &BuiltinFile) -> Result<AutomationAction> {
    let name = file.name.as_deref().ok_or_else(|| {
        Error::invalid(format!("the built-in '{}' in the file names no action to make", file.key))
    })?;
    let action = automation_builtin::named_action(tx, &file.key, project_id, name)?;
    for value in &file.exits {
        automation::exit_add(tx, AutomationOwner::Action, action.id, Some(value.as_str()))?;
    }
    automation::action_save(tx, action.id)?;
    read::automation_action(tx.conn(), action.id)?
        .ok_or_else(|| Error::not_found(format!("action '{}' not found", action.id)))
}

/// The project's axis of this name.
fn axis_named(conn: &Connection, project_id: i64, name: &str) -> Result<Option<i64>> {
    for id in read::dimension_ids_in_project(conn, project_id)? {
        if read::dimension(conn, id)?.is_some_and(|d| d.name == name) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// A place in one of the file's lists that the list does not have.
fn no_such(what: &str, place: usize) -> Error {
    Error::invalid(format!("the file names {what} {place}, and holds no {what} there"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AutomationCfgKind, AutomationPortKind, DimensionAppliesTo, DimensionCardinality, DimensionRole};
    use crate::ops::automation_export::export;
    use crate::ops::dimension::{self, NewDimension};
    use crate::ops::test_support::{exit_id, mk_project, with_tx};

    /// An automation written out: it takes a task, looks at it twice with an action a person wrote
    /// handing a value on, and splits by an axis.
    fn written_out(tx: &WriteTx<'_>, project: i64) -> AutomationFile {
        axis(tx, project, "職能", &["技術"]);
        let automation =
            automation::add(tx, project, NewAutomation { name: "1件やりきる".into(), notes: "メモ".into(), failures_to: Some(crate::model::FailuresTo::Human) })
                .expect("add automation");
        let take = automation_builtin::action(tx, "take_task").expect("built-in");
        let entry = automation::placement_add(tx, automation.id, take.id).expect("place the built-in");
        let action =
            automation::action_from_prompt(tx, Some(project), NewStep::new("点検", "見る"), &["直す".to_string()], &[])
                .expect("write the action");
        let (into, out_of, value) =
            (AutomationPortDirection::In, AutomationPortDirection::Out, AutomationPortKind::Value);
        let done = exit_id(tx, AutomationOwner::Action, action.id, None);
        automation::port_add(tx, AutomationPortOwner::Exit, done, out_of, "結果", value, false).expect("output");
        let summary = automation::port_add(tx, AutomationPortOwner::Exit, done, out_of, "まとめ", AutomationPortKind::File, false)
            .expect("a file output");
        automation::port_update(tx, summary.id, None, None, None, Some(Some("docs/summary.md")), Some(Some(".md")), None, None)
            .expect("put back, with an extension");
        automation::port_add(tx, AutomationPortOwner::Action, action.id, into, "前から", value, false).expect("input");
        automation::cfg_add(tx, action.id, "深さ", AutomationCfgKind::Number, false, None).expect("setting");
        automation::action_set_one_at_a_time(tx, action.id, true).expect("one run at a time");
        let reads = action.entry_step_id.expect("an entry step");
        let spec = automation::step_file_add(tx, reads, "仕様", "docs/spec.md").expect("a file to read");
        automation::step_file_add(tx, reads, "メモ", "notes.txt").expect("another file to read");
        automation::step_update(tx, reads, None, None, None, None, None, None, None, None, None, None, None, Some(true))
            .expect("into a clean room");
        automation::step_file_update(tx, spec.id, None, None, Some(Some("ref/spec.md")))
            .expect("its path in the room");
        let point = automation::port_add(tx, AutomationPortOwner::Step, reads, into, "指摘", value, false)
            .expect("an input of the clean-room step");
        automation::port_update(tx, point.id, None, None, None, None, None, Some(Some("in/point.md")), None)
            .expect("its path in the room");
        let finished = exit_id(tx, AutomationOwner::Step, reads, None);
        let as_file = AutomationPortKind::File;
        let patch = automation::port_add(tx, AutomationPortOwner::Exit, finished, out_of, "差分", as_file, false)
            .expect("a file output of the clean-room step");
        let (ext, room_path) = (Some(Some(".diff")), Some(Some("out/change.diff")));
        automation::port_update(tx, patch.id, None, None, None, None, ext, room_path, None).expect("its path in the room");
        let draft = automation::port_add(tx, AutomationPortOwner::Step, reads, into, "下書き", as_file, false)
            .expect("an input of the clean-room step carrying a file");
        automation::port_update(tx, draft.id, None, None, None, None, None, Some(Some("in/draft.md")), None)
            .expect("its path in the room");
        let returned = automation::exit_add(tx, AutomationOwner::Step, reads, Some("差し戻す")).expect("another way out");
        for (exit, name, source) in [
            (finished, "直した下書き", AutomationRewrite::Input(draft.id)),
            (finished, "直した仕様", AutomationRewrite::File(spec.id)),
            (returned.id, "戻す下書き", AutomationRewrite::Input(draft.id)),
        ] {
            let output = automation::port_add(tx, AutomationPortOwner::Exit, exit, out_of, name, as_file, false)
                .expect("a file output rewriting a file of the room");
            automation::port_update(tx, output.id, None, None, None, None, None, None, Some(Some(source)))
                .expect("the file it rewrites");
        }
        automation::step_mcp_add(tx, reads, "lint", "lint-mcp", &["--stdio".to_string()], &["check".to_string()])
            .expect("an MCP server");
        automation::action_version_add(tx, action.id).expect("save the action");

        let first = automation::placement_add(tx, automation.id, action.id).expect("place it");
        let second = automation::placement_add(tx, automation.id, action.id).expect("place it again");
        let axis_id = axis_named(tx.conn(), project, "職能").expect("read").expect("axis");
        let split = automation_builtin::action_on(tx, SPLIT_BY_DIM.key, Some(axis_id)).expect("split");
        let third = automation::placement_add(tx, automation.id, split.id).expect("place the split");
        let on = AutomationPictureOwner::Automation;
        let took = automation_builtin::find("take_task").expect("take_task").exits[0].name;
        automation::edge_add(tx, on, entry.id, Some(took), EdgeTarget::Go(first.id), None).expect("edge");
        automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), Some(3)).expect("edge");
        automation::edge_add(tx, on, second.id, None, EdgeTarget::Go(third.id), None).expect("edge");
        automation::edge_add(tx, on, third.id, Some("技術"), EdgeTarget::Done, None).expect("edge");
        automation::wire_add(tx, on, first.id, None, "結果", second.id, "前から").expect("wire");
        automation::cfg_set(tx, first.id, "深さ", Some("3")).expect("answer");
        let step = action.entry_step_id.expect("an entry step");
        automation::placement_step_set(tx, first.id, step, "claude", Some("opus")).expect("choose");
        let reviewer = NewRole {
            name: "レビュー".into(),
            headcount: Some(2),
            take_order: Some(crate::model::TakeOrder::Due),
            starts_by: None,
            icon: Some("eye".into()),
            entry_placement_id: Some(second.id),
            agent: Some("codex".into()),
            model: Some("gpt-5".into()),
        };
        automation::role_add(tx, automation.id, reviewer).expect("a role");
        let filing = NewRole {
            name: "実装".into(),
            starts_by: Some(crate::model::RoleStart::Trigger),
            ..NewRole::default()
        };
        let filing = automation::role_add(tx, automation.id, filing).expect("a bare role a trigger starts");
        automation::run_limit_set(tx, automation.id, Some(4)).expect("a run limit");
        automation::prioritized_set(tx, automation.id, true).expect("rank the roles");
        automation::role_priority_set(tx, filing.id, 1).expect("the last one defined, ranked at the top");
        automation::version_add(tx, automation.id).expect("save the automation");
        export(tx.conn(), automation.id).expect("export")
    }

    fn axis(tx: &WriteTx<'_>, project: i64, name: &str, values: &[&str]) -> i64 {
        let axis = dimension::add(
            tx,
            project,
            NewDimension {
                name: name.to_string(),
                notes: String::new(),
                cardinality: DimensionCardinality::Single,
                ordered: true,
                role: DimensionRole::None,
                show_on_card: false,
                required: false,
                applies_to: DimensionAppliesTo::Both,
                sequential: false,
                slug: None,
            },
        )
        .expect("axis")
        .id;
        for value in values {
            dimension::value_add(tx, axis, value, None).expect("value");
        }
        axis
    }

    /// What the file's first action holds on its entry step for each file to read, input and output:
    /// its name, and its path inside the clean room.
    fn room_paths_of(file: &AutomationFile) -> Vec<(&str, Option<&str>)> {
        let step = &file.actions[0].steps[0];
        let files = step.files.iter().map(|f| (f.name.as_str(), f.room_path.as_deref()));
        let outputs = step.exits.iter().flat_map(|x| &x.outputs);
        let ports = step.inputs.iter().chain(outputs).map(|p| (p.name.as_str(), p.room_path.as_deref()));
        files.chain(ports).collect()
    }

    fn count(tx: &WriteTx<'_>, table: &str) -> i64 {
        tx.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).expect("count")
    }

    /// **What is read in is new, and writes back out as the file it came from**: the actions saved and
    /// the automation not, in another project with an axis of the same name.
    #[test]
    fn a_file_comes_in_as_new_and_writes_back_out_the_same() {
        with_tx(|tx| {
            let from = mk_project(tx, "amenbo");
            let file = written_out(tx, from);
            let reads: Vec<(&str, &str)> =
                file.actions[0].steps[0].files.iter().map(|f| (f.name.as_str(), f.path.as_str())).collect();
            assert_eq!(reads, [("仕様", "docs/spec.md"), ("メモ", "notes.txt")], "the files to read go out");
            let servers: Vec<(&str, &str, Vec<String>, Vec<String>)> = file.actions[0].steps[0]
                .mcp
                .iter()
                .map(|m| (m.name.as_str(), m.command.as_str(), m.args.clone(), m.tools.clone()))
                .collect();
            assert_eq!(
                servers,
                [("lint", "lint-mcp", vec!["--stdio".to_string()], vec!["check".to_string()])],
                "the MCP servers go out"
            );
            let done = file.actions[0].exits.iter().find(|x| x.name == DONE_EXIT).expect("the done way out");
            let outs: Vec<(&str, Option<&str>, Option<&str>)> = done
                .outputs
                .iter()
                .map(|p| (p.name.as_str(), p.place_at.as_deref(), p.ext.as_deref()))
                .collect();
            assert_eq!(
                outs,
                [("結果", None, None), ("まとめ", Some("docs/summary.md"), Some(".md"))],
                "where a file output is put back and its extension go out"
            );
            let text = serde_json::to_string(&file).expect("serialize");
            assert!(!text.contains("\"place_at\":null"), "a port that says none leaves them out");
            assert!(!text.contains("\"optional\""), "a file to read goes out without saying whether it is optional");
            assert_eq!(
                room_paths_of(&file),
                [
                    ("仕様", Some("ref/spec.md")),
                    ("メモ", None),
                    ("指摘", Some("in/point.md")),
                    ("下書き", Some("in/draft.md")),
                    ("差分", Some("out/change.diff")),
                    ("直した下書き", None),
                    ("直した仕様", None),
                    ("戻す下書き", None),
                ],
                "the paths inside the clean room go out"
            );
            assert!(!text.contains("\"room_path\":null"), "a file or port that says none leaves it out");

            let into = mk_project(tx, "別のPJ");
            axis(tx, into, "職能", &["技術"]);
            let actions_before = count(tx, "automation_action");
            let roles_before = count(tx, "automation_role");
            let imported = import(tx, into, &parse(&text).expect("parse")).expect("import");
            assert_eq!(count(tx, "automation_role"), roles_before + 3, "the roles come in as new, the one it was born with among them");
            let roles = read::automation_roles_of(tx.conn(), imported.id).expect("roles");
            let headcounts: Vec<(&str, u32)> = roles.iter().map(|r| (r.name.as_str(), r.headcount)).collect();
            assert_eq!(
                headcounts,
                [("1件やりきるの係", 1), ("レビュー", 2), ("実装", 1)],
                "each role comes in with its headcount"
            );
            let orders: Vec<(&str, crate::model::TakeOrder)> =
                roles.iter().map(|r| (r.name.as_str(), r.take_order)).collect();
            assert_eq!(
                orders,
                [
                    ("1件やりきるの係", crate::model::TakeOrder::Priority),
                    ("レビュー", crate::model::TakeOrder::Due),
                    ("実装", crate::model::TakeOrder::Priority),
                ],
                "each role comes in with the order it takes its tasks in"
            );
            let starts: Vec<(&str, crate::model::RoleStart)> =
                roles.iter().map(|r| (r.name.as_str(), r.starts_by)).collect();
            assert_eq!(
                starts,
                [
                    ("1件やりきるの係", crate::model::RoleStart::Task),
                    ("レビュー", crate::model::RoleStart::Task),
                    ("実装", crate::model::RoleStart::Trigger),
                ],
                "each role comes in starting the way it did"
            );
            assert_eq!((imported.project_id, imported.name.as_str()), (into, "1件やりきる"));
            assert_eq!(imported.run_limit, Some(4), "the run limit comes in");
            assert!(imported.prioritized, "the roles come in ranked");
            let ranking: Vec<(&str, Option<u32>)> = roles.iter().map(|r| (r.name.as_str(), r.priority)).collect();
            assert_eq!(
                ranking,
                [("1件やりきるの係", Some(2)), ("レビュー", Some(3)), ("実装", Some(1))],
                "each role comes in at its place in the ranking, apart from the order they are defined in"
            );
            assert!(read::automation_version_latest(tx.conn(), imported.id).expect("read").is_none(), "not saved");
            assert!(automation::unsaved(tx.conn(), imported.id).expect("unsaved"), "left being written");

            let placements = read::automation_placement_ids(tx.conn(), imported.id).expect("placements");
            let written = read::automation_placement(tx.conn(), placements[1]).expect("read").expect("row");
            let action = read::automation_action(tx.conn(), written.action_id).expect("read").expect("action");
            assert_eq!((action.project_id, action.draft, written.version), (Some(into), false, Some(1)));
            let saved = read::automation_action_version(tx.conn(), action.id, 1).expect("read").expect("version 1");
            assert!(action.one_at_a_time && saved.one_at_a_time, "one run at a time comes in, saved");
            assert_eq!(count(tx, "automation_action"), actions_before + 2, "one written, one split on the new axis");

            let step = action.entry_step_id.expect("an entry step");
            let files: Vec<(String, Option<String>)> = read::automation_step_files_of(tx.conn(), step)
                .expect("files")
                .into_iter()
                .map(|f| (f.name, f.room_path))
                .collect();
            assert_eq!(
                files,
                [("仕様".to_string(), Some("ref/spec.md".to_string())), ("メモ".to_string(), None)],
                "a file to read comes in with its path in the room"
            );

            automation::version_add(tx, imported.id).expect("save it");
            let back = export(tx.conn(), imported.id).expect("export again");
            assert_eq!(
                serde_json::to_value(&back).expect("json"),
                serde_json::to_value(&file).expect("json"),
                "the same file"
            );
        });
    }

    /// **A file written before clean-room steps said where their files go in the room still comes in**,
    /// its files and ports with no path, as the steps saved before then have none.
    #[test]
    fn a_file_without_paths_in_the_room_comes_in_without_them() {
        with_tx(|tx| {
            let from = mk_project(tx, "amenbo");
            let file = written_out(tx, from);
            let mut text = serde_json::to_string(&file).expect("serialize");
            for path in ["ref/spec.md", "in/point.md", "in/draft.md", "out/change.diff"] {
                text = text.replace(&format!(",\"room_path\":\"{path}\""), "");
            }
            assert!(!text.contains("room_path"), "a file from before paths in the room");
            let older = parse(&text).expect("parse");
            assert!(room_paths_of(&older).iter().all(|(_, path)| path.is_none()), "every path reads as none");

            let into = mk_project(tx, "別のPJ");
            axis(tx, into, "職能", &["技術"]);
            let imported = import(tx, into, &older).expect("import");
            let placements = read::automation_placement_ids(tx.conn(), imported.id).expect("placements");
            let written = read::automation_placement(tx.conn(), placements[1]).expect("read").expect("row");
            let action = read::automation_action(tx.conn(), written.action_id).expect("read").expect("action");
            let step = action.entry_step_id.expect("an entry step");
            let files = read::automation_step_files_of(tx.conn(), step).expect("files");
            assert!(files.iter().all(|f| f.room_path.is_none()), "the files to read come in without a path");
            automation::version_add(tx, imported.id).expect("save it");
            let back = export(tx.conn(), imported.id).expect("export again");
            assert_eq!(
                serde_json::to_value(&back).expect("json"),
                serde_json::to_value(&older).expect("json"),
                "the same file, still without paths"
            );
        });
    }

    /// **The file of the room an output rewrites goes out by its name, and comes in as that file again**:
    /// an input and a file the step is handed are told apart, outputs of different ways out may name the
    /// same one, and an output that rewrites nothing says nothing.
    #[test]
    fn the_file_an_output_rewrites_goes_out_by_name_and_comes_back_in() {
        with_tx(|tx| {
            let from = mk_project(tx, "amenbo");
            let file = written_out(tx, from);
            let value = serde_json::to_value(&file).expect("json");
            let rewrites: Vec<(String, serde_json::Value)> = value["actions"][0]["steps"][0]["exits"]
                .as_array()
                .expect("ways out")
                .iter()
                .flat_map(|x| x["outputs"].as_array().expect("outputs").iter())
                .map(|p| (p["name"].as_str().expect("a name").to_string(), p.get("rewrites").cloned().unwrap_or_default()))
                .collect();
            assert_eq!(
                rewrites,
                [
                    ("差分".to_string(), serde_json::Value::Null),
                    ("直した下書き".to_string(), serde_json::json!({ "input": "下書き" })),
                    ("直した仕様".to_string(), serde_json::json!({ "file": "仕様" })),
                    ("戻す下書き".to_string(), serde_json::json!({ "input": "下書き" })),
                ],
                "each by its kind and name, and none on an output that rewrites nothing"
            );

            let into = mk_project(tx, "別のPJ");
            axis(tx, into, "職能", &["技術"]);
            let imported = import(tx, into, &file).expect("import");
            let placements = read::automation_placement_ids(tx.conn(), imported.id).expect("placements");
            let written = read::automation_placement(tx.conn(), placements[1]).expect("read").expect("row");
            let action = read::automation_action(tx.conn(), written.action_id).expect("read").expect("action");
            let step = action.entry_step_id.expect("an entry step");
            let (into_dir, out_of) = (AutomationPortDirection::In, AutomationPortDirection::Out);
            let draft = read::automation_port_by_name(tx.conn(), AutomationPortOwner::Step, step, into_dir, "下書き")
                .expect("read")
                .expect("the input came in");
            let spec = read::automation_step_files_of(tx.conn(), step)
                .expect("files")
                .into_iter()
                .find(|f| f.name == "仕様")
                .expect("the file came in");
            let came: Vec<(String, Option<AutomationRewrite>)> =
                read::automation_exits_of(tx.conn(), AutomationOwner::Step, step)
                    .expect("ways out")
                    .into_iter()
                    .flat_map(|x| {
                        read::automation_ports_of(tx.conn(), AutomationPortOwner::Exit, x.id, out_of).expect("outputs")
                    })
                    .filter(|p| p.fills.is_none())
                    .map(|p| (p.name, p.rewrites))
                    .collect();
            assert_eq!(
                came,
                [
                    ("差分".to_string(), None),
                    ("直した下書き".to_string(), Some(AutomationRewrite::Input(draft.id))),
                    ("直した仕様".to_string(), Some(AutomationRewrite::File(spec.id))),
                    ("戻す下書き".to_string(), Some(AutomationRewrite::Input(draft.id))),
                ],
                "each names the file of the new step's room"
            );

            let mut older = value.clone();
            for exit in older["actions"][0]["steps"][0]["exits"].as_array_mut().expect("ways out") {
                for output in exit["outputs"].as_array_mut().expect("outputs") {
                    output.as_object_mut().expect("an output").remove("rewrites");
                }
            }
            let older = parse(&older.to_string()).expect("a file from before outputs rewrote a file");
            let imported = import(tx, into, &older).expect("import the older file");
            automation::version_add(tx, imported.id).expect("save it");
            let back = serde_json::to_string(&export(tx.conn(), imported.id).expect("export again")).expect("json");
            assert!(!back.contains("\"rewrites\""), "an older file comes in rewriting nothing");
        });
    }

    /// **A file written while a step's files could be optional still comes in**, the word read past, and
    /// writes back out without it.
    #[test]
    fn a_file_that_says_a_file_to_read_is_optional_still_comes_in() {
        with_tx(|tx| {
            let from = mk_project(tx, "amenbo");
            let file = written_out(tx, from);
            let text = serde_json::to_string(&file).expect("serialize");
            let older = text.replace("\"path\":\"notes.txt\"", "\"path\":\"notes.txt\",\"optional\":true");
            assert!(older.contains("\"optional\":true"), "a file from when files to read could be optional");
            let older = parse(&older).expect("parse");

            let into = mk_project(tx, "別のPJ");
            axis(tx, into, "職能", &["技術"]);
            let imported = import(tx, into, &older).expect("import");
            let placements = read::automation_placement_ids(tx.conn(), imported.id).expect("placements");
            let written = read::automation_placement(tx.conn(), placements[1]).expect("read").expect("row");
            let action = read::automation_action(tx.conn(), written.action_id).expect("read").expect("action");
            let step = action.entry_step_id.expect("an entry step");
            let files = read::automation_step_files_of(tx.conn(), step).expect("files");
            assert_eq!(files.len(), 2, "both files to read come in");
            automation::version_add(tx, imported.id).expect("save it");
            let back = export(tx.conn(), imported.id).expect("export again");
            assert!(!serde_json::to_string(&back).expect("json").contains("\"optional\""), "written back out without it");
            assert_eq!(
                serde_json::to_value(&back).expect("json"),
                serde_json::to_value(&file).expect("json"),
                "the same file as one written now"
            );
        });
    }

    /// **A file of another format, a built-in newer than this build, an axis the project lacks and one a
    /// task can hold several values of are refused** — and the caller's transaction takes back what was
    /// written before the refusal.
    #[test]
    fn what_cannot_be_read_in_is_refused() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let file = written_out(tx, project);
            assert!(matches!(parse("{"), Err(Error::Invalid(_))), "not JSON");

            let mut older = serde_json::to_value(&file).expect("json");
            older["actions"][0].as_object_mut().expect("an action").remove("one_at_a_time");
            let older = parse(&older.to_string()).expect("a file from before one_at_a_time");
            assert!(!older.actions[0].one_at_a_time, "an older file reads as off");
            let mut roleless = serde_json::to_value(&file).expect("json");
            roleless.as_object_mut().expect("a file").remove("roles");
            assert!(parse(&roleless.to_string()).expect("a file from before roles").roles.is_empty());
            let mut uncounted = serde_json::to_value(&file).expect("json");
            uncounted["roles"][0].as_object_mut().expect("a role").remove("headcount");
            let uncounted = parse(&uncounted.to_string()).expect("a file from before headcounts");
            assert_eq!(uncounted.roles[0].headcount, crate::model::DEFAULT_ROLE_HEADCOUNT, "an older file reads as one");
            let mut unordered = serde_json::to_value(&file).expect("json");
            unordered["roles"][0].as_object_mut().expect("a role").remove("take_order");
            let unordered = parse(&unordered.to_string()).expect("a file from before orders");
            assert_eq!(unordered.roles[0].take_order, crate::model::TakeOrder::Priority, "an older file takes by priority");
            let mut misordered = serde_json::to_value(&file).expect("json");
            misordered["roles"][0]["take_order"] = serde_json::json!("title");
            assert!(parse(&misordered.to_string()).is_err(), "an order that is none of the four is refused");
            let mut unstarted = serde_json::to_value(&file).expect("json");
            for role in unstarted["roles"].as_array_mut().expect("roles") {
                role.as_object_mut().expect("a role").remove("starts_by");
            }
            let unstarted = parse(&unstarted.to_string()).expect("a file from before roles had a way of starting");
            assert!(
                unstarted.roles.iter().all(|r| r.starts_by == crate::model::RoleStart::Task),
                "an older file starts every role by a task"
            );
            let mut misstarted = serde_json::to_value(&file).expect("json");
            misstarted["roles"][0]["starts_by"] = serde_json::json!("hand");
            assert!(parse(&misstarted.to_string()).is_err(), "a way of starting that is neither is refused");

            let mut unlimited = serde_json::to_value(&file).expect("json");
            unlimited.as_object_mut().expect("a file").remove("run_limit");
            let unlimited = parse(&unlimited.to_string()).expect("a file from before run limits");
            assert_eq!(unlimited.run_limit, None, "an older file reads as no limit");

            let mut unranked = serde_json::to_value(&file).expect("json");
            unranked.as_object_mut().expect("a file").remove("prioritized");
            for role in unranked["roles"].as_array_mut().expect("roles") {
                role.as_object_mut().expect("a role").remove("priority");
            }
            let unranked = parse(&unranked.to_string()).expect("a file from before rankings");
            assert!(!unranked.prioritized && unranked.roles.iter().all(|r| r.priority.is_none()), "an older file reads as unranked");
            let came = import(tx, project, &unranked).expect("an unranked file comes in");
            assert!(!came.prioritized);
            let roles = read::automation_roles_of(tx.conn(), came.id).expect("roles");
            assert!(roles.iter().all(|r| r.priority.is_none()), "no role is numbered");
            let mut gapped = file.clone();
            for (role, n) in gapped.roles.iter_mut().zip([5, 9, 2]) {
                role.priority = Some(n);
            }
            let came = import(tx, project, &gapped).expect("a ranking with gaps comes in");
            let roles = read::automation_roles_of(tx.conn(), came.id).expect("roles");
            let ranking: Vec<Option<u32>> = roles.iter().map(|r| r.priority).collect();
            assert_eq!(ranking, [Some(2), Some(3), Some(1)], "the gaps are closed up");
            let mut halfway = file.clone();
            halfway.roles[1].priority = None;
            assert!(matches!(import(tx, project, &halfway), Err(Error::Invalid(_))), "only some roles numbered");
            let mut shared = file.clone();
            shared.roles[1].priority = shared.roles[0].priority;
            assert!(matches!(import(tx, project, &shared), Err(Error::Invalid(_))), "two roles at one place");

            for limit in [0, crate::model::MAX_RUN_LIMIT + 1] {
                let limited = AutomationFile { run_limit: Some(limit), ..file.clone() };
                assert!(matches!(import(tx, project, &limited), Err(Error::Invalid(_))), "a run limit of {limit}");
            }
            for headcount in [0, crate::model::MAX_ROLE_HEADCOUNT + 1] {
                let mut counted = file.clone();
                counted.roles[0].headcount = headcount;
                assert!(matches!(import(tx, project, &counted), Err(Error::Invalid(_))), "a headcount of {headcount}");
            }

            for source in [
                RewriteFile::Input("無い".into()),
                RewriteFile::File("無い".into()),
                RewriteFile::File("下書き".into()),
                RewriteFile::Input("仕様".into()),
                RewriteFile::Input("指摘".into()),
            ] {
                let mut unnamed = file.clone();
                let output = unnamed.actions[0].steps[0]
                    .exits
                    .iter_mut()
                    .flat_map(|x| x.outputs.iter_mut())
                    .find(|p| p.name == "直した下書き")
                    .expect("the output");
                output.rewrites = Some(source.clone());
                assert!(matches!(import(tx, project, &unnamed), Err(Error::Invalid(_))), "rewriting {source:?}");
            }
            let mut on_the_action = file.clone();
            let done = on_the_action.actions[0].exits.iter_mut().find(|x| x.name == DONE_EXIT).expect("done");
            done.outputs[1].rewrites = Some(RewriteFile::Input("前から".into()));
            assert!(
                matches!(import(tx, project, &on_the_action), Err(Error::Invalid(_))),
                "an output of the action's own way out rewrites nothing"
            );

            let other = AutomationFile { format: "amenbo-automation/v0".into(), ..file.clone() };
            assert!(matches!(import(tx, project, &other), Err(Error::Invalid(_))), "another format");

            let mut newer = file.clone();
            if let StandsOn::Builtin(b) = &mut newer.placements[0].stands_on {
                b.version += 1;
            }
            assert!(matches!(import(tx, project, &newer), Err(Error::Invalid(_))), "a newer built-in");

            let elsewhere = mk_project(tx, "軸の無いPJ");
            assert!(matches!(import(tx, elsewhere, &file), Err(Error::Invalid(_))), "no axis of that name");

            let several = mk_project(tx, "複数値の軸のPJ");
            let tags = axis(tx, several, "職能", &["技術"]);
            dimension::update(tx, tags, None, None, Some(DimensionCardinality::Multi), None, None, None, None, None, None, None)
                .expect("several values");
            assert!(matches!(import(tx, several, &file), Err(Error::Invalid(_))), "an axis a task holds several values of");
        });
    }

    /// **A built-in placed at an older version stands on this build's**, and a line on a way out that
    /// version does not declare is left out.
    #[test]
    fn an_older_built_in_stands_on_this_builds_version() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let mut file = written_out(tx, project);
            if let StandsOn::Builtin(b) = &mut file.placements[0].stands_on {
                b.version = 0;
            }
            file.edges[3].exit = "昔の出口".into();
            let imported = import(tx, project, &file).expect("import");
            let first = read::automation_placement_ids(tx.conn(), imported.id).expect("placements")[0];
            let placed = read::automation_placement(tx.conn(), first).expect("read").expect("row");
            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            assert_eq!(placed.action_id, take.id, "this build's version");
            let edges = read::automation_edges_of(tx.conn(), AutomationPictureOwner::Automation, imported.id)
                .expect("edges");
            assert_eq!(edges.len(), 3, "the line on a way out the split does not have is left out");
        });
    }

    /// **A file of the older shape names an entry for the whole automation, and it comes in as where the
    /// first role starts** — where it takes a task and no role in the file starts anywhere.
    #[test]
    fn an_older_files_entry_comes_in_as_where_the_first_role_starts() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let file = written_out(tx, project);
            let older = |entry: usize, roles: Option<Vec<crate::ops::automation_export::RoleFile>>| {
                let mut value = serde_json::to_value(&file).expect("json");
                value["entry"] = serde_json::json!(entry);
                match roles {
                    Some(roles) => value["roles"] = serde_json::to_value(roles).expect("roles"),
                    None => {
                        value.as_object_mut().expect("a file").remove("roles");
                    }
                }
                parse(&value.to_string()).expect("a file of the older shape")
            };
            let starts = |imported: &Automation| -> Vec<Option<i64>> {
                let roles = read::automation_roles_of(tx.conn(), imported.id).expect("roles");
                roles.iter().map(|r| r.entry_placement_id).collect()
            };
            let placement = |imported: &Automation, place: usize| {
                read::automation_placement_ids(tx.conn(), imported.id).expect("placements")[place]
            };
            let starting_nowhere: Vec<_> = file
                .roles
                .iter()
                .cloned()
                .map(|r| crate::ops::automation_export::RoleFile { entry: None, ..r })
                .collect();

            let imported = import(tx, project, &older(0, Some(starting_nowhere.clone()))).expect("import");
            assert_eq!(starts(&imported), [Some(placement(&imported, 0)), None, None], "the first role starts there");

            let imported = import(tx, project, &older(0, None)).expect("import a file from before roles");
            assert_eq!(starts(&imported), [Some(placement(&imported, 0))], "the role it is born with starts there");

            let imported = import(tx, project, &older(0, Some(file.roles.clone()))).expect("import");
            assert_eq!(
                starts(&imported),
                [None, Some(placement(&imported, 2)), None],
                "the roles already say where they start"
            );

            let imported = import(tx, project, &older(1, Some(starting_nowhere.clone()))).expect("import");
            assert_eq!(starts(&imported), [None, None, None], "a role cannot start at what does not take a task");

            let beyond = older(99, Some(starting_nowhere));
            assert!(matches!(import(tx, project, &beyond), Err(Error::Invalid(_))), "no placement 99");

            let rewritten = serde_json::to_value(older(0, None)).expect("json");
            assert!(rewritten.get("entry").is_none(), "the entry is read, never written: {rewritten}");
        });
    }

    /// **The split by its input goes out with its name and its values, and comes in as a new action of
    /// the project imported into**, saved with those values as its ways out, with the lines hung on them
    /// drawn again (`AMB-D-1234`).
    #[test]
    fn the_split_by_input_goes_out_with_its_values_and_comes_in_as_a_new_action() {
        use crate::ops::automation_builtin_split::{SPLIT_BY_VALUE, UNMATCHED};
        with_tx(|tx| {
            let from = mk_project(tx, "amenbo");
            let automation = automation::add(
                tx,
                from,
                NewAutomation { name: "判定".into(), notes: String::new(), failures_to: Some(crate::model::FailuresTo::Human) },
            )
            .expect("automation");
            let take = automation_builtin::action(tx, TAKE_TASK.key).expect("take_task");
            let entry = automation::placement_add(tx, automation.id, take.id).expect("place the take");
            let split = automation_builtin::named_action(tx, SPLIT_BY_VALUE.key, from, "判定で分岐する").expect("make");
            for value in ["合格", "要修正"] {
                automation::exit_add(tx, AutomationOwner::Action, split.id, Some(value)).expect("a value");
            }
            automation::action_save(tx, split.id).expect("save the values");
            let placed = automation::placement_add(tx, automation.id, split.id).expect("place the split");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, entry.id, Some(TAKE_TASK.exits[0].name), EdgeTarget::Go(placed.id), None)
                .expect("take, then split");
            automation::edge_add(tx, on, placed.id, Some("要修正"), EdgeTarget::Halt, None).expect("a value's line");
            automation::edge_add(tx, on, placed.id, Some(UNMATCHED), EdgeTarget::Done, None).expect("the other's");
            automation::version_add(tx, automation.id).expect("save the automation");

            let file = export(tx.conn(), automation.id).expect("export");
            let StandsOn::Builtin(written) = &file.placements[1].stands_on else {
                panic!("the split is a built-in");
            };
            assert_eq!(written.key, SPLIT_BY_VALUE.key);
            assert_eq!(written.name.as_deref(), Some("判定で分岐する"));
            assert_eq!(written.exits, ["合格", "要修正"], "the values, without the ways out Amenbo puts on it");
            let take_written = serde_json::to_value(&file.placements[0].stands_on).expect("json");
            assert!(take_written["builtin"].get("exits").is_none(), "no values on any other built-in: {take_written}");

            let into = mk_project(tx, "other");
            let imported = import(tx, into, &file).expect("import");
            let placements = read::automation_placements_of(tx.conn(), imported.id).expect("placements");
            let came = read::automation_action(tx.conn(), placements[1].action_id).expect("read").expect("the action");
            assert_ne!(came.id, split.id, "a new action, not the one written out");
            assert_eq!((came.builtin.as_deref(), came.project_id, came.name.as_str()), (Some(SPLIT_BY_VALUE.key), Some(into), "判定で分岐する"));
            let ways: Vec<String> = read::automation_exits_of(tx.conn(), AutomationOwner::Action, came.id)
                .expect("exits")
                .into_iter()
                .map(|e| e.name)
                .filter(|n| n != crate::model::ERROR_EXIT)
                .collect();
            assert_eq!(ways, ["合格", "要修正", UNMATCHED]);
            assert!(!automation::action_unsaved(tx.conn(), came.id).expect("read"), "saved");
            let latest = read::automation_action_version_latest(tx.conn(), came.id).expect("read").map(|v| v.version);
            assert_eq!(placements[1].version, latest, "the placement stands on what the file lists");

            automation::version_add(tx, imported.id).expect("save it");
            let back = export(tx.conn(), imported.id).expect("export it again");
            assert_eq!(serde_json::to_value(&back.placements).expect("json"), serde_json::to_value(&file.placements).expect("json"));
            assert_eq!(serde_json::to_value(&back.edges).expect("json"), serde_json::to_value(&file.edges).expect("json"));
        });
    }
}
