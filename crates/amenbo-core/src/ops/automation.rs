//! Building an automation's definition — the tables of the definition side. Of the run side
//! there are two ops here, both deletes rather than launches: [`run_delete`], as the definition and what
//! was launched from it go down together with the project or the archived automation, and
//! [`let_old_runs_go`], the cap on how many runs a role keeps.
//!
//! **Three layers, one word each** (`AMB-D-949`). An automation places library actions; an action holds
//! steps; one step is one terminal. It stops there — an action places no action — so nothing here has to
//! say which of two things a "step" is.
//!
//! **Two pictures, drawn the same way.** An automation's boxes are placements and an action's are
//! steps, but a line is a line either way: `automation_edge` and `automation_wire` carry which picture
//! they are on, and the ops here take that pair rather than assuming one of them. What a box declares is
//! read one hop off: a placement reads its action's ways out and inputs, as the version it stands on
//! holds them, and a step reads its own ([`box_declarer`]).
//!
//! **What an action declares is joined to what is inside it, never merely spelled the same.** Three
//! lines cross that edge, and all three are the ordinary ones: an [`EdgeTarget::Exit`] edge says which
//! way out of the action a way out of a step returns to, and a wire with [`ACTION_BOUNDARY`] at one end
//! carries an input the action was handed into a step, or a value a step produced out of the way out the
//! run is leaving by. Two names that happen to match join nothing.
//!
//! **A setting is declared by an action and answered by a placement.** That is what lets one action be
//! placed twice on one automation with two different answers, and it is why a step declares none: an
//! action holds several steps, and each of them reaches a setting by the name the action gave it.
//!
//! **A way out is keyed; a port is named.** An edge keys the way out it hangs on and a wire the way
//! out it leaves by, so renaming a way out leaves every line on it standing, and deleting one takes
//! the lines with it (`AMB-D-961`). The ports at a wire's two ends are still named, and renaming one
//! parts the wire from it.
//!
//! **Nothing here refuses an unfinished automation.** A box with no way onward, a role whose round
//! starts nowhere, a required setting nobody answered — each of them saves. What refuses them is the launch
//! check, which is where a person is actually about to be let down by them.
//!
//! **Writes go straight to SQL through the engine.** Every mutator takes the [`WriteTx`]
//! (`BEGIN IMMEDIATE`) its caller opened and does its reads — the `before` snapshot, the new id, the
//! sibling `order_key`, the name it has to find free — inside that same transaction. The subtree
//! deletes ride on one transaction too: apply them half-way and a step's ways out outlive the step.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;

use crate::error::{Error, ErrorCode, Msg, Result};
use crate::model::{
    AttachmentTarget, Automation, AutomationAction, AutomationActionVersion, AutomationCfg,
    AutomationCfgKind,
    AutomationCfgOwner, AutomationEdge, AutomationEnds, AutomationExit,
    AutomationOwner, AutomationPictureOwner, AutomationPlacement, AutomationPlacementStep,
    AutomationPendingStart, AutomationPort, AutomationPortDirection, AutomationPortFill, AutomationPortKind, AutomationPortOwner,
    AutomationRewrite, AutomationRole, AutomationTriggerHold,
    AutomationStep, AutomationStepFile, AutomationStepMcp, AutomationVersion, AutomationWire, StepScript, ACTION_BOUNDARY,
    DEFAULT_MAX_TIMES, DEFAULT_ROLE_HEADCOUNT, DEFAULT_SCRIPT_TIMEOUT_MINUTES, DONE_EXIT,
    ERROR_EXIT, FailuresTo, MAX_EXPECTED_MINUTES, MAX_ROLE_HEADCOUNT, MAX_RUN_LIMIT, MAX_SCRIPT_TIMEOUT_MINUTES,
    AutomationFailureValue, AutomationTrigger, AutomationTriggerValue, Priority, RoleStart, TakeOrder,
    TriggerCondition, TriggerTask, TriggerWhen,
    MAX_TRIGGER_DATA_BYTES,
    MIN_TRIGGER_EVERY_MINUTES,
};
use crate::ops::automation_builtin_split::{refuse_unmatched, SPLIT_BY_DIM, SPLIT_BY_VALUE, UNMATCHED};
use crate::ops::{automation_builtin, automation_builtin_make, automation_run, emit_create, emit_update, place, Position};
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

// ───────────────────────────── shared refusals and checks ─────────────────────────────

/// `<what> '<id>' not found`. The automation entities carry no conversational ref of their own — they
/// are named by the automation they sit in, not by a number a person types back — so they take the
/// uncoded refusal rather than a [`crate::ops::Noun`]. A code is split off a family only where the GUI
/// puts the refusal in front of a person, and no screen shows these yet.
fn not_found(what: &str, id: i64) -> Error {
    Error::not_found(format!("{what} '{id}' not found"))
}

/// A name that is not blank. Whitespace inside is fine here, unlike a dimension's: nothing filters on
/// these, and a step whose name is a sentence in the language the store is written in is the ordinary
/// case.
fn checked_name(what: &str, name: &str) -> Result<String> {
    let s = name.trim();
    if s.is_empty() {
        let article = if what.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
        return Err(Error::invalid(format!("{article} {what} name cannot be empty")));
    }
    Ok(s.to_string())
}

/// The name of a way out, as a person may give it. [`ERROR_EXIT`] is refused: every owner is born
/// carrying that one, and a second row under the same name would leave an edge naming either of them.
fn checked_exit_name(name: &str) -> Result<String> {
    let s = checked_name("way out", name)?;
    if s == ERROR_EXIT {
        return Err(Error::Invalid(
            Msg::new(format!(
                "'{ERROR_EXIT}' is the error way out's own name — every step and every action carries it \
                 already, so it cannot be given to another"
            ))
            .coded(ErrorCode::InvalidAutomationExitReserved)
            .with("name", ERROR_EXIT),
        ));
    }
    Ok(s)
}

fn live_automation(tx: &WriteTx<'_>, id: i64) -> Result<Automation> {
    read::automation(tx.conn(), id)?.ok_or_else(|| not_found("automation", id))
}

fn live_action(tx: &WriteTx<'_>, id: i64) -> Result<AutomationAction> {
    read::automation_action(tx.conn(), id)?.ok_or_else(|| not_found("action", id))
}

fn live_placement(tx: &WriteTx<'_>, id: i64) -> Result<AutomationPlacement> {
    read::automation_placement(tx.conn(), id)?.ok_or_else(|| not_found("placement", id))
}

fn live_step(tx: &WriteTx<'_>, id: i64) -> Result<AutomationStep> {
    read::automation_action_step(tx.conn(), id)?.ok_or_else(|| not_found("step", id))
}

fn live_exit(tx: &WriteTx<'_>, id: i64) -> Result<AutomationExit> {
    read::automation_exit(tx.conn(), id)?.ok_or_else(|| not_found("way out", id))
}

fn live_port(tx: &WriteTx<'_>, id: i64) -> Result<AutomationPort> {
    read::automation_port(tx.conn(), id)?.ok_or_else(|| not_found("port", id))
}

fn live_step_file(tx: &WriteTx<'_>, id: i64) -> Result<AutomationStepFile> {
    read::automation_step_file(tx.conn(), id)?.ok_or_else(|| not_found("file to read", id))
}

fn live_step_mcp(tx: &WriteTx<'_>, id: i64) -> Result<AutomationStepMcp> {
    read::automation_step_mcp(tx.conn(), id)?.ok_or_else(|| not_found("MCP server", id))
}

fn live_cfg(tx: &WriteTx<'_>, id: i64) -> Result<AutomationCfg> {
    read::automation_cfg(tx.conn(), id)?.ok_or_else(|| not_found("setting", id))
}

fn live_edge(tx: &WriteTx<'_>, id: i64) -> Result<AutomationEdge> {
    read::automation_edge(tx.conn(), id)?.ok_or_else(|| not_found("edge", id))
}

fn live_wire(tx: &WriteTx<'_>, id: i64) -> Result<AutomationWire> {
    read::automation_wire(tx.conn(), id)?.ok_or_else(|| not_found("wire", id))
}

// ──────────────────── a definition built into Amenbo, or kept only to be written out ────────────────────

/// The definition an op is about to rewrite: an automation's picture, a library action's insides, or
/// what one step of an action declares.
///
/// A run going on it does not stop the rewrite (`AMB-D-1015`): the run works from the saved version it
/// points at (`AMB-D-1219`), and a newly saved version is read at the next launch, or when a run paused
/// before its next task is resumed and moves to it.
#[derive(Clone, Copy, Debug)]
enum Def {
    Automation(i64),
    Action(i64),
    /// One step's own declarations — its fields, its ways out and its ports. It is the step's own for
    /// whether it is a built-in, and its action's after that.
    Step(i64),
}

/// **A built-in is not rewritten by hand** (`AMB-D-964`). Its ways out, its outputs and its settings are
/// the ones Amenbo's code leaves by and reads ([`crate::ops::automation_builtin`]), so a rename here would
/// leave the picture naming a way out the code never takes.
///
/// A built-in action refuses every rewrite of its insides. A built-in step is only ever written inside
/// one (`AMB-D-969`), but a store kept from before that may hold one inside an action somebody wrote:
/// that step still refuses a rewrite of what it declares, while the lines drawn to and from it are that
/// action's, and so is taking it off.
///
/// The rows are written from the definition before the key is set on them, which is how the writes
/// that build a built-in get past this.
///
/// **The built-in that splits by its input is the one a person writes on** (`AMB-D-1234`): its ways out
/// are the values it chooses between, so its action takes [`Rewrite::Exits`] — a way out added, renamed,
/// moved or deleted — [`Rewrite::Around`], what is not its definition, and [`Rewrite::Delete`]. What it
/// does, its input and the step inside it stay Amenbo's.
///
/// **The built-in that splits by a dimension is deleted with its project** (`AMB-D-133`): its action is
/// written into the axis's project library, so it takes [`Rewrite::Delete`] and nothing else — what it
/// does, its ways out, its name and its versions stay Amenbo's. A built-in in the library every project
/// shares is not deleted.
///
/// **An automation kept only to be written out is not rewritten either**
/// ([`Automation::export_only`]). Nothing turns it into the present shape, and editing it in place would
/// leave a picture from before roles looking as though somebody had rebuilt it. It is exported, rebuilt
/// by hand and imported as a new automation — or, when it is no longer wanted, archived and deleted. Its
/// name, notes, archiving and deletion are not its definition, and stay open ([`update`], [`delete`]).
/// The refusal is `invalid_automation_export_only`, carrying the automation's name.
fn rewritable(tx: &WriteTx<'_>, def: Def) -> Result<()> {
    rewritable_for(tx, def, Rewrite::Insides)
}

/// **What a write does to a definition**, for [`rewritable_for`] — which is what tells the one built-in a
/// person writes on apart from the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rewrite {
    /// What it does: its steps, ports, settings and lines.
    Insides,
    /// A way out of the action itself, added, renamed, moved or deleted.
    Exits,
    /// What is not its definition: its name and note, saving it, going back to a version, and pointing
    /// a placement at one.
    Around,
    /// Deleting it whole.
    Delete,
}

/// [`rewritable`], for a write that does `what`.
fn rewritable_for(tx: &WriteTx<'_>, def: Def, what: Rewrite) -> Result<()> {
    let refused = match def {
        Def::Automation(id) => {
            let automation = live_automation(tx, id)?;
            if automation.export_only {
                return Err(Error::Invalid(
                    Msg::new(format!(
                        "automation '{}' was written before automations had roles and is kept only to be \
                         written out, so its definition is not rewritten — export it with `automation \
                         export`, rebuild it and import it as a new automation, or archive it and delete it",
                        automation.name
                    ))
                    .coded(ErrorCode::InvalidAutomationExportOnly)
                    .with("automation", automation.name.as_str()),
                ));
            }
            None
        }
        Def::Action(id) => {
            let action = live_action(tx, id)?;
            match action.builtin.as_deref() {
                None => None,
                Some(key) if key == SPLIT_BY_VALUE.key => match what {
                    Rewrite::Insides => {
                        return Err(Error::invalid(format!(
                            "action '{}' is built into Amenbo — what it does is Amenbo's own, and only its \
                             name and its ways out (the values it splits by) can be written",
                            action.name
                        )))
                    }
                    Rewrite::Exits | Rewrite::Around | Rewrite::Delete => None,
                },
                Some(key) if key == SPLIT_BY_DIM.key && what == Rewrite::Delete => None,
                Some(_) => Some(format!("action '{}'", action.name)),
            }
        }
        Def::Step(id) => {
            let step = live_step(tx, id)?;
            match step.builtin {
                Some(_) => Some(format!("step '{}'", step.name)),
                None => live_action(tx, step.action_id)?
                    .builtin
                    .map(|_| format!("step '{}'", step.name)),
            }
        }
    };
    match refused {
        None => Ok(()),
        Some(what) => Err(Error::invalid(format!(
            "{what} is built into Amenbo — what it does, its ways out and its settings are Amenbo's own \
             and cannot be edited"
        ))),
    }
}

/// The definition a way out, or what declares one, belongs to: a step's is its action's, an action's
/// is its own.
fn def_of_declarer(tx: &WriteTx<'_>, owner_kind: AutomationOwner, owner_id: i64) -> Result<Def> {
    Ok(match owner_kind {
        AutomationOwner::Step => {
            live_step(tx, owner_id)?;
            Def::Step(owner_id)
        }
        AutomationOwner::Action => Def::Action(owner_id),
    })
}

/// The definition a port belongs to — through the way out it hangs off, where it hangs off one.
fn def_of_port_owner(tx: &WriteTx<'_>, owner_kind: AutomationPortOwner, owner_id: i64) -> Result<Def> {
    match owner_kind {
        AutomationPortOwner::Step => def_of_declarer(tx, AutomationOwner::Step, owner_id),
        AutomationPortOwner::Action => def_of_declarer(tx, AutomationOwner::Action, owner_id),
        AutomationPortOwner::Exit => {
            let exit = live_exit(tx, owner_id)?;
            def_of_declarer(tx, exit.owner_kind, exit.owner_id)
        }
    }
}

/// The definition a setting belongs to: an action's declaration is the action's, a placement's answer
/// is the automation's it stands on.
fn def_of_cfg_owner(tx: &WriteTx<'_>, owner_kind: AutomationCfgOwner, owner_id: i64) -> Result<Def> {
    Ok(match owner_kind {
        AutomationCfgOwner::Action => Def::Action(owner_id),
        AutomationCfgOwner::Placement => Def::Automation(live_placement(tx, owner_id)?.automation_id),
    })
}

/// The definition a line is drawn in.
fn def_of_picture(owner_kind: AutomationPictureOwner, owner_id: i64) -> Def {
    match owner_kind {
        AutomationPictureOwner::Automation => Def::Automation(owner_id),
        AutomationPictureOwner::Action => Def::Action(owner_id),
    }
}

/// **Where a box's declarations are read from.** A placement reads the action standing on it, as the
/// version it stands on holds it ([`ActionDef::placed`]); a step reads itself. One answer, asked by
/// everything that resolves a name on a box — an edge's way out, a wire's ends.
///
/// It refuses a box that is not in the picture it was asked about, which is the check every edge and
/// wire op would otherwise make twice.
fn box_declarer(tx: &WriteTx<'_>, owner_kind: AutomationPictureOwner, box_id: i64) -> Result<Declarer> {
    match owner_kind {
        AutomationPictureOwner::Automation => {
            let placement = live_placement(tx, box_id)?;
            let def = ActionDef::placed(tx.conn(), &placement)?;
            Ok(Declarer::Placement(Box::new(def)))
        }
        AutomationPictureOwner::Action => Ok(Declarer::Step(live_step(tx, box_id)?.id)),
    }
}

/// What [`box_declarer`] answers: the action a placement stands on, or a step by its id.
enum Declarer {
    Placement(Box<ActionDef>),
    Step(i64),
}

impl Declarer {
    /// The box's way out under this name — `None` for [`DONE_EXIT`].
    fn exit(&self, conn: &Connection, name: Option<&str>) -> Result<Option<AutomationExit>> {
        match self {
            Declarer::Placement(def) => Ok(def.exit_by_name(AutomationOwner::Action, def.action_id, name)),
            Declarer::Step(id) => Ok(read::automation_exit_by_name(conn, AutomationOwner::Step, *id, name)?),
        }
    }

    /// The box's ways out, in display order — the error one among them.
    fn exits(&self, conn: &Connection) -> Result<Vec<AutomationExit>> {
        match self {
            Declarer::Placement(def) => Ok(def.action_exits()),
            Declarer::Step(id) => Ok(read::automation_exits_of(conn, AutomationOwner::Step, *id)?),
        }
    }

    /// What one of the box's ways out hands on under this name.
    fn out(&self, conn: &Connection, exit_id: i64, name: &str) -> Result<Option<AutomationPort>> {
        let (owner, direction) = (AutomationPortOwner::Exit, AutomationPortDirection::Out);
        match self {
            Declarer::Placement(def) => Ok(def.port_by_name(owner, exit_id, direction, name)),
            Declarer::Step(_) => Ok(read::automation_port_by_name(conn, owner, exit_id, direction, name)?),
        }
    }

    /// What the box takes in under this name.
    fn input(&self, conn: &Connection, name: &str) -> Result<Option<AutomationPort>> {
        let into = AutomationPortDirection::In;
        match self {
            Declarer::Placement(def) => {
                Ok(def.port_by_name(AutomationPortOwner::Action, def.action_id, into, name))
            }
            Declarer::Step(id) => {
                Ok(read::automation_port_by_name(conn, AutomationPortOwner::Step, *id, into, name)?)
            }
        }
    }
}

/// **Which picture a box is drawn on** — the automation a placement sits on, or the action a step is
/// held by. What an edge checks both of its ends against, since a line stays inside one picture.
fn box_picture(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    box_id: i64,
) -> Result<i64> {
    match owner_kind {
        AutomationPictureOwner::Automation => Ok(live_placement(tx, box_id)?.automation_id),
        AutomationPictureOwner::Action => Ok(live_step(tx, box_id)?.action_id),
    }
}

/// What a box is called where a refusal has to name it: an automation's boxes are placements, an
/// action's are steps.
fn box_word(owner_kind: AutomationPictureOwner) -> &'static str {
    match owner_kind {
        AutomationPictureOwner::Automation => "placement",
        AutomationPictureOwner::Action => "step",
    }
}

/// The two ways out every step and every action is born with: [`DONE_EXIT`], which is all an owner
/// with a single way out needs, and the error one, which nobody can delete. Written at the moment the
/// owner is created so that an edge or a port has somewhere to hang from the first command onwards.
///
/// **The error way out is born with the three outputs Amenbo fills** when the step falls over
/// (`AMB-D-1234`, [`failure_outputs`]).
fn born_with_exits(tx: &WriteTx<'_>, owner_kind: AutomationOwner, owner_id: i64) -> Result<()> {
    add_exit_row(tx, owner_kind, owner_id, DONE_EXIT.to_string())?;
    let error = add_exit_row(tx, owner_kind, owner_id, ERROR_EXIT.to_string())?;
    failure_outputs(tx, error.id)
}

/// **Declare on an error way out the three outputs Amenbo fills** ([`AutomationPortFill`]): the kind of
/// failure, why, and when the step can be tried again. Each a value and none required, so a line drawn
/// before them stands, and a failure that says no time leaves that one empty. Written past every check a
/// person's port goes through — their names are the ones those checks keep for them.
fn failure_outputs(tx: &WriteTx<'_>, exit_id: i64) -> Result<()> {
    for fills in AutomationPortFill::ALL {
        let sibs = read::automation_port_siblings(
            tx.conn(),
            AutomationPortOwner::Exit,
            exit_id,
            AutomationPortDirection::Out,
            None,
        )?;
        let order_key = place(&sibs, &Position::Bottom)?;
        let now = Timestamp::now();
        let port = AutomationPort {
            id: read::next_id(tx.conn(), "automation_port")?,
            owner_kind: AutomationPortOwner::Exit,
            owner_id: exit_id,
            direction: AutomationPortDirection::Out,
            name: fills.name().to_string(),
            kind: AutomationPortKind::Value,
            required: false,
            order_key,
            place_at: None,
            ext: None,
            fills: Some(fills),
            room_path: None,
            rewrites: None,
            created_at: now,
            updated_at: now,
        };
        emit_create(tx, record::automation_port(&port))?;
    }
    Ok(())
}

/// **A port Amenbo fills is not a person's to change** (`AMB-D-1234`): it is renamed, rewritten and
/// deleted by nobody, since the run finds it by what it holds and a line a person drew from it has to
/// go on meaning that.
fn not_filled_by_amenbo(port: &AutomationPort) -> Result<()> {
    match port.fills {
        None => Ok(()),
        Some(_) => Err(Error::invalid(format!(
            "output '{}' is one Amenbo fills when the step falls over — it cannot be renamed, changed or \
             deleted",
            port.name
        ))),
    }
}

/// Write one `automation_exit` row at the bottom of its owner's list. The name is taken as given — the
/// checking is the caller's, which is what lets [`born_with_exits`] write the one name a caller may not.
fn add_exit_row(
    tx: &WriteTx<'_>,
    owner_kind: AutomationOwner,
    owner_id: i64,
    name: String,
) -> Result<AutomationExit> {
    let sibs = read::automation_exit_siblings(tx.conn(), owner_kind, owner_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_exit")?;
    let exit = AutomationExit { id, owner_kind, owner_id, name, order_key, created_at: now, updated_at: now };
    emit_create(tx, record::automation_exit(&exit))?;
    Ok(exit)
}

/// The pictures a delete in the library takes lines from: the action's own. A placement points at a
/// saved version of the action (`AMB-D-1000`), and that version keeps the row's id (`AMB-D-961`), so
/// an automation's lines keyed to a way out or a port deleted here still mean what they meant.
const INSIDE: &[AutomationPictureOwner] = &[AutomationPictureOwner::Action];

/// Delete one way out, the outputs declared on it, and the lines of `pictures` keyed to it — an edge
/// that leaves by it or returns to it, and a wire that carries what it hands on. A line keyed to a row
/// that is gone decides nothing and carries nothing, which is why it goes with the row (`AMB-D-961`).
fn delete_exit_row(tx: &WriteTx<'_>, pictures: &[AutomationPictureOwner], exit_id: i64) -> Result<()> {
    for &on in pictures {
        let (edges, wires) = read::automation_line_ids_on_exit(tx.conn(), on, exit_id)?;
        for wire in wires {
            tx.delete_record("automation_wire", wire)?;
        }
        for edge in edges {
            tx.delete_record("automation_edge", edge)?;
        }
    }
    for port in read::automation_port_ids(tx.conn(), AutomationPortOwner::Exit, exit_id)? {
        delete_port_row(tx, pictures, port)?;
    }
    tx.delete_record("automation_exit", exit_id)?;
    Ok(())
}

/// **Make a built-in's ways out the ones named, in that order** — for the built-in whose ways out are an
/// axis's values (`AMB-D-972`, [`crate::ops::automation_builtin_split`]), and for the step inside the one
/// that splits by its input, whose action's ways out a person wrote ([`values_follow`]). Both halves
/// follow: the ways out of the one step inside the action and of the action itself, with the action's
/// line that returns each from the step to the action. The error way out is left where it is.
///
/// `renamed` is a value renamed in the same stroke. Its way out is renamed rather than deleted and
/// written again, so the lines an automation hangs on it stay (`AMB-D-961`). A value gone takes the
/// automations' lines on its way out too: the built-in is rewritten where it stands rather than saved
/// as a new version, so no placement still reads the way out.
///
/// **Written past the guard.** What it writes is Amenbo's own, from the axis, so the guard that refuses
/// a person's edit to a built-in is not for it.
pub(crate) fn builtin_exits_follow(
    tx: &WriteTx<'_>,
    action_id: i64,
    wanted: &[String],
    renamed: Option<(&str, &str)>,
) -> Result<()> {
    let action = live_action(tx, action_id)?;
    let step_id = action
        .entry_step_id
        .ok_or_else(|| Error::invalid(format!("the built-in action '{}' holds no step", action.name)))?;
    let owners = [(AutomationOwner::Step, step_id), (AutomationOwner::Action, action_id)];
    let named = |kind, id, name: &str| read::automation_exit_by_name(tx.conn(), kind, id, Some(name));
    if let Some((from, to)) = renamed {
        for (kind, id) in owners {
            if let (Some(before), None) = (named(kind, id, from)?, named(kind, id, to)?) {
                let after = AutomationExit { name: to.to_string(), updated_at: Timestamp::now(), ..before.clone() };
                emit_update(tx, record::automation_exit(&before), record::automation_exit(&after))?;
            }
        }
    }
    for (kind, id) in owners {
        for exit in read::automation_exits_of(tx.conn(), kind, id)? {
            if exit.name != ERROR_EXIT && !wanted.contains(&exit.name) {
                delete_exit_row(
                    tx,
                    &[AutomationPictureOwner::Action, AutomationPictureOwner::Automation],
                    exit.id,
                )?;
            }
        }
    }
    for name in wanted {
        let from = match named(AutomationOwner::Step, step_id, name)? {
            Some(exit) => exit,
            None => add_exit_row(tx, AutomationOwner::Step, step_id, name.clone())?,
        };
        let to = match named(AutomationOwner::Action, action_id, name)? {
            Some(exit) => exit,
            None => add_exit_row(tx, AutomationOwner::Action, action_id, name.clone())?,
        };
        if read::automation_edge_for_exit(tx.conn(), AutomationPictureOwner::Action, step_id, from.id)?.is_none() {
            let sibs = read::automation_edge_siblings(tx.conn(), AutomationPictureOwner::Action, action_id, None)?;
            let now = Timestamp::now();
            let edge = AutomationEdge {
                id: read::next_id(tx.conn(), "automation_edge")?,
                owner_kind: AutomationPictureOwner::Action,
                owner_id: action_id,
                from_id: step_id,
                exit_id: from.id,
                to_id: None,
                ends: AutomationEnds::Exit,
                exit_to_id: Some(to.id),
                max_times: None,
                order_key: place(&sibs, &Position::Bottom)?,
                created_at: now,
                updated_at: now,
            };
            emit_create(tx, record::automation_edge(&edge))?;
        }
    }
    // In the axis's order, after the error way out — only where it has moved, so a value added at the
    // bottom rewrites nothing else.
    for (kind, id) in owners {
        let standing: Vec<String> = read::automation_exits_of(tx.conn(), kind, id)?
            .into_iter()
            .map(|e| e.name)
            .filter(|n| n != ERROR_EXIT)
            .collect();
        if standing == wanted {
            continue;
        }
        for name in wanted {
            let before = named(kind, id, name)?.ok_or_else(|| Error::invalid("the way out was not written"))?;
            let sibs = read::automation_exit_siblings(tx.conn(), kind, id, Some(before.id))?;
            let after = AutomationExit {
                order_key: place(&sibs, &Position::Bottom)?,
                updated_at: Timestamp::now(),
                ..before.clone()
            };
            emit_update(tx, record::automation_exit(&before), record::automation_exit(&after))?;
        }
    }
    Ok(())
}

/// Delete every way out and port one owner declares — what goes when a step or an action does. The
/// settings are swept apart from these, since an action's and a placement's are the two halves of one
/// declaration ([`delete_cfgs`]).
fn delete_declarations(
    tx: &WriteTx<'_>,
    owner: AutomationOwner,
    port_owner: AutomationPortOwner,
    owner_id: i64,
) -> Result<()> {
    for exit in read::automation_exit_ids(tx.conn(), owner, owner_id)? {
        delete_exit_row(tx, INSIDE, exit)?;
    }
    for port in read::automation_port_ids(tx.conn(), port_owner, owner_id)? {
        delete_port_row(tx, INSIDE, port)?;
    }
    Ok(())
}

/// Delete the settings one half of the pair carries: an action's declarations, or one placement's
/// answers to them.
fn delete_cfgs(tx: &WriteTx<'_>, owner: AutomationCfgOwner, owner_id: i64) -> Result<()> {
    for cfg in read::automation_cfg_ids(tx.conn(), owner, owner_id)? {
        tx.delete_record("automation_cfg", cfg)?;
    }
    Ok(())
}

/// Delete every line of one picture that names one box at either end — what goes when the box does,
/// since an edge pointing at a box that is gone decides nothing and a wire naming it carries nothing.
fn delete_lines_naming_box(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    box_id: i64,
) -> Result<()> {
    for wire in read::automation_wire_ids_naming_box(tx.conn(), owner_kind, box_id)? {
        tx.delete_record("automation_wire", wire)?;
    }
    for edge in read::automation_edge_ids_naming_box(tx.conn(), owner_kind, box_id)? {
        tx.delete_record("automation_edge", edge)?;
    }
    Ok(())
}

// ───────────────────────────── the library (automation_action) ─────────────────────────────

/// Add an action to the library. `project_id` `None` puts it in the device's own, where every project on
/// this machine reaches it; `Some` puts it in one project's.
///
/// It is born empty — no steps, no entry — and carrying the two ways out every declarer has
/// ([`born_with_exits`]), so a placement of it can be drawn into a picture before its insides are
/// written. It names no agent and no model: who is asked to carry a prompt out is each step's answer.
///
/// `note` is what the action is for, for whoever builds with it. It is drawn on the build screen and
/// never carried into a launch, which is `automation.notes`' reading one layer up.
pub fn action_add(
    tx: &WriteTx<'_>,
    project_id: Option<i64>,
    name: &str,
    note: &str,
) -> Result<AutomationAction> {
    write_action(tx, project_id, name, note, false)
}

/// [`action_add`], with whether the action is born still being written (`AMB-D-1005`) — which only the
/// ops that make one on the spot where it is placed say yes to.
fn write_action(
    tx: &WriteTx<'_>,
    project_id: Option<i64>,
    name: &str,
    note: &str,
    draft: bool,
) -> Result<AutomationAction> {
    let name = checked_name("action", name)?;
    if let Some(project_id) = project_id {
        if read::project(tx.conn(), project_id)?.is_none() {
            return Err(crate::ops::project::NOUN.not_found(project_id.to_string()));
        }
    }
    let sibs = read::automation_action_siblings(tx.conn(), project_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_action")?;
    let action = AutomationAction {
        id,
        project_id,
        name,
        note: note.to_string(),
        entry_step_id: None,
        builtin: None,
        builtin_dimension_id: None,
        builtin_version: None,
        draft,
        one_at_a_time: false,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_action(&action))?;
    born_with_exits(tx, AutomationOwner::Action, id)?;
    Ok(action)
}

/// Rename a library action, or rewrite what it is for. Only the `Some` fields are written.
///
/// **Renaming parts nothing.** A placement points at the action by key (`automation_placement.action_id`),
/// and edges and wires key the ways out and the ports it declares (`AMB-D-961`), so renaming any of them
/// leaves every line where it was ([`exit_rename`], [`port_update`]).
pub fn action_update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    note: Option<&str>,
) -> Result<AutomationAction> {
    let before = live_action(tx, id)?;
    rewritable_for(tx, Def::Action(id), Rewrite::Around)?;
    let mut after = before.clone();
    if let Some(name) = name {
        after.name = checked_name("action", name)?;
    }
    if let Some(note) = note {
        after.note = note.to_string();
    }
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(&before), record::automation_action(&after))?;
    Ok(after)
}

/// **Say whether one run at a time may be inside this action** ([`AutomationAction::one_at_a_time`]).
/// It is written on the action as it is being written, and is part of what [`action_save`] copies into
/// the next version, so it leaves the action unsaved until then — unlike its name and note.
pub fn action_set_one_at_a_time(tx: &WriteTx<'_>, id: i64, on: bool) -> Result<AutomationAction> {
    let before = live_action(tx, id)?;
    rewritable(tx, Def::Action(id))?;
    let mut after = before.clone();
    after.one_at_a_time = on;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(&before), record::automation_action(&after))?;
    Ok(after)
}

/// Name the step a run opens first when it reaches a placement of this action, or clear it with `None`.
/// The step has to be one of this action's.
pub fn action_set_entry(
    tx: &WriteTx<'_>,
    action_id: i64,
    step_id: Option<i64>,
) -> Result<AutomationAction> {
    let before = live_action(tx, action_id)?;
    rewritable(tx, Def::Action(action_id))?;
    if let Some(step_id) = step_id {
        let step = live_step(tx, step_id)?;
        if step.action_id != action_id {
            return Err(Error::invalid(format!(
                "step '{step_id}' belongs to another action, so it cannot be this one's entry"
            )));
        }
    }
    write_entry(tx, &before, step_id)
}

/// Write the entry onto the action, unchecked: [`action_set_entry`] asks whether its insides may be
/// written first, and [`action_delete`] clears it on an action that is going whole.
fn write_entry(tx: &WriteTx<'_>, before: &AutomationAction, step_id: Option<i64>) -> Result<AutomationAction> {
    let mut after = before.clone();
    after.entry_step_id = step_id;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(before), record::automation_action(&after))?;
    Ok(after)
}

/// **Write a whole action in one act**: the action, one step carrying the prompt, the ways out and
/// inputs they are declared with, and the lines that join the two. It is what a build screen reaches for
/// where a person is writing a prompt rather than picking one out of the library (`AMB-T-5317`).
///
/// **The declarations are written on both, and joined.** The action's are what a placement of it is
/// wired by, and the step's are what the picture inside the action is drawn with. Carrying the same name
/// is not what joins them: each way out of the step is given an `Exit` edge onto the action's way out of
/// that name, and each input the action declares is wired from the boundary onto the step's. An action
/// of one step is the degenerate case of the mapping, not the absence of one.
///
/// The two ways out the pair is born with are joined as well — [`DONE_EXIT`], so that an action
/// nobody gave a way out of its own still leaves, and the error one, so that a step that fell over leaves by
/// the action's error way out and the picture the placement stands on decides what to do about it,
/// instead of the run halting inside an action the outer picture never sees.
pub fn action_from_prompt(
    tx: &WriteTx<'_>,
    project_id: Option<i64>,
    new: NewStep,
    exits: &[String],
    inputs: &[(String, AutomationPortKind, bool)],
) -> Result<AutomationAction> {
    let action = action_add(tx, project_id, &new.name, "")?;
    let step = step_add(tx, action.id, new)?;
    for name in exits {
        exit_add(tx, AutomationOwner::Action, action.id, Some(name))?;
        exit_add(tx, AutomationOwner::Step, step.id, Some(name))?;
    }
    let born_with = [Some(DONE_EXIT.to_string()), Some(ERROR_EXIT.to_string())];
    for name in exits.iter().cloned().map(Some).chain(born_with) {
        edge_add(
            tx,
            AutomationPictureOwner::Action,
            step.id,
            name.as_deref(),
            EdgeTarget::Exit(name.clone()),
            None,
        )?;
    }
    for (name, kind, required) in inputs {
        port_add(
            tx,
            AutomationPortOwner::Action,
            action.id,
            AutomationPortDirection::In,
            name,
            *kind,
            *required,
        )?;
        port_add(
            tx,
            AutomationPortOwner::Step,
            step.id,
            AutomationPortDirection::In,
            name,
            *kind,
            *required,
        )?;
        wire_add(
            tx,
            AutomationPictureOwner::Action,
            ACTION_BOUNDARY,
            None,
            name,
            step.id,
            name,
        )?;
    }
    action_set_entry(tx, action.id, Some(step.id))
}

/// Reorder a library action within its own library.
pub fn action_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationAction> {
    let before = live_action(tx, id)?;
    let sibs = read::automation_action_siblings(tx.conn(), before.project_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(&before), record::automation_action(&after))?;
    Ok(after)
}

/// **Move a library action to another library** — the device's own (`None`) or one project's — and put
/// it at the bottom there. Nothing under it moves with it, because nothing under it names a library:
/// its steps, declarations and pictures all hang off the action, and the reach of each is walked through
/// it.
///
/// **Refused while a placement would be left out of reach** of the library it lands in: an automation
/// reaches its own project's library and the device's ([`checked_action`]), so into project P the
/// action may carry only placements on P's automations. Out to the device's library is never refused.
/// The refusal names every automation that stands in the way and the project it is in — the same shape
/// as [`action_delete`]'s — and nothing is copied to get round it: two copies of one action would be
/// two things to keep in step (`AMB-D-954`).
pub fn action_set_scope(
    tx: &WriteTx<'_>,
    id: i64,
    project_id: Option<i64>,
) -> Result<AutomationAction> {
    let before = live_action(tx, id)?;
    if before.project_id == project_id {
        return Ok(before);
    }
    rewritable(tx, Def::Action(id))?;
    if let Some(project_id) = project_id {
        if read::project(tx.conn(), project_id)?.is_none() {
            return Err(crate::ops::project::NOUN.not_found(project_id.to_string()));
        }
        let elsewhere = automations_placing_outside(tx, id, project_id)?;
        if !elsewhere.is_empty() {
            let project = read::project_name(tx.conn(), project_id)?.unwrap_or_default();
            let said: Vec<String> = elsewhere.iter().map(|one| one.said.clone()).collect();
            let names: Vec<String> = elsewhere.iter().map(|one| one.name.clone()).collect();
            return Err(Error::Invalid(
                Msg::new(format!(
                    "action '{id}' is placed on automations of other projects — {} — take it off them \
                     before moving it into project {}",
                    said.join(", "),
                    crate::idref::project(project_id),
                ))
                .coded(ErrorCode::InvalidActionPlacedElsewhere)
                .with("automations", names.join(", "))
                .with("project", project),
            ));
        }
    }
    let sibs = read::automation_action_siblings(tx.conn(), project_id, Some(id))?;
    let mut after = before.clone();
    after.project_id = project_id;
    after.order_key = place(&sibs, &Position::Bottom)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_action(&before), record::automation_action(&after))?;
    Ok(after)
}

/// The automations outside `project_id` that place this action, each named once with its project —
/// `automation '<name>' (<id>) in project <ref> '<name>'`, in the order the placements were made.
/// One automation outside the project that stands in the way: said in full for the English sentence,
/// and by its name alone for the screen's, which draws the project it is moving into beside it.
struct Outside {
    said: String,
    name: String,
}

fn automations_placing_outside(
    tx: &WriteTx<'_>,
    action_id: i64,
    project_id: i64,
) -> Result<Vec<Outside>> {
    let mut seen = Vec::new();
    let mut named = Vec::new();
    for placement in read::automation_placement_ids_using_action(tx.conn(), action_id)? {
        let placement = live_placement(tx, placement)?;
        let automation = live_automation(tx, placement.automation_id)?;
        if automation.project_id == project_id || seen.contains(&automation.id) {
            continue;
        }
        seen.push(automation.id);
        let project = read::project_name(tx.conn(), automation.project_id)?.unwrap_or_default();
        named.push(Outside {
            said: format!(
                "automation '{}' ({}) in project {} '{project}'",
                automation.name,
                automation.id,
                crate::idref::project(automation.project_id),
            ),
            name: automation.name,
        });
    }
    Ok(named)
}

/// **Save what is inside an action as its next version, once the action's own check passes.** Every op
/// that writes inside the action — its steps, the ways out, inputs and outputs, the settings it declares,
/// the edges and wires drawn inside it, the step it opens first, whether one run at a time may be inside
/// it — writes on its tables, and those are the draft. A change to a step is saved here too: a step has
/// no version of its own.
///
/// Refused as `not_ready` with [`automation_run::check_action`]'s reasons: only what the action answers
/// for on its own, since what is answered where it is placed belongs to each automation placing it.
/// Refused for a built-in, as [`action_version_add`] is — but the split by its input.
///
/// A draft with nothing changed since the newest version saves nothing, and that version is what comes
/// back.
///
/// **An action still being created finishes its creation here** (`AMB-D-1005`): its first save makes
/// version 1, and the placements standing on it with no version are pointed at that version. One that
/// already holds a version with nothing new since — a store upgraded to v94 saved every written action —
/// finishes on that version. An empty one is refused by the check like any other, so it stays being
/// created.
pub fn action_save(tx: &WriteTx<'_>, action_id: i64) -> Result<AutomationActionVersion> {
    let action = live_action(tx, action_id)?;
    rewritable_for(tx, Def::Action(action_id), Rewrite::Around)?;
    let unmet = automation_run::check_action(tx.conn(), action_id)?;
    if !unmet.is_empty() {
        return Err(automation_run::not_ready_to_save_action(&action.name, &unmet));
    }
    let latest = read::automation_action_version_latest(tx.conn(), action_id)?;
    room_paths_checked(tx.conn(), action_id)?;
    let unchanged = match latest {
        Some(latest) if ActionDef::live(tx.conn(), action_id)?.is(&latest)? => Some(latest),
        _ => None,
    };
    let saved = match unchanged {
        Some(latest) => latest,
        None => action_version_add(tx, action_id)?,
    };
    if action.draft {
        finish_creating(tx, &action, saved.version)?;
    }
    Ok(saved)
}

/// Lower an action's `draft` and point every placement standing on it with no version at `version` —
/// what the first save of an action still being created does on top of saving it.
fn finish_creating(tx: &WriteTx<'_>, before: &AutomationAction, version: i64) -> Result<()> {
    let after = AutomationAction { draft: false, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation_action(before), record::automation_action(&after))?;
    for id in read::automation_placement_ids_using_action(tx.conn(), before.id)? {
        let placed = live_placement(tx, id)?;
        if placed.version.is_some() {
            continue;
        }
        let pointed = AutomationPlacement { version: Some(version), updated_at: Timestamp::now(), ..placed.clone() };
        emit_update(tx, record::automation_placement(&placed), record::automation_placement(&pointed))?;
    }
    Ok(())
}

/// **Does what is inside the action hold anything its newest saved version does not?** For an action
/// nobody has saved, any step at all is unsaved. Its name, notes and place in the library are not part
/// of a version, so writing them leaves this as it was.
pub fn action_unsaved(conn: &Connection, action_id: i64) -> Result<bool> {
    read::automation_action(conn, action_id)?.ok_or_else(|| not_found("action", action_id))?;
    let draft = ActionDef::live(conn, action_id)?;
    match read::automation_action_version_latest(conn, action_id)? {
        Some(latest) => Ok(!draft.is(&latest)?),
        None => Ok(!draft.steps.is_empty()),
    }
}

/// **Throw away what is written inside the action since its newest version**, putting every row back as
/// that version holds it, under the id it was saved with (`AMB-D-961`). What was added since goes, what
/// was deleted since comes back, and what was rewritten is written back. Its name, notes and place in
/// the library are not part of a version, so they stay as they are.
///
/// Not refused while a run of an automation placing it goes on (`AMB-D-1015`): the run reads its own
/// copy. Refused for an action nobody has saved, since there is nothing to go back to, and for a
/// built-in, as [`action_save`] is — but the split by its input.
///
/// A draft with nothing changed since the newest version writes nothing. The version gone back to is
/// what comes back.
pub fn action_discard(tx: &WriteTx<'_>, action_id: i64) -> Result<AutomationActionVersion> {
    let action = live_action(tx, action_id)?;
    rewritable_for(tx, Def::Action(action_id), Rewrite::Around)?;
    let Some(saved) = read::automation_action_version_latest(tx.conn(), action_id)? else {
        return Err(Error::invalid(format!(
            "action '{}' has never been saved, so there is no saved version to go back to",
            action.name
        )));
    };
    let draft = ActionDef::live(tx.conn(), action_id)?;
    if draft.is(&saved)? {
        return Ok(saved);
    }
    // `entry_step_id` is `RESTRICT`, which bites at the statement, so the entry is moved off a step that
    // is about to go before the steps are put back. Whether one run at a time may be inside it is
    // written on the same row, so it goes back in the same write.
    if action.entry_step_id != saved.entry_step_id || action.one_at_a_time != saved.one_at_a_time {
        let mut after = action.clone();
        after.entry_step_id = saved.entry_step_id;
        after.one_at_a_time = saved.one_at_a_time;
        after.updated_at = Timestamp::now();
        emit_update(tx, record::automation_action(&action), record::automation_action(&after))?;
    }
    restore_rows(tx, &draft.wires, &saved.wires, record::automation_wire)?;
    restore_rows(tx, &draft.edges, &saved.edges, record::automation_edge)?;
    restore_rows(tx, &draft.files, &saved.files, record::automation_step_file)?;
    restore_rows(tx, &draft.mcp, &saved.mcp, record::automation_step_mcp)?;
    restore_rows(tx, &draft.ports, &saved.ports, record::automation_port)?;
    restore_rows(tx, &draft.exits, &saved.exits, record::automation_exit)?;
    restore_rows(tx, &draft.cfgs, &saved.cfgs, record::automation_cfg)?;
    restore_rows(tx, &draft.steps, &saved.steps, record::automation_action_step)?;
    Ok(saved)
}

/// **What is inside one action** — the steps, the files each step is handed to read, the MCP servers each
/// clean-room step is handed, the ways out of the action and of each step, the inputs and the outputs on
/// those ways out, the settings the action declares, the edges and wires drawn inside it, the step it
/// opens first, and whether one run at a time may be inside it. Read either off the action's rows as
/// they stand now ([`Self::live`]) or off one saved version of it, and asked the same way either way.
#[derive(Clone, Debug, Default)]
pub(crate) struct ActionDef {
    pub action_id: i64,
    pub entry_step_id: Option<i64>,
    pub one_at_a_time: bool,
    pub steps: Vec<AutomationStep>,
    pub files: Vec<AutomationStepFile>,
    pub mcp: Vec<AutomationStepMcp>,
    pub exits: Vec<AutomationExit>,
    pub ports: Vec<AutomationPort>,
    pub cfgs: Vec<AutomationCfg>,
    pub edges: Vec<AutomationEdge>,
    pub wires: Vec<AutomationWire>,
}

impl ActionDef {
    /// The action as its rows stand now. Each list is in display order.
    pub fn live(conn: &Connection, action_id: i64) -> Result<Self> {
        let (into, out_of) = (AutomationPortDirection::In, AutomationPortDirection::Out);
        let steps = read::automation_action_steps_of(conn, action_id)?;
        let mut exits = read::automation_exits_of(conn, AutomationOwner::Action, action_id)?;
        let mut ports = read::automation_ports_of(conn, AutomationPortOwner::Action, action_id, into)?;
        let mut files = Vec::new();
        let mut mcp = Vec::new();
        for step in &steps {
            files.extend(read::automation_step_files_of(conn, step.id)?);
            mcp.extend(read::automation_step_mcps_of(conn, step.id)?);
            exits.extend(read::automation_exits_of(conn, AutomationOwner::Step, step.id)?);
            ports.extend(read::automation_ports_of(conn, AutomationPortOwner::Step, step.id, into)?);
        }
        let exit_ids: Vec<i64> = exits.iter().map(|exit| exit.id).collect();
        ports.extend(read::automation_ports_of_owners(conn, AutomationPortOwner::Exit, &exit_ids, out_of)?);
        let action = read::automation_action(conn, action_id)?;
        Ok(Self {
            action_id,
            entry_step_id: action.as_ref().and_then(|a| a.entry_step_id),
            one_at_a_time: action.is_some_and(|a| a.one_at_a_time),
            steps,
            files,
            mcp,
            exits,
            ports,
            cfgs: read::automation_cfgs_of(conn, AutomationCfgOwner::Action, action_id)?,
            edges: read::automation_edges_of(conn, AutomationPictureOwner::Action, action_id)?,
            wires: read::automation_wires_of(conn, AutomationPictureOwner::Action, action_id)?,
        })
    }

    /// **The action as one placement stands on it** — the saved version the placement points at, or the
    /// rows as they stand where it points at none: a built-in, whose `action_id` already names one
    /// version (`AMB-D-1000`), and an action nobody has saved yet.
    pub fn placed(conn: &Connection, placement: &AutomationPlacement) -> Result<Self> {
        let Some(version) = placement.version else {
            return Self::live(conn, placement.action_id);
        };
        let saved = read::automation_action_version(conn, placement.action_id, version)?.ok_or_else(|| {
            Error::not_found(format!("version {version} of action '{}' not found", placement.action_id))
        })?;
        Ok(Self {
            action_id: saved.action_id,
            entry_step_id: saved.entry_step_id,
            one_at_a_time: saved.one_at_a_time,
            steps: serde_json::from_str(&saved.steps)?,
            // A row written without the column holds its default, `''`: a step handed nothing.
            files: if saved.files.is_empty() { Vec::new() } else { serde_json::from_str(&saved.files)? },
            mcp: if saved.mcp.is_empty() { Vec::new() } else { serde_json::from_str(&saved.mcp)? },
            exits: serde_json::from_str(&saved.exits)?,
            ports: serde_json::from_str(&saved.ports)?,
            cfgs: serde_json::from_str(&saved.cfgs)?,
            edges: serde_json::from_str(&saved.edges)?,
            wires: serde_json::from_str(&saved.wires)?,
        })
    }

    /// The files one step is handed to read, in display order.
    pub fn files_of(&self, step_id: i64) -> Vec<AutomationStepFile> {
        self.files.iter().filter(|f| f.step_id == step_id).cloned().collect()
    }

    /// The MCP servers one step is handed, in display order.
    pub fn mcp_of(&self, step_id: i64) -> Vec<AutomationStepMcp> {
        self.mcp.iter().filter(|m| m.step_id == step_id).cloned().collect()
    }

    /// The ways out one owner inside the action declares, in display order.
    pub fn exits_of(&self, owner_kind: AutomationOwner, owner_id: i64) -> Vec<AutomationExit> {
        self.exits.iter().filter(|x| x.owner_kind == owner_kind && x.owner_id == owner_id).cloned().collect()
    }

    /// The ways out of the action itself.
    pub fn action_exits(&self) -> Vec<AutomationExit> {
        self.exits_of(AutomationOwner::Action, self.action_id)
    }

    /// The way out under this id, where one owner inside the action declares it.
    pub fn exit(&self, id: i64) -> Option<&AutomationExit> {
        self.exits.iter().find(|x| x.id == id)
    }

    /// One owner's way out under this name — `None` for [`DONE_EXIT`].
    pub fn exit_by_name(
        &self,
        owner_kind: AutomationOwner,
        owner_id: i64,
        name: Option<&str>,
    ) -> Option<AutomationExit> {
        let name = name.unwrap_or(DONE_EXIT);
        self.exits_of(owner_kind, owner_id).into_iter().find(|x| x.name == name)
    }

    /// The ports one owner inside the action declares in one direction, in display order.
    pub fn ports_of(
        &self,
        owner_kind: AutomationPortOwner,
        owner_id: i64,
        direction: AutomationPortDirection,
    ) -> Vec<AutomationPort> {
        self.ports
            .iter()
            .filter(|p| p.owner_kind == owner_kind && p.owner_id == owner_id && p.direction == direction)
            .cloned()
            .collect()
    }

    /// The inputs of the action itself.
    pub fn action_inputs(&self) -> Vec<AutomationPort> {
        self.ports_of(AutomationPortOwner::Action, self.action_id, AutomationPortDirection::In)
    }

    /// What one way out hands on.
    pub fn outs_of(&self, exit_id: i64) -> Vec<AutomationPort> {
        self.ports_of(AutomationPortOwner::Exit, exit_id, AutomationPortDirection::Out)
    }

    /// One owner's port of this name, facing this way.
    pub fn port_by_name(
        &self,
        owner_kind: AutomationPortOwner,
        owner_id: i64,
        direction: AutomationPortDirection,
        name: &str,
    ) -> Option<AutomationPort> {
        self.ports_of(owner_kind, owner_id, direction).into_iter().find(|p| p.name == name)
    }

    /// What is set to happen after one step leaves through one way out.
    pub fn edge_for_exit(&self, from_id: i64, exit_id: i64) -> Option<&AutomationEdge> {
        self.edges.iter().find(|e| e.from_id == from_id && e.exit_id == exit_id)
    }

    /// The edges leaving one step, in display order.
    pub fn edges_from(&self, from_id: i64) -> impl Iterator<Item = &AutomationEdge> {
        self.edges.iter().filter(move |e| e.from_id == from_id)
    }

    /// Whether `saved` holds what is inside the action, row for row — compared as [`Picture::is`]
    /// compares an automation's.
    fn is(&self, saved: &AutomationActionVersion) -> Result<bool> {
        Ok(self.entry_step_id == saved.entry_step_id
            && self.one_at_a_time == saved.one_at_a_time
            && same_rows(&self.steps, &saved.steps)?
            && same_rows(&self.files, &saved.files)?
            && same_rows(&self.mcp, &saved.mcp)?
            && same_rows(&self.exits, &saved.exits)?
            && same_rows(&self.ports, &saved.ports)?
            && same_rows(&self.cfgs, &saved.cfgs)?
            && same_rows(&self.edges, &saved.edges)?
            && same_rows(&self.wires, &saved.wires)?)
    }

    /// [`lines_back`] of the picture inside the action.
    pub fn lines_back(&self) -> BTreeSet<i64> {
        let boxes: Vec<i64> = self.steps.iter().map(|s| s.id).collect();
        lines_back(self.entry_step_id.as_slice(), &boxes, &self.edges)
    }
}

/// Whether `rows` are the rows a version saved as `saved`.
fn same_rows<T: serde::Serialize>(rows: &[T], saved: &str) -> Result<bool> {
    let saved: serde_json::Value = serde_json::from_str(saved).map_err(Error::from)?;
    Ok(serde_json::to_value(rows).map_err(Error::from)? == saved)
}

/// Make one table's `rows` the rows a version saved as `saved`: a row the version does not hold is
/// deleted, one it holds that is gone is written again under its own id, and one that differs is written
/// back. Only the rows that differ are touched, so a row the version still holds keeps standing.
fn restore_rows<T: serde::de::DeserializeOwned>(
    tx: &WriteTx<'_>,
    rows: &[T],
    saved: &str,
    to_record: fn(&T) -> record::Record,
) -> Result<()> {
    let saved: Vec<T> = serde_json::from_str(saved).map_err(Error::from)?;
    let saved: BTreeMap<i64, record::Record> =
        saved.iter().map(to_record).map(|row| (row.id, row)).collect();
    let mut now = BTreeMap::new();
    for row in rows {
        let row = to_record(row);
        if !saved.contains_key(&row.id) {
            tx.delete_record(row.dataset, row.id)?;
            continue;
        }
        now.insert(row.id, row);
    }
    for (id, row) in saved {
        match now.remove(&id) {
            Some(before) => emit_update(tx, before, row)?,
            None => emit_create(tx, row)?,
        }
    }
    Ok(())
}

/// **Write what is inside an action down as its next version** ([`ActionDef`]), without asking
/// whether it is ready — [`action_save`] is the op that asks. The copy is never rewritten: writing on in
/// the action changes its tables and leaves this as it was.
///
/// Every row goes in as its own record under its own id, so the lines in the copy key their ways out and
/// ports exactly as the rows did (`AMB-D-961`). The number is one past the action's newest, and 1 for
/// its first.
///
/// Refused for a built-in: its versions are actions of their own (`AMB-D-1000`). The split by its input
/// is the exception, saved as a person's action is (`AMB-D-1234`).
pub fn action_version_add(tx: &WriteTx<'_>, action_id: i64) -> Result<AutomationActionVersion> {
    live_action(tx, action_id)?;
    rewritable_for(tx, Def::Action(action_id), Rewrite::Around)?;
    let conn = tx.conn();
    let def = ActionDef::live(conn, action_id)?;
    let version = read::automation_action_version_latest(conn, action_id)?.map_or(1, |v| v.version + 1);
    let now = Timestamp::now();
    let saved = AutomationActionVersion {
        id: read::next_id(conn, "automation_action_version")?,
        action_id,
        version,
        entry_step_id: def.entry_step_id,
        steps: serde_json::to_string(&def.steps).map_err(Error::from)?,
        exits: serde_json::to_string(&def.exits).map_err(Error::from)?,
        ports: serde_json::to_string(&def.ports).map_err(Error::from)?,
        cfgs: serde_json::to_string(&def.cfgs).map_err(Error::from)?,
        edges: serde_json::to_string(&def.edges).map_err(Error::from)?,
        wires: serde_json::to_string(&def.wires).map_err(Error::from)?,
        one_at_a_time: def.one_at_a_time,
        files: serde_json::to_string(&def.files).map_err(Error::from)?,
        mcp: serde_json::to_string(&def.mcp).map_err(Error::from)?,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_action_version(&saved))?;
    Ok(saved)
}

/// Delete a library action with everything inside it — the picture its steps are drawn into, the steps
/// with their own declarations, the ways out, ports and settings the action declared, and the versions
/// saved of it.
///
/// **Refused while it is placed**, naming how many placements: the placement would be left standing on
/// nothing, and what should stand there instead is not this op's to guess.
///
/// **Refused, too, while a run still going reads it** — a `running` or `paused` run whose version uses
/// the action, even once the action is taken off every picture ([`runs_reading_action`]). The run goes
/// by the version it was launched with (`AMB-D-1219`), and that version would stand on nothing. A run
/// that is over is not asked.
pub fn action_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let action = live_action(tx, id)?;
    rewritable_for(tx, Def::Action(id), Rewrite::Delete)?;
    let users = read::automation_placement_ids_using_action(tx.conn(), id)?;
    if !users.is_empty() {
        return Err(Error::Invalid(
            Msg::new(format!(
                "{} placement(s) stand on this action — take them off the pictures they are on before \
                 deleting it",
                users.len()
            ))
            .coded(ErrorCode::InvalidActionStillPlaced)
            .with("count", users.len()),
        ));
    }
    let runs = runs_reading_action(tx.conn(), id)?;
    if !runs.is_empty() {
        let ids: Vec<String> = runs.iter().map(i64::to_string).collect();
        return Err(Error::invalid(format!(
            "{} run(s) still going read this action (run {}) — let them finish or cancel them before \
             deleting it",
            runs.len(),
            ids.join(", ")
        )));
    }
    for wire in read::automation_wire_ids(tx.conn(), AutomationPictureOwner::Action, id)? {
        tx.delete_record("automation_wire", wire)?;
    }
    for edge in read::automation_edge_ids(tx.conn(), AutomationPictureOwner::Action, id)? {
        tx.delete_record("automation_edge", edge)?;
    }
    // The entry is a reference into the steps that are about to go, so it is dropped before them. It is
    // written unchecked: a built-in whose insides are Amenbo's (`split_by_value`) is still deleted whole.
    if action.entry_step_id.is_some() {
        write_entry(tx, &action, None)?;
    }
    for step in read::automation_action_step_ids(tx.conn(), id)? {
        delete_step_row(tx, step)?;
    }
    delete_declarations(tx, AutomationOwner::Action, AutomationPortOwner::Action, id)?;
    delete_cfgs(tx, AutomationCfgOwner::Action, id)?;
    for version in read::automation_action_version_ids(tx.conn(), id)? {
        tx.delete_record("automation_action_version", version)?;
    }
    tx.delete_record("automation_action", id)?;
    Ok(())
}

/// **The runs still going that read one action** — each `running` or `paused` run, in every project,
/// whose version uses it. The version is the one the run points at now
/// ([`crate::model::AutomationRun::automation_version`]): a run picked up again goes by the newer
/// version, and the version an earlier round ran on is not asked.
///
/// The version says which actions its placements stand on. A run that points at no version, or at one
/// no longer kept, reads nothing.
fn runs_reading_action(conn: &Connection, action_id: i64) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for run_id in read::automation_run_ids_under_way_everywhere(conn)? {
        let Some(run) = read::automation_run(conn, run_id)? else { continue };
        let saved = match run.automation_version {
            Some(version) => read::automation_version_at(conn, run.automation_id, version)?,
            None => None,
        };
        let Some(saved) = saved else { continue };
        let reads = serde_json::from_str::<Vec<AutomationPlacement>>(&saved.placements)
            .map_err(Error::from)?
            .iter()
            .any(|placement| placement.action_id == action_id);
        if reads {
            out.push(run_id);
        }
    }
    Ok(out)
}

/// **Give up an action made on the spot** (`AMB-D-1005`) — the other way out of being still written.
/// The action goes, and so does every placement standing on it, in one act: what was made on the spot
/// was the pair, and half of it left behind is a picture nobody asked for.
///
/// **The lines go back to how they were before it was placed.** A line that ran into the placement is
/// pointed on to wherever the placement's own way out went, which is where it pointed before the
/// action was put in on it ([`splice_onto_edge`]); where the placement's way out says nothing, the way
/// out that led into it goes back to saying nothing ([`placement_insert_new_at_exit`]).
///
/// Refused for an action that is not being written: that one is kept, and taking it away is
/// [`action_delete`]'s, which asks first that nothing stands on it.
pub fn action_abandon(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let action = live_action(tx, id)?;
    if !action.draft {
        return Err(Error::invalid(format!(
            "action '{id}' is not being written, so there is nothing to give up — delete it with \
             `automation action-rm` once nothing stands on it"
        )));
    }
    for placement in read::automation_placement_ids_using_action(tx.conn(), id)? {
        take_off_as_before(tx, placement)?;
    }
    action_delete(tx, id)
}

/// Take a placement off and join the lines that ran into it to where its way out went — the reverse of
/// [`splice_onto_edge`] and [`hang_on_exit`], for [`action_abandon`].
fn take_off_as_before(tx: &WriteTx<'_>, placement_id: i64) -> Result<()> {
    let owner_kind = AutomationPictureOwner::Automation;
    let placement = live_placement(tx, placement_id)?;
    let done = box_exit(tx, owner_kind, placement_id, None)?;
    let onward = read::automation_edge_for_exit(tx.conn(), owner_kind, placement_id, done.id)?
        .filter(|edge| edge.to_id != Some(placement_id));
    let into: Vec<AutomationEdge> = read::automation_edges_of(tx.conn(), owner_kind, placement.automation_id)?
        .into_iter()
        .filter(|edge| edge.ends == AutomationEnds::Go && edge.to_id == Some(placement_id))
        .filter(|edge| edge.from_id != placement_id)
        .collect();
    for edge in into {
        let Some(onward) = &onward else {
            edge_delete(tx, edge.id)?;
            continue;
        };
        // The limit the line carried into the placement is the one it carried before, so a line going
        // on to a box keeps it; one that closes or stops the run carries none.
        let limit = match onward.ends {
            AutomationEnds::Go => None,
            _ => Some(None),
        };
        edge_update(tx, edge.id, Some(edge_target(tx, onward)?), limit)?;
    }
    placement_delete(tx, placement_id)
}

// ───────────────────────────── the automation itself ─────────────────────────────

/// What a new automation is made of. What its steps are told before their own prompts is not part of
/// it: that is Amenbo's own ([`crate::agents::preamble`]).
#[derive(Clone, Debug, Default)]
pub struct NewAutomation {
    pub name: String,
    pub notes: String,
    /// Where a failed round is filed, or `None` to say later. The one role a new automation is born
    /// with has no id until it is made, so only a person can be named here.
    pub failures_to: Option<FailuresTo>,
}

/// Create an automation. It is born with nothing placed on it and no entry, with one role
/// (`born_role`), and with nobody to file a failed round to unless `new` names a person; what refuses
/// to launch it is the launch check, not this.
pub fn add(tx: &WriteTx<'_>, project_id: i64, new: NewAutomation) -> Result<Automation> {
    let automation = add_with_no_role(tx, project_id, new)?;
    role_add(tx, automation.id, born_role(&automation))?;
    Ok(automation)
}

/// **The role an automation is born with**: named after it (its name with the suffix that reads "the one
/// in charge of"), one in it, starting nowhere.
/// An automation always has at least one role ([`role_delete`] keeps the last), and this is the first.
/// Its name is only a placeholder, to be changed like any role's.
pub(crate) fn born_role(automation: &Automation) -> NewRole {
    NewRole { name: format!("{}の係", automation.name), ..NewRole::default() }
}

/// [`add`], with no role yet — for a caller that defines the roles itself and makes sure there is one
/// by the time it is done (`ops::automation_import`).
pub(crate) fn add_with_no_role(tx: &WriteTx<'_>, project_id: i64, new: NewAutomation) -> Result<Automation> {
    let name = checked_name("automation", &new.name)?;
    if read::project(tx.conn(), project_id)?.is_none() {
        return Err(crate::ops::project::NOUN.not_found(project_id.to_string()));
    }
    let sibs = read::automation_siblings(tx.conn(), project_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation")?;
    checked_failures_to(tx, id, new.failures_to)?;
    let automation = Automation {
        id,
        project_id,
        name,
        notes: new.notes,
        archived: false,
        failures_to: new.failures_to,
        failure_values: Vec::new(),
        export_only: false,
        triggers: Vec::new(),
        stopped: false,
        run_limit: None,
        prioritized: false,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation(&automation))?;
    Ok(automation)
}

/// A failed round of an automation is filed to a person or to one of **its own** roles — a role of
/// another automation is not one this automation's runs know — and to a role whose round starts by a
/// task: one a trigger starts takes no task, so the task filed would never be worked (`AMB-D-1142`).
fn checked_failures_to(tx: &WriteTx<'_>, automation_id: i64, to: Option<FailuresTo>) -> Result<()> {
    let Some(FailuresTo::Role { role_id }) = to else { return Ok(()) };
    let role = live_role(tx, role_id)?;
    if role.automation_id != automation_id {
        return Err(Error::invalid(format!(
            "role '{role_id}' belongs to another automation, so a failed round of this one cannot be filed \
             to it"
        )));
    }
    if role.starts_by == RoleStart::Trigger {
        return Err(Error::invalid(format!(
            "role '{}' starts its round by a trigger and takes no task, so a failed round cannot be filed to \
             it — choose a role that starts by a task, or a person",
            role.name
        )));
    }
    Ok(())
}

/// The task a trigger files is worked under one of **its own automation's** roles — a role of another
/// automation is not one this automation's runs know.
fn checked_trigger_role(conn: &Connection, automation_id: i64, role_id: Option<i64>) -> Result<()> {
    let Some(role_id) = role_id else { return Ok(()) };
    if role_in(conn, role_id)?.automation_id != automation_id {
        return Err(Error::invalid(format!(
            "role '{role_id}' belongs to another automation, so the task this one's trigger files cannot be \
             worked under it"
        )));
    }
    Ok(())
}

/// Change an automation's name, notes, whether it is archived, where a failed round is filed, or the
/// classification a failed round's task is filed with. Only the `Some` fields are written. Archiving
/// takes nothing away: it is what keeps an automation nobody launches any more out of the lists. A run of
/// the automation going on does not stop it. How many of its tasks go at once is not written here: it is
/// its roles' headcount ([`role_update`]), and the most runs that go at once across them
/// ([`run_limit_set`]). `failures_to` is `Some(Some(to))` to file failed rounds to a
/// person or to one of the automation's own roles, and `Some(None)` to leave it unsaid again, which the
/// launch check refuses.
///
/// `failure_values` is `Some(values)` to have the classification be exactly those values — `Some(&[])`
/// for none ([`failure_values_set`]). An axis the project requires left with no value is written as it
/// is: the save and the launch are what refuse it ([`automation_run::check`]), so a person can fill the
/// axes one at a time.
pub fn update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    notes: Option<&str>,
    archived: Option<bool>,
    failures_to: Option<Option<FailuresTo>>,
    failure_values: Option<&[i64]>,
) -> Result<Automation> {
    let before = live_automation(tx, id)?;
    let mut after = before.clone();
    if let Some(name) = name {
        after.name = checked_name("automation", name)?;
    }
    if let Some(notes) = notes {
        after.notes = notes.to_string();
    }
    if let Some(archived) = archived {
        after.archived = archived;
    }
    if let Some(to) = failures_to {
        checked_failures_to(tx, id, to)?;
        after.failures_to = to;
    }
    if let Some(values) = failure_values {
        after.failure_values = failure_values_set(tx, &before, values)?;
    }
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation(&before), record::automation(&after))?;
    Ok(after)
}

/// **Have the most runs of an automation that go at once, across its roles, be `limit`** — from 1 up to
/// [`MAX_RUN_LIMIT`], or `None` for no limit, where as many go as the roles' headcounts come to
/// (`AMB-D-1145`). It is part of the draft, as a role's headcount is: it is saved with the next version,
/// and a launch copies it from the newest one when it opens. A launch under way keeps the limit it holds
/// ([`crate::ops::automation_run::launch_limit_set`]).
///
/// A limit the automation already holds is answered as it stands, and nothing is written.
pub fn run_limit_set(tx: &WriteTx<'_>, id: i64, limit: Option<u32>) -> Result<Automation> {
    let before = live_automation(tx, id)?;
    rewritable(tx, Def::Automation(id))?;
    let limit = limit.map(checked_run_limit).transpose()?;
    if before.run_limit == limit {
        return Ok(before);
    }
    let after = Automation { run_limit: limit, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation(&before), record::automation(&after))?;
    Ok(after)
}

/// **Rank the roles of an automation, or stop ranking them** (`AMB-D-1267`). Ranked, the role higher in
/// the ranking ([`AutomationRole::priority`]) takes the next seat where the run limit holds the roles
/// back; unranked, the longest waiting does (`AMB-D-1145`). It is part of the draft, as the run limit is,
/// and is set apart from it: an automation with no limit may be ranked too.
///
/// **Turned on for the first time, it numbers the roles in the order they are defined in.** Turned off,
/// the numbers stay where they are, so turning it on again finds the ranking it left.
///
/// A value the automation already holds is answered as it stands, and nothing is written.
pub fn prioritized_set(tx: &WriteTx<'_>, id: i64, on: bool) -> Result<Automation> {
    let before = live_automation(tx, id)?;
    rewritable(tx, Def::Automation(id))?;
    if before.prioritized == on {
        return Ok(before);
    }
    if on {
        ranked_roles(tx, id)?;
    }
    let after = Automation { prioritized: on, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation(&before), record::automation(&after))?;
    Ok(after)
}

/// **Rank the roles of an automation in the order `role_ids` names them**, the first the top
/// (`AMB-D-1267`). Every role of the automation is named once, and nothing else: one left out, named
/// twice or of another automation is refused, and nothing is written. Answers the roles in their new
/// ranking. Whether the automation is ranked ([`prioritized_set`]) is left as it is.
pub fn priority_order_set(tx: &WriteTx<'_>, automation_id: i64, role_ids: &[i64]) -> Result<Vec<AutomationRole>> {
    let automation = live_automation(tx, automation_id)?;
    rewritable(tx, Def::Automation(automation_id))?;
    let mut roles = read::automation_roles_of(tx.conn(), automation_id)?;
    let mut ranked = Vec::with_capacity(roles.len());
    for &id in role_ids {
        let Some(at) = roles.iter().position(|r| r.id == id) else {
            return Err(Error::invalid(format!(
                "role '{id}' is named twice, or is not a role of automation '{}' — name each of its roles once",
                automation.name
            )));
        };
        ranked.push(roles.remove(at));
    }
    if let Some(left_out) = roles.first() {
        return Err(Error::invalid(format!(
            "role '{}' of automation '{}' is left out — name each of its roles once",
            left_out.name, automation.name
        )));
    }
    rerank(tx, ranked)
}

/// **Move one role to `priority` in the ranking of its automation's roles** (1 the top,
/// `AMB-D-1267`), the roles between where it was and where it goes each moving one place to make room.
/// A number past how many roles there are is refused. Where no role is numbered yet, they are numbered
/// in the order they are defined in first. Answers the roles in their new ranking. Whether the
/// automation is ranked ([`prioritized_set`]) is left as it is.
pub fn role_priority_set(tx: &WriteTx<'_>, role_id: i64, priority: u32) -> Result<Vec<AutomationRole>> {
    let role = live_role(tx, role_id)?;
    rewritable(tx, Def::Automation(role.automation_id))?;
    let mut roles = read::automation_roles_of(tx.conn(), role.automation_id)?;
    let to = usize::try_from(priority).ok().filter(|n| (1..=roles.len()).contains(n)).ok_or_else(|| {
        Error::invalid(format!(
            "role '{}' cannot be ranked {priority}: its automation has {} roles, ranked from 1",
            role.name,
            roles.len()
        ))
    })?;
    rank_order(&mut roles);
    let at = roles.iter().position(|r| r.id == role_id).ok_or_else(|| not_found("role", role_id))?;
    let moved = roles.remove(at);
    roles.insert(to - 1, moved);
    rerank(tx, roles)
}

/// **The roles of an automation in their ranking**, numbering them in the order they are defined in
/// where none is numbered yet.
fn ranked_roles(tx: &WriteTx<'_>, automation_id: i64) -> Result<Vec<AutomationRole>> {
    let mut roles = read::automation_roles_of(tx.conn(), automation_id)?;
    rank_order(&mut roles);
    rerank(tx, roles)
}

/// Put roles read in the order they are defined in into their ranking: the numbered first, by number,
/// then any not numbered, in the order they are defined in.
pub(crate) fn rank_order(roles: &mut [AutomationRole]) {
    roles.sort_by_key(|r| (r.priority.is_none(), r.priority));
}

/// Number `roles` 1, 2, 3… in the order given, writing only the ones whose number moves. Answers them
/// as they now stand. A role's `updated_at` stays where it was: the ranking is the automation's, not the
/// role's own, so roles ranked back to the order saved leave nothing to save ([`unsaved`]).
fn rerank(tx: &WriteTx<'_>, roles: Vec<AutomationRole>) -> Result<Vec<AutomationRole>> {
    let mut ranked = Vec::with_capacity(roles.len());
    for (n, before) in (1u32..).zip(roles) {
        if before.priority == Some(n) {
            ranked.push(before);
            continue;
        }
        let after = AutomationRole { priority: Some(n), ..before.clone() };
        emit_update(tx, record::automation_role(&before), record::automation_role(&after))?;
        ranked.push(after);
    }
    Ok(ranked)
}

/// **Have the classification a failed round's task is filed with be exactly `values`** — value ids, at
/// most one per axis. A value the automation already holds keeps its row; one it no longer names is taken
/// off, and one newly named is written. Answers the rows as they now stand, in the order they were
/// written.
///
/// Refused, with nothing written: a value that is not there, one of another project's axes, one of an
/// axis that classifies decisions only (a task cannot carry it), two values of one axis, and a closed
/// value the automation does not hold already (`AMB-D-829`) — closing retires a value from what is newly
/// filed under it, and one the automation held before it closed is what it already said.
fn failure_values_set(
    tx: &WriteTx<'_>,
    automation: &Automation,
    values: &[i64],
) -> Result<Vec<AutomationFailureValue>> {
    let conn = tx.conn();
    let mut wanted: Vec<(i64, i64)> = Vec::new();
    for &value_id in values {
        let value = read::dimension_value(conn, value_id)?
            .ok_or_else(|| crate::ops::dimension::VALUE_NOUN.not_found(value_id.to_string()))?;
        let axis = read::dimension(conn, value.dimension_id)?
            .ok_or_else(|| crate::ops::dimension::NOUN.not_found(value.dimension_id.to_string()))?;
        crate::ops::guard_same_project(
            Some(automation.project_id),
            Some(axis.project_id),
            "the classification a failed round's task is filed with",
        )?;
        if !axis.applies_to.on_task() {
            return Err(Error::invalid(format!(
                "'{}' classifies decisions only, so a failed round's task cannot be filed under '{}'",
                axis.name, value.name
            )));
        }
        if wanted.iter().any(|&(on, _)| on == axis.id) {
            return Err(Error::invalid(format!(
                "two values of '{}' are named, and a failed round's task is filed under one value of an axis",
                axis.name
            )));
        }
        let held = automation.failure_values.iter().any(|v| v.value_id == value_id);
        if value.closed && !held {
            return Err(crate::ops::dimension::value_is_closed(&axis.name, &value.name));
        }
        wanted.push((axis.id, value_id));
    }
    for old in &automation.failure_values {
        if !wanted.iter().any(|&(_, value_id)| value_id == old.value_id) {
            tx.delete_record("automation_failure_value", old.id)?;
        }
    }
    let now = Timestamp::now();
    for &(dimension_id, value_id) in &wanted {
        if automation.failure_values.iter().any(|v| v.value_id == value_id) {
            continue;
        }
        let row = AutomationFailureValue {
            id: read::next_id(conn, "automation_failure_value")?,
            automation_id: automation.id,
            dimension_id,
            value_id,
            created_at: now,
            updated_at: now,
        };
        emit_create(tx, record::automation_failure_value(&row))?;
    }
    Ok(read::automation_failure_values_of(conn, automation.id)?)
}

/// **What a trigger is written as** ([`trigger_set`]): what it is called and the role the task it
/// files is worked under, when it files a task, the tasks it looks at and the program it asks first,
/// and what the task says. When it is next asked is not the writer's to say — it is counted from the
/// write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTrigger {
    /// [`AutomationTrigger::name`]. Trimmed; blank is kept blank.
    pub name: String,
    /// [`AutomationTrigger::role_id`] — one of this automation's own roles, or `None`.
    pub role_id: Option<i64>,
    pub when: TriggerWhen,
    pub condition: Option<TriggerCondition>,
    pub script: Option<NewScript>,
    pub task: NewTriggerTask,
    /// [`AutomationTrigger::values`] — the classification of the task it files, as value ids, at most one
    /// per axis: exactly these, the ones it had and no longer names taken off. Empty for none.
    pub values: Vec<i64>,
    /// [`AutomationTrigger::priority`] — `None` for none.
    pub priority: Option<Priority>,
    /// [`AutomationTrigger::at_binding_id`] — `None` for none chosen.
    pub at_binding_id: Option<i64>,
}

/// **What a trigger is written to hand on** ([`NewTrigger::task`]) — a [`TriggerTask`] as it is
/// written, the program's timeout left out where it is [`DEFAULT_SCRIPT_TIMEOUT_MINUTES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewTriggerTask {
    /// [`TriggerTask::Fixed`]. `data` is JSON, blank for none; `files` are full paths, a blank one left
    /// out; `key` is trimmed, blank for none.
    Fixed { title: String, notes: String, data: String, files: Vec<String>, key: String },
    /// [`TriggerTask::File`].
    File { path: String },
    /// [`TriggerTask::Script`].
    Script(NewScript),
    /// [`TriggerTask::Asked`] — only on a trigger that asks a script ([`NewTrigger::script`]).
    Asked,
}

/// **Have an automation's triggers be the one given** (`Some`), **or none** (`None`) — what files a task
/// on its own and starts a run of this automation with it ([`AutomationTrigger`]). Every trigger the
/// automation had is taken away, and the one given is written as its only one, enabled.
///
/// The first time it is asked is counted from now, so writing one files nothing on the spot; writing
/// it again counts afresh. A trigger asks no question of the picture here: a run it starts is checked
/// at launch as any other is, and one refused there files nothing ([`automation_run::fire`]).
///
/// Refused on an automation kept for export only, which is never launched. A title is refused blank
/// where the trigger files a task — aimed at a role started by a task, or at no role — and let be blank
/// where it is aimed at a role started by a trigger, which files none (`AMB-D-1133`, `AMB-D-1142`).
/// Data that is not JSON or is over [`MAX_TRIGGER_DATA_BYTES`] is refused, as is a file not named by its
/// full path; the files are not read here, but each time it starts a run (`AMB-D-1134`). A key is kept
/// trimmed, and kept even where the trigger files a task, which passes it over (`AMB-D-1142`). An `every` of
/// fewer than [`MIN_TRIGGER_EVERY_MINUTES`] minutes is refused. A condition is
/// refused where its filter names a `project:` — it counts inside the automation's project — or does
/// not read, which counting it once here finds out, and where it asks for fewer than none; a `tasks`
/// with no condition is refused. A script is refused as a script step's is ([`checked_script`]), and a
/// `script` with none is refused; it is not run here. What the task says is refused the same way: a
/// file not named by its full path, and a program that writes it as a script is; neither is read or
/// run here, so one missing now is only found out when the task is filed. Handing on what the trigger's
/// own script writes ([`NewTriggerTask::Asked`]) is refused on a trigger that asks no script. A role
/// that is not this automation's own is refused, whether the task is to be worked under it or the
/// condition counts the tasks worked under it. Taking triggers away from an automation that has none
/// writes nothing.
///
/// The classification, the priority and the folder of the task it files are refused on a trigger aimed
/// at a role started by a trigger, which files none. Where it files one, the classification is checked
/// as the one a failed round's task is filed with is ([`checked_trigger_values`]), and an axis the
/// project requires left with no value is refused ([`trigger_axes_empty`], `AMB-D-1136`) — the time
/// axis's value for today counting as given, since the task is filed under it then. Its folder is
/// refused where it is not one linked to the project, and where none is chosen while the project has
/// several linked ([`automation_builtin_make::filing_folder`], `AMB-D-1284`).
pub fn trigger_set(tx: &WriteTx<'_>, id: i64, trigger: Option<NewTrigger>) -> Result<Automation> {
    let before = live_automation(tx, id)?;
    if before.triggers.is_empty() && trigger.is_none() {
        return Ok(before);
    }
    if trigger.is_some() {
        refuse_trigger_on_export_only(&before)?;
    }
    let now = Timestamp::now();
    let written = trigger.map(|new| checked_trigger(tx.conn(), &before, new, now, &[], &[])).transpose()?;
    for old in &before.triggers {
        delete_trigger(tx, old)?;
    }
    let mut after = before;
    after.triggers = match written {
        None => Vec::new(),
        Some(mut trigger) => {
            emit_create(tx, record::automation_trigger(&trigger))?;
            trigger.values = trigger_values_write(tx, trigger.id, &[], &trigger.values)?;
            vec![trigger]
        }
    };
    Ok(after)
}

/// **Add a trigger to an automation**, after the triggers it already has, enabled. It is checked as
/// [`trigger_set`] says, and its first time to be asked is counted from now. The triggers already there
/// are left as they are.
pub fn trigger_add(tx: &WriteTx<'_>, automation_id: i64, new: NewTrigger) -> Result<AutomationTrigger> {
    let automation = live_automation(tx, automation_id)?;
    refuse_trigger_on_export_only(&automation)?;
    let sibs: Vec<(i64, String)> = automation.triggers.iter().map(|t| (t.id, t.order_key.clone())).collect();
    let mut trigger = checked_trigger(tx.conn(), &automation, new, Timestamp::now(), &sibs, &[])?;
    emit_create(tx, record::automation_trigger(&trigger))?;
    trigger.values = trigger_values_write(tx, trigger.id, &[], &trigger.values)?;
    Ok(trigger)
}

/// **Write one trigger afresh** — what it is called, its role, when it files a task, what it looks at
/// and asks first, what the task says, and its classification, priority and folder — checked as [`trigger_set`]
/// says, a closed value it already names let stay. It keeps its id, its place among the automation's
/// triggers, whether it is enabled, when it last filed a task and when it last could not start one, and
/// why ([`AutomationTrigger::last_refused`]). When it is next asked is counted afresh from now, as
/// writing it again with [`trigger_set`] does.
pub fn trigger_update(tx: &WriteTx<'_>, id: i64, new: NewTrigger) -> Result<AutomationTrigger> {
    let before = live_trigger(tx, id)?;
    let automation = live_automation(tx, before.automation_id)?;
    refuse_trigger_on_export_only(&automation)?;
    let now = Timestamp::now();
    let written = checked_trigger(tx.conn(), &automation, new, now, &[], &before.values)?;
    let mut after = AutomationTrigger {
        id: before.id,
        enabled: before.enabled,
        last_filed_at: before.last_filed_at,
        last_refused: before.last_refused.clone(),
        order_key: before.order_key.clone(),
        created_at: before.created_at,
        ..written
    };
    emit_update(tx, record::automation_trigger(&before), record::automation_trigger(&after))?;
    after.values = trigger_values_write(tx, after.id, &before.values, &after.values)?;
    Ok(after)
}

/// **A trigger as it would be written on automation `automation_id`, writing nothing** — checked as
/// [`trigger_set`] says, and refused where it would refuse it, so what a person has typed and not yet
/// saved can be tried ([`automation_run::trigger_draft`]). Its id is the one the next trigger written
/// would take, and its first time to be asked is counted from now; neither is kept anywhere, nor are the
/// rows of its classification, which carry no id of their own. It is checked as a new trigger is, so a
/// closed value is refused even where a trigger already written names it.
pub fn trigger_drafted(conn: &Connection, automation_id: i64, new: NewTrigger) -> Result<AutomationTrigger> {
    let automation = read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    refuse_trigger_on_export_only(&automation)?;
    checked_trigger(conn, &automation, new, Timestamp::now(), &[], &[])
}

/// **Take one trigger away from its automation.** The others are left as they are, and the tasks it
/// filed stay as they were.
pub fn trigger_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let trigger = live_trigger(tx, id)?;
    delete_trigger(tx, &trigger)
}

/// Delete one trigger's row and the rows of the classification of the task it files, which point at it.
fn delete_trigger(tx: &WriteTx<'_>, trigger: &AutomationTrigger) -> Result<()> {
    for value in &trigger.values {
        tx.delete_record("automation_trigger_value", value.id)?;
    }
    tx.delete_record("automation_trigger", trigger.id)?;
    Ok(())
}

/// **Have the classification of the task trigger `trigger_id` files be exactly `wanted`**, where it was
/// `before`. A value it already names keeps its row; one it no longer names is taken off, and one newly
/// named is written. Answers the rows as they now stand, in the order they were written.
fn trigger_values_write(
    tx: &WriteTx<'_>,
    trigger_id: i64,
    before: &[AutomationTriggerValue],
    wanted: &[AutomationTriggerValue],
) -> Result<Vec<AutomationTriggerValue>> {
    let conn = tx.conn();
    for old in before {
        if !wanted.iter().any(|v| v.value_id == old.value_id) {
            tx.delete_record("automation_trigger_value", old.id)?;
        }
    }
    for new in wanted {
        if before.iter().any(|v| v.value_id == new.value_id) {
            continue;
        }
        let id = read::next_id(conn, "automation_trigger_value")?;
        let row = AutomationTriggerValue { id, trigger_id, ..new.clone() };
        emit_create(tx, record::automation_trigger_value(&row))?;
    }
    Ok(read::automation_trigger_values_of(conn, trigger_id)?)
}

/// **Have one trigger be asked** (`enabled` true) **or not** (false). One that is not files nothing,
/// and its `next_at` stays where it was, whichever way it is switched. Writing what already stands
/// writes nothing.
pub fn trigger_set_enabled(tx: &WriteTx<'_>, id: i64, enabled: bool) -> Result<AutomationTrigger> {
    let before = live_trigger(tx, id)?;
    if before.enabled == enabled {
        return Ok(before);
    }
    let after = AutomationTrigger { enabled, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation_trigger(&before), record::automation_trigger(&after))?;
    Ok(after)
}

/// **Skip one trigger's next time** — have it not start at its `next_at`, and start as usual the time
/// after (`AMB-D-1276`). Only a trigger that starts on time
/// ([`AutomationTrigger::starts_on_time`]) may: any other is asked at its `next_at` whether to start,
/// so there is no next time to skip, and is switched off instead. One switched off is refused too: it
/// starts at no time, so it has none to skip.
///
/// Its `next_at` moves on by one `every` from where it was, not from `now`. Where that is still not
/// after `now` — the time was already due, as when the app was closed — it is counted from `now`
/// instead, so the time skipped is the one about to start and the next is one `every` away. Nothing
/// else of it moves: it has not started, so `last_filed_at` and `last_refused` stay as they were, and
/// the automation's other triggers are left alone.
pub fn trigger_skip_next(tx: &WriteTx<'_>, id: i64, now: Timestamp) -> Result<AutomationTrigger> {
    let before = live_trigger(tx, id)?;
    if !before.starts_on_time() {
        return Err(Error::invalid(format!(
            "trigger '{id}' does not start at a set time — only an every with no script does — so it has \
             no next time to skip; switch it off instead"
        )));
    }
    if !before.enabled {
        return Err(Error::invalid(format!("trigger '{id}' is switched off, so it has no next time to skip")));
    }
    let skipped = before.when.after(before.next_at);
    let next_at = if skipped > now { skipped } else { before.when.after(now) };
    let after = AutomationTrigger { next_at, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation_trigger(&before), record::automation_trigger(&after))?;
    Ok(after)
}

/// **Take the folder its task is worked in off one trigger** ([`AutomationTrigger::at_binding_id`]),
/// the folder having been unlinked (`AMB-D-1284`). Nothing else of it moves, and nothing is asked of it:
/// with several folders still linked it stands with none chosen, and its start is refused
/// ([`automation_run::fire`]).
pub fn trigger_clear_folder(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let before = live_trigger(tx, id)?;
    let after = AutomationTrigger { at_binding_id: None, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation_trigger(&before), record::automation_trigger(&after))
}

/// The trigger with this id, or not found.
fn live_trigger(tx: &WriteTx<'_>, id: i64) -> Result<AutomationTrigger> {
    read::automation_trigger(tx.conn(), id)?.ok_or_else(|| not_found("automation trigger", id))
}

/// An automation kept for export only is never launched, so no trigger is written on it.
fn refuse_trigger_on_export_only(automation: &Automation) -> Result<()> {
    if automation.export_only {
        return Err(Error::invalid(format!(
            "automation '{}' is kept for export only and is never launched, so nothing can start it",
            automation.name
        )));
    }
    Ok(())
}

/// **How long the triggers are held** (`AMB-D-1275`): for an hour, for the rest of today, or until
/// somebody resumes them. Where it ends is [`Self::until`], which [`triggers_hold`] is handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerHoldFor {
    /// An hour from when they are held.
    Hour,
    /// Until the reader's next day begins.
    Today,
    /// Until somebody resumes them.
    UntilResumed,
}

impl TriggerHoldFor {
    /// When a hold made at `now` stops holding, on this machine's clock — `None` for until somebody
    /// resumes the triggers.
    pub fn until(self, now: Timestamp) -> Option<Timestamp> {
        self.until_in(now, &chrono::Local)
    }

    /// [`Self::until`] with the zone said out loud, which is the only way a test can stand east of UTC.
    pub(crate) fn until_in<Tz: chrono::TimeZone>(self, now: Timestamp, tz: &Tz) -> Option<Timestamp> {
        match self {
            TriggerHoldFor::Hour => Some(Timestamp(now.0 + chrono::Duration::hours(1))),
            TriggerHoldFor::Today => Some(crate::time::next_day_start_in(now, tz)),
            TriggerHoldFor::UntilResumed => None,
        }
    }
}

/// **Hold the triggers of `project_id`, or of every project where it is `None`** (`AMB-D-1275`), until
/// `until`, or until somebody resumes them where it is `None` — as `by` held them at `now`. While it
/// holds, no trigger it covers starts ([`automation_run::fire`]); the runs already under way go on as
/// they were. Past `until`, the triggers resume by themselves.
///
/// A hold already there is rewritten rather than a second written beside it. One that still holds keeps
/// when it began, and its end is moved; one that ran out begins again at `now`. One that holds as asked
/// already is left as it is. Refused where the project is not there, and where `until` is not after
/// `now`.
pub fn triggers_hold(
    tx: &WriteTx<'_>,
    project_id: Option<i64>,
    until: Option<Timestamp>,
    by: Option<crate::model::ActorKind>,
    now: Timestamp,
) -> Result<AutomationTriggerHold> {
    if let Some(project_id) = project_id {
        read::project(tx.conn(), project_id)?.ok_or_else(|| not_found("project", project_id))?;
    }
    if until.is_some_and(|until| until <= now) {
        return Err(Error::invalid("a hold of the triggers has to end after it is made"));
    }
    match read::automation_trigger_hold_of(tx.conn(), project_id)? {
        Some(before) => {
            let holding = before.holds_at(now);
            if holding && before.until == until && before.held_by_kind == by {
                return Ok(before);
            }
            let held_at = if holding { before.held_at } else { now };
            let after = AutomationTriggerHold { held_at, until, held_by_kind: by, updated_at: now, ..before.clone() };
            emit_update(tx, record::automation_trigger_hold(&before), record::automation_trigger_hold(&after))?;
            Ok(after)
        }
        None => {
            let hold = AutomationTriggerHold {
                id: read::next_id(tx.conn(), "automation_trigger_hold")?,
                project_id,
                held_at: now,
                until,
                held_by_kind: by,
                created_at: now,
                updated_at: now,
            };
            emit_create(tx, record::automation_trigger_hold(&hold))?;
            Ok(hold)
        }
    }
}

/// **Resume the triggers of `project_id`, or of every project where it is `None`** (`AMB-D-1275`) —
/// before the hold ends, or where it holds until somebody resumes them. The hold goes, and the trigger
/// whose time came while they were held starts once, at the next look, as it does where the hold runs
/// out ([`automation_run::fire`]). Returns the hold that went — `None` where there was none. Resuming
/// every project's leaves a project's own hold where it is, and the other way round.
pub fn triggers_resume(tx: &WriteTx<'_>, project_id: Option<i64>) -> Result<Option<AutomationTriggerHold>> {
    let Some(hold) = read::automation_trigger_hold_of(tx.conn(), project_id)? else { return Ok(None) };
    tx.delete_record("automation_trigger_hold", hold.id)?;
    Ok(Some(hold))
}

/// **A trigger as it is written** on `automation`, checked as [`trigger_set`] says, its first time to
/// be asked counted from `now`. It is given the next id, enabled, and the place after `sibs` among the
/// automation's triggers — the first where it is given none, as [`trigger_set`] does. `held` is the
/// classification the trigger already has, where it is written afresh. The rows of its classification
/// are not written here, and carry no id yet ([`trigger_values_write`]).
fn checked_trigger(
    conn: &Connection,
    automation: &Automation,
    new: NewTrigger,
    now: Timestamp,
    sibs: &[(i64, String)],
    held: &[AutomationTriggerValue],
) -> Result<AutomationTrigger> {
    let NewTrigger { name, role_id, when, condition, script, task, values, priority, at_binding_id } = new;
    checked_trigger_role(conn, automation.id, role_id)?;
    let files_a_task = match role_id {
        Some(role_id) => role_in(conn, role_id)?.starts_by != RoleStart::Trigger,
        None => true,
    };
    if !files_a_task && (!values.is_empty() || priority.is_some() || at_binding_id.is_some()) {
        return Err(Error::invalid(
            "a trigger aimed at a role started by a trigger files no task, so it gives the task no \
             classification, no priority and no working folder",
        ));
    }
    let id = read::next_id(conn, "automation_trigger")?;
    let values: Vec<AutomationTriggerValue> = checked_trigger_values(conn, automation, &values, held)?
        .into_iter()
        .map(|(dimension_id, value_id)| AutomationTriggerValue {
            id: 0,
            trigger_id: id,
            dimension_id,
            value_id,
            created_at: now,
            updated_at: now,
        })
        .collect();
    if files_a_task {
        let given: Vec<(i64, i64)> = values.iter().map(|v| (v.dimension_id, v.value_id)).collect();
        if let Some(axis) = trigger_axes_empty(conn, automation.project_id, &given)?.into_iter().next() {
            return Err(trigger_axis_empty(&axis));
        }
        // Only asked: the trigger keeps what was chosen, and none chosen is settled each time it files.
        automation_builtin_make::filing_folder(conn, automation.project_id, at_binding_id)?;
    }
    match when {
        TriggerWhen::Every { minutes } if minutes < MIN_TRIGGER_EVERY_MINUTES => {
            return Err(Error::invalid(format!(
                "a trigger waits at least {MIN_TRIGGER_EVERY_MINUTES} minute(s) between tasks, not {minutes}"
            )));
        }
        TriggerWhen::Tasks if condition.is_none() => {
            return Err(Error::invalid("a trigger that files on its condition alone needs a condition"));
        }
        TriggerWhen::Script if script.is_none() => {
            return Err(Error::invalid("a trigger that files on its script's say alone needs a script"));
        }
        TriggerWhen::Every { .. } | TriggerWhen::Idle | TriggerWhen::Tasks | TriggerWhen::Script => {}
    }
    let script = script.map(checked_script).transpose()?;
    let condition = match condition {
        None => None,
        Some(TriggerCondition { filter, role_id: counted_role_id, below }) => {
            if below == 0 {
                return Err(Error::invalid(
                    "a trigger's condition files a task while fewer than N tasks match, N being 1 or more, not 0",
                ));
            }
            let filter = filter.trim().to_string();
            if crate::query::Filter::parse(&filter, crate::time::today())?.project_ref.is_some() {
                return Err(Error::invalid(
                    "a trigger's condition counts the tasks of its own automation's project, so it names no `project:`",
                ));
            }
            if let Some(counted) = counted_role_id {
                if role_in(conn, counted)?.automation_id != automation.id {
                    return Err(Error::invalid(format!(
                        "role '{counted}' belongs to another automation, so this one's trigger cannot count the \
                         tasks worked under it"
                    )));
                }
            }
            let roles: Vec<i64> = counted_role_id.into_iter().collect();
            crate::query::count(conn, crate::reach::Reach::binding(automation.project_id), &filter, &roles)?;
            Some(TriggerCondition { filter, role_id: counted_role_id, below })
        }
    };
    let task = match task {
        NewTriggerTask::Fixed { title, notes, data, files, key } => {
            let title = title.trim();
            if title.is_empty() && files_a_task {
                return Err(Error::invalid(
                    "a trigger aimed at a role started by a task, or at no role, files a task, and the task \
                     needs a title",
                ));
            }
            TriggerTask::Fixed {
                title: title.to_string(),
                notes,
                data: checked_trigger_data(&data)?,
                files: checked_trigger_files(files)?,
                key: checked_trigger_key(&key),
            }
        }
        NewTriggerTask::File { path } => {
            if !std::path::Path::new(&path).is_absolute() {
                return Err(Error::invalid(format!(
                    "the file a trigger's task is read from is named by its full path, and '{path}' is not one"
                )));
            }
            TriggerTask::File { path }
        }
        NewTriggerTask::Script(script) => TriggerTask::Script { script: checked_script(script)? },
        NewTriggerTask::Asked if script.is_none() => {
            return Err(Error::invalid(
                "a trigger hands on what its script writes only where it asks a script whether to start",
            ));
        }
        NewTriggerTask::Asked => TriggerTask::Asked,
    };
    Ok(AutomationTrigger {
        id,
        automation_id: automation.id,
        enabled: true,
        name: name.trim().to_string(),
        role_id,
        when,
        condition,
        script,
        task,
        values,
        priority,
        at_binding_id,
        next_at: when.after(now),
        last_filed_at: None,
        last_refused: None,
        met_while_held_at: None,
        order_key: place(sibs, &Position::Bottom)?,
        created_at: now,
        updated_at: now,
    })
}

/// **The classification of the task a trigger files, as it is written** ([`NewTrigger::values`]) — as
/// (axis, value), in the order given. Refused, as the classification a failed round's task is filed with
/// is ([`failure_values_set`]): a value that is not there, one of another project's axes, one of an axis
/// that classifies decisions only, two values of one axis, and a closed value the trigger does not name
/// already (`held`, `AMB-D-829`).
fn checked_trigger_values(
    conn: &Connection,
    automation: &Automation,
    values: &[i64],
    held: &[AutomationTriggerValue],
) -> Result<Vec<(i64, i64)>> {
    let mut wanted: Vec<(i64, i64)> = Vec::new();
    for &value_id in values {
        let value = read::dimension_value(conn, value_id)?
            .ok_or_else(|| crate::ops::dimension::VALUE_NOUN.not_found(value_id.to_string()))?;
        let axis = read::dimension(conn, value.dimension_id)?
            .ok_or_else(|| crate::ops::dimension::NOUN.not_found(value.dimension_id.to_string()))?;
        crate::ops::guard_same_project(
            Some(automation.project_id),
            Some(axis.project_id),
            "the classification of the task a trigger files",
        )?;
        if !axis.applies_to.on_task() {
            return Err(Error::invalid(format!(
                "'{}' classifies decisions only, so the task a trigger files cannot be filed under '{}'",
                axis.name, value.name
            )));
        }
        if wanted.iter().any(|&(on, _)| on == axis.id) {
            return Err(Error::invalid(format!(
                "two values of '{}' are named, and the task a trigger files is filed under one value of an axis",
                axis.name
            )));
        }
        if value.closed && !held.iter().any(|v| v.value_id == value_id) {
            return Err(crate::ops::dimension::value_is_closed(&axis.name, &value.name));
        }
        wanted.push((axis.id, value_id));
    }
    Ok(wanted)
}

/// **The axes `project_id` requires that `given` — a trigger's classification, as (axis, value) —
/// leaves with no value**, by name, in the project's order of axes. The time axis's value for today is
/// counted as given where `given` names none on it, since the task is filed under it then — as the
/// classification a failed round's task is filed with counts it (`AMB-D-1129`).
pub(crate) fn trigger_axes_empty(conn: &Connection, project_id: i64, given: &[(i64, i64)]) -> Result<Vec<String>> {
    let mut axes: Vec<i64> = given.iter().map(|&(axis, _)| axis).collect();
    if let Some((axis, _)) = crate::ops::task::time_axis_default(conn, project_id, crate::time::today(), &axes)? {
        axes.push(axis);
    }
    Ok(read::required_dimensions(conn, project_id, crate::model::ClassifiedSide::Task)?
        .into_iter()
        .filter(|(axis, _)| !axes.contains(axis))
        .map(|(_, name)| name)
        .collect())
}

/// **The axes the task a trigger of `automation_id` files would carry no value on, which its project
/// requires**, with `values` — its classification as a person has it typed, before it is saved — by
/// name, in the project's order of axes. It is what the save refuses first ([`trigger_axes_empty`]), so
/// the screen can say it beside the classification and hold the save back. A value that is not there
/// counts for no axis; the save says why it is refused. It writes nothing.
pub fn trigger_axes_empty_of(conn: &Connection, automation_id: i64, values: &[i64]) -> Result<Vec<String>> {
    let automation = read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let mut given: Vec<(i64, i64)> = Vec::new();
    for &value_id in values {
        if let Some(value) = read::dimension_value(conn, value_id)? {
            given.push((value.dimension_id, value_id));
        }
    }
    trigger_axes_empty(conn, automation.project_id, &given)
}

/// **The task a trigger files would carry no value on `axis`, which its project requires**
/// (`AMB-D-1136`) — refused at the trigger's save, and at its start where the axis became required
/// after it was written. Carries the axis's name.
pub(crate) fn trigger_axis_empty(axis: &str) -> Error {
    Error::Invalid(
        Msg::new(format!(
            "the task a trigger files would carry no value on '{axis}', which this project requires — \
             name a value of it on the trigger"
        ))
        .coded(ErrorCode::InvalidTriggerAxisEmpty)
        .with("axis", axis),
    )
}

/// The data a trigger hands on as it is written ([`NewTriggerTask::Fixed`]), or as its file says it
/// ([`crate::ops::automation_run::task_from_file`]): `None` where it is blank,
/// and refused where it is not JSON or is over [`MAX_TRIGGER_DATA_BYTES`]. Kept as written, trimmed.
pub(crate) fn checked_trigger_data(data: &str) -> Result<Option<String>> {
    let data = data.trim();
    if data.is_empty() {
        return Ok(None);
    }
    if data.len() > MAX_TRIGGER_DATA_BYTES {
        return Err(Error::invalid(format!(
            "the data a trigger hands on is {} bytes, over the limit of {MAX_TRIGGER_DATA_BYTES}",
            data.len()
        )));
    }
    if let Err(e) = serde_json::from_str::<serde_json::Value>(data) {
        return Err(Error::invalid(format!("the data a trigger hands on is not JSON: {e}")));
    }
    Ok(Some(data.to_string()))
}

/// The key a trigger hands on as it is written ([`NewTriggerTask::Fixed`]), or as its file says it
/// ([`crate::ops::automation_run::task_from_file`]): trimmed, `None` where it is blank (`AMB-D-1137`).
pub(crate) fn checked_trigger_key(key: &str) -> Option<String> {
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_string())
}

/// The files a trigger hands on as they are written ([`NewTriggerTask::Fixed`]), or as its file names
/// them ([`crate::ops::automation_run::task_from_file`]): each trimmed, a blank
/// one left out, and refused where one is not named by its full path. None is read here.
pub(crate) fn checked_trigger_files(files: Vec<String>) -> Result<Vec<String>> {
    files
        .into_iter()
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .map(|path| {
            if !std::path::Path::new(&path).is_absolute() {
                return Err(Error::invalid(format!(
                    "a file a trigger hands on is named by its full path, and '{path}' is not one"
                )));
            }
            Ok(path)
        })
        .collect()
}

/// **What stopping an automation did** ([`stop`]): the automation as it now stands, and the runs of it
/// that were waiting for room in the action that takes a task and so were paused there and then.
#[derive(Clone, Debug)]
pub struct Stopped {
    pub automation: Automation,
    pub paused: Vec<crate::model::AutomationRun>,
}

/// **Stop an automation** (`stopped` true), so it starts no new round, **or let it start them again**
/// (false). Stopping is a person's way to have an automation stop working without cutting short what
/// it is in the middle of:
///
/// - **No run of it starts.** A launch is refused, and so is picking up a run paused before its next
///   task, which would start a round from a role's start ([`automation_run`]).
/// - **Its triggers file nothing** while it is stopped, and their `next_at` stays where it was.
/// - **A run of it finishes the round it is on**, and pauses where the round is over, before it takes
///   its next task. One standing at a role's start waiting for room in the action that takes one is paused
///   here at once ([`Stopped::paused`]). A run whose round takes no task pauses where it comes back to
///   where its round starts, and one that never does goes on to its end.
///
/// Letting it start again picks up no run: those paused stay paused until somebody resumes them.
/// Writing what already stands writes nothing.
pub fn stop(tx: &WriteTx<'_>, id: i64, stopped: bool) -> Result<Stopped> {
    let before = live_automation(tx, id)?;
    if before.stopped == stopped {
        return Ok(Stopped { automation: before, paused: Vec::new() });
    }
    let mut after = before.clone();
    after.stopped = stopped;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation(&before), record::automation(&after))?;
    let paused = match stopped {
        true => crate::ops::automation_stop::pause_the_waiting(tx, id)?,
        false => Vec::new(),
    };
    Ok(Stopped { automation: after, paused })
}

/// Reorder an automation within its project.
pub fn move_to(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<Automation> {
    let before = live_automation(tx, id)?;
    let sibs = read::automation_siblings(tx.conn(), before.project_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation(&before), record::automation(&after))?;
    Ok(after)
}

/// **Save the automation as its next version, once the launch check passes.** Every op that writes on
/// the automation writes on its tables, and those are the draft; this is what makes the draft the
/// definition a launch can stand on.
///
/// Refused as `not_ready` with the launch check's reasons ([`automation_run::check`]), asked without the
/// agents and models this machine has: those belong to the machine the run is launched on, not to the
/// definition. `default_agent` is Amenbo's own default ([`automation_run::Launcher::default_agent`]):
/// a step nobody chose for and no role covers is carried out by it, and is not refused while it names
/// one. Not refused while a run of it goes on (`AMB-D-1015`), nor while it is archived — archiving
/// keeps it out of the lists and says nothing about its picture.
///
/// A draft with nothing changed since the newest version saves nothing, and that version is what comes
/// back.
pub fn save(tx: &WriteTx<'_>, automation_id: i64, default_agent: Option<&str>) -> Result<AutomationVersion> {
    rewritable(tx, Def::Automation(automation_id))?;
    let automation = live_automation(tx, automation_id)?;
    let unmet =
        automation_run::check(tx.conn(), automation_id, None, automation_run::nothing_asked(), default_agent)?;
    if !unmet.is_empty() {
        return Err(automation_run::not_ready("save", &automation.name, &unmet));
    }
    if let Some(latest) = read::automation_version_latest(tx.conn(), automation_id)? {
        if Picture::read(tx.conn(), &automation)?.is(&latest)? {
            return Ok(latest);
        }
    }
    version_add(tx, automation_id)
}

/// **Does the draft hold anything its newest saved version does not?** For an automation nobody has
/// saved, anything on its picture at all is unsaved, a run limit and a ranking among it — but the one
/// role it is born with (`born_role`), as long as nothing past a name is written on it, is not something
/// to save. Its name and notes are not part of a version, so writing them leaves this as it was.
pub fn unsaved(conn: &Connection, automation_id: i64) -> Result<bool> {
    let automation =
        read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let draft = Picture::read(conn, &automation)?;
    match read::automation_version_latest(conn, automation_id)? {
        Some(latest) => Ok(!draft.is(&latest)?),
        None => Ok(!draft.placements.is_empty()
            || draft.run_limit.is_some()
            || draft.prioritized
            || draft.roles.len() > 1
            || !draft.roles.iter().all(only_named)),
    }
}

/// **Where the draft differs from its newest saved version** — what [`unsaved`] answers yes to, split
/// between the roles it is on and what belongs to none of them, so the build screen marks each role and
/// counts how many things are left to save.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct UnsavedParts {
    /// The roles something written since the save is on, in the order the draft defines them: a role
    /// added since, a role whose own row changed, and a role whose round
    /// (`automation_run::round_roles`) reaches a placement whose row, answers, chosen agents, edges out
    /// or wires in changed.
    pub roles: Vec<i64>,
    /// Whether something written since belongs to no role: the run limit, whether the roles are ranked and
    /// their ranking, a role taken off, and a placement no round reaches.
    pub whole: bool,
}

impl UnsavedParts {
    /// Whether anything at all is left to save — [`unsaved`]'s answer.
    pub fn any(&self) -> bool {
        self.whole || !self.roles.is_empty()
    }
}

/// **[`unsaved`], told apart by role** ([`UnsavedParts`]). It answers yes exactly where [`unsaved`]
/// does: a row that differs only in its `updated_at` counts here as there, for the role it is on.
///
/// For an automation nobody has saved, everything on its picture is new: every role but the one it is
/// born with while that holds only its name, every placement for the role whose round reaches it, and the
/// run limit and the ranking for the whole.
pub fn unsaved_parts(conn: &Connection, automation_id: i64) -> Result<UnsavedParts> {
    let automation =
        read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let draft = Picture::read(conn, &automation)?;
    let draft_rounds = automation_run::round_roles(conn, &draft).unwrap_or_default();
    let mut roles = BTreeSet::new();
    let mut whole = false;
    let Some(latest) = read::automation_version_latest(conn, automation_id)? else {
        if !unsaved(conn, automation_id)? {
            return Ok(UnsavedParts::default());
        }
        let alone = draft.roles.len() == 1;
        roles.extend(draft.roles.iter().filter(|r| !alone || !only_named(&unranked(r))).map(|r| r.id));
        for placement in &draft.placements {
            match draft_rounds.get(&placement.id) {
                Some(role) => {
                    roles.insert(*role);
                }
                None => whole = true,
            }
        }
        whole |= draft.run_limit.is_some();
        whole |= draft.prioritized || draft.roles.iter().any(|r| r.priority.is_some());
        return Ok(parts_in_order(&draft, roles, whole));
    };
    let saved = Picture::saved(&latest)?;
    let saved_rounds = automation_run::round_roles(conn, &saved).unwrap_or_default();
    let live: BTreeSet<i64> = draft.roles.iter().map(|r| r.id).collect();
    // A placement's changes are its role's: the role whose round reaches it now, else the one whose round
    // reached it when saved. One no round reaches, or whose role is gone, is the whole automation's.
    let mut on_placement = |placement_id: i64| match draft_rounds.get(&placement_id).or(saved_rounds.get(&placement_id)) {
        Some(role) if live.contains(role) => {
            roles.insert(*role);
        }
        _ => whole = true,
    };
    for row in rows_changed(&draft.placements, &latest.placements)? {
        on_placement(field_i64(&row, "id"));
    }
    for row in rows_changed(&draft.cfgs, &latest.cfgs)? {
        on_placement(field_i64(&row, "owner_id"));
    }
    for row in rows_changed(&draft.placement_steps, &latest.placement_steps)? {
        on_placement(field_i64(&row, "placement_id"));
    }
    for row in rows_changed(&draft.edges, &latest.edges)? {
        on_placement(field_i64(&row, "from_id"));
    }
    for row in rows_changed(&draft.wires, &latest.wires)? {
        on_placement(field_i64(&row, "to_id"));
    }
    for role in &draft.roles {
        match saved.roles.iter().find(|r| r.id == role.id) {
            None => {
                roles.insert(role.id);
            }
            // Written since — or rewritten to what it held, which moves its `updated_at` all the same
            // (`Picture::is`). Its number in the ranking is the whole automation's, not the role's.
            Some(before) => {
                if serde_json::to_value(unranked(role)).map_err(Error::from)?
                    != serde_json::to_value(unranked(before)).map_err(Error::from)?
                {
                    roles.insert(role.id);
                }
                whole |= role.priority != before.priority;
            }
        }
    }
    whole |= saved.roles.iter().any(|r| !live.contains(&r.id));
    whole |= draft.run_limit != saved.run_limit;
    whole |= draft.prioritized != saved.prioritized;
    Ok(parts_in_order(&draft, roles, whole))
}

/// A role as [`unsaved_parts`] weighs its own row: without its number in the ranking, which is the whole
/// automation's.
fn unranked(role: &AutomationRole) -> AutomationRole {
    AutomationRole { priority: None, ..role.clone() }
}

/// [`UnsavedParts`] with its roles in the order the draft defines them.
fn parts_in_order(draft: &Picture, roles: BTreeSet<i64>, whole: bool) -> UnsavedParts {
    UnsavedParts { roles: draft.roles.iter().map(|r| r.id).filter(|id| roles.contains(id)).collect(), whole }
}

/// **The rows of one table that differ between the draft and a version's copy**, by id — a row added,
/// taken off or written since, each as JSON, both its sides where it is on both.
fn rows_changed<T: serde::Serialize>(rows: &[T], saved: &str) -> Result<Vec<serde_json::Value>> {
    let saved: Vec<serde_json::Value> = serde_json::from_str(saved).map_err(Error::from)?;
    let rows: Vec<serde_json::Value> =
        rows.iter().map(serde_json::to_value).collect::<std::result::Result<_, _>>().map_err(Error::from)?;
    let mut changed = Vec::new();
    for row in &rows {
        match saved.iter().find(|s| s["id"] == row["id"]) {
            Some(before) if before == row => {}
            Some(before) => {
                changed.push(row.clone());
                changed.push(before.clone());
            }
            None => changed.push(row.clone()),
        }
    }
    changed.extend(saved.iter().filter(|s| !rows.iter().any(|r| r["id"] == s["id"])).cloned());
    Ok(changed)
}

/// One id-valued field of a row read as JSON, `0` where it holds none — which names no placement, so a
/// change on it is the whole automation's.
fn field_i64(row: &serde_json::Value, name: &str) -> i64 {
    row[name].as_i64().unwrap_or(0)
}

/// Whether a role holds nothing but its name — the way the one an automation is born with does.
fn only_named(role: &AutomationRole) -> bool {
    role.headcount == DEFAULT_ROLE_HEADCOUNT
        && role.take_order == TakeOrder::default()
        && role.starts_by == RoleStart::default()
        && role.icon.is_none()
        && role.entry_placement_id.is_none()
        && role.agent.is_none()
        && role.model.is_none()
        && role.priority.is_none()
}

/// **Throw away what is written on the automation since its newest version**, putting every row back as
/// that version holds it, under the id it was saved with (`AMB-D-961`), and the run limit and whether the
/// roles are ranked back at what it holds. Its name and notes are not part of a version, so they stay as
/// they are.
///
/// Not refused while a run of it goes on (`AMB-D-1015`): the run reads its own copy. Refused for an
/// automation nobody has saved, since there is nothing to go back to, and when a placement the version
/// holds stood on an action deleted since — put back, it would stand on nothing.
///
/// A draft with nothing changed since the newest version writes nothing. The version gone back to is
/// what comes back.
pub fn discard(tx: &WriteTx<'_>, automation_id: i64) -> Result<AutomationVersion> {
    rewritable(tx, Def::Automation(automation_id))?;
    let automation = live_automation(tx, automation_id)?;
    let Some(saved) = read::automation_version_latest(tx.conn(), automation_id)? else {
        return Err(Error::invalid(format!(
            "automation '{}' has never been saved, so there is no saved version to go back to",
            automation.name
        )));
    };
    let draft = Picture::read(tx.conn(), &automation)?;
    if draft.is(&saved)? {
        return Ok(saved);
    }
    let placements: Vec<AutomationPlacement> = serde_json::from_str(&saved.placements).map_err(Error::from)?;
    for placement in &placements {
        if read::automation_action(tx.conn(), placement.action_id)?.is_none() {
            return Err(Error::invalid(format!(
                "placement '{}' was saved standing on action '{}', which has been deleted since — the \
                 saved version cannot be gone back to",
                placement.id, placement.action_id
            )));
        }
    }
    restore_rows(tx, &draft.wires, &saved.wires, record::automation_wire)?;
    restore_rows(tx, &draft.edges, &saved.edges, record::automation_edge)?;
    restore_rows(tx, &draft.placement_steps, &saved.placement_steps, record::automation_placement_step)?;
    restore_rows(tx, &draft.cfgs, &saved.cfgs, record::automation_cfg)?;
    // A role names the placement its round starts at, `RESTRICT`, so the roles are put back before a
    // placement the version does not hold is taken off. A role the version does not hold goes, so the
    // tasks worked under it let go of it first.
    let kept: Vec<i64> = Picture::saved(&saved)?.roles.iter().map(|r| r.id).collect();
    for role in draft.roles.iter().filter(|r| !kept.contains(&r.id)) {
        take_role_off_tasks(tx, role.id)?;
        stop_filing_failures_to(tx, role)?;
    }
    restore_rows(tx, &draft.roles, saved_roles(&saved), record::automation_role)?;
    restore_rows(tx, &draft.placements, &saved.placements, record::automation_placement)?;
    // Read again: a role taken off above may have let go of where failed rounds are filed.
    let before = live_automation(tx, automation_id)?;
    if before.run_limit != saved.run_limit || before.prioritized != saved.prioritized {
        let after = Automation {
            run_limit: saved.run_limit,
            prioritized: saved.prioritized,
            updated_at: Timestamp::now(),
            ..before.clone()
        };
        emit_update(tx, record::automation(&before), record::automation(&after))?;
    }
    Ok(saved)
}

/// **The automation's picture** — the rows a version is saved from, with the version of its action each
/// placement stands on, the answers written for their settings, the agents chosen for their steps, the
/// edges and wires drawn on the automation, the roles defined in it with their ranking, the most runs that
/// go at once across them, and whether they are ranked.
/// Read off its tables (the draft, [`Picture::read`]) or off a saved version ([`Picture::saved`]), and
/// asked the same way either way, as [`ActionDef`] is.
pub(crate) struct Picture {
    pub(crate) placements: Vec<AutomationPlacement>,
    cfgs: Vec<AutomationCfg>,
    placement_steps: Vec<AutomationPlacementStep>,
    edges: Vec<AutomationEdge>,
    /// Where in `edges` the line from each way out is ([`edges_by_exit`]).
    edge_at: BTreeMap<(i64, i64), usize>,
    wires: Vec<AutomationWire>,
    roles: Vec<AutomationRole>,
    run_limit: Option<u32>,
    prioritized: bool,
}

#[cfg(test)]
thread_local! {
    /// **How many times [`edges_by_exit`] went through a picture's lines on this thread** — what a test
    /// counts the passes over every line by.
    pub(crate) static EDGES_INDEXED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// **Where the line from each way out is in `edges`**, by (placement, way out) — gone through once when a
/// picture is put together, so that following its lines looks each one up ([`Picture::edge_for_exit`]).
/// Of two lines from one way out, the first is kept.
fn edges_by_exit(edges: &[AutomationEdge]) -> BTreeMap<(i64, i64), usize> {
    #[cfg(test)]
    EDGES_INDEXED.with(|n| n.set(n.get() + 1));
    let mut at = BTreeMap::new();
    for (i, edge) in edges.iter().enumerate() {
        at.entry((edge.from_id, edge.exit_id)).or_insert(i);
    }
    at
}

/// The roles a version holds, as the JSON it keeps them in. A version saved before roles existed and
/// not yet carried by v102 holds `''`, which is read as none.
pub(crate) fn saved_roles(version: &AutomationVersion) -> &str {
    if version.roles.is_empty() { "[]" } else { &version.roles }
}

impl Picture {
    /// The draft: the picture as the automation's tables hold it now.
    pub(crate) fn read(conn: &Connection, automation: &Automation) -> Result<Picture> {
        let placements = read::automation_placements_of(conn, automation.id)?;
        let mut cfgs = Vec::new();
        let mut placement_steps = Vec::new();
        for placement in &placements {
            cfgs.extend(read::automation_cfgs_of(conn, AutomationCfgOwner::Placement, placement.id)?);
            placement_steps.extend(read::automation_placement_steps_of(conn, placement.id)?);
        }
        let edges = read::automation_edges_of(conn, AutomationPictureOwner::Automation, automation.id)?;
        Ok(Picture {
            placements,
            cfgs,
            placement_steps,
            edge_at: edges_by_exit(&edges),
            edges,
            wires: read::automation_wires_of(conn, AutomationPictureOwner::Automation, automation.id)?,
            roles: read::automation_roles_of(conn, automation.id)?,
            run_limit: automation.run_limit,
            prioritized: automation.prioritized,
        })
    }

    /// The picture as one saved version holds it, every row under the id it was saved with (`AMB-D-961`).
    pub(crate) fn saved(version: &AutomationVersion) -> Result<Picture> {
        let edges: Vec<AutomationEdge> = serde_json::from_str(&version.edges).map_err(Error::from)?;
        Ok(Picture {
            placements: serde_json::from_str(&version.placements).map_err(Error::from)?,
            cfgs: serde_json::from_str(&version.cfgs).map_err(Error::from)?,
            placement_steps: serde_json::from_str(&version.placement_steps).map_err(Error::from)?,
            edge_at: edges_by_exit(&edges),
            edges,
            wires: serde_json::from_str(&version.wires).map_err(Error::from)?,
            roles: serde_json::from_str(saved_roles(version)).map_err(Error::from)?,
            run_limit: version.run_limit,
            prioritized: version.prioritized,
        })
    }

    /// The roles defined in the automation, in the order they are defined in.
    pub(crate) fn roles(&self) -> &[AutomationRole] {
        &self.roles
    }

    /// The most runs that go at once across the roles ([`Automation::run_limit`]), `None` for no limit.
    pub(crate) fn run_limit(&self) -> Option<u32> {
        self.run_limit
    }

    /// Whether the roles are ranked ([`Automation::prioritized`]).
    pub(crate) fn prioritized(&self) -> bool {
        self.prioritized
    }

    /// The answers written for one placement's settings.
    pub(crate) fn placement_cfgs(&self, placement_id: i64) -> impl Iterator<Item = &AutomationCfg> {
        self.cfgs.iter().filter(move |c| c.owner_id == placement_id)
    }

    /// Who carries out each of one placement's steps.
    pub(crate) fn placement_steps_of(&self, placement_id: i64) -> impl Iterator<Item = &AutomationPlacementStep> {
        self.placement_steps.iter().filter(move |c| c.placement_id == placement_id)
    }

    /// The edges drawn on the automation.
    pub(crate) fn edges(&self) -> &[AutomationEdge] {
        &self.edges
    }

    /// The wires drawn on the automation.
    pub(crate) fn wires(&self) -> &[AutomationWire] {
        &self.wires
    }

    /// One of its placements.
    pub(crate) fn placement(&self, id: i64) -> Option<&AutomationPlacement> {
        self.placements.iter().find(|p| p.id == id)
    }

    /// What is set to happen after one placement leaves through one way out.
    pub(crate) fn edge_for_exit(&self, from_id: i64, exit_id: i64) -> Option<&AutomationEdge> {
        self.edge_at.get(&(from_id, exit_id)).map(|&at| &self.edges[at])
    }

    /// Every wire feeding one placement's input.
    pub(crate) fn wires_to_port(&self, to_id: i64, to_port_id: i64) -> impl Iterator<Item = &AutomationWire> {
        self.wires.iter().filter(move |w| w.to_id == to_id && w.to_port_id == to_port_id)
    }

    /// The answer written for one setting of one placement, as the text it was answered with.
    pub(crate) fn answer(&self, placement_id: i64, name: &str) -> Option<String> {
        self.cfgs
            .iter()
            .find(|c| c.owner_id == placement_id && c.name == name)
            .and_then(|c| c.value.clone())
    }

    /// Who carries one step out at one placement, or `None` where nobody has been chosen there.
    pub(crate) fn chosen(&self, placement_id: i64, step_id: i64) -> Option<&AutomationPlacementStep> {
        self.placement_steps.iter().find(|c| c.placement_id == placement_id && c.step_id == step_id)
    }

    /// [`lines_back`] of the picture, walked from where each role's round starts. An action's is asked
    /// of the version a placement stands on instead ([`ActionDef::lines_back`]).
    pub(crate) fn lines_back(&self) -> BTreeSet<i64> {
        let boxes: Vec<i64> = self.placements.iter().map(|p| p.id).collect();
        let starts: Vec<i64> = self.roles.iter().filter_map(|r| r.entry_placement_id).collect();
        lines_back(&starts, &boxes, &self.edges)
    }

    /// Whether `saved` holds this picture, row for row, and the same run limit and ranking. Every op that
    /// writes a row moves its `updated_at`, so a row written since the save differs from its copy even
    /// where it was written back to the same value.
    fn is(&self, saved: &AutomationVersion) -> Result<bool> {
        Ok(same_rows(&self.placements, &saved.placements)?
            && same_rows(&self.cfgs, &saved.cfgs)?
            && same_rows(&self.placement_steps, &saved.placement_steps)?
            && same_rows(&self.edges, &saved.edges)?
            && same_rows(&self.wires, &saved.wires)?
            && same_rows(&self.roles, saved_roles(saved))?
            && self.run_limit == saved.run_limit
            && self.prioritized == saved.prioritized)
    }
}

/// **Write the automation's picture down as its next version** ([`Picture`]), without asking whether it
/// launches — [`save`] is the op that asks. The copy is never rewritten: writing on in the automation
/// changes its tables and leaves this as it was.
///
/// Every row goes in as its own record under its own id, as [`action_version_add`]'s do (`AMB-D-961`).
/// The number is one past the automation's newest, and 1 for its first.
pub fn version_add(tx: &WriteTx<'_>, automation_id: i64) -> Result<AutomationVersion> {
    rewritable(tx, Def::Automation(automation_id))?;
    let automation = live_automation(tx, automation_id)?;
    let conn = tx.conn();
    let picture = Picture::read(conn, &automation)?;
    let version = read::automation_version_latest_number(conn, automation_id)?.map_or(1, |v| v + 1);
    let now = Timestamp::now();
    let saved = AutomationVersion {
        id: read::next_id(conn, "automation_version")?,
        automation_id,
        version,
        placements: serde_json::to_string(&picture.placements).map_err(Error::from)?,
        cfgs: serde_json::to_string(&picture.cfgs).map_err(Error::from)?,
        placement_steps: serde_json::to_string(&picture.placement_steps).map_err(Error::from)?,
        edges: serde_json::to_string(&picture.edges).map_err(Error::from)?,
        wires: serde_json::to_string(&picture.wires).map_err(Error::from)?,
        roles: serde_json::to_string(&picture.roles).map_err(Error::from)?,
        run_limit: picture.run_limit,
        prioritized: picture.prioritized,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_version(&saved))?;
    Ok(saved)
}

/// Delete an automation and everything built onto it — wires, edges, the roles defined in it with their
/// pending starts, the placements with the answers written on them, and the versions saved of it. The
/// library actions those placements stood on are left where they are: the library outlives any one
/// picture. Returns the blob hashes of the attachments that went with its runs and its pending starts,
/// for the caller to reclaim once the transaction commits.
///
/// **One that is not archived is refused while a run stands behind it**, naming how many
/// (`invalid_automation_has_runs`). The run is filed under the automation it was launched from, and
/// archiving is what says nobody will read that record again (`AMB-D-1143`).
///
/// **An archived one goes with every run launched from it** — each run with what is filed under it
/// ([`run_delete`]), then each launch ([`launch_delete`]), the order the project delete takes. The tasks
/// the runs worked on stay; the role goes off them. It is refused while a run is still running or
/// paused, or a launch has not ended: those are still at work, and would be cut off half-way.
pub fn delete(tx: &WriteTx<'_>, id: i64) -> Result<Vec<String>> {
    let automation = live_automation(tx, id)?;
    let runs = read::automation_run_ids(tx.conn(), id)?;
    if !runs.is_empty() && !automation.archived {
        return Err(Error::Invalid(
            Msg::new(format!(
                "{} run(s) were launched from this automation — it is what they are filed under, so it \
                 cannot be deleted",
                runs.len()
            ))
            .coded(ErrorCode::InvalidAutomationHasRuns)
            .with("count", runs.len()),
        ));
    }
    // Only an archived one is held back by what is still at work: one that is not archived reaches here
    // with no run behind it, and goes with any launch left standing, as it always has.
    if automation.archived {
        let under_way = read::automation_run_ids_under_way(tx.conn(), id)?;
        if !under_way.is_empty() {
            return Err(Error::invalid(format!(
                "{} run(s) of this automation are still running or paused — stop them before deleting it",
                under_way.len()
            )));
        }
        if let Some(launch) = read::automation_launch_standing(tx.conn(), id)? {
            return Err(Error::invalid(format!(
                "launch {} of this automation has not ended — stop it before deleting the automation",
                launch.id
            )));
        }
    }
    let mut orphaned = Vec::new();
    for run in runs {
        orphaned.extend(run_delete(tx, run)?);
    }
    for wire in read::automation_wire_ids(tx.conn(), AutomationPictureOwner::Automation, id)? {
        tx.delete_record("automation_wire", wire)?;
    }
    for edge in read::automation_edge_ids(tx.conn(), AutomationPictureOwner::Automation, id)? {
        tx.delete_record("automation_edge", edge)?;
    }
    // A pending start points at its role, so it goes before the roles do, with the files on it.
    for pending in read::automation_pending_start_ids(tx.conn(), id)? {
        orphaned.extend(pending_start_delete(tx, pending)?);
    }
    // The triggers point at the automation and at its roles, so they go before either.
    for trigger in &automation.triggers {
        delete_trigger(tx, trigger)?;
    }
    for value in &automation.failure_values {
        tx.delete_record("automation_failure_value", value.id)?;
    }
    // The roles are references into the placements that are about to go, so they are dropped before
    // them.
    for role in read::automation_roles_of(tx.conn(), id)? {
        take_role_off_tasks(tx, role.id)?;
        stop_filing_failures_to(tx, &role)?;
        tx.delete_record("automation_role", role.id)?;
    }
    for placement in read::automation_placement_ids(tx.conn(), id)? {
        delete_placement_row(tx, placement)?;
    }
    for version in read::automation_version_ids(tx.conn(), id)? {
        tx.delete_record("automation_version", version)?;
    }
    // Every launch goes with the automation: the ones the runs above were launched by, whose runs have
    // just gone, and any opened for an entry that waited and never started a run.
    for launch in read::automation_launch_ids(tx.conn(), id)? {
        launch_delete(tx, launch)?;
    }
    tx.delete_record("automation", id)?;
    Ok(orphaned)
}

/// What a trigger aimed at a role started by a trigger hands on, kept as one pending start of the role
/// ([`pending_start_add`], `AMB-D-1264`).
#[derive(Clone, Debug, Default)]
pub struct NewPendingStart<'a> {
    /// The role it is a start of — one started by a trigger.
    pub role_id: i64,
    /// The trigger that says to start, one of the same automation's own.
    pub trigger_id: i64,
    /// The key it hands on (`AMB-D-1261`), blank for none.
    pub key: &'a str,
    /// The title and notes it hands on, blank for none.
    pub title: &'a str,
    pub notes: &'a str,
    /// The data it hands on as JSON text of at most [`MAX_TRIGGER_DATA_BYTES`], blank for none.
    pub data: &'a str,
    /// The files it hands on, their bytes already in the blob store, in the order it names them.
    pub files: &'a [automation_run::TriggerFileRead],
}

/// **Keep one pending start of a role started by a trigger** (`AMB-D-1259`) — what the trigger hands on
/// in the row (blank kept as none), the role's and the trigger's names as they are now, and each file
/// attached to it ([`AttachmentTarget::AutomationPendingStart`]) as `created_by` attached it. Written
/// whether or not a seat is free or the run limit is reached: those make it wait, not go unwritten
/// (`AMB-D-1260`).
///
/// Refused where the role does not start by a trigger, where the trigger is not one of the role's
/// automation, and where the data is not JSON or is over [`MAX_TRIGGER_DATA_BYTES`]. The files are held
/// to the limit every attachment is, where they were taken into the blob store.
pub fn pending_start_add(
    tx: &WriteTx<'_>,
    new: &NewPendingStart<'_>,
    created_by: crate::model::ActorKind,
) -> Result<AutomationPendingStart> {
    let role = live_role(tx, new.role_id)?;
    if role.starts_by != RoleStart::Trigger {
        return Err(Error::invalid(format!(
            "role '{}' starts by a task, so a trigger aimed at it files a task rather than a pending start",
            role.name
        )));
    }
    let trigger = live_trigger(tx, new.trigger_id)?;
    if trigger.automation_id != role.automation_id {
        return Err(Error::invalid(format!(
            "trigger '{}' is not one of the automation role '{}' is in",
            new.trigger_id, role.name
        )));
    }
    let data = checked_trigger_data(new.data)?;
    let kept = |text: &str| (!text.trim().is_empty()).then(|| text.to_string());
    let now = Timestamp::now();
    let pending = AutomationPendingStart {
        id: read::next_id(tx.conn(), "automation_pending_start")?,
        automation_id: role.automation_id,
        role_id: role.id,
        role_name: role.name.clone(),
        trigger_id: Some(trigger.id),
        trigger_name: trigger.name.clone(),
        key: checked_trigger_key(new.key),
        title: kept(new.title.trim()),
        notes: kept(new.notes),
        data,
        run_id: None,
        incident_task_id: None,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_pending_start(&pending))?;
    for file in new.files {
        crate::ops::attachment::add_blob(
            tx,
            AttachmentTarget::AutomationPendingStart,
            pending.id,
            &file.blob.hash,
            &file.filename,
            file.mime.as_deref(),
            i64::try_from(file.blob.size_bytes).unwrap_or(i64::MAX),
            created_by,
        )?;
    }
    Ok(pending)
}

/// **Write who holds one pending start, and what it waits for** — `run_id` the run whose round takes it,
/// `None` to let it wait again, and `incident_task_id` the task a failed round that held it was filed as
/// (`AMB-D-1263`), `None` for none. One already so is answered as it stands, and nothing is written.
pub(crate) fn pending_start_hold(
    tx: &WriteTx<'_>,
    before: &AutomationPendingStart,
    run_id: Option<i64>,
    incident_task_id: Option<i64>,
) -> Result<AutomationPendingStart> {
    if before.run_id == run_id && before.incident_task_id == incident_task_id {
        return Ok(before.clone());
    }
    let after = AutomationPendingStart { run_id, incident_task_id, updated_at: Timestamp::now(), ..before.clone() };
    crate::ops::emit_update(tx, record::automation_pending_start(before), record::automation_pending_start(&after))?;
    Ok(after)
}

/// Delete one pending start with the files attached to it. Returns the blob hashes those attachments
/// pointed at, for the caller to reclaim once the transaction commits.
pub fn pending_start_delete(tx: &WriteTx<'_>, id: i64) -> Result<Vec<String>> {
    let orphaned = crate::ops::sweep_polymorphic(tx, AttachmentTarget::AutomationPendingStart, id)?;
    tx.delete_record("automation_pending_start", id)?;
    Ok(orphaned)
}

/// Delete every pending start of one role, with their files, and let go of the blobs they pointed at
/// once the transaction commits ([`WriteTx::let_blobs_go`]).
fn drop_pending_starts_of(tx: &WriteTx<'_>, role_id: i64) -> Result<()> {
    let mut orphaned = Vec::new();
    for pending in read::automation_pending_start_ids_of_role(tx.conn(), role_id)? {
        orphaned.extend(pending_start_delete(tx, pending)?);
    }
    tx.let_blobs_go(orphaned);
    Ok(())
}

/// Delete one launch, with how many were in each role for it, which names it. Its runs have to be gone
/// already.
pub(crate) fn launch_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    for row in read::automation_launch_roles(tx.conn(), id)? {
        tx.delete_record("automation_launch_role", row.id)?;
    }
    tx.delete_record("automation_launch", id)?;
    Ok(())
}

/// Delete one run and everything filed under it — the values each step execution carried, the
/// executions themselves with whatever was attached to them, and the tasks the run worked on. Returns the
/// blob hashes those attachments pointed at, for the caller to reclaim once the transaction commits.
/// **Its folder in the run log goes too**, once the transaction commits ([`WriteTx::forget_run`]).
///
/// **Nothing refuses this, and nobody reaches for one run by hand** — what calls it is a delete of what
/// it is filed under, the project's or an archived automation's ([`delete`]), and the cap on how many
/// runs a role keeps ([`let_old_runs_go`]). A run is the record of what happened, so there is no reason
/// to keep it once what it is filed under is gone.
///
/// The order is what the `RESTRICT` clauses insist on: a value names the execution that produced it as
/// well as the one that received it (`from_run_step_id`), so every value of the run goes before any
/// execution does; and an execution names the task row it was run under, so that goes after it.
pub(crate) fn run_delete(tx: &WriteTx<'_>, id: i64) -> Result<Vec<String>> {
    // The row is read only for the folder's name, so a store keeping no run log never reads it.
    if tx.run_logs().is_some() {
        if let Some(run) = read::automation_run(tx.conn(), id)? {
            tx.forget_run(&run);
        }
    }
    let steps = read::automation_run_step_ids(tx.conn(), id)?;
    for step in &steps {
        for value in read::automation_run_value_ids(tx.conn(), *step)? {
            tx.delete_record("automation_run_value", value)?;
        }
    }
    let mut orphaned = Vec::new();
    for step in steps {
        orphaned.extend(crate::ops::sweep_polymorphic(tx, AttachmentTarget::AutomationRunStep, step)?);
        tx.delete_record("automation_run_step", step)?;
    }
    // A task passed on names the round that passed it, so it goes before the round does.
    for pass in read::automation_run_pass_ids(tx.conn(), id)? {
        tx.delete_record("automation_run_pass", pass)?;
    }
    for run_task in read::automation_run_task_ids(tx.conn(), id)? {
        tx.delete_record("automation_run_task", run_task)?;
    }
    // The files the trigger that started it handed on hang off the run (`AMB-D-1133`).
    orphaned.extend(crate::ops::sweep_polymorphic(tx, AttachmentTarget::AutomationRun, id)?);
    tx.delete_record("automation_run", id)?;
    Ok(orphaned)
}

/// **How many runs one role keeps** — the newest of them. A run bound to no role, its role deleted since,
/// is kept in a group of its own per automation, which keeps as many. A launch has no cap of its own: an
/// ended one goes once its last run has ([`let_old_runs_go`]).
pub const RUNS_KEPT_PER_ROLE: usize = 1_000;

/// **Let the old runs of one role go** — those of `run`'s role past the newest [`RUNS_KEPT_PER_ROLE`],
/// each deleted whole with its rounds and its folder in the run log ([`run_delete`]), oldest first.
/// Answers how many went. Asked as each run ends (`ops::automation_stop`'s `ended`): a failure seen
/// since, or a run whose filed task was closed since, goes the next time a run of its role ends.
///
/// - **Only a run that is over goes** — completed, failed or canceled; a failure only once somebody has
///   seen it (`AMB-D-989`); and only once every task filed for it — on the run and on each of its rounds
///   — is closed. A run held back stays past the cap until it can go, and the next time asks again.
/// - **`run` itself stays**: the operation that asked is still answering with it.
/// - **The rounds go with it**, and nothing reads past it: the count of rounds stopped in a row and the
///   runs by task read the runs that are left (`AMB-D-1139`).
/// - **It stops before the change feed outruns a reader the feed waits for** — the registered reader
///   furthest behind that the trim waits for ([`crate::store_engine::reader_waited_for`], `AMB-D-1165`):
///   once what the feed holds past where that reader read up to, this operation's rows counted in, comes
///   to more than half of what the reader may fall behind and still keep its place — the window the feed
///   keeps ([`crate::store_engine::CHANGE_FEED_RETAIN`], `AMB-D-726`), or what re-reading the whole store
///   would hand it if that is more. What is left goes the next time. A reader the trim does not wait for —
///   switched off, one that has read nothing yet, one with no server, or one so far behind that re-reading
///   the whole store is the cheaper road — reads the whole store again anyway, and with none waited for it
///   is this operation's own rows that are held to half the window.
/// - **An ended launch goes once no run is left in it** ([`launch_delete`]), after the runs — of every
///   automation, not only `run`'s, so a launch a person stopped after its last run had gone goes too. A
///   launch still running or paused stays, however few runs it has: a person ends it
///   (`ops::automation_stop`'s `stop_launch`, `cancel_launch`). Not counted in the answer.
/// - **The blobs** of the files that go are reclaimed once the commit succeeds, those no other attachment
///   points at ([`WriteTx::let_blobs_go`]), as a round's are.
pub(crate) fn let_old_runs_go(tx: &WriteTx<'_>, run: &crate::model::AutomationRun) -> Result<usize> {
    let_old_runs_go_past(tx, run, RUNS_KEPT_PER_ROLE, crate::store_engine::CHANGE_FEED_RETAIN / 2)
}

/// [`let_old_runs_go`], keeping `keep` runs a role and stopping once the feed is `room` rows past the
/// reader the feed waits for — or half of what re-reading the whole store would hand that reader, if that
/// is more.
pub(crate) fn let_old_runs_go_past(tx: &WriteTx<'_>, run: &crate::model::AutomationRun, keep: usize, room: i64) -> Result<usize> {
    let conn = tx.conn();
    let feed = FeedRoom::of(conn, room)?;
    let mut gone = 0;
    for old in read::automation_runs_past(conn, run.automation_id, run.role_id, keep)? {
        if old.id == run.id || !may_go(conn, &old)? {
            continue;
        }
        if feed.is_full(tx) {
            break;
        }
        tx.let_blobs_go(run_delete(tx, old.id)?);
        gone += 1;
    }
    // A launch whose last run has just gone, and one that ended with no run left in it before, goes
    // after its runs, within the same room: what is left goes the next time.
    for launch in read::automation_launch_ids_ended_without_runs(conn)? {
        if feed.is_full(tx) {
            break;
        }
        launch_delete(tx, launch)?;
    }
    Ok(gone)
}

/// **How far one operation that deletes in bulk may still write to the change feed** — up to `room` rows
/// past where the reader the feed waits for read up to ([`crate::store_engine::reader_waited_for`],
/// `AMB-D-1165`), or half of what re-reading the whole store would hand that reader if that is more. With
/// no reader waited for, it is this operation's own rows that are held to `room`. Read once, before the
/// operation deletes anything: the feed's head does not move until the commit.
pub(crate) struct FeedRoom {
    /// How far the feed's head already is past the reader, before this operation's rows.
    behind: i64,
    room: i64,
}

impl FeedRoom {
    pub(crate) fn of(conn: &Connection, room: i64) -> Result<Self> {
        let head = read::change_feed_head(conn)?;
        Ok(match crate::store_engine::reader_waited_for(conn, head, i64::MAX)? {
            Some(reader) => FeedRoom { behind: head - reader.cursor, room: room.max(reader.whole / 2) },
            None => FeedRoom { behind: 0, room },
        })
    }

    /// Whether the rows `tx` has earned so far take the feed past the room — the point to stop at, and
    /// leave what is left for the next time.
    pub(crate) fn is_full(&self, tx: &WriteTx<'_>) -> bool {
        self.behind + tx.feed_rows_pending() > self.room
    }
}

/// **Let the detail of finished runs go from the store, once the run log holds it** — of the runs that
/// are over, the step executions of each round whose file the run log holds, and those no round holds
/// once their file is there, with their values and the files attached to them
/// ([`let_rounds_of_a_finished_run_go`]). The runs of `run`'s role go first, then
/// those of every other automation and role, oldest run first within each. Answers how many rounds let
/// their detail go.
/// Asked as each run ends (`ops::automation_stop`'s `ended`), after the runs past what the role keeps have
/// gone ([`let_old_runs_go`]), and sharing the room they left in the feed.
///
/// - **Every role, not only the one that ended**: a role whose runs no longer end would otherwise keep
///   its finished runs' detail for good, and so would the detail the store held before the run log took
///   it over. Each run that ends anywhere takes some of it, within the room — never all of it in one
///   write, which would take the feed past its reader (`AMB-D-1165`).
/// - **A run's last round goes the next time a run ends**, not as the run ends: its file is written
///   after the commit that ends it ([`WriteTx::record_round`]), and a round goes only once its file is
///   there. So do the steps no round holds (`run_task_id` NULL, [`WriteTx::record_loose`]).
/// - **What stays**: the run row, every round row (`automation_run_task`), every task a round passed on
///   (`automation_run_pass`), the files on the run itself (`AMB-D-1133`), and the detail whose file is
///   not there. An engine with no run log lets nothing go.
/// - **It stops before the change feed outruns a reader the feed waits for**, as [`let_old_runs_go`]
///   does ([`FeedRoom`]), between one round and the next. What is left goes the next time.
pub(crate) fn let_finished_rounds_go(tx: &WriteTx<'_>, run: &crate::model::AutomationRun) -> Result<usize> {
    let_finished_rounds_go_past(tx, run, crate::store_engine::CHANGE_FEED_RETAIN / 2)
}

/// [`let_finished_rounds_go`], stopping once the feed is `room` rows past the reader the feed waits for
/// ([`FeedRoom`]).
pub(crate) fn let_finished_rounds_go_past(tx: &WriteTx<'_>, run: &crate::model::AutomationRun, room: i64) -> Result<usize> {
    if tx.run_logs().is_none() {
        return Ok(0);
    }
    let conn = tx.conn();
    let feed = FeedRoom::of(conn, room)?;
    let (mut runs, others): (Vec<_>, Vec<_>) = read::automation_runs_over_with_detail(conn)?
        .into_iter()
        .partition(|over| over.automation_id == run.automation_id && over.role_id == run.role_id);
    runs.extend(others);
    let mut gone = 0;
    for over in runs {
        if feed.is_full(tx) {
            break;
        }
        gone += let_rounds_of_a_finished_run_go(tx, &over, &feed)?;
    }
    Ok(gone)
}

/// **Let the detail of one finished run's rounds go**, each round whose file the run log holds, oldest
/// first, then the steps no round holds once their file is there ([`crate::run_log::LOOSE_FILE_NAME`]),
/// until the feed is full ([`FeedRoom::is_full`]). Answers how many rounds went, the steps no round
/// holds counting as one.
///
/// - **Only a run that is over** — completed, failed or canceled — and **a failure only once somebody has
///   seen it** (`AMB-D-989`): until then its last step's screen is what the person looks at. Any other
///   run lets nothing go, and so does an engine with no run log.
/// - **Steps no round holds with no file yet are gathered for one** ([`WriteTx::record_loose`]) — a run
///   that ended before the file was kept, or whose file a crash lost — and go the next time, once it is
///   there, as a round does.
/// - **The order** is a round's let-go's ([`super::automation_step::let_steps_go`]).
/// - **The blobs** of the files that go are reclaimed once the commit succeeds ([`WriteTx::let_blobs_go`]).
pub(crate) fn let_rounds_of_a_finished_run_go(tx: &WriteTx<'_>, run: &crate::model::AutomationRun, feed: &FeedRoom) -> Result<usize> {
    use crate::model::AutomationRunStatus as S;
    let Some(place) = tx.run_logs() else { return Ok(0) };
    let over = matches!(run.status, S::Completed | S::Failed | S::Canceled) && run.ended_at.is_some();
    if !over || (run.status == S::Failed && run.acknowledged_at.is_none()) {
        return Ok(0);
    }
    let conn = tx.conn();
    let dir = crate::run_log::dir_of(&place.runs, run);
    let loose_written = dir.join(crate::run_log::LOOSE_FILE_NAME).exists();
    let mut steps = read::automation_run_steps_of(conn, run.id)?;
    if !loose_written && steps.iter().any(|s| s.run_task_id.is_none()) {
        tx.record_loose(run.id);
    }
    if !dir.exists() {
        return Ok(0);
    }
    let now = Timestamp::now();
    let mut gone = 0;
    for round in read::automation_run_tasks_of(conn, run.id)? {
        if !steps.iter().any(|s| s.run_task_id == Some(round.id))
            || !dir.join(crate::run_log::round_file_name(round.seq)).exists()
        {
            continue;
        }
        if feed.is_full(tx) {
            break;
        }
        let (going, staying): (Vec<_>, Vec<_>) = steps.into_iter().partition(|s| s.run_task_id == Some(round.id));
        let going: Vec<i64> = going.iter().map(|s| s.id).collect();
        super::automation_step::let_steps_go(tx, &going, now)?;
        steps = staying;
        gone += 1;
    }
    let loose: Vec<i64> = steps.iter().filter(|s| s.run_task_id.is_none()).map(|s| s.id).collect();
    if loose_written && !loose.is_empty() && !feed.is_full(tx) {
        super::automation_step::let_steps_go(tx, &loose, now)?;
        gone += 1;
    }
    Ok(gone)
}

/// Whether one old run may go ([`let_old_runs_go`]): over, seen if it failed, and every task filed for it
/// closed. A task deleted since names nothing, so it holds nothing back.
fn may_go(conn: &Connection, run: &crate::model::AutomationRun) -> Result<bool> {
    use crate::model::AutomationRunStatus as S;
    let over = matches!(run.status, S::Completed | S::Failed | S::Canceled) && run.ended_at.is_some();
    if !over || (run.status == S::Failed && run.acknowledged_at.is_none()) {
        return Ok(false);
    }
    let mut filed: Vec<i64> = run.incident_task_id.into_iter().collect();
    filed.extend(read::automation_run_tasks_of(conn, run.id)?.into_iter().filter_map(|r| r.incident_task_id));
    for task in filed {
        if read::task_status(conn, task)?.is_some_and(|s| !s.is_closed()) {
            return Ok(false);
        }
    }
    Ok(true)
}

// ───────────────────────────── placements ─────────────────────────────

/// **Put an action on an automation.** The row carries nothing of the action's own: what it holds is
/// which action stands here, and — through the answers written on it and the lines drawn to it — what
/// belongs to this spot rather than to the library.
///
/// The action has to be within reach of the automation's project: its own project's library, or the
/// device's. Another project's is refused — the prompt would be read across a boundary that is there to
/// keep one project's context out of another's.
pub fn placement_add(
    tx: &WriteTx<'_>,
    automation_id: i64,
    action_id: i64,
) -> Result<AutomationPlacement> {
    rewritable(tx, Def::Automation(automation_id))?;
    let automation = live_automation(tx, automation_id)?;
    checked_action(tx, &automation, action_id)?;
    put_placement(tx, &automation, action_id)
}

/// Write one placement row at the bottom of an automation's list — what [`placement_add`] does once it
/// has asked whether the action is within reach.
///
/// It stands on the action's newest saved version, or on none where nobody has saved one — which is
/// every built-in, whose `action_id` already names one version (`AMB-D-1000`), but the split by its
/// input, saved as a person's action is (`AMB-D-1234`).
fn put_placement(tx: &WriteTx<'_>, automation: &Automation, action_id: i64) -> Result<AutomationPlacement> {
    let sibs = read::automation_placement_siblings(tx.conn(), automation.id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let version = read::automation_action_version_latest(tx.conn(), action_id)?.map(|v| v.version);
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_placement")?;
    let placement = AutomationPlacement {
        id,
        automation_id: automation.id,
        action_id,
        version,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_placement(&placement))?;
    Ok(placement)
}

/// **Put an action in on a line**, which is the one road by which a placement joins a picture already
/// drawn — the automation's twin of [`step_insert`]. The edges it writes are that op's, and the
/// reasons are there.
pub fn placement_insert(
    tx: &WriteTx<'_>,
    edge_id: i64,
    action_id: i64,
) -> Result<AutomationPlacement> {
    let edge = live_edge(tx, edge_id)?;
    let automation_id = box_picture(tx, AutomationPictureOwner::Automation, edge.from_id)?;
    let placement = placement_add(tx, automation_id, action_id)?;
    splice_onto_edge(tx, &edge, placement.id)?;
    Ok(placement)
}

/// Which library an action written at the picture lands in: the device's own, which every project on
/// this machine reaches, or the automation's own project's.
///
/// It is these two and not a project id because an automation reaches no other project's library
/// ([`checked_action`]) — naming one would only be a way of asking for a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionShelf {
    /// The device's own library.
    Device,
    /// The library of the project the automation being built belongs to.
    Project,
}

impl ActionShelf {
    /// The `project_id` an action on this shelf is born with, for an automation in `project_id`.
    fn under(self, project_id: i64) -> Option<i64> {
        match self {
            ActionShelf::Device => None,
            ActionShelf::Project => Some(project_id),
        }
    }
}

/// **Make an empty action and put it in on a line.** Where it goes is decided by the press, before
/// there is anything in it: the reader goes on to build the action and comes back to find it standing
/// where they meant it to (`AMB-D-956`). A picture with nothing on it has no line to press, and what
/// goes there first is put on by [`placement_add`].
///
/// **What it takes is a name and a library, and nothing else.** The inside of an action is its steps,
/// and each step carries its own prompt, ways out and outputs — so it is built on the action's own
/// screen, and a dialog that took part of it here would be a second place to declare the same thing
/// (`AMB-D-954`). Until a step is written in it, the launch check refuses the automation on it
/// ([`crate::ops::automation_run`]'s `ActionEmpty`).
///
/// It is one act because half of it is a picture nobody asked for: an action in the library that
/// nothing stands on, or a line running past a spot that was meant to be on it.
///
/// **The action is born still being written** (`AMB-D-1005`), and the reader leaves it one of two ways:
/// its first [`action_save`] keeps it, and [`action_abandon`] takes it and its placement away again.
///
/// Which library it lands in is the dialog's answer ([`ActionShelf`]), not this op's: an action
/// made here is an ordinary action, and where an ordinary action is kept is a choice its author
/// makes.
pub fn placement_insert_new(
    tx: &WriteTx<'_>,
    edge_id: i64,
    shelf: ActionShelf,
    name: &str,
) -> Result<AutomationPlacement> {
    let edge = live_edge(tx, edge_id)?;
    if edge.owner_kind != AutomationPictureOwner::Action {
        let automation_id = box_picture(tx, AutomationPictureOwner::Automation, edge.from_id)?;
        rewritable(tx, Def::Automation(automation_id))?;
        let project_id = live_automation(tx, automation_id)?.project_id;
        let action = write_action(tx, shelf.under(project_id), name, "", true)?;
        let placement = placement_add(tx, automation_id, action.id)?;
        splice_onto_edge(tx, &edge, placement.id)?;
        return Ok(placement);
    }
    Err(Error::invalid(
        "that line is drawn inside an action, and what stands on one is a step — put a step in there \
         instead",
    ))
}

/// **Put an action on after a way out that says nothing yet** — [`placement_insert`] for a way out
/// with no line on it. The way out comes to point at the new placement, and the new placement's own
/// ways out are left saying nothing, for the reader to decide next.
///
/// It is not the "add at the end" [`splice_onto_edge`] has no room for: the way out that was pressed
/// points at the new placement, so it is never a box nothing points at. Without it, a way out with no
/// line has no `+` to press, and the picture cannot grow past its first box until something else is
/// decided there (`AMB-D-1003`).
pub fn placement_insert_at_exit(
    tx: &WriteTx<'_>,
    from_id: i64,
    exit_name: Option<&str>,
    action_id: i64,
) -> Result<AutomationPlacement> {
    let automation_id = live_placement(tx, from_id)?.automation_id;
    rewritable(tx, Def::Automation(automation_id))?;
    open_exit(tx, AutomationPictureOwner::Automation, from_id, exit_name)?;
    let placement = placement_add(tx, automation_id, action_id)?;
    hang_on_exit(tx, AutomationPictureOwner::Automation, from_id, exit_name, placement.id)?;
    Ok(placement)
}

/// **Make an empty action and put it on after a way out that says nothing yet** —
/// [`placement_insert_new`] for a way out with no line on it, and [`placement_insert_at_exit`] for an
/// action made on the spot.
pub fn placement_insert_new_at_exit(
    tx: &WriteTx<'_>,
    from_id: i64,
    exit_name: Option<&str>,
    shelf: ActionShelf,
    name: &str,
) -> Result<AutomationPlacement> {
    let automation_id = live_placement(tx, from_id)?.automation_id;
    rewritable(tx, Def::Automation(automation_id))?;
    open_exit(tx, AutomationPictureOwner::Automation, from_id, exit_name)?;
    let project_id = live_automation(tx, automation_id)?.project_id;
    let action = write_action(tx, shelf.under(project_id), name, "", true)?;
    let placement = placement_add(tx, automation_id, action.id)?;
    hang_on_exit(tx, AutomationPictureOwner::Automation, from_id, exit_name, placement.id)?;
    Ok(placement)
}

/// **An action put on straight after a role's start that files a task, and the built-in Amenbo put on after
/// it** (`AMB-T-5797`) — what the build screen's four ways of putting an action on answer with.
#[derive(Clone, Debug)]
pub struct Placed {
    /// The placement the reader put on.
    pub placement: AutomationPlacement,
    /// The built-in that closes the task, put on after it by [`close_after_filed`] — `None` where
    /// nothing was put on.
    pub closer: Option<AutomationPlacement>,
}

/// **Close the task a run files, after the first action that works on it** (`AMB-T-5797`).
///
/// A run that starts by filing a task holds that task, and a picture that lets it go on without
/// closing it is refused at the launch (`AMB-D-967`). The reader who put one action after a role's
/// start that files the task has nearly always said the whole of what the run does, so the built-in that closes the task is put
/// on after the action's done way out, and that one ends the run. It is an ordinary placement: the
/// reader takes it off or moves it like any other.
///
/// It is put on only where nothing has been decided that it would undo: the placement stands straight
/// after the placement a role's round starts at, which files a task (not after its error way out),
/// its done way out still says
/// nothing, and no placement on the picture closes the task already.
pub fn close_after_filed(
    tx: &WriteTx<'_>,
    from_id: i64,
    exit_name: Option<&str>,
    placed: &AutomationPlacement,
) -> Result<Option<AutomationPlacement>> {
    if exit_name == Some(ERROR_EXIT) {
        return Ok(None);
    }
    let automation = live_automation(tx, placed.automation_id)?;
    if !read::automation_roles_of(tx.conn(), automation.id)?.iter().any(|r| r.entry_placement_id == Some(from_id)) {
        return Ok(None);
    }
    let builtin_of = |action_id: i64| -> Result<Option<String>> {
        Ok(read::automation_action(tx.conn(), action_id)?.and_then(|a| a.builtin))
    };
    let entry = live_placement(tx, from_id)?;
    if builtin_of(entry.action_id)?.as_deref() != Some(super::automation_builtin_make::MAKE_TASK.key) {
        return Ok(None);
    }
    let close_key = super::automation_builtin_close::CLOSE_TASK.key;
    for one in read::automation_placements_of(tx.conn(), automation.id)? {
        if builtin_of(one.action_id)?.as_deref() == Some(close_key) {
            return Ok(None);
        }
    }
    // A done way out renamed away, or one that already goes somewhere, is the reader's decision.
    let Some(done) =
        read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, placed.action_id, None)?
    else {
        return Ok(None);
    };
    if read::automation_edge_for_exit(tx.conn(), AutomationPictureOwner::Automation, placed.id, done.id)?
        .is_some()
    {
        return Ok(None);
    }
    let close = automation_builtin::action(tx, close_key)?;
    let closer = placement_insert_at_exit(tx, placed.id, None, close.id)?;
    edge_add(tx, AutomationPictureOwner::Automation, closer.id, None, EdgeTarget::Done, None)?;
    Ok(Some(closer))
}

/// **The way out a box is to be followed on from**, refused when it already says what happens after
/// it: that one has a line, and a box goes in on the line ([`placement_insert`], [`step_insert`]).
/// Asked before anything is written, so the refusal names the way out rather than an edge.
fn open_exit(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    exit_name: Option<&str>,
) -> Result<AutomationExit> {
    let exit = box_exit(tx, owner_kind, from_id, exit_name)?;
    if read::automation_edge_for_exit(tx.conn(), owner_kind, from_id, exit.id)?.is_some() {
        return Err(Error::invalid(format!(
            "'{}' already says what happens after it — put the {} in on that line instead",
            exit.name,
            box_word(owner_kind)
        )));
    }
    Ok(exit)
}

/// The one line from a way out that said nothing to the box put on after it. It carries the standing
/// limit, as the lines [`splice_onto_edge`] writes into a box do.
fn hang_on_exit(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    exit_name: Option<&str>,
    new_box: i64,
) -> Result<()> {
    edge_add(tx, owner_kind, from_id, exit_name, EdgeTarget::Go(new_box), Some(DEFAULT_MAX_TIMES))?;
    Ok(())
}

/// Reorder a placement within its automation. It moves it in the lists alone — the picture is walked
/// from where each role's round starts along the edges, and no order here reaches it.
pub fn placement_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationPlacement> {
    let before = live_placement(tx, id)?;
    rewritable(tx, Def::Automation(before.automation_id))?;
    let sibs = read::automation_placement_siblings(tx.conn(), before.automation_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_placement(&before), record::automation_placement(&after))?;
    Ok(after)
}

/// **Move a placement onto another saved version of its action** (`AMB-D-1000`) — a newer one, or back
/// to an older one. Amenbo never does this by itself; a person or an AI does it here, on the draft, and
/// it reaches a run once the automation is saved.
///
/// **What the new version does not declare goes from the draft with it**: an edge on a way out it has
/// no longer, a wire from an output or into an input it has no longer, and the choice of who carries out
/// a step it holds no longer. Ways out and ports are matched by id, never by name (`AMB-D-961`), so one
/// renamed between the two versions keeps its lines. The answers to its settings stay, matched by name
/// as ever: one the new version does not declare is read by nothing, and moving back to the old version
/// wants it again.
///
/// Moving onto the version it already stands on writes nothing. Refused for a built-in, whose
/// `action_id` already names one version — but the split by its input, saved as a person's action is —
/// and for a version the action does not have. Not refused while a run of the automation goes on
/// (`AMB-D-1015`).
pub fn placement_version_set(tx: &WriteTx<'_>, id: i64, version: i64) -> Result<AutomationPlacement> {
    let before = live_placement(tx, id)?;
    rewritable(tx, Def::Automation(before.automation_id))?;
    rewritable_for(tx, Def::Action(before.action_id), Rewrite::Around)?;
    let saved = read::automation_action_version(tx.conn(), before.action_id, version)?.ok_or_else(|| {
        Error::not_found(format!("version {version} of action '{}' not found", before.action_id))
    })?;
    if before.version == Some(version) {
        return Ok(before);
    }
    fn ids<T: serde::de::DeserializeOwned>(json: &str, id: fn(&T) -> i64) -> Result<BTreeSet<i64>> {
        let rows: Vec<T> = serde_json::from_str(json).map_err(Error::from)?;
        Ok(rows.iter().map(id).collect())
    }
    let steps = ids(&saved.steps, |s: &AutomationStep| s.id)?;
    let exits = ids(&saved.exits, |e: &AutomationExit| e.id)?;
    let ports = ids(&saved.ports, |p: &AutomationPort| p.id)?;
    let on = AutomationPictureOwner::Automation;
    for edge in read::automation_edges_of(tx.conn(), on, before.automation_id)? {
        if edge.from_id == id && !exits.contains(&edge.exit_id) {
            tx.delete_record("automation_edge", edge.id)?;
        }
    }
    for wire in read::automation_wires_of(tx.conn(), on, before.automation_id)? {
        let from_gone = wire.from_id == id
            && (wire.from_exit_id.is_some_and(|exit| !exits.contains(&exit))
                || !ports.contains(&wire.from_port_id));
        let to_gone = wire.to_id == id && !ports.contains(&wire.to_port_id);
        if from_gone || to_gone {
            tx.delete_record("automation_wire", wire.id)?;
        }
    }
    for chosen in read::automation_placement_steps_of(tx.conn(), id)? {
        if !steps.contains(&chosen.step_id) {
            tx.delete_record("automation_placement_step", chosen.id)?;
        }
    }
    let after = AutomationPlacement { version: Some(version), updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation_placement(&before), record::automation_placement(&after))?;
    Ok(after)
}

/// Take a placement off its automation, with the answers written on it and every edge and wire
/// naming it at either end. A role whose round started there is left with no way of working until one
/// is chosen again. The action it stood on is untouched.
pub fn placement_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let placement = live_placement(tx, id)?;
    rewritable(tx, Def::Automation(placement.automation_id))?;
    delete_placement_row(tx, id)
}

/// One placement and everything hanging off it — what [`placement_delete`] and [`delete`] walk.
fn delete_placement_row(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    drop_role_entries(tx, &live_placement(tx, id)?)?;
    delete_lines_naming_box(tx, AutomationPictureOwner::Automation, id)?;
    delete_cfgs(tx, AutomationCfgOwner::Placement, id)?;
    for chosen in read::automation_placement_step_ids(tx.conn(), id)? {
        tx.delete_record("automation_placement_step", chosen)?;
    }
    tx.delete_record("automation_placement", id)?;
    Ok(())
}

/// **Choose who carries one step out at one placement** — the agent, and the model where one is
/// named. `model` `None` leaves the agent's own default. It is the first of the three a step's agent is
/// chosen from, ahead of its role's default and Amenbo's ([`automation_run::check`]).
///
/// The step has to be one of the action standing on the placement: a choice for any other step would
/// be written and never read. The row is written the first time somebody chooses and rewritten after
/// that, the way [`cfg_set`] answers a setting.
pub fn placement_step_set(
    tx: &WriteTx<'_>,
    placement_id: i64,
    step_id: i64,
    agent: &str,
    model: Option<&str>,
) -> Result<AutomationPlacementStep> {
    let placement = live_placement(tx, placement_id)?;
    rewritable(tx, Def::Automation(placement.automation_id))?;
    checked_step_of_placement(tx, &placement, step_id)?;
    if let Some(key) = live_step(tx, step_id)?.builtin {
        return Err(Error::invalid(format!(
            "step '{step_id}' is the built-in '{key}', which Amenbo carries out itself — nobody is \
             chosen to carry it out"
        )));
    }
    let agent = checked_name("agent", agent)?;
    let model = match model {
        Some(model) => Some(checked_name("model", model)?),
        None => None,
    };
    let now = Timestamp::now();
    if let Some(before) = read::automation_placement_step_for(tx.conn(), placement_id, step_id)? {
        let mut after = before.clone();
        after.agent = agent;
        after.model = model;
        after.updated_at = now;
        emit_update(
            tx,
            record::automation_placement_step(&before),
            record::automation_placement_step(&after),
        )?;
        return Ok(after);
    }
    let chosen = AutomationPlacementStep {
        id: read::next_id(tx.conn(), "automation_placement_step")?,
        placement_id,
        step_id,
        agent,
        model,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_placement_step(&chosen))?;
    Ok(chosen)
}

/// **Take back the choice of who carries one step out at one placement**, leaving nobody chosen there.
/// The step then falls back to its role's default, else Amenbo's; where neither names an agent, a
/// launch that would open it is refused. Nothing chosen is nothing to take back, and that is not an
/// error.
pub fn placement_step_clear(tx: &WriteTx<'_>, placement_id: i64, step_id: i64) -> Result<()> {
    let placement = live_placement(tx, placement_id)?;
    rewritable(tx, Def::Automation(placement.automation_id))?;
    checked_step_of_placement(tx, &placement, step_id)?;
    if let Some(chosen) = read::automation_placement_step_for(tx.conn(), placement_id, step_id)? {
        tx.delete_record("automation_placement_step", chosen.id)?;
    }
    Ok(())
}

/// The step a choice is made for has to be inside the action standing on the placement.
fn checked_step_of_placement(
    tx: &WriteTx<'_>,
    placement: &AutomationPlacement,
    step_id: i64,
) -> Result<()> {
    let step = live_step(tx, step_id)?;
    if step.action_id != placement.action_id {
        return Err(Error::invalid(format!(
            "step '{step_id}' is not inside the action placed at placement '{}'",
            placement.id
        )));
    }
    Ok(())
}

// ───────────────────────────── roles ─────────────────────────────

/// What a new role is made of. Only the name is required; the rest may be written later
/// ([`role_update`]).
#[derive(Clone, Debug, Default)]
pub struct NewRole {
    pub name: String,
    /// How many are in it, from 1 up to [`MAX_ROLE_HEADCOUNT`]. `None` is [`DEFAULT_ROLE_HEADCOUNT`].
    pub headcount: Option<u32>,
    /// The order it takes its tasks in. `None` is [`TakeOrder::Priority`].
    pub take_order: Option<TakeOrder>,
    /// How its round starts. `None` is [`RoleStart::Task`].
    pub starts_by: Option<RoleStart>,
    /// The icon it is drawn with, by the name the GUI knows it under.
    pub icon: Option<String>,
    /// The placement its round starts at — one of the same automation's.
    pub entry_placement_id: Option<i64>,
    /// The agent its steps fall back to.
    pub agent: Option<String>,
    /// The model beside `agent`. Named only with an agent.
    pub model: Option<String>,
}

/// What [`role_update`] writes. Only the `Some` fields are written; `Some(None)` takes the value away.
#[derive(Clone, Debug, Default)]
pub struct RoleChange {
    pub name: Option<String>,
    /// How many are in it, from 1 up to [`MAX_ROLE_HEADCOUNT`].
    pub headcount: Option<u32>,
    /// The order it takes its tasks in.
    pub take_order: Option<TakeOrder>,
    /// How its round starts. Changing it takes away where its round starts (`AMB-D-1142`).
    pub starts_by: Option<RoleStart>,
    pub icon: Option<Option<String>>,
    pub entry_placement_id: Option<Option<i64>>,
    /// Taking the agent away takes the model with it.
    pub agent: Option<Option<String>>,
    pub model: Option<Option<String>>,
}

fn live_role(tx: &WriteTx<'_>, id: i64) -> Result<AutomationRole> {
    role_in(tx.conn(), id)
}

/// The role with this id, read on `conn`, or not found.
fn role_in(conn: &Connection, id: i64) -> Result<AutomationRole> {
    read::automation_role(conn, id)?.ok_or_else(|| not_found("role", id))
}

/// A role's icon, agent or model: not blank, where one is written.
fn checked_opt(what: &str, value: Option<&str>) -> Result<Option<String>> {
    value.map(|v| checked_name(what, v)).transpose()
}

/// How many are in a role: from 1 up to [`MAX_ROLE_HEADCOUNT`] (`AMB-D-1124`). A number past it is turned
/// away rather than brought down to it, so what is written is what was asked for.
pub(crate) fn checked_headcount(headcount: u32) -> Result<u32> {
    if !(1..=MAX_ROLE_HEADCOUNT).contains(&headcount) {
        return Err(Error::invalid(format!(
            "how many are in a role is from 1 to {MAX_ROLE_HEADCOUNT}, not {headcount}"
        )));
    }
    Ok(headcount)
}

/// The most runs of an automation that go at once: from 1 up to [`MAX_RUN_LIMIT`] (`AMB-D-1145`), checked
/// as a headcount is ([`checked_headcount`], `AMB-D-1122`). A number past it is turned away rather than
/// brought down to it. No limit is `None`, which is not asked here.
pub(crate) fn checked_run_limit(limit: u32) -> Result<u32> {
    if !(1..=MAX_RUN_LIMIT).contains(&limit) {
        return Err(Error::invalid(format!(
            "the most runs of an automation that go at once is from 1 to {MAX_RUN_LIMIT}, not {limit}"
        )));
    }
    Ok(limit)
}

/// The placement a role's round starts at has to be one of the same automation's.
fn checked_role_entry(tx: &WriteTx<'_>, automation_id: i64, placement_id: Option<i64>) -> Result<()> {
    let Some(placement_id) = placement_id else { return Ok(()) };
    if live_placement(tx, placement_id)?.automation_id != automation_id {
        return Err(Error::invalid(format!(
            "placement '{placement_id}' belongs to another automation, so a role of this one cannot start \
             there"
        )));
    }
    Ok(())
}

/// A model is named beside an agent: it is the agent's model, and with no agent it names nothing.
fn checked_role_model(role: &AutomationRole) -> Result<()> {
    if role.agent.is_none() && role.model.is_some() {
        return Err(Error::invalid(format!(
            "role '{}' has no agent, so it cannot name a model — choose its agent first",
            role.name
        )));
    }
    Ok(())
}

/// **Define a role in an automation**, after the roles already there, and at the bottom of their ranking
/// where they are numbered ([`AutomationRole::priority`]). A role's name is not held unique:
/// what points at a role points at its id. Nothing here asks whether the automation launches — the
/// launch check is where an unfinished definition is refused.
pub fn role_add(tx: &WriteTx<'_>, automation_id: i64, new: NewRole) -> Result<AutomationRole> {
    rewritable(tx, Def::Automation(automation_id))?;
    let name = checked_name("role", &new.name)?;
    let headcount = checked_headcount(new.headcount.unwrap_or(DEFAULT_ROLE_HEADCOUNT))?;
    checked_role_entry(tx, automation_id, new.entry_placement_id)?;
    let sibs = read::automation_role_siblings(tx.conn(), automation_id, None)?;
    let bottom = read::automation_roles_of(tx.conn(), automation_id)?.iter().filter_map(|r| r.priority).max();
    let now = Timestamp::now();
    let role = AutomationRole {
        id: read::next_id(tx.conn(), "automation_role")?,
        automation_id,
        name,
        headcount,
        take_order: new.take_order.unwrap_or_default(),
        starts_by: new.starts_by.unwrap_or_default(),
        icon: checked_opt("icon", new.icon.as_deref())?,
        entry_placement_id: new.entry_placement_id,
        agent: checked_opt("agent", new.agent.as_deref())?,
        model: checked_opt("model", new.model.as_deref())?,
        priority: bottom.map(|n| n + 1),
        order_key: place(&sibs, &Position::Bottom)?,
        created_at: now,
        updated_at: now,
    };
    checked_role_model(&role)?;
    emit_create(tx, record::automation_role(&role))?;
    Ok(role)
}

/// Change a role's name, how many are in it, the order it takes its tasks in, how its round starts, icon,
/// way of working (the placement its round starts at), or default agent and model. Only the fields
/// `change` names are written.
///
/// **Changing how its round starts takes away where it starts** (`AMB-D-1142`), unless the same change
/// names a start: what a round may start at is not the same for the two ways (`AMB-D-1132`). What is
/// placed stays on the picture, and the launch check names whatever no longer fits. A role failed rounds
/// are filed to cannot be made to start by a trigger, which takes no task. A role made to start by a task
/// lets its pending starts go, with their files: nothing takes them any more.
pub fn role_update(tx: &WriteTx<'_>, id: i64, change: RoleChange) -> Result<AutomationRole> {
    let before = live_role(tx, id)?;
    rewritable(tx, Def::Automation(before.automation_id))?;
    let mut after = before.clone();
    if let Some(name) = &change.name {
        after.name = checked_name("role", name)?;
    }
    if let Some(headcount) = change.headcount {
        after.headcount = checked_headcount(headcount)?;
    }
    if let Some(take_order) = change.take_order {
        after.take_order = take_order;
    }
    if let Some(starts_by) = change.starts_by.filter(|&s| s != before.starts_by) {
        if starts_by == RoleStart::Trigger {
            let automation = live_automation(tx, before.automation_id)?;
            if automation.failures_to == Some(FailuresTo::Role { role_id: id }) {
                return Err(Error::invalid(format!(
                    "failed rounds are filed to role '{}', so it cannot start by a trigger, which takes no \
                     task — file them to another role or a person first",
                    before.name
                )));
            }
        }
        if starts_by == RoleStart::Task {
            drop_pending_starts_of(tx, id)?;
        }
        after.starts_by = starts_by;
        after.entry_placement_id = None;
    }
    if let Some(icon) = &change.icon {
        after.icon = checked_opt("icon", icon.as_deref())?;
    }
    if let Some(entry) = change.entry_placement_id {
        checked_role_entry(tx, before.automation_id, entry)?;
        after.entry_placement_id = entry;
    }
    if let Some(agent) = &change.agent {
        after.agent = checked_opt("agent", agent.as_deref())?;
        if after.agent.is_none() {
            after.model = None;
        }
    }
    if let Some(model) = &change.model {
        after.model = checked_opt("model", model.as_deref())?;
    }
    checked_role_model(&after)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_role(&before), record::automation_role(&after))?;
    Ok(after)
}

/// What [`role_start_take_task`] and [`role_start_at`] answer with: the role as it now stands, and the
/// placement its round starts at.
#[derive(Clone, Debug)]
pub struct RoleStarted {
    pub role: AutomationRole,
    /// What was put on for the role to start at.
    pub placement: AutomationPlacement,
}

/// **Give a role that starts nowhere its start: the built-in that takes a task** (`AMB-D-1123`). Each role
/// takes its own tasks, so the only start a role launches from is a placement of that built-in. It is
/// put on at the bottom of the automation's placements and the role's round is made to start there.
///
/// A role that already starts somewhere is refused, and nothing is put on: its start is changed on the
/// role ([`role_update`]), not by putting another built-in on beside it. So is a role started by a
/// trigger, which takes no task (`AMB-D-1132`): its start is put on by [`role_start_at`].
pub fn role_start_take_task(tx: &WriteTx<'_>, role_id: i64) -> Result<RoleStarted> {
    let role = unstarted_role(tx, role_id, RoleStart::Task)?;
    let action = automation_builtin::action(tx, super::automation_builtin_take::TAKE_TASK.key)?;
    let placement = placement_add(tx, role.automation_id, action.id)?;
    let change = RoleChange { entry_placement_id: Some(Some(placement.id)), ..RoleChange::default() };
    let role = role_update(tx, role_id, change)?;
    Ok(RoleStarted { role, placement })
}

/// The role `role_id`, where it may be given a start by a press made for a role that starts `by`: its
/// automation can still be written, it starts that way, and it starts nowhere yet.
fn unstarted_role(tx: &WriteTx<'_>, role_id: i64, by: RoleStart) -> Result<AutomationRole> {
    let role = live_role(tx, role_id)?;
    rewritable(tx, Def::Automation(role.automation_id))?;
    if let Some(placement_id) = role.entry_placement_id {
        return Err(Error::invalid(format!(
            "role '{}' already starts at placement '{placement_id}' — change its start on the role instead",
            role.name
        )));
    }
    if role.starts_by != by {
        return Err(Error::invalid(match role.starts_by {
            RoleStart::Task => format!(
                "role '{}' starts by a task, so its round starts at the built-in that takes one — make it \
                 start by a trigger first",
                role.name
            ),
            RoleStart::Trigger => takes_no_task(&role),
        }));
    }
    Ok(role)
}

/// Why a role started by a trigger does not start at the built-in that takes a task.
fn takes_no_task(role: &AutomationRole) -> String {
    format!(
        "role '{}' starts by a trigger and takes no task, so it does not start at the built-in that takes \
         one — put another action on as its start",
        role.name
    )
}

/// **Give a role started by a trigger its start: the action picked for it** (`AMB-D-1127`). It is put
/// on at the bottom of the automation's placements and the role's round is made to start there, in one
/// write — [`role_start_take_task`]'s twin for a role that takes no task.
///
/// Anything within the automation's reach goes, built-ins among them, but the built-in that takes a
/// task: that one stands nowhere but where a role started by a task starts (`AMB-D-1132`). A role
/// started by a task is refused — its start is that built-in — and so is one that already starts
/// somewhere. Nothing is put on when it is refused.
pub fn role_start_at(tx: &WriteTx<'_>, role_id: i64, action_id: i64) -> Result<RoleStarted> {
    let role = unstarted_role(tx, role_id, RoleStart::Trigger)?;
    let builtin = read::automation_action(tx.conn(), action_id)?.and_then(|a| a.builtin);
    if builtin.as_deref().and_then(automation_builtin::find).is_some_and(|b| b.starts_a_role_only()) {
        return Err(Error::invalid(takes_no_task(&role)));
    }
    let placement = placement_add(tx, role.automation_id, action_id)?;
    let change = RoleChange { entry_placement_id: Some(Some(placement.id)), ..RoleChange::default() };
    let role = role_update(tx, role_id, change)?;
    Ok(RoleStarted { role, placement })
}

/// **Make an empty action and give a role started by a trigger its start there** — [`role_start_at`]
/// for an action made on the spot, the way [`placement_insert_new`] is [`placement_insert`]'s. The
/// action is born still being written (`AMB-D-1005`), in the library `shelf` names.
pub fn role_start_new(tx: &WriteTx<'_>, role_id: i64, shelf: ActionShelf, name: &str) -> Result<RoleStarted> {
    let role = unstarted_role(tx, role_id, RoleStart::Trigger)?;
    let project_id = live_automation(tx, role.automation_id)?.project_id;
    let action = write_action(tx, shelf.under(project_id), name, "", true)?;
    role_start_at(tx, role_id, action.id)
}

/// Take a role out of its automation, with its pending starts and their files. The placement its round
/// started at stays on the picture, and the tasks worked under it are left with no role, and so are the
/// runs that are seats of it (`automation_run.role_id` is `SET NULL`) — one still under way then takes what its copies start, as a
/// run with no role does ([`crate::ops::automation_run::roles_started`]). Where failed rounds were filed to it, the automation is
/// left with nobody to file them to, which the launch check refuses until somebody says again. Where the
/// roles are numbered in their ranking, the ones below it move up one place to close the gap.
///
/// **The last role is not taken out**: an automation always has at least one
/// (`invalid_automation_role_last`, carrying the role's name). Its name and the rest can be changed
/// instead ([`role_update`]), or the automation archived and deleted with it ([`delete`]).
pub fn role_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let role = live_role(tx, id)?;
    rewritable(tx, Def::Automation(role.automation_id))?;
    if read::automation_role_siblings(tx.conn(), role.automation_id, Some(id))?.is_empty() {
        return Err(Error::Invalid(
            Msg::new(format!(
                "role '{}' is the last one of its automation, and an automation always has at least one \
                 role — rewrite it instead of taking it out, or archive the automation and delete it",
                role.name
            ))
            .coded(ErrorCode::InvalidAutomationRoleLast)
            .with("role", role.name.as_str()),
        ));
    }
    take_role_off_tasks(tx, id)?;
    stop_filing_failures_to(tx, &role)?;
    take_role_off_triggers(tx, &role)?;
    drop_pending_starts_of(tx, id)?;
    tx.delete_record("automation_role", id)?;
    if role.priority.is_some() {
        ranked_roles(tx, role.automation_id)?;
    }
    Ok(())
}

/// Where a role that is about to go is the one some of its automation's triggers file tasks under, have
/// each of them file them under none; and where it is the one a trigger's condition counts the tasks of,
/// have it count them whatever their role — the tasks worked under it are left with no role, so counting
/// them under it would find none. `automation_trigger.role_id` and `condition_role_id` are `RESTRICT`, so
/// this goes before the role's row does. Each trigger keeps its `next_at`.
fn take_role_off_triggers(tx: &WriteTx<'_>, role: &AutomationRole) -> Result<()> {
    let now = Timestamp::now();
    let let_go = |of: Option<i64>| of.filter(|id| *id != role.id);
    for id in read::automation_trigger_ids_with_role(tx.conn(), role.id)? {
        let before = live_trigger(tx, id)?;
        let condition =
            before.condition.clone().map(|c| TriggerCondition { role_id: let_go(c.role_id), ..c });
        let after = AutomationTrigger { role_id: let_go(before.role_id), condition, updated_at: now, ..before.clone() };
        emit_update(tx, record::automation_trigger(&before), record::automation_trigger(&after))?;
    }
    Ok(())
}

/// Where a role that is about to go is where its automation files failed rounds, leave that unsaid.
/// `automation.failures_to_role_id` is `RESTRICT`, so this goes before the role's row does.
fn stop_filing_failures_to(tx: &WriteTx<'_>, role: &AutomationRole) -> Result<()> {
    let before = live_automation(tx, role.automation_id)?;
    if before.failures_to != Some(FailuresTo::Role { role_id: role.id }) {
        return Ok(());
    }
    let after = Automation { failures_to: None, updated_at: Timestamp::now(), ..before.clone() };
    emit_update(tx, record::automation(&before), record::automation(&after))
}

/// Take a role that is about to go off every task worked under it. `task.role_id` is `RESTRICT`, so
/// this goes before the role's row does. One task at a time, through the ordinary update, so each is a
/// write anything watching the store learns about.
fn take_role_off_tasks(tx: &WriteTx<'_>, role_id: i64) -> Result<()> {
    for task_id in read::task_ids_with_role(tx.conn(), role_id)? {
        crate::ops::task::update(
            tx,
            task_id,
            crate::ops::task::TaskPatch { clear_role: true, ..Default::default() },
        )?;
    }
    Ok(())
}

/// Drop the reference of every role whose round starts at a placement that is about to be taken off.
/// `entry_placement_id` is `RESTRICT`, so this goes before the placement's row does.
fn drop_role_entries(tx: &WriteTx<'_>, placement: &AutomationPlacement) -> Result<()> {
    for before in read::automation_roles_of(tx.conn(), placement.automation_id)? {
        if before.entry_placement_id != Some(placement.id) {
            continue;
        }
        let after =
            AutomationRole { entry_placement_id: None, updated_at: Timestamp::now(), ..before.clone() };
        emit_update(tx, record::automation_role(&before), record::automation_role(&after))?;
    }
    Ok(())
}

// ───────────────────────────── steps ─────────────────────────────

/// What a new step is made of. `show_history`, `show_notes`, `show_decisions` and `show_comments` start
/// on — a step is handed the run's story so far and the task it is on (its notes, the decisions linked to
/// it and its comments) unless somebody says otherwise — while `interactive` and `report_to_task` start
/// off. `expected_minutes` starts unwritten, which is [`crate::model::DEFAULT_EXPECTED_MINUTES`], and
/// `clean_room` starts off.
#[derive(Clone, Debug)]
pub struct NewStep {
    pub name: String,
    pub prompt: String,
    pub interactive: bool,
    /// The name of the setting or the input the working folder is taken from — a name, not a path.
    pub work_dir_ref: Option<String>,
    pub report_to_task: bool,
    pub show_history: bool,
    pub show_notes: bool,
    pub show_decisions: bool,
    pub show_comments: bool,
    /// How long the step is expected to take, in minutes, or `None` for the default.
    pub expected_minutes: Option<i64>,
    /// The script the step is, or `None` for a step an agent carries out (`AMB-D-1016`).
    pub script: Option<NewScript>,
    /// Whether the step is run in a clean room (`AMB-D-1227`) — never together with `script`.
    pub clean_room: bool,
}

/// A script as it is written: the timeout may be left out, and then it is
/// [`DEFAULT_SCRIPT_TIMEOUT_MINUTES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewScript {
    pub program: String,
    pub args: Vec<String>,
    pub timeout_minutes: Option<i64>,
}

impl NewStep {
    /// A step with the six flags where they start.
    pub fn new(name: &str, prompt: &str) -> NewStep {
        NewStep {
            name: name.to_string(),
            prompt: prompt.to_string(),
            interactive: false,
            work_dir_ref: None,
            report_to_task: false,
            show_history: true,
            show_notes: true,
            show_decisions: true,
            show_comments: true,
            expected_minutes: None,
            script: None,
            clean_room: false,
        }
    }
}

/// A script as it may be saved (`AMB-D-1016`). The program is named by its full path, wherever it is —
/// the folder it would be looked up from is not the step's to know. An argument is one line, because
/// that is how they are written down. The timeout is between 1 and [`MAX_SCRIPT_TIMEOUT_MINUTES`]
/// minutes.
fn checked_script(new: NewScript) -> Result<StepScript> {
    if !std::path::Path::new(&new.program).is_absolute() {
        return Err(Error::invalid(format!(
            "a script's program is named by its full path, and '{}' is not one",
            new.program
        )));
    }
    if new.args.iter().any(|arg| arg.contains(['\n', '\r'])) {
        return Err(Error::invalid("a script's argument is one line — put each on a line of its own"));
    }
    let timeout_minutes = new.timeout_minutes.unwrap_or(DEFAULT_SCRIPT_TIMEOUT_MINUTES);
    if !(1..=MAX_SCRIPT_TIMEOUT_MINUTES).contains(&timeout_minutes) {
        return Err(Error::invalid(format!(
            "a script's timeout is 1 to {MAX_SCRIPT_TIMEOUT_MINUTES} minutes, not {timeout_minutes}"
        )));
    }
    Ok(StepScript { program: new.program, args: new.args, timeout_minutes })
}

/// How long a step is expected to take, as it may be saved: unwritten, or between 1 and
/// [`MAX_EXPECTED_MINUTES`] minutes.
fn checked_expected_minutes(minutes: Option<i64>) -> Result<Option<i64>> {
    match minutes {
        Some(m) if !(1..=MAX_EXPECTED_MINUTES).contains(&m) => Err(Error::invalid(format!(
            "a step's expected time is 1 to {MAX_EXPECTED_MINUTES} minutes, not {m}"
        ))),
        _ => Ok(minutes),
    }
}

/// **A clean room is an agent step's alone** (`AMB-D-1227`): it shuts the agent in with the prompt and
/// what it is handed, and a built-in or a script has no agent to shut in. Read off the step as it is to
/// be saved, so a switch and a script written together are refused whichever came first.
fn checked_clean_room(step: &AutomationStep) -> Result<()> {
    if !step.clean_room {
        return Ok(());
    }
    if step.builtin.is_some() {
        return Err(Error::invalid(format!(
            "step '{}' is a built-in, and only a step an agent carries out can run in a clean room",
            step.name
        )));
    }
    if step.script.is_some() {
        return Err(Error::invalid(format!(
            "step '{}' is a script, and only a step an agent carries out can run in a clean room — \
             take the script off to put it in one",
            step.name
        )));
    }
    Ok(())
}

/// The library action a placement may stand on has to be within reach of the automation's project: its
/// own project's library, or the device's. Another project's is refused — the prompt would be read
/// across a boundary that is there to keep one project's context out of another's.
fn checked_action(tx: &WriteTx<'_>, automation: &Automation, action_id: i64) -> Result<()> {
    let action = live_action(tx, action_id)?;
    match action.project_id {
        None => Ok(()),
        Some(p) if p == automation.project_id => Ok(()),
        Some(_) => Err(Error::invalid(format!(
            "action '{action_id}' is in another project's library — an automation reaches its own \
             project's library and the device's, and no other"
        ))),
    }
}

/// Add a step to a library action. It is born carrying the two ways out every declarer has.
///
/// **An action with no entry takes this step as its entry** (`AMB-T-5517`), so the first step written
/// is the one a placement opens first, and an action with steps never stands there without one.
pub fn step_add(tx: &WriteTx<'_>, action_id: i64, new: NewStep) -> Result<AutomationStep> {
    let action = live_action(tx, action_id)?;
    rewritable(tx, Def::Action(action_id))?;
    let name = checked_name("step", &new.name)?;
    let script = new.script.map(checked_script).transpose()?;
    let expected_minutes = checked_expected_minutes(new.expected_minutes)?;
    let sibs = read::automation_action_step_siblings(tx.conn(), action_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_action_step")?;
    let step = AutomationStep {
        id,
        action_id,
        name,
        prompt: new.prompt,
        builtin: None,
        script,
        interactive: new.interactive,
        work_dir_ref: new.work_dir_ref,
        report_to_task: new.report_to_task,
        show_history: new.show_history,
        show_notes: new.show_notes,
        show_decisions: new.show_decisions,
        show_comments: new.show_comments,
        expected_minutes,
        clean_room: new.clean_room,
        order_key,
        created_at: now,
        updated_at: now,
    };
    checked_clean_room(&step)?;
    emit_create(tx, record::automation_action_step(&step))?;
    born_with_exits(tx, AutomationOwner::Step, id)?;
    if action.entry_step_id.is_none() {
        action_set_entry(tx, action_id, Some(id))?;
    }
    Ok(step)
}

/// **Put a box in on a line**, which is the one road by which a box joins a picture already drawn: the
/// way out that was pressed comes to point at the new box, so the new box is never left with nothing
/// pointing at it. A box nothing points at is a box no run reaches, which is why there is no "add at the
/// end".
///
/// Where the new box has one way out besides the error one, it goes on by that way out to the target the
/// pressed edge named, so nothing that was decided is lost. Where it has more, which of them goes on is
/// not for this to guess: they are all left saying nothing, for a person to decide (`AMB-D-1003`).
///
/// The limit on how often an edge may be taken follows the pressed edge where that one carries a limit.
/// A way out that closes or stops the run carries none, so both edges take the standing limit
/// ([`crate::model::DEFAULT_MAX_TIMES`]) — a box to go on to is what makes a limit mean anything.
fn splice_onto_edge(tx: &WriteTx<'_>, edge: &AutomationEdge, new_box: i64) -> Result<()> {
    let onward = edge_target(tx, edge)?;
    let carried = match edge.ends {
        AutomationEnds::Go => edge.max_times,
        _ => Some(DEFAULT_MAX_TIMES),
    };
    edge_update(tx, edge.id, Some(EdgeTarget::Go(new_box)), Some(carried))?;
    let onward_limit = match onward {
        EdgeTarget::Go(_) => Some(DEFAULT_MAX_TIMES),
        _ => None,
    };
    let declarer = box_declarer(tx, edge.owner_kind, new_box)?;
    let mut leaving = declarer.exits(tx.conn())?.into_iter().filter(|x| x.name != ERROR_EXIT);
    if let (Some(only), None) = (leaving.next(), leaving.next()) {
        edge_add(tx, edge.owner_kind, new_box, Some(&only.name), onward, onward_limit)?;
    }
    Ok(())
}

/// Where an edge goes, said the way [`edge_update`] takes it.
fn edge_target(tx: &WriteTx<'_>, edge: &AutomationEdge) -> Result<EdgeTarget> {
    Ok(match edge.ends {
        AutomationEnds::Go => EdgeTarget::Go(
            edge.to_id.ok_or_else(|| Error::invalid("the way out goes on to nothing"))?,
        ),
        AutomationEnds::Exit => EdgeTarget::Exit(match edge.exit_to_id {
            Some(id) => Some(live_exit(tx, id)?.name),
            None => None,
        }),
        AutomationEnds::Done => EdgeTarget::Done,
        AutomationEnds::Halt => EdgeTarget::Halt,
    })
}

/// **Put a step in on a line** inside one action — [`splice_onto_edge`] with the step written first.
///
/// **It is one transaction.** The step, the ways out and the inputs it is written with, and the
/// edges it writes are one act as far as a reader is concerned: a press that leaves a step behind with
/// the line running past it is a picture nobody asked for.
///
/// `exits` and `inputs` are what the dialog took.
pub fn step_insert(
    tx: &WriteTx<'_>,
    edge_id: i64,
    new: NewStep,
    exits: &[String],
    inputs: &[(String, AutomationPortKind, bool)],
) -> Result<AutomationStep> {
    let edge = live_edge(tx, edge_id)?;
    if edge.owner_kind != AutomationPictureOwner::Action {
        return Err(Error::invalid(
            "that line is drawn on an automation, and what stands on one is a placement — put an \
             action in there instead",
        ));
    }
    let action_id = box_picture(tx, AutomationPictureOwner::Action, edge.from_id)?;
    let step = write_step(tx, action_id, new, exits, inputs)?;
    splice_onto_edge(tx, &edge, step.id)?;
    Ok(step)
}

/// **Put a step on after a way out that says nothing yet**, inside one action —
/// [`placement_insert_at_exit`]'s twin, and [`step_insert`] for a way out with no line on it. One
/// transaction, for the reason given there.
pub fn step_insert_at_exit(
    tx: &WriteTx<'_>,
    from_id: i64,
    exit_name: Option<&str>,
    new: NewStep,
    exits: &[String],
    inputs: &[(String, AutomationPortKind, bool)],
) -> Result<AutomationStep> {
    open_exit(tx, AutomationPictureOwner::Action, from_id, exit_name)?;
    let action_id = live_step(tx, from_id)?.action_id;
    let step = write_step(tx, action_id, new, exits, inputs)?;
    hang_on_exit(tx, AutomationPictureOwner::Action, from_id, exit_name, step.id)?;
    Ok(step)
}

/// A step with the ways out and the inputs the dialog took — what [`step_insert`] and
/// [`step_insert_at_exit`] write before the line that reaches it.
fn write_step(
    tx: &WriteTx<'_>,
    action_id: i64,
    new: NewStep,
    exits: &[String],
    inputs: &[(String, AutomationPortKind, bool)],
) -> Result<AutomationStep> {
    let step = step_add(tx, action_id, new)?;
    for name in exits {
        exit_add(tx, AutomationOwner::Step, step.id, Some(name))?;
    }
    for (name, kind, required) in inputs {
        port_add(
            tx,
            AutomationPortOwner::Step,
            step.id,
            AutomationPortDirection::In,
            name,
            *kind,
            *required,
        )?;
    }
    Ok(step)
}

/// Change a step. Only the `Some` fields are written. `script` turns the step into a script, or with
/// `Some(None)` back into a step an agent carries out; it is written whole. `expected_minutes` with
/// `Some(None)` puts the step back on the default. A step that ends up both in a clean room and a script
/// or a built-in is refused ([`checked_clean_room`]), and so is taking a step handed MCP servers out of
/// its clean room ([`step_mcp_add`]).
#[allow(clippy::too_many_arguments)]
pub fn step_update(
    tx: &WriteTx<'_>,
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
    script: Option<Option<NewScript>>,
    expected_minutes: Option<Option<i64>>,
    clean_room: Option<bool>,
) -> Result<AutomationStep> {
    let before = live_step(tx, id)?;
    rewritable(tx, Def::Step(id))?;
    let mut after = before.clone();
    if let Some(name) = name {
        after.name = checked_name("step", name)?;
    }
    if let Some(prompt) = prompt {
        after.prompt = prompt.to_string();
    }
    if let Some(interactive) = interactive {
        after.interactive = interactive;
    }
    if let Some(work_dir_ref) = work_dir_ref {
        after.work_dir_ref = work_dir_ref.map(str::to_string);
    }
    if let Some(report_to_task) = report_to_task {
        after.report_to_task = report_to_task;
    }
    if let Some(show_history) = show_history {
        after.show_history = show_history;
    }
    if let Some(show_notes) = show_notes {
        after.show_notes = show_notes;
    }
    if let Some(show_decisions) = show_decisions {
        after.show_decisions = show_decisions;
    }
    if let Some(show_comments) = show_comments {
        after.show_comments = show_comments;
    }
    if let Some(script) = script {
        after.script = script.map(checked_script).transpose()?;
    }
    if let Some(expected_minutes) = expected_minutes {
        after.expected_minutes = checked_expected_minutes(expected_minutes)?;
    }
    if let Some(clean_room) = clean_room {
        after.clean_room = clean_room;
    }
    checked_clean_room(&after)?;
    if !before.clean_room && after.clean_room {
        if let Some(port) = task_ports_of_step(tx, id)?.into_iter().next() {
            return Err(task_port_in_a_clean_room(&after, &port.name, port.kind));
        }
    }
    if before.clean_room && !after.clean_room && !read::automation_step_mcps_of(tx.conn(), id)?.is_empty() {
        return Err(Error::invalid(format!(
            "step '{}' is handed MCP servers, and only a step run in a clean room is handed one — take them \
             off to take the step out of its clean room",
            after.name
        )));
    }
    after.updated_at = Timestamp::now();
    emit_update(
        tx,
        record::automation_action_step(&before),
        record::automation_action_step(&after),
    )?;
    Ok(after)
}

/// Reorder a step within its action. It moves the step in the lists alone — the picture is walked from
/// the entry along the edges, and no order here reaches it.
pub fn step_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationStep> {
    let before = live_step(tx, id)?;
    rewritable(tx, Def::Action(before.action_id))?;
    let sibs = read::automation_action_step_siblings(tx.conn(), before.action_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(
        tx,
        record::automation_action_step(&before),
        record::automation_action_step(&after),
    )?;
    Ok(after)
}

/// Delete a step, with its declarations and every edge and wire naming it at either end.
///
/// **Deleting the entry hands it to the first of the steps left** (`AMB-T-5517`), in the order the
/// lists show them. An action under construction has to be able to lose any step, and refusing here
/// would strand whichever one was named the entry first. Only the last step going leaves the action
/// with no entry, and an action with nothing to open is refused at the launch check.
pub fn step_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let step = live_step(tx, id)?;
    rewritable(tx, Def::Action(step.action_id))?;
    let action = live_action(tx, step.action_id)?;
    // `entry_step_id` is `RESTRICT`, and that check bites at the statement rather than at the commit —
    // so the reference is moved off the row before the row goes, not after.
    if action.entry_step_id == Some(id) {
        let left = read::automation_action_step_siblings(tx.conn(), action.id, Some(id))?;
        action_set_entry(tx, action.id, left.first().map(|(first, _)| *first))?;
    }
    delete_step_row(tx, id)
}

/// One step and everything hanging off it, with no word about the entry — what [`action_delete`] walks,
/// where the entry has already been dropped and the action itself is going anyway.
fn delete_step_row(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    delete_lines_naming_box(tx, AutomationPictureOwner::Action, id)?;
    delete_declarations(tx, AutomationOwner::Step, AutomationPortOwner::Step, id)?;
    for file in read::automation_step_files_of(tx.conn(), id)? {
        tx.delete_record("automation_step_file", file.id)?;
    }
    for server in read::automation_step_mcps_of(tx.conn(), id)? {
        tx.delete_record("automation_step_mcp", server.id)?;
    }
    // Who each placement chose for it stays: the version a placement points at keeps the step's id.
    tx.delete_record("automation_action_step", id)?;
    Ok(())
}

// ───────────────────────────── files a step reads ─────────────────────────────

/// **Hand a step a file to read**: its name, which the step's prompt reads it by, and where it is,
/// relative to the step's working folder ([`checked_relative_path`]). It goes to the bottom of the
/// step's list. A name the step already reads a file by is refused.
pub fn step_file_add(tx: &WriteTx<'_>, step_id: i64, name: &str, path: &str) -> Result<AutomationStepFile> {
    live_step(tx, step_id)?;
    rewritable(tx, Def::Step(step_id))?;
    let name = checked_name("file", name)?;
    file_name_free(tx, step_id, &name, None)?;
    let path = checked_relative_path("the file to read", path)?;
    let sibs = read::automation_step_file_siblings(tx.conn(), step_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let file = AutomationStepFile {
        id: read::next_id(tx.conn(), "automation_step_file")?,
        step_id,
        name,
        path,
        room_path: None,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_step_file(&file))?;
    Ok(file)
}

/// Change a file a step reads: its name, where it is, or where it is put inside the clean room
/// ([`room_path_written`]). Only the `Some` fields are written, and `room_path` with `Some(None)` takes
/// it off.
pub fn step_file_update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    path: Option<&str>,
    room_path: Option<Option<&str>>,
) -> Result<AutomationStepFile> {
    let before = live_step_file(tx, id)?;
    rewritable(tx, Def::Step(before.step_id))?;
    let mut after = before.clone();
    if let Some(name) = name {
        let name = checked_name("file", name)?;
        file_name_free(tx, before.step_id, &name, Some(id))?;
        after.name = name;
    }
    if let Some(path) = path {
        after.path = checked_relative_path("the file to read", path)?;
    }
    if let Some(room_path) = room_path {
        let step = live_step(tx, before.step_id)?;
        after.room_path = room_path_written(tx, &step, RoomHolder::File(id), None, room_path)?;
    }
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_step_file(&before), record::automation_step_file(&after))?;
    Ok(after)
}

/// Stop handing a step a file to read. Refused while a file output of the step rewrites it
/// ([`not_rewritten`]).
pub fn step_file_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let file = live_step_file(tx, id)?;
    rewritable(tx, Def::Step(file.step_id))?;
    not_rewritten(tx.conn(), file.step_id, AutomationRewrite::File(id), &format!("the file '{}'", file.name))?;
    tx.delete_record("automation_step_file", id)?;
    Ok(())
}

/// **One name to one file within a step**: the step's prompt reads a file by its name, and two under one
/// name would leave it reading either. `except` is the row being renamed.
fn file_name_free(tx: &WriteTx<'_>, step_id: i64, name: &str, except: Option<i64>) -> Result<()> {
    let taken = read::automation_step_files_of(tx.conn(), step_id)?
        .iter()
        .any(|f| f.name == name && Some(f.id) != except);
    if taken {
        return Err(Error::invalid(format!("the step already reads a file called '{name}'")));
    }
    Ok(())
}

// ───────────────────────────── MCP servers a clean-room step is handed ─────────────────────────────

/// **Hand a clean-room step an MCP server** — an inspection tool the agent may call, started over stdio
/// as `command` with `args` (`AMB-D-1225`). It goes to the bottom of the step's list. `tools` are the
/// server's tools the agent is let use; none lets it use them all.
///
/// Refused on a step not run in a clean room: an agent outside one already reads whatever MCP servers
/// its own settings name. Refused too are a name the step already hands a server under, a name the agent
/// could not call a tool by ([`checked_server_name`]), and Amenbo's own server ([`checked_server`]).
pub fn step_mcp_add(
    tx: &WriteTx<'_>,
    step_id: i64,
    name: &str,
    command: &str,
    args: &[String],
    tools: &[String],
) -> Result<AutomationStepMcp> {
    let step = live_step(tx, step_id)?;
    rewritable(tx, Def::Step(step_id))?;
    if !step.clean_room {
        return Err(Error::invalid(format!(
            "step '{}' is not run in a clean room, and only a step run in one is handed MCP servers",
            step.name
        )));
    }
    let name = checked_server_name(name)?;
    server_name_free(tx, step_id, &name, None)?;
    let sibs = read::automation_step_mcp_siblings(tx.conn(), step_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let server = AutomationStepMcp {
        id: read::next_id(tx.conn(), "automation_step_mcp")?,
        step_id,
        name,
        command: command.trim().to_string(),
        args: args.to_vec(),
        tools: checked_tools(tools)?,
        order_key,
        created_at: now,
        updated_at: now,
    };
    checked_server(&server)?;
    emit_create(tx, record::automation_step_mcp(&server))?;
    Ok(server)
}

/// Change an MCP server a step is handed: its name, the program it is started as, that program's
/// arguments, or the tools the agent is let use. Only the `Some` fields are written, and `args` and
/// `tools` are written whole. What [`step_mcp_add`] refuses is refused here too.
pub fn step_mcp_update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    command: Option<&str>,
    args: Option<&[String]>,
    tools: Option<&[String]>,
) -> Result<AutomationStepMcp> {
    let before = live_step_mcp(tx, id)?;
    rewritable(tx, Def::Step(before.step_id))?;
    let mut after = before.clone();
    if let Some(name) = name {
        let name = checked_server_name(name)?;
        server_name_free(tx, before.step_id, &name, Some(id))?;
        after.name = name;
    }
    if let Some(command) = command {
        after.command = command.trim().to_string();
    }
    if let Some(args) = args {
        after.args = args.to_vec();
    }
    if let Some(tools) = tools {
        after.tools = checked_tools(tools)?;
    }
    checked_server(&after)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_step_mcp(&before), record::automation_step_mcp(&after))?;
    Ok(after)
}

/// Stop handing a step an MCP server.
pub fn step_mcp_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let server = live_step_mcp(tx, id)?;
    rewritable(tx, Def::Step(server.step_id))?;
    tx.delete_record("automation_step_mcp", id)?;
    Ok(())
}

/// **A name the agent calls a server's tools by** — `mcp__<name>__<tool>`. Letters, digits, `-` and `_`
/// alone, so the name reads back out of a tool's name as it went in. `amenbo` is refused: Amenbo's own
/// server is never handed to a clean room, which would let the agent run any of its commands.
fn checked_server_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::invalid("an MCP server's name cannot be empty"));
    }
    if !is_tool_word(name) {
        return Err(Error::invalid(format!(
            "'{name}' cannot name an MCP server — use letters, digits, '-' and '_' alone"
        )));
    }
    if name.eq_ignore_ascii_case("amenbo") {
        return Err(Error::invalid("Amenbo's own MCP server is not handed to a clean room"));
    }
    Ok(name.to_string())
}

/// **The tools of a server the agent is let use**, by the server's own names: each one a name the agent
/// can call, and none twice.
fn checked_tools(tools: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for tool in tools {
        let tool = tool.trim();
        if !is_tool_word(tool) {
            return Err(Error::invalid(format!(
                "'{tool}' cannot name an MCP tool — use letters, digits, '-' and '_' alone"
            )));
        }
        if out.iter().any(|t| t == tool) {
            return Err(Error::invalid(format!("the tool '{tool}' is named twice")));
        }
        out.push(tool.to_string());
    }
    Ok(out)
}

/// Letters, digits, `-` and `_`, and at least one of them.
fn is_tool_word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// **The program a server is started as**: one is written, and it is not `amenbo mcp` — Amenbo's own
/// server, under whatever name this machine's build of it goes by, is never handed to a clean room.
fn checked_server(server: &AutomationStepMcp) -> Result<()> {
    if server.command.is_empty() {
        return Err(Error::invalid(format!("MCP server '{}' needs the program it is started as", server.name)));
    }
    let program = std::path::Path::new(&server.command)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if program.starts_with("amenbo") && server.args.iter().any(|arg| arg.trim() == "mcp") {
        return Err(Error::invalid("Amenbo's own MCP server is not handed to a clean room"));
    }
    Ok(())
}

/// **One name to one server within a step**: the agent calls a tool by the server's name, and two under
/// one name would leave it calling either. `except` is the row being renamed.
fn server_name_free(tx: &WriteTx<'_>, step_id: i64, name: &str, except: Option<i64>) -> Result<()> {
    let taken = read::automation_step_mcps_of(tx.conn(), step_id)?
        .iter()
        .any(|m| m.name == name && Some(m.id) != except);
    if taken {
        return Err(Error::invalid(format!("the step is already handed an MCP server called '{name}'")));
    }
    Ok(())
}

// ───────────────────────────── ways out, ports, settings ─────────────────────────────

/// The owner a way out or a port may be declared on. Both kinds declare their own, so this is the
/// existence check and nothing more.
fn checked_declarer(tx: &WriteTx<'_>, owner_kind: AutomationOwner, owner_id: i64) -> Result<()> {
    match owner_kind {
        AutomationOwner::Action => {
            live_action(tx, owner_id)?;
        }
        AutomationOwner::Step => {
            live_step(tx, owner_id)?;
        }
    }
    Ok(())
}

/// Add a way out to a step or a library action. [`ERROR_EXIT`] is refused as a name, and so is one
/// already taken on the same owner: an edge names a way out by name, and two rows under one name would
/// leave it naming either. `None` is [`DONE_EXIT`] — the way to put it back on an owner it was deleted
/// from.
pub fn exit_add(
    tx: &WriteTx<'_>,
    owner_kind: AutomationOwner,
    owner_id: i64,
    name: Option<&str>,
) -> Result<AutomationExit> {
    checked_declarer(tx, owner_kind, owner_id)?;
    rewritable_for(tx, def_of_declarer(tx, owner_kind, owner_id)?, Rewrite::Exits)?;
    let name = checked_exit_name(name.unwrap_or(DONE_EXIT))?;
    let splits = splits_by_value(tx, owner_kind, owner_id)?;
    if splits {
        refuse_unmatched(&name)?;
    }
    if read::automation_exit_by_name(tx.conn(), owner_kind, owner_id, Some(&name))?.is_some() {
        return Err(exit_taken(&name));
    }
    let added = add_exit_row(tx, owner_kind, owner_id, name)?;
    if splits {
        values_follow(tx, owner_id, None)?;
        return live_exit(tx, added.id);
    }
    Ok(added)
}

/// **Whether this owner is an action of the built-in that splits by its input** — the one whose ways
/// out a person writes (`AMB-D-1234`). A way out written on it is followed by the step inside it
/// ([`values_follow`]), and [`UNMATCHED`] is Amenbo's own there.
fn splits_by_value(tx: &WriteTx<'_>, owner_kind: AutomationOwner, owner_id: i64) -> Result<bool> {
    Ok(owner_kind == AutomationOwner::Action
        && live_action(tx, owner_id)?.builtin.as_deref() == Some(SPLIT_BY_VALUE.key))
}

/// **Bring the step inside an action of the built-in that splits by its input to the action's ways
/// out**, after one was added, renamed, moved or deleted — the step's are what a run leaves by, and the
/// action's are what a person wrote. [`UNMATCHED`] is kept last. `renamed` is a way out's name before
/// and after, where it was renamed, so the step's is renamed rather than written again.
fn values_follow(tx: &WriteTx<'_>, action_id: i64, renamed: Option<(&str, &str)>) -> Result<()> {
    let exits = read::automation_exits_of(tx.conn(), AutomationOwner::Action, action_id)?;
    if let Some(unmatched) = exits.iter().find(|e| e.name == UNMATCHED) {
        if exits.last().map(|e| e.id) != Some(unmatched.id) {
            let sibs = read::automation_exit_siblings(tx.conn(), AutomationOwner::Action, action_id, Some(unmatched.id))?;
            let after = AutomationExit {
                order_key: place(&sibs, &Position::Bottom)?,
                updated_at: Timestamp::now(),
                ..unmatched.clone()
            };
            emit_update(tx, record::automation_exit(unmatched), record::automation_exit(&after))?;
        }
    }
    let wanted: Vec<String> = read::automation_exits_of(tx.conn(), AutomationOwner::Action, action_id)?
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n != ERROR_EXIT)
        .collect();
    builtin_exits_follow(tx, action_id, &wanted, renamed)
}

/// [`UNMATCHED`] stays as Amenbo put it on an action of the built-in that splits by its input.
fn unmatched_fixed(what: &str) -> Error {
    Error::invalid(format!(
        "'{UNMATCHED}' is where a value no way out is named as leaves by — Amenbo puts it on every action \
         that splits by its input, so it cannot be {what}"
    ))
}

/// A second way out under a name one on the same box already has — an edge names a way out by the box
/// and the name together, so two would leave it naming either.
fn exit_taken(name: &str) -> Error {
    Error::Invalid(
        Msg::new(format!("a way out called '{name}' is already declared here"))
            .coded(ErrorCode::InvalidAutomationExitTaken)
            .with("name", name),
    )
}

/// Rename a way out.
///
/// **Whatever hangs on it stays.** Edges and wires key a way out by its row, not its name
/// (`AMB-D-961`), so a rename changes what the picture says and nothing about how it is joined.
///
/// [`ERROR_EXIT`]'s row is refused at both ends: it may not be renamed, and no other may take its name.
/// **A way out keeps a name**: `None` is refused, since a way out with none is drawn blank on its line.
pub fn exit_rename(tx: &WriteTx<'_>, id: i64, name: Option<&str>) -> Result<AutomationExit> {
    let before = live_exit(tx, id)?;
    rewritable_for(tx, def_of_declarer(tx, before.owner_kind, before.owner_id)?, Rewrite::Exits)?;
    if before.name == ERROR_EXIT {
        return Err(Error::invalid(
            "the error way out's name is fixed — every step and every action is read as carrying it",
        ));
    }
    let splits = splits_by_value(tx, before.owner_kind, before.owner_id)?;
    if splits && before.name == UNMATCHED {
        return Err(unmatched_fixed("renamed"));
    }
    let Some(name) = name else {
        return Err(Error::invalid("a way out keeps a name — give it the new one"));
    };
    let name = checked_exit_name(name)?;
    if splits {
        refuse_unmatched(&name)?;
    }
    if let Some(holder) =
        read::automation_exit_by_name(tx.conn(), before.owner_kind, before.owner_id, Some(&name))?
    {
        if holder.id != id {
            return Err(exit_taken(&name));
        }
    }
    let mut after = before.clone();
    after.name = name;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_exit(&before), record::automation_exit(&after))?;
    if splits {
        values_follow(tx, before.owner_id, Some((before.name.as_str(), after.name.as_str())))?;
    }
    Ok(after)
}

/// Reorder a way out within its owner's list.
pub fn exit_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationExit> {
    let before = live_exit(tx, id)?;
    rewritable_for(tx, def_of_declarer(tx, before.owner_kind, before.owner_id)?, Rewrite::Exits)?;
    let splits = splits_by_value(tx, before.owner_kind, before.owner_id)?;
    if splits && before.name == UNMATCHED {
        return Err(unmatched_fixed("moved"));
    }
    let sibs =
        read::automation_exit_siblings(tx.conn(), before.owner_kind, before.owner_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_exit(&before), record::automation_exit(&after))?;
    if splits {
        values_follow(tx, before.owner_id, None)?;
    }
    Ok(after)
}

/// Delete a way out, with the outputs declared on it and the lines keyed to it ([`delete_exit_row`]).
/// [`ERROR_EXIT`]'s row is refused — every step carries it, and an edge may hang on it whether or not
/// anyone wrote one.
pub fn exit_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let exit = live_exit(tx, id)?;
    rewritable_for(tx, def_of_declarer(tx, exit.owner_kind, exit.owner_id)?, Rewrite::Exits)?;
    if exit.name == ERROR_EXIT {
        return Err(Error::invalid(
            "the error way out cannot be deleted — every step and every action carries one",
        ));
    }
    let splits = splits_by_value(tx, exit.owner_kind, exit.owner_id)?;
    if splits && exit.name == UNMATCHED {
        return Err(unmatched_fixed("deleted"));
    }
    delete_exit_row(tx, INSIDE, id)?;
    if splits {
        values_follow(tx, exit.owner_id, None)?;
    }
    Ok(())
}

/// Declare a port: what a step or an action takes in (`In`, on that step or action) or what a way out
/// hands on (`Out`, on that way out).
///
/// The two directions hang on different owners, and neither is sayable on the other's: an input belongs
/// to the box that reads it, while an output belongs to the way out that produced it, which is what
/// lets a review step hand on a file only when it left through "something to fix".
///
/// **The task a run works is not handed on from here** (`AMB-D-964`): an output carrying it is refused
/// ([`not_the_task_taken`]). Only a built-in takes that task, and nothing a step can do declares it.
/// A step in a clean room declares no port carrying a task at all ([`not_a_task_port_in_a_clean_room`]).
pub fn port_add(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPortOwner,
    owner_id: i64,
    direction: AutomationPortDirection,
    name: &str,
    kind: AutomationPortKind,
    required: bool,
) -> Result<AutomationPort> {
    not_the_task_taken(direction, kind)?;
    not_a_task_port_in_a_clean_room(tx, owner_kind, owner_id, name, kind)?;
    declare_port(tx, owner_kind, owner_id, direction, name, kind, required)
}

/// A port that carries a task: one the run takes (`task_take`) or one it makes (`task_make`).
fn is_task_port(kind: AutomationPortKind) -> bool {
    matches!(kind, AutomationPortKind::TaskTake | AutomationPortKind::TaskMake)
}

/// The step a port is declared by — the step itself for an input, the step whose way out it hangs off
/// for an output. An action's input, or an output on an action's way out, has none.
fn step_of_port_owner(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPortOwner,
    owner_id: i64,
) -> Result<Option<AutomationStep>> {
    match owner_kind {
        AutomationPortOwner::Step => Ok(Some(live_step(tx, owner_id)?)),
        AutomationPortOwner::Action => Ok(None),
        AutomationPortOwner::Exit => {
            let exit = live_exit(tx, owner_id)?;
            match exit.owner_kind {
                AutomationOwner::Step => Ok(Some(live_step(tx, exit.owner_id)?)),
                AutomationOwner::Action => Ok(None),
            }
        }
    }
}

/// **A step in a clean room has no port that carries a task**: its agent cannot use amenbo, so it can
/// neither read the task a port hands it nor hand one on. Asked where a port is declared or changed;
/// [`step_update`] asks the other way round, when the switch is turned on.
fn not_a_task_port_in_a_clean_room(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPortOwner,
    owner_id: i64,
    name: &str,
    kind: AutomationPortKind,
) -> Result<()> {
    if !is_task_port(kind) {
        return Ok(());
    }
    match step_of_port_owner(tx, owner_kind, owner_id)? {
        Some(step) if step.clean_room => Err(task_port_in_a_clean_room(&step, name.trim(), kind)),
        _ => Ok(()),
    }
}

/// The ports carrying a task that a step declares: its inputs, and the outputs on its ways out.
fn task_ports_of_step(tx: &WriteTx<'_>, step_id: i64) -> Result<Vec<AutomationPort>> {
    let (into, out) = (AutomationPortDirection::In, AutomationPortDirection::Out);
    let mut ports = read::automation_ports_of(tx.conn(), AutomationPortOwner::Step, step_id, into)?;
    for exit in read::automation_exits_of(tx.conn(), AutomationOwner::Step, step_id)? {
        ports.extend(read::automation_ports_of(tx.conn(), AutomationPortOwner::Exit, exit.id, out)?);
    }
    ports.retain(|p| is_task_port(p.kind));
    Ok(ports)
}

/// The refusal of a port carrying a task on a step in a clean room, naming the port and what it carries.
fn task_port_in_a_clean_room(step: &AutomationStep, name: &str, kind: AutomationPortKind) -> Error {
    Error::invalid(format!(
        "step '{}' is run in a clean room, and its agent cannot use amenbo — it can neither read nor hand \
         on a task, so port '{name}' ({}) cannot be declared on it. Take the port off, or take the step \
         out of its clean room",
        step.name,
        kind.as_str()
    ))
}

/// **An output does not carry the task the run works** (`AMB-D-964`). The run takes it at a built-in —
/// `take_task` or `make_task` — and a step has no command to hand it on, so a step whose way out
/// required one could never leave by it. An input of that kind stays: it is how a step reads the task
/// the built-in took.
fn not_the_task_taken(direction: AutomationPortDirection, kind: AutomationPortKind) -> Result<()> {
    if direction == AutomationPortDirection::Out && kind == AutomationPortKind::TaskTake {
        return Err(Error::invalid(
            "a way out cannot hand on the task the run works (task_take) — only a built-in takes it. \
             Put the built-in 'take_task' or 'make_task' before this action, and read the task it \
             hands on with an input",
        ));
    }
    Ok(())
}

/// [`port_add`] without asking what the output carries — how a built-in's rows are written, since the
/// ones that take a task declare exactly the output a person's action is refused.
pub(crate) fn declare_port(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPortOwner,
    owner_id: i64,
    direction: AutomationPortDirection,
    name: &str,
    kind: AutomationPortKind,
    required: bool,
) -> Result<AutomationPort> {
    let name = checked_name("port", name)?;
    match (direction, owner_kind.declarer()) {
        (AutomationPortDirection::In, Some(declarer)) => checked_declarer(tx, declarer, owner_id)?,
        (AutomationPortDirection::In, None) => {
            return Err(Error::invalid(
                "an input belongs to the step or the action that reads it, not to a way out",
            ))
        }
        (AutomationPortDirection::Out, None) => {
            live_exit(tx, owner_id)?;
        }
        (AutomationPortDirection::Out, Some(_)) => {
            return Err(Error::invalid(
                "an output belongs to the way out that produced it, not to the step itself",
            ))
        }
    }
    rewritable(tx, def_of_port_owner(tx, owner_kind, owner_id)?)?;
    if let Some(holder) = read::automation_port_by_name(tx.conn(), owner_kind, owner_id, direction, &name)? {
        let (said, code) = match direction {
            AutomationPortDirection::In => ("input", ErrorCode::InvalidAutomationInputTaken),
            AutomationPortDirection::Out => ("output", ErrorCode::InvalidAutomationOutputTaken),
        };
        if holder.fills.is_some() {
            return Err(Error::Invalid(
                Msg::new(format!(
                    "'{name}' is the name of an output Amenbo fills on the error way out when the step falls \
                     over — give yours another name"
                ))
                .coded(code)
                .with("name", &name),
            ));
        }
        return Err(Error::Invalid(
            Msg::new(format!("an {said} called '{name}' is already declared here"))
                .coded(code)
                .with("name", &name),
        ));
    }
    let sibs = read::automation_port_siblings(tx.conn(), owner_kind, owner_id, direction, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_port")?;
    let port = AutomationPort {
        id,
        owner_kind,
        owner_id,
        direction,
        name,
        kind,
        required,
        order_key,
        place_at: None,
        ext: None,
        fills: None,
        room_path: None,
        rewrites: None,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_port(&port))?;
    Ok(port)
}

/// Change a port's name, what it carries, whether it is required, or, on a file output, where its file
/// is put back and the extension it is named with. On a clean-room step's input or file output, where its
/// file is put inside the room ([`room_path_written`]). Only the `Some` fields are written, and
/// `place_at`, `ext` or `room_path` with `Some(None)` takes it off. A port that ends up with `place_at`
/// or `ext` while it is not a file output is refused ([`checked_file_out`]), and one that ends up with a
/// `room_path` while it is neither an input carrying a value or a file nor a file output is refused too
/// ([`checked_room_port`]). On a clean-room step's file output, the file of the room it rewrites in place
/// ([`rewrite_written`]), with `Some(None)` taking it off; an output that rewrites one says no
/// `room_path` of its own ([`checked_rewriting_port`]). An input another output rewrites keeps carrying a
/// file ([`not_rewritten`]).
///
/// Renaming leaves every wire on the port standing: a wire keys the port it joins, not its name
/// (`AMB-D-961`).
#[allow(clippy::too_many_arguments)]
pub fn port_update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    kind: Option<AutomationPortKind>,
    required: Option<bool>,
    place_at: Option<Option<&str>>,
    ext: Option<Option<&str>>,
    room_path: Option<Option<&str>>,
    rewrites: Option<Option<AutomationRewrite>>,
) -> Result<AutomationPort> {
    let before = live_port(tx, id)?;
    rewritable(tx, def_of_port_owner(tx, before.owner_kind, before.owner_id)?)?;
    not_filled_by_amenbo(&before)?;
    let mut after = before.clone();
    if let Some(name) = name {
        let name = checked_name("port", name)?;
        if let Some(holder) = read::automation_port_by_name(
            tx.conn(),
            before.owner_kind,
            before.owner_id,
            before.direction,
            &name,
        )? {
            if holder.id != id && holder.fills.is_some() {
                return Err(Error::invalid(format!(
                    "'{name}' is the name of an output Amenbo fills on the error way out when the step falls \
                     over — give yours another name"
                )));
            }
            if holder.id != id {
                return Err(Error::invalid(format!("a port called '{name}' is already declared here")));
            }
        }
        after.name = name;
    }
    if let Some(kind) = kind {
        not_the_task_taken(before.direction, kind)?;
        not_a_task_port_in_a_clean_room(tx, before.owner_kind, before.owner_id, &after.name, kind)?;
        if kind != AutomationPortKind::File && before.owner_kind == AutomationPortOwner::Step {
            let said = format!("the input '{}'", before.name);
            not_rewritten(tx.conn(), before.owner_id, AutomationRewrite::Input(id), &said)?;
        }
        after.kind = kind;
    }
    if let Some(required) = required {
        after.required = required;
    }
    if let Some(place_at) = place_at {
        after.place_at = place_at.map(|p| checked_relative_path("the place a file is put back", p)).transpose()?;
    }
    if let Some(ext) = ext {
        after.ext = ext.map(checked_ext).transpose()?;
    }
    checked_file_out(&after)?;
    let step = room_step_of_port(tx, &after)?;
    if let Some(room_path) = room_path {
        after.room_path = match &step {
            Some(step) if room_port(&after) => {
                let exit = (after.owner_kind == AutomationPortOwner::Exit).then_some(after.owner_id);
                room_path_written(tx, step, RoomHolder::Port(id), exit, room_path)?
            }
            _ if room_path.is_none() => None,
            _ => return Err(not_a_room_port(&after)),
        };
    }
    checked_room_port(&after, step.is_some())?;
    if let Some(rewrites) = rewrites {
        after.rewrites = rewrites.map(|source| rewrite_written(tx, &after, step.as_ref(), source)).transpose()?;
    }
    checked_rewriting_port(&after, step.is_some())?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_port(&before), record::automation_port(&after))?;
    Ok(after)
}

/// **Only a file output says where its file goes**: where it is put back and the extension it is named
/// with are about the file a way out hands on, and an input or an output carrying anything else has no
/// such file. Read off the port as it is to be saved, so a kind and a place written together are refused
/// whichever came first.
fn checked_file_out(port: &AutomationPort) -> Result<()> {
    let file_out = port.direction == AutomationPortDirection::Out && port.kind == AutomationPortKind::File;
    if file_out || (port.place_at.is_none() && port.ext.is_none()) {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "port '{}' is not a file output, and only a file output says where its file is put back and what \
         it is named with — take those off to change what it carries",
        port.name
    )))
}

/// **A path a step reads or puts a file back at**: one file, relative to the step's working folder, and
/// inside it. An absolute path, a `..` that climbs out and a path ending in a folder are refused.
fn checked_relative_path(what: &str, path: &str) -> Result<String> {
    checked_path_inside(what, "the working folder", path)
}

/// [`checked_relative_path`], for a path inside `folder`, which the refusal names.
fn checked_path_inside(what: &str, folder: &str, path: &str) -> Result<String> {
    use std::path::Component;
    let path = path.trim();
    if path.is_empty() {
        return Err(Error::invalid(format!("{what} cannot be empty")));
    }
    let refused = |why: &str| Err(Error::invalid(format!("{what} '{path}' {why}")));
    if path.ends_with('/') || path.ends_with('\\') {
        return refused("names a folder — name one file");
    }
    let mut names_a_file = false;
    for part in std::path::Path::new(path).components() {
        match part {
            Component::Normal(_) => names_a_file = true,
            Component::CurDir => {}
            Component::ParentDir => return refused(&format!("climbs out of {folder} with '..'")),
            Component::RootDir | Component::Prefix(_) => {
                return refused(&format!("is not relative to {folder}"));
            }
        }
    }
    if !names_a_file {
        return refused("names no file");
    }
    Ok(path.to_string())
}

// ───────────────────────────── where a clean-room step's files go in the room ─────────────────────────────

/// **Which row a path inside the clean room belongs to** — a port or a file the step is handed. The two
/// are told apart because their ids are counted apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoomHolder {
    Port(i64),
    File(i64),
}

/// One file a clean-room step has in its room: the row it belongs to, the way out it is an output of
/// (`None` for an input or a file the step is handed), how a refusal names that row, and the path it
/// says, or `None` where it says none yet.
struct RoomPath {
    holder: RoomHolder,
    exit: Option<i64>,
    said: String,
    path: Option<String>,
}

/// **Whether a port has a file in a clean room** (`AMB-D-1240`): an input carrying a value or a file,
/// which the room puts down for the agent to read, or a file output a person declared, which the agent
/// writes there. A value output is written to a file Amenbo names, and an output Amenbo fills is never
/// written by the agent, so neither has one. A task port has none either: a clean-room step declares
/// none ([`not_a_task_port_in_a_clean_room`]).
fn room_port(port: &AutomationPort) -> bool {
    match port.direction {
        AutomationPortDirection::In => {
            matches!(port.kind, AutomationPortKind::Value | AutomationPortKind::File)
        }
        AutomationPortDirection::Out => port.kind == AutomationPortKind::File && port.fills.is_none(),
    }
}

/// **The step a port would have a file in the room of**: [`step_of_port_owner`], but `None` for an
/// output on the error way out. A step that fell over writes nothing in the room, so the room names no
/// file for any output of that way out.
fn room_step_of_port(tx: &WriteTx<'_>, port: &AutomationPort) -> Result<Option<AutomationStep>> {
    if port.owner_kind == AutomationPortOwner::Exit && live_exit(tx, port.owner_id)?.name == ERROR_EXIT {
        return Ok(None);
    }
    step_of_port_owner(tx, port.owner_kind, port.owner_id)
}

/// The refusal of a path inside the clean room on a port that has no file there ([`room_port`],
/// [`room_step_of_port`]).
fn not_a_room_port(port: &AutomationPort) -> Error {
    Error::invalid(format!(
        "port '{}' is neither an input of a step carrying a value or a file nor a file output of a step's \
         way out other than the error one, and only those say where their file is put inside the clean \
         room — take the path off to change what it carries",
        port.name
    ))
}

/// **A port that says where its file goes in the clean room still has a file there**, read off the port
/// as it is to be saved, so a kind changed under a path is refused as [`checked_file_out`] refuses one.
/// `on_a_step` says whether the port is a step's input or an output on a step's way out other than the
/// error one ([`room_step_of_port`]).
fn checked_room_port(port: &AutomationPort, on_a_step: bool) -> Result<()> {
    if port.room_path.is_none() || (on_a_step && room_port(port)) {
        return Ok(());
    }
    Err(not_a_room_port(port))
}

/// **Where a file of a clean-room step goes inside the room**, as `holder` is to be written with it
/// (`AMB-D-1240`): `None` takes it off. `exit` is the way out `holder` is an output of, `None` for an
/// input or a file the step is handed. A path is one file, relative to the room's temporary folder
/// ([`checked_path_inside`]), and is refused where it clashes with another path of the same step
/// ([`room_paths_clash`]). Refused on a step not run in a clean room: no room is made for it.
///
/// **A step taken out of its clean room keeps the paths it had.** Nothing reads them outside a room, and
/// they are there again when it is put back in.
fn room_path_written(
    tx: &WriteTx<'_>,
    step: &AutomationStep,
    holder: RoomHolder,
    exit: Option<i64>,
    room_path: Option<&str>,
) -> Result<Option<String>> {
    let Some(path) = room_path else { return Ok(None) };
    if !step.clean_room {
        return Err(Error::invalid(format!(
            "step '{}' is not run in a clean room, and only a step run in one says where its files go \
             inside the room — put it in a clean room first",
            step.name
        )));
    }
    let path = checked_path_inside("the path inside the clean room", "the clean room's folder", path)?;
    let paths = room_paths_of_step(tx.conn(), step.id)?;
    let one = paths.iter().find(|p| p.holder == holder).map_or("this file", |p| p.said.as_str());
    for other in paths.iter().filter(|p| p.holder != holder) {
        let Some(theirs) = other.path.as_deref() else { continue };
        if room_paths_clash(exit, &path, other.exit, theirs) {
            return Err(room_paths_collide(&step.name, one, &path, &other.said, theirs));
        }
    }
    Ok(Some(path))
}

/// The refusal of two paths of one clean-room step that overlap inside the room: `one` going to `path`,
/// and `other` to `theirs`.
fn room_paths_collide(step: &str, one: &str, path: &str, other: &str, theirs: &str) -> Error {
    Error::invalid(format!(
        "in step '{step}', {one} goes to '{path}' inside the clean room, which overlaps '{theirs}', where \
         {other} goes — give each file a path of its own (two paths that differ only in upper and lower \
         case are the same path, and a file cannot sit where another path makes a folder; only outputs \
         of different ways out may share one path)"
    ))
}

/// **Every file a clean-room step has in its room**, with the path each says, in the order its inputs,
/// the outputs of its ways out but the error one, and the files it is handed are listed: what a clash
/// is asked of ([`room_paths_clash`]), and what a save asks to say a path. Each output carries the id of
/// its way out. An output that rewrites a file of the room ([`AutomationPort::rewrites`]) is left out: it
/// says no path of its own, and the file it rewrites is counted once, where that file is listed.
fn room_paths_of_step(conn: &Connection, step_id: i64) -> Result<Vec<RoomPath>> {
    let (into, out) = (AutomationPortDirection::In, AutomationPortDirection::Out);
    let mut paths = Vec::new();
    for port in read::automation_ports_of(conn, AutomationPortOwner::Step, step_id, into)? {
        if room_port(&port) {
            let said = format!("the input '{}'", port.name);
            paths.push(RoomPath { holder: RoomHolder::Port(port.id), exit: None, said, path: port.room_path });
        }
    }
    let ways_out = read::automation_exits_of(conn, AutomationOwner::Step, step_id)?;
    for exit in ways_out.into_iter().filter(|x| x.name != ERROR_EXIT) {
        for port in read::automation_ports_of(conn, AutomationPortOwner::Exit, exit.id, out)? {
            if room_port(&port) && port.rewrites.is_none() {
                let said = format!("the output '{}' of the way out '{}'", port.name, exit.name);
                let (holder, exit) = (RoomHolder::Port(port.id), Some(exit.id));
                paths.push(RoomPath { holder, exit, said, path: port.room_path });
            }
        }
    }
    for file in read::automation_step_files_of(conn, step_id)? {
        let said = format!("the file '{}'", file.name);
        paths.push(RoomPath { holder: RoomHolder::File(file.id), exit: None, said, path: file.room_path });
    }
    Ok(paths)
}

/// **Whether two paths inside the clean room overlap**: the same file, or one sitting where the other
/// makes a folder (`src` and `src/score.abc`). Upper and lower case are not told apart, since the folder
/// may be on a disk that does not tell them apart, and `.` is read past.
pub(crate) fn room_paths_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (room_path_parts(a), room_path_parts(b));
    let shorter = a.len().min(b.len());
    a[..shorter] == b[..shorter]
}

/// The names a path inside the clean room is made of, in lower case, with `.` read past.
fn room_path_parts(path: &str) -> Vec<String> {
    std::path::Path::new(path)
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect()
}

/// **Whether two paths of one clean-room step may not both be said** (`AMB-D-1245`): they overlap
/// ([`room_paths_overlap`]), unless both are outputs of different ways out (`one_exit`, `their_exit`)
/// and name the same file. Only one way out is taken, so its outputs read the file alone. Where one path
/// makes a folder of the other, it is refused all the same: the file cannot be read back out.
fn room_paths_clash(one_exit: Option<i64>, path: &str, their_exit: Option<i64>, theirs: &str) -> bool {
    if !room_paths_overlap(path, theirs) {
        return false;
    }
    let apart = matches!((one_exit, their_exit), (Some(one), Some(their)) if one != their);
    !(apart && room_path_parts(path) == room_path_parts(theirs))
}

/// **Every clean-room step of an action says where each of its files goes, and no two of them clash**
/// (`AMB-D-1240`, [`room_paths_clash`]) — asked by [`action_save`], since a port or a file is written
/// one row at a time.
///
/// A file with no path is refused on every save: a store written before the path existed is given one on
/// every row by v163. So is an output that rewrites a file the step no longer has in its room
/// ([`rewrites_checked`]).
fn room_paths_checked(conn: &Connection, action_id: i64) -> Result<()> {
    for step in read::automation_action_steps_of(conn, action_id)? {
        if !step.clean_room {
            continue;
        }
        rewrites_checked(conn, &step)?;
        let paths = room_paths_of_step(conn, step.id)?;
        let missing: Vec<&str> = paths.iter().filter(|p| p.path.is_none()).map(|p| p.said.as_str()).collect();
        if !missing.is_empty() {
            return Err(Error::invalid(format!(
                "step '{}' is run in a clean room, and does not say where {} goes inside the room — give each \
                 a path inside the clean room",
                step.name,
                missing.join(", ")
            )));
        }
        let said: Vec<(Option<i64>, &str, &str)> =
            paths.iter().filter_map(|p| Some((p.exit, p.said.as_str(), p.path.as_deref()?))).collect();
        for (i, &(exit, one, path)) in said.iter().enumerate() {
            let later =
                said[i + 1..].iter().find(|&&(their_exit, _, theirs)| room_paths_clash(exit, path, their_exit, theirs));
            if let Some(&(_, other, theirs)) = later {
                return Err(room_paths_collide(&step.name, one, path, other, theirs));
            }
        }
    }
    Ok(())
}

// ───────────────────────────── a file of the room a file output rewrites ─────────────────────────────

/// **Which file of the clean room a file output rewrites in place**, as `port` is to be written with it
/// (`AMB-D-1245`). `step` is the step `port` would have a file in the room of ([`room_step_of_port`]).
/// Refused unless `port` is a file output a person declared on a way out other than the error one, of a
/// step run in a clean room, and `source` is an input of that step carrying a file or a file the step is
/// handed ([`rewrite_source_misfit`]). Within one way out, one output alone rewrites a given file: two
/// would hand on one file under two names. Outputs of different ways out may rewrite the same one, as
/// they may name the same path.
fn rewrite_written(
    tx: &WriteTx<'_>,
    port: &AutomationPort,
    step: Option<&AutomationStep>,
    source: AutomationRewrite,
) -> Result<AutomationRewrite> {
    let step = match step {
        Some(step) if port.direction == AutomationPortDirection::Out && room_port(port) => step,
        _ => return Err(not_a_rewriting_port(port)),
    };
    if !step.clean_room {
        return Err(Error::invalid(format!(
            "step '{}' is not run in a clean room, and only an output of a step run in one rewrites a file \
             inside the room — put it in a clean room first",
            step.name
        )));
    }
    if let Some(why) = rewrite_source_misfit(tx.conn(), step.id, source)? {
        return Err(Error::invalid(format!("output '{}' cannot rewrite {why}", port.name)));
    }
    let twin = read::automation_ports_of(tx.conn(), AutomationPortOwner::Exit, port.owner_id, port.direction)?
        .into_iter()
        .find(|p| p.id != port.id && p.rewrites == Some(source));
    if let Some(twin) = twin {
        return Err(Error::invalid(format!(
            "output '{}' of the same way out already rewrites that file — one output of a way out rewrites \
             a given file",
            twin.name
        )));
    }
    Ok(source)
}

/// **Why `source` is not a file of `step_id`'s room a file output may rewrite**, or `None` where it is:
/// an input of that step carrying a file, or a file that step is handed. A value is never rewritten
/// (`AMB-D-1245`).
fn rewrite_source_misfit(conn: &Connection, step_id: i64, source: AutomationRewrite) -> Result<Option<String>> {
    Ok(match source {
        AutomationRewrite::Input(id) => match read::automation_port(conn, id)? {
            Some(p) if p.owner_kind == AutomationPortOwner::Step
                && p.owner_id == step_id
                && p.direction == AutomationPortDirection::In =>
            {
                (p.kind != AutomationPortKind::File).then(|| {
                    format!(
                        "the input '{}', which carries a {} — only an input carrying a file is rewritten",
                        p.name,
                        p.kind.as_str()
                    )
                })
            }
            _ => Some(format!("the input {id}, which is not an input of the step")),
        },
        AutomationRewrite::File(id) => match read::automation_step_file(conn, id)? {
            Some(f) if f.step_id == step_id => None,
            _ => Some(format!("the file {id}, which is not a file the step is handed")),
        },
    })
}

/// The refusal of a file to rewrite on a port that is not a file output a person declared on a step's
/// way out other than the error one.
fn not_a_rewriting_port(port: &AutomationPort) -> Error {
    Error::invalid(format!(
        "port '{}' is not a file output of a step's way out other than the error one, and only such an \
         output rewrites a file inside the clean room — take the file it rewrites off to change what it \
         carries",
        port.name
    ))
}

/// **A port that rewrites a file of the room is still a file output, and says no path of its own**:
/// it is read from where the file it rewrites is put (`AMB-D-1245`). Read off the port as it is to be
/// saved, as [`checked_room_port`] is. `on_a_step` is as that function's.
fn checked_rewriting_port(port: &AutomationPort, on_a_step: bool) -> Result<()> {
    if port.rewrites.is_none() {
        return Ok(());
    }
    if !(on_a_step && port.direction == AutomationPortDirection::Out && room_port(port)) {
        return Err(not_a_rewriting_port(port));
    }
    if port.room_path.is_some() {
        return Err(Error::invalid(format!(
            "output '{}' rewrites a file inside the clean room, and is read from where that file is put — \
             it says no path of its own. Take its path off, or take the file it rewrites off",
            port.name
        )));
    }
    Ok(())
}

/// **A file a file output rewrites stays in the room**: refused while an output on one of `step_id`'s
/// ways out rewrites `source`, which `said` names. Taking the file off, or making the input carry
/// anything but a file, would leave that output rewriting nothing.
fn not_rewritten(conn: &Connection, step_id: i64, source: AutomationRewrite, said: &str) -> Result<()> {
    for exit in read::automation_exits_of(conn, AutomationOwner::Step, step_id)? {
        let outs = read::automation_ports_of(conn, AutomationPortOwner::Exit, exit.id, AutomationPortDirection::Out)?;
        if let Some(port) = outs.into_iter().find(|p| p.rewrites == Some(source)) {
            return Err(Error::invalid(format!(
                "the output '{}' of the way out '{}' rewrites {said} inside the clean room — take the file \
                 it rewrites off first",
                port.name, exit.name
            )));
        }
    }
    Ok(())
}

/// **Every output of a clean-room step that rewrites a file of the room still has one to rewrite, and
/// no two of one way out rewrite the same** (`AMB-D-1245`) — asked by [`room_paths_checked`] on a save,
/// for a store whose rows drifted from what [`rewrite_written`] let through.
fn rewrites_checked(conn: &Connection, step: &AutomationStep) -> Result<()> {
    let ways_out = read::automation_exits_of(conn, AutomationOwner::Step, step.id)?;
    for exit in ways_out.into_iter().filter(|x| x.name != ERROR_EXIT) {
        let mut seen = BTreeSet::new();
        for port in read::automation_ports_of(conn, AutomationPortOwner::Exit, exit.id, AutomationPortDirection::Out)? {
            let Some(source) = port.rewrites else { continue };
            if let Some(why) = rewrite_source_misfit(conn, step.id, source)? {
                return Err(Error::invalid(format!(
                    "in step '{}', the output '{}' of the way out '{}' cannot rewrite {why}",
                    step.name, port.name, exit.name
                )));
            }
            if !seen.insert((source.kind_str(), source.id())) {
                return Err(Error::invalid(format!(
                    "in step '{}', two outputs of the way out '{}' rewrite the same file — one output of a \
                     way out rewrites a given file",
                    step.name, exit.name
                )));
            }
        }
    }
    Ok(())
}

/// The extension a file output's file is named with: a dot and what follows it (`.json`), with no
/// folder in it.
fn checked_ext(ext: &str) -> Result<String> {
    let ext = ext.trim();
    let bad = ext.len() < 2 || !ext.starts_with('.') || ext.contains(['/', '\\']) || ext.contains(char::is_whitespace);
    if bad {
        return Err(Error::invalid(format!("'{ext}' is not an extension — write it with its dot, as '.json'")));
    }
    Ok(ext.to_string())
}

/// Reorder a port within its owner's list for that direction.
pub fn port_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationPort> {
    let before = live_port(tx, id)?;
    rewritable(tx, def_of_port_owner(tx, before.owner_kind, before.owner_id)?)?;
    let sibs = read::automation_port_siblings(
        tx.conn(),
        before.owner_kind,
        before.owner_id,
        before.direction,
        Some(id),
    )?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_port(&before), record::automation_port(&after))?;
    Ok(after)
}

/// Delete a port, and every wire inside the action keyed to it at either end — a wire from or into a
/// port that is gone carries nothing ([`INSIDE`]). An input a file output of its step rewrites is refused
/// ([`not_rewritten`]).
pub fn port_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let port = live_port(tx, id)?;
    rewritable(tx, def_of_port_owner(tx, port.owner_kind, port.owner_id)?)?;
    not_filled_by_amenbo(&port)?;
    if port.owner_kind == AutomationPortOwner::Step {
        let said = format!("the input '{}'", port.name);
        not_rewritten(tx.conn(), port.owner_id, AutomationRewrite::Input(id), &said)?;
    }
    delete_port_row(tx, INSIDE, id)
}

/// One port and the wires of `pictures` keyed to it — what [`port_delete`] does, and what every sweep
/// that takes a port with its owner does.
fn delete_port_row(tx: &WriteTx<'_>, pictures: &[AutomationPictureOwner], id: i64) -> Result<()> {
    for &on in pictures {
        for wire in read::automation_wire_ids_naming_port(tx.conn(), on, id)? {
            tx.delete_record("automation_wire", wire)?;
        }
    }
    tx.delete_record("automation_port", id)?;
    Ok(())
}

/// Declare a setting on a library action: its name, what kind of thing it is, and whether it has to be
/// answered. `options` is the choice list, as JSON, and belongs to `kind = Choice` alone.
///
/// The row is the declaration by itself, so its `value` stays empty; each placement of the action
/// answers it on a row of its own ([`cfg_set`]).
pub fn cfg_add(
    tx: &WriteTx<'_>,
    action_id: i64,
    name: &str,
    kind: AutomationCfgKind,
    required: bool,
    options: Option<&str>,
) -> Result<AutomationCfg> {
    live_action(tx, action_id)?;
    rewritable(tx, Def::Action(action_id))?;
    let name = checked_name("setting", name)?;
    checked_options(kind, options)?;
    if read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Action, action_id, &name)?.is_some()
    {
        return Err(Error::invalid(format!("a setting called '{name}' is already declared here")));
    }
    write_cfg_row(
        tx,
        AutomationCfgOwner::Action,
        action_id,
        name,
        kind,
        required,
        options.map(str::to_string),
        None,
    )
}

/// A choice list belongs to a choice and to nothing else — carried on another kind it would be written,
/// never read, and never shown. **It is a JSON array of distinct, non-empty strings**, at least one of
/// them: anything else leaves every answer either refused or unchecked ([`answer_misfit`]).
fn checked_options(kind: AutomationCfgKind, options: Option<&str>) -> Result<()> {
    let Some(options) = options else { return Ok(()) };
    if kind != AutomationCfgKind::Choice {
        return Err(Error::invalid(format!(
            "a list of choices belongs to a 'choice' setting — this one is '{}'",
            kind.as_str()
        )));
    }
    let list = choices(options).ok_or_else(|| {
        Error::invalid(format!(
            "the choices {options} are not a JSON array of strings, like [\"one\",\"two\"]"
        ))
    })?;
    if list.is_empty() {
        return Err(Error::invalid("a list of choices needs at least one choice"));
    }
    let mut seen = BTreeSet::new();
    for one in &list {
        if one.trim().is_empty() {
            return Err(Error::invalid("a choice cannot be empty"));
        }
        if !seen.insert(one.as_str()) {
            return Err(Error::invalid(format!("the choice '{one}' is listed twice")));
        }
    }
    Ok(())
}

/// A choice list read as the strings it holds, or `None` where it is not a JSON array of strings.
fn choices(options: &str) -> Option<Vec<String>> {
    let serde_json::Value::Array(list) = serde_json::from_str(options).ok()? else {
        return None;
    };
    list.into_iter().map(|one| one.as_str().map(str::to_string)).collect()
}

/// **Why an answer does not fit the setting it answers**, or `None` where it does. Read the same way when
/// the answer is written ([`cfg_set`]) and when a run is launched on it (`automation_run::check`), so an
/// answer written before this was checked, or left behind when its declaration changed, is refused at
/// the launch rather than read as something nobody wrote.
///
/// The JSON's own type is what each kind takes: an object of parts for a task filter, a whole number of
/// zero or more for a number, and a string for the other three — for a choice, one of the declared
/// choices where there are any. A task filter's parts are read as the filter the run will search with.
pub fn answer_misfit(kind: AutomationCfgKind, options: Option<&str>, value: &str) -> Option<String> {
    use serde_json::Value;
    let Ok(read) = serde_json::from_str::<Value>(value) else {
        return Some(format!("{value} is not JSON"));
    };
    match (kind, &read) {
        (AutomationCfgKind::TaskFilter, Value::Object(parts)) => taskfilter_misfit(parts, value),
        (AutomationCfgKind::TaskFilter, _) => {
            Some(format!("a task filter is answered with its parts, and {value} is not"))
        }
        (AutomationCfgKind::Number, Value::Number(n)) if n.as_i64().is_some_and(|n| n >= 0) => None,
        (AutomationCfgKind::Number, _) => Some(format!("{value} is not a whole number of zero or more")),
        (AutomationCfgKind::Choice, Value::String(one)) => {
            let list = options.and_then(choices)?;
            (!list.contains(one)).then(|| format!("'{one}' is not one of the choices {}", list.join(", ")))
        }
        (AutomationCfgKind::Folder | AutomationCfgKind::Text, Value::String(_)) => None,
        (_, _) => Some(format!("a '{}' setting is answered with a string, and {value} is not one", kind.as_str())),
    }
}

/// A task filter's parts: each a string or a list of strings, the order one `task list --sort` takes,
/// and the whole a filter the grammar reads.
fn taskfilter_misfit(parts: &serde_json::Map<String, serde_json::Value>, value: &str) -> Option<String> {
    use crate::ops::automation_step::{taskfilter_expr, TASKFILTER_SORT_KEY};
    for (key, part) in parts {
        if key == TASKFILTER_SORT_KEY {
            match part.as_str() {
                Some(sort) if read::is_task_sort(sort) => continue,
                _ => return Some(format!("{part} is not an order `task list --sort` takes")),
            }
        }
        let strings = match part {
            serde_json::Value::String(_) => true,
            serde_json::Value::Array(many) => many.iter().all(serde_json::Value::is_string),
            _ => false,
        };
        if !strings {
            return Some(format!("the part '{key}' of a task filter is {part}, not a string or a list of them"));
        }
    }
    let expr = taskfilter_expr(value).unwrap_or_default();
    crate::query::Filter::parse(&expr, crate::time::today()).err().map(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn write_cfg_row(
    tx: &WriteTx<'_>,
    owner_kind: AutomationCfgOwner,
    owner_id: i64,
    name: String,
    kind: AutomationCfgKind,
    required: bool,
    options: Option<String>,
    value: Option<String>,
) -> Result<AutomationCfg> {
    let sibs = read::automation_cfg_siblings(tx.conn(), owner_kind, owner_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_cfg")?;
    let cfg = AutomationCfg {
        id,
        owner_kind,
        owner_id,
        name,
        kind,
        required,
        options,
        value,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_cfg(&cfg))?;
    Ok(cfg)
}

/// Change a setting's declaration — its name, its kind, whether it is required, its choice list. Only
/// the `Some` fields are written.
///
/// **A new name carries every placement's answer with it** (`AMB-T-5657`). The answer is found by the
/// declaration's name ([`cfg_set`]), so a rename that left it behind would drop it from view while its
/// row stayed in the store. A placement that already holds a row under the new name is refused rather
/// than overwritten, and an answer is not renamed on its own — its name is the declaration's.
pub fn cfg_update(
    tx: &WriteTx<'_>,
    id: i64,
    name: Option<&str>,
    kind: Option<AutomationCfgKind>,
    required: Option<bool>,
    options: Option<Option<&str>>,
) -> Result<AutomationCfg> {
    let before = live_cfg(tx, id)?;
    rewritable(tx, def_of_cfg_owner(tx, before.owner_kind, before.owner_id)?)?;
    let mut after = before.clone();
    if let Some(name) = name {
        let name = checked_name("setting", name)?;
        if let Some(holder) =
            read::automation_cfg_by_name(tx.conn(), before.owner_kind, before.owner_id, &name)?
        {
            if holder.id != id {
                return Err(Error::invalid(format!(
                    "a setting called '{name}' is already declared here"
                )));
            }
        }
        if name != before.name {
            match before.owner_kind {
                AutomationCfgOwner::Placement => {
                    return Err(Error::invalid(format!(
                        "an answer is called by the name its action declares — rename setting \
                         '{}' on the action, and every placement's answer follows",
                        before.name
                    )));
                }
                AutomationCfgOwner::Action => {
                    carry_answers_to(tx, before.owner_id, &before.name, &name)?;
                }
            }
        }
        after.name = name;
    }
    if let Some(kind) = kind {
        after.kind = kind;
    }
    if let Some(options) = options {
        after.options = options.map(str::to_string);
    }
    checked_options(after.kind, after.options.as_deref())?;
    if let Some(required) = required {
        after.required = required;
    }
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_cfg(&before), record::automation_cfg(&after))?;
    Ok(after)
}

/// Rename the answer every placement of `action_id` gives to setting `from`. Every placement is checked
/// before any row is written, so a refusal leaves no answer half-carried.
fn carry_answers_to(tx: &WriteTx<'_>, action_id: i64, from: &str, to: &str) -> Result<()> {
    let mut answers = Vec::new();
    for placement in read::automation_placement_ids_using_action(tx.conn(), action_id)? {
        if let Some(held) =
            read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, placement, to)?
        {
            return Err(Error::invalid(format!(
                "placement '{placement}' already holds an answer called '{to}' ({}) that no setting \
                 declares — take it off with `automation cfg-rm {}`, then rename",
                held.id, held.id
            )));
        }
        if let Some(answer) =
            read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, placement, from)?
        {
            answers.push(answer);
        }
    }
    for before in answers {
        let mut after = before.clone();
        after.name = to.to_string();
        after.updated_at = Timestamp::now();
        emit_update(tx, record::automation_cfg(&before), record::automation_cfg(&after))?;
    }
    Ok(())
}

/// **Answer a setting on one placement.** The answer is JSON, and `None` clears it.
///
/// The declaration is the action's and carries no answer, so the placement takes a row of its own under
/// the same name, born from that declaration, and the answer goes there. That is what lets the same
/// action be placed twice on one automation with two different answers.
pub fn cfg_set(
    tx: &WriteTx<'_>,
    placement_id: i64,
    name: &str,
    value: Option<&str>,
) -> Result<AutomationCfg> {
    let placement = live_placement(tx, placement_id)?;
    rewritable(tx, Def::Automation(placement.automation_id))?;
    let name = checked_name("setting", name)?;
    let declared =
        read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Action, placement.action_id, &name)?;
    let answered =
        read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, placement.id, &name)?;
    // The declaration says what fits: the placement's row copied it at birth, and the declaration may
    // have changed since.
    let Some(declares) = declared.as_ref().or(answered.as_ref()) else {
        return Err(Error::not_found(format!("no setting called '{name}' is declared here")));
    };
    if let Some(value) = value {
        if let Some(why) = answer_misfit(declares.kind, declares.options.as_deref(), value) {
            let msg = Msg::new(format!("the setting '{name}' cannot take this answer: {why}"));
            // A number is the one kind whose answer is typed rather than picked, so it is the one a
            // person can get wrong from the screen; every other misfit is a caller writing the JSON by
            // hand, and keeps the family code with the reason in English.
            return Err(Error::Invalid(match declares.kind {
                AutomationCfgKind::Number => msg
                    .coded(ErrorCode::InvalidAutomationCfgNotACount)
                    .with("cfg", &name)
                    .with("value", value),
                _ => msg,
            }));
        }
    }
    filter_names_what_is_there(tx, declares.kind, value)?;
    if let Some(before) = answered {
        let mut after = before.clone();
        after.value = value.map(str::to_string);
        after.updated_at = Timestamp::now();
        emit_update(tx, record::automation_cfg(&before), record::automation_cfg(&after))?;
        return Ok(after);
    }
    let Some(declared) = declared else {
        return Err(Error::not_found(format!("no setting called '{name}' is declared here")));
    };
    write_cfg_row(
        tx,
        AutomationCfgOwner::Placement,
        placement.id,
        declared.name,
        declared.kind,
        declared.required,
        declared.options,
        value.map(str::to_string),
    )
}

/// **A task filter's answer is read the way the run will read it** — parsed, and its axes and values
/// looked up (`AMB-T-5551`). A grammar check alone lets `dim:` name an axis or a value that is not
/// there, and the run then falls over at `task list` long after the person who wrote it has gone.
/// An answer of another kind, or one that is not an object of parts, is not a filter here.
fn filter_names_what_is_there(tx: &WriteTx<'_>, kind: AutomationCfgKind, value: Option<&str>) -> Result<()> {
    if kind != AutomationCfgKind::TaskFilter {
        return Ok(());
    }
    let Some(expr) = value.and_then(crate::ops::automation_step::taskfilter_expr) else {
        return Ok(());
    };
    let mut filter = crate::query::Filter::parse(&expr, crate::time::today())?;
    filter.resolve(tx.conn())
}

/// Reorder a setting within its owner's list.
pub fn cfg_move(tx: &WriteTx<'_>, id: i64, pos: Position) -> Result<AutomationCfg> {
    let before = live_cfg(tx, id)?;
    rewritable(tx, def_of_cfg_owner(tx, before.owner_kind, before.owner_id)?)?;
    let sibs = read::automation_cfg_siblings(tx.conn(), before.owner_kind, before.owner_id, Some(id))?;
    let mut after = before.clone();
    after.order_key = place(&sibs, &pos)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_cfg(&before), record::automation_cfg(&after))?;
    Ok(after)
}

/// Delete a setting — the action's declaration, or one placement's answer to it.
pub fn cfg_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let cfg = live_cfg(tx, id)?;
    rewritable(tx, def_of_cfg_owner(tx, cfg.owner_kind, cfg.owner_id)?)?;
    tx.delete_record("automation_cfg", id)?;
    Ok(())
}

// ───────────────────────────── what runs after what ─────────────────────────────

/// The way out a box leaves through, resolved the way an edge or a wire names it: by name, against
/// whichever of the two declares the ways out on that picture ([`box_declarer`]).
fn box_exit(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    box_id: i64,
    exit_name: Option<&str>,
) -> Result<AutomationExit> {
    let declarer = box_declarer(tx, owner_kind, box_id)?;
    declared_exit(tx, &declarer, owner_kind, box_id, exit_name)
}

/// [`box_exit`], asked of a box's declarations already read.
fn declared_exit(
    tx: &WriteTx<'_>,
    declarer: &Declarer,
    owner_kind: AutomationPictureOwner,
    box_id: i64,
    exit_name: Option<&str>,
) -> Result<AutomationExit> {
    declarer.exit(tx.conn(), exit_name)?.ok_or_else(|| {
        let what = box_word(owner_kind);
        let n = exit_name.unwrap_or(DONE_EXIT);
        Error::not_found(format!("{what} '{box_id}' has no way out called '{n}'"))
    })
}

/// What an edge does once its way out is taken.
#[derive(Clone, Debug)]
pub enum EdgeTarget {
    /// Open the next box.
    Go(i64),
    /// Leave the action this picture is inside, by the way out it declares under this name — `None`
    /// being [`DONE_EXIT`]. An action's picture only: an automation's has nothing outside it. The
    /// name is how the way out is said; what the edge keeps is its row ([`AutomationEdge::exit_to_id`]).
    Exit(Option<String>),
    /// Close the run.
    Done,
    /// Stop the run and call a person.
    Halt,
}

impl EdgeTarget {
    fn parts(self) -> (AutomationEnds, Option<i64>, Option<String>) {
        match self {
            EdgeTarget::Go(to) => (AutomationEnds::Go, Some(to), None),
            EdgeTarget::Exit(name) => (AutomationEnds::Exit, None, name),
            EdgeTarget::Done => (AutomationEnds::Done, None, None),
            EdgeTarget::Halt => (AutomationEnds::Halt, None, None),
        }
    }
}

/// The way out of the action a picture is inside that an `Exit` edge returns to, resolved by name
/// against that action's own declarations.
///
/// It refuses an automation's picture before it refuses a name: an automation is not inside anything, so
/// there is no way out of it to return to and the edge that says otherwise is the caller's mistake.
fn returning_exit(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    owner_id: i64,
    exit_to: Option<&str>,
) -> Result<AutomationExit> {
    if owner_kind != AutomationPictureOwner::Action {
        return Err(Error::invalid(
            "only a picture inside an action has a way out to return to — an automation's picture ends \
             the run instead",
        ));
    }
    read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, owner_id, exit_to)?.ok_or_else(
        || {
            let n = exit_to.unwrap_or(DONE_EXIT);
            Error::not_found(format!("this action has no way out called '{n}'"))
        },
    )
}

/// **Which lines of one picture go back** — the edges a limit on how often they are taken is counted on
/// ([`AutomationEdge::max_times`]).
///
/// A walk down from each of `starts` in turn — the entry of an action, where each role's round starts on
/// an automation — depth first, following each box's `go` edges in the order given: an edge to a box
/// still on the path the walk came down by goes back. What the starts do not reach is walked afterwards, box by box in the order given, so every edge has an answer. `boxes` and `edges` are the
/// picture in display order — which decides the answer where a loop could be read from either end — and
/// the GUI draws the same edges dashed by the same walk (`app/src/screens/automationLayout.ts`, `walk`).
///
/// **A line that goes forward is never counted**, whatever it carries. Only a way back can spin, and a
/// limit on a line going down would stop a run on a number nobody is shown. Whether a line goes back
/// depends on every other line of the picture, so it is read here, off the whole picture, rather than
/// kept on the edge.
pub fn lines_back(starts: &[i64], boxes: &[i64], edges: &[AutomationEdge]) -> BTreeSet<i64> {
    let known: BTreeSet<i64> = boxes.iter().copied().collect();
    let mut out: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for edge in edges {
        let Some(to) = edge.to_id.filter(|to| edge.ends == AutomationEnds::Go && known.contains(to))
        else {
            continue;
        };
        out.entry(edge.from_id).or_default().push((edge.id, to));
    }
    let mut back = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let starts = starts.iter().copied().filter(|id| known.contains(id)).chain(boxes.iter().copied());
    for start in starts {
        if !seen.insert(start) {
            continue;
        }
        // The path down, each box with how many of its edges have been followed.
        let mut path: Vec<(i64, usize)> = vec![(start, 0)];
        while let Some((id, next)) = path.last_mut() {
            let Some(&(edge_id, to)) = out.get(id).and_then(|lines| lines.get(*next)) else {
                path.pop();
                continue;
            };
            *next += 1;
            if path.iter().any(|(on, _)| *on == to) {
                back.insert(edge_id);
            } else if seen.insert(to) {
                path.push((to, 0));
            }
        }
    }
    back
}

/// A limit counts something that can be taken twice, and it counts at least once.
fn checked_max_times(max_times: Option<i64>, ends: AutomationEnds) -> Result<()> {
    if max_times.is_some() && ends != AutomationEnds::Go {
        return Err(Error::invalid(
            "a limit counts how often an edge is taken, and an edge that leaves the action, closes the \
             run or stops it is taken once",
        ));
    }
    if let Some(n) = max_times {
        if n < 1 {
            return Err(Error::Invalid(
                Msg::new("a limit of how often an edge may be taken is at least 1")
                    .coded(ErrorCode::InvalidAutomationLimitBelowOne)
                    .with("value", n),
            ));
        }
    }
    Ok(())
}

/// Say what happens after one box leaves through one way out.
///
/// `max_times` caps how often the edge may be taken **for one task**; it is counted afresh at the next
/// task, so it stops a loop that never converges without stopping a review that goes round three times.
/// `None` is no limit, which is the right answer for an edge into a box that takes a fresh task, since
/// the count would restart there anyway. It is carried only by `Go`: an edge that closes or stops the
/// run is taken once and has nothing to count. On a `Go` edge the caller's `None` means no limit, and
/// [`crate::model::DEFAULT_MAX_TIMES`] is what the surface above puts there when nobody said. **It is
/// counted only while the edge goes back** ([`lines_back`]), so it is written whichever way the edge
/// goes: one drawn going down can come to go back as the rest of the picture is drawn.
///
/// **One way out decides one thing**, so a second edge on the same way out is refused rather than
/// leaving the run to pick between them.
///
/// [`EdgeTarget::Exit`] is an action's picture's alone, and the way out it names has to be one the
/// action itself declares — that pair is the whole of what joins an action's declarations to the steps
/// inside it.
pub fn edge_add(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    exit_name: Option<&str>,
    target: EdgeTarget,
    max_times: Option<i64>,
) -> Result<AutomationEdge> {
    let owner_id = box_picture(tx, owner_kind, from_id)?;
    rewritable(tx, def_of_picture(owner_kind, owner_id))?;
    let exit = box_exit(tx, owner_kind, from_id, exit_name)?;
    let (ends, to_id, exit_to) = target.parts();
    if let Some(to_id) = to_id {
        if box_picture(tx, owner_kind, to_id)? != owner_id {
            return Err(Error::invalid(format!(
                "{} '{to_id}' is drawn on another picture — an edge stays inside one",
                box_word(owner_kind)
            )));
        }
    }
    let exit_to_id = match ends {
        AutomationEnds::Exit => Some(returning_exit(tx, owner_kind, owner_id, exit_to.as_deref())?.id),
        _ => None,
    };
    checked_max_times(max_times, ends)?;
    if read::automation_edge_for_exit(tx.conn(), owner_kind, from_id, exit.id)?.is_some() {
        return Err(Error::invalid(format!("'{}' already says what happens after it", exit.name)));
    }
    let sibs = read::automation_edge_siblings(tx.conn(), owner_kind, owner_id, None)?;
    let order_key = place(&sibs, &Position::Bottom)?;
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_edge")?;
    let edge = AutomationEdge {
        id,
        owner_kind,
        owner_id,
        from_id,
        exit_id: exit.id,
        to_id,
        ends,
        exit_to_id,
        max_times,
        order_key,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_edge(&edge))?;
    Ok(edge)
}

/// Change where an edge goes, or how often it may be taken. Only the `Some` fields are written, and the
/// way out it hangs on is not among them — that pair is what the edge *is*, so pointing it at another
/// way out is a delete and an add.
pub fn edge_update(
    tx: &WriteTx<'_>,
    id: i64,
    target: Option<EdgeTarget>,
    max_times: Option<Option<i64>>,
) -> Result<AutomationEdge> {
    let before = live_edge(tx, id)?;
    rewritable(tx, def_of_picture(before.owner_kind, before.owner_id))?;
    let mut after = before.clone();
    if let Some(target) = target {
        let (ends, to_id, exit_to) = target.parts();
        if let Some(to_id) = to_id {
            if box_picture(tx, before.owner_kind, to_id)? != before.owner_id {
                return Err(Error::invalid(format!(
                    "{} '{to_id}' is drawn on another picture — an edge stays inside one",
                    box_word(before.owner_kind)
                )));
            }
        }
        after.exit_to_id = match ends {
            AutomationEnds::Exit => {
                Some(returning_exit(tx, before.owner_kind, before.owner_id, exit_to.as_deref())?.id)
            }
            _ => None,
        };
        after.ends = ends;
        after.to_id = to_id;
        // The limit was the old line's, counting how often it went on to a box. A line that now ends
        // the run, or leaves the action, is taken once, so the limit goes with the box it counted —
        // unless one is given here too, which is refused below as saying two things at once.
        if ends != AutomationEnds::Go {
            after.max_times = None;
        }
    }
    if let Some(max_times) = max_times {
        after.max_times = max_times;
    }
    checked_max_times(after.max_times, after.ends)?;
    after.updated_at = Timestamp::now();
    emit_update(tx, record::automation_edge(&before), record::automation_edge(&after))?;
    Ok(after)
}

/// Delete an edge. The way out is then read as saying nothing, which for the error one means stopping
/// the run and calling a person, and for any other means the run has nowhere to go.
pub fn edge_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let edge = live_edge(tx, id)?;
    rewritable(tx, def_of_picture(edge.owner_kind, edge.owner_id))?;
    tx.delete_record("automation_edge", id)?;
    Ok(())
}

/// The picture a wire is drawn on, read off whichever of its ends is a box — since one of them may be
/// [`ACTION_BOUNDARY`], which belongs to no picture until the other end says which.
///
/// It refuses a boundary on an automation's picture, and a wire with a boundary at both ends: the first
/// has nothing outside it to reach, and the second joins the action to itself.
fn wire_picture(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    to_id: i64,
) -> Result<i64> {
    if from_id != ACTION_BOUNDARY && to_id != ACTION_BOUNDARY {
        let owner_id = box_picture(tx, owner_kind, from_id)?;
        if box_picture(tx, owner_kind, to_id)? != owner_id {
            return Err(Error::invalid("a wire joins two boxes of one picture — these are on two"));
        }
        return Ok(owner_id);
    }
    if owner_kind != AutomationPictureOwner::Action {
        return Err(Error::invalid(
            "an automation's picture has no boundary to reach across — every wire on it joins two \
             placements",
        ));
    }
    if from_id == ACTION_BOUNDARY && to_id == ACTION_BOUNDARY {
        return Err(Error::invalid(
            "a wire from the action to itself hands nothing on — one of its ends is a step",
        ));
    }
    box_picture(tx, owner_kind, if from_id == ACTION_BOUNDARY { to_id } else { from_id })
}

/// Join what one way out hands on to what a later box takes in.
///
/// Both ends are checked against what is declared, and the two have to carry the same kind of thing — a
/// file into a file, a value into a value. Several wires may land on one input: which of them the step
/// actually reads is the run's to decide, from whichever wrote last in the stretch it is in.
///
/// **Inside an action, either end may be [`ACTION_BOUNDARY`]** — the action itself — and that is how
/// what it declares reaches what is inside it:
///
/// - out of the boundary comes an input the action declares, so `from_exit_name` has to be `None`: an
///   action's inputs hang on the action and not on a way out of it.
/// - into the boundary goes an output declared on a way out of the action. Which way out is not asked
///   for — it is the one the wire's source returns to, so the `Exit` edge has to be drawn first and the
///   refusal says so. That is what keeps a value from being handed out of a way the run never left by.
///
/// **Drawing the same wire twice answers the one already drawn** rather than writing a second row.
pub fn wire_add(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    from_exit_name: Option<&str>,
    from_port_name: &str,
    to_id: i64,
    to_port_name: &str,
) -> Result<AutomationWire> {
    draw_wire(tx, owner_kind, from_id, from_exit_name, from_port_name, to_id, to_port_name).map(|(wire, _)| wire)
}

/// [`wire_add`], saying besides whether the wire was drawn just now: `false` where the same one was
/// there already, which is answered as it stands and written nothing for. That is what lets a person
/// who draws it again be told nothing was added rather than that it was.
pub fn draw_wire(
    tx: &WriteTx<'_>,
    owner_kind: AutomationPictureOwner,
    from_id: i64,
    from_exit_name: Option<&str>,
    from_port_name: &str,
    to_id: i64,
    to_port_name: &str,
) -> Result<(AutomationWire, bool)> {
    let owner_id = wire_picture(tx, owner_kind, from_id, to_id)?;
    rewritable(tx, def_of_picture(owner_kind, owner_id))?;
    let mut from_exit_id = None;
    let out = if from_id == ACTION_BOUNDARY {
        if from_exit_name.is_some() {
            return Err(Error::invalid(
                "an action hands its inputs on from itself, not from one of its ways out",
            ));
        }
        read::automation_port_by_name(
            tx.conn(),
            AutomationPortOwner::Action,
            owner_id,
            AutomationPortDirection::In,
            from_port_name,
        )?
        .ok_or_else(|| Error::not_found(format!("this action takes in no '{from_port_name}'")))?
    } else {
        let declarer = box_declarer(tx, owner_kind, from_id)?;
        let exit = declared_exit(tx, &declarer, owner_kind, from_id, from_exit_name)?;
        from_exit_id = Some(exit.id);
        declarer.out(tx.conn(), exit.id, from_port_name)?.ok_or_else(|| {
            Error::not_found(format!(
                "that way out of {} '{from_id}' hands on no '{from_port_name}'",
                box_word(owner_kind)
            ))
        })?
    };
    let into = if to_id == ACTION_BOUNDARY {
        let returns_by = match from_exit_id {
            Some(exit_id) => read::automation_edge_for_exit(tx.conn(), owner_kind, from_id, exit_id)?,
            None => None,
        }
        .filter(|edge| edge.ends == AutomationEnds::Exit)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "that way out of step '{from_id}' does not leave the action — say which way out of \
                     the action it returns to before handing anything out of it"
                ))
            })?;
        let exit_id = returns_by
            .exit_to_id
            .ok_or_else(|| Error::invalid("that line leaves the action by no way out"))?;
        let exit = live_exit(tx, exit_id)?;
        read::automation_port_by_name(
            tx.conn(),
            AutomationPortOwner::Exit,
            exit.id,
            AutomationPortDirection::Out,
            to_port_name,
        )?
        .ok_or_else(|| {
            Error::not_found(format!(
                "that way out of this action hands on no '{to_port_name}'"
            ))
        })?
    } else {
        box_declarer(tx, owner_kind, to_id)?.input(tx.conn(), to_port_name)?.ok_or_else(|| {
            Error::not_found(format!(
                "{} '{to_id}' takes in no '{to_port_name}'",
                box_word(owner_kind)
            ))
        })?
    };
    if out.kind != into.kind {
        return Err(Error::invalid(format!(
            "'{from_port_name}' carries a {} and '{to_port_name}' takes a {} — a wire joins two of one \
             kind",
            out.kind.as_str(),
            into.kind.as_str()
        )));
    }
    if let Some(drawn) = read::automation_wire_between(
        tx.conn(),
        owner_kind,
        from_id,
        from_exit_id,
        out.id,
        to_id,
        into.id,
    )? {
        return Ok((drawn, false));
    }
    let now = Timestamp::now();
    let id = read::next_id(tx.conn(), "automation_wire")?;
    let wire = AutomationWire {
        id,
        owner_kind,
        owner_id,
        from_id,
        from_exit_id,
        from_port_id: out.id,
        to_id,
        to_port_id: into.id,
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_wire(&wire))?;
    Ok((wire, true))
}

/// Delete a wire. The box then reads nothing on that input unless another wire lands on it.
pub fn wire_delete(tx: &WriteTx<'_>, id: i64) -> Result<()> {
    let wire = live_wire(tx, id)?;
    rewritable(tx, def_of_picture(wire.owner_kind, wire.owner_id))?;
    tx.delete_record("automation_wire", id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::test_support::{exit_id, mk_project, with_tx};

    /// A `go` edge between two boxes, as [`lines_back`] reads one — nothing but its ends matter there.
    fn line(id: i64, from_id: i64, to_id: i64) -> AutomationEdge {
        let now = Timestamp::now();
        AutomationEdge {
            id,
            owner_kind: AutomationPictureOwner::Action,
            owner_id: 1,
            from_id,
            exit_id: id,
            to_id: Some(to_id),
            ends: AutomationEnds::Go,
            exit_to_id: None,
            max_times: Some(DEFAULT_MAX_TIMES),
            order_key: String::new(),
            created_at: now,
            updated_at: now,
        }
    }

    /// **Of a loop, only the line back to where it began goes back** (`AMB-T-5440`): in 7→8→7, the line
    /// 8→7. The line down 7→8 is taken once per turn and is not what spins.
    #[test]
    fn of_a_loop_only_the_line_back_goes_back() {
        let back = lines_back(&[7], &[7, 8, 9], &[line(1, 7, 8), line(2, 8, 7), line(3, 8, 9)]);
        assert_eq!(back, BTreeSet::from([2]));
    }

    /// A box that goes back to itself goes back; a line to a box already walked by another way is not
    /// one, however high up it is drawn.
    #[test]
    fn a_line_to_itself_goes_back_and_one_across_does_not() {
        let edges = [line(1, 1, 2), line(2, 1, 3), line(3, 2, 3), line(4, 3, 3)];
        assert_eq!(lines_back(&[1], &[1, 2, 3], &edges), BTreeSet::from([4]));
    }

    /// **Whether a line goes back turns on the rest of the picture**, which is why the limit is written
    /// on every line into a box: 8→7 goes down from where nothing reaches, until 7→8 is drawn.
    #[test]
    fn a_line_comes_to_go_back_when_the_loop_is_closed() {
        let alone = lines_back(&[6], &[6, 7, 8], &[line(1, 6, 7), line(2, 8, 7)]);
        assert!(alone.is_empty(), "8 is walked on its own, and 7 is not on its way down");
        let closed = lines_back(&[6], &[6, 7, 8], &[line(1, 6, 7), line(2, 8, 7), line(3, 7, 8)]);
        assert_eq!(closed, BTreeSet::from([2]));
    }

    /// What the entry does not reach is still read, so a loop drawn before it is joined up goes back
    /// too; with no entry, the walk starts at the first box.
    #[test]
    fn a_loop_nothing_reaches_still_has_a_way_back() {
        let edges = [line(1, 2, 3), line(2, 3, 2)];
        assert_eq!(lines_back(&[1], &[1, 2, 3], &edges), BTreeSet::from([2]));
        assert_eq!(lines_back(&[], &[3, 2], &edges), BTreeSet::from([1]));
    }

    /// The edge hanging on one way out of one box, the way out said by its name — what a test reads
    /// where the store keys it (`AMB-D-961`).
    fn edge_on(
        tx: &WriteTx<'_>,
        owner_kind: AutomationPictureOwner,
        box_id: i64,
        exit: Option<&str>,
    ) -> Result<Option<AutomationEdge>> {
        let exit = box_exit(tx, owner_kind, box_id, exit)?;
        Ok(read::automation_edge_for_exit(tx.conn(), owner_kind, box_id, exit.id)?)
    }

    fn mk_automation(tx: &WriteTx<'_>) -> Automation {
        let project = mk_project(tx, "amenbo");
        add(tx, project, NewAutomation { name: "1件やりきる".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
            .expect("add automation")
    }

    /// One library action holding one step, and a placement of it — the shape nearly every test here
    /// starts from, and the shape every v52 step was folded into.
    fn mk_placed(
        tx: &WriteTx<'_>,
        automation: &Automation,
        name: &str,
    ) -> (AutomationAction, AutomationPlacement) {
        let action = action_from_prompt(
            tx,
            Some(automation.project_id),
            NewStep::new(name, "do it"),
            &[],
            &[],
        )
        .expect("write the action");
        let placement = placement_add(tx, automation.id, action.id).expect("place it");
        (action, placement)
    }

    /// The one step a freshly written action holds.
    fn only_step(tx: &WriteTx<'_>, action: &AutomationAction) -> AutomationStep {
        live_step(tx, action.entry_step_id.expect("an entry step")).expect("read the step")
    }

    fn exit_names(tx: &WriteTx<'_>, owner: AutomationOwner, owner_id: i64) -> Vec<String> {
        read::automation_exits_of(tx.conn(), owner, owner_id)
            .expect("read exits")
            .into_iter()
            .map(|e| e.name)
            .collect()
    }

    /// **An automation kept only to be written out is not rewritten**: nothing is placed on it, taken
    /// off it or drawn on it, no role is added to it or taken out, and it is not saved. Its name and
    /// archiving are not its definition and stay open, and so does deleting it.
    #[test]
    fn an_automation_kept_only_to_be_written_out_is_not_rewritten() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, first) = mk_placed(tx, &automation, "直す");
            let (_, second) = mk_placed(tx, &automation, "見る");
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..Default::default() })
                .expect("a role");
            let old = Automation { export_only: true, ..automation.clone() };
            emit_update(tx, record::automation(&automation), record::automation(&old))
                .expect("written before automations had roles");

            let kept = |r: Result<_>| match r {
                Err(Error::Invalid(msg)) => assert!(msg.to_string().contains("kept only to be written out"), "{msg}"),
                Err(other) => panic!("refused as something else: {other}"),
                Ok(_) => panic!("rewritten"),
            };
            let on = AutomationPictureOwner::Automation;
            kept(placement_add(tx, automation.id, action.id).map(|_| ()));
            kept(edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None).map(|_| ()));
            kept(placement_move(tx, second.id, Position::Top).map(|_| ()));
            kept(placement_delete(tx, second.id));
            kept(role_add(tx, automation.id, NewRole { name: "山田".into(), ..Default::default() }).map(|_| ()));
            kept(role_delete(tx, role.id));
            let start = RoleChange { entry_placement_id: Some(Some(second.id)), ..RoleChange::default() };
            kept(role_update(tx, role.id, start).map(|_| ()));
            kept(version_add(tx, automation.id).map(|_| ()));
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).expect("read").len(), 2);
            // It names itself, so the screen and the CLI can say what to do instead.
            let refused = role_delete(tx, role.id).expect_err("kept");
            assert_eq!(refused.code(), "invalid_automation_export_only");
            let fields: Vec<_> = refused.fields().expect("values ride along").iter().collect();
            assert_eq!(fields, vec![("automation", automation.name.as_str())]);

            let renamed = update(tx, automation.id, Some("古い版"), None, Some(true), None, None).expect("rename, archive");
            assert!(renamed.archived && renamed.export_only);
            delete(tx, automation.id).expect("deleted");
            assert!(read::automation(tx.conn(), automation.id).expect("read").is_none());
        });
    }

    /// **A role is one at birth, its headcount set and kept, and held between 1 and the cap**
    /// (`AMB-D-1124`). Leaving it out keeps what is there, and a number outside is refused, not brought in.
    #[test]
    fn a_role_is_one_at_birth_and_held_under_the_cap() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() })
                .expect("a role");
            assert_eq!(role.headcount, DEFAULT_ROLE_HEADCOUNT, "born with one");
            assert_eq!(live_role(tx, role.id).expect("read").headcount, 1);

            let two = role_add(tx, automation.id, NewRole { name: "山田".into(), headcount: Some(2), ..NewRole::default() })
                .expect("a role of two");
            assert_eq!(two.headcount, 2);

            let set = role_update(tx, role.id, RoleChange { headcount: Some(3), ..RoleChange::default() })
                .expect("set the headcount");
            assert_eq!(set.headcount, 3);
            assert_eq!(live_role(tx, role.id).expect("read").headcount, 3);

            let renamed = role_update(tx, role.id, RoleChange { name: Some("佐藤".into()), ..RoleChange::default() })
                .expect("rename");
            assert_eq!(renamed.headcount, 3, "left out, it is kept");

            for wrong in [0, MAX_ROLE_HEADCOUNT + 1] {
                let refused = role_update(tx, role.id, RoleChange { headcount: Some(wrong), ..RoleChange::default() });
                assert!(matches!(refused, Err(Error::Invalid(_))), "{wrong} in a role is refused");
                assert_eq!(live_role(tx, role.id).expect("read").headcount, 3);
                let born =
                    role_add(tx, automation.id, NewRole { name: "x".into(), headcount: Some(wrong), ..NewRole::default() });
                assert!(matches!(born, Err(Error::Invalid(_))), "nor is a role born with {wrong}");
            }

            let capped = role_update(tx, role.id, RoleChange { headcount: Some(MAX_ROLE_HEADCOUNT), ..RoleChange::default() })
                .expect("up to the cap");
            assert_eq!(capped.headcount, MAX_ROLE_HEADCOUNT);
            assert_eq!(read::automation_roles_of(tx.conn(), automation.id).expect("read").len(), 3, "the one born with it too");
        });
    }

    /// **An automation is born with one role, and its last role is not taken out.** The role is named after
    /// it and holds one; while it is the only one, the automation does not read as unsaved. Taken out once
    /// another stands beside it, the other is then the last.
    #[test]
    fn an_automation_is_born_with_a_role_and_keeps_its_last() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let roles = |tx: &WriteTx<'_>| read::automation_roles_of(tx.conn(), automation.id).expect("read");
            let born = roles(tx);
            assert_eq!(born.len(), 1, "one role");
            assert_eq!((born[0].name.as_str(), born[0].headcount), ("1件やりきるの係", 1));
            assert_eq!((born[0].entry_placement_id, born[0].agent.as_deref()), (None, None), "starting nowhere");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "nothing to save yet");

            let last = role_delete(tx, born[0].id).expect_err("the last role stays");
            // The role's head shows the refusal in the reader's language, naming the ways round it.
            assert_eq!(last.code(), "invalid_automation_role_last");
            let fields: Vec<_> = last.fields().expect("values ride along").iter().collect();
            assert_eq!(fields, vec![("role", "1件やりきるの係")]);
            assert_eq!(roles(tx).len(), 1);

            let other = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() })
                .expect("another");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "a second role is something to save");
            role_delete(tx, born[0].id).expect("not the last any more");
            assert!(matches!(role_delete(tx, other.id), Err(Error::Invalid(_))), "now it is the last");
            assert_eq!(roles(tx).iter().map(|r| r.id).collect::<Vec<_>>(), [other.id]);
        });
    }

    /// **A saved version keeps each role's headcount**, and the draft reads as changed once a headcount
    /// moves away from it.
    #[test]
    fn a_saved_version_keeps_the_headcount() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), headcount: Some(2), ..NewRole::default() })
                .expect("a role");
            let saved = version_add(tx, automation.id).expect("save");
            let roles: Vec<AutomationRole> = serde_json::from_str(&saved.roles).expect("roles");
            assert_eq!(roles.iter().find(|r| r.id == role.id).map(|r| r.headcount), Some(2));
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "nothing changed since");

            role_update(tx, role.id, RoleChange { headcount: Some(3), ..RoleChange::default() }).expect("change it");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the headcount is part of the version");
        });
    }

    /// **What is left unsaved is told apart by role** (`AMB-D-1265`): a role's own row, and a placement its
    /// round reaches, are that role's; the run limit, a role taken off and a placement no round
    /// reaches are the whole automation's. It answers yes wherever [`unsaved`] does,
    /// and a save or a discard leaves nothing.
    #[test]
    fn unsaved_changes_are_told_apart_by_role() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let parts = |tx: &WriteTx<'_>| unsaved_parts(tx.conn(), automation.id).expect("parts");
            let agree = |tx: &WriteTx<'_>| {
                assert_eq!(parts(tx).any(), unsaved(tx.conn(), automation.id).expect("unsaved"), "{:?}", parts(tx));
            };
            let born = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            assert_eq!(parts(tx), UnsavedParts::default(), "the role it is born with is nothing to save");

            let other = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() })
                .expect("another");
            assert_eq!(
                parts(tx),
                UnsavedParts { roles: vec![born.id, other.id], whole: false },
                "never saved, both roles are new",
            );
            run_limit_set(tx, automation.id, Some(2)).expect("a limit");
            assert!(parts(tx).whole, "the run limit is the whole automation's");
            agree(tx);

            let take = automation_builtin::action(tx, "take_task").expect("the built-in's action");
            let taking = placement_add(tx, automation.id, take.id).expect("place it");
            role_update(tx, born.id, RoleChange { entry_placement_id: Some(Some(taking.id)), ..RoleChange::default() })
                .expect("start there");
            version_add(tx, automation.id).expect("save");
            assert_eq!(parts(tx), UnsavedParts::default(), "nothing since the save");

            role_update(tx, other.id, RoleChange { headcount: Some(3), ..RoleChange::default() }).expect("headcount");
            assert_eq!(parts(tx), UnsavedParts { roles: vec![other.id], whole: false });
            agree(tx);

            placement_add(tx, automation.id, take.id).expect("a placement no round reaches");
            assert_eq!(
                parts(tx),
                UnsavedParts { roles: vec![other.id], whole: true },
                "a placement no round reaches is the whole automation's",
            );
            agree(tx);

            // Moved below the one just placed, so its order really changes.
            placement_move(tx, taking.id, Position::Bottom).expect("the placement written");
            assert_eq!(
                parts(tx),
                UnsavedParts { roles: vec![born.id, other.id], whole: true },
                "the placement is in the round of the role starting there",
            );
            agree(tx);

            discard(tx, automation.id).expect("go back");
            assert_eq!(parts(tx), UnsavedParts::default(), "nothing after a discard");

            run_limit_set(tx, automation.id, Some(3)).expect("another limit");
            assert_eq!(parts(tx), UnsavedParts { roles: vec![], whole: true });
            version_add(tx, automation.id).expect("save");

            role_delete(tx, other.id).expect("take it off");
            let gone = parts(tx);
            assert!(gone.whole && !gone.roles.contains(&other.id), "a role taken off is the whole's: {gone:?}");
            agree(tx);
        });
    }

    /// **The ranking is the whole automation's to save, not a role's** (`AMB-D-1267`): turning it on or off
    /// and moving a role in it mark the whole and no role, and moving the roles back to the order saved
    /// leaves nothing to save.
    #[test]
    fn the_ranking_is_unsaved_for_the_whole_and_gone_once_put_back() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let parts = |tx: &WriteTx<'_>| unsaved_parts(tx.conn(), automation.id).expect("parts");
            let agree = |tx: &WriteTx<'_>| {
                assert_eq!(parts(tx).any(), unsaved(tx.conn(), automation.id).expect("unsaved"), "{:?}", parts(tx));
            };
            prioritized_set(tx, automation.id, true).expect("rank them");
            assert_eq!(parts(tx), UnsavedParts { roles: vec![], whole: true }, "never saved, the ranking is the whole's");
            agree(tx);

            let alice = role_add(tx, automation.id, NewRole { name: "Alice".into(), ..NewRole::default() }).expect("a role");
            version_add(tx, automation.id).expect("save");
            assert_eq!(parts(tx), UnsavedParts::default(), "nothing since the save");

            role_priority_set(tx, alice.id, 1).expect("Alice to the top");
            assert_eq!(parts(tx), UnsavedParts { roles: vec![], whole: true }, "a new ranking marks no role");
            agree(tx);
            role_priority_set(tx, alice.id, 2).expect("back where it was saved");
            assert_eq!(parts(tx), UnsavedParts::default(), "put back, nothing is left to save");
            agree(tx);

            prioritized_set(tx, automation.id, false).expect("unranked");
            assert_eq!(parts(tx), UnsavedParts { roles: vec![], whole: true }, "turned off is the whole's");
            agree(tx);
            prioritized_set(tx, automation.id, true).expect("ranked again");
            assert_eq!(parts(tx), UnsavedParts::default());
        });
    }

    /// **The run limit is part of the draft and of a saved version** (`AMB-D-1145`): none at birth, from 1
    /// to the cap or none, the draft reads as changed once it moves away from the saved one, and going
    /// back to the saved version puts it back.
    #[test]
    fn the_run_limit_is_saved_with_the_version_and_held_to_its_range() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            assert_eq!(automation.run_limit, None, "no limit at birth");
            for wrong in [0, MAX_RUN_LIMIT + 1] {
                assert!(
                    matches!(run_limit_set(tx, automation.id, Some(wrong)), Err(Error::Invalid(_))),
                    "a run limit of {wrong}",
                );
            }
            assert_eq!(live_automation(tx, automation.id).expect("read").run_limit, None, "nothing written");

            let set = run_limit_set(tx, automation.id, Some(4)).expect("set it");
            assert_eq!(set.run_limit, Some(4));
            assert_eq!(live_automation(tx, automation.id).expect("read").run_limit, Some(4));
            let saved = version_add(tx, automation.id).expect("save");
            assert_eq!(saved.run_limit, Some(4), "saved with the version");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "nothing changed since");

            run_limit_set(tx, automation.id, None).expect("no limit");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the run limit is part of the version");
            discard(tx, automation.id).expect("go back to the saved version");
            assert_eq!(live_automation(tx, automation.id).expect("read").run_limit, Some(4), "put back");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"));

            let most = run_limit_set(tx, automation.id, Some(MAX_RUN_LIMIT)).expect("the most");
            assert_eq!(most.run_limit, Some(MAX_RUN_LIMIT));
        });
    }

    /// **The roles are unranked at birth, and ranked from 1 with no number shared** (`AMB-D-1267`).
    /// Turned on for the first time, the ranking is the order the roles are defined in; turned off and on
    /// again, it is the one it left. A role added goes to the bottom, and one deleted closes the gap. The
    /// ranking and whether it is on are saved with the version and put back by a discard, with or without
    /// a run limit.
    #[test]
    fn the_roles_are_ranked_from_one_with_no_number_shared_and_saved_with_the_version() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let ranking = |tx: &WriteTx<'_>| -> Vec<(String, Option<u32>)> {
                read::automation_roles_of(tx.conn(), automation.id)
                    .expect("roles")
                    .into_iter()
                    .map(|r| (r.name, r.priority))
                    .collect()
            };
            let named = |pairs: &[(&str, Option<u32>)]| -> Vec<(String, Option<u32>)> {
                pairs.iter().map(|(n, p)| ((*n).to_string(), *p)).collect()
            };
            let born = read::automation_roles_of(tx.conn(), automation.id).expect("roles")[0].clone();
            assert!(!automation.prioritized, "unranked at birth");
            let alice = role_add(tx, automation.id, NewRole { name: "Alice".into(), ..NewRole::default() }).expect("a role");
            let bob = role_add(tx, automation.id, NewRole { name: "Bob".into(), ..NewRole::default() }).expect("a role");
            assert_eq!(ranking(tx), named(&[("1件やりきるの係", None), ("Alice", None), ("Bob", None)]), "none numbered");
            assert_eq!(automation.run_limit, None, "with no run limit");

            let on = prioritized_set(tx, automation.id, true).expect("rank them");
            assert!(on.prioritized);
            assert_eq!(
                ranking(tx),
                named(&[("1件やりきるの係", Some(1)), ("Alice", Some(2)), ("Bob", Some(3))]),
                "numbered in the order they are defined in"
            );
            let moved = role_priority_set(tx, bob.id, 1).expect("Bob to the top");
            let names: Vec<&str> = moved.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, ["Bob", "1件やりきるの係", "Alice"], "answered in the new ranking");
            assert_eq!(
                ranking(tx),
                named(&[("1件やりきるの係", Some(2)), ("Alice", Some(3)), ("Bob", Some(1))]),
                "the ones between move down one"
            );
            for wrong in [0, 4] {
                assert!(matches!(role_priority_set(tx, alice.id, wrong), Err(Error::Invalid(_))), "ranked {wrong}");
            }
            role_priority_set(tx, bob.id, 1).expect("already there");
            assert_eq!(ranking(tx)[2].1, Some(1), "nothing moved");

            prioritized_set(tx, automation.id, false).expect("unranked");
            assert_eq!(ranking(tx)[2].1, Some(1), "the numbers stay while it is off");
            prioritized_set(tx, automation.id, true).expect("ranked again");
            assert_eq!(
                ranking(tx),
                named(&[("1件やりきるの係", Some(2)), ("Alice", Some(3)), ("Bob", Some(1))]),
                "turned on again, it finds the ranking it left"
            );

            let carol = role_add(tx, automation.id, NewRole { name: "Carol".into(), ..NewRole::default() }).expect("a role");
            assert_eq!(carol.priority, Some(4), "added at the bottom");
            role_delete(tx, born.id).expect("delete one");
            assert_eq!(
                ranking(tx),
                named(&[("Alice", Some(2)), ("Bob", Some(1)), ("Carol", Some(3))]),
                "the gap is closed"
            );

            for wrong in [
                vec![alice.id, bob.id],
                vec![alice.id, bob.id, carol.id, carol.id],
                vec![alice.id, bob.id, born.id],
            ] {
                assert!(
                    matches!(priority_order_set(tx, automation.id, &wrong), Err(Error::Invalid(_))),
                    "{wrong:?}"
                );
            }
            let order = priority_order_set(tx, automation.id, &[carol.id, alice.id, bob.id]).expect("reorder");
            let names: Vec<&str> = order.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, ["Carol", "Alice", "Bob"]);
            assert_eq!(ranking(tx), named(&[("Alice", Some(2)), ("Bob", Some(3)), ("Carol", Some(1))]));

            let saved = version_add(tx, automation.id).expect("save");
            assert!(saved.prioritized, "saved with the version");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "nothing changed since");
            role_priority_set(tx, bob.id, 1).expect("Bob to the top");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the ranking is part of the version");
            prioritized_set(tx, automation.id, false).expect("unranked");
            discard(tx, automation.id).expect("go back to the saved version");
            assert!(live_automation(tx, automation.id).expect("read").prioritized, "put back on");
            assert_eq!(ranking(tx), named(&[("Alice", Some(2)), ("Bob", Some(3)), ("Carol", Some(1))]), "put back");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"));
        });
    }

    /// **Turning the ranking on is something to save** on an automation nobody has saved, and a version
    /// saved before rankings existed reads as unranked and the same as its unnumbered roles.
    #[test]
    fn a_ranking_is_unsaved_until_saved_and_an_older_version_reads_as_unranked() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "the born role alone");
            prioritized_set(tx, automation.id, true).expect("rank them");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the ranking is to save");
            prioritized_set(tx, automation.id, false).expect("unranked");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the born role holds a number now");

            let other = add(tx, automation.project_id, NewAutomation { name: "もう一つ".into(), ..Default::default() })
                .expect("add automation");
            let saved = version_add(tx, other.id).expect("save");
            let older: serde_json::Value = serde_json::from_str(&saved.roles).expect("json");
            assert!(
                older.as_array().expect("roles").iter().all(|r| !r.as_object().expect("a role").contains_key("priority")),
                "a role with no number is written without the key"
            );
            let picture = Picture::saved(&AutomationVersion { roles: older.to_string(), ..saved.clone() }).expect("read");
            assert!(!picture.prioritized() && picture.roles().iter().all(|r| r.priority.is_none()));
            assert!(!unsaved(tx.conn(), other.id).expect("unsaved"), "the same as its unnumbered roles");
        });
    }

    /// **A role starts by a task at birth, and how it starts is set and kept** (`AMB-D-1127`). Changing it
    /// takes away where the role starts, unless the same change names one, and leaves what is placed on
    /// the picture (`AMB-D-1142`). The draft reads as changed once it moves away from the saved version's.
    #[test]
    fn a_role_starts_by_a_task_at_birth_and_keeps_how_it_is_set_to_start() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let born = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            assert_eq!(born.starts_by, RoleStart::Task, "born starting by a task");
            let take = automation_builtin::action(tx, "take_task").expect("the built-in's action");
            let taking = placement_add(tx, automation.id, take.id).expect("place it");
            let entry = Some(Some(taking.id));
            role_update(tx, born.id, RoleChange { entry_placement_id: entry, ..RoleChange::default() })
                .expect("start there");
            version_add(tx, automation.id).expect("save");

            let same = RoleChange { starts_by: Some(RoleStart::Task), ..RoleChange::default() };
            let kept = role_update(tx, born.id, same).expect("the way it already starts");
            assert_eq!(kept.entry_placement_id, Some(taking.id), "nothing changed, so the start is kept");

            let switched = RoleChange { starts_by: Some(RoleStart::Trigger), ..RoleChange::default() };
            let switched = role_update(tx, born.id, switched).expect("start by a trigger");
            assert_eq!(switched.starts_by, RoleStart::Trigger);
            assert_eq!(switched.entry_placement_id, None, "where it started is taken away");
            assert!(
                read::automation_placement(tx.conn(), taking.id).expect("read").is_some(),
                "what was placed stays on the picture"
            );
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "how it starts is part of the version");

            let both = RoleChange {
                starts_by: Some(RoleStart::Task),
                entry_placement_id: entry,
                ..RoleChange::default()
            };
            let back = role_update(tx, born.id, both).expect("back, with a start named");
            assert_eq!((back.starts_by, back.entry_placement_id), (RoleStart::Task, Some(taking.id)));

            let filing = NewRole { name: "起票係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() };
            let filing = role_add(tx, automation.id, filing).expect("a role a trigger starts");
            assert_eq!(live_role(tx, filing.id).expect("read").starts_by, RoleStart::Trigger);
            let renamed = role_update(tx, filing.id, RoleChange { name: Some("さくら".into()), ..RoleChange::default() })
                .expect("rename");
            assert_eq!(renamed.starts_by, RoleStart::Trigger, "left out, it is kept");
        });
    }

    /// **A role a trigger starts is no place to file a failed round to** (`AMB-D-1142`): it takes no
    /// task, so the task filed would never be worked. Neither choosing it nor turning the role it is filed
    /// to into one is let through.
    #[test]
    fn a_failed_round_is_not_filed_to_a_role_a_trigger_starts() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let filing = NewRole { name: "起票係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() };
            let filing = role_add(tx, automation.id, filing).expect("a role a trigger starts");
            let to = Some(Some(FailuresTo::Role { role_id: filing.id }));
            let refused = update(tx, automation.id, None, None, None, to, None).expect_err("takes no task");
            assert!(matches!(refused, Error::Invalid(_)), "{refused}");
            assert!(refused.to_string().contains("starts its round by a trigger"), "{refused}");

            let born = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            let to = Some(Some(FailuresTo::Role { role_id: born.id }));
            update(tx, automation.id, None, None, None, to, None).expect("to the role born with it");
            let switched = RoleChange { starts_by: Some(RoleStart::Trigger), ..RoleChange::default() };
            let refused = role_update(tx, born.id, switched).expect_err("failed rounds are filed to it");
            assert!(matches!(refused, Error::Invalid(_)), "{refused}");
            assert_eq!(live_role(tx, born.id).expect("read").starts_by, RoleStart::Task, "left as it was");
        });
    }

    /// **A role takes its tasks by priority at birth, and the order it takes them in is set and kept.**
    /// Leaving it out keeps what is there; a saved version keeps it, and the draft reads as changed once
    /// it moves away from the version's. The one role an automation is born with and given another order
    /// is something to save.
    #[test]
    fn a_role_takes_by_priority_at_birth_and_keeps_the_order_it_is_given() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let born = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            assert_eq!(born.take_order, TakeOrder::Priority, "born taking by priority");
            role_update(tx, born.id, RoleChange { take_order: Some(TakeOrder::Due), ..RoleChange::default() })
                .expect("by due date");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "another order is something to save");

            for order in TakeOrder::ALL {
                let role =
                    role_add(tx, automation.id, NewRole { name: "さくら".into(), take_order: Some(order), ..NewRole::default() })
                        .expect("a role");
                assert_eq!(live_role(tx, role.id).expect("read").take_order, order);
            }

            let role = role_add(tx, automation.id, NewRole { name: "山田".into(), ..NewRole::default() }).expect("a role");
            assert_eq!(role.take_order, TakeOrder::Priority, "left out, by priority");
            role_update(tx, role.id, RoleChange { take_order: Some(TakeOrder::Order), ..RoleChange::default() })
                .expect("by hand");
            let renamed = role_update(tx, role.id, RoleChange { name: Some("佐藤".into()), ..RoleChange::default() })
                .expect("rename");
            assert_eq!(renamed.take_order, TakeOrder::Order, "left out, it is kept");

            let saved = version_add(tx, automation.id).expect("save");
            let roles: Vec<AutomationRole> = serde_json::from_str(&saved.roles).expect("roles");
            assert_eq!(roles.iter().find(|r| r.id == role.id).map(|r| r.take_order), Some(TakeOrder::Order));
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"), "nothing changed since");
            role_update(tx, role.id, RoleChange { take_order: Some(TakeOrder::Created), ..RoleChange::default() })
                .expect("change it");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "the order is part of the version");
        });
    }

    /// **The one trigger an automation has**, or `None` for none — [`trigger_set`] leaves it no more.
    fn only(automation: Automation) -> Option<AutomationTrigger> {
        assert!(automation.triggers.len() <= 1, "more than one trigger: {:?}", automation.triggers);
        automation.triggers.into_iter().next()
    }

    /// **What a fixed trigger hands on is checked as it is written** (`AMB-D-1133`, `AMB-D-1142`): its
    /// data is kept trimmed where it is JSON of at most 64 KiB and refused otherwise, blank data is none,
    /// and its files are kept where each is named by its full path, a blank one left out — none of them
    /// read. Its key is kept trimmed (`AMB-D-1137`), whichever role it is aimed at. A blank title is let
    /// be where the trigger is aimed at a role started by a trigger, and refused where it is aimed at a
    /// role started by a task or at no role, each of which files a task.
    #[test]
    fn what_a_fixed_trigger_hands_on_is_checked_as_it_is_written() {
        let handing = |role_id: Option<i64>, title: &str, data: &str, files: &[&str]| NewTrigger {
            name: String::new(),
            role_id,
            when: TriggerWhen::Every { minutes: 60 },
            condition: None,
            script: None,
            task: NewTriggerTask::Fixed {
                title: title.into(),
                notes: String::new(),
                data: data.into(),
                files: files.iter().map(|f| f.to_string()).collect(),
                key: " issue-123 ".into(),
            },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
        };
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let by_trigger = role_add(
                tx,
                automation.id,
                NewRole { name: "起票係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() },
            )
            .expect("a role started by a trigger");
            let by_task = role_add(tx, automation.id, NewRole { name: "実装係".into(), ..NewRole::default() })
                .expect("a role started by a task");
            let brief = std::env::temp_dir().join("brief.md").to_string_lossy().into_owned();

            let written = trigger_add(
                tx,
                automation.id,
                handing(Some(by_trigger.id), "  ", " {\"stage\": 5, \"bpm\": 140} ", &[brief.as_str(), "  "]),
            )
            .expect("a blank title, aimed at a role started by a trigger");
            let read_back = read::automation_trigger(tx.conn(), written.id).expect("read").expect("kept");
            assert_eq!(
                read_back.task,
                TriggerTask::Fixed {
                    title: String::new(),
                    notes: String::new(),
                    data: Some(r#"{"stage": 5, "bpm": 140}"#.into()),
                    files: vec![brief.clone()],
                    key: Some("issue-123".into()),
                },
            );
            assert_eq!(read_back, written);

            let blank = trigger_add(tx, automation.id, handing(Some(by_task.id), "見る", "  ", &[])).expect("no data");
            assert_eq!(
                blank.task,
                TriggerTask::Fixed {
                    title: "見る".into(),
                    notes: String::new(),
                    data: None,
                    files: Vec::new(),
                    key: Some("issue-123".into()),
                },
            );

            let over = format!("\"{}\"", "a".repeat(MAX_TRIGGER_DATA_BYTES));
            let at_most = format!("\"{}\"", "a".repeat(MAX_TRIGGER_DATA_BYTES - 2));
            trigger_add(tx, automation.id, handing(Some(by_trigger.id), "", &at_most, &[])).expect("64 KiB is let be");
            for (wrong, why) in [
                (handing(Some(by_task.id), " ", "", &[]), "a blank title for a role started by a task"),
                (handing(None, "", "", &[]), "a blank title for no role"),
                (handing(Some(by_trigger.id), "", "{stage: 5}", &[]), "data that is not JSON"),
                (handing(Some(by_trigger.id), "", &over, &[]), "data over 64 KiB"),
                (handing(Some(by_trigger.id), "", "", &["brief.md"]), "a file not named by its full path"),
            ] {
                let refused = trigger_add(tx, automation.id, wrong);
                assert!(matches!(refused, Err(Error::Invalid(_))), "{why} is refused: {refused:?}");
            }
        });
    }

    /// **The folder the task a trigger files is worked in is written with it** (`AMB-D-1284`) — one
    /// linked to the project, refused where it is not. None chosen is let be while the project has no
    /// folder or one, and is kept as none; with several it is refused, saying how many, by every way a
    /// trigger is written. Aimed at a role started by a trigger, which files no task, a folder is refused
    /// and none is needed.
    #[test]
    fn a_trigger_writes_the_folder_of_its_task() {
        use crate::ops::test_support::link_folders;
        let at = |at_binding_id: Option<i64>| NewTrigger { at_binding_id, ..hourly_trigger("受信箱を見る") };
        let unchosen = |refused: Error, why: &str| {
            assert_eq!(refused.error_code(), ErrorCode::InvalidTriggerFolderUnchosen, "{why}: {refused}");
            let named: Vec<(&str, &str)> = refused.fields().expect("its values").iter().collect();
            assert_eq!(named, vec![("count", "2")], "{why}");
        };
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let project = automation.project_id;
            trigger_add(tx, automation.id, at(None)).expect("no folder to choose from");
            link_folders(tx, project, &["/work/here"]);
            let trigger = trigger_add(tx, automation.id, at(None)).expect("the one folder");
            assert_eq!(trigger.at_binding_id, None, "none chosen is kept as none");

            let folders = link_folders(tx, project, &["/work/here", "/work/there"]);
            unchosen(trigger_add(tx, automation.id, at(None)).expect_err("several"), "add");
            unchosen(trigger_update(tx, trigger.id, at(None)).expect_err("several"), "update");
            unchosen(trigger_drafted(tx.conn(), automation.id, at(None)).expect_err("several"), "drafted");
            unchosen(trigger_set(tx, automation.id, Some(at(None))).expect_err("several"), "set");

            let chosen = trigger_update(tx, trigger.id, at(Some(folders[1]))).expect("one chosen");
            assert_eq!(chosen.at_binding_id, Some(folders[1]));
            assert_eq!(read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("kept"), chosen);
            let unknown = trigger_update(tx, trigger.id, at(Some(folders[1] + 1000))).expect_err("not linked");
            assert_eq!(unknown.error_code(), ErrorCode::InvalidTriggerFolderUnknown, "{unknown}");

            let by_trigger = role_add(
                tx,
                automation.id,
                NewRole { name: "起票係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() },
            )
            .expect("a role started by a trigger");
            let aimed = |at_binding_id| NewTrigger { role_id: Some(by_trigger.id), ..at(at_binding_id) };
            let refused = trigger_add(tx, automation.id, aimed(Some(folders[0])));
            assert!(matches!(refused, Err(Error::Invalid(_))), "no task is filed: {refused:?}");
            trigger_add(tx, automation.id, aimed(None)).expect("no folder for a task that is not filed");
        });
    }

    /// **The classification and the priority of the task a trigger files are written with it**
    /// (`AMB-D-1136`, `AMB-D-1142`) — by [`trigger_set`], [`trigger_add`], [`trigger_update`] and
    /// [`trigger_drafted`] alike, aimed at a role started by a task or at no role. An axis the project
    /// requires left with no value is refused naming it, the time axis's value for today counting as
    /// given; a value of another project, one of an axis for decisions only, two of one axis and a
    /// closed one are refused, but a closed one the trigger already names stays. Aimed at a role started
    /// by a trigger, which files no task, either is refused. Taking the trigger away, or the value, takes
    /// its rows with it; moving the value's tasks moves them.
    #[test]
    fn a_trigger_writes_the_classification_and_priority_of_its_task() {
        use crate::model::{DimensionAppliesTo, DimensionRole, Priority};
        use crate::ops::dimension::{self, NewDimension};
        let classified = |role_id: Option<i64>, values: &[i64], priority: Option<Priority>| NewTrigger {
            role_id,
            values: values.to_vec(),
            priority,
            ..hourly_trigger("ボス戦の曲")
        };
        let empty = |refused: Result<AutomationTrigger>, axis: &str| {
            let refused = refused.expect_err("an axis left empty");
            assert_eq!(refused.error_code(), ErrorCode::InvalidTriggerAxisEmpty, "{refused}");
            let named: Vec<(&str, &str)> = refused.fields().expect("its values").iter().collect();
            assert_eq!(named, vec![("axis", axis)]);
        };
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let project = automation.project_id;
            let named = |name: &str| NewDimension { name: name.into(), ..Default::default() };
            let require = |tx: &WriteTx<'_>, axis: i64| {
                dimension::update(tx, axis, None, None, None, None, None, None, Some(true), None, None, None)
                    .expect("required");
            };
            let product = dimension::add(tx, project, named("プロダクト")).expect("an axis");
            let game = dimension::value_add(tx, product.id, "サンプルゲーム", None).expect("a value");
            let tool = dimension::value_add(tx, product.id, "ツール", None).expect("a value");
            let theme = dimension::add(tx, project, named("テーマ")).expect("an axis");
            let sound = dimension::value_add(tx, theme.id, "音", None).expect("a value");
            let screen = dimension::value_add(tx, theme.id, "画面", None).expect("a value");
            let closable = NewDimension { role: DimensionRole::Closable, ..named("作業種別") };
            let kind = dimension::add(tx, project, closable).expect("an axis");
            let build = dimension::value_add(tx, kind.id, "実装", None).expect("a value");
            let research = dimension::value_add(tx, kind.id, "調査", None).expect("a value");
            require(tx, product.id);
            require(tx, theme.id);
            let by_trigger = role_add(
                tx,
                automation.id,
                NewRole { name: "起票係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() },
            )
            .expect("a role started by a trigger");

            empty(trigger_add(tx, automation.id, classified(None, &[game.id], None)), "テーマ");
            empty(trigger_drafted(tx.conn(), automation.id, classified(None, &[], None)), "プロダクト");
            let refused = trigger_set(tx, automation.id, Some(classified(None, &[sound.id], None)));
            assert_eq!(refused.expect_err("an axis left empty").error_code(), ErrorCode::InvalidTriggerAxisEmpty);
            assert!(read::automation_triggers_of(tx.conn(), automation.id).expect("read").is_empty(), "nothing written");

            let medium = Some(Priority::Medium);
            let drafted = trigger_drafted(tx.conn(), automation.id, classified(None, &[game.id, sound.id], medium))
                .expect("a draft");
            assert_eq!(drafted.values.iter().map(|v| v.value_id).collect::<Vec<_>>(), vec![game.id, sound.id]);
            assert_eq!(drafted.priority, medium);
            let written = trigger_add(tx, automation.id, classified(None, &[game.id, sound.id], medium)).expect("both");
            let read_back = read::automation_trigger(tx.conn(), written.id).expect("read").expect("kept");
            assert_eq!(read_back, written);
            assert_eq!(read_back.priority, medium);
            assert_eq!(
                read_back.values.iter().map(|v| (v.dimension_id, v.value_id)).collect::<Vec<_>>(),
                vec![(product.id, game.id), (theme.id, sound.id)],
            );
            let set = only(
                trigger_set(tx, automation.id, Some(classified(None, &[tool.id, screen.id], None))).expect("set"),
            )
            .expect("one");
            assert_eq!(set.values.iter().map(|v| v.value_id).collect::<Vec<_>>(), vec![tool.id, screen.id]);
            assert_eq!(set.priority, None);
            assert!(read::automation_trigger(tx.conn(), written.id).expect("read").is_none(), "the other is gone");

            let high = Some(Priority::High);
            let updated =
                trigger_update(tx, set.id, classified(None, &[tool.id, sound.id, build.id], high)).expect("update");
            assert_eq!(updated.values.iter().map(|v| v.value_id).collect::<Vec<_>>(), vec![tool.id, sound.id, build.id]);
            assert_eq!(updated.values[0].id, set.values[0].id, "a value it already names keeps its row");
            assert_eq!(read::automation_trigger(tx.conn(), set.id).expect("read").expect("kept"), updated);
            empty(trigger_update(tx, set.id, classified(None, &[tool.id], None)), "テーマ");

            let other = mk_project(tx, "other");
            let elsewhere = dimension::add(tx, other, named("テーマ")).expect("an axis");
            let theirs = dimension::value_add(tx, elsewhere.id, "音", None).expect("a value");
            let decisions = NewDimension { applies_to: DimensionAppliesTo::Decision, ..named("論点") };
            let decisions = dimension::add(tx, project, decisions).expect("an axis");
            let point = dimension::value_add(tx, decisions.id, "設計", None).expect("a value");
            dimension::value_set_closed(tx, research.id, true).expect("close it");
            for (values, why) in [
                (vec![tool.id, sound.id, theirs.id], "another project's value"),
                (vec![tool.id, sound.id, point.id], "an axis for decisions only"),
                (vec![tool.id, sound.id, screen.id], "two values of one axis"),
                (vec![tool.id, sound.id, research.id], "a closed value"),
            ] {
                let refused = trigger_update(tx, set.id, classified(None, &values, None));
                assert!(refused.is_err(), "{why} is refused");
            }
            dimension::value_set_closed(tx, build.id, true).expect("close it");
            trigger_update(tx, set.id, classified(None, &[tool.id, sound.id, build.id], None))
                .expect("a closed value it already names stays");

            let aimed = Some(by_trigger.id);
            for wrong in [classified(aimed, &[tool.id], None), classified(aimed, &[], medium)] {
                let refused = trigger_add(tx, automation.id, wrong);
                assert!(matches!(refused, Err(Error::Invalid(_))), "no task is filed: {refused:?}");
            }
            trigger_add(tx, automation.id, NewTrigger { role_id: Some(by_trigger.id), ..hourly_trigger("") })
                .expect("nothing to give a task that is not filed");

            let values_of = |tx: &WriteTx<'_>| -> Vec<i64> {
                read::automation_trigger_values_of(tx.conn(), set.id).expect("read").iter().map(|v| v.value_id).collect()
            };
            dimension::value_delete(tx, sound.id, Some(screen.id)).expect("move what is on it");
            assert_eq!(values_of(tx), vec![tool.id, screen.id, build.id], "moved where the tasks move");
            dimension::delete(tx, kind.id).expect("the axis goes");
            assert_eq!(values_of(tx), vec![tool.id, screen.id], "and its value with it");
            trigger_delete(tx, set.id).expect("taken away");
            assert!(values_of(tx).is_empty(), "its rows go with it");
        });
    }

    /// **A trigger's classification counts the time axis's value for today as given** (`AMB-D-1129`'s
    /// count) — a required time axis with a value whose period holds today is not refused.
    #[test]
    fn a_trigger_counts_todays_time_axis_value_as_given() {
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let today = crate::time::today();
            let time =
                NewDimension { name: "スプリント".into(), role: crate::model::DimensionRole::TimeAxis, ..Default::default() };
            let axis = dimension::add(tx, automation.project_id, time).expect("a time axis");
            let week = dimension::value_add(tx, axis.id, "今週", None).expect("a value");
            dimension::value_set_dates(tx, week.id, Some(today), None).expect("a period holding today");
            dimension::update(tx, axis.id, None, None, None, None, None, None, Some(true), None, None, None)
                .expect("required");
            trigger_add(tx, automation.id, hourly_trigger("見る")).expect("today's value is given");
        });
    }

    /// **A trigger is written, counted from the write, and taken away** — an `every`, an `idle`, a
    /// `tasks` or a `script`, with or without a condition or a script. A wait under a minute, a task with
    /// no title, a condition whose filter does not read or names a project, one below 0, a `tasks` with
    /// no condition, a `script` with no script, a program not named by its full path, a timeout out of
    /// range and an automation kept for export only are refused; taking away one that is not there
    /// writes nothing. What the task says may be read from a file or written by a program, each named
    /// by its full path, which neither is read nor run here.
    #[test]
    fn a_trigger_is_written_and_taken_away() {
        let hourly = |title: &str| NewTrigger {
            name: String::new(),
            role_id: None,
            when: TriggerWhen::Every { minutes: 60 },
            condition: None,
            script: None,
            task: NewTriggerTask::Fixed { title: title.into(), notes: "メモ".into(), data: String::new(), files: Vec::new(), key: String::new() },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
        };
        with_tx(|tx| {
            let automation = mk_automation(tx);
            assert!(automation.triggers.is_empty(), "born with none");
            let untouched = trigger_set(tx, automation.id, None).expect("nothing to take away");
            assert_eq!(untouched.updated_at, automation.updated_at, "and nothing is written");

            let before = Timestamp::now();
            let set = trigger_set(tx, automation.id, Some(hourly("  受信箱を見る "))).expect("write one");
            let trigger = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(trigger.task, TriggerTask::Fixed { title: "受信箱を見る".into(), notes: "メモ".into(), data: None, files: Vec::new(), key: None });
            assert_eq!(trigger.when, TriggerWhen::Every { minutes: 60 });
            assert!(trigger.next_at > before, "the first is counted from the write, not due at once");
            assert!(trigger.enabled, "written to be asked");
            assert_eq!(trigger.last_filed_at, None, "nothing filed yet");
            assert_eq!(only(set).map(|t| t.task), Some(trigger.task.clone()));

            let zero = NewTrigger { when: TriggerWhen::Every { minutes: 0 }, ..hourly("見る") };
            for wrong in [zero, hourly("   ")] {
                let refused = trigger_set(tx, automation.id, Some(wrong.clone()));
                assert!(matches!(refused, Err(Error::Invalid(_))), "{wrong:?} is refused");
            }
            assert_eq!(only(live_automation(tx, automation.id).expect("read")).map(|t| t.task), Some(trigger.task));

            let idle = NewTrigger { when: TriggerWhen::Idle, ..hourly("見る") };
            let set = trigger_set(tx, automation.id, Some(idle)).expect("an idle one");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(read_back.when, TriggerWhen::Idle, "kept with no minutes");
            assert_ne!(read_back.id, trigger.id, "the one written stands in place of the one before");
            assert_eq!(only(set), Some(read_back));

            let below = |filter: &str, below: u32| Some(TriggerCondition { filter: filter.into(), role_id: None, below });
            let counted = NewTrigger { condition: below(" status:todo,in_progress ", 3), ..hourly("見る") };
            let set = trigger_set(tx, automation.id, Some(counted)).expect("an every with a condition");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(read_back.condition, below("status:todo,in_progress", 3), "kept trimmed");
            assert_eq!(only(set), Some(read_back));
            let alone = NewTrigger { when: TriggerWhen::Tasks, condition: below("", 1), ..hourly("見る") };
            let set = trigger_set(tx, automation.id, Some(alone)).expect("a condition alone, over every task");
            assert_eq!(only(set).map(|t| (t.when, t.condition)), Some((TriggerWhen::Tasks, below("", 1))));

            for wrong in [
                NewTrigger { condition: below("status:nope", 3), ..hourly("見る") },
                NewTrigger { condition: below("project:1", 3), ..hourly("見る") },
                NewTrigger { condition: below("status:todo", 0), ..hourly("見る") },
                NewTrigger { when: TriggerWhen::Tasks, ..hourly("見る") },
            ] {
                let refused = trigger_set(tx, automation.id, Some(wrong.clone()));
                assert!(refused.is_err(), "{wrong:?} is refused");
            }
            assert_eq!(only(live_automation(tx, automation.id).expect("read")).map(|t| t.when), Some(TriggerWhen::Tasks));

            let program = |program: &str, timeout_minutes: Option<i64>| {
                Some(NewScript { program: program.into(), args: vec!["--quiet".into()], timeout_minutes })
            };
            let judge = a_program();
            let asked = NewTrigger { when: TriggerWhen::Script, script: program(&judge, None), ..hourly("見る") };
            let set = trigger_set(tx, automation.id, Some(asked)).expect("a script alone");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(read_back.when, TriggerWhen::Script);
            assert_eq!(
                read_back.script,
                Some(StepScript {
                    program: judge.clone(),
                    args: vec!["--quiet".into()],
                    timeout_minutes: DEFAULT_SCRIPT_TIMEOUT_MINUTES,
                }),
                "kept with the timeout it is given unless written"
            );
            assert_eq!(only(set), Some(read_back));
            let laid = NewTrigger { script: program(&judge, Some(5)), ..hourly("見る") };
            let set = trigger_set(tx, automation.id, Some(laid)).expect("an every with a script");
            assert_eq!(only(set).and_then(|t| t.script).map(|s| s.timeout_minutes), Some(5));

            for wrong in [
                NewTrigger { when: TriggerWhen::Script, ..hourly("見る") },
                NewTrigger { script: program("judge", None), ..hourly("見る") },
                NewTrigger { script: program(&judge, Some(0)), ..hourly("見る") },
                NewTrigger { script: program(&judge, Some(MAX_SCRIPT_TIMEOUT_MINUTES + 1)), ..hourly("見る") },
            ] {
                let refused = trigger_set(tx, automation.id, Some(wrong.clone()));
                assert!(matches!(refused, Err(Error::Invalid(_))), "{wrong:?} is refused");
            }

            // Not there yet, and never read here.
            let path = std::env::temp_dir().join("trigger-task.md").to_string_lossy().into_owned();
            let from_file = NewTrigger { task: NewTriggerTask::File { path: path.clone() }, ..hourly("") };
            let set = trigger_set(tx, automation.id, Some(from_file)).expect("a task read from a file");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(read_back.task, TriggerTask::File { path });
            assert_eq!(only(set), Some(read_back));
            let written = NewTriggerTask::Script(NewScript { program: judge.clone(), args: Vec::new(), timeout_minutes: None });
            let set = trigger_set(tx, automation.id, Some(NewTrigger { task: written, ..hourly("") }))
                .expect("a task a program writes");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(
                read_back.task,
                TriggerTask::Script {
                    script: StepScript { program: judge.clone(), args: Vec::new(), timeout_minutes: DEFAULT_SCRIPT_TIMEOUT_MINUTES },
                },
                "kept with the timeout it is given unless written"
            );
            assert_eq!(only(set), Some(read_back));

            for task in [
                NewTriggerTask::File { path: "trigger-task.md".into() },
                NewTriggerTask::Script(NewScript { program: "write-task".into(), args: Vec::new(), timeout_minutes: None }),
                NewTriggerTask::Script(NewScript { program: judge.clone(), args: Vec::new(), timeout_minutes: Some(0) }),
                // What its script writes, on a trigger that asks none.
                NewTriggerTask::Asked,
            ] {
                let wrong = NewTrigger { task, ..hourly("") };
                let refused = trigger_set(tx, automation.id, Some(wrong.clone()));
                assert!(matches!(refused, Err(Error::Invalid(_))), "{wrong:?} is refused");
            }
            let asking = NewTrigger { script: program(&judge, None), task: NewTriggerTask::Asked, ..hourly("") };
            let set = trigger_set(tx, automation.id, Some(asking)).expect("what the script it asks writes");
            let read_back = only(live_automation(tx, automation.id).expect("read")).expect("kept");
            assert_eq!(read_back.task, TriggerTask::Asked);
            assert_eq!(only(set), Some(read_back));

            let off = trigger_set(tx, automation.id, None).expect("take it away");
            assert!(off.triggers.is_empty());
            assert!(live_automation(tx, automation.id).expect("read").triggers.is_empty());

            let old = Automation { export_only: true, ..off.clone() };
            emit_update(tx, record::automation(&off), record::automation(&old)).expect("mark it");
            let refused = trigger_set(tx, automation.id, Some(hourly("見る")));
            assert!(matches!(refused, Err(Error::Invalid(_))), "nothing starts one kept for export only");
        });
    }

    /// A trigger filing `title` every hour, with no role, condition or script.
    fn hourly_trigger(title: &str) -> NewTrigger {
        NewTrigger {
            name: String::new(),
            role_id: None,
            when: TriggerWhen::Every { minutes: 60 },
            condition: None,
            script: None,
            task: NewTriggerTask::Fixed { title: title.into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
        }
    }

    /// **Triggers are added one at a time, after those already there**, each enabled and counted from
    /// its write, the ones before left as they were. One that does not check out, one under another
    /// automation's role, and any on an automation kept for export only are refused.
    #[test]
    fn a_trigger_is_added_after_the_others() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let first = trigger_add(tx, automation.id, hourly_trigger("受信箱を見る")).expect("the first");
            let second = trigger_add(tx, automation.id, NewTrigger { when: TriggerWhen::Idle, ..hourly_trigger("点検する") })
                .expect("the second");
            assert!(first.enabled && second.enabled, "written to be asked");
            assert!(first.order_key < second.order_key, "the second goes after the first");
            let triggers = live_automation(tx, automation.id).expect("read").triggers;
            assert_eq!(triggers, vec![first.clone(), second], "both kept, in the order they were added");

            let refused = trigger_add(tx, automation.id, hourly_trigger("  "));
            assert!(matches!(refused, Err(Error::Invalid(_))), "a task with no title");
            let born = add(tx, mk_project(tx, "よそ"), NewAutomation { name: "よその".into(), ..Default::default() })
                .expect("another automation");
            let theirs = role_add(tx, born.id, NewRole { name: "よその".into(), ..NewRole::default() }).expect("a role");
            let refused = trigger_add(tx, automation.id, NewTrigger { role_id: Some(theirs.id), ..hourly_trigger("見る") });
            assert!(matches!(refused, Err(Error::Invalid(_))), "another automation's role");
            let refused = trigger_add(tx, automation.id + 1000, hourly_trigger("見る"));
            assert!(matches!(refused, Err(Error::NotFound(_))), "no such automation");
            assert_eq!(live_automation(tx, automation.id).expect("read").triggers.len(), 2, "nothing more written");

            let before = live_automation(tx, automation.id).expect("read");
            let old = Automation { export_only: true, ..before.clone() };
            emit_update(tx, record::automation(&before), record::automation(&old)).expect("mark it");
            let refused = trigger_add(tx, automation.id, hourly_trigger("見る"));
            assert!(matches!(refused, Err(Error::Invalid(_))), "nothing starts one kept for export only");
            let refused = trigger_update(tx, first.id, hourly_trigger("見る"));
            assert!(matches!(refused, Err(Error::Invalid(_))), "nor is one rewritten there");
        });
    }

    /// **A trigger written afresh keeps its id, its place, whether it is enabled and when it last
    /// filed**, and is counted afresh from the write. The other triggers are left as they were, and what
    /// does not check out is refused with nothing written.
    #[test]
    fn a_trigger_is_written_afresh_in_its_place() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() }).expect("a role");
            let first = trigger_add(tx, automation.id, hourly_trigger("受信箱を見る")).expect("the first");
            let second = trigger_add(tx, automation.id, hourly_trigger("点検する")).expect("the second");
            let filed = Timestamp::now();
            let marked = AutomationTrigger { enabled: false, last_filed_at: Some(filed), ..first.clone() };
            emit_update(tx, record::automation_trigger(&first), record::automation_trigger(&marked)).expect("as it stood");

            let written = NewTrigger {
                name: "朝の点検".into(),
                role_id: Some(role.id),
                when: TriggerWhen::Every { minutes: 1440 },
                ..hourly_trigger("毎日の点検")
            };
            let after = trigger_update(tx, first.id, written).expect("write it afresh");
            assert_eq!(after.id, first.id);
            assert_eq!(after.order_key, first.order_key, "in its place");
            assert!(!after.enabled, "still not asked");
            assert_eq!(after.last_filed_at, Some(filed), "when it last filed is kept");
            assert_eq!(after.created_at, first.created_at);
            assert_eq!(after.name, "朝の点検");
            assert_eq!(after.role_id, Some(role.id));
            assert_eq!(after.task, TriggerTask::Fixed { title: "毎日の点検".into(), notes: String::new(), data: None, files: Vec::new(), key: None });
            assert!(after.next_at > first.next_at, "counted afresh from the write");
            let triggers = live_automation(tx, automation.id).expect("read").triggers;
            assert_eq!(triggers, vec![after.clone(), second], "the other left as it was");

            let refused = trigger_update(tx, first.id, NewTrigger { when: TriggerWhen::Tasks, ..hourly_trigger("見る") });
            assert!(matches!(refused, Err(Error::Invalid(_))), "a `tasks` with no condition");
            assert_eq!(read::automation_trigger(tx.conn(), first.id).expect("read"), Some(after));
            let refused = trigger_update(tx, first.id + 1000, hourly_trigger("見る"));
            assert!(matches!(refused, Err(Error::NotFound(_))), "no such trigger");
        });
    }

    /// **A trigger is switched off and on, and taken away, one at a time.** Switched either way, its
    /// `next_at` stays where it was; switching it to what already stands writes nothing. Taking one away
    /// leaves the others.
    #[test]
    fn a_trigger_is_switched_and_taken_away_alone() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let first = trigger_add(tx, automation.id, hourly_trigger("受信箱を見る")).expect("the first");
            let second = trigger_add(tx, automation.id, hourly_trigger("点検する")).expect("the second");

            let same = trigger_set_enabled(tx, first.id, true).expect("already on");
            assert_eq!(same, first, "nothing is written");
            let off = trigger_set_enabled(tx, first.id, false).expect("switch it off");
            assert!(!off.enabled);
            assert_eq!(off.next_at, first.next_at, "not moved while it is off");
            assert_eq!(read::automation_trigger(tx.conn(), first.id).expect("read"), Some(off.clone()));
            let on = trigger_set_enabled(tx, first.id, true).expect("switch it on");
            assert!(on.enabled);
            assert_eq!(on.next_at, first.next_at, "not moved when it is on again");
            assert_eq!(read::automation_trigger(tx.conn(), second.id).expect("read"), Some(second.clone()));

            trigger_delete(tx, first.id).expect("take the first away");
            assert_eq!(live_automation(tx, automation.id).expect("read").triggers, vec![second]);
            assert!(matches!(trigger_delete(tx, first.id), Err(Error::NotFound(_))), "gone already");
            assert!(matches!(trigger_set_enabled(tx, first.id, false), Err(Error::NotFound(_))), "gone already");
        });
    }

    /// **A trigger's next time is skipped by moving its `next_at` alone** (`AMB-D-1276`) — on by one
    /// `every` from where it was, or from `now` where that is still not after it. What it keeps of when it
    /// last started is left, and so are the other triggers. Only an `every` with no script may be
    /// skipped, and only while it is switched on.
    #[test]
    fn a_trigger_skips_its_next_time_by_moving_only_its_next_at() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let first = trigger_add(tx, automation.id, hourly_trigger("受信箱を見る")).expect("the first");
            let second = trigger_add(tx, automation.id, hourly_trigger("点検する")).expect("the second");
            let filed = Timestamp(first.next_at.0 - chrono::Duration::hours(1));
            let marked = AutomationTrigger { last_filed_at: Some(filed), ..first.clone() };
            emit_update(tx, record::automation_trigger(&first), record::automation_trigger(&marked)).expect("as it stood");
            let hour = chrono::Duration::hours(1);

            let early = Timestamp(first.next_at.0 - chrono::Duration::minutes(1));
            let skipped = trigger_skip_next(tx, first.id, early).expect("skip");
            assert_eq!(skipped.next_at, Timestamp(first.next_at.0 + hour), "one `every` on from where it was");
            assert_eq!(skipped.last_filed_at, Some(filed), "it has not started");
            assert_eq!(skipped.last_refused, None);
            assert!(skipped.enabled);
            assert_eq!(read::automation_trigger(tx.conn(), first.id).expect("read"), Some(skipped.clone()));
            assert_eq!(read::automation_trigger(tx.conn(), second.id).expect("read"), Some(second.clone()), "the other left");

            let again = trigger_skip_next(tx, first.id, early).expect("skip the next one too");
            assert_eq!(again.next_at, Timestamp(skipped.next_at.0 + hour), "each skip moves it one time on");

            let late = Timestamp(again.next_at.0 + chrono::Duration::hours(5));
            let caught_up = trigger_skip_next(tx, first.id, late).expect("skip one already due");
            assert_eq!(caught_up.next_at, Timestamp(late.0 + hour), "counted from now where it was long due");

            let condition = TriggerCondition { filter: "status:todo".into(), below: 3, role_id: None };
            let counted = AutomationTrigger { condition: Some(condition), ..second.clone() };
            assert!(counted.starts_on_time(), "a condition on top still starts on time");
            let scripted = AutomationTrigger {
                script: Some(StepScript { program: a_program(), args: Vec::new(), timeout_minutes: 30 }),
                ..second.clone()
            };
            assert!(!scripted.starts_on_time());
            emit_update(tx, record::automation_trigger(&second), record::automation_trigger(&scripted)).expect("give it a script");
            assert!(matches!(trigger_skip_next(tx, second.id, early), Err(Error::Invalid(_))), "an every with a script");
            let idle = trigger_add(tx, automation.id, NewTrigger { when: TriggerWhen::Idle, ..hourly_trigger("見る") })
                .expect("an idle");
            assert!(!idle.starts_on_time());
            assert!(matches!(trigger_skip_next(tx, idle.id, early), Err(Error::Invalid(_))), "an idle");
            assert_eq!(read::automation_trigger(tx.conn(), idle.id).expect("read"), Some(idle), "nothing written");

            let off = trigger_set_enabled(tx, first.id, false).expect("switch it off");
            assert!(matches!(trigger_skip_next(tx, first.id, early), Err(Error::Invalid(_))), "one switched off");
            assert_eq!(read::automation_trigger(tx.conn(), first.id).expect("read"), Some(off));
            assert!(matches!(trigger_skip_next(tx, first.id + 1000, early), Err(Error::NotFound(_))), "no such trigger");
        });
    }

    /// **A role that goes is taken off every trigger that files under it**, the others left with theirs.
    #[test]
    fn a_role_that_goes_is_taken_off_every_trigger() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let going = role_add(tx, automation.id, NewRole { name: "山田".into(), ..NewRole::default() }).expect("a role");
            let staying = role_add(tx, automation.id, NewRole { name: "佐藤".into(), ..NewRole::default() }).expect("a role");
            let under = |role: i64, title: &str| NewTrigger { role_id: Some(role), ..hourly_trigger(title) };
            let a = trigger_add(tx, automation.id, under(going.id, "一つ目")).expect("one");
            let b = trigger_add(tx, automation.id, under(going.id, "二つ目")).expect("two");
            let c = trigger_add(tx, automation.id, under(staying.id, "三つ目")).expect("three");

            role_delete(tx, going.id).expect("take the role away");
            let triggers = live_automation(tx, automation.id).expect("read").triggers;
            let roles: Vec<_> = triggers.iter().map(|t| (t.id, t.role_id)).collect();
            assert_eq!(roles, vec![(a.id, None), (b.id, None), (c.id, Some(staying.id))]);
            assert_eq!(triggers[0].next_at, a.next_at, "each keeps its next_at");
        });
    }

    /// **Where a failed round is filed is set, kept and left unsaid again.** A person or one of the
    /// automation's own roles; a role of another automation, or none at all, is refused, and a new
    /// automation can name only a person, its role having no id until it is made.
    #[test]
    fn where_a_failed_round_is_filed_is_a_person_or_one_of_its_own_roles() {
        use crate::model::FailuresTo;
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let born = add(tx, project, NewAutomation { name: "決めていない".into(), ..Default::default() })
                .expect("add automation");
            assert_eq!(born.failures_to, None, "born with nobody");
            let automation = mk_automation(tx);
            assert_eq!(automation.failures_to, Some(FailuresTo::Human), "named when it is added");

            let role = role_add(tx, automation.id, NewRole { name: "見る".into(), ..NewRole::default() }).expect("a role");
            let to_role = FailuresTo::Role { role_id: role.id };
            let set = update(tx, automation.id, None, None, None, Some(Some(to_role)), None).expect("to the role");
            assert_eq!(set.failures_to, Some(to_role));
            assert_eq!(live_automation(tx, automation.id).expect("read").failures_to, Some(to_role));

            let renamed = update(tx, automation.id, Some("別名"), None, None, None, None).expect("rename");
            assert_eq!(renamed.failures_to, Some(to_role), "left out, it is kept");

            let theirs = role_add(tx, born.id, NewRole { name: "よその".into(), ..NewRole::default() }).expect("a role");
            let refused =
                update(tx, automation.id, None, None, None, Some(Some(FailuresTo::Role { role_id: theirs.id })), None);
            assert!(matches!(refused, Err(Error::Invalid(_))), "another automation's role");
            let refused = update(
                tx,
                automation.id,
                None,
                None,
                None,
                Some(Some(FailuresTo::Role { role_id: theirs.id + 1000 })),
                None,
            );
            assert!(matches!(refused, Err(Error::NotFound(_))), "no such role");
            let refused = add(
                tx,
                project,
                NewAutomation {
                    name: "役割へ".into(),
                    failures_to: Some(FailuresTo::Role { role_id: role.id }),
                    ..Default::default()
                },
            );
            assert!(matches!(refused, Err(Error::Invalid(_))), "a role of another automation is not one of a new one's");
            assert_eq!(live_automation(tx, automation.id).expect("read").failures_to, Some(to_role));

            let cleared = update(tx, automation.id, None, None, None, Some(None), None).expect("leave it unsaid");
            assert_eq!(cleared.failures_to, None);
            assert_eq!(live_automation(tx, automation.id).expect("read").failures_to, None);
        });
    }

    /// **A role failed rounds are filed to lets go of that when it goes** — taken out by hand, thrown away
    /// with the draft, or gone with its automation — and the automation is left with nobody, for the
    /// launch check to refuse. A person named is left alone.
    #[test]
    fn a_role_that_goes_is_no_longer_where_failed_rounds_are_filed() {
        use crate::model::FailuresTo;
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let to = |tx: &WriteTx<'_>, role: i64| {
                let to = Some(Some(FailuresTo::Role { role_id: role }));
                update(tx, automation.id, None, None, None, to, None).expect("to the role");
            };
            let failures_to = |tx: &WriteTx<'_>| live_automation(tx, automation.id).expect("read").failures_to;

            let role = role_add(tx, automation.id, NewRole { name: "見る".into(), ..NewRole::default() }).expect("a role");
            let other = role_add(tx, automation.id, NewRole { name: "直す".into(), ..NewRole::default() }).expect("a role");
            to(tx, role.id);
            role_delete(tx, other.id).expect("take another role out");
            assert_eq!(failures_to(tx), Some(FailuresTo::Role { role_id: role.id }), "another role going leaves it");
            role_delete(tx, role.id).expect("take the role out");
            assert_eq!(failures_to(tx), None);

            update(tx, automation.id, None, None, None, Some(Some(FailuresTo::Human)), None).expect("a person");
            let kept = role_add(tx, automation.id, NewRole { name: "残す".into(), ..NewRole::default() }).expect("a role");
            role_delete(tx, kept.id).expect("take a role out");
            assert_eq!(failures_to(tx), Some(FailuresTo::Human), "a person is left alone");

            version_add(tx, automation.id).expect("save with the role it was born with");
            let added = role_add(tx, automation.id, NewRole { name: "足す".into(), ..NewRole::default() }).expect("a role");
            to(tx, added.id);
            discard(tx, automation.id).expect("throw the draft away");
            assert!(read::automation_role(tx.conn(), added.id).expect("read").is_none());
            assert_eq!(failures_to(tx), None);

            let last = role_add(tx, automation.id, NewRole { name: "最後".into(), ..NewRole::default() }).expect("a role");
            to(tx, last.id);
            delete(tx, automation.id).expect("delete the automation");
            assert!(read::automation(tx.conn(), automation.id).expect("read").is_none());
        });
    }

    /// **A role is defined, changed, reordered and taken out.** Its name, icon, way of working and
    /// default agent and model are its own; a model is named only beside an agent, and the placement it
    /// starts at is one of the same automation's.
    #[test]
    fn a_role_is_defined_changed_reordered_and_taken_out() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "実装");
            let new = NewRole {
                name: " 実装 ".into(),
                headcount: None,
                take_order: None,
                starts_by: None,
                icon: Some("hammer".into()),
                entry_placement_id: Some(placement.id),
                agent: Some("claude-code".into()),
                model: Some("opus".into()),
            };
            let first = role_add(tx, automation.id, new).expect("define a role");
            assert_eq!(first.name, "実装", "the name is trimmed");
            assert_eq!(
                (first.icon.as_deref(), first.entry_placement_id, first.agent.as_deref(), first.model.as_deref()),
                (Some("hammer"), Some(placement.id), Some("claude-code"), Some("opus"))
            );
            let second =
                role_add(tx, automation.id, NewRole { name: "レビュー".into(), ..NewRole::default() }).expect("a bare one");
            let names = |tx: &WriteTx<'_>| -> Vec<String> {
                read::automation_roles_of(tx.conn(), automation.id).expect("read").into_iter().map(|r| r.name).collect()
            };
            assert_eq!(names(tx), ["1件やりきるの係", "実装", "レビュー"], "in the order they are defined in");

            let blank = role_add(tx, automation.id, NewRole { name: " ".into(), ..NewRole::default() });
            assert!(matches!(blank, Err(Error::Invalid(_))), "a role has a name");
            let no_agent = NewRole { name: "x".into(), model: Some("opus".into()), ..NewRole::default() };
            assert!(matches!(role_add(tx, automation.id, no_agent), Err(Error::Invalid(_))), "a model needs an agent");
            let other = add(tx, automation.project_id, NewAutomation { name: "別".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                .expect("another automation");
            let (_, elsewhere) = mk_placed(tx, &other, "よそ");
            let change = RoleChange { entry_placement_id: Some(Some(elsewhere.id)), ..RoleChange::default() };
            assert!(matches!(role_update(tx, second.id, change), Err(Error::Invalid(_))), "another automation's placement");

            let change = RoleChange { name: Some("見る".into()), icon: Some(None), ..RoleChange::default() };
            let renamed = role_update(tx, first.id, change).expect("rename");
            assert_eq!((renamed.name.as_str(), renamed.icon.as_deref()), ("見る", None));
            assert_eq!(renamed.model.as_deref(), Some("opus"), "left out, it is kept");
            let change = RoleChange { model: Some(Some("opus".into())), ..RoleChange::default() };
            assert!(matches!(role_update(tx, second.id, change), Err(Error::Invalid(_))), "no agent to name a model of");
            let change = RoleChange { agent: Some(None), ..RoleChange::default() };
            let cleared = role_update(tx, first.id, change).expect("take the agent away");
            assert_eq!((cleared.agent, cleared.model), (None, None), "the model goes with the agent");

            role_delete(tx, second.id).expect("take it out");
            assert_eq!(names(tx), ["1件やりきるの係", "見る"]);
            assert!(matches!(role_delete(tx, second.id), Err(Error::NotFound(_))));
        });
    }

    /// **Taking a placement off leaves a role that started there starting nowhere**, and deleting the
    /// automation takes its roles with it.
    #[test]
    fn a_role_outlives_its_placement_and_goes_with_its_automation() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "実装");
            let new = NewRole { name: "実装".into(), entry_placement_id: Some(placement.id), ..NewRole::default() };
            let role = role_add(tx, automation.id, new).expect("define a role");

            placement_delete(tx, placement.id).expect("take the placement off");
            let left = read::automation_role(tx.conn(), role.id).expect("read").expect("the role stays");
            assert_eq!(left.entry_placement_id, None);

            delete(tx, automation.id).expect("delete the automation");
            assert!(read::automation_role(tx.conn(), role.id).expect("read").is_none());
        });
    }

    /// **A role is part of the saved version**: defining one leaves the draft unsaved, the version holds
    /// it, and throwing the draft away puts the roles back as the version holds them.
    #[test]
    fn the_roles_are_saved_and_thrown_away_with_the_version() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "実装");
            let new = NewRole { name: "実装".into(), entry_placement_id: Some(placement.id), ..NewRole::default() };
            let kept = role_add(tx, automation.id, new).expect("define a role");
            let saved = version_add(tx, automation.id).expect("save");
            let held: Vec<AutomationRole> = serde_json::from_str(&saved.roles).expect("roles");
            assert_eq!(held.last().map(|r| r.id), Some(kept.id), "after the one it was born with");
            assert_eq!(held.len(), 2);
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"));

            let change = RoleChange { name: Some("見る".into()), ..RoleChange::default() };
            role_update(tx, kept.id, change).expect("rename");
            let added =
                role_add(tx, automation.id, NewRole { name: "レビュー".into(), ..NewRole::default() }).expect("another");
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"), "a role written is unsaved");

            discard(tx, automation.id).expect("throw the draft away");
            let back = read::automation_role(tx.conn(), kept.id).expect("read").expect("kept");
            assert_eq!((back.name.as_str(), back.entry_placement_id), ("実装", Some(placement.id)));
            assert!(read::automation_role(tx.conn(), added.id).expect("read").is_none(), "the new one goes");
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"));
        });
    }

    /// The role a task stands under, as the task row holds it.
    fn role_of(tx: &WriteTx<'_>, task: i64) -> Option<i64> {
        read::task(tx.conn(), task).expect("read").expect("the task").role_id
    }

    /// **A task takes a role of its own project's automations**, set on create or on update and taken
    /// off again. Handing the task to a person and back leaves it, and so does nothing else but taking
    /// it off: a task in another project, or in none, cannot name it, and the task does not move to
    /// another project while it has one.
    #[test]
    fn a_task_holds_a_role_of_its_own_project_apart_from_its_assignee() {
        use crate::model::ActorKind;
        use crate::ops::task::{self, NewTask, TaskPatch};
        use crate::ops::test_support::mk_task_in;
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let project = automation.project_id;
            let role =
                role_add(tx, automation.id, NewRole { name: "実装".into(), ..NewRole::default() }).expect("a role");

            let filed = task::add(
                tx,
                NewTask {
                    title: "名前を直す".into(),
                    project_id: Some(project),
                    due: None,
                    start: None,
                    priority: None,
                    notes: String::new(),
                    created_by_kind: None,
                    at_binding_id: None,
                    made_in: None,
                    role_id: Some(role.id),
                    made_in_run_step_id: None,
                },
            )
            .expect("file it under the role");
            assert_eq!(role_of(tx, filed.id), Some(role.id), "the column is written and read back");
            let shown = crate::query::task_detail(tx.conn(), filed.id).expect("detail").role.expect("a role");
            assert_eq!((shown.role_id, shown.name.as_str(), shown.automation_id), (role.id, "実装", automation.id));

            let id = mk_task_in(tx, "画面を足す", Some(project));
            assert_eq!(role_of(tx, id), None, "no role unless one is named");
            task::update(tx, id, TaskPatch { role_id: Some(role.id), ..TaskPatch::default() }).expect("set it");
            assert_eq!(role_of(tx, id), Some(role.id));
            task::set_assignee(tx, id, Some(ActorKind::Ai), ActorKind::Human).expect("to the AI");
            task::set_assignee(tx, id, Some(ActorKind::Human), ActorKind::Ai).expect("back to a person");
            assert_eq!(role_of(tx, id), Some(role.id), "the assignee moves, the role stays");
            task::update(tx, id, TaskPatch { title: Some("画面を2つ足す".into()), ..TaskPatch::default() })
                .expect("another field");
            assert_eq!(role_of(tx, id), Some(role.id), "left out, it is kept");

            let elsewhere = mk_project(tx, "よそ");
            let theirs = mk_task_in(tx, "よその仕事", Some(elsewhere));
            let named = task::update(tx, theirs, TaskPatch { role_id: Some(role.id), ..TaskPatch::default() });
            assert!(matches!(named, Err(Error::Invalid(_))), "another project's role");
            let inbox = mk_task_in(tx, "受け箱", None);
            let named = task::update(tx, inbox, TaskPatch { role_id: Some(role.id), ..TaskPatch::default() });
            assert!(matches!(named, Err(Error::Invalid(_))), "a task in no project has no automation");
            let named = task::update(tx, id, TaskPatch { role_id: Some(role.id + 1000), ..TaskPatch::default() });
            assert!(matches!(named, Err(Error::NotFound(_))), "no such role");

            let moved = task::move_to(tx, id, Some(elsewhere), crate::ops::Position::Bottom, ActorKind::Human);
            assert!(matches!(moved, Err(Error::Invalid(_))), "the role would be another project's");
            task::update(tx, id, TaskPatch { clear_role: true, ..TaskPatch::default() }).expect("take it off");
            assert_eq!(role_of(tx, id), None);
            task::move_to(tx, id, Some(elsewhere), crate::ops::Position::Bottom, ActorKind::Human)
                .expect("with no role it moves");
        });
    }

    /// **A role that goes is taken off its tasks first** — taken out by hand, gone with its automation,
    /// or thrown away with the draft — and the tasks are left with no role.
    #[test]
    fn a_role_that_goes_is_taken_off_its_tasks() {
        use crate::ops::task::{self, TaskPatch};
        use crate::ops::test_support::mk_task_in;
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let project = automation.project_id;
            let under = |tx: &WriteTx<'_>, role: i64| {
                let id = mk_task_in(tx, "仕事", Some(project));
                task::update(tx, id, TaskPatch { role_id: Some(role), ..TaskPatch::default() }).expect("set it");
                id
            };

            let role = role_add(tx, automation.id, NewRole { name: "実装".into(), ..NewRole::default() }).expect("a role");
            let id = under(tx, role.id);
            role_delete(tx, role.id).expect("take the role out");
            assert_eq!(role_of(tx, id), None);

            version_add(tx, automation.id).expect("save with the role it was born with");
            let added = role_add(tx, automation.id, NewRole { name: "見る".into(), ..NewRole::default() }).expect("a role");
            let id = under(tx, added.id);
            discard(tx, automation.id).expect("throw the draft away");
            assert!(read::automation_role(tx.conn(), added.id).expect("read").is_none());
            assert_eq!(role_of(tx, id), None);

            let last = role_add(tx, automation.id, NewRole { name: "直す".into(), ..NewRole::default() }).expect("a role");
            let id = under(tx, last.id);
            delete(tx, automation.id).expect("delete the automation");
            assert_eq!(role_of(tx, id), None);
            assert!(read::task(tx.conn(), id).expect("read").is_some(), "the task itself stays");
        });
    }

    #[test]
    fn a_step_is_born_with_the_way_out_called_done_and_the_error_one() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            assert_eq!(
                exit_names(tx, AutomationOwner::Step, step.id),
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string()],
                "both are written at birth, the error one last so it sits at the bottom of the list",
            );
            assert_eq!(
                exit_names(tx, AutomationOwner::Action, action.id),
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string()],
                "and the action carries the pair a placement of it is left by",
            );
        });
    }

    #[test]
    fn an_action_written_from_a_prompt_is_joined_to_the_step_inside_it() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(
                tx,
                Some(project),
                NewStep::new("点検する", "見る"),
                &["直すところがある".to_string()],
                &[("差分".to_string(), AutomationPortKind::File, true)],
            )
            .expect("write the action");
            let step = only_step(tx, &action);

            for name in [None, Some(ERROR_EXIT), Some("直すところがある")] {
                let edge = edge_on(tx,
                    AutomationPictureOwner::Action,
                    step.id,
                    name,
                )
                .expect("read the edge")
                .expect("every way out of the step leaves the action");
                assert_eq!(edge.ends, AutomationEnds::Exit);
                assert_eq!(
                    edge.exit_to_id,
                    Some(exit_id(tx, AutomationOwner::Action, action.id, name)),
                    "and it returns to the action's way out of that name",
                );
            }

            let wires = read::automation_wires_of(tx.conn(), AutomationPictureOwner::Action, action.id)
                .expect("read the wires");
            assert_eq!(wires.len(), 1);
            assert_eq!(wires[0].from_id, ACTION_BOUNDARY, "out of the action itself");
            assert_eq!(wires[0].from_exit_id, None);
            let port = |owner, owner_id| {
                read::automation_port_by_name(tx.conn(), owner, owner_id, AutomationPortDirection::In, "差分")
                    .expect("read")
                    .expect("the input")
                    .id
            };
            assert_eq!(wires[0].from_port_id, port(AutomationPortOwner::Action, action.id));
            assert_eq!(wires[0].to_id, step.id);
            assert_eq!(wires[0].to_port_id, port(AutomationPortOwner::Step, step.id));
        });
    }

    #[test]
    fn an_automations_picture_has_no_way_out_of_itself_to_return_to() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "取る");
            let refused = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                placement.id,
                Some(ERROR_EXIT),
                EdgeTarget::Exit(None),
                None,
            )
            .expect_err("an automation is inside nothing");
            assert!(format!("{refused}").contains("ends the run"), "{refused}");
        });
    }

    #[test]
    fn a_line_out_of_an_action_names_a_way_out_that_action_declares() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, _) = mk_placed(tx, &automation, "取る");
            let (action, _) = mk_placed(tx, &automation, "点検する");
            let step = only_step(tx, &action);
            let refused = edge_add(
                tx,
                AutomationPictureOwner::Action,
                step.id,
                Some(ERROR_EXIT),
                EdgeTarget::Exit(Some("書いていない".to_string())),
                None,
            )
            .expect_err("the action declares no such way out");
            assert!(format!("{refused}").contains("書いていない"), "{refused}");
        });
    }

    #[test]
    fn a_way_out_does_not_hand_on_the_task_the_run_works() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "点検する");
            let step = only_step(tx, &action);
            for (owner, owner_id) in
                [(AutomationOwner::Step, step.id), (AutomationOwner::Action, action.id)]
            {
                let exit = read::automation_exit_by_name(tx.conn(), owner, owner_id, None)
                    .expect("read the way out")
                    .expect("the done way out");
                let refused = port_add(
                    tx,
                    AutomationPortOwner::Exit,
                    exit.id,
                    AutomationPortDirection::Out,
                    "タスク",
                    AutomationPortKind::TaskTake,
                    true,
                )
                .expect_err("a way out handing on the task taken is refused");
                assert!(format!("{refused}").contains("take_task"), "{refused}");

                // Declared as something else, it cannot be turned into it either.
                let note = port_add(
                    tx,
                    AutomationPortOwner::Exit,
                    exit.id,
                    AutomationPortDirection::Out,
                    "メモ",
                    AutomationPortKind::Value,
                    true,
                )
                .expect("declare a value");
                port_update(tx, note.id, None, Some(AutomationPortKind::TaskTake), None, None, None, None, None)
                    .expect_err("turning an output into the task taken is refused");
                assert_eq!(live_port(tx, note.id).expect("read").kind, AutomationPortKind::Value);
            }

            // Reading the task a built-in took is an input, and that stays.
            let input = port_add(
                tx,
                AutomationPortOwner::Step,
                step.id,
                AutomationPortDirection::In,
                "タスク",
                AutomationPortKind::TaskTake,
                true,
            )
            .expect("an input reads the task taken");
            port_update(tx, input.id, None, Some(AutomationPortKind::TaskTake), Some(false), None, None, None, None)
                .expect("an input may stay the task taken");
        });
    }

    #[test]
    fn what_a_step_hands_on_reaches_the_way_out_of_the_action_it_leaves_by() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "点検する");
            let step = only_step(tx, &action);
            // The output both sides declare: on the step's done way out, and on the action's.
            for (owner, owner_id) in
                [(AutomationOwner::Step, step.id), (AutomationOwner::Action, action.id)]
            {
                let exit = read::automation_exit_by_name(tx.conn(), owner, owner_id, None)
                    .expect("read the way out")
                    .expect("the done way out");
                port_add(
                    tx,
                    AutomationPortOwner::Exit,
                    exit.id,
                    AutomationPortDirection::Out,
                    "指摘",
                    AutomationPortKind::File,
                    true,
                )
                .expect("declare the output");
            }

            let wire = wire_add(
                tx,
                AutomationPictureOwner::Action,
                step.id,
                None,
                "指摘",
                ACTION_BOUNDARY,
                "指摘",
            )
            .expect("hand it out of the action");
            assert_eq!(wire.owner_id, action.id, "the picture is read off the end that is a step");
            assert_eq!(wire.to_id, ACTION_BOUNDARY);
        });
    }

    #[test]
    fn nothing_is_handed_out_of_a_way_out_that_does_not_leave_the_action() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "点検する");
            let step = only_step(tx, &action);
            let error = read::automation_exit_by_name(
                tx.conn(),
                AutomationOwner::Step,
                step.id,
                Some(ERROR_EXIT),
            )
            .expect("read the way out")
            .expect("the error way out");
            port_add(
                tx,
                AutomationPortOwner::Exit,
                error.id,
                AutomationPortDirection::Out,
                "言いぶん",
                AutomationPortKind::Value,
                false,
            )
            .expect("declare the output");
            // The error way out of this step leaves the action, so take that line away first.
            let drawn = edge_on(tx,
                AutomationPictureOwner::Action,
                step.id,
                Some(ERROR_EXIT),
            )
            .expect("read the edge")
            .expect("an edge");
            edge_delete(tx, drawn.id).expect("take the line away");

            let refused = wire_add(
                tx,
                AutomationPictureOwner::Action,
                step.id,
                Some(ERROR_EXIT),
                "言いぶん",
                ACTION_BOUNDARY,
                "言いぶん",
            )
            .expect_err("that way out goes nowhere out of the action");
            assert!(format!("{refused}").contains("does not leave the action"), "{refused}");
        });
    }

    #[test]
    fn an_automations_picture_has_no_boundary_to_wire_across() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "取る");
            let refused = wire_add(
                tx,
                AutomationPictureOwner::Automation,
                ACTION_BOUNDARY,
                None,
                "差分",
                placement.id,
                "差分",
            )
            .expect_err("an automation has no outside");
            assert!(format!("{refused}").contains("no boundary"), "{refused}");
        });
    }

    #[test]
    fn an_action_hands_its_inputs_on_from_itself_and_not_from_a_way_out() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(
                tx,
                Some(project),
                NewStep::new("点検する", "見る"),
                &[],
                &[("差分".to_string(), AutomationPortKind::File, true)],
            )
            .expect("write the action");
            let step = only_step(tx, &action);
            let refused = wire_add(
                tx,
                AutomationPictureOwner::Action,
                ACTION_BOUNDARY,
                Some(ERROR_EXIT),
                "差分",
                step.id,
                "差分",
            )
            .expect_err("an input hangs on the action");
            assert!(format!("{refused}").contains("not from one of its ways out"), "{refused}");
        });
    }

    /// What an edge says, as a pair a test can read at a glance.
    fn edge_of(
        tx: &WriteTx<'_>,
        owner_kind: AutomationPictureOwner,
        from_id: i64,
        exit: Option<&str>,
    ) -> (AutomationEnds, Option<i64>) {
        let edge = edge_on(tx, owner_kind, from_id, exit)
            .expect("read edge")
            .expect("an edge on that way out");
        (edge.ends, edge.to_id)
    }

    #[test]
    fn an_action_made_on_a_line_lands_on_the_library_it_was_told_to() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                first.id,
                None,
                EdgeTarget::Done,
                None,
            )
            .expect("close the task after it");

            let mine = placement_insert_new(tx, edge.id, ActionShelf::Project, "下ごしらえ")
                .expect("make it on the project's shelf");
            let onward = edge_on(tx, AutomationPictureOwner::Automation, mine.id, None)
                .expect("read edge")
                .expect("the line the new one goes on along");
            let shared = placement_insert_new(tx, onward.id, ActionShelf::Device, "見直す")
                .expect("make it on the device's shelf");

            assert_eq!(
                live_action(tx, mine.action_id).unwrap().project_id,
                Some(automation.project_id),
                "the project's shelf is the automation's own project",
            );
            assert_eq!(
                live_action(tx, shared.action_id).unwrap().project_id,
                None,
                "and the device's belongs to no project at all",
            );
        });
    }

    #[test]
    fn an_action_made_on_a_line_is_born_empty_and_takes_over_where_the_line_went() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                first.id,
                None,
                EdgeTarget::Done,
                None,
            )
            .expect("close the task after it");

            let made = placement_insert_new(tx, edge.id, ActionShelf::Project, "書く")
                .expect("make one on the line");

            let action = live_action(tx, made.action_id).unwrap();
            assert_eq!(action.name, "書く");
            assert_eq!(
                action.entry_step_id, None,
                "nothing is written in it — the inside is built on the action's own screen",
            );
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, first.id, None),
                (AutomationEnds::Go, Some(made.id)),
                "the pressed way out now opens the new one",
            );
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, made.id, None),
                (AutomationEnds::Done, None),
                "and the new one goes on to where the line used to",
            );
        });
    }

    #[test]
    fn an_action_put_in_on_a_line_takes_over_where_that_line_went() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let (_, last) = mk_placed(tx, &automation, "見直す");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                first.id,
                None,
                EdgeTarget::Go(last.id),
                Some(3),
            )
            .expect("edge");
            let (action, _) = mk_placed(tx, &automation, "実装する");

            let put = placement_insert(tx, edge.id, action.id).expect("insert");

            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, first.id, None),
                (AutomationEnds::Go, Some(put.id)),
                "the way out that was pressed now points at the new placement",
            );
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, put.id, None),
                (AutomationEnds::Go, Some(last.id)),
                "and the new placement goes on to where that way out used to reach",
            );
            assert_eq!(
                edge_on(tx,
                    AutomationPictureOwner::Automation,
                    first.id,
                    None
                )
                .unwrap()
                .unwrap()
                .max_times,
                Some(3),
                "the limit the pressed edge carried is the pressed edge's still",
            );
        });
    }

    #[test]
    fn a_step_put_in_on_the_line_out_of_an_action_leaves_by_it_instead() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            let first = only_step(tx, &action);
            // The line the new step goes in on is the one the action was written with: its one step
            // leaves the action by its done way out.
            let edge = edge_on(tx,
                AutomationPictureOwner::Action,
                first.id,
                None,
            )
            .expect("read the edge")
            .expect("the action leaves by its done way out");
            assert_eq!(edge.ends, AutomationEnds::Exit);

            let put = step_insert(
                tx,
                edge.id,
                NewStep::new("実装する", "やる"),
                &[],
                &[("要件".to_string(), AutomationPortKind::Value, true)],
            )
            .expect("insert");

            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Action, first.id, None),
                (AutomationEnds::Go, Some(put.id))
            );
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Action, put.id, None),
                (AutomationEnds::Exit, None),
                "leaving the action is what the new step goes on to do",
            );
            assert_eq!(
                edge_on(tx,
                    AutomationPictureOwner::Action,
                    first.id,
                    None
                )
                .unwrap()
                .unwrap()
                .max_times,
                Some(DEFAULT_MAX_TIMES),
                "a way out that left the action carried no limit, and now it needs one",
            );
            let inputs = read::automation_ports_of(
                tx.conn(),
                AutomationPortOwner::Step,
                put.id,
                AutomationPortDirection::In,
            )
            .expect("read inputs");
            assert_eq!(inputs.len(), 1);
            assert_eq!(inputs[0].name, "要件");
        });
    }

    #[test]
    fn a_step_put_in_on_a_line_with_more_than_one_way_out_goes_on_by_none_of_them() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            let first = only_step(tx, &action);
            let edge = edge_on(tx, AutomationPictureOwner::Action, first.id, None)
                .expect("read the edge")
                .expect("the action leaves by its done way out");

            let put = step_insert(
                tx,
                edge.id,
                NewStep::new("実装する", "やる"),
                &["直すところがある".to_string()],
                &[],
            )
            .expect("insert");

            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Action, first.id, None),
                (AutomationEnds::Go, Some(put.id)),
                "the way out that was pressed still points at the new step",
            );
            assert_eq!(
                exit_names(tx, AutomationOwner::Step, put.id),
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string(), "直すところがある".to_string()],
                "what the dialog wrote is declared on the step it made",
            );
            for exit in [None, Some("直すところがある")] {
                assert!(
                    edge_on(tx, AutomationPictureOwner::Action, put.id, exit).expect("read").is_none(),
                    "which way out goes on is left for a person to decide: {exit:?}",
                );
            }
        });
    }

    #[test]
    fn a_line_on_an_automation_takes_no_step_put_in_on_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, only) = mk_placed(tx, &automation, "取る");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                only.id,
                None,
                EdgeTarget::Done,
                None,
            )
            .expect("edge");
            assert!(
                step_insert(tx, edge.id, NewStep::new("実装する", "やる"), &[], &[]).is_err(),
                "what stands on an automation is a placement, never a step",
            );
        });
    }

    #[test]
    fn an_action_put_on_after_a_way_out_that_says_nothing_is_pointed_at_and_says_nothing_itself() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let (action, _) = mk_placed(tx, &automation, "実装する");

            let put = placement_insert_at_exit(tx, first.id, None, action.id).expect("put it on");

            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, first.id, None),
                (AutomationEnds::Go, Some(put.id)),
                "the way out that said nothing now opens the new placement",
            );
            assert_eq!(
                edge_on(tx, AutomationPictureOwner::Automation, first.id, None)
                    .unwrap()
                    .unwrap()
                    .max_times,
                Some(DEFAULT_MAX_TIMES),
            );
            assert!(
                edge_on(tx, AutomationPictureOwner::Automation, put.id, None).unwrap().is_none(),
                "and the new placement's own way out is left for the reader to decide",
            );
        });
    }

    #[test]
    fn an_action_made_after_a_way_out_that_says_nothing_is_born_empty_on_the_shelf_it_was_told() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");

            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Device, "書く")
                .expect("make one there");

            let action = live_action(tx, made.action_id).unwrap();
            assert_eq!((action.name.as_str(), action.project_id, action.entry_step_id), ("書く", None, None));
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Automation, first.id, None),
                (AutomationEnds::Go, Some(made.id)),
            );
            assert!(edge_on(tx, AutomationPictureOwner::Automation, made.id, None).unwrap().is_none());
        });
    }

    /// **Only an action made on the spot is born still being written** (`AMB-D-1005`).
    #[test]
    fn an_action_made_on_the_spot_is_born_still_being_written_and_no_other_is() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (kept, first) = mk_placed(tx, &automation, "取る");
            let edge = edge_add(tx, AutomationPictureOwner::Automation, first.id, None, EdgeTarget::Done, None)
                .expect("close the task after it");

            let on_line = placement_insert_new(tx, edge.id, ActionShelf::Project, "書く").expect("on a line");
            let after = placement_insert_new_at_exit(tx, on_line.id, Some(ERROR_EXIT), ActionShelf::Project, "直す")
                .expect("after a way out that says nothing");

            assert!(live_action(tx, on_line.action_id).unwrap().draft);
            assert!(live_action(tx, after.action_id).unwrap().draft);
            assert!(!kept.draft, "an action added to the library by itself is not");
        });
    }

    /// Write one step into `action` with both of its ways out led out of the action, so the action's
    /// own check has nothing to refuse. The step written is handed back.
    fn fill(tx: &WriteTx<'_>, action_id: i64) -> AutomationStep {
        let step = step_add(tx, action_id, NewStep::new("書く", "do it")).expect("write a step");
        for name in [DONE_EXIT, ERROR_EXIT] {
            edge_add(tx, AutomationPictureOwner::Action, step.id, Some(name), EdgeTarget::Exit(Some(name.into())), None)
                .expect("lead the way out out of the action");
        }
        step
    }

    /// **The first save of an action still being created makes version 1 and finishes its creation**
    /// (`AMB-D-1005`): the placement standing on it is pointed at that version, and saving again with
    /// nothing written adds nothing.
    #[test]
    fn the_first_save_of_an_action_being_created_finishes_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect("make one");
            fill(tx, made.action_id);

            let saved = action_save(tx, made.action_id).expect("save it");
            assert_eq!(saved.version, 1);
            let action = read::automation_action(tx.conn(), made.action_id).unwrap().unwrap();
            assert!(!action.draft, "its creation is finished");
            assert_eq!(live_placement(tx, made.id).unwrap().version, Some(1), "the placement stands on it");
            let again = action_save(tx, made.action_id).expect("save again");
            assert_eq!(again.id, saved.id, "nothing written since, so no new version");
            let kept = read::automation_action(tx.conn(), made.action_id).unwrap().unwrap();
            assert_eq!(kept.updated_at, action.updated_at, "nothing is written the second time");
        });
    }

    /// **An action still being created that already holds a version finishes on it** (`AMB-D-1005`): a
    /// store upgraded to v94 saved every written action, those still being created too, and saving one
    /// with nothing new since adds no version but still finishes it.
    #[test]
    fn an_action_being_created_with_nothing_new_since_its_version_finishes_on_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect("make one");
            fill(tx, made.action_id);
            let saved = action_save(tx, made.action_id).expect("save it");
            let before = read::automation_action(tx.conn(), made.action_id).unwrap().unwrap();
            let draft = AutomationAction { draft: true, ..before.clone() };
            emit_update(tx, record::automation_action(&before), record::automation_action(&draft)).unwrap();

            let again = action_save(tx, made.action_id).expect("save it again");
            assert_eq!(again.id, saved.id, "nothing new, so no new version");
            assert!(!read::automation_action(tx.conn(), made.action_id).unwrap().unwrap().draft);
        });
    }

    /// **An empty action still being created is not saved, so it stays being created** (`AMB-D-1005`).
    #[test]
    fn an_empty_action_being_created_is_not_saved_and_stays_being_created() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect("make one");

            assert!(matches!(action_save(tx, made.action_id), Err(Error::NotReady(_))));
            assert!(read::automation_action(tx.conn(), made.action_id).unwrap().unwrap().draft);
            assert_eq!(live_placement(tx, made.id).unwrap().version, None);
        });
    }

    /// **Giving up an action made on a line puts the line back** where it went before (`AMB-D-1005`),
    /// with the limit it carried.
    #[test]
    fn giving_up_an_action_made_on_a_line_puts_the_line_back_as_it_was() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let (_, last) = mk_placed(tx, &automation, "見直す");
            let to_last =
                edge_add(tx, AutomationPictureOwner::Automation, first.id, None, EdgeTarget::Go(last.id), Some(3))
                    .expect("go on to the last");
            let to_done =
                edge_add(tx, AutomationPictureOwner::Automation, last.id, None, EdgeTarget::Done, None)
                    .expect("close the task after it");

            let between = placement_insert_new(tx, to_last.id, ActionShelf::Project, "書く").expect("between");
            let closing = placement_insert_new(tx, to_done.id, ActionShelf::Device, "閉じる").expect("at the end");
            action_abandon(tx, between.action_id).expect("give up the one between");
            action_abandon(tx, closing.action_id).expect("give up the one at the end");

            let back = edge_on(tx, AutomationPictureOwner::Automation, first.id, None).unwrap().unwrap();
            assert_eq!((back.ends, back.to_id, back.max_times), (AutomationEnds::Go, Some(last.id), Some(3)));
            let back = edge_on(tx, AutomationPictureOwner::Automation, last.id, None).unwrap().unwrap();
            assert_eq!((back.ends, back.to_id, back.max_times), (AutomationEnds::Done, None, None));
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).unwrap(), vec![first.id, last.id]);
            assert!(read::automation_action(tx.conn(), between.action_id).unwrap().is_none());
            assert!(read::automation_action(tx.conn(), closing.action_id).unwrap().is_none());
        });
    }

    /// **Giving up an action made after a way out that said nothing leaves it saying nothing again**
    /// (`AMB-D-1005`).
    #[test]
    fn giving_up_an_action_made_after_a_way_out_leaves_that_way_out_saying_nothing() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect("make one");

            action_abandon(tx, made.action_id).expect("give it up");

            assert!(edge_on(tx, AutomationPictureOwner::Automation, first.id, None).unwrap().is_none());
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).unwrap(), vec![first.id]);
        });
    }

    /// **An action that is not being written is not given up** — deleting it is `action_delete`'s.
    #[test]
    fn an_action_that_is_not_being_written_is_not_given_up() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            let made = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect("make one");
            fill(tx, made.action_id);
            action_save(tx, made.action_id).expect("save it");

            let refused = action_abandon(tx, made.action_id).expect_err("it is kept");
            assert!(format!("{refused}").contains("is not being written"), "{refused}");
            assert!(live_placement(tx, made.id).is_ok(), "and it stays placed");
        });
    }

    #[test]
    fn a_way_out_that_already_says_something_takes_nothing_put_on_after_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, first) = mk_placed(tx, &automation, "取る");
            edge_add(tx, AutomationPictureOwner::Automation, first.id, None, EdgeTarget::Done, None)
                .expect("close the task after it");
            let before = read::automation_placement_ids(tx.conn(), automation.id).unwrap().len();

            let refused = placement_insert_new_at_exit(tx, first.id, None, ActionShelf::Project, "書く")
                .expect_err("that way out has a line, and a box goes in on the line");
            assert!(format!("{refused}").contains("already says what happens after it"), "{refused}");
            assert_eq!(
                read::automation_placement_ids(tx.conn(), automation.id).unwrap().len(),
                before,
                "nothing is placed",
            );
        });
    }

    #[test]
    fn a_step_put_on_after_a_way_out_that_says_nothing_is_pointed_at_by_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            let first = only_step(tx, &action);
            exit_add(tx, AutomationOwner::Step, first.id, Some("直す")).expect("a way out with no line");

            let put = step_insert_at_exit(
                tx,
                first.id,
                Some("直す"),
                NewStep::new("直す", "やる"),
                &["もう一度".to_string()],
                &[],
            )
            .expect("put it on");

            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Action, first.id, Some("直す")),
                (AutomationEnds::Go, Some(put.id)),
            );
            assert_eq!(
                edge_of(tx, AutomationPictureOwner::Action, first.id, None),
                (AutomationEnds::Exit, None),
                "the other way out keeps what it said",
            );
            assert!(edge_on(tx, AutomationPictureOwner::Action, put.id, None).unwrap().is_none());
            assert_eq!(
                exit_names(tx, AutomationOwner::Step, put.id),
                vec![DONE_EXIT.to_string(), ERROR_EXIT.to_string(), "もう一度".to_string()],
            );
            assert!(
                step_insert_at_exit(tx, first.id, None, NewStep::new("また", "やる"), &[], &[])
                    .is_err(),
                "the done way out already leaves the action",
            );
        });
    }

    #[test]
    fn the_error_way_out_is_neither_renamed_nor_deleted() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            let error = read::automation_exit_by_name(
                tx.conn(),
                AutomationOwner::Step,
                step.id,
                Some(ERROR_EXIT),
            )
            .expect("read")
            .expect("the error way out");
            assert!(exit_rename(tx, error.id, Some("落ちた")).is_err());
            assert!(exit_delete(tx, error.id).is_err());
            assert!(
                exit_add(tx, AutomationOwner::Step, step.id, Some(ERROR_EXIT)).is_err(),
                "nor may another take its name",
            );
        });
    }

    #[test]
    fn a_way_out_keeps_a_name_and_the_one_left_unsaid_is_done() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .expect("read")
                .expect("a way out left unsaid is the done one");
            assert_eq!(done.name, DONE_EXIT);
            assert!(exit_rename(tx, done.id, None).is_err(), "a way out may not be left without a name");
            exit_delete(tx, done.id).expect("完了 is an ordinary way out, and may go");
            let back = exit_add(tx, AutomationOwner::Step, step.id, None).expect("put it back");
            assert_eq!(back.name, DONE_EXIT, "put back under its name, not without one");
        });
    }

    #[test]
    fn a_way_out_says_one_thing_about_what_happens_next() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, one) = mk_placed(tx, &automation, "実装する");
            let (_, two) = mk_placed(tx, &automation, "点検する");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                one.id,
                None,
                EdgeTarget::Go(two.id),
                Some(5),
            )
            .expect("add edge");
            assert_eq!(edge.ends, AutomationEnds::Go);
            assert_eq!(edge.max_times, Some(5));
            assert!(
                edge_add(
                    tx,
                    AutomationPictureOwner::Automation,
                    one.id,
                    None,
                    EdgeTarget::Done,
                    None
                )
                .is_err(),
                "a second edge on the same way out would leave the run to pick",
            );
        });
    }

    /// **Every error way out is born carrying the three outputs Amenbo fills** (`AMB-D-1234`) — the step's
    /// and the action's alike, none of them required — and a person can neither rename, change nor
    /// delete one, nor give an output of their own one of the names. Their own goes on beside them.
    #[test]
    fn an_error_way_out_carries_what_amenbo_fills_and_nobody_else_writes_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            let out = AutomationPortDirection::Out;
            let error_of = |owner, id| {
                read::automation_exit_by_name(tx.conn(), owner, id, Some(ERROR_EXIT))
                    .expect("read")
                    .expect("the error way out")
            };
            for (owner, id) in [(AutomationOwner::Step, step.id), (AutomationOwner::Action, action.id)] {
                let error = error_of(owner, id);
                let ports = read::automation_ports_of(tx.conn(), AutomationPortOwner::Exit, error.id, out).expect("read");
                let carried: Vec<(&str, Option<AutomationPortFill>, AutomationPortKind, bool)> =
                    ports.iter().map(|p| (p.name.as_str(), p.fills, p.kind, p.required)).collect();
                let value = AutomationPortKind::Value;
                assert_eq!(
                    carried,
                    [
                        ("種類", Some(AutomationPortFill::Kind), value, false),
                        ("理由", Some(AutomationPortFill::Reason), value, false),
                        ("時刻", Some(AutomationPortFill::Time), value, false),
                    ],
                    "{owner:?}"
                );
            }
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .expect("read")
                .expect("the done way out");
            let on_done = read::automation_ports_of(tx.conn(), AutomationPortOwner::Exit, done.id, out).expect("read");
            assert!(on_done.is_empty(), "no other way out is born with them");

            let error = error_of(AutomationOwner::Step, step.id);
            let kind = read::automation_port_by_name(tx.conn(), AutomationPortOwner::Exit, error.id, out, "種類")
                .expect("read")
                .expect("the kind");
            assert!(port_update(tx, kind.id, Some("区分"), None, None, None, None, None, None).is_err(), "not renamed");
            assert!(port_update(tx, kind.id, None, None, Some(true), None, None, None, None).is_err(), "not changed");
            assert!(port_delete(tx, kind.id).is_err(), "not deleted");
            let mine = |name: &str| port_add(tx, AutomationPortOwner::Exit, error.id, out, name, AutomationPortKind::Value, false);
            let taken = mine("理由").unwrap_err();
            assert!(taken.to_string().contains("Amenbo fills"), "{taken}");
            let own = mine("詳しく").expect("a person's own output beside them");
            assert!(port_update(tx, own.id, Some("時刻"), None, None, None, None, None, None).is_err(), "nor renamed onto one");
            port_delete(tx, own.id).expect("theirs goes as any does");
        });
    }

    /// The code a refusal names itself by and the fields its sentence is built from, for the refusals
    /// the build screen lets a person walk into — each is written in the reader's language from those
    /// (`AMB-D-413`), so a missing field reads as a hole in the sentence.
    fn coded(err: Error) -> (Option<ErrorCode>, Vec<String>) {
        let Error::Invalid(msg) = err else { panic!("a refusal to build is invalid, not {err:?}") };
        (msg.code(), msg.fields().iter().map(|(key, _)| key.to_string()).collect())
    }

    #[test]
    fn the_refusals_the_build_screen_can_walk_into_name_themselves() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            let names = |code| (Some(code), vec!["name".to_string()]);

            let reserved = exit_add(tx, AutomationOwner::Step, step.id, Some(ERROR_EXIT)).unwrap_err();
            assert_eq!(coded(reserved), names(ErrorCode::InvalidAutomationExitReserved));
            let again = exit_add(tx, AutomationOwner::Step, step.id, Some(DONE_EXIT)).unwrap_err();
            assert_eq!(coded(again), names(ErrorCode::InvalidAutomationExitTaken));
            let other = exit_add(tx, AutomationOwner::Step, step.id, Some("直す")).expect("another way out");
            let onto = exit_rename(tx, other.id, Some(DONE_EXIT)).unwrap_err();
            assert_eq!(coded(onto), names(ErrorCode::InvalidAutomationExitTaken));

            let input = || {
                port_add(
                    tx,
                    AutomationPortOwner::Step,
                    step.id,
                    AutomationPortDirection::In,
                    "差分",
                    AutomationPortKind::File,
                    true,
                )
            };
            input().expect("an input");
            assert_eq!(coded(input().unwrap_err()), names(ErrorCode::InvalidAutomationInputTaken));
            let output = || {
                port_add(
                    tx,
                    AutomationPortOwner::Exit,
                    other.id,
                    AutomationPortDirection::Out,
                    "差分",
                    AutomationPortKind::File,
                    true,
                )
            };
            output().expect("an output");
            assert_eq!(coded(output().unwrap_err()), names(ErrorCode::InvalidAutomationOutputTaken));

            cfg_add(tx, action.id, "秒", AutomationCfgKind::Number, false, None).expect("number");
            cfg_add(tx, action.id, "どれ", AutomationCfgKind::Choice, false, Some(r#"["a"]"#))
                .expect("choice");
            for wrong in ["-5", "1.5"] {
                let refused = cfg_set(tx, placement.id, "秒", Some(wrong)).unwrap_err();
                assert_eq!(
                    coded(refused),
                    (Some(ErrorCode::InvalidAutomationCfgNotACount), vec!["cfg".to_string(), "value".to_string()]),
                );
            }
            // A choice is picked from a list on the screen, so a misfit there is a caller's own JSON and
            // keeps the family code.
            assert_eq!(coded(cfg_set(tx, placement.id, "どれ", Some(r#""z""#)).unwrap_err()).0, None);

            let (_, next) = mk_placed(tx, &automation, "点検する");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                placement.id,
                None,
                EdgeTarget::Go(next.id),
                Some(3),
            )
            .expect("go on");
            let below = edge_update(tx, edge.id, None, Some(Some(0))).unwrap_err();
            assert_eq!(
                coded(below),
                (Some(ErrorCode::InvalidAutomationLimitBelowOne), vec!["value".to_string()]),
            );
        });
    }

    #[test]
    fn pointing_a_line_at_an_ending_drops_the_limit_it_carried() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, one) = mk_placed(tx, &automation, "実装する");
            let (_, two) = mk_placed(tx, &automation, "点検する");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                one.id,
                None,
                EdgeTarget::Go(two.id),
                Some(10),
            )
            .expect("go on, as the screen draws it");
            let done = edge_update(tx, edge.id, Some(EdgeTarget::Done), None)
                .expect("the screen switches the line to an ending and says nothing of the limit");
            assert_eq!((done.ends, done.max_times), (AutomationEnds::Done, None));
            assert!(
                edge_update(tx, edge.id, Some(EdgeTarget::Halt), Some(Some(3))).is_err(),
                "a limit given with an ending is still refused",
            );
        });
    }

    #[test]
    fn an_edge_that_closes_the_picture_counts_nothing() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, only) = mk_placed(tx, &automation, "実装する");
            assert!(edge_add(
                tx,
                AutomationPictureOwner::Automation,
                only.id,
                None,
                EdgeTarget::Done,
                Some(3)
            )
            .is_err());
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                only.id,
                None,
                EdgeTarget::Done,
                None,
            )
            .expect("add edge");
            assert!(edge_update(tx, edge.id, None, Some(Some(3))).is_err());
        });
    }

    #[test]
    fn an_edge_stays_inside_one_picture() {
        with_tx(|tx| {
            let here = mk_automation(tx);
            let there =
                add(tx, here.project_id, NewAutomation { name: "別".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                    .expect("add automation");
            let (_, from) = mk_placed(tx, &here, "実装する");
            let (_, to) = mk_placed(tx, &there, "点検する");
            assert!(edge_add(
                tx,
                AutomationPictureOwner::Automation,
                from.id,
                None,
                EdgeTarget::Go(to.id),
                None
            )
            .is_err());
        });
    }

    #[test]
    fn an_edge_names_a_way_out_that_is_declared() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "点検する");
            assert!(
                edge_add(
                    tx,
                    AutomationPictureOwner::Automation,
                    placement.id,
                    Some("直すところがある"),
                    EdgeTarget::Done,
                    None
                )
                .is_err(),
                "nothing declares it yet",
            );
            exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある"))
                .expect("add exit");
            edge_add(
                tx,
                AutomationPictureOwner::Automation,
                placement.id,
                Some("直すところがある"),
                EdgeTarget::Done,
                None,
            )
            .expect("add edge");
        });
    }

    /// **A wire keys the ports at its two ends** (`AMB-D-961`): renaming either port leaves the wire on
    /// it, and so does deleting one from the action — the version a placement points at still declares
    /// it (`AMB-D-1000`).
    #[test]
    fn an_automations_wire_stays_on_a_renamed_port_and_on_a_deleted_one() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (from_action, from) = mk_placed(tx, &automation, "実装する");
            let (to_action, to) = mk_placed(tx, &automation, "点検する");
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, from_action.id, None)
                .expect("read")
                .expect("the done way out");
            let out = port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "差分",
                AutomationPortKind::File,
                true,
            )
            .expect("declare the output");
            let into = port_add(
                tx,
                AutomationPortOwner::Action,
                to_action.id,
                AutomationPortDirection::In,
                "差分",
                AutomationPortKind::File,
                true,
            )
            .expect("declare the input");
            let on = AutomationPictureOwner::Automation;
            let wire = wire_add(tx, on, from.id, None, "差分", to.id, "差分").expect("wire");
            assert_eq!((wire.from_port_id, wire.to_port_id), (out.id, into.id));

            port_update(tx, out.id, Some("変更点"), None, None, None, None, None, None).expect("rename the output");
            port_update(tx, into.id, Some("見る差分"), None, None, None, None, None, None).expect("rename the input");
            assert_eq!(
                read::automation_wire(tx.conn(), wire.id).expect("read").map(|w| (w.from_port_id, w.to_port_id)),
                Some((out.id, into.id)),
                "both renames leave the wire where it was",
            );

            port_delete(tx, into.id).expect("delete the input");
            assert_eq!(
                read::automation_wire(tx.conn(), wire.id).expect("read").map(|w| (w.from_port_id, w.to_port_id)),
                Some((out.id, into.id)),
                "and so does the delete",
            );
        });
    }

    /// **Deleting a way out from an action leaves an automation's line on it** (`AMB-D-1000`): the
    /// version a placement points at still declares it, under the same id (`AMB-D-961`).
    #[test]
    fn an_automations_edge_stays_on_a_way_out_deleted_from_the_action() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placed) = mk_placed(tx, &automation, "点検する");
            let exit =
                exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある")).expect("add exit");
            let edge = edge_add(
                tx,
                AutomationPictureOwner::Automation,
                placed.id,
                Some("直すところがある"),
                EdgeTarget::Done,
                None,
            )
            .expect("add edge");

            exit_delete(tx, exit.id).expect("delete the way out");
            assert_eq!(
                read::automation_edge(tx.conn(), edge.id).expect("read").map(|e| e.exit_id),
                Some(exit.id),
            );
        });
    }

    /// **Moving a placement onto a new version takes off what that version no longer declares**
    /// (`AMB-D-1000`): the edge on a way out it dropped, the wire from an output it dropped, and the
    /// choice for a step it dropped. What it still declares keeps its lines, renamed or not.
    #[test]
    fn moving_a_placement_onto_a_version_drops_the_lines_to_what_it_no_longer_declares() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placed) = mk_placed(tx, &automation, "実装する");
            let (to_action, to) = mk_placed(tx, &automation, "点検する");
            let kept_step = only_step(tx, &action);
            let gone_step = step_add(tx, action.id, NewStep::new("書き直す", "do it")).expect("add step");
            let gone_exit =
                exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある")).expect("add exit");
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, action.id, None)
                .expect("read")
                .expect("the done way out");
            let mut outs = Vec::new();
            for name in ["差分", "ログ"] {
                outs.push(
                    port_add(
                        tx,
                        AutomationPortOwner::Exit,
                        done.id,
                        AutomationPortDirection::Out,
                        name,
                        AutomationPortKind::File,
                        true,
                    )
                    .expect("declare the output"),
                );
                port_add(
                    tx,
                    AutomationPortOwner::Action,
                    to_action.id,
                    AutomationPortDirection::In,
                    name,
                    AutomationPortKind::File,
                    true,
                )
                .expect("declare the input");
            }
            let on = AutomationPictureOwner::Automation;
            let kept_wire = wire_add(tx, on, placed.id, None, "差分", to.id, "差分").expect("wire");
            let gone_wire = wire_add(tx, on, placed.id, None, "ログ", to.id, "ログ").expect("wire");
            let kept_edge = edge_add(tx, on, placed.id, None, EdgeTarget::Go(to.id), None).expect("add edge");
            let gone_edge = edge_add(tx, on, placed.id, Some("直すところがある"), EdgeTarget::Done, None)
                .expect("add edge");
            for step in [kept_step.id, gone_step.id] {
                placement_step_set(tx, placed.id, step, "claude", None).expect("choose");
            }
            action_version_add(tx, action.id).expect("save version 1");
            let placed = placement_version_set(tx, placed.id, 1).expect("onto version 1");

            exit_delete(tx, gone_exit.id).expect("delete the way out");
            port_delete(tx, outs[1].id).expect("delete the output");
            port_update(tx, outs[0].id, Some("変更点"), None, None, None, None, None, None).expect("rename the output");
            step_delete(tx, gone_step.id).expect("delete the step");
            action_version_add(tx, action.id).expect("save version 2");
            let moved = placement_version_set(tx, placed.id, 2).expect("onto version 2");

            assert_eq!(moved.version, Some(2));
            assert_eq!(
                read::automation_placement(tx.conn(), placed.id).expect("read").and_then(|p| p.version),
                Some(2),
            );
            let edges: Vec<i64> =
                read::automation_edges_of(tx.conn(), on, automation.id).expect("read").iter().map(|e| e.id).collect();
            assert!(edges.contains(&kept_edge.id) && !edges.contains(&gone_edge.id), "{edges:?}");
            let wires: Vec<i64> =
                read::automation_wires_of(tx.conn(), on, automation.id).expect("read").iter().map(|w| w.id).collect();
            assert_eq!(wires, vec![kept_wire.id], "the renamed output keeps its wire; {} goes", gone_wire.id);
            let chosen: Vec<i64> = read::automation_placement_steps_of(tx.conn(), placed.id)
                .expect("read")
                .iter()
                .map(|c| c.step_id)
                .collect();
            assert_eq!(chosen, vec![kept_step.id]);
        });
    }

    /// A wire into an input the new version dropped goes with it, as one out of an output does.
    #[test]
    fn moving_a_placement_onto_a_version_drops_the_wire_into_an_input_it_no_longer_declares() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (from_action, from) = mk_placed(tx, &automation, "実装する");
            let (to_action, to) = mk_placed(tx, &automation, "点検する");
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, from_action.id, None)
                .expect("read")
                .expect("the done way out");
            port_add(
                tx,
                AutomationPortOwner::Exit,
                done.id,
                AutomationPortDirection::Out,
                "差分",
                AutomationPortKind::File,
                true,
            )
            .expect("declare the output");
            let into = port_add(
                tx,
                AutomationPortOwner::Action,
                to_action.id,
                AutomationPortDirection::In,
                "差分",
                AutomationPortKind::File,
                true,
            )
            .expect("declare the input");
            let on = AutomationPictureOwner::Automation;
            wire_add(tx, on, from.id, None, "差分", to.id, "差分").expect("wire");
            action_version_add(tx, to_action.id).expect("save version 1");
            port_delete(tx, into.id).expect("delete the input");
            action_version_add(tx, to_action.id).expect("save version 2");

            placement_version_set(tx, to.id, 1).expect("onto version 1");
            assert_eq!(read::automation_wires_of(tx.conn(), on, automation.id).expect("read").len(), 1);
            placement_version_set(tx, to.id, 2).expect("onto version 2");
            assert!(read::automation_wires_of(tx.conn(), on, automation.id).expect("read").is_empty());
        });
    }

    /// The version it stands on writes nothing; a version the action does not have, and a built-in,
    /// are refused.
    #[test]
    fn a_placement_moves_only_onto_a_version_its_action_has() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = builtin_placed(tx, &automation, "take_task");
            placement_version_set(tx, entry.id, 1).expect_err("a built-in has no versions to move onto");
            let (action, placed) = mk_placed(tx, &automation, "実装する");
            placement_version_set(tx, placed.id, 1).expect_err("nobody has saved version 1");
            action_version_add(tx, action.id).expect("save version 1");
            let moved = placement_version_set(tx, placed.id, 1).expect("onto version 1");
            let again = placement_version_set(tx, placed.id, 1).expect("onto it again");
            assert_eq!(again.updated_at, moved.updated_at, "nothing is written");
        });
    }

    #[test]
    fn a_wire_joins_two_ports_of_one_kind() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (from_action, from) = mk_placed(tx, &automation, "実装する");
            let (to_action, to) = mk_placed(tx, &automation, "点検する");
            let exit = read::automation_exit_by_name(
                tx.conn(),
                AutomationOwner::Action,
                from_action.id,
                None,
            )
            .expect("read")
            .expect("the done way out");
            port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "差分",
                AutomationPortKind::File,
                true,
            )
            .expect("declare the output");
            port_add(
                tx,
                AutomationPortOwner::Action,
                to_action.id,
                AutomationPortDirection::In,
                "差分",
                AutomationPortKind::Value,
                true,
            )
            .expect("declare the input");
            assert!(
                wire_add(
                    tx,
                    AutomationPictureOwner::Automation,
                    from.id,
                    None,
                    "差分",
                    to.id,
                    "差分"
                )
                .is_err(),
                "a file does not go into a value",
            );
            let into = read::automation_port_by_name(
                tx.conn(),
                AutomationPortOwner::Action,
                to_action.id,
                AutomationPortDirection::In,
                "差分",
            )
            .expect("read")
            .expect("the input");
            port_update(tx, into.id, None, Some(AutomationPortKind::File), None, None, None, None, None).expect("retype it");
            let (wire, drawn) = draw_wire(
                tx,
                AutomationPictureOwner::Automation,
                from.id,
                None,
                "差分",
                to.id,
                "差分",
            )
            .expect("draw the wire");
            assert!(drawn, "the first wire was said to be there already");
            let (again, drawn_again) = draw_wire(
                tx,
                AutomationPictureOwner::Automation,
                from.id,
                None,
                "差分",
                to.id,
                "差分",
            )
            .expect("draw it again");
            assert_eq!(wire.id, again.id, "the same wire twice is the one wire");
            assert!(!drawn_again, "the same wire drawn again was said to be drawn just now");
        });
    }

    #[test]
    fn an_input_hangs_on_the_step_and_an_output_on_the_way_out() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            let step = only_step(tx, &action);
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .expect("read")
                .expect("the done way out");
            assert!(
                port_add(
                    tx,
                    AutomationPortOwner::Step,
                    step.id,
                    AutomationPortDirection::Out,
                    "差分",
                    AutomationPortKind::File,
                    true
                )
                .is_err(),
                "an output belongs to the way out",
            );
            assert!(
                port_add(
                    tx,
                    AutomationPortOwner::Exit,
                    exit.id,
                    AutomationPortDirection::In,
                    "差分",
                    AutomationPortKind::File,
                    true
                )
                .is_err(),
                "an input belongs to the step",
            );
        });
    }

    #[test]
    fn a_placement_answers_its_actions_setting_on_a_row_of_its_own() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "取る");
            cfg_add(
                tx,
                action.id,
                "どのタスクを取るか",
                AutomationCfgKind::TaskFilter,
                true,
                None,
            )
            .expect("declare the setting");
            let answered =
                cfg_set(tx, placement.id, "どのタスクを取るか", Some("{\"status\":\"todo\"}"))
                    .expect("answer it");
            assert_eq!(answered.owner_kind, AutomationCfgOwner::Placement);
            assert_eq!(answered.owner_id, placement.id);
            assert_eq!(answered.kind, AutomationCfgKind::TaskFilter, "born from the declaration");
            assert!(answered.required);
            let declaration = read::automation_cfg_by_name(
                tx.conn(),
                AutomationCfgOwner::Action,
                action.id,
                "どのタスクを取るか",
            )
            .expect("read")
            .expect("the declaration");
            assert_eq!(declaration.value, None, "the action's row stays a declaration");
            let again =
                cfg_set(tx, placement.id, "どのタスクを取るか", Some("{\"status\":\"blocked\"}"))
                    .expect("answer it again");
            assert_eq!(again.id, answered.id, "the second answer rewrites the first row");
        });
    }

    /// Two placements of one action answer apart — the whole reason the answer is not the action's.
    #[test]
    fn one_action_placed_twice_is_answered_twice() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "取る");
            let there = placement_add(tx, automation.id, action.id).expect("place it again");
            cfg_add(tx, action.id, "どこまで", AutomationCfgKind::Text, false, None)
                .expect("declare it");
            cfg_set(tx, here.id, "どこまで", Some("\"全部\"")).expect("answer here");
            cfg_set(tx, there.id, "どこまで", Some("\"半分\"")).expect("answer there");
            let read_back = |placement_id: i64| {
                read::automation_cfg_by_name(
                    tx.conn(),
                    AutomationCfgOwner::Placement,
                    placement_id,
                    "どこまで",
                )
                .expect("read")
                .expect("the answer")
                .value
            };
            assert_eq!(read_back(here.id).as_deref(), Some("\"全部\""));
            assert_eq!(read_back(there.id).as_deref(), Some("\"半分\""));
        });
    }

    /// **A task filter naming an axis or a value that is not there is refused when it is written**
    /// (`AMB-T-5551`), not when a run reads it — and two `dim` values are two tokens, so naming two
    /// axes that are there goes through.
    #[test]
    fn a_task_filter_is_refused_for_an_axis_or_value_that_is_not_there() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "取る");
            cfg_add(tx, action.id, "受信箱", AutomationCfgKind::TaskFilter, true, None)
                .expect("declare the setting");
            for (axis, value) in [("テーマ", "メイン"), ("フェーズ", "運用第2期")] {
                let dim = crate::ops::dimension::add(
                    tx,
                    automation.project_id,
                    crate::ops::dimension::NewDimension {
                        name: axis.to_string(),
                        notes: String::new(),
                        cardinality: crate::model::DimensionCardinality::Single,
                        ordered: false,
                        role: crate::model::DimensionRole::None,
                        show_on_card: false,
                        required: false,
                        applies_to: crate::model::DimensionAppliesTo::Both,
                        sequential: false,
                        slug: None,
                    },
                )
                .expect("add the axis");
                crate::ops::dimension::value_add(tx, dim.id, value, None).expect("add the value");
            }
            cfg_set(
                tx,
                placement.id,
                "受信箱",
                Some(r#"{"dim":["テーマ=メイン","フェーズ=運用第2期"]}"#),
            )
            .expect("two axes that are there");
            assert!(cfg_set(tx, placement.id, "受信箱", Some(r#"{"dim":["テーマ=ない"]}"#)).is_err(), "no such value");
            assert!(cfg_set(tx, placement.id, "受信箱", Some(r#"{"dim":["ない=メイン"]}"#)).is_err(), "no such axis");
        });
    }

    /// **A renamed setting keeps every placement's answer** (`AMB-T-5657`): the answer is read by the
    /// declaration's name, so one left under the old name would drop out of view.
    #[test]
    fn a_renamed_setting_carries_every_placements_answer() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "数える");
            let there = placement_add(tx, automation.id, action.id).expect("place it again");
            let declared = cfg_add(tx, action.id, "数", AutomationCfgKind::Text, false, None)
                .expect("declare it");
            cfg_set(tx, here.id, "数", Some("\"abc\"")).expect("answer here");
            cfg_update(tx, declared.id, Some("個数"), None, None, None).expect("rename it");
            let answer = |placement_id: i64, name: &str| {
                read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, placement_id, name)
                    .expect("read")
            };
            assert_eq!(answer(here.id, "個数").and_then(|a| a.value).as_deref(), Some("\"abc\""));
            assert!(answer(here.id, "数").is_none(), "nothing is left under the old name");
            assert!(answer(there.id, "個数").is_none(), "an unanswered placement stays unanswered");
        });
    }

    /// A rename that would land an answer on a row already there is refused, and changes nothing; an
    /// answer is not renamed away from the name its action declares.
    #[test]
    fn a_rename_that_cannot_carry_the_answer_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "数える");
            let declared = cfg_add(tx, action.id, "数", AutomationCfgKind::Text, false, None)
                .expect("declare it");
            let answered = cfg_set(tx, placement.id, "数", Some("\"abc\"")).expect("answer it");
            assert!(
                cfg_update(tx, answered.id, Some("個数"), None, None, None).is_err(),
                "an answer takes its name from the declaration",
            );
            let old = cfg_add(tx, action.id, "個数", AutomationCfgKind::Text, false, None)
                .expect("declare the other");
            cfg_set(tx, placement.id, "個数", Some("\"def\"")).expect("answer the other");
            cfg_delete(tx, old.id).expect("its declaration goes, its answer stays");
            assert!(cfg_update(tx, declared.id, Some("個数"), None, None, None).is_err());
            let kept = read::automation_cfg(tx.conn(), declared.id).expect("read").expect("the row");
            assert_eq!(kept.name, "数", "the refused rename wrote nothing");
            let answer =
                read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, placement.id, "数")
                    .expect("read")
                    .expect("the answer");
            assert_eq!(answer.value.as_deref(), Some("\"abc\""));
        });
    }

    #[test]
    fn a_setting_nobody_declared_cannot_be_answered() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, placement) = mk_placed(tx, &automation, "実装する");
            assert!(cfg_set(tx, placement.id, "どのタスクを取るか", Some("{}")).is_err());
        });
    }

    /// **An answer is refused when it is not what its kind takes** — the task filter answered with a
    /// choice, which the take then read as no narrowing and took a person's task with (`AMB-T-5648`), a
    /// number below zero or not whole, a choice that is not listed, a string that is not one.
    #[test]
    fn an_answer_its_kind_does_not_take_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "取る");
            cfg_add(tx, action.id, "受信箱", AutomationCfgKind::TaskFilter, false, None).expect("filter");
            cfg_add(tx, action.id, "秒", AutomationCfgKind::Number, false, None).expect("number");
            cfg_add(tx, action.id, "どれ", AutomationCfgKind::Choice, false, Some(r#"["a","b"]"#))
                .expect("choice");
            cfg_add(tx, action.id, "観点", AutomationCfgKind::Text, false, None).expect("text");
            for (name, wrong) in [
                ("受信箱", r#""x""#),
                ("受信箱", "[]"),
                ("受信箱", r#"{"priority":3}"#),
                ("受信箱", r#"{"sort":"nowhere"}"#),
                ("受信箱", r#"{"nosuch":["x"]}"#),
                ("秒", "-5"),
                ("秒", "1.5"),
                ("秒", r#""5""#),
                ("どれ", r#""c""#),
                ("どれ", "1"),
                ("観点", "7"),
                ("観点", "not json"),
            ] {
                assert!(cfg_set(tx, placement.id, name, Some(wrong)).is_err(), "{name} took {wrong}");
            }
            for (name, right) in [
                ("受信箱", r#"{"priority":["high"],"sort":"due"}"#),
                ("秒", "0"),
                ("どれ", r#""b""#),
                ("観点", r#""速さ""#),
            ] {
                cfg_set(tx, placement.id, name, Some(right)).unwrap_or_else(|e| panic!("{name} {right}: {e}"));
            }
        });
    }

    /// **A choice list is a JSON array of distinct choices, at least one of them.**
    #[test]
    fn a_broken_list_of_choices_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            for broken in ["notjson", "[]", r#"["a","a"]"#, r#"["a",""]"#, r#"["a",1]"#, r#""a""#] {
                let refused = cfg_add(tx, action.id, "どれ", AutomationCfgKind::Choice, false, Some(broken));
                assert!(refused.is_err(), "{broken}");
            }
            let cfg = cfg_add(tx, action.id, "どれ", AutomationCfgKind::Choice, false, Some(r#"["a","b"]"#))
                .expect("a list that is one");
            assert!(cfg_update(tx, cfg.id, None, None, None, Some(Some("[]"))).is_err(), "nor by an update");
        });
    }

    #[test]
    fn a_list_of_choices_belongs_to_a_choice() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "実装する");
            assert!(cfg_add(
                tx,
                action.id,
                "どれ",
                AutomationCfgKind::Text,
                false,
                Some("[\"a\",\"b\"]")
            )
            .is_err());
            cfg_add(
                tx,
                action.id,
                "どれ",
                AutomationCfgKind::Choice,
                false,
                Some("[\"a\",\"b\"]"),
            )
            .expect("a choice carries its list");
        });
    }

    /// **Writing an action from one prompt declares the same names twice over** (`AMB-T-5310`): on the
    /// action, which is what a placement of it is wired by, and on the step, which is what the picture
    /// inside it is drawn with.
    #[test]
    fn an_action_written_from_one_prompt_declares_on_both_halves() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let action = action_from_prompt(
                tx,
                Some(automation.project_id),
                NewStep::new("点検する", "look"),
                &["直すところがある".to_string()],
                &[("差分".to_string(), AutomationPortKind::File, true)],
            )
            .expect("write the action");
            let step = only_step(tx, &action);
            assert_eq!(step.prompt, "look", "the prompt is the step's");
            assert_eq!(action.entry_step_id, Some(step.id));
            for owner in [AutomationOwner::Action, AutomationOwner::Step] {
                let owner_id = match owner {
                    AutomationOwner::Action => action.id,
                    AutomationOwner::Step => step.id,
                };
                assert_eq!(
                    exit_names(tx, owner, owner_id),
                    vec![
                        DONE_EXIT.to_string(),
                        ERROR_EXIT.to_string(),
                        "直すところがある".to_string()
                    ],
                );
                let port_owner = match owner {
                    AutomationOwner::Action => AutomationPortOwner::Action,
                    AutomationOwner::Step => AutomationPortOwner::Step,
                };
                let ins = read::automation_ports_of(
                    tx.conn(),
                    port_owner,
                    owner_id,
                    AutomationPortDirection::In,
                )
                .expect("read");
                assert_eq!(ins.len(), 1);
                assert_eq!(ins[0].name, "差分");
            }
        });
    }

    #[test]
    fn an_automation_reaches_its_own_projects_library_and_the_devices() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let mine = action_add(tx, Some(automation.project_id), "自前", "").expect("add action");
            let shared = action_add(tx, None, "共有", "").expect("add action");
            let other_project = mk_project(tx, "別の企画");
            let theirs = action_add(tx, Some(other_project), "他所", "").expect("add action");
            placement_add(tx, automation.id, mine.id).expect("mine");
            placement_add(tx, automation.id, shared.id).expect("shared");
            assert!(
                placement_add(tx, automation.id, theirs.id).is_err(),
                "another project's prompt is not read across the boundary",
            );
        });
    }

    /// The built-in of `key`, placed on an automation.
    fn builtin_placed(tx: &WriteTx<'_>, automation: &Automation, key: &str) -> AutomationPlacement {
        let action = automation_builtin::action(tx, key).expect("the built-in's action");
        placement_add(tx, automation.id, action.id).expect("place the built-in")
    }

    /// The built-in of `key`, placed on an automation with a role whose round starts at it.
    fn role_starts_at(tx: &WriteTx<'_>, automation: &Automation, key: &str) -> AutomationPlacement {
        let placed = builtin_placed(tx, automation, key);
        let new = NewRole { name: "起票".into(), entry_placement_id: Some(placed.id), ..NewRole::default() };
        role_add(tx, automation.id, new).expect("define a role");
        placed
    }

    /// What the launch check says about the role named `name`: that it starts nowhere, or at a step
    /// that takes no task.
    fn start_unmet(tx: &WriteTx<'_>, automation: &Automation, name: &str) -> Vec<automation_run::Unmet> {
        use automation_run::Unmet;
        automation_run::check(tx.conn(), automation.id, None, automation_run::nothing_asked(), None)
            .expect("check")
            .into_iter()
            .filter(|u| match u {
                Unmet::RoleStartsNowhere { role } | Unmet::RoleStartTakesNoTask { role, .. } => role == name,
                _ => false,
            })
            .collect()
    }

    /// **A role that starts nowhere is given the built-in that takes a task as its start** (`AMB-D-1123`):
    /// one placement of it is put on, the role starts there, and the launch check has nothing more to
    /// say about where the role starts.
    #[test]
    fn a_role_that_starts_nowhere_is_started_at_take_task() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            mk_placed(tx, &automation, "直す");
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() })
                .expect("a role");
            assert!(!start_unmet(tx, &automation, "さくら").is_empty(), "it starts nowhere yet");
            let before = read::automation_placement_ids(tx.conn(), automation.id).expect("read").len();

            let started = role_start_take_task(tx, role.id).expect("start the role");
            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            assert_eq!(started.placement.action_id, take.id);
            assert_eq!(started.placement.automation_id, automation.id);
            assert_eq!(started.role.entry_placement_id, Some(started.placement.id));
            assert_eq!(live_role(tx, role.id).expect("read").entry_placement_id, Some(started.placement.id));
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).expect("read").len(), before + 1);
            assert!(start_unmet(tx, &automation, "さくら").is_empty());
        });
    }

    /// **A role that already starts somewhere is refused**, and nothing is put on: its start is changed
    /// on the role, not by putting another built-in beside it.
    #[test]
    fn a_role_that_already_starts_is_not_started_again() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = role_starts_at(tx, &automation, "take_task");
            let role = read::automation_roles_of(tx.conn(), automation.id)
                .expect("read")
                .into_iter()
                .find(|r| r.entry_placement_id == Some(entry.id))
                .expect("the role starting there");
            let before = read::automation_placement_ids(tx.conn(), automation.id).expect("read");

            let refused = role_start_take_task(tx, role.id);
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).expect("read"), before);
            assert_eq!(live_role(tx, role.id).expect("read").entry_placement_id, Some(entry.id));
        });
    }

    /// A role of `automation` that starts by a trigger, starting nowhere yet.
    fn trigger_role(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRole {
        let new = NewRole { name: "さくら".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() };
        role_add(tx, automation.id, new).expect("a role started by a trigger")
    }

    /// **A role started by a trigger starts at the action picked for it** (`AMB-D-1127`): a written
    /// action or a built-in is put on, and the role starts there.
    #[test]
    fn a_role_started_by_a_trigger_starts_at_the_action_picked() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = trigger_role(tx, &automation);
            let fetch = automation_builtin::action(tx, "fetch").expect("built-in");

            let started = role_start_at(tx, role.id, fetch.id).expect("start the role");
            assert_eq!(started.placement.action_id, fetch.id);
            assert_eq!(started.placement.automation_id, automation.id);
            assert_eq!(started.role.entry_placement_id, Some(started.placement.id));
            assert_eq!(started.role.starts_by, RoleStart::Trigger);
            assert_eq!(live_role(tx, role.id).expect("read").entry_placement_id, Some(started.placement.id));
        });
    }

    /// **The built-in that takes a task is not a start for a role started by a trigger**
    /// (`AMB-D-1132`), and a role started by a task is not given another start: each is refused, and
    /// nothing is put on.
    #[test]
    fn a_start_that_does_not_fit_how_the_role_starts_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let by_trigger = trigger_role(tx, &automation);
            let by_task = role_add(tx, automation.id, NewRole { name: "山田".into(), ..NewRole::default() })
                .expect("a role started by a task");
            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            let written = action_add(tx, Some(automation.project_id), "調べる", "").expect("add action");
            let before = read::automation_placement_ids(tx.conn(), automation.id).expect("read");

            for refused in [
                role_start_at(tx, by_trigger.id, take.id),
                role_start_take_task(tx, by_trigger.id),
                role_start_at(tx, by_task.id, written.id),
                role_start_new(tx, by_task.id, ActionShelf::Project, "決める"),
            ] {
                assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            }
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).expect("read"), before);
            assert_eq!(live_role(tx, by_trigger.id).expect("read").entry_placement_id, None);
            assert_eq!(live_role(tx, by_task.id).expect("read").entry_placement_id, None);
        });
    }

    /// **A role started by a trigger that already starts somewhere is refused**, and nothing is put on.
    #[test]
    fn a_role_started_by_a_trigger_is_not_started_again() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = trigger_role(tx, &automation);
            let written = action_add(tx, Some(automation.project_id), "調べる", "").expect("add action");
            let first = role_start_at(tx, role.id, written.id).expect("start the role");
            let before = read::automation_placement_ids(tx.conn(), automation.id).expect("read");

            let refused = role_start_at(tx, role.id, written.id);
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            assert_eq!(read::automation_placement_ids(tx.conn(), automation.id).expect("read"), before);
            assert_eq!(live_role(tx, role.id).expect("read").entry_placement_id, Some(first.placement.id));
        });
    }

    /// **An action made on the spot is a role's start in the same write**: it is born still being
    /// written, in the library picked, and the role starts at its placement.
    #[test]
    fn a_role_started_by_a_trigger_starts_at_an_action_made_for_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = trigger_role(tx, &automation);

            let started = role_start_new(tx, role.id, ActionShelf::Project, "次の仕事を決める").expect("start");
            let action = read::automation_action(tx.conn(), started.placement.action_id)
                .expect("read")
                .expect("the action made");
            assert_eq!(action.name, "次の仕事を決める");
            assert_eq!(action.project_id, Some(automation.project_id));
            assert!(action.draft, "born still being written");
            assert_eq!(started.role.entry_placement_id, Some(started.placement.id));
        });
    }

    /// **An automation kept only to be written out is not given a start either**, and nothing is put on.
    #[test]
    fn a_role_of_an_automation_kept_for_export_is_not_started() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let role = role_add(tx, automation.id, NewRole { name: "さくら".into(), ..NewRole::default() })
                .expect("a role");
            let old = Automation { export_only: true, ..automation.clone() };
            emit_update(tx, record::automation(&automation), record::automation(&old))
                .expect("written before automations had roles");

            match role_start_take_task(tx, role.id) {
                Err(Error::Invalid(msg)) => assert!(msg.to_string().contains("kept only to be written out"), "{msg}"),
                other => panic!("not refused as kept for export: {other:?}"),
            }
            assert!(read::automation_placement_ids(tx.conn(), automation.id).expect("read").is_empty());
            assert_eq!(live_role(tx, role.id).expect("read").entry_placement_id, None);
        });
    }

    /// **Anything goes on first** (`AMB-D-1123`): an automation has no entry of its own, so the first
    /// placement is an ordinary one — a written action as well as any built-in — and the last comes off
    /// like any other.
    #[test]
    fn any_action_goes_on_first_and_any_comes_off_last() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let written = action_add(tx, Some(automation.project_id), "調べる", "").expect("add action");
            let first = placement_add(tx, automation.id, written.id).expect("a written action goes on first");
            let close = builtin_placed(tx, &automation, "close_task");
            placement_delete(tx, first.id).expect("the first comes off while another is on");
            placement_delete(tx, close.id).expect("the last comes off");
            assert!(read::automation_placement_ids(tx.conn(), automation.id).unwrap().is_empty());
        });
    }

    /// **The first action after a role's start that files a task brings the built-in that closes it**
    /// (`AMB-T-5797`): put on after the action's done way out, ending the run — and only where nothing
    /// the reader decided would be undone by it.
    #[test]
    fn the_first_action_after_filing_a_task_brings_the_one_that_closes_it() {
        use crate::ops::automation_builtin_make::MADE_AND_TAKEN;
        let on = AutomationPictureOwner::Automation;
        let action = |tx: &WriteTx<'_>, automation: &Automation| {
            action_from_prompt(tx, Some(automation.project_id), NewStep::new("書く", "write it"), &[], &[])
                .expect("write the action")
        };
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = role_starts_at(tx, &automation, "make_task");
            let write = action(tx, &automation);
            let placed = placement_insert_at_exit(tx, entry.id, Some(MADE_AND_TAKEN), write.id).expect("place");
            let closer = close_after_filed(tx, entry.id, Some(MADE_AND_TAKEN), &placed)
                .expect("close")
                .expect("put on");
            let close = automation_builtin::action(tx, "close_task").expect("built-in");
            assert_eq!(closer.action_id, close.id);
            let out = read::automation_edges_from(tx.conn(), on, placed.id).unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].to_id, Some(closer.id), "the action's done way out goes to it");
            let end = read::automation_edges_from(tx.conn(), on, closer.id).unwrap();
            assert_eq!(end.len(), 1);
            assert_eq!(end[0].ends, AutomationEnds::Done, "and it ends the run");

            // A second action after the start finds the task already closed on the picture.
            let again = action(tx, &automation);
            let other = placement_add(tx, automation.id, again.id).expect("place");
            assert!(close_after_filed(tx, entry.id, Some(MADE_AND_TAKEN), &other).unwrap().is_none());
        });
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = role_starts_at(tx, &automation, "make_task");
            let write = action(tx, &automation);
            let placed = placement_insert_at_exit(tx, entry.id, Some(ERROR_EXIT), write.id).expect("place");
            assert!(
                close_after_filed(tx, entry.id, Some(ERROR_EXIT), &placed).unwrap().is_none(),
                "not after the start's error way out",
            );
        });
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = role_starts_at(tx, &automation, "take_task");
            let write = action(tx, &automation);
            let placed = placement_insert_at_exit(tx, entry.id, Some("着手した"), write.id).expect("place");
            assert!(
                close_after_filed(tx, entry.id, Some("着手した"), &placed).unwrap().is_none(),
                "a start that takes a task is left to the reader",
            );
        });
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let entry = role_starts_at(tx, &automation, "make_task");
            let write = action(tx, &automation);
            let placed = placement_insert_at_exit(tx, entry.id, Some(MADE_AND_TAKEN), write.id).expect("place");
            edge_add(tx, on, placed.id, None, EdgeTarget::Halt, None).expect("decided");
            assert!(
                close_after_filed(tx, entry.id, Some(MADE_AND_TAKEN), &placed).unwrap().is_none(),
                "a done way out the reader decided is left alone",
            );
        });
    }

    #[test]
    fn deleting_a_step_clears_the_actions_entry_and_takes_the_edges_naming_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            let step = only_step(tx, &action);
            step_delete(tx, step.id).expect("delete the step");
            let after = live_action(tx, action.id).expect("read it back");
            assert_eq!(after.entry_step_id, None);
            assert!(
                read::automation_exit_ids(tx.conn(), AutomationOwner::Step, step.id)
                    .expect("read")
                    .is_empty(),
                "its ways out went with it",
            );
        });
    }

    /// `AMB-T-5517`: the first step written into an empty action becomes its entry, and a later one does
    /// not take the entry away from it.
    #[test]
    fn the_first_step_of_an_action_is_its_entry() {
        with_tx(|tx| {
            let action = action_add(tx, None, "取る", "").expect("add action");
            let first = step_add(tx, action.id, NewStep::new("一つ目", "one")).expect("add step");
            assert_eq!(live_action(tx, action.id).unwrap().entry_step_id, Some(first.id));
            step_add(tx, action.id, NewStep::new("二つ目", "two")).expect("add step");
            assert_eq!(
                live_action(tx, action.id).unwrap().entry_step_id,
                Some(first.id),
                "a second step leaves the entry where it was",
            );
        });
    }

    /// A program named by its full path, wherever this machine keeps one.
    fn a_program() -> String {
        std::env::temp_dir().join("check.sh").to_string_lossy().into_owned()
    }

    fn a_script(timeout_minutes: Option<i64>) -> NewScript {
        NewScript {
            program: a_program(),
            args: vec!["--filter".into(), "a b".into(), String::new()],
            timeout_minutes,
        }
    }

    /// `AMB-D-1016`: a script step keeps its program, its arguments as they were written — spaces and
    /// an empty one included — and its timeout, and reads back as it was saved.
    #[test]
    fn a_script_step_reads_back_as_it_was_saved() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(
                tx,
                action.id,
                NewStep { script: Some(a_script(Some(90))), ..NewStep::new("CI を待つ", "") },
            )
            .expect("add a script step");
            let saved = StepScript {
                program: a_program(),
                args: vec!["--filter".into(), "a b".into(), String::new()],
                timeout_minutes: 90,
            };
            assert_eq!(step.script.as_ref(), Some(&saved));
            assert_eq!(live_step(tx, step.id).unwrap().script, Some(saved));

            let agents = step_add(tx, action.id, NewStep::new("読む", "read")).expect("add step");
            assert_eq!(live_step(tx, agents.id).unwrap().script, None, "a step an agent carries out is not one");
        });
    }

    /// A script whose timeout is not written runs for the default, and one over the ceiling, or under a
    /// minute, is refused.
    #[test]
    fn a_script_runs_for_thirty_minutes_unless_told_and_never_past_six_hours() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let script = |t| NewStep { script: Some(a_script(t)), ..NewStep::new("待つ", "") };
            let step = step_add(tx, action.id, script(None)).expect("add a script step");
            assert_eq!(step.script.map(|s| s.timeout_minutes), Some(DEFAULT_SCRIPT_TIMEOUT_MINUTES));
            assert_eq!(DEFAULT_SCRIPT_TIMEOUT_MINUTES, 30);
            assert_eq!(MAX_SCRIPT_TIMEOUT_MINUTES, 360);
            step_add(tx, action.id, script(Some(MAX_SCRIPT_TIMEOUT_MINUTES))).expect("six hours is allowed");
            for refused in [MAX_SCRIPT_TIMEOUT_MINUTES + 1, 0, -5] {
                assert!(
                    matches!(step_add(tx, action.id, script(Some(refused))), Err(Error::Invalid(_))),
                    "{refused} minutes"
                );
            }
        });
    }

    /// A program not named by its full path is refused, and so is an argument of more than one line.
    #[test]
    fn a_script_names_its_program_by_its_full_path_and_one_argument_a_line() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            for program in ["check.sh", "scripts/check.sh", ""] {
                let new = NewScript { program: program.into(), args: Vec::new(), timeout_minutes: None };
                assert!(
                    matches!(
                        step_add(tx, action.id, NewStep { script: Some(new), ..NewStep::new("待つ", "") }),
                        Err(Error::Invalid(_))
                    ),
                    "{program:?}"
                );
            }
            let two_lines = NewScript { program: a_program(), args: vec!["a\nb".into()], timeout_minutes: None };
            assert!(matches!(
                step_add(tx, action.id, NewStep { script: Some(two_lines), ..NewStep::new("待つ", "") }),
                Err(Error::Invalid(_))
            ));
        });
    }

    /// A step is turned into a script and back by rewriting it, and the rest of it is left as it was.
    #[test]
    fn a_step_is_turned_into_a_script_and_back() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(tx, action.id, NewStep::new("待つ", "wait")).expect("add step");
            let update = |script| {
                step_update(tx, step.id, None, None, None, None, None, None, None, None, None, script, None, None)
            };
            update(Some(Some(a_script(None)))).expect("make it a script");
            let read = live_step(tx, step.id).unwrap();
            assert_eq!(read.script.map(|s| s.timeout_minutes), Some(DEFAULT_SCRIPT_TIMEOUT_MINUTES));
            assert_eq!(read.prompt, "wait");

            update(None).expect("leave the script alone");
            assert!(live_step(tx, step.id).unwrap().script.is_some());

            let refused = NewScript { timeout_minutes: Some(361), ..a_script(None) };
            assert!(matches!(update(Some(Some(refused))), Err(Error::Invalid(_))));

            update(Some(None)).expect("back to an agent's step");
            assert_eq!(live_step(tx, step.id).unwrap().script, None);
        });
    }

    /// **A step says how long it is expected to take, or takes the default**: it is written between 1
    /// and six hours, refused outside that, and put back on the default by clearing it.
    #[test]
    fn a_step_says_how_long_it_is_expected_to_take_or_takes_the_default() {
        with_tx(|tx| {
            assert_eq!(crate::model::DEFAULT_EXPECTED_MINUTES, 10);
            assert_eq!(MAX_EXPECTED_MINUTES, 360);
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let expecting = |m| NewStep { expected_minutes: m, ..NewStep::new("書く", "write") };
            let step = step_add(tx, action.id, expecting(None)).expect("add step");
            assert_eq!(live_step(tx, step.id).unwrap().expected_minutes, None, "unwritten, it is the default");
            let written = step_add(tx, action.id, expecting(Some(MAX_EXPECTED_MINUTES))).expect("six hours");
            assert_eq!(live_step(tx, written.id).unwrap().expected_minutes, Some(MAX_EXPECTED_MINUTES));
            for refused in [MAX_EXPECTED_MINUTES + 1, 0, -5] {
                assert!(
                    matches!(step_add(tx, action.id, expecting(Some(refused))), Err(Error::Invalid(_))),
                    "{refused} minutes"
                );
            }

            let update = |minutes| {
                step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, minutes, None)
            };
            update(Some(Some(20))).expect("write it");
            assert_eq!(live_step(tx, step.id).unwrap().expected_minutes, Some(20));
            update(None).expect("leave it alone");
            assert_eq!(live_step(tx, step.id).unwrap().expected_minutes, Some(20));
            assert!(matches!(update(Some(Some(0))), Err(Error::Invalid(_))));
            assert_eq!(live_step(tx, step.id).unwrap().expected_minutes, Some(20), "a refusal writes nothing");
            update(Some(None)).expect("back on the default");
            assert_eq!(live_step(tx, step.id).unwrap().expected_minutes, None);
        });
    }

    /// **A version saved before steps said how long they take is still the action as it stands**: a
    /// step that says nothing writes no `expected_minutes` into the version's JSON, so an older version,
    /// which has no such key, is not taken for unsaved work.
    #[test]
    fn a_step_that_says_nothing_of_its_time_leaves_a_saved_version_saved() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            let saved = action_save(tx, action.id).expect("save");
            assert!(!saved.steps.contains("expected_minutes"), "{}", saved.steps);
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, Some(Some(20)), None)
                .expect("write how long it takes");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "a written time is part of the version");
            assert!(action_save(tx, action.id).expect("save again").steps.contains("\"expected_minutes\":20"));
        });
    }

    /// **A step is put in a clean room and taken out by its switch**, written when it is added or
    /// afterwards, and the rest of the step is left as it was.
    #[test]
    fn a_step_is_put_in_a_clean_room_and_taken_out() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let plain = step_add(tx, action.id, NewStep::new("書く", "write")).expect("add step");
            assert!(!plain.clean_room, "a step starts outside one");
            let born = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("add a step in a clean room");
            assert!(live_step(tx, born.id).unwrap().clean_room);

            let update = |clean_room| {
                step_update(tx, plain.id, None, None, None, None, None, None, None, None, None, None, None, clean_room)
            };
            update(Some(true)).expect("put it in one");
            let read = live_step(tx, plain.id).unwrap();
            assert!(read.clean_room);
            assert_eq!(read.prompt, "write");
            update(None).expect("leave it alone");
            assert!(live_step(tx, plain.id).unwrap().clean_room);
            update(Some(false)).expect("take it out");
            assert!(!live_step(tx, plain.id).unwrap().clean_room);
        });
    }

    /// **A clean room may wait for a person** (`AMB-D-1227`): what a person types into the pane is
    /// something they chose to hand over, so the two switches are written together.
    #[test]
    fn a_step_in_a_clean_room_may_wait_for_a_person() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(tx, action.id, NewStep { clean_room: true, interactive: true, ..NewStep::new("聞く", "ask") })
                .expect("add an interactive step in a clean room");
            let read = live_step(tx, step.id).unwrap();
            assert!(read.clean_room && read.interactive);
        });
    }

    /// **Only a step an agent carries out runs in a clean room**: a script written with the switch is
    /// refused, whichever of the two is there first, and so is a built-in. Taking the script off in the
    /// same update lets the switch through.
    #[test]
    fn a_script_or_a_builtin_step_is_not_put_in_a_clean_room() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let both = NewStep { clean_room: true, script: Some(a_script(Some(5))), ..NewStep::new("待つ", "") };
            assert!(matches!(step_add(tx, action.id, both), Err(Error::Invalid(_))), "a script and the switch at once");

            let update = |id, script, clean_room| {
                step_update(tx, id, None, None, None, None, None, None, None, None, None, script, None, clean_room)
            };
            let script = step_add(tx, action.id, NewStep { script: Some(a_script(None)), ..NewStep::new("走らせる", "") })
                .expect("add a script step");
            assert!(matches!(update(script.id, None, Some(true)), Err(Error::Invalid(_))), "a script step put in one");
            assert!(!live_step(tx, script.id).unwrap().clean_room, "a refusal writes nothing");
            update(script.id, Some(None), Some(true)).expect("the script taken off, and the switch on");
            let read = live_step(tx, script.id).unwrap();
            assert!(read.clean_room && read.script.is_none());

            let roomed = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("add a step in a clean room");
            assert!(
                matches!(update(roomed.id, Some(Some(a_script(None))), None), Err(Error::Invalid(_))),
                "a script given to a step in one"
            );
            assert_eq!(live_step(tx, roomed.id).unwrap().script, None);
            update(roomed.id, Some(Some(a_script(None))), Some(false)).expect("the switch off, and the script on");

            // A built-in's step is refused before this is read (`rewritable`), so the check is read alone.
            let builtin = AutomationStep {
                name: "stamp".into(),
                builtin: Some("test_stamp".into()),
                clean_room: true,
                ..AutomationStep::default()
            };
            assert!(matches!(checked_clean_room(&builtin), Err(Error::Invalid(_))));
        });
    }

    /// **A step in a clean room has no port that carries a task**: an input or an output of `task_take` or
    /// `task_make` is refused on it, whether declared or changed to, and a step that has one is not put in
    /// a clean room until the port is gone. A step outside one, and an action, declare them as before.
    #[test]
    fn a_step_in_a_clean_room_has_no_task_port() {
        with_tx(|tx| {
            let (into, out) = (AutomationPortDirection::In, AutomationPortDirection::Out);
            let (take, make) = (AutomationPortKind::TaskTake, AutomationPortKind::TaskMake);
            let value = AutomationPortKind::Value;
            let (on_step, on_exit) = (AutomationPortOwner::Step, AutomationPortOwner::Exit);
            let refused = |r: Result<AutomationPort>| matches!(r, Err(Error::Invalid(_)));
            let done_of = |step_id| {
                read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step_id, None)
                    .unwrap()
                    .expect("the done way out")
            };

            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let roomed = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("add a step in a clean room");
            let done = done_of(roomed.id);
            for kind in [take, make] {
                assert!(refused(port_add(tx, on_step, roomed.id, into, "タスク", kind, false)), "an input of {kind:?}");
            }
            assert!(refused(port_add(tx, on_exit, done.id, out, "タスク", make, false)), "an output of task_make");
            let plain_in = port_add(tx, on_step, roomed.id, into, "仕様", value, false).expect("a value input");
            let plain_out = port_add(tx, on_exit, done.id, out, "結果", value, false).expect("a value output");
            for port in [&plain_in, &plain_out] {
                assert!(
                    refused(port_update(tx, port.id, None, Some(make), None, None, None, None, None)),
                    "{} changed to task_make",
                    port.name
                );
                assert_eq!(live_port(tx, port.id).unwrap().kind, value, "a refusal writes nothing");
            }

            let update = |id, clean_room| {
                step_update(tx, id, None, None, None, None, None, None, None, None, None, None, None, clean_room)
            };
            let step = step_add(tx, action.id, NewStep::new("書く", "write")).expect("add step");
            let input = port_add(tx, on_step, step.id, into, "タスク", take, false)
                .expect("a task input outside a clean room");
            assert!(matches!(update(step.id, Some(true)), Err(Error::Invalid(_))), "a step with a task input");
            assert!(!live_step(tx, step.id).unwrap().clean_room, "a refusal writes nothing");
            port_delete(tx, input.id).expect("take the input off");
            let output = port_add(tx, on_exit, done_of(step.id).id, out, "作った", make, false)
                .expect("a task output outside a clean room");
            assert!(matches!(update(step.id, Some(true)), Err(Error::Invalid(_))), "a step with a task output");
            port_delete(tx, output.id).expect("take the output off");
            update(step.id, Some(true)).expect("put it in one once the ports are gone");

            port_add(tx, AutomationPortOwner::Action, action.id, into, "タスク", take, false)
                .expect("an action's input is not a step's");
        });
    }

    /// **A version saved before steps said whether they run in a clean room is still the action as it
    /// stands**: a step outside one writes no `clean_room` into the version's JSON, so an older version,
    /// which has no such key, is not taken for unsaved work. A step in one writes it, and reads it back.
    #[test]
    fn a_step_outside_a_clean_room_leaves_a_saved_version_saved() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            let saved = action_save(tx, action.id).expect("save");
            assert!(!saved.steps.contains("clean_room"), "{}", saved.steps);
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("put it in a clean room");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "the switch is part of the version");
            let saved = action_save(tx, action.id).expect("save again");
            assert!(saved.steps.contains("\"clean_room\":true"), "{}", saved.steps);
            let steps: Vec<AutomationStep> = serde_json::from_str(&saved.steps).expect("read the version back");
            assert!(steps.iter().find(|s| s.id == step.id).expect("the step").clean_room);
        });
    }

    /// **A step is handed files to read one by one**, each by a name unique within the step and a path
    /// inside its working folder, and they are rewritten and taken off one by one. A path out of the
    /// folder, an absolute one and a folder are refused, and a refusal writes nothing.
    #[test]
    fn a_step_is_handed_files_to_read_and_they_are_rewritten() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(tx, action.id, NewStep::new("読む", "read")).expect("add step");
            let plan = step_file_add(tx, step.id, "計画", "docs/plan.md").expect("hand it the plan");
            let notes = step_file_add(tx, step.id, " メモ ", "./notes.md").expect("hand it the notes");
            assert_eq!(notes.name, "メモ");
            let listed: Vec<String> =
                read::automation_step_files_of(tx.conn(), step.id).unwrap().into_iter().map(|f| f.name).collect();
            assert_eq!(listed, ["計画", "メモ"], "in the order they were handed");

            for refused in ["", "/etc/hosts", "../plan.md", "docs/../../plan.md", "docs/", "."] {
                assert!(
                    matches!(step_file_add(tx, step.id, "別", refused), Err(Error::Invalid(_))),
                    "{refused:?}"
                );
            }
            assert!(matches!(step_file_add(tx, step.id, "計画", "other.md"), Err(Error::Invalid(_))), "a name taken");
            assert!(matches!(step_file_update(tx, notes.id, Some("計画"), None, None), Err(Error::Invalid(_))));
            assert!(matches!(step_file_update(tx, notes.id, None, Some("../x"), None), Err(Error::Invalid(_))));
            assert_eq!(read::automation_step_file(tx.conn(), notes.id).unwrap().unwrap(), notes, "a refusal writes nothing");

            let rewritten = step_file_update(tx, notes.id, Some("覚え書き"), Some("memo.md"), None).expect("rewrite");
            assert_eq!((rewritten.name.as_str(), rewritten.path.as_str()), ("覚え書き", "memo.md"));
            step_file_update(tx, plan.id, Some("計画"), None, None).expect("keep its own name");
            step_file_delete(tx, plan.id).expect("take it off");
            assert_eq!(read::automation_step_files_of(tx.conn(), step.id).unwrap(), vec![rewritten]);

            step_delete(tx, step.id).expect("delete the step");
            assert!(read::automation_step_file(tx.conn(), notes.id).unwrap().is_none(), "the files go with the step");
        });
    }

    /// **Only a file output says where its file is put back and what it is named with**, whichever of the
    /// kind and the place is written first. Taking them off in the same update lets the kind change.
    #[test]
    fn only_a_file_output_says_where_its_file_goes() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(tx, action.id, NewStep::new("書く", "write")).expect("add step");
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .unwrap()
                .expect("the done way out");
            let out = AutomationPortDirection::Out;
            let file = port_add(tx, AutomationPortOwner::Exit, exit.id, out, "計画", AutomationPortKind::File, false)
                .expect("a file output");
            assert_eq!((file.place_at.clone(), file.ext.clone()), (None, None), "it says nothing at first");
            let set = port_update(tx, file.id, None, None, None, Some(Some("docs/plan.md")), Some(Some(".json")), None, None)
                .expect("say where it goes");
            assert_eq!(set.place_at.as_deref(), Some("docs/plan.md"));
            assert_eq!(set.ext.as_deref(), Some(".json"));
            for (place_at, ext) in [(Some(Some("/tmp/plan.md")), None), (Some(Some("../plan.md")), None), (None, Some(Some("json"))), (None, Some(Some(".")))] {
                assert!(
                    matches!(port_update(tx, file.id, None, None, None, place_at, ext, None, None), Err(Error::Invalid(_))),
                    "{place_at:?} {ext:?}"
                );
            }
            assert!(
                matches!(port_update(tx, file.id, None, Some(AutomationPortKind::Value), None, None, None, None, None), Err(Error::Invalid(_))),
                "a value does not go anywhere"
            );
            let value = port_update(tx, file.id, None, Some(AutomationPortKind::Value), None, Some(None), Some(None), None, None)
                .expect("taken off, and the kind changed");
            assert_eq!((value.place_at, value.ext), (None, None));

            let input = port_add(tx, AutomationPortOwner::Step, step.id, AutomationPortDirection::In, "仕様", AutomationPortKind::File, false)
                .expect("a file input");
            assert!(
                matches!(port_update(tx, input.id, None, None, None, Some(Some("spec.md")), None, None, None), Err(Error::Invalid(_))),
                "an input is not put back anywhere"
            );
        });
    }

    /// **A version saved before steps were handed files, or outputs said where their files go, is still
    /// the action as it stands**: an output that says nothing writes no `place_at` or `ext`, and a step
    /// handed nothing holds `[]`, so an older version is not taken for unsaved work. Handing a file or
    /// saying where one goes is unsaved until saved, is held by the version, and is thrown away with the
    /// draft.
    #[test]
    fn files_to_read_and_where_a_file_goes_are_part_of_a_version() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .unwrap()
                .expect("the done way out");
            let out = AutomationPortDirection::Out;
            let file = port_add(tx, AutomationPortOwner::Exit, exit.id, out, "計画", AutomationPortKind::File, false)
                .expect("a file output");
            let saved = action_save(tx, action.id).expect("save");
            assert_eq!(saved.files, "[]");
            assert!(!saved.ports.contains("place_at") && !saved.ports.contains("\"ext\""), "{}", saved.ports);
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let read_one = step_file_add(tx, step.id, "仕様", "spec.md").expect("hand it a file");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "a file handed is part of the version");
            action_discard(tx, action.id).expect("throw it away");
            assert!(read::automation_step_file(tx.conn(), read_one.id).unwrap().is_none());
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            port_update(tx, file.id, None, None, None, Some(Some("docs/plan.md")), None, None, None).expect("say where it goes");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "where it goes is part of the version");
            let read_one = step_file_add(tx, step.id, "仕様", "spec.md").expect("hand it a file");
            let saved = action_save(tx, action.id).expect("save again");
            let files: Vec<AutomationStepFile> = serde_json::from_str(&saved.files).expect("read the files back");
            assert_eq!(files, vec![read_one.clone()]);
            let ports: Vec<AutomationPort> = serde_json::from_str(&saved.ports).expect("read the ports back");
            let kept = ports.iter().find(|p| p.id == file.id).expect("the output");
            assert_eq!(kept.place_at.as_deref(), Some("docs/plan.md"));

            step_file_delete(tx, read_one.id).expect("take it off");
            port_update(tx, file.id, None, None, None, Some(None), None, None, None).expect("take the place off");
            action_discard(tx, action.id).expect("go back to the version");
            assert_eq!(read::automation_step_file(tx.conn(), read_one.id).unwrap(), Some(read_one), "back under its id");
            assert_eq!(live_port(tx, file.id).unwrap().place_at.as_deref(), Some("docs/plan.md"));
        });
    }

    /// **A clean-room step says where each of its files goes inside the room** (`AMB-D-1240`): an input
    /// carrying a value or a file, a file output of one of its ways out, and a file it is handed, each at
    /// a path of its own, folders and all. An empty path, an absolute one, a `..` and a folder are
    /// refused, as is a path that overlaps another of the same step — the same file whatever its upper
    /// and lower case, or one sitting where the other makes a folder. Outputs of different ways out may
    /// name the same file (`AMB-D-1245`), but not one where the other makes a folder. A value output, an
    /// output on the error way out, an action's input and a step outside a clean room say none. A refusal
    /// writes nothing.
    #[test]
    fn a_clean_room_step_says_where_its_files_go_inside_the_room() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("a step in a clean room");
            let (into, out) = (AutomationPortDirection::In, AutomationPortDirection::Out);
            let (value, file) = (AutomationPortKind::Value, AutomationPortKind::File);
            let score = port_add(tx, AutomationPortOwner::Step, step.id, into, "楽譜", value, true).expect("input");
            let sample = port_add(tx, AutomationPortOwner::Step, step.id, into, "見本", file, false).expect("input");
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .unwrap()
                .expect("the done way out");
            let clean = port_add(tx, AutomationPortOwner::Exit, done.id, out, "清書", file, true).expect("output");
            let points = port_add(tx, AutomationPortOwner::Exit, done.id, out, "点数", value, true).expect("output");
            let spec = step_file_add(tx, step.id, "仕様", "docs/spec.md").expect("a file to read");
            assert_eq!(score.room_path, None, "a port says nothing at first");
            assert_eq!(spec.room_path, None, "and so does a file");

            let set = port_update(tx, score.id, None, None, None, None, None, Some(Some("src/score.abc")), None).expect("set");
            assert_eq!(set.room_path.as_deref(), Some("src/score.abc"));
            assert_eq!(live_port(tx, score.id).unwrap().room_path.as_deref(), Some("src/score.abc"), "read back");
            let set = step_file_update(tx, spec.id, None, None, Some(Some("docs/spec.md"))).expect("set");
            assert_eq!(set.room_path.as_deref(), Some("docs/spec.md"));
            port_update(tx, clean.id, None, None, None, None, None, Some(Some("out/clean.abc")), None).expect("an output");

            let refused = |port: i64, path: &str| {
                matches!(port_update(tx, port, None, None, None, None, None, Some(Some(path)), None), Err(Error::Invalid(_)))
            };
            for path in ["", "  ", "/tmp/sample.abc", "../sample.abc", "src/../../sample.abc", "src/", "."] {
                assert!(refused(sample.id, path), "{path:?}");
            }
            for path in ["src/score.abc", "SRC/Score.ABC", "./src/score.abc", "src", "src/score.abc/more", "Docs/Spec.md"] {
                assert!(refused(sample.id, path), "overlaps: {path:?}");
            }
            assert!(refused(points.id, "points.txt"), "a value output's file is Amenbo's to name");
            let error = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, Some(ERROR_EXIT))
                .unwrap()
                .expect("the error way out");
            let why = port_add(tx, AutomationPortOwner::Exit, error.id, out, "経緯", file, false).expect("output");
            assert!(refused(why.id, "why.md"), "a step that fell over writes nothing in the room");
            let taken = step_file_update(tx, spec.id, None, None, Some(Some("OUT/clean.abc")));
            assert!(matches!(taken, Err(Error::Invalid(_))), "a file overlaps an output too");

            let twin = port_add(tx, AutomationPortOwner::Exit, done.id, out, "控え", file, false).expect("output");
            assert!(refused(twin.id, "OUT/clean.abc"), "two outputs of one way out may not share a file");
            let found = exit_add(tx, AutomationOwner::Step, step.id, Some("見つけた")).expect("another way out");
            let other = port_add(tx, AutomationPortOwner::Exit, found.id, out, "清書", file, true).expect("output");
            for path in ["out", "out/clean.abc/more.abc", "src/score.abc", "docs/spec.md"] {
                assert!(refused(other.id, path), "a folder, an input and a file stay refused: {path:?}");
            }
            let shared = port_update(tx, other.id, None, None, None, None, None, Some(Some("OUT/clean.abc")), None)
                .expect("an output of another way out may name the same file");
            assert_eq!(shared.room_path.as_deref(), Some("OUT/clean.abc"));
            port_delete(tx, other.id).expect("take it off");
            exit_delete(tx, found.id).expect("take the way out off");
            assert_eq!(live_port(tx, sample.id).unwrap().room_path, None, "a refusal writes nothing");
            assert_eq!(live_port(tx, points.id).unwrap().room_path, None);
            assert_eq!(live_step_file(tx, spec.id).unwrap().room_path.as_deref(), Some("docs/spec.md"));

            let set = port_update(tx, sample.id, None, None, None, None, None, Some(Some("src/sample/one.abc")), None)
                .expect("a folder of its own");
            assert_eq!(set.room_path.as_deref(), Some("src/sample/one.abc"));
            let kept = port_update(tx, sample.id, Some("例"), None, None, None, None, None, None).expect("rename it");
            assert_eq!(kept.room_path.as_deref(), Some("src/sample/one.abc"), "a rename keeps the path");
            let changed = port_update(tx, clean.id, None, Some(value), None, None, None, None, None);
            assert!(matches!(changed, Err(Error::Invalid(_))), "a value output under a path is refused");
            let cleared = port_update(tx, score.id, None, None, None, None, None, Some(None), None).expect("take it off");
            assert_eq!(cleared.room_path, None);
            port_update(tx, sample.id, None, None, None, None, None, Some(Some("src/score.abc")), None)
                .expect("a path taken off is free again");

            let outside = step_add(tx, action.id, NewStep::new("書く", "write")).expect("a step outside");
            let input = port_add(tx, AutomationPortOwner::Step, outside.id, into, "下書き", value, true).expect("input");
            assert!(refused(input.id, "draft.md"), "no room is made for a step outside one");
            let read_one = step_file_add(tx, outside.id, "メモ", "memo.md").expect("a file to read");
            let refused_file = step_file_update(tx, read_one.id, None, None, Some(Some("memo.md")));
            assert!(matches!(refused_file, Err(Error::Invalid(_))));
            let of_action = port_add(tx, AutomationPortOwner::Action, action.id, into, "前から", value, false)
                .expect("an action's input");
            assert!(refused(of_action.id, "before.md"), "an action is not run in a room");

            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(false))
                .expect("out of the clean room");
            assert_eq!(live_port(tx, sample.id).unwrap().room_path.as_deref(), Some("src/score.abc"), "kept");
        });
    }

    /// **Two paths inside the clean room overlap** where they name the same file whatever its upper and
    /// lower case, or where one sits where the other makes a folder — and not where they only begin alike.
    #[test]
    fn paths_inside_the_room_overlap_on_the_same_file_and_on_a_folder() {
        for (a, b) in [
            ("score.abc", "score.abc"),
            ("score.abc", "Score.ABC"),
            ("./src/score.abc", "src/score.abc"),
            ("src", "src/score.abc"),
            ("SRC/score.abc", "src"),
            ("ノート.md", "ノート.md"),
        ] {
            assert!(room_paths_overlap(a, b), "{a} {b}");
        }
        for (a, b) in [("src/score.abc", "src/score.abc.bak"), ("src", "src2/score.abc"), ("a/b.md", "b/a.md")] {
            assert!(!room_paths_overlap(a, b), "{a} {b}");
        }
    }

    /// **An action is saved only where each file of its clean-room steps says where it goes inside the
    /// room** (`AMB-D-1240`), its first save and every one after. Where a path goes is part of the
    /// version, and comes back with the draft thrown away.
    #[test]
    fn an_action_is_saved_only_where_its_clean_room_files_say_where_they_go() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("into a clean room");
            let into = AutomationPortDirection::In;
            let score = port_add(tx, AutomationPortOwner::Step, step.id, into, "楽譜", AutomationPortKind::File, false)
                .expect("an input");
            let spec = step_file_add(tx, step.id, "仕様", "docs/spec.md").expect("a file to read");
            let error = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, Some(ERROR_EXIT))
                .unwrap()
                .expect("the error way out");
            let (out, file) = (AutomationPortDirection::Out, AutomationPortKind::File);
            port_add(tx, AutomationPortOwner::Exit, error.id, out, "経緯", file, false)
                .expect("an output on the error way out, which has no file in the room");

            let refused = action_save(tx, action.id);
            assert!(matches!(&refused, Err(Error::Invalid(m)) if m.to_string().contains("楽譜")), "{refused:?}");
            port_update(tx, score.id, None, None, None, None, None, Some(Some("score.abc")), None).expect("say where");
            assert!(matches!(action_save(tx, action.id), Err(Error::Invalid(_))), "the file says nothing yet");
            step_file_update(tx, spec.id, None, None, Some(Some("spec.md"))).expect("say where");
            let saved = action_save(tx, action.id).expect("save");
            let ports: Vec<AutomationPort> = serde_json::from_str(&saved.ports).expect("read the ports back");
            let held = ports.iter().find(|p| p.id == score.id).expect("the input");
            assert_eq!(held.room_path.as_deref(), Some("score.abc"));
            let files: Vec<AutomationStepFile> = serde_json::from_str(&saved.files).expect("read the files back");
            assert_eq!(files[0].room_path.as_deref(), Some("spec.md"));
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            port_update(tx, score.id, None, None, None, None, None, Some(Some("src/score.abc")), None).expect("move it");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "where it goes is part of the version");
            action_discard(tx, action.id).expect("go back to the version");
            assert_eq!(live_port(tx, score.id).unwrap().room_path.as_deref(), Some("score.abc"));

            port_update(tx, score.id, None, None, None, None, None, Some(None), None).expect("take it off");
            let refused = action_save(tx, action.id);
            assert!(
                matches!(&refused, Err(Error::Invalid(m)) if m.to_string().contains("楽譜")),
                "an action saved before is asked too: {refused:?}"
            );
        });
    }

    /// **A save lets outputs of different ways out of a clean-room step name the same file**
    /// (`AMB-D-1245`): only one way out is taken, so its outputs read the file alone.
    #[test]
    fn a_save_lets_outputs_of_different_ways_out_share_a_file_in_the_room() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("into a clean room");
            let (out, file) = (AutomationPortDirection::Out, AutomationPortKind::File);
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .unwrap()
                .expect("the done way out");
            let found = exit_add(tx, AutomationOwner::Step, step.id, Some("見つけた")).expect("another way out");
            let ends = EdgeTarget::Exit(Some(DONE_EXIT.into()));
            edge_add(tx, AutomationPictureOwner::Action, step.id, Some("見つけた"), ends, None)
                .expect("lead the way out out of the action");
            let plan = port_add(tx, AutomationPortOwner::Exit, done.id, out, "計画", file, true).expect("output");
            let again = port_add(tx, AutomationPortOwner::Exit, found.id, out, "計画", file, true).expect("output");
            port_update(tx, plan.id, None, None, None, None, None, Some(Some("plan.md")), None).expect("say where");
            port_update(tx, again.id, None, None, None, None, None, Some(Some("Plan.md")), None).expect("the same file");
            action_save(tx, action.id).expect("outputs of different ways out share a file");
        });
    }

    /// **A file output of a clean-room step rewrites a file of its room in place** (`AMB-D-1245`): an
    /// input of the step carrying a file, or a file the step is handed. A value input, an input or a file
    /// of another step, a value output, an input, an output on the error way out and a step outside a
    /// clean room are refused, as is a second output of one way out rewriting the same file — an output of
    /// another way out may. An output that rewrites says no path of its own, and stays a file output. The
    /// file it rewrites is neither taken off nor made to carry a value while it does. A refusal writes
    /// nothing.
    #[test]
    fn a_file_output_of_a_clean_room_step_rewrites_a_file_of_its_room() {
        with_tx(|tx| {
            let action = action_add(tx, None, "直す", "").expect("add action");
            let step = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("直す", "fix") })
                .expect("a step in a clean room");
            let (into, out) = (AutomationPortDirection::In, AutomationPortDirection::Out);
            let (value, file) = (AutomationPortKind::Value, AutomationPortKind::File);
            let (on_step, on_exit) = (AutomationPortOwner::Step, AutomationPortOwner::Exit);
            let draft = port_add(tx, on_step, step.id, into, "下書き", file, true).expect("an input");
            let note = port_add(tx, on_step, step.id, into, "注意", value, true).expect("an input");
            let spec = step_file_add(tx, step.id, "仕様", "docs/spec.md").expect("a file to read");
            let way = |step_id: i64, name: Option<&str>| {
                read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step_id, name)
                    .unwrap()
                    .expect("the way out")
            };
            let done = way(step.id, None);
            let fixed = port_add(tx, on_exit, done.id, out, "清書", file, true).expect("an output");
            let points = port_add(tx, on_exit, done.id, out, "点数", value, true).expect("an output");
            let rewrite = |port: i64, source: AutomationRewrite| {
                port_update(tx, port, None, None, None, None, None, None, Some(Some(source)))
            };
            let refused = |r: Result<AutomationPort>| matches!(r, Err(Error::Invalid(_)));

            let set = rewrite(fixed.id, AutomationRewrite::Input(draft.id)).expect("rewrite an input");
            assert_eq!(set.rewrites, Some(AutomationRewrite::Input(draft.id)));
            assert_eq!(set.room_path, None, "it says no path of its own");
            assert_eq!(live_port(tx, fixed.id).unwrap().rewrites, Some(AutomationRewrite::Input(draft.id)), "read back");

            assert!(refused(rewrite(points.id, AutomationRewrite::Input(draft.id))), "a value output rewrites nothing");
            assert!(refused(rewrite(draft.id, AutomationRewrite::File(spec.id))), "nor does an input");
            assert!(refused(rewrite(fixed.id, AutomationRewrite::Input(note.id))), "a value is never rewritten");
            assert!(refused(rewrite(fixed.id, AutomationRewrite::Input(fixed.id))), "an output is not an input");
            assert!(refused(rewrite(fixed.id, AutomationRewrite::File(spec.id + 1000))), "a file not there");
            let why = port_add(tx, on_exit, way(step.id, Some(ERROR_EXIT)).id, out, "経緯", file, false)
                .expect("an output on the error way out");
            assert!(refused(rewrite(why.id, AutomationRewrite::File(spec.id))), "a step that fell over writes nothing");

            let copy = port_add(tx, on_exit, done.id, out, "控え", file, false).expect("an output");
            assert!(
                refused(rewrite(copy.id, AutomationRewrite::Input(draft.id))),
                "one output of a way out rewrites a given file"
            );
            let set = rewrite(copy.id, AutomationRewrite::File(spec.id)).expect("rewrite a file the step is handed");
            assert_eq!(set.rewrites, Some(AutomationRewrite::File(spec.id)));
            let found = exit_add(tx, AutomationOwner::Step, step.id, Some("見つけた")).expect("another way out");
            let again = port_add(tx, on_exit, found.id, out, "清書", file, true).expect("an output");
            rewrite(again.id, AutomationRewrite::Input(draft.id)).expect("an output of another way out may");

            let both = port_update(tx, fixed.id, None, None, None, None, None, Some(Some("out/clean.abc")), None);
            assert!(refused(both), "an output that rewrites says no path of its own");
            let path_first = port_add(tx, on_exit, found.id, out, "写し", file, false).expect("an output");
            port_update(tx, path_first.id, None, None, None, None, None, Some(Some("out/copy.md")), None).expect("a path");
            assert!(refused(rewrite(path_first.id, AutomationRewrite::File(spec.id))), "a path said first stays refused");
            let swapped =
                port_update(tx, path_first.id, None, None, None, None, None, Some(None), Some(Some(AutomationRewrite::File(spec.id))))
                    .expect("the path taken off as the file is named");
            assert_eq!((swapped.room_path, swapped.rewrites), (None, Some(AutomationRewrite::File(spec.id))));
            let changed = port_update(tx, fixed.id, None, Some(value), None, None, None, None, None);
            assert!(refused(changed), "an output that rewrites stays a file output");

            let other = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("another step in a clean room");
            let theirs = port_add(tx, on_step, other.id, into, "原稿", file, true).expect("its input");
            let their_file = step_file_add(tx, other.id, "仕様", "docs/spec.md").expect("its file");
            assert!(refused(rewrite(copy.id, AutomationRewrite::Input(theirs.id))), "an input of another step");
            assert!(refused(rewrite(copy.id, AutomationRewrite::File(their_file.id))), "a file of another step");
            let outside = step_add(tx, action.id, NewStep::new("書く", "write")).expect("a step outside");
            let its_input = port_add(tx, on_step, outside.id, into, "原稿", file, true).expect("its input");
            let its_output = port_add(tx, on_exit, way(outside.id, None).id, out, "清書", file, true).expect("output");
            assert!(refused(rewrite(its_output.id, AutomationRewrite::Input(its_input.id))), "no room is made for it");
            assert_eq!(live_port(tx, copy.id).unwrap().rewrites, Some(AutomationRewrite::File(spec.id)), "unchanged");
            assert_eq!(live_port(tx, points.id).unwrap().rewrites, None, "a refusal writes nothing");

            assert!(refused(port_update(tx, draft.id, None, Some(value), None, None, None, None, None)), "keeps a file");
            assert!(matches!(port_delete(tx, draft.id), Err(Error::Invalid(_))), "an input rewritten stays");
            assert!(matches!(step_file_delete(tx, spec.id), Err(Error::Invalid(_))), "and so does a file");

            let kept = port_update(tx, fixed.id, Some("直したもの"), None, None, None, None, None, None).expect("rename");
            assert_eq!(kept.rewrites, Some(AutomationRewrite::Input(draft.id)), "a rename keeps what it rewrites");
            let cleared = port_update(tx, fixed.id, None, None, None, None, None, None, Some(None)).expect("take it off");
            assert_eq!(cleared.rewrites, None);
            port_update(tx, fixed.id, None, None, None, None, None, Some(Some("out/clean.abc")), None)
                .expect("a path of its own again");
            port_delete(tx, again.id).expect("take off the other output");
            port_update(tx, draft.id, None, Some(value), None, None, None, None, None)
                .expect("an input nothing rewrites may carry a value");

            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(false))
                .expect("out of the clean room");
            assert_eq!(live_port(tx, copy.id).unwrap().rewrites, Some(AutomationRewrite::File(spec.id)), "kept");
        });
    }

    /// **A save asks each output that rewrites a file of the room for that file** (`AMB-D-1245`): it says
    /// no path of its own and is saved, with what it rewrites part of the version, but one whose file is
    /// no longer one it may rewrite is refused.
    #[test]
    fn a_save_asks_each_output_that_rewrites_a_file_for_the_file() {
        with_tx(|tx| {
            let action = action_add(tx, None, "直す", "").expect("add action");
            let step = fill(tx, action.id);
            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("into a clean room");
            let (into, out, file) =
                (AutomationPortDirection::In, AutomationPortDirection::Out, AutomationPortKind::File);
            let draft = port_add(tx, AutomationPortOwner::Step, step.id, into, "下書き", file, false).expect("input");
            port_update(tx, draft.id, None, None, None, None, None, Some(Some("draft.md")), None).expect("say where");
            let done = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, step.id, None)
                .unwrap()
                .expect("the done way out");
            let fixed = port_add(tx, AutomationPortOwner::Exit, done.id, out, "清書", file, true).expect("output");

            let refused = action_save(tx, action.id);
            assert!(matches!(&refused, Err(Error::Invalid(m)) if m.to_string().contains("清書")), "{refused:?}");
            let source = AutomationRewrite::Input(draft.id);
            port_update(tx, fixed.id, None, None, None, None, None, None, Some(Some(source))).expect("rewrite it");
            let saved = action_save(tx, action.id).expect("an output that rewrites says no path of its own");
            let ports: Vec<AutomationPort> = serde_json::from_str(&saved.ports).expect("read the ports back");
            let held = ports.iter().find(|p| p.id == fixed.id).expect("the output");
            assert_eq!(held.rewrites, Some(source), "what it rewrites is part of the version");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let before = live_port(tx, draft.id).unwrap();
            let after = AutomationPort { kind: AutomationPortKind::Value, ..before.clone() };
            emit_update(tx, record::automation_port(&before), record::automation_port(&after))
                .expect("a row that drifted behind the checks");
            let refused = action_save(tx, action.id);
            assert!(matches!(&refused, Err(Error::Invalid(m)) if m.to_string().contains("下書き")), "{refused:?}");
        });
    }

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    /// **A clean-room step is handed MCP servers one by one**, each by a name unique within the step, and
    /// they are rewritten and taken off one by one. A step outside a clean room, a name the agent could
    /// not call a tool by, and Amenbo's own server are refused, and a refusal writes nothing. A step
    /// handed one cannot be taken out of its clean room until it is taken off, and the servers go with
    /// the step.
    #[test]
    fn a_clean_room_step_is_handed_mcp_servers_and_they_are_rewritten() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let plain = step_add(tx, action.id, NewStep::new("書く", "write")).expect("add a step");
            assert!(
                matches!(step_mcp_add(tx, plain.id, "lint", "lint-mcp", &[], &[]), Err(Error::Invalid(_))),
                "only a clean room is handed a server"
            );
            let step = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("読む", "read") })
                .expect("add a clean-room step");
            let lint = step_mcp_add(tx, step.id, " lint ", " lint-mcp ", &strings(&["--stdio"]), &strings(&["check", " fix "]))
                .expect("hand it a linter");
            assert_eq!((lint.name.as_str(), lint.command.as_str()), ("lint", "lint-mcp"));
            assert_eq!((lint.args.clone(), lint.tools.clone()), (strings(&["--stdio"]), strings(&["check", "fix"])));
            let spell = step_mcp_add(tx, step.id, "spell", "/opt/spell/bin/server", &[], &[]).expect("and every tool of another");
            let listed: Vec<String> =
                read::automation_step_mcps_of(tx.conn(), step.id).unwrap().into_iter().map(|m| m.name).collect();
            assert_eq!(listed, ["lint", "spell"], "in the order they were handed");
            assert_eq!(read::automation_step_mcp(tx.conn(), lint.id).unwrap(), Some(lint.clone()), "read back as written");

            for (name, command, args, tools) in [
                ("", "x", vec![], vec![]),
                ("lint", "x", vec![], vec![]),
                ("with space", "x", vec![], vec![]),
                ("Amenbo", "x", vec![], vec![]),
                ("other", "", vec![], vec![]),
                ("other", "x", vec![], strings(&["a b"])),
                ("other", "x", vec![], strings(&["check", "check"])),
                ("other", "amenbo", strings(&["mcp"]), vec![]),
                ("other", "/Applications/Amenbo.app/Contents/MacOS/amenbo-dev", strings(&["mcp"]), vec![]),
            ] {
                assert!(
                    matches!(step_mcp_add(tx, step.id, name, command, &args, &tools), Err(Error::Invalid(_))),
                    "{name:?} {command:?} {args:?} {tools:?}"
                );
            }
            assert!(matches!(step_mcp_update(tx, spell.id, Some("lint"), None, None, None), Err(Error::Invalid(_))));
            assert!(matches!(
                step_mcp_update(tx, spell.id, None, Some("amenbo"), Some(strings(&["mcp"]).as_slice()), None),
                Err(Error::Invalid(_))
            ));
            assert_eq!(read::automation_step_mcp(tx.conn(), spell.id).unwrap(), Some(spell.clone()), "a refusal writes nothing");

            let rewritten = step_mcp_update(tx, spell.id, Some("words"), Some("words-mcp"), Some(&[][..]), Some(strings(&["look_up"]).as_slice()))
                .expect("rewrite");
            assert_eq!(
                (rewritten.name.as_str(), rewritten.command.as_str(), rewritten.args.is_empty(), rewritten.tools.clone()),
                ("words", "words-mcp", true, strings(&["look_up"]))
            );
            step_mcp_update(tx, lint.id, Some("lint"), None, None, None).expect("keep its own name");

            let take_out = |tx: &WriteTx<'_>| {
                step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(false))
            };
            assert!(matches!(take_out(tx), Err(Error::Invalid(_))), "it is handed servers");
            step_mcp_delete(tx, lint.id).expect("take one off");
            assert_eq!(read::automation_step_mcps_of(tx.conn(), step.id).unwrap(), vec![rewritten.clone()]);
            step_delete(tx, step.id).expect("delete the step");
            assert!(read::automation_step_mcp(tx.conn(), rewritten.id).unwrap().is_none(), "the servers go with the step");

            let empty = step_add(tx, action.id, NewStep { clean_room: true, ..NewStep::new("空", "") }).expect("add");
            step_update(tx, empty.id, None, None, None, None, None, None, None, None, None, None, None, Some(false))
                .expect("a step handed none comes out of its clean room");
        });
    }

    /// **A version saved before steps were handed MCP servers is still the action as it stands**: it
    /// holds `[]`, so an older version is not taken for unsaved work. Handing a server is unsaved until
    /// saved, is held by the version, and is thrown away with the draft.
    #[test]
    fn mcp_servers_are_part_of_a_version() {
        with_tx(|tx| {
            let action = action_add(tx, None, "確かめる", "").expect("add action");
            let step = fill(tx, action.id);
            step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("into a clean room");
            let saved = action_save(tx, action.id).expect("save");
            assert_eq!(saved.mcp, "[]");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let lint = step_mcp_add(tx, step.id, "lint", "lint-mcp", &[], &[]).expect("hand it a server");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "a server handed is part of the version");
            action_discard(tx, action.id).expect("throw it away");
            assert!(read::automation_step_mcp(tx.conn(), lint.id).unwrap().is_none());
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let lint = step_mcp_add(tx, step.id, "lint", "lint-mcp", &strings(&["--stdio"]), &strings(&["check"]))
                .expect("hand it a server");
            let saved = action_save(tx, action.id).expect("save again");
            let held: Vec<AutomationStepMcp> = serde_json::from_str(&saved.mcp).expect("read the servers back");
            assert_eq!(held, vec![lint.clone()]);

            step_mcp_delete(tx, lint.id).expect("take it off");
            action_discard(tx, action.id).expect("go back to the version");
            assert_eq!(read::automation_step_mcp(tx.conn(), lint.id).unwrap(), Some(lint), "back under its id");
        });
    }

    /// `AMB-T-5517`: deleting the entry hands it to the first of the steps left, in list order — not
    /// to the oldest, and not to none.
    #[test]
    fn deleting_the_entry_step_hands_the_entry_to_the_first_one_left() {
        with_tx(|tx| {
            let action = action_add(tx, None, "取る", "").expect("add action");
            let first = step_add(tx, action.id, NewStep::new("一つ目", "one")).expect("add step");
            let second = step_add(tx, action.id, NewStep::new("二つ目", "two")).expect("add step");
            let third = step_add(tx, action.id, NewStep::new("三つ目", "three")).expect("add step");
            step_move(tx, third.id, Position::Top).expect("move the third to the top");
            step_delete(tx, first.id).expect("delete the entry");
            assert_eq!(live_action(tx, action.id).unwrap().entry_step_id, Some(third.id));
            step_delete(tx, second.id).expect("delete a step that is not the entry");
            assert_eq!(live_action(tx, action.id).unwrap().entry_step_id, Some(third.id));
        });
    }

    #[test]
    fn deleting_an_automation_takes_everything_built_onto_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, one) = mk_placed(tx, &automation, "取る");
            let (_, two) = mk_placed(tx, &automation, "実装する");
            crate::ops::test_support::start_at(tx, automation.id, one.id);
            edge_add(
                tx,
                AutomationPictureOwner::Automation,
                one.id,
                None,
                EdgeTarget::Go(two.id),
                None,
            )
            .expect("add edge");
            delete(tx, automation.id).expect("delete the automation");
            assert!(read::automation(tx.conn(), automation.id).expect("read").is_none());
            assert!(read::automation_placement_ids(tx.conn(), automation.id)
                .expect("read")
                .is_empty());
            assert!(
                read::automation_action(tx.conn(), action.id).expect("read").is_some(),
                "the library outlives any one picture",
            );
        });
    }

    #[test]
    fn a_library_action_standing_on_a_picture_is_not_deleted() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "点検");
            let refused = action_delete(tx, action.id).expect_err("placed");
            // The row it is pressed on shows the refusal in the reader's language, so it names itself
            // and carries the count its sentence is written with.
            assert_eq!(refused.code(), "invalid_action_still_placed");
            let fields: Vec<_> = refused.fields().expect("values ride along").iter().collect();
            assert_eq!(fields, vec![("count", "1")]);
            placement_delete(tx, placement.id).expect("take the placement off");
            action_delete(tx, action.id).expect("now it goes");
            assert!(
                read::automation_exit_ids(tx.conn(), AutomationOwner::Action, action.id)
                    .expect("read")
                    .is_empty(),
                "its ways out went with it",
            );
            assert!(
                read::automation_action_step_ids(tx.conn(), action.id).expect("read").is_empty(),
                "and so did the steps inside it",
            );
        });
    }

    /// The rows one JSON field of a saved version holds.
    fn saved<T: serde::de::DeserializeOwned>(json: &str) -> Vec<T> {
        serde_json::from_str(json).expect("a saved version reads back")
    }

    /// **A saved version is the action as it stood**, every row under its own id, and writing on in the
    /// action afterwards leaves it as it was.
    #[test]
    fn a_saved_version_keeps_the_action_as_it_stood() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(
                tx,
                Some(project),
                NewStep::new("点検する", "見る"),
                &["直すところがある".to_string()],
                &[("差分".to_string(), AutomationPortKind::File, true)],
            )
            .expect("write the action");
            let step = only_step(tx, &action);
            let fix = exit_id(tx, AutomationOwner::Step, step.id, Some("直すところがある"));
            let found = port_add(
                tx,
                AutomationPortOwner::Exit,
                fix,
                AutomationPortDirection::Out,
                "指摘",
                AutomationPortKind::Value,
                true,
            )
            .expect("declare an output");
            cfg_add(tx, action.id, "リポジトリの場所", AutomationCfgKind::Folder, true, None)
                .expect("declare a setting");

            let first = action_version_add(tx, action.id).expect("save");
            assert_eq!(first.version, 1);
            assert_eq!(first.entry_step_id, Some(step.id));
            let steps: Vec<AutomationStep> = saved(&first.steps);
            assert_eq!(
                steps.iter().map(|s| (s.id, s.prompt.as_str())).collect::<Vec<_>>(),
                vec![(step.id, "見る")]
            );
            let mut exits: Vec<i64> = saved::<AutomationExit>(&first.exits).iter().map(|e| e.id).collect();
            exits.sort_unstable();
            let owners = [(AutomationOwner::Action, action.id), (AutomationOwner::Step, step.id)];
            let mut live: Vec<i64> = owners
                .into_iter()
                .flat_map(|(owner, id)| read::automation_exit_ids(tx.conn(), owner, id).expect("read"))
                .collect();
            live.sort_unstable();
            assert_eq!(exits, live, "the ways out of the action and of its step");
            let ports: Vec<AutomationPort> = saved(&first.ports);
            assert!(ports.iter().any(|p| p.id == found.id), "the output on the step's way out");
            assert_eq!(
                ports.iter().filter(|p| p.direction == AutomationPortDirection::In).count(),
                2,
                "the action's input and the step's"
            );
            let cfgs: Vec<AutomationCfg> = saved(&first.cfgs);
            assert_eq!(cfgs.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["リポジトリの場所"]);
            let edges: Vec<AutomationEdge> = saved(&first.edges);
            let live_edges =
                read::automation_edge_ids(tx.conn(), AutomationPictureOwner::Action, action.id).expect("read");
            assert_eq!(edges.len(), live_edges.len());
            let wires: Vec<AutomationWire> = saved(&first.wires);
            assert_eq!(wires.len(), 1, "the input carried from the action into the step");

            let prompt = Some("もう一度見る");
            step_update(tx, step.id, None, prompt, None, None, None, None, None, None, None, None, None, None)
                .expect("write on");
            port_delete(tx, found.id).expect("take the output away");
            let second = action_version_add(tx, action.id).expect("save again");
            assert_eq!(second.version, 2);
            assert_eq!(saved::<AutomationStep>(&second.steps)[0].prompt, "もう一度見る");
            assert!(!saved::<AutomationPort>(&second.ports).iter().any(|p| p.id == found.id));

            let latest = read::automation_action_version_latest(tx.conn(), action.id).expect("read");
            assert_eq!(latest.map(|v| v.version), Some(2));
            assert_eq!(saved::<AutomationStep>(&first.steps)[0].prompt, "見る", "the first stays as saved");
        });
    }

    /// **An action saves once what is inside it is ready**, asked with the action on no picture: an input
    /// wired in from the action itself counts where the action declares it, and nobody has to be chosen
    /// for its step. One that is not ready is refused with its reasons and leaves no version behind.
    #[test]
    fn an_action_saves_once_what_is_inside_it_is_ready() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(
                tx,
                Some(project),
                NewStep::new("点検する", "見る"),
                &[],
                &[("差分".to_string(), AutomationPortKind::File, true)],
            )
            .expect("write the action");
            let step = only_step(tx, &action);
            let again = exit_add(tx, AutomationOwner::Step, step.id, Some("やり直す")).expect("exit");

            let err = action_save(tx, action.id).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a save that cannot go ahead is not_ready") };
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationOpenExit)],
            );
            let fields: Vec<(&str, &str)> = msg.parts()[0].fields().iter().collect();
            let inside = step.id.to_string();
            assert!(fields.contains(&("inside_step", inside.as_str())), "{fields:?}");
            assert!(!fields.iter().any(|(k, _)| *k == "placement"), "the action is asked on no picture");
            assert!(read::automation_action_version_ids(tx.conn(), action.id).expect("read").is_empty());

            exit_delete(tx, again.id).expect("take the way out off");
            let first = action_save(tx, action.id).expect("save");
            assert_eq!(first.version, 1);
        });
    }

    /// An action with no step to open is not saved, and a built-in is not saved by hand.
    #[test]
    fn an_empty_action_and_a_built_in_are_not_saved() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let empty = action_add(tx, Some(project), "空", "").expect("add");
            let Error::NotReady(msg) = action_save(tx, empty.id).expect_err("refused") else {
                panic!("an empty action is not_ready")
            };
            assert_eq!(msg.code(), Some(ErrorCode::NotReadyActionSave), "a save is refused as a save");
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyActionSaveEmpty)],
            );
            assert!(msg.parts()[0].en().contains("'空' has no step to start at"), "{}", msg.parts()[0].en());

            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            assert!(matches!(action_save(tx, take.id), Err(Error::Invalid(_))));
        });
    }

    /// **What is written inside the action after a save is unsaved until the next one**, and a save with
    /// nothing written since adds no version.
    #[test]
    fn an_action_save_takes_the_draft_and_what_is_written_after_it_waits_for_the_next() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let empty = action_add(tx, Some(project), "空", "").expect("add");
            assert!(!action_unsaved(tx.conn(), empty.id).expect("unsaved"), "nothing to save yet");

            let action = action_from_prompt(tx, Some(project), NewStep::new("点検する", "見る"), &[], &[])
                .expect("write the action");
            let step = only_step(tx, &action);
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "never saved");
            let first = action_save(tx, action.id).expect("save");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));
            let again = action_save(tx, action.id).expect("save with nothing written");
            assert_eq!(again.id, first.id, "nothing written since, so no new version");

            action_update(tx, action.id, Some("見直す"), None).expect("rename");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"), "the name is not part of a version");
            let prompt = Some("もう一度見る");
            step_update(tx, step.id, None, prompt, None, None, None, None, None, None, None, None, None, None)
                .expect("write on the step");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "a step is saved with its action");
            let second = action_save(tx, action.id).expect("save again");
            assert_eq!(second.version, 2);
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));
        });
    }

    /// **Discarding puts what is inside the action back as it was saved**, every row under its own id:
    /// a step added since goes, one deleted since comes back, and one rewritten is written back.
    #[test]
    fn an_action_discard_goes_back_to_the_saved_version() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(tx, Some(project), NewStep::new("点検する", "見る"), &[], &[])
                .expect("write the action");
            let step = only_step(tx, &action);
            assert!(action_discard(tx, action.id).is_err(), "nothing saved to go back to");
            let first = action_save(tx, action.id).expect("save");
            assert_eq!(action_discard(tx, action.id).expect("nothing to discard").id, first.id);

            let prompt = Some("もう一度見る");
            step_update(tx, step.id, None, prompt, None, None, None, None, None, None, None, None, None, None)
                .expect("write on the step");
            let added = step_add(tx, action.id, NewStep::new("直す", "直す")).expect("add a step");
            action_update(tx, action.id, Some("見直す"), None).expect("rename");
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let back = action_discard(tx, action.id).expect("discard");
            assert_eq!(back.id, first.id);
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));
            assert_eq!(live_step(tx, step.id).expect("read").prompt, "見る");
            assert!(read::automation_action_step(tx.conn(), added.id).expect("read").is_none());
            let kept = live_action(tx, action.id).expect("read");
            assert_eq!(kept.name, "見直す", "the name is not part of a version");

            step_delete(tx, step.id).expect("delete the step");
            action_discard(tx, action.id).expect("discard");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));
            assert_eq!(live_action(tx, action.id).expect("read").entry_step_id, Some(step.id));
            assert_eq!(live_step(tx, step.id).expect("read").id, step.id, "back under its own id");

            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            assert!(matches!(action_discard(tx, take.id), Err(Error::Invalid(_))));
        });
    }

    /// **One run at a time is part of a version**: turning it on leaves the action unsaved, saving copies
    /// it into the version a show of the saved side reads, and discarding puts it back.
    #[test]
    fn one_run_at_a_time_is_saved_with_the_action() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(tx, Some(project), NewStep::new("点検する", "見る"), &[], &[])
                .expect("write the action");
            let first = action_save(tx, action.id).expect("save");
            assert!(!first.one_at_a_time, "off unless asked");

            assert!(action_set_one_at_a_time(tx, action.id, true).expect("turn it on").one_at_a_time);
            assert!(action_unsaved(tx.conn(), action.id).expect("unsaved"), "a change to the version");
            let shown = crate::ops::automation_view::action_saved_detail(tx.conn(), action.id)
                .expect("show")
                .expect("the action");
            assert!(!shown.action.one_at_a_time, "the saved side reads version 1");

            let second = action_save(tx, action.id).expect("save again");
            assert_eq!((second.version, second.one_at_a_time), (2, true));
            let shown = crate::ops::automation_view::action_saved_detail(tx.conn(), action.id)
                .expect("show")
                .expect("the action");
            assert!(shown.action.one_at_a_time, "the saved side reads version 2");

            action_set_one_at_a_time(tx, action.id, false).expect("turn it off");
            action_discard(tx, action.id).expect("discard");
            assert!(live_action(tx, action.id).expect("read").one_at_a_time, "back as version 2 holds it");
            assert!(!action_unsaved(tx.conn(), action.id).expect("unsaved"));

            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            assert!(action_set_one_at_a_time(tx, take.id, true).is_err(), "a built-in is not written on");
        });
    }

    /// **Discarding puts the automation back as it was saved** — a placement added since goes, one
    /// deleted since comes back under its own id, and so does where its role starts its round.
    #[test]
    fn an_automation_discard_goes_back_to_the_saved_version() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "点検");
            let role = crate::ops::test_support::start_at(tx, automation.id, here.id);
            assert!(discard(tx, automation.id).is_err(), "nothing saved to go back to");
            let first = version_add(tx, automation.id).expect("save");
            assert_eq!(discard(tx, automation.id).expect("nothing to discard").id, first.id);

            placement_delete(tx, here.id).expect("delete the placement");
            let (_, there) = mk_placed(tx, &automation, "直す");
            crate::ops::test_support::start_at(tx, automation.id, there.id);
            assert!(unsaved(tx.conn(), automation.id).expect("unsaved"));

            let back = discard(tx, automation.id).expect("discard");
            assert_eq!(back.id, first.id);
            assert!(!unsaved(tx.conn(), automation.id).expect("unsaved"));
            assert!(read::automation_placement(tx.conn(), there.id).expect("read").is_none());
            assert_eq!(live_placement(tx, here.id).expect("read").action_id, action.id);
            assert_eq!(live_role(tx, role).expect("read").entry_placement_id, Some(here.id));

            placement_delete(tx, here.id).expect("delete the placement");
            action_delete(tx, action.id).expect("delete the action placed nowhere now");
            let refused = discard(tx, automation.id);
            assert!(matches!(refused, Err(Error::Invalid(_))), "it would stand on nothing");
        });
    }

    /// A placement stands on the newest version there is when it is put down, and keeps it after the
    /// action is saved again; one put down before any save, and a built-in's, stand on none.
    #[test]
    fn a_placement_stands_on_the_newest_version_when_it_is_put_down() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let take = automation_builtin::action(tx, "take_task").expect("built-in");
            let first = placement_add(tx, automation.id, take.id).expect("place the built-in");
            assert_eq!(first.version, None, "a built-in's action is already one version");
            let (action, unsaved) = mk_placed(tx, &automation, "点検");
            assert_eq!(unsaved.version, None, "nobody has saved the action yet");
            action_version_add(tx, action.id).expect("save");
            let saved = placement_add(tx, automation.id, action.id).expect("place it again");
            assert_eq!(saved.version, Some(1));
            action_version_add(tx, action.id).expect("save again");
            let kept = read::automation_placement(tx.conn(), saved.id).expect("read").expect("there");
            assert_eq!(kept.version, Some(1), "a placement is not moved onto a newer version by itself");
            assert!(action_version_add(tx, take.id).is_err(), "a built-in is not saved by hand");
        });
    }

    /// **A line on an automation names a placement's ways out and inputs as the version it stands on
    /// declares them** — one written into the action since is not there to name.
    #[test]
    fn a_line_on_a_placement_names_what_its_version_declares() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let action =
                action_from_prompt(tx, Some(automation.project_id), NewStep::new("点検", "見る"), &[], &[])
                    .expect("write the action");
            let (into, out_of, value) =
                (AutomationPortDirection::In, AutomationPortDirection::Out, AutomationPortKind::Value);
            let done = exit_id(tx, AutomationOwner::Action, action.id, None);
            port_add(tx, AutomationPortOwner::Exit, done, out_of, "結果", value, false).expect("an output");
            port_add(tx, AutomationPortOwner::Action, action.id, into, "前から", value, false).expect("an input");
            action_version_add(tx, action.id).expect("save");
            let first = placement_add(tx, automation.id, action.id).expect("place it");
            let second = placement_add(tx, automation.id, action.id).expect("place it again");
            assert_eq!((first.version, second.version), (Some(1), Some(1)));
            exit_add(tx, AutomationOwner::Action, action.id, Some("直す")).expect("a way out written since");
            port_add(tx, AutomationPortOwner::Action, action.id, into, "指摘", value, false)
                .expect("an input written since");

            let on = AutomationPictureOwner::Automation;
            assert!(
                edge_add(tx, on, first.id, Some("直す"), EdgeTarget::Go(second.id), None).is_err(),
                "version 1 has no such way out",
            );
            edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None).expect("version 1 has this one");
            assert!(
                wire_add(tx, on, first.id, None, "結果", second.id, "指摘").is_err(),
                "version 1 takes in no such input",
            );
            wire_add(tx, on, first.id, None, "結果", second.id, "前から").expect("version 1 takes in this one");
        });
    }

    /// Deleting an action takes the versions saved of it.
    #[test]
    fn the_versions_of_an_action_go_with_it() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = action_from_prompt(tx, Some(project), NewStep::new("点検する", "見る"), &[], &[])
                .expect("write the action");
            action_version_add(tx, action.id).expect("save");
            action_delete(tx, action.id).expect("delete");
            assert!(read::automation_action_version_ids(tx.conn(), action.id).expect("read").is_empty());
        });
    }

    /// **A saved version is the automation's picture as it stood**, every row under its own id, and
    /// placing on afterwards leaves it as it was.
    #[test]
    fn a_saved_version_keeps_the_automation_as_it_stood() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "点検");
            let step = only_step(tx, &action);
            placement_step_set(tx, here.id, step.id, "claude", Some("opus")).expect("choose");

            let first = version_add(tx, automation.id).expect("save");
            assert_eq!(first.version, 1);
            let placements: Vec<AutomationPlacement> = saved(&first.placements);
            assert_eq!(placements.iter().map(|p| p.id).collect::<Vec<_>>(), vec![here.id]);
            let chosen: Vec<AutomationPlacementStep> = saved(&first.placement_steps);
            assert_eq!(
                chosen.iter().map(|c| (c.step_id, c.agent.as_str())).collect::<Vec<_>>(),
                vec![(step.id, "claude")]
            );
            let edges: Vec<AutomationEdge> = saved(&first.edges);
            let live =
                read::automation_edge_ids(tx.conn(), AutomationPictureOwner::Automation, automation.id)
                    .expect("read");
            assert_eq!(edges.len(), live.len());

            let (_, there) = mk_placed(tx, &automation, "直す");
            let second = version_add(tx, automation.id).expect("save again");
            assert_eq!(second.version, 2);
            assert_eq!(saved::<AutomationPlacement>(&second.placements).len(), 2);
            assert!(saved::<AutomationPlacement>(&second.placements).iter().any(|p| p.id == there.id));

            let latest = read::automation_version_latest(tx.conn(), automation.id).expect("read");
            assert_eq!(latest.map(|v| v.version), Some(2));
            assert_eq!(saved::<AutomationPlacement>(&first.placements).len(), 1, "the first stays as saved");
        });
    }

    /// **The newest version is read as one row, however many are kept** (`AMB-D-1282`): the watch asks
    /// for it every round and a run's top-up asks for it again, and every version carries the whole
    /// definition. Its number alone is likewise one row.
    #[test]
    fn the_newest_version_is_one_row_however_many_are_kept() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut engine = crate::ops::test_support::new_engine();
        let rows = std::sync::Arc::new(AtomicUsize::new(0));
        let count = rows.clone();
        engine
            .conn_mut()
            .trace_v2(
                rusqlite::trace::TraceEventCodes::SQLITE_TRACE_ROW,
                Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                    count.fetch_add(1, Ordering::SeqCst);
                }),
            )
            .expect("trace");
        let tx = engine.write().expect("write transaction");
        let automation = mk_automation(&tx);
        mk_placed(&tx, &automation, "点検");
        for _ in 0..81 {
            version_add(&tx, automation.id).expect("save");
        }

        rows.store(0, Ordering::SeqCst);
        let latest = read::automation_version_latest(tx.conn(), automation.id).expect("read");
        assert_eq!(rows.load(Ordering::SeqCst), 1, "the newest of 81 versions");
        assert_eq!(latest.map(|v| v.version), Some(81));

        rows.store(0, Ordering::SeqCst);
        let number = read::automation_version_latest_number(tx.conn(), automation.id).expect("read");
        assert_eq!(rows.load(Ordering::SeqCst), 1, "the newest number of 81 versions");
        assert_eq!(number, Some(81));

        let never_saved = automation.id + 1;
        assert!(read::automation_version_latest(tx.conn(), never_saved).expect("read").is_none());
        assert_eq!(read::automation_version_latest_number(tx.conn(), never_saved).expect("read"), None);
    }

    /// Deleting an automation takes the versions saved of it.
    #[test]
    fn the_versions_of_an_automation_go_with_it() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            mk_placed(tx, &automation, "点検");
            version_add(tx, automation.id).expect("save");
            delete(tx, automation.id).expect("delete");
            assert!(read::automation_version_ids(tx.conn(), automation.id).expect("read").is_empty());
        });
    }

    #[test]
    fn a_name_is_free_within_its_owner_and_nowhere_wider() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (one, _) = mk_placed(tx, &automation, "点検する");
            let (two, _) = mk_placed(tx, &automation, "直す");
            exit_add(tx, AutomationOwner::Action, one.id, Some("直すところがある")).expect("add exit");
            assert!(
                exit_add(tx, AutomationOwner::Action, one.id, Some("直すところがある")).is_err(),
                "twice on one action is one name too many",
            );
            exit_add(tx, AutomationOwner::Action, two.id, Some("直すところがある"))
                .expect("another action is another list");
        });
    }

    #[test]
    fn an_action_moves_out_to_the_devices_library_with_its_placements() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, placement) = mk_placed(tx, &automation, "取る");
            let moved = action_set_scope(tx, action.id, None).expect("out is never refused");
            assert_eq!(moved.project_id, None);
            assert_eq!(
                live_placement(tx, placement.id).expect("read").action_id,
                action.id,
                "the placement still stands on it",
            );
            assert_eq!(only_step(tx, &moved).action_id, action.id, "and the step went with it");
        });
    }

    #[test]
    fn an_action_moves_into_the_project_its_placements_are_in() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, _) = mk_placed(tx, &automation, "取る");
            action_set_scope(tx, action.id, None).expect("out");
            let back = action_set_scope(tx, action.id, Some(automation.project_id))
                .expect("every placement is in this project");
            assert_eq!(back.project_id, Some(automation.project_id));

            let unplaced = action_add(tx, None, "点検する", "").expect("add");
            let other = mk_project(tx, "別");
            let moved = action_set_scope(tx, unplaced.id, Some(other))
                .expect("an action placed nowhere goes anywhere");
            assert_eq!(moved.project_id, Some(other));
        });
    }

    #[test]
    fn an_action_placed_in_another_project_is_not_moved_into_this_one() {
        with_tx(|tx| {
            let here = mk_automation(tx);
            let (action, _) = mk_placed(tx, &here, "取る");
            action_set_scope(tx, action.id, None).expect("out");
            let other = mk_project(tx, "別");
            let refused = action_set_scope(tx, action.id, Some(other)).expect_err("placed elsewhere");
            assert_eq!(refused.code(), "invalid_action_placed_elsewhere");
            let fields: Vec<_> = refused.fields().expect("values ride along").iter().collect();
            assert_eq!(fields, vec![("automations", here.name.as_str()), ("project", "別")]);
            let said = refused.to_string();
            assert!(said.contains(&here.name), "it names the automation: {said}");
            assert!(
                said.contains(&crate::idref::project(here.project_id)),
                "and the project it is in: {said}",
            );
            assert_eq!(
                live_action(tx, action.id).expect("read").project_id,
                None,
                "and nothing moved",
            );
        });
    }

    #[test]
    fn a_moved_action_goes_to_the_bottom_of_its_new_library() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let first = action_add(tx, None, "取る", "").expect("add");
            let second = action_add(tx, None, "点検する", "").expect("add");
            let mine = action_add(tx, Some(project), "直す", "").expect("add");
            action_set_scope(tx, mine.id, None).expect("out");
            let ids: Vec<i64> = read::automation_action_siblings(tx.conn(), None, None)
                .expect("read")
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            assert_eq!(ids, vec![first.id, second.id, mine.id]);
        });
    }

    /// **Who carries a step out is chosen where the action is placed** (`AMB-D-960`): one row per
    /// placement and step, rewritten when chosen again, and each placement of the same action answers
    /// for itself.
    #[test]
    fn a_step_s_agent_is_chosen_per_placement_and_rewritten_in_place() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "調べる");
            let there = placement_add(tx, automation.id, action.id).expect("placed twice");
            let step = only_step(tx, &action);

            let first = placement_step_set(tx, here.id, step.id, "claude", Some("opus")).expect("choose");
            let again = placement_step_set(tx, here.id, step.id, "codex", None).expect("choose again");
            assert_eq!(again.id, first.id, "choosing again rewrites the row rather than adding one");
            assert_eq!((again.agent.as_str(), again.model.as_deref()), ("codex", None));
            placement_step_set(tx, there.id, step.id, "claude", None).expect("the other spot");

            let chosen = |p: i64| read::automation_placement_step_for(tx.conn(), p, step.id).unwrap();
            assert_eq!(chosen(here.id).map(|c| c.agent), Some("codex".to_string()));
            assert_eq!(chosen(there.id).map(|c| c.agent), Some("claude".to_string()));

            placement_step_clear(tx, there.id, step.id).expect("take it back");
            assert!(chosen(there.id).is_none());
            placement_step_clear(tx, there.id, step.id).expect("nothing chosen is nothing to take back");
        });
    }

    /// A choice for a step of some other action would be written and never read, so it is refused.
    #[test]
    fn a_choice_for_a_step_outside_the_placed_action_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (_, here) = mk_placed(tx, &automation, "調べる");
            let (elsewhere, _) = mk_placed(tx, &automation, "直す");
            let step = only_step(tx, &elsewhere);
            assert!(placement_step_set(tx, here.id, step.id, "claude", None).is_err());
            assert!(placement_step_set(tx, here.id, step.id, " ", None).is_err());
        });
    }

    /// A choice goes with the placement taken off, and stays when the step is deleted from the action —
    /// the version a placement points at still holds the step (`AMB-D-1000`).
    #[test]
    fn a_choice_goes_with_its_placement_and_stays_when_its_step_goes() {
        with_tx(|tx| {
            let automation = mk_automation(tx);
            let (action, here) = mk_placed(tx, &automation, "調べる");
            let there = placement_add(tx, automation.id, action.id).expect("placed twice");
            let step = only_step(tx, &action);
            placement_step_set(tx, here.id, step.id, "claude", None).expect("choose here");
            placement_step_set(tx, there.id, step.id, "claude", None).expect("choose there");

            placement_delete(tx, there.id).expect("take one spot off");
            assert!(read::automation_placement_step_ids(tx.conn(), there.id).unwrap().is_empty());
            assert_eq!(read::automation_placement_step_ids(tx.conn(), here.id).unwrap().len(), 1);

            step_delete(tx, step.id).expect("delete the step");
            assert_eq!(read::automation_placement_step_ids(tx.conn(), here.id).unwrap().len(), 1);
        });
    }
}

/// **A definition a run is going on is rewritten all the same** (`AMB-D-1015`): no op that rewrites one
/// refuses because a run launched from it is `running` or `paused`, and the run goes on with the saved
/// versions it was launched on. Deleting an action such a run reads is the one refused (`AMB-D-1219`,
/// [`action_delete`]).
#[cfg(test)]
mod rewritten_under_a_run {
    use super::*;
    use crate::model::{AutomationRun, AutomationRunStatus};
    use crate::ops::automation_run::{launch_past_the_task_checks as launch, nothing_asked, Launcher};
    use crate::ops::automation_stop;
    use crate::ops::test_support::{mk_exit, mk_in, mk_out, mk_placed, mk_project, only_step, with_tx};

    /// Two spots joined by an edge and a wire, each action carrying a way out, an input, an output and
    /// a setting with its answer — one of everything an op here can rewrite.
    struct Picture {
        automation: Automation,
        first_action: AutomationAction,
        first: AutomationPlacement,
        second_action: AutomationAction,
        onward: AutomationEdge,
        wire: AutomationWire,
        cfg: AutomationCfg,
    }

    fn picture(tx: &WriteTx<'_>) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation = add(tx, project, NewAutomation { name: "1件やりきる".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
            .expect("add automation");
        let (first_action, first) = mk_placed(tx, &automation, "調べる", "look at it", "claude");
        mk_exit(tx, &first_action, "found");
        mk_out(tx, &first_action, Some("found"), "note", AutomationPortKind::Value, false);
        let (second_action, second) = mk_placed(tx, &automation, "直す", "fix it", "claude");
        mk_in(tx, &second_action, "note", AutomationPortKind::Value, false);
        // Where the role starts has to take a task for the run to launch, and either action may be it.
        mk_out(tx, &first_action, Some("found"), "task", AutomationPortKind::TaskTake, true);
        mk_out(tx, &second_action, None, "task", AutomationPortKind::TaskTake, false);
        let on = AutomationPictureOwner::Automation;
        let onward = edge_add(tx, on, first.id, Some("found"), EdgeTarget::Go(second.id), None)
            .expect("edge");
        edge_add(tx, on, first.id, None, EdgeTarget::Done, None).expect("edge");
        edge_add(tx, on, second.id, None, EdgeTarget::Done, None).expect("edge");
        let wire = wire_add(tx, on, first.id, Some("found"), "note", second.id, "note").expect("wire");
        let cfg = cfg_add(tx, first_action.id, "depth", AutomationCfgKind::Text, false, None)
            .expect("setting");
        cfg_set(tx, first.id, "depth", Some("\"shallow\"")).expect("answer");
        crate::ops::test_support::start_at(tx, automation.id, first.id);
        Picture { automation, first_action, first, second_action, onward, wire, cfg }
    }

    /// A run of `automation`, launched with each action it places saved and stood on — a run reads the
    /// saved version of each action, and an action nobody saved is read as it stands (`AMB-D-1219`).
    fn launched(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        for placement in read::automation_placements_of(tx.conn(), automation.id).expect("placements") {
            let builtin =
                read::automation_action(tx.conn(), placement.action_id).expect("read").is_some_and(|a| a.builtin.is_some());
            if builtin || placement.version.is_some() {
                continue;
            }
            let saved = action_version_add(tx, placement.action_id).expect("save the action");
            placement_version_set(tx, placement.id, saved.version).expect("stand on it");
        }
        let startable = vec!["claude".to_string()];
        let launcher = Launcher {
            default_agent: None,
            startable: Some(&startable),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(crate::model::ActorKind::Ai),
        };
        launch(tx, automation.id, &launcher).expect("launch")
    }

    fn paused(tx: &WriteTx<'_>, run: &AutomationRun) -> AutomationRun {
        automation_stop::pause(tx, run.id).expect("pause");
        let pausing = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
        automation_stop::settle(tx, pausing, crate::model::AutomationPauseKind::EndOfAction).expect("settle");
        let paused = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
        assert_eq!(paused.status, AutomationRunStatus::Paused);
        paused
    }

    /// One step as a run reads it: its name, prompt, agent, ways out, inputs, settings and the roles
    /// whose round starts at it.
    type Copy = (String, Option<String>, String, String, String, String, String);

    /// What a run reads, without the ways back to the live definition — those let go of a placement or a
    /// step that is taken off.
    fn copied(tx: &WriteTx<'_>, run: &AutomationRun) -> Vec<Copy> {
        crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("read")
            .into_iter()
            .map(|d| (d.name, d.prompt, d.agent, d.exits, d.ins, d.cfg, d.roles))
            .collect()
    }

    /// Not refused for the run: it goes through, or it is refused for a reason of its own.
    fn not_held<T: std::fmt::Debug>(what: &str, result: Result<T>) {
        if let Err(err) = result {
            assert_ne!(err.code(), "conflict", "{what}: {err}");
        }
    }

    /// Every rewrite of either definition — the automation's picture and the actions placed on it. One
    /// rewrite can take away what a later one names, so a later one may be refused for that; none is
    /// refused for the run.
    fn every_rewrite(tx: &WriteTx<'_>, p: &Picture) {
        let step = only_step(tx, &p.first_action);
        let action = p.first_action.id;
        let found = read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, action, Some("found"))
            .expect("read")
            .expect("the way out");
        let note = read::automation_port_ids(tx.conn(), AutomationPortOwner::Exit, found.id)
            .expect("read")[0];
        let inner_edge = read::automation_edge_ids(tx.conn(), AutomationPictureOwner::Action, action)
            .expect("read")[0];
        let inner_wire = read::automation_wire_ids(tx.conn(), AutomationPictureOwner::Action, action)
            .expect("read")[0];
        let answer =
            read::automation_cfg_by_name(tx.conn(), AutomationCfgOwner::Placement, p.first.id, "depth")
                .expect("read")
                .expect("the answer");

        // The automation's picture.
        not_held("rename", update(tx, p.automation.id, Some("別名"), None, None, None, None));
        not_held("archive", update(tx, p.automation.id, None, None, Some(true), None, None));
        not_held("delete", delete(tx, p.automation.id));
        not_held("place", placement_add(tx, p.automation.id, p.second_action.id));
        not_held("place on a line", placement_insert(tx, p.onward.id, p.second_action.id));
        not_held(
            "place new on a line",
            placement_insert_new(tx, p.onward.id, ActionShelf::Project, "新しい"),
        );
        not_held("reorder a placement", placement_move(tx, p.first.id, Position::Bottom));
        not_held("take a placement off", placement_delete(tx, p.first.id));
        not_held("answer a setting", cfg_set(tx, p.first.id, "depth", Some("\"deep\"")));
        not_held("rewrite an answer", cfg_update(tx, answer.id, None, None, Some(true), None));
        not_held("reorder an answer", cfg_move(tx, answer.id, Position::Top));
        not_held("take an answer off", cfg_delete(tx, answer.id));
        not_held("choose an agent", placement_step_set(tx, p.first.id, step.id, "codex", None));
        not_held("take the agent back", placement_step_clear(tx, p.first.id, step.id));
        not_held(
            "draw a line",
            edge_add(tx, AutomationPictureOwner::Automation, p.first.id, Some(ERROR_EXIT), EdgeTarget::Done, None),
        );
        not_held("redraw a line", edge_update(tx, p.onward.id, Some(EdgeTarget::Done), None));
        not_held("rub a line out", edge_delete(tx, p.onward.id));
        not_held(
            "wire",
            wire_add(tx, AutomationPictureOwner::Automation, p.first.id, Some("found"), "note", p.first.id, "note"),
        );
        not_held("unwire", wire_delete(tx, p.wire.id));

        // An action placed on it.
        not_held("rename the action", action_update(tx, action, Some("別名"), None));
        not_held("the action's entry", action_set_entry(tx, action, None));
        not_held("move the action's reach", action_set_scope(tx, action, None));
        not_held("delete the action", action_delete(tx, action));
        not_held("add a step", step_add(tx, action, NewStep::new("もう一つ", "again")));
        not_held(
            "add a step on a line",
            step_insert(tx, inner_edge, NewStep::new("もう一つ", "again"), &[], &[]),
        );
        not_held(
            "rewrite a step",
            step_update(tx, step.id, None, Some("again"), None, None, None, None, None, None, None, None, None, None),
        );
        not_held("reorder a step", step_move(tx, step.id, Position::Bottom));
        not_held("delete a step", step_delete(tx, step.id));
        not_held("add a way out", exit_add(tx, AutomationOwner::Action, action, Some("other")));
        not_held("add a step's way out", exit_add(tx, AutomationOwner::Step, step.id, Some("other")));
        not_held("rename a way out", exit_rename(tx, found.id, Some("seen")));
        not_held("reorder a way out", exit_move(tx, found.id, Position::Top));
        not_held("delete a way out", exit_delete(tx, found.id));
        not_held(
            "add an output",
            port_add(
                tx,
                AutomationPortOwner::Exit,
                found.id,
                AutomationPortDirection::Out,
                "more",
                AutomationPortKind::Value,
                false,
            ),
        );
        not_held(
            "add an input",
            port_add(
                tx,
                AutomationPortOwner::Step,
                step.id,
                AutomationPortDirection::In,
                "more",
                AutomationPortKind::Value,
                false,
            ),
        );
        not_held("rewrite a port", port_update(tx, note, Some("memo"), None, None, None, None, None, None));
        not_held("reorder a port", port_move(tx, note, Position::Top));
        not_held("delete a port", port_delete(tx, note));
        not_held(
            "declare a setting",
            cfg_add(tx, action, "breadth", AutomationCfgKind::Text, false, None),
        );
        not_held("rewrite a setting", cfg_update(tx, p.cfg.id, Some("width"), None, None, None));
        not_held("reorder a setting", cfg_move(tx, p.cfg.id, Position::Top));
        not_held("delete a setting", cfg_delete(tx, p.cfg.id));
        not_held(
            "draw a line inside",
            edge_add(tx, AutomationPictureOwner::Action, step.id, Some(ERROR_EXIT), EdgeTarget::Halt, None),
        );
        not_held("redraw a line inside", edge_update(tx, inner_edge, None, Some(Some(3))));
        not_held("rub a line out inside", edge_delete(tx, inner_edge));
        not_held("unwire inside", wire_delete(tx, inner_wire));
    }

    #[test]
    fn no_rewrite_is_refused_while_a_run_is_running_and_the_run_keeps_its_version() {
        with_tx(|tx| {
            let p = picture(tx);
            let run = launched(tx, &p.automation);
            let before = copied(tx, &run);
            every_rewrite(tx, &p);
            assert_eq!(copied(tx, &run), before);
        });
    }

    #[test]
    fn no_rewrite_is_refused_while_a_run_is_paused_and_the_run_keeps_its_version() {
        with_tx(|tx| {
            let p = picture(tx);
            let run = paused(tx, &launched(tx, &p.automation));
            let before = copied(tx, &run);
            every_rewrite(tx, &p);
            assert_eq!(copied(tx, &run), before);
        });
    }

    /// **Renaming, archiving and moving an action's reach are written**, not only left unrefused, while a
    /// run is running and while it is paused.
    #[test]
    fn rename_archive_and_scope_are_written_while_a_run_is_running_or_paused() {
        for pause in [false, true] {
            with_tx(|tx| {
                let p = picture(tx);
                let run = launched(tx, &p.automation);
                let run = if pause { paused(tx, &run) } else { run };
                let before = copied(tx, &run);

                let renamed = update(tx, p.automation.id, Some("別名"), None, None, None, None).expect("rename");
                assert_eq!(renamed.name, "別名");
                let archived = update(tx, p.automation.id, None, None, Some(true), None, None).expect("archive");
                assert!(archived.archived);
                let moved = action_set_scope(tx, p.first_action.id, None).expect("to the device");
                assert_eq!(moved.project_id, None);
                let step = only_step(tx, &p.first_action);
                step_update(tx, step.id, None, Some("look again"), None, None, None, None, None, None, None, None, None, None)
                    .expect("rewrite a step");

                assert_eq!(copied(tx, &run), before);
            });
        }
    }

    /// The placement the second action stands on in [`picture`], taken off — and the first action's way
    /// out that led to it led to the end instead, so the picture still launches.
    fn take_the_second_off(tx: &WriteTx<'_>, p: &Picture) {
        let second = read::automation_placement_ids_using_action(tx.conn(), p.second_action.id).expect("read");
        for placement in second {
            placement_delete(tx, placement).expect("take it off");
        }
        edge_add(tx, AutomationPictureOwner::Automation, p.first.id, Some("found"), EdgeTarget::Done, None)
            .expect("lead the way out to the end");
    }

    fn refused_for_the_run(tx: &WriteTx<'_>, action_id: i64, run: &AutomationRun) {
        let refused = action_delete(tx, action_id).expect_err("a run still going reads it");
        assert_eq!(refused.code(), "invalid_value");
        assert!(refused.to_string().contains(&format!("run {}", run.id)), "{refused}");
    }

    /// **An action a running or paused run reads is not deleted**, though nothing stands on it any more
    /// (`AMB-D-1219`): the version the run goes by still uses it.
    #[test]
    fn an_action_a_run_still_going_reads_is_not_deleted() {
        for pause in [false, true] {
            with_tx(|tx| {
                let p = picture(tx);
                version_add(tx, p.automation.id).expect("save");
                let run = launched(tx, &p.automation);
                let run = if pause { paused(tx, &run) } else { run };
                take_the_second_off(tx, &p);
                version_add(tx, p.automation.id).expect("save without it");
                refused_for_the_run(tx, p.second_action.id, &run);
                assert!(read::automation_action(tx.conn(), p.second_action.id).expect("read").is_some());
            });
        }
    }

    /// A run launched from an automation nobody saved names no version, and is read by the actions its
    /// copy names.
    #[test]
    fn an_action_a_run_of_the_draft_reads_is_not_deleted() {
        with_tx(|tx| {
            let p = picture(tx);
            let run = launched(tx, &p.automation);
            take_the_second_off(tx, &p);
            refused_for_the_run(tx, p.second_action.id, &run);
        });
    }

    /// **A run that is over is not asked**: once it is completed, failed or canceled, the action it read
    /// goes.
    #[test]
    fn an_action_a_run_that_is_over_read_is_deleted() {
        use crate::ops::automation_stop::{ended, Ending};
        let endings = [
            Ending::Completed,
            Ending::Failed(crate::model::AutomationStoppedReason::NoWayOn),
            Ending::Canceled,
        ];
        for ending in endings {
            with_tx(|tx| {
                let p = picture(tx);
                version_add(tx, p.automation.id).expect("save");
                let run = launched(tx, &p.automation);
                take_the_second_off(tx, &p);
                refused_for_the_run(tx, p.second_action.id, &run);
                let going = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
                ended(tx, going, ending).expect("end the run");
                action_delete(tx, p.second_action.id).expect("nothing going reads it");
            });
        }
    }

    /// **A run picked up before its next task goes by the newer version** (`AMB-D-1015`): an action that
    /// version does not use goes, though the copy of the round before still names it.
    ///
    /// Picking a run up checks the picture as a launch does, the task checks and all, so this one takes
    /// its task with the built-in and closes it at the end, unlike [`picture`].
    #[test]
    fn an_action_only_the_round_before_read_is_deleted() {
        use crate::ops::automation_builtin::action as builtin;
        use crate::ops::automation_builtin_take::TAKEN;
        use crate::ops::automation_run::launch as launch_checked;
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let automation = add(tx, project, NewAutomation { name: "1件やりきる".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                .expect("add automation");
            let on = AutomationPictureOwner::Automation;
            let take = placement_add(tx, automation.id, builtin(tx, "take_task").expect("take").id).expect("place take");
            let (_, first) = mk_placed(tx, &automation, "調べる", "look at it", "claude");
            let (second_action, second) = mk_placed(tx, &automation, "直す", "fix it", "claude");
            let close = placement_add(tx, automation.id, builtin(tx, "close_task").expect("close").id)
                .expect("place close");
            edge_add(tx, on, take.id, Some(TAKEN), EdgeTarget::Go(first.id), None).expect("take → look");
            edge_add(tx, on, first.id, None, EdgeTarget::Go(second.id), None).expect("look → fix");
            edge_add(tx, on, second.id, None, EdgeTarget::Go(close.id), None).expect("fix → close");
            edge_add(tx, on, close.id, None, EdgeTarget::Done, None).expect("close → done");
            crate::ops::test_support::start_at(tx, automation.id, take.id);
            version_add(tx, automation.id).expect("save");

            let startable = vec!["claude".to_string()];
            let launcher = Launcher {
                default_agent: None,
                startable: Some(&startable),
                models: nothing_asked(),
                workspace_open: Some(true),
                by: Some(crate::model::ActorKind::Ai),
            };
            let run = launch_checked(tx, automation.id, &launcher).expect("launch");
            automation_stop::pause(tx, run.id).expect("pause");
            let pausing = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            automation_stop::settle(tx, pausing, crate::model::AutomationPauseKind::BeforeNextTask)
                .expect("settle");

            placement_delete(tx, second.id).expect("take the fix off");
            edge_add(tx, on, first.id, None, EdgeTarget::Go(close.id), None).expect("look → close");
            version_add(tx, automation.id).expect("save without it");
            refused_for_the_run(tx, second_action.id, &run);

            let picked =
                automation_stop::resume(tx, run.id, Some(&startable), nothing_asked(), None).expect("pick it up");
            assert_eq!(picked.run.automation_version, Some(2), "it goes by the version saved without it");
            action_delete(tx, second_action.id).expect("the version the run goes by does not use it");
        });
    }
}

/// **A pending start keeps what a trigger handed on** (`AMB-D-1264`), and goes with its files where the
/// role or the automation goes, or where the role comes to start by a task.
#[cfg(test)]
mod pending_starts {
    use super::*;
    use crate::ops::automation_run::TriggerFileRead;
    use crate::ops::test_support::{mk_project, with_tx};

    /// An automation, a role a trigger starts beside the one it is born with, and a trigger aimed at it.
    fn mk_aimed(tx: &WriteTx<'_>) -> (Automation, AutomationRole, AutomationTrigger) {
        let project = mk_project(tx, "amenbo");
        let automation = add(tx, project, NewAutomation { name: "見回り".into(), ..Default::default() })
            .expect("add automation");
        let role = role_add(
            tx,
            automation.id,
            NewRole { name: "見回り係".into(), starts_by: Some(RoleStart::Trigger), ..NewRole::default() },
        )
        .expect("a role a trigger starts");
        let trigger = trigger_add(
            tx,
            automation.id,
            NewTrigger {
                name: "毎時".into(),
                role_id: Some(role.id),
                when: TriggerWhen::Every { minutes: 60 },
                condition: None,
                script: None,
                task: NewTriggerTask::Fixed {
                    title: "見回る".into(),
                    notes: String::new(),
                    data: String::new(),
                    files: Vec::new(),
                    key: String::new(),
                },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            },
        )
        .expect("a trigger aimed at it");
        (automation, role, trigger)
    }

    /// A file already in the blob store, as a trigger hands it on.
    fn file(hash: &str) -> TriggerFileRead {
        TriggerFileRead {
            path: None,
            filename: "brief.md".into(),
            mime: Some("text/markdown".into()),
            blob: crate::blob::BlobRef { hash: hash.into(), size_bytes: 12 },
        }
    }

    /// One pending start of `role`, written by `trigger`, with one file whose bytes are `hash`.
    fn mk_pending(tx: &WriteTx<'_>, role: &AutomationRole, trigger: &AutomationTrigger, hash: &str) -> AutomationPendingStart {
        let files = [file(hash)];
        let new = NewPendingStart { role_id: role.id, trigger_id: trigger.id, files: &files, ..NewPendingStart::default() };
        pending_start_add(tx, &new, crate::model::ActorKind::Ai).expect("a pending start")
    }

    fn files_on(tx: &WriteTx<'_>, pending: i64) -> usize {
        read::attachments_for_target(tx.conn(), AttachmentTarget::AutomationPendingStart, pending)
            .expect("read")
            .len()
    }

    /// What the trigger handed on is kept as it was handed — blank as none, the data and key trimmed —
    /// with the role's and the trigger's names, and its files hang off the row.
    #[test]
    fn a_pending_start_keeps_what_the_trigger_handed_on() {
        with_tx(|tx| {
            let (automation, role, trigger) = mk_aimed(tx);
            let files = [file(&"a".repeat(64))];
            let new = NewPendingStart {
                role_id: role.id,
                trigger_id: trigger.id,
                key: " issue-7 ",
                title: " 見回る ",
                notes: "  ",
                data: " {\"stage\": 5} ",
                files: &files,
            };
            let kept = pending_start_add(tx, &new, crate::model::ActorKind::Ai).expect("kept");
            let read_back = read::automation_pending_start(tx.conn(), kept.id).expect("read").expect("there");
            assert_eq!(read_back.automation_id, automation.id);
            assert_eq!((read_back.role_id, read_back.role_name.as_str()), (role.id, "見回り係"));
            assert_eq!((read_back.trigger_id, read_back.trigger_name.as_str()), (Some(trigger.id), "毎時"));
            assert_eq!(read_back.key.as_deref(), Some("issue-7"));
            assert_eq!(read_back.title.as_deref(), Some("見回る"));
            assert_eq!(read_back.notes, None, "blank is none");
            assert_eq!(read_back.data.as_deref(), Some("{\"stage\": 5}"));
            assert_eq!(files_on(tx, kept.id), 1, "the file hangs off it");
            let listed = read::automation_pending_starts_of_roles(tx.conn(), &[role.id]).expect("read");
            assert_eq!(listed.iter().map(|p| p.id).collect::<Vec<_>>(), [kept.id]);
        });
    }

    /// Data over the limit, or not JSON, is refused, and so is a pending start of a role started by a
    /// task: a trigger aimed at one files a task.
    #[test]
    fn a_pending_start_is_refused_its_data_over_the_limit_and_a_role_started_by_a_task() {
        with_tx(|tx| {
            let (automation, role, trigger) = mk_aimed(tx);
            let over = format!("\"{}\"", "a".repeat(MAX_TRIGGER_DATA_BYTES));
            for data in [over.as_str(), "not json"] {
                let new = NewPendingStart { role_id: role.id, trigger_id: trigger.id, data, ..NewPendingStart::default() };
                let refused = pending_start_add(tx, &new, crate::model::ActorKind::Ai);
                assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
            }
            let at_most = format!("\"{}\"", "a".repeat(MAX_TRIGGER_DATA_BYTES - 2));
            let new = NewPendingStart { role_id: role.id, trigger_id: trigger.id, data: &at_most, ..NewPendingStart::default() };
            pending_start_add(tx, &new, crate::model::ActorKind::Ai).expect("at the limit");

            let by_task = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            assert_eq!(by_task.starts_by, RoleStart::Task);
            let new = NewPendingStart { role_id: by_task.id, trigger_id: trigger.id, ..NewPendingStart::default() };
            let refused = pending_start_add(tx, &new, crate::model::ActorKind::Ai);
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
        });
    }

    /// Taking the role out takes its pending starts with it, and lets go of the files' blobs.
    #[test]
    fn a_role_taken_out_takes_its_pending_starts_and_their_files() {
        with_tx(|tx| {
            let (_, role, trigger) = mk_aimed(tx);
            let hash = "b".repeat(64);
            let pending = mk_pending(tx, &role, &trigger, &hash);

            role_delete(tx, role.id).expect("take the role out");

            assert!(read::automation_pending_start(tx.conn(), pending.id).expect("read").is_none());
            assert_eq!(files_on(tx, pending.id), 0);
            assert!(tx.take_blobs_let_go().contains(&hash), "the blob is let go of");
        });
    }

    /// A role made to start by a task lets its pending starts go, with their files: nothing takes them.
    /// A change that leaves how it starts alone keeps them.
    #[test]
    fn a_role_made_to_start_by_a_task_lets_its_pending_starts_go() {
        with_tx(|tx| {
            let (_, role, trigger) = mk_aimed(tx);
            let hash = "c".repeat(64);
            let pending = mk_pending(tx, &role, &trigger, &hash);

            role_update(tx, role.id, RoleChange { name: Some("さくら".into()), ..RoleChange::default() })
                .expect("rename");
            let same = RoleChange { starts_by: Some(RoleStart::Trigger), ..RoleChange::default() };
            role_update(tx, role.id, same).expect("the way it already starts");
            assert!(read::automation_pending_start(tx.conn(), pending.id).expect("read").is_some(), "kept");

            let by_task = RoleChange { starts_by: Some(RoleStart::Task), ..RoleChange::default() };
            role_update(tx, role.id, by_task).expect("to start by a task");

            assert!(read::automation_pending_start(tx.conn(), pending.id).expect("read").is_none());
            assert_eq!(files_on(tx, pending.id), 0);
            assert!(tx.take_blobs_let_go().contains(&hash), "the blob is let go of");
        });
    }

    /// Deleting the automation takes its pending starts with it, and hands back the files' blobs.
    #[test]
    fn an_automation_deleted_takes_its_pending_starts_and_their_files() {
        with_tx(|tx| {
            let (automation, role, trigger) = mk_aimed(tx);
            let hash = "d".repeat(64);
            let pending = mk_pending(tx, &role, &trigger, &hash);

            let orphaned = delete(tx, automation.id).expect("delete the automation");

            assert!(read::automation_pending_start(tx.conn(), pending.id).expect("read").is_none());
            assert_eq!(files_on(tx, pending.id), 0);
            assert!(orphaned.contains(&hash), "the blob it pointed at comes back as a candidate");
        });
    }
}

/// **The triggers held, of every project or of one** (`AMB-D-1275`): how long a hold runs, and how
/// holding and resuming write its row.
#[cfg(test)]
mod trigger_holds {
    use super::*;
    use crate::model::ActorKind;
    use crate::ops::test_support::{mk_project, with_tx};

    fn at(text: &str) -> Timestamp {
        Timestamp::parse_rfc3339(text).expect("a time")
    }

    /// An hour runs from when the hold is made. The rest of today runs to the reader's next midnight —
    /// in Tokyo 15:00 UTC — so a hold made a second before midnight runs a second, and one made at
    /// midnight runs the whole of the day that has just begun. Until resumed has no end.
    #[test]
    fn a_hold_runs_an_hour_to_the_next_midnight_or_until_resumed() {
        let tokyo = chrono::FixedOffset::east_opt(9 * 3600).expect("+09:00 is a zone offset");
        let held_at = at("2026-12-08T05:31:00Z");
        assert_eq!(TriggerHoldFor::Hour.until_in(held_at, &tokyo), Some(at("2026-12-08T06:31:00Z")));
        assert_eq!(TriggerHoldFor::Today.until_in(held_at, &tokyo), Some(at("2026-12-08T15:00:00Z")));
        assert_eq!(
            TriggerHoldFor::Today.until_in(at("2026-12-08T14:59:59Z"), &tokyo),
            Some(at("2026-12-08T15:00:00Z")),
            "a second before midnight, today ends a second later",
        );
        assert_eq!(
            TriggerHoldFor::Today.until_in(at("2026-12-08T15:00:00Z"), &tokyo),
            Some(at("2026-12-09T15:00:00Z")),
            "at midnight, today is the day that has just begun",
        );
        assert_eq!(TriggerHoldFor::UntilResumed.until_in(held_at, &tokyo), None);
    }

    /// One row for every project and one for each project: holding again rewrites it. While it holds,
    /// it keeps when it began and its end moves; asked the same, nothing is written; once it has run
    /// out, a hold begins again. A resume takes the row, and leaves the other scope's where it is.
    #[test]
    fn holding_again_rewrites_the_one_hold_and_resuming_takes_it() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let held_at = at("2026-12-08T05:31:00Z");
            let an_hour = at("2026-12-08T06:31:00Z");
            let first = triggers_hold(tx, None, Some(an_hour), Some(ActorKind::Human), held_at).expect("hold");
            let same = triggers_hold(tx, None, Some(an_hour), Some(ActorKind::Human), at("2026-12-08T05:40:00Z"))
                .expect("again");
            assert_eq!(same, first, "held as asked already: nothing is written");

            let longer = triggers_hold(tx, None, None, Some(ActorKind::Human), at("2026-12-08T06:00:00Z")).expect("longer");
            assert_eq!((longer.id, longer.held_at, longer.until), (first.id, held_at, None), "began when it began");

            let own = triggers_hold(tx, Some(project), Some(an_hour), Some(ActorKind::Ai), held_at).expect("its own");
            assert_ne!(own.id, first.id, "a project's is a row of its own");
            let later = at("2026-12-08T07:00:00Z");
            let again = triggers_hold(tx, Some(project), Some(at("2026-12-08T08:00:00Z")), Some(ActorKind::Ai), later)
                .expect("after it ran out");
            assert_eq!((again.id, again.held_at), (own.id, later), "a hold that ran out begins again");
            assert_eq!(read::automation_trigger_holds(tx.conn()).expect("read").len(), 2);

            assert_eq!(triggers_resume(tx, None).expect("resume").map(|h| h.id), Some(first.id));
            let left = read::automation_trigger_holds(tx.conn()).expect("read");
            assert_eq!(left.iter().map(|h| h.project_id).collect::<Vec<_>>(), [Some(project)], "the project's stays");
            assert_eq!(triggers_resume(tx, None).expect("resume"), None, "nothing to resume");
        });
    }

    /// A hold that ends at or before it is made holds nothing, and one of a project not there holds
    /// nobody's triggers: both are refused, and nothing is written.
    #[test]
    fn a_hold_ending_before_it_is_made_or_of_no_project_is_refused() {
        with_tx(|tx| {
            let now = at("2026-12-08T05:31:00Z");
            let refused = triggers_hold(tx, None, Some(now), None, now).expect_err("ends as it is made");
            assert!(refused.to_string().contains("end after it is made"), "{refused}");
            let refused = triggers_hold(tx, Some(9999), None, None, now).expect_err("no such project");
            assert!(refused.to_string().contains("not found"), "{refused}");
            assert!(read::automation_trigger_holds(tx.conn()).expect("read").is_empty());
        });
    }
}
