//! **One automation written out as one file** — its newest saved version, with the actions it places,
//! so that the file stands on its own on another store.
//!
//! **No id is written.** Ids are this store's; on another one they name nothing, or the wrong thing. A
//! placement, an action and a step are named by where they stand in their list, and a way out, a port
//! and a setting by their name, which is unique on the box that declares it. So is a file a step is
//! handed, and the file of the clean room an output rewrites names its input or file by name and kind.
//!
//! **What is saved, not what is being written.** The automation is read off its newest saved version, and
//! each action a person wrote off the saved version its placement stands on. An automation nobody has
//! saved, and a placement on an action nobody has saved, are refused.
//!
//! **A built-in is named, not written out.** Its rows are Amenbo's own definition, so the file carries its
//! key and the version it was placed at — and, for the one that splits by an axis, the axis's name.

use std::collections::BTreeMap;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{
    AutomationCfgKind, AutomationEnds, AutomationExit, AutomationOwner, AutomationPort,
    AutomationPortDirection, AutomationPortKind, AutomationPortOwner, AutomationRewrite, AutomationStepFile,
    StepScript, ACTION_BOUNDARY, ERROR_EXIT,
};
use crate::ops::automation::{ActionDef, Picture};
use crate::ops::automation_builtin_split::{SPLIT_BY_VALUE, UNMATCHED};
use crate::store_engine::read;

/// What the file says it is, and which shape of it — the number moves when the shape does.
pub const FORMAT: &str = "amenbo-automation/v1";

/// **One automation, written out.**
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationFile {
    /// [`FORMAT`].
    pub format: String,
    /// The Amenbo that wrote it.
    pub amenbo_version: String,
    pub name: String,
    pub notes: String,
    /// **The placement a run opened first, in a file written before each role started its own runs** —
    /// by its place in `placements`. It is read and never written: an import turns it into a role's start
    /// ([`crate::ops::automation_import`]), and a file written since carries only the roles' starts.
    #[serde(default, skip_serializing)]
    pub entry: Option<usize>,
    pub placements: Vec<PlacementFile>,
    pub edges: Vec<EdgeFile>,
    pub wires: Vec<WireFile>,
    /// The actions a person wrote that the placements stand on, each once per version placed.
    pub actions: Vec<ActionFile>,
    /// The roles defined in the automation, in the order they are defined in. A file written before
    /// roles were carried reads as none.
    #[serde(default)]
    pub roles: Vec<RoleFile>,
    /// The most runs that go at once across the roles ([`crate::model::Automation::run_limit`]), `None`
    /// for no limit. A file written before run limits were carried reads as no limit; the import checks
    /// it as any other run limit written.
    #[serde(default)]
    pub run_limit: Option<u32>,
    /// Whether the roles are ranked ([`crate::model::Automation::prioritized`]); the ranking is on
    /// each role ([`RoleFile::priority`]). A file written before rankings were carried reads as
    /// unranked.
    #[serde(default)]
    pub prioritized: bool,
}

/// **One role defined in the automation.** Taken in as a new role, never matched to one already there
/// by its name (`AMB-D-1033`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoleFile {
    pub name: String,
    /// How many are in it. A file written before headcounts were carried reads as
    /// [`crate::model::DEFAULT_ROLE_HEADCOUNT`]; the import checks it as any other headcount written.
    #[serde(default = "crate::model::default_role_headcount")]
    pub headcount: u32,
    /// The order it takes its tasks in. A file written before orders were carried reads as
    /// [`crate::model::TakeOrder::Priority`]; a word that is none of the four is refused as the file
    /// is read.
    #[serde(default)]
    pub take_order: crate::model::TakeOrder,
    /// How its round starts. A file written before roles had a way of starting reads as
    /// [`crate::model::RoleStart::Task`], the only way a role started then; a word that is neither is
    /// refused as the file is read.
    #[serde(default)]
    pub starts_by: crate::model::RoleStart,
    pub icon: Option<String>,
    /// The placement its round starts at, by its place in `placements`.
    pub entry: Option<usize>,
    pub agent: Option<String>,
    pub model: Option<String>,
    /// Its place in the ranking of the roles ([`crate::model::AutomationRole::priority`]), 1 the top,
    /// or `None` where the roles are not numbered. A file written before rankings were carried reads as
    /// none numbered; the import refuses a file that numbers only some of its roles, or two the same.
    #[serde(default)]
    pub priority: Option<u32>,
}

/// **One placement**: what it stands on, the answers written for its settings and who carries out each
/// of its steps.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlacementFile {
    pub stands_on: StandsOn,
    pub settings: Vec<AnswerFile>,
    pub agents: Vec<AgentFile>,
}

/// What a placement stands on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandsOn {
    /// An action in the file, by its place in `actions`.
    Action(usize),
    Builtin(BuiltinFile),
}

/// **A built-in, by its key and the version it was placed at.**
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BuiltinFile {
    pub key: String,
    pub version: i64,
    /// The axis it splits by, by name, for the built-in whose ways out are an axis's values; `None` on
    /// every other one, and on one whose axis has been deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    /// **The action's name, for the built-in whose ways out a person writes** — the split by its input,
    /// one action of which is made per list of values (`AMB-D-1234`). `None` on every other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// **The values it splits by, as its ways out**, in their order, for the same built-in — neither the
    /// error way out nor the one for a value that matches none, which Amenbo puts on it itself. Empty on
    /// every other one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<String>,
}

/// The answer written for one setting where it is placed, as JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnswerFile {
    pub name: String,
    pub value: Option<serde_json::Value>,
}

/// Who carries out one step of a placement, the step by its place in its action's `steps`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentFile {
    pub step: usize,
    pub agent: String,
    pub model: Option<String>,
}

/// **What happens after one box leaves by one way out.** `from` and `to` are places in the picture's
/// list — the placements on an automation, the steps inside an action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EdgeFile {
    pub from: usize,
    pub exit: String,
    pub ends: AutomationEnds,
    /// Where it goes, for `ends = go`.
    pub to: Option<usize>,
    /// The way out of the action the run leaves by, for `ends = exit`.
    pub exit_to: Option<String>,
    pub max_times: Option<i64>,
}

/// **What is handed from one box to the next.** Inside an action, `None` at either end is the action
/// itself: out of it comes an input it declares, into it goes an output on its way out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireFile {
    pub from: Option<usize>,
    /// The way out the wire leaves by — `None` out of the action itself.
    pub from_exit: Option<String>,
    pub from_port: String,
    pub to: Option<usize>,
    pub to_port: String,
}

/// **One action a person wrote**, as the version placed holds it. Its name and note are the action's
/// own, which no version holds.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionFile {
    pub name: String,
    pub note: String,
    /// Held by the device and reachable from every project, rather than by the automation's project.
    pub global: bool,
    /// The step it opens first, by its place in `steps`.
    pub entry_step: Option<usize>,
    /// One run at a time may be inside it. A file written before this was carried reads as off.
    #[serde(default)]
    pub one_at_a_time: bool,
    pub settings: Vec<SettingFile>,
    pub inputs: Vec<PortFile>,
    pub exits: Vec<ExitFile>,
    pub steps: Vec<StepFile>,
    pub edges: Vec<EdgeFile>,
    pub wires: Vec<WireFile>,
}

/// A setting an action declares.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SettingFile {
    pub name: String,
    pub kind: AutomationCfgKind,
    pub required: bool,
    /// The choices, for `kind = choice`.
    pub options: Option<serde_json::Value>,
}

/// An input, or an output on a way out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortFile {
    pub name: String,
    pub kind: AutomationPortKind,
    pub required: bool,
    /// Where a file output's file is put back, relative to the step's working folder. Left out where it
    /// says none, and on a file an older build wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place_at: Option<String>,
    /// The extension a file output's file is named with. Left out where it says none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    /// Where a clean-room step's input or file output is put inside the room's temporary folder. Left
    /// out where it says none, on a step not run in a clean room, and on a file an older build wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
    /// The file of the clean room a clean-room step's file output rewrites in place, by its name: an
    /// input of the step, or a file it is handed. Such an output says no `room_path` of its own. Left
    /// out where it rewrites none, on a step not run in a clean room, and on a file an older build wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<RewriteFile>,
}

/// **The file of the clean room an output rewrites**, by its name. An input and a file a step is handed
/// are named apart, and the two may share a name, so which of the two it is is written too:
/// `{"input": "draft"}` or `{"file": "spec"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewriteFile {
    /// An input of the step, carrying a file.
    Input(String),
    /// A file the step is handed.
    File(String),
}

/// A way out, with what it hands on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExitFile {
    pub name: String,
    pub outputs: Vec<PortFile>,
}

/// One step inside an action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepFile {
    pub name: String,
    pub prompt: String,
    pub script: Option<StepScript>,
    pub interactive: bool,
    pub work_dir_ref: Option<String>,
    pub report_to_task: bool,
    pub show_history: bool,
    pub show_notes: bool,
    pub show_decisions: bool,
    pub show_comments: bool,
    /// How long the step is expected to take, in minutes, or `None` for the default. A file written
    /// before steps said this has none, and reads as the default.
    #[serde(default)]
    pub expected_minutes: Option<i64>,
    /// Whether the step is run in a clean room. Left out when off, and a file written before steps said
    /// this has none, which reads as off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clean_room: bool,
    /// The files the step is handed to read, in the order it lists them. Left out when there are none,
    /// and a file written before steps were handed files has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ReadFile>,
    /// The MCP servers a clean-room step is handed, in the order it lists them. Left out when there are
    /// none, and a file written before steps were handed servers has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<McpFile>,
    pub inputs: Vec<PortFile>,
    pub exits: Vec<ExitFile>,
}

/// One file a step is handed to read: its name, and where it is, relative to the step's working folder.
/// A file an older build wrote may say `optional` on it: a step's files are all required now, so that
/// is read past and never written.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadFile {
    pub name: String,
    pub path: String,
    /// Where a clean-room step puts it inside the room's temporary folder. Left out where it says none,
    /// on a step not run in a clean room, and on a file an older build wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_path: Option<String>,
}

/// One MCP server a clean-room step is handed: the name its tools are called under, the program it is
/// started as with that program's arguments, and the tools the agent is let use.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpFile {
    pub name: String,
    pub command: String,
    /// Left out when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Left out when there are none, which lets the agent use every tool the server has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

/// **Write out the newest saved version of one automation**, with the actions it places.
///
/// An automation kept only to be written out ([`crate::model::Automation::export_only`]) that nobody
/// ever saved is written out from its draft instead: it can no longer be saved, and writing it out is
/// the one way left to rebuild it.
///
/// Refused as not found for an automation that is not there, and as invalid for any other one nobody has
/// saved and for one whose picture places an action a person wrote that nobody has saved.
pub fn export(conn: &Connection, automation_id: i64) -> Result<AutomationFile> {
    let automation = read::automation(conn, automation_id)?
        .ok_or_else(|| Error::not_found(format!("automation '{automation_id}' not found")))?;
    let picture = match read::automation_version_latest(conn, automation_id)? {
        Some(saved) => Picture::saved(&saved)?,
        None if automation.export_only => Picture::read(conn, &automation)?,
        None => {
            return Err(Error::invalid(format!(
                "automation '{}' has never been saved — only a saved version is written out",
                automation.name
            )))
        }
    };

    let mut actions: Vec<ActionFile> = Vec::new();
    let mut action_at: BTreeMap<(i64, i64), usize> = BTreeMap::new();
    let mut defs = Vec::new();
    let mut placements = Vec::new();
    for placement in &picture.placements {
        let action = read::automation_action(conn, placement.action_id)?.ok_or_else(|| {
            Error::not_found(format!(
                "placement '{}' stands on action '{}', which has been deleted",
                placement.id, placement.action_id
            ))
        })?;
        let def = ActionDef::placed(conn, placement)?;
        let stands_on = match (&action.builtin, placement.version) {
            (Some(key), _) => StandsOn::Builtin(BuiltinFile {
                key: key.clone(),
                version: action.builtin_version.ok_or_else(|| {
                    Error::invalid(format!("built-in action '{}' carries no version", action.name))
                })?,
                dimension: match action.builtin_dimension_id {
                    Some(id) => read::dimension(conn, id)?.map(|d| d.name),
                    None => None,
                },
                name: (key == SPLIT_BY_VALUE.key).then(|| action.name.clone()),
                exits: match key == SPLIT_BY_VALUE.key {
                    true => def
                        .action_exits()
                        .into_iter()
                        .map(|e| e.name)
                        .filter(|n| n != ERROR_EXIT && n != UNMATCHED)
                        .collect(),
                    false => Vec::new(),
                },
            }),
            (None, None) => {
                return Err(Error::invalid(format!(
                    "action '{}' has never been saved — only a saved version is written out",
                    action.name
                )))
            }
            (None, Some(version)) => {
                let at = *action_at.entry((action.id, version)).or_insert_with(|| actions.len());
                if at == actions.len() {
                    actions.push(action_file(&action.name, &action.note, action.project_id.is_none(), &def)?);
                }
                StandsOn::Action(at)
            }
        };
        let settings = picture
            .placement_cfgs(placement.id)
            .map(|c| Ok(AnswerFile { name: c.name.clone(), value: json(c.value.as_deref())? }))
            .collect::<Result<Vec<_>>>()?;
        let agents = picture
            .placement_steps_of(placement.id)
            .filter_map(|c| {
                let step = def.steps.iter().position(|s| s.id == c.step_id)?;
                Some(AgentFile { step, agent: c.agent.clone(), model: c.model.clone() })
            })
            .collect();
        placements.push(PlacementFile { stands_on, settings, agents });
        defs.push(def);
    }

    let at = |id: i64| picture.placements.iter().position(|p| p.id == id);
    let mut edges = Vec::new();
    for edge in picture.edges() {
        let Some(from) = at(edge.from_id) else { continue };
        edges.push(EdgeFile {
            from,
            exit: exit_name(&defs[from].exits, edge.exit_id)?,
            ends: edge.ends,
            to: edge.to_id.and_then(at),
            exit_to: None,
            max_times: edge.max_times,
        });
    }
    let mut wires = Vec::new();
    for wire in picture.wires() {
        let (Some(from), Some(to)) = (at(wire.from_id), at(wire.to_id)) else { continue };
        wires.push(WireFile {
            from: Some(from),
            from_exit: wire.from_exit_id.map(|id| exit_name(&defs[from].exits, id)).transpose()?,
            from_port: port_name(&defs[from].ports, wire.from_port_id)?,
            to: Some(to),
            to_port: port_name(&defs[to].ports, wire.to_port_id)?,
        });
    }

    Ok(AutomationFile {
        format: FORMAT.to_string(),
        amenbo_version: crate::export::APP_VERSION.to_string(),
        name: automation.name,
        notes: automation.notes,
        entry: None,
        placements,
        edges,
        wires,
        actions,
        roles: picture
            .roles()
            .iter()
            .map(|r| RoleFile {
                name: r.name.clone(),
                headcount: r.headcount,
                take_order: r.take_order,
                starts_by: r.starts_by,
                icon: r.icon.clone(),
                entry: r.entry_placement_id.and_then(at),
                agent: r.agent.clone(),
                model: r.model.clone(),
                priority: r.priority,
            })
            .collect(),
        run_limit: picture.run_limit(),
        prioritized: picture.prioritized(),
    })
}

/// One action a person wrote, as `def` holds it.
fn action_file(name: &str, note: &str, global: bool, def: &ActionDef) -> Result<ActionFile> {
    let at = |id: i64| def.steps.iter().position(|s| s.id == id);
    let (into, out_of) = (AutomationPortDirection::In, AutomationPortDirection::Out);
    // The outputs of a step's ways out name the files they rewrite among the step's inputs and files; the
    // action's own have none to name.
    let exits_of = |owner_kind: AutomationOwner, owner_id: i64, in_room: bool| -> Result<Vec<ExitFile>> {
        let (inputs, files) = match owner_kind {
            AutomationOwner::Step => (def.ports_of(AutomationPortOwner::Step, owner_id, into), def.files_of(owner_id)),
            AutomationOwner::Action => (Vec::new(), Vec::new()),
        };
        def.exits_of(owner_kind, owner_id)
            .into_iter()
            .map(|x| {
                let outputs = def.ports_of(AutomationPortOwner::Exit, x.id, out_of);
                Ok(ExitFile { outputs: ports(&outputs, in_room, &inputs, &files)?, name: x.name })
            })
            .collect()
    };
    let steps = def
        .steps
        .iter()
        .map(|s| -> Result<StepFile> {
            Ok(StepFile {
                name: s.name.clone(),
                prompt: s.prompt.clone(),
                script: s.script.clone(),
                interactive: s.interactive,
                work_dir_ref: s.work_dir_ref.clone(),
                report_to_task: s.report_to_task,
                show_history: s.show_history,
                show_notes: s.show_notes,
                show_decisions: s.show_decisions,
                show_comments: s.show_comments,
                expected_minutes: s.expected_minutes,
                clean_room: s.clean_room,
                files: def
                    .files_of(s.id)
                    .into_iter()
                    .map(|f| ReadFile {
                        name: f.name,
                        path: f.path,
                        room_path: f.room_path.filter(|_| s.clean_room),
                    })
                    .collect(),
                mcp: def
                    .mcp_of(s.id)
                    .into_iter()
                    .map(|m| McpFile { name: m.name, command: m.command, args: m.args, tools: m.tools })
                    .collect(),
                inputs: ports(&def.ports_of(AutomationPortOwner::Step, s.id, into), s.clean_room, &[], &[])?,
                exits: exits_of(AutomationOwner::Step, s.id, s.clean_room)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let settings = def
        .cfgs
        .iter()
        .map(|c| {
            Ok(SettingFile {
                name: c.name.clone(),
                kind: c.kind,
                required: c.required,
                options: json(c.options.as_deref())?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut edges = Vec::new();
    for edge in &def.edges {
        let Some(from) = at(edge.from_id) else { continue };
        edges.push(EdgeFile {
            from,
            exit: exit_name(&def.exits, edge.exit_id)?,
            ends: edge.ends,
            to: edge.to_id.and_then(at),
            exit_to: edge.exit_to_id.map(|id| exit_name(&def.exits, id)).transpose()?,
            max_times: edge.max_times,
        });
    }
    let mut wires = Vec::new();
    for wire in &def.wires {
        // An end at the action itself is `None`; an end at a step that is not there drops the wire.
        let end = |id: i64| if id == ACTION_BOUNDARY { Some(None) } else { at(id).map(Some) };
        let (Some(from), Some(to)) = (end(wire.from_id), end(wire.to_id)) else { continue };
        wires.push(WireFile {
            from,
            from_exit: wire.from_exit_id.map(|id| exit_name(&def.exits, id)).transpose()?,
            from_port: port_name(&def.ports, wire.from_port_id)?,
            to,
            to_port: port_name(&def.ports, wire.to_port_id)?,
        });
    }
    Ok(ActionFile {
        name: name.to_string(),
        note: note.to_string(),
        global,
        entry_step: def.entry_step_id.and_then(at),
        one_at_a_time: def.one_at_a_time,
        settings,
        inputs: ports(&def.action_inputs(), false, &[], &[])?,
        exits: exits_of(AutomationOwner::Action, def.action_id, false)?,
        steps,
        edges,
        wires,
    })
}

/// The ports a person declared, written out. The outputs Amenbo fills on an error way out are left out:
/// every error way out is born with them, the one an import writes included (`AMB-D-1234`).
///
/// A port's path inside the clean room is written out only where its box is run in one (`in_room`): a
/// step taken out of its room keeps the paths it had, but nothing reads them, and an import could not
/// write them onto a step that is not run in a room. So is the file of the room an output rewrites,
/// named among the step's `inputs` and `files`.
fn ports(
    ports: &[AutomationPort],
    in_room: bool,
    inputs: &[AutomationPort],
    files: &[AutomationStepFile],
) -> Result<Vec<PortFile>> {
    ports
        .iter()
        .filter(|p| p.fills.is_none())
        .map(|p| {
            Ok(PortFile {
                name: p.name.clone(),
                kind: p.kind,
                required: p.required,
                place_at: p.place_at.clone(),
                ext: p.ext.clone(),
                room_path: p.room_path.clone().filter(|_| in_room),
                rewrites: p.rewrites.filter(|_| in_room).map(|r| rewrite_name(r, inputs, files)).transpose()?,
            })
        })
        .collect()
}

/// The name of the file of the room under this id, among a step's `inputs` and `files` — one the saved
/// rows hold, so a miss is a broken version, as for [`exit_name`].
fn rewrite_name(source: AutomationRewrite, inputs: &[AutomationPort], files: &[AutomationStepFile]) -> Result<RewriteFile> {
    match source {
        AutomationRewrite::Input(id) => port_name(inputs, id).map(RewriteFile::Input),
        AutomationRewrite::File(id) => files
            .iter()
            .find(|f| f.id == id)
            .map(|f| RewriteFile::File(f.name.clone()))
            .ok_or_else(|| Error::not_found(format!("file '{id}' not found in the saved version"))),
    }
}

/// The name of the way out under this id — one the saved rows hold, so a miss is a broken version.
fn exit_name(exits: &[AutomationExit], id: i64) -> Result<String> {
    exits
        .iter()
        .find(|x| x.id == id)
        .map(|x| x.name.clone())
        .ok_or_else(|| Error::not_found(format!("way out '{id}' not found in the saved version")))
}

/// The name of the port under this id, as [`exit_name`] is.
fn port_name(ports: &[AutomationPort], id: i64) -> Result<String> {
    ports
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.clone())
        .ok_or_else(|| Error::not_found(format!("port '{id}' not found in the saved version")))
}

/// A JSON text the store holds, read back as JSON so that the file carries it as a value.
fn json(text: Option<&str>) -> Result<Option<serde_json::Value>> {
    text.map(|t| serde_json::from_str(t).map_err(Error::from)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AutomationPictureOwner;
    use crate::ops::automation::{self, EdgeTarget, NewAutomation, NewStep};
    use crate::ops::automation_builtin;
    use crate::ops::test_support::{exit_id, mk_project, with_tx};
    use crate::store_engine::WriteTx;

    /// An automation that opens at the built-in that takes a task, with nothing else on it yet.
    fn mk_automation(tx: &WriteTx<'_>) -> (crate::model::Automation, crate::model::AutomationPlacement) {
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(tx, project, NewAutomation { name: "1件やりきる".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
            .expect("add automation");
        let take = automation_builtin::action(tx, "take_task").expect("built-in");
        let entry = automation::placement_add(tx, automation.id, take.id).expect("place the built-in");
        (automation, entry)
    }

    /// **The saved version is written out with no id in it**: the built-in by its key and version, the
    /// action a person wrote once however often it is placed, and every line by places and names.
    /// What is written on the action after its save is not in the file.
    #[test]
    fn the_saved_version_is_written_out_by_places_and_names() {
        with_tx(|tx| {
            let (automation, entry) = mk_automation(tx);
            let action = automation::action_from_prompt(
                tx,
                Some(automation.project_id),
                NewStep::new("点検", "見る"),
                &[],
                &[],
            )
            .expect("write the action");
            let (into, out_of, value) =
                (AutomationPortDirection::In, AutomationPortDirection::Out, AutomationPortKind::Value);
            let done = exit_id(tx, AutomationOwner::Action, action.id, None);
            automation::port_add(tx, AutomationPortOwner::Exit, done, out_of, "結果", value, false).expect("an output");
            automation::port_add(tx, AutomationPortOwner::Action, action.id, into, "前から", value, false)
                .expect("an input");
            automation::cfg_add(tx, action.id, "深さ", AutomationCfgKind::Number, false, None).expect("a setting");
            automation::action_version_add(tx, action.id).expect("save the action");
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some("直す")).expect("written since");

            let first = automation::placement_add(tx, automation.id, action.id).expect("place it");
            let second = automation::placement_add(tx, automation.id, action.id).expect("place it again");
            let take = automation_builtin::find("take_task").expect("take_task");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, entry.id, Some(take.exits[0].name), EdgeTarget::Go(first.id), None)
                .expect("take, then look");
            automation::edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), Some(3)).expect("look again");
            automation::wire_add(tx, on, first.id, None, "結果", second.id, "前から").expect("hand it on");
            automation::cfg_set(tx, first.id, "深さ", Some("3")).expect("answer");
            let step = action.entry_step_id.expect("an entry step");
            automation::placement_step_set(tx, first.id, step, "claude", Some("opus")).expect("choose");
            automation::version_add(tx, automation.id).expect("save the automation");

            let file = export(tx.conn(), automation.id).expect("export");
            assert_eq!(file.format, FORMAT);
            assert_eq!(file.amenbo_version, crate::export::APP_VERSION);
            assert_eq!(file.name, "1件やりきる");
            match &file.placements[0].stands_on {
                StandsOn::Builtin(b) => assert_eq!((b.key.as_str(), b.version), ("take_task", take.version)),
                other => panic!("the first placement is the built-in, not {other:?}"),
            }
            assert!(matches!(file.placements[1].stands_on, StandsOn::Action(0)));
            assert!(matches!(file.placements[2].stands_on, StandsOn::Action(0)), "one action, placed twice");
            assert_eq!(file.actions.len(), 1);

            let looked = &file.placements[1];
            assert_eq!(looked.settings[0].name, "深さ");
            assert_eq!(looked.settings[0].value, Some(serde_json::json!(3)));
            assert_eq!(looked.agents.len(), 1);
            assert_eq!((looked.agents[0].step, looked.agents[0].agent.as_str()), (0, "claude"));
            assert_eq!(looked.agents[0].model.as_deref(), Some("opus"));

            let written = &file.actions[0];
            assert_eq!((written.name.as_str(), written.global, written.entry_step), ("点検", false, Some(0)));
            assert_eq!(written.steps[0].prompt, "見る");
            assert_eq!(written.inputs[0].name, "前から");
            assert_eq!(written.settings[0].kind, AutomationCfgKind::Number);
            let exits: Vec<&str> = written.exits.iter().map(|x| x.name.as_str()).collect();
            assert!(!exits.contains(&"直す"), "written after the save: {exits:?}");
            let done = written.exits.iter().find(|x| x.name == crate::model::DONE_EXIT).expect("done");
            assert_eq!(done.outputs[0].name, "結果");

            assert_eq!(file.edges.len(), 2);
            assert_eq!((file.edges[0].from, file.edges[0].exit.as_str()), (0, take.exits[0].name));
            assert_eq!((file.edges[1].from, file.edges[1].to, file.edges[1].max_times), (1, Some(2), Some(3)));
            assert_eq!(file.wires.len(), 1);
            let wire = &file.wires[0];
            assert_eq!((wire.from, wire.to), (Some(1), Some(2)));
            assert_eq!((wire.from_port.as_str(), wire.to_port.as_str()), ("結果", "前から"));

            let text = serde_json::to_string(&file).expect("serialize");
            assert!(!text.contains("\"id\""), "no id is written: {text}");
            let value = serde_json::to_value(&file).expect("json");
            assert!(value.get("entry").is_none(), "no entry for the whole automation is written: {text}");
            let back: AutomationFile = serde_json::from_str(&text).expect("read back");
            assert_eq!(back.placements.len(), 3);
        });
    }

    /// **The built-in that splits by an axis is written out with the axis's name**, and with none once the
    /// axis has been deleted.
    #[test]
    fn the_split_names_its_axis_until_the_axis_is_deleted() {
        use crate::model::{DimensionAppliesTo, DimensionCardinality, DimensionRole};
        use crate::ops::automation_builtin_split::SPLIT_BY_DIM;
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let (automation, entry) = mk_automation(tx);
            let axis = dimension::add(
                tx,
                automation.project_id,
                NewDimension {
                    name: "職能".into(),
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
            dimension::value_add(tx, axis, "技術", None).expect("value");
            let split = automation_builtin::action_on(tx, SPLIT_BY_DIM.key, Some(axis)).expect("split");
            let placed = automation::placement_add(tx, automation.id, split.id).expect("place the split");
            let take = automation_builtin::find("take_task").expect("take_task");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, entry.id, Some(take.exits[0].name), EdgeTarget::Go(placed.id), None)
                .expect("take, then split");
            automation::edge_add(tx, on, placed.id, Some("技術"), EdgeTarget::Done, None).expect("a value's way out");
            automation::version_add(tx, automation.id).expect("save the automation");

            let named = |file: &AutomationFile| match &file.placements[1].stands_on {
                StandsOn::Builtin(b) => (b.key.clone(), b.version, b.dimension.clone()),
                other => panic!("the split is a built-in, not {other:?}"),
            };
            let file = export(tx.conn(), automation.id).expect("export");
            assert_eq!(named(&file), (SPLIT_BY_DIM.key.to_string(), SPLIT_BY_DIM.version, Some("職能".to_string())));
            assert!(file.edges.iter().any(|e| e.from == 1 && e.exit == "技術"), "the line on the value's way out");

            dimension::delete(tx, axis).expect("delete the axis");
            let file = export(tx.conn(), automation.id).expect("export again");
            assert_eq!(named(&file).2, None, "no axis left to name");
        });
    }

    /// **Only what is saved is written out**: an automation nobody has saved, and one standing on an
    /// action nobody has saved, are refused.
    #[test]
    fn what_nobody_has_saved_is_not_written_out() {
        with_tx(|tx| {
            let (automation, _) = mk_automation(tx);
            assert!(matches!(export(tx.conn(), automation.id), Err(Error::Invalid(_))), "never saved");

            let action = automation::action_from_prompt(
                tx,
                Some(automation.project_id),
                NewStep::new("点検", "見る"),
                &[],
                &[],
            )
            .expect("write the action");
            automation::placement_add(tx, automation.id, action.id).expect("place it unsaved");
            automation::version_add(tx, automation.id).expect("save the automation");
            assert!(matches!(export(tx.conn(), automation.id), Err(Error::Invalid(_))), "the action is unsaved");
            assert!(matches!(export(tx.conn(), 9999), Err(Error::NotFound(_))));
        });
    }

    /// **An old definition nobody saved is written out from its draft**, since it can no longer be
    /// saved; one that was saved is written out from its saved version, as any other is.
    #[test]
    fn an_old_definition_nobody_saved_is_written_out_from_its_draft() {
        with_tx(|tx| {
            let (automation, entry) = mk_automation(tx);
            let take = automation_builtin::find("take_task").expect("take_task");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, entry.id, Some(take.exits[0].name), EdgeTarget::Done, None).expect("an edge");
            let old = crate::model::Automation { export_only: true, ..automation.clone() };
            crate::ops::emit_update(
                tx,
                crate::store_engine::record::automation(&automation),
                crate::store_engine::record::automation(&old),
            )
            .expect("written before automations had roles");

            let file = export(tx.conn(), automation.id).expect("written out from the draft");
            assert_eq!(file.name, automation.name);
            assert_eq!(file.placements.len(), 1);
            assert_eq!(file.edges.len(), 1, "what the draft holds is in the file");
            assert_eq!(file.roles.len(), 1);
            assert_eq!(file.roles[0].entry, None, "a role that names no start is written out starting nowhere");
        });
    }
}
