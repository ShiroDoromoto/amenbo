//! **Launching an automation** — what refuses to start one, and the run the launch writes.
//!
//! Nothing on the definition side refuses an unfinished automation ([`crate::ops::automation`]): a step
//! with no way onward, a role starting its round nowhere, a required setting nobody answered — each of them
//! saves, because building happens in whatever order the author likes. **This is where they are
//! refused**, which is the moment a person is actually about to be let down by them.
//!
//! **There are two entrances and one launch** — the CLI and the automations screen. Putting the check
//! and the run it writes in one place is what keeps them from behaving differently depending on which was
//! pressed.
//!
//! **The check ([`check`]) and the refusal ([`launch`]) are separate doors on purpose.** A build screen
//! draws the list while nobody has pressed anything, so it asks for the list; a launch that cannot go
//! ahead raises it as one refusal carrying a part per reason ([`Msg::part`]), the way a reservation
//! does. Neither of them holds a code of its own yet — the codes are split off a family where a screen
//! puts the refusal in front of a person (`app/src/core/errorCodes.ts`), and the screen that will draw
//! these is not built.
//!
//! **Three things the store cannot answer are handed in** ([`Launcher`]): which agents this machine can
//! actually start, which models each of them offers, and whether the workspace is open. The first two
//! are the reader's own login shell ([`crate::wake`], [`crate::agent_models`]) and the third a window on
//! their screen. Read here, they would be read from whatever process happened to be running — which is
//! the reason [`crate::ops::MadeIn`] is handed in too.
//!
//! **A run reads only the saved version it was launched on** (`AMB-D-1219`). A launch points the run at
//! the automation's newest saved version ([`AutomationRun::automation_version`]) and copies nothing of
//! it: a saved version is never written on, and nor is the saved version of an action each of its
//! placements stands on. Every step inside every placed action is read off those versions as the run
//! needs it ([`run_defs`]) — one column of them, each saying which placement it was opened from, which
//! action that placement stood on and whether that action takes one run at a time, with the wires joined
//! to each input resolved into it — so editing the automation afterwards cannot change what a run already
//! under way is doing. Each step execution names the version it ran on, so a run stays readable when the
//! automation has moved on. The exceptions are a run with no task in hand: one paused before its next
//! task, which picking up points at the newest saved version ([`move_to_newest`]), and one standing where
//! its round starts, pointed at a newer version where one has been saved ([`take_up_newer`])
//! (`AMB-D-1015`).
//!
//! **A launched run goes round once per task.** A run sits in the seat of one role, and starts where
//! that role's round starts (`AMB-D-1123`, [`entry_def`]). Each round takes one task there and walks the
//! picture to its end, and the run then goes round again there ([`goes_round`]), until it finds no task
//! to take. A round is one stretch of the run ([`crate::model::AutomationRunTask`]), and
//! a definition saved while one is under way is taken up as the next round starts — never in the middle
//! of one.
//!
//! **One launch runs side by side** ([`AutomationLaunch`]). A person launches an automation once, and
//! the launch stays open until a person stops it. Each role has as many seats as its headcount
//! ([`seats`]), and a run is started into a role's free seat where that role has a task to take: the
//! app's look starts one more where one has ([`top_up`]), so one that ends makes room for the next. The
//! launch copies each role's headcount from the definition as it opens, and it is changed on the launch
//! alone from then on ([`launch_headcount_set`]): raised, the seats added take tasks at once; lowered, a
//! run past it ends as it comes to take its next task. A trigger ([`fire`]) files a task, or writes a
//! pending start of a role started by a trigger, which the role's runs take as the tasks are taken
//! (`AMB-D-1259`); it joins the launch standing, and opens one where none is. A test run belongs to none.
//!
//! **A run sits in a seat of one role** ([`AutomationRun::role_id`]). An automation's roles each name the
//! placement their round starts at, and the run reads that off its version ([`AutomationRunDef::roles`]).
//! The launch also binds the run to one of those roles ([`seat`]), and the run keeps it until it ends —
//! pointing it at a newer version does not change it. Only a task worked under that role is taken
//! ([`roles_started`]), and the way out that hands on the task taken goes on to where the role starts
//! rather than along a line ([`by_role`]). A task with no role, or of another role, is not taken at all.
//! An automation with no role naming where its round starts is not launched.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;
use serde::Serialize;

use crate::error::{Error, ErrorCode, Msg, Result};
use crate::model::{
    ActorKind, Automation, AutomationCfg, AutomationCfgOwner, AutomationEnds, AutomationExit,
    AutomationLaunch, AutomationLaunchRole, AutomationLaunchStatus, AutomationOwner, AutomationPendingStart,
    AutomationPictureOwner,
    AutomationPlacement,
    AutomationRole,
    AutomationPort, AutomationPortDirection,
    AutomationPortKind, AutomationPortOwner, AutomationRun, AutomationRunDef, AutomationRunStatus,
    AutomationRunStep, AutomationRunStepStatus, AutomationStep, AutomationStoppedReason, AutomationEdge, AutomationTriggerHold,
    AutomationWire,
    Priority, RoleStart, RunDefCfg, RunDefExit, RunDefIn, RunDefKey, RunDefFile, RunDefLine, RunDefMcp, RunDefPort, RunDefSource, StepScript,
    ACTION_BOUNDARY,
    DEFAULT_EXPECTED_MINUTES, ERROR_EXIT, MAX_TRIGGER_DATA_BYTES, TakeOrder,
};
use crate::ops::automation::{ActionDef, Picture};
use crate::ops::automation_script;
use crate::ops::automation_builtin_split::{splits, SPLIT_BY_DIM};
use crate::ops::automation_builtin_take::TAKE_TASK;
use crate::ops::emit_create;
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// **One thing the launch check found missing.** Every one is something a person can
/// go and fix in the build screen — which is why each names where it is rather than only what it is.
///
/// They are a type rather than sentences because both doors need them: the refusal writes them out
/// as English, and the build screen draws them as a list beside the step each belongs to.
///
/// **`placement` is the placement on the automation's picture the reason is about** — the one standing
/// where the gap is, or holding the action whose picture has it. A name alone cannot say which: the same
/// action placed twice is two boxes with one name, and a screen that opens the box a reason is about has
/// to know which of the two. So the same gap in an action placed twice is two reasons, one per placement.
/// The reasons about the automation as a whole ([`Unmet::ExportOnly`], [`Unmet::NeverSaved`],
/// [`Unmet::NoSteps`], [`Unmet::NoFailuresTo`], [`Unmet::FailureAxisEmpty`]) and about a role starting nowhere
/// ([`Unmet::RoleStartsNowhere`]) name none, and nor do the ones the action's own check finds
/// ([`check_action`]): it is asked with the action on no picture.
///
/// **`builtin` is the key of the built-in a name came from** (`AMB-D-964`), and `to_builtin` the same
/// for `to`. A built-in's step, ways out, inputs and settings are named in the store's Japanese, so a
/// screen drawn in another language turns them into its own — and only a name carrying a key is
/// turned, since a person's action may use the same word for something of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unmet {
    /// The automation is a definition from before automations had roles, kept only to be written out
    /// ([`crate::model::Automation::export_only`]). It is not mended in place: it is exported, rebuilt by
    /// hand and imported as a new automation. Nothing else is worth saying about it.
    ExportOnly,
    /// Nobody has saved the automation yet, so it has no version a run could stand on (`AMB-D-1219`). Its
    /// draft is not launched in its place. Asked by the launch alone ([`check_launch`]): the save is what
    /// mends it, and is not refused for it.
    NeverSaved,
    /// Nothing is placed on the automation at all. Nothing else is worth saying about it.
    NoSteps,
    /// A role that names no placement on the picture as where its round starts (`AMB-D-1123`): its seats
    /// would have nowhere to start a round.
    RoleStartsNowhere { role: String },
    /// Nobody is chosen to file a failed round to — neither a person nor one of the automation's roles
    /// ([`crate::model::Automation::failures_to`]). A round that fails would have nobody to go to.
    NoFailuresTo,
    /// An axis the automation's project requires that the classification a failed round's task is filed
    /// with gives no value ([`crate::model::Automation::failure_values`], `AMB-D-1129`). The task would not
    /// finish being created, and the failure would reach nobody. A time axis is not one while today falls
    /// in one of its values' periods: the task is filed under that one, as any task nobody classifies on
    /// it is. Raised once per axis.
    FailureAxisEmpty { axis: String },
    /// An action standing on the picture has no step to open — none written yet, or none named as its
    /// entry. A run reaching that spot would have no terminal to put up. Asked of the action alone
    /// ([`check_action`]), it names no placement.
    ActionEmpty { action: String, placement: Option<i64> },
    /// An action standing on the picture that is still being written (`AMB-D-1005`) — made on the spot
    /// where it was placed, and neither finished nor given up. Its author has not said it is what they
    /// meant, so a run is not sent through it. Raised wherever it stands, reached from a role's start or not:
    /// it is a decision left open, not a gap a run would fall into.
    ActionDraft { action: String, placement: i64 },
    /// A role started by a task whose round starts at a placement that is not the built-in that takes a
    /// task (`AMB-D-1123`). Such a role works the tasks filed under it, and its round starts by taking one;
    /// any other start leaves every step after it about nothing. `step` is the action placed there.
    RoleStartTakesNoTask { role: String, step: String, builtin: Option<String>, placement: i64 },
    /// A role started by a trigger whose round starts at the built-in that takes a task (`AMB-D-1127`,
    /// `AMB-D-1132`). A trigger starts its round with no task filed for it, so there is none of its own
    /// to take there. `step` is the action placed there.
    RoleStartTakesTask { role: String, step: String, builtin: Option<String>, placement: i64 },
    /// A built-in that works on the task a run works ([`crate::ops::automation_builtin::NeedsTask`]),
    /// reached by the round of a role started by a trigger before the round has taken a task
    /// (`AMB-D-1127`). Such a round starts with none, so the built-in would halt the run there.
    NeedsTaskNotTaken { role: String, step: String, builtin: Option<String>, placement: i64 },
    /// The built-in that takes a task standing anywhere but where a role starts (`AMB-D-1132`). Only a
    /// round's start takes a task; one placed partway through a role has no task of its own to wait for,
    /// so it is refused for where it stands rather than for the task it would leave open. Raised wherever
    /// it stands, reached from a role's start or not. `step` is the action placed there.
    TakeTaskOffStart { step: String, builtin: Option<String>, placement: i64 },
    /// A way out with nothing set to happen after it. The run would reach it and stop. The error way
    /// out is not one of these — it is carried from birth and halts unless somebody says otherwise —
    /// nor is a way out of the split by an axis, whose value a role's take keeps out (`AMB-D-1140`).
    ///
    /// `inside` is the step inside the placed action whose way out it is, or `None` for the action's
    /// own way out on the automation's picture. The two read alike, and are mended in different places:
    /// the one inside only on the action's own picture.
    OpenExit {
        step: String,
        exit: String,
        builtin: Option<String>,
        placement: Option<i64>,
        inside: Option<i64>,
    },
    /// A required input with nothing reaching it — no wire at all, or none whose far end is both
    /// declared and reachable from a role's start before this placement is. `inside` as for
    /// [`Unmet::OpenExit`].
    UnwiredInput {
        step: String,
        port: String,
        builtin: Option<String>,
        placement: Option<i64>,
        inside: Option<i64>,
    },
    /// A required output of one of the action's own ways out that no step inside hands anything to — no
    /// wire into the action's edge ([`ACTION_BOUNDARY`]) under that output, or none drawn from a way out
    /// of a step the run could open that returns to this very way out ([`returns_to`]). A run leaving
    /// the action by it would hand nothing on, and the step after it would find that output empty. The
    /// error way out is not asked, for the reason [`Unmet::OpenExit`] leaves it alone, nor is a
    /// built-in's action, whose outputs Amenbo fills itself (`AMB-D-1140`). Asked of the action alone
    /// ([`check_action`]), it names no placement.
    UnfilledExitOutput { action: String, exit: String, port: String, placement: Option<i64> },
    /// A required setting nobody answered while building.
    UnansweredCfg { step: String, cfg: String, builtin: Option<String>, placement: i64 },
    /// A setting answered with something its kind does not take — a task filter that is not its parts, a
    /// number below zero, a choice that is not listed ([`crate::ops::automation::answer_misfit`]). The
    /// answer is checked when it is written; one written before that, or left behind when the
    /// declaration changed, would otherwise be read at run time as something nobody wrote. `why` is the
    /// English reason.
    MisansweredCfg { step: String, cfg: String, why: String, builtin: Option<String>, placement: i64 },
    /// A setting whose answer names something this automation's project does not have — `line` being
    /// the line of it that does (`AMB-D-987`): a task or a decision by a number, a folder, an axis or a
    /// value, or a role by a name that is not exactly one of the automation's roles. The built-in would
    /// refuse it when a run reached it and halt the run there.
    CfgNotFound { step: String, cfg: String, line: String, builtin: Option<String>, placement: i64 },
    /// A setting whose answer names a value this automation's project has but has closed — `line` being
    /// the line of it that does (`AMB-D-987`). The built-in files no task under a closed value, and would
    /// halt the run there.
    CfgValueClosed { step: String, cfg: String, line: String, builtin: Option<String>, placement: i64 },
    /// The folder setting `cfg` of the built-in that files a task left empty, in a project with `count`
    /// linked folders (`AMB-D-1012`). Which one the task is worked in is not the built-in's to pick, so it
    /// would file nothing and halt the run there.
    FolderUnchosen { step: String, cfg: String, count: usize, builtin: Option<String>, placement: i64 },
    /// A step nobody carries out: no agent is chosen for it where its action is placed, the role whose
    /// round reaches it names none, and its project has no agent chosen either ([`carrier`]). A pane opened on it
    /// would have no agent to start.
    AgentUnchosen { step: String, placement: i64 },
    /// A step asking for an agent this machine cannot start. A pane opened on it would come up on
    /// `command not found`.
    AgentMissing { step: String, agent: String, placement: i64 },
    /// A step run in a clean room (`AMB-D-1227`) whose agent Amenbo does not know how to start in one —
    /// its row in [`crate::harness::LAUNCHES`] has no [`crate::harness::Launch::clean_room`] line. The
    /// step would have nothing to start once the run reached it.
    CleanRoomUnsupported { step: String, agent: String, placement: i64 },
    /// A step naming a model its agent does not offer here. The pane would come up, and the agent would
    /// turn the model down inside it — which is a refusal the reader only meets once the run is away.
    ///
    /// Only raised for an agent that has already been asked what it offers, and that answered with a
    /// list ([`ModelsHere`]).
    ModelMissing { step: String, agent: String, model: String, placement: i64 },
    /// A script step whose program has no file at its path (`AMB-D-1016`). The path is checked for
    /// being a full one when it is saved; whether a file stands there is asked here, since it can be
    /// moved after that, or the automation launched on another machine.
    ScriptMissing { step: String, program: String, placement: i64 },
    /// A script step whose program is a file this machine will not run — on macOS and Linux, one with
    /// no permission to execute. The step would fail to start once the run is away.
    ScriptNotExecutable { step: String, program: String, placement: i64 },
    /// A line a run could walk while it holds the task it took, and that goes on to take another one
    /// (`to` naming where) or ends the run (`to` `None`) without the task being closed or a person being
    /// called on the way (`AMB-D-967`). The task would be left in progress with no run holding it.
    ///
    /// `step` and `exit` name the way out the line leaves by. Lines inside one task — a review sending
    /// the work back, say — are not asked about: only the ones leading out of it. `inside` as for
    /// [`Unmet::OpenExit`]: the step inside the action whose line ends the run there.
    LeavesTaskOpen {
        step: String,
        exit: String,
        to: Option<String>,
        builtin: Option<String>,
        to_builtin: Option<String>,
        placement: i64,
        inside: Option<i64>,
    },
    /// A way out of a person's own action — or of a step inside it — that declares a `task_take` output
    /// (`AMB-D-964`). Only a built-in takes the task a run works, and a step has no command to hand it
    /// on, so a step leaving by a way out that requires one is refused at `step-done` and the run
    /// stands still. Declaring one is refused while building ([`crate::ops::automation::port_add`]);
    /// a store written before that can still hold one.
    ///
    /// `step` names the action, or the step inside it, whose way out `exit` is.
    HandsOnTaskTaken { step: String, exit: String, placement: i64 },
    /// The built-in that splits by an axis, placed while its axis was there, whose axis has been deleted
    /// since (`AMB-D-987`). A run reaching it would have nothing to split by and halt, so the launch is
    /// refused here instead. `step` is the action's name, which every split shares, so the placement is
    /// named in the sentence too.
    SplitAxisGone { step: String, placement: i64 },
}

impl Unmet {
    /// The English sentence, which is what the CLI prints and what any surface holding no dictionary
    /// falls back to.
    pub fn say(&self) -> String {
        match self {
            Unmet::ExportOnly => {
                "it was written before automations had roles and is kept only to be written out — export it \
                 with `automation export`, rebuild it and import it as a new automation"
                    .to_string()
            }
            Unmet::NeverSaved => {
                "it has never been saved — a run stands on a saved version, so save it with `automation save`"
                    .to_string()
            }
            Unmet::NoSteps => "no action is placed on it".to_string(),
            Unmet::RoleStartsNowhere { role } => {
                format!(
                    "the role '{role}' starts its round nowhere — place the built-in 'take_task' and start the \
                     role there with `automation role-update --entry`"
                )
            }
            Unmet::NoFailuresTo => {
                "nobody is chosen to file a failed round to — choose a person or one of its roles with \
                 `automation update --failures-to`"
                    .to_string()
            }
            Unmet::FailureAxisEmpty { axis } => {
                format!(
                    "the task a failed round is filed as has no value on '{axis}', which this project requires \
                     — choose one with `automation update --failure-dim`"
                )
            }
            Unmet::ActionEmpty { action, placement: Some(_) } => {
                format!("the action '{action}' placed on it has no step to start at")
            }
            Unmet::ActionEmpty { action, placement: None } => {
                format!("the action '{action}' has no step to start at")
            }
            Unmet::ActionDraft { action, .. } => {
                format!(
                    "the action '{action}' placed on it is still being written — finish creating it, or give \
                     it up"
                )
            }
            Unmet::RoleStartTakesNoTask { role, step, .. } => {
                format!(
                    "the role '{role}' starts its round at '{step}', which takes no task — start it at the \
                     built-in 'take_task' with `automation role-update --entry`"
                )
            }
            Unmet::RoleStartTakesTask { role, step, .. } => {
                format!(
                    "the role '{role}' starts by a trigger, and its round starts at '{step}', which takes a \
                     task — start it elsewhere with `automation role-update --entry`, or have it start by a \
                     task"
                )
            }
            Unmet::NeedsTaskNotTaken { role, step, .. } => {
                format!(
                    "the role '{role}' starts by a trigger, with no task, and its round reaches '{step}', which \
                     works on the run's task, before taking one — file a task and take it on the way \
                     (make_task), or take '{step}' off its round"
                )
            }
            Unmet::TakeTaskOffStart { step, .. } => {
                format!(
                    "'{step}' can only stand where a role starts — start a role there with \
                     `automation role-update --entry`, or take it off"
                )
            }
            Unmet::OpenExit { step, exit, .. } => {
                format!("nothing is set to happen after {} of '{step}'", named(exit))
            }
            Unmet::UnwiredInput { step, port, .. } => {
                format!("the required input '{port}' of '{step}' has nothing reaching it")
            }
            Unmet::UnfilledExitOutput { action, exit, port, placement } => {
                // A placement stands on a saved version (`AMB-D-1000`): the wire drawn inside reaches its
                // launch only once the action is saved and the placement moved onto that version.
                let then = match placement {
                    Some(_) => {
                        ", then save the action with `automation action-save` and move this placement onto \
                         the new version with `automation place-version`"
                    }
                    None => "",
                };
                format!(
                    "the required output '{port}' of {} of the action '{action}' has nothing handed to it from \
                     a step inside — inside the action, add a wire with `automation wire-add --in-action` from \
                     an output of a step's way out that returns to '{exit}', to '{port}' (`--to 0 \
                     --to-port`){then}",
                    named(exit)
                )
            }
            Unmet::UnansweredCfg { step, cfg, .. } => {
                format!("the required setting '{cfg}' of '{step}' is unanswered")
            }
            Unmet::MisansweredCfg { step, cfg, why, .. } => {
                format!("the setting '{cfg}' of '{step}' is answered with something it does not take: {why}")
            }
            Unmet::CfgNotFound { step, cfg, line, .. } => {
                format!("the setting '{cfg}' of '{step}' names '{line}', which this project does not have")
            }
            Unmet::CfgValueClosed { step, cfg, line, .. } => {
                format!("the setting '{cfg}' of '{step}' names '{line}', a value that is closed")
            }
            Unmet::FolderUnchosen { step, cfg, count, .. } => {
                format!(
                    "the setting '{cfg}' of '{step}' is left empty, and this project has {count} linked folders \
                     — write which one the task is worked in"
                )
            }
            Unmet::AgentUnchosen { step, .. } => {
                format!(
                    "nobody is chosen to carry out '{step}' — not where its action is placed, not by its role, \
                     and the project has no agent chosen (Agent in the app's Project settings)"
                )
            }
            Unmet::AgentMissing { step, agent, .. } => {
                format!("'{step}' asks for '{agent}', which this machine cannot start")
            }
            Unmet::CleanRoomUnsupported { step, agent, .. } => {
                format!("'{step}' is run in a clean room, which '{agent}' cannot be run in")
            }
            Unmet::ModelMissing { step, agent, model, .. } => {
                format!("'{step}' asks for the model '{model}', which '{agent}' here does not offer")
            }
            Unmet::ScriptMissing { step, program, .. } => {
                format!("'{step}' runs '{program}', and there is no file there")
            }
            Unmet::ScriptNotExecutable { step, program, .. } => {
                format!(
                    "'{step}' runs '{program}', which is not allowed to be executed — give it permission \
                     (chmod +x)"
                )
            }
            Unmet::LeavesTaskOpen { step, exit, to, .. } => {
                let from = format!("{} of '{step}'", named(exit));
                match to {
                    Some(to) => format!(
                        "{from} goes on to '{to}', which takes another task, with the task taken before \
                         still open — close it, hand it back to a person, put it off, or call a person on \
                         the way"
                    ),
                    None => format!(
                        "{from} ends the run with the task it took still open — close it, hand it back \
                         to a person, put it off, or call a person on the way"
                    ),
                }
            }
            Unmet::HandsOnTaskTaken { step, exit, .. } => {
                format!(
                    "{} of '{step}' hands on the task the run works (task_take) — only a built-in takes it. \
                     Put the built-in 'take_task' or 'make_task' before it, and take that output off",
                    named(exit)
                )
            }
            Unmet::SplitAxisGone { step, placement } => {
                format!(
                    "'{step}' on placement {placement} splits by an axis that has been deleted — take the \
                     placement off and place the split again on an axis that is there"
                )
            }
        }
    }
}

impl Unmet {
    /// The code naming **this** reason, so a screen can write it in the reader's language
    /// ([`crate::ErrorCode`], `AMB-D-413`). [`Unmet::say`] is the English the CLI prints and the
    /// fallback for a surface holding no dictionary; this is the other half of the same sentence.
    pub fn code(&self) -> ErrorCode {
        match self {
            Unmet::ExportOnly => ErrorCode::NotReadyAutomationExportOnly,
            Unmet::NeverSaved => ErrorCode::NotReadyAutomationNeverSaved,
            Unmet::NoSteps => ErrorCode::NotReadyAutomationNoSteps,
            Unmet::RoleStartsNowhere { .. } => ErrorCode::NotReadyAutomationRoleStartsNowhere,
            Unmet::NoFailuresTo => ErrorCode::NotReadyAutomationNoFailuresTo,
            Unmet::FailureAxisEmpty { .. } => ErrorCode::NotReadyAutomationFailureAxisEmpty,
            Unmet::ActionEmpty { placement: Some(_), .. } => ErrorCode::NotReadyAutomationActionEmpty,
            Unmet::ActionEmpty { placement: None, .. } => ErrorCode::NotReadyActionSaveEmpty,
            Unmet::ActionDraft { .. } => ErrorCode::NotReadyAutomationActionDraft,
            Unmet::RoleStartTakesNoTask { .. } => ErrorCode::NotReadyAutomationRoleStartTakesNoTask,
            Unmet::RoleStartTakesTask { .. } => ErrorCode::NotReadyAutomationRoleStartTakesTask,
            Unmet::NeedsTaskNotTaken { .. } => ErrorCode::NotReadyAutomationNeedsTaskNotTaken,
            Unmet::TakeTaskOffStart { .. } => ErrorCode::NotReadyAutomationTakeTaskOffStart,
            Unmet::OpenExit { .. } => ErrorCode::NotReadyAutomationOpenExit,
            Unmet::UnwiredInput { .. } => ErrorCode::NotReadyAutomationUnwiredInput,
            Unmet::UnfilledExitOutput { .. } => ErrorCode::NotReadyAutomationUnfilledExitOutput,
            Unmet::UnansweredCfg { .. } => ErrorCode::NotReadyAutomationUnansweredCfg,
            Unmet::MisansweredCfg { .. } => ErrorCode::NotReadyAutomationMisansweredCfg,
            Unmet::CfgNotFound { .. } => ErrorCode::NotReadyAutomationCfgNotFound,
            Unmet::CfgValueClosed { .. } => ErrorCode::NotReadyAutomationCfgValueClosed,
            Unmet::FolderUnchosen { .. } => ErrorCode::NotReadyAutomationFolderUnchosen,
            Unmet::AgentUnchosen { .. } => ErrorCode::NotReadyAutomationAgentUnchosen,
            Unmet::AgentMissing { .. } => ErrorCode::NotReadyAutomationAgentMissing,
            Unmet::CleanRoomUnsupported { .. } => ErrorCode::NotReadyAutomationCleanRoomUnsupported,
            Unmet::ModelMissing { .. } => ErrorCode::NotReadyAutomationModelMissing,
            Unmet::ScriptMissing { .. } => ErrorCode::NotReadyAutomationScriptMissing,
            Unmet::ScriptNotExecutable { .. } => ErrorCode::NotReadyAutomationScriptNotExecutable,
            Unmet::LeavesTaskOpen { to: Some(_), .. } => ErrorCode::NotReadyAutomationTaskLeftOpen,
            Unmet::LeavesTaskOpen { to: None, .. } => ErrorCode::NotReadyAutomationTaskLeftOpenAtEnd,
            Unmet::HandsOnTaskTaken { .. } => ErrorCode::NotReadyAutomationHandsOnTaskTaken,
            Unmet::SplitAxisGone { .. } => ErrorCode::NotReadyAutomationSplitAxisGone,
        }
    }

    /// This reason as a sentence that carries its values apart from its words: the code above, the
    /// English underneath, and every name the template interpolates as a field of its own.
    ///
    /// Public because both doors hand the same thing over — the refusal raises these as its parts, and
    /// the check's own list is drawn from them (`app/src-tauri/src/automation.rs`). Read twice, the two
    /// lists came apart (`AMB-T-5287`).
    pub fn msg(&self) -> Msg {
        let msg = Msg::new(self.say()).coded(self.code());
        let msg = match self.builtin() {
            Some(key) => msg.with("builtin", key),
            None => msg,
        };
        let msg = match self.placement() {
            Some(id) => msg.with("placement", id),
            None => msg,
        };
        let msg = match self.inside() {
            Some(id) => msg.with("inside_step", id),
            None => msg,
        };
        match self {
            Unmet::ExportOnly | Unmet::NeverSaved | Unmet::NoSteps | Unmet::NoFailuresTo => msg,
            Unmet::RoleStartsNowhere { role } => msg.with("role", role),
            Unmet::FailureAxisEmpty { axis } => msg.with("axis", axis),
            Unmet::ActionEmpty { action, .. } | Unmet::ActionDraft { action, .. } => msg.with("action", action),
            Unmet::RoleStartTakesNoTask { role, step, .. }
            | Unmet::RoleStartTakesTask { role, step, .. }
            | Unmet::NeedsTaskNotTaken { role, step, .. } => msg.with("role", role).with("step", step),
            Unmet::TakeTaskOffStart { step, .. } => msg.with("step", step),
            Unmet::OpenExit { step, exit, .. } => msg.with("step", step).with("exit", exit),
            Unmet::UnwiredInput { step, port, .. } => msg.with("step", step).with("port", port),
            Unmet::UnfilledExitOutput { action, exit, port, .. } => {
                msg.with("action", action).with("exit", exit).with("port", port)
            }
            Unmet::UnansweredCfg { step, cfg, .. } | Unmet::MisansweredCfg { step, cfg, .. } => {
                msg.with("step", step).with("cfg", cfg)
            }
            Unmet::CfgNotFound { step, cfg, line, .. } | Unmet::CfgValueClosed { step, cfg, line, .. } => {
                msg.with("step", step).with("cfg", cfg).with("line", line)
            }
            Unmet::FolderUnchosen { step, cfg, count, .. } => {
                msg.with("step", step).with("cfg", cfg).with("count", count)
            }
            Unmet::AgentUnchosen { step, .. } => msg.with("step", step),
            Unmet::AgentMissing { step, agent, .. } | Unmet::CleanRoomUnsupported { step, agent, .. } => {
                msg.with("step", step).with("agent", agent)
            }
            Unmet::ModelMissing { step, model, .. } => msg.with("step", step).with("model", model),
            Unmet::ScriptMissing { step, program, .. } | Unmet::ScriptNotExecutable { step, program, .. } => {
                msg.with("step", step).with("program", program)
            }
            Unmet::LeavesTaskOpen { step, exit, to, to_builtin, .. } => {
                let msg = msg.with("step", step).with("exit", exit);
                let msg = match to {
                    Some(to) => msg.with("to", to),
                    None => msg,
                };
                match to_builtin {
                    Some(key) => msg.with("to_builtin", key),
                    None => msg,
                }
            }
            Unmet::HandsOnTaskTaken { step, exit, .. } => msg.with("step", step).with("exit", exit),
            Unmet::SplitAxisGone { step, .. } => msg.with("step", step),
        }
    }

    /// The placement this reason is about, or `None` for one about the automation as a whole or found by
    /// the action's own check.
    pub fn placement(&self) -> Option<i64> {
        match self {
            Unmet::ExportOnly
            | Unmet::NeverSaved
            | Unmet::NoSteps
            | Unmet::NoFailuresTo
            | Unmet::FailureAxisEmpty { .. }
            | Unmet::RoleStartsNowhere { .. } => None,
            Unmet::ActionEmpty { placement, .. }
            | Unmet::OpenExit { placement, .. }
            | Unmet::UnwiredInput { placement, .. }
            | Unmet::UnfilledExitOutput { placement, .. } => *placement,
            Unmet::ActionDraft { placement, .. }
            | Unmet::RoleStartTakesNoTask { placement, .. }
            | Unmet::RoleStartTakesTask { placement, .. }
            | Unmet::TakeTaskOffStart { placement, .. }
            | Unmet::NeedsTaskNotTaken { placement, .. }
            | Unmet::UnansweredCfg { placement, .. }
            | Unmet::MisansweredCfg { placement, .. }
            | Unmet::CfgNotFound { placement, .. }
            | Unmet::CfgValueClosed { placement, .. }
            | Unmet::FolderUnchosen { placement, .. }
            | Unmet::AgentUnchosen { placement, .. }
            | Unmet::AgentMissing { placement, .. }
            | Unmet::CleanRoomUnsupported { placement, .. }
            | Unmet::ModelMissing { placement, .. }
            | Unmet::ScriptMissing { placement, .. }
            | Unmet::ScriptNotExecutable { placement, .. }
            | Unmet::LeavesTaskOpen { placement, .. }
            | Unmet::HandsOnTaskTaken { placement, .. }
            | Unmet::SplitAxisGone { placement, .. } => Some(*placement),
        }
    }

    /// The step inside the placed action this reason is about, or `None` for one the automation's own
    /// picture answers — what lets a screen open the action on that step rather than the box.
    pub fn inside(&self) -> Option<i64> {
        match self {
            Unmet::OpenExit { inside, .. }
            | Unmet::UnwiredInput { inside, .. }
            | Unmet::LeavesTaskOpen { inside, .. } => *inside,
            _ => None,
        }
    }

    /// The key of the built-in `step` came from, or `None` for a person's own action or step.
    fn builtin(&self) -> Option<&str> {
        match self {
            Unmet::RoleStartTakesNoTask { builtin, .. }
            | Unmet::RoleStartTakesTask { builtin, .. }
            | Unmet::TakeTaskOffStart { builtin, .. }
            | Unmet::NeedsTaskNotTaken { builtin, .. }
            | Unmet::OpenExit { builtin, .. }
            | Unmet::UnwiredInput { builtin, .. }
            | Unmet::UnansweredCfg { builtin, .. }
            | Unmet::MisansweredCfg { builtin, .. }
            | Unmet::CfgNotFound { builtin, .. }
            | Unmet::CfgValueClosed { builtin, .. }
            | Unmet::FolderUnchosen { builtin, .. }
            | Unmet::LeavesTaskOpen { builtin, .. } => builtin.as_deref(),
            Unmet::SplitAxisGone { .. } => Some(SPLIT_BY_DIM.key),
            _ => None,
        }
    }
}

/// How a way out is spoken of in a sentence: by its name.
fn named(exit: &str) -> String {
    format!("the way out '{exit}'")
}

/// **What the store cannot answer**, handed to [`launch`] by whoever pressed it.
pub struct Launcher<'a> {
    /// The agent ids a pane can actually be opened on ([`crate::wake::startable`]), or **`None` for a
    /// machine that has not been asked**.
    ///
    /// `None` is not an empty list and must not be read as one (`AMB-D-792`): the probe starts a login
    /// shell and can be abandoned on a deadline, and an unanswered probe drawn as an answer would tell
    /// a reader with four agents installed that they have none. Where it is `None` the agent check is
    /// not made, rather than made and failed.
    pub startable: Option<&'a [String]>,
    /// The models each agent offers on this machine ([`ModelsHere`]) — empty from a caller that has
    /// asked nobody, which is every caller outside the app.
    pub models: &'a ModelsHere,
    /// **Amenbo's own default agent** — the last of the three a step's agent is chosen from, after the
    /// step at its placement and the role whose round reaches it ([`carrier`]). It is the agent chosen
    /// for the automation's project ([`crate::wake::step_agent`]) — never the one a pane was last
    /// opened with — and names no model.
    ///
    /// The store fills it from its configuration on every launch it carries
    /// ([`crate::store::Store::automation_launch`]), so a caller going through the store writes `None`.
    pub default_agent: Option<&'a str>,
    /// Whether the talk window is open — `Some(false)` refuses, and **`None` is a caller that cannot
    /// see** (`AMB-D-792`'s discipline, the same one [`Launcher::startable`] takes).
    ///
    /// A run's steps are drawn in the window's panes, so a launch made with it closed has nowhere to
    /// put them, and opening it is the workspace's own act rather than this one's. But only a caller
    /// inside the app can answer: a terminal somewhere else knows nothing about what is on screen, and
    /// a `false` written there would refuse a launch the reader could see perfectly well. So it says
    /// nothing instead, and the run waits for whatever opens its first step.
    pub workspace_open: Option<bool>,
    /// Who pressed launch, or `None` from a caller that says nothing about itself.
    pub by: Option<ActorKind>,
}

/// **What a trigger or a test run hands over with a run** — a task, **filed before the run starts**
/// under a role of the automation, rather than handed to its entry (`AMB-D-1123`): work is handed to an
/// automation as a task with a role, and each role starts from the tasks of its own waiting to be taken.
/// A test run is then started like any other, in a seat of that role ([`file_handed`]); a trigger's task
/// waits for a run to take it once there is room ([`fire`], [`top_up`]).
///
/// A trigger hands the title, notes, data and files it says, with the classification, the priority and
/// the folder written on it, the role the task is worked under and its own name for the line the task's
/// timeline gets ([`fire`], `AMB-D-1136`). A test run hands the title, the notes and the classification
/// it was given ([`crate::ops::automation_rehearse::rehearse`]). A person launching a run hands nothing:
/// they file a task with a role and attach its files to it, and the launch only opens the run
/// ([`start`]). Anything handed for a task with no title is refused: a task cannot be filed without one.
///
/// Nothing handed is the default, and a launch that hands nothing files nothing.
#[derive(Clone, Debug, Default)]
pub struct HandedAtLaunch {
    /// The title of the task filed. Blank is the same as none.
    pub title: Option<String>,
    /// Its notes. Blank is the same as none.
    pub notes: Option<String>,
    /// Its classification, as (axis, value) by name, in the order handed — a test run's. Read only where
    /// no trigger hands it.
    pub classification: Vec<(String, String)>,
    /// Its classification, as value ids — a trigger's ([`crate::model::AutomationTrigger::values`]),
    /// checked when it was written. A value closed since is carried all the same, as it is the
    /// trigger's earlier choice; an axis the project requires with no value is refused
    /// ([`crate::ops::automation::trigger_axes_empty`]).
    pub values: Vec<i64>,
    /// Its priority, `None` for none.
    pub priority: Option<Priority>,
    /// The folder it is worked in, as the id of one of the project's linked folders — `None` for none
    /// chosen ([`crate::ops::automation_builtin_make::filing_folder`], `AMB-D-1284`).
    pub at_binding_id: Option<i64>,
    /// Data as JSON, put at the end of its notes in a code block ([`notes_with_data`]). Blank is the same
    /// as none.
    pub data: Option<String>,
    /// The files attached to it, already in the blob store, in order.
    pub files: Vec<TriggerFileRead>,
    /// The role it is worked under, one of the automation's own — handed by a trigger
    /// ([`crate::model::AutomationTrigger::role_id`]). `None` files it under the automation's first role.
    pub role_id: Option<i64>,
    /// The name of the trigger that hands it, which the task's timeline names it by once it is filed
    /// ([`crate::activity_log::event::task_filed_by_trigger`]). `None` where a person launched the run.
    pub trigger: Option<String>,
}

impl HandedAtLaunch {
    fn title(&self) -> Option<&str> {
        self.title.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    fn notes(&self) -> Option<&str> {
        self.notes.as_deref().filter(|t| !t.trim().is_empty())
    }

    fn data(&self) -> Option<&str> {
        self.data.as_deref().map(str::trim).filter(|d| !d.is_empty())
    }

    /// What was handed for a task to be filed from: a title, notes, a classification, a priority, a
    /// folder, data or files.
    fn for_a_task(&self) -> bool {
        self.title().is_some()
            || self.notes().is_some()
            || !self.classification.is_empty()
            || !self.values.is_empty()
            || self.priority.is_some()
            || self.at_binding_id.is_some()
            || self.data().is_some()
            || !self.files.is_empty()
    }
}

/// **The models each agent offers here**, by agent id ([`crate::agent_models`]) — and only the agents
/// that have already been asked and answered with a list.
///
/// An agent **absent from the map is one this machine has nothing to say about**, and its steps' models
/// are left unjudged rather than judged and failed — the discipline [`Launcher::startable`] takes for the
/// same reason (`AMB-D-792`). Absent covers two cases that a screen cannot tell apart and need not:
/// nobody has asked it yet, and it was asked and could offer nothing (not signed in, no such flag, an
/// answer in a shape nothing reads). Both are "no list", never "no models".
///
/// Asking is what keeps it out of the map by default: one ask is a login shell plus a provider starting
/// up, and a check that put that behind every draw of a build screen would charge a reader seconds for
/// opening a picture (`AMB-D-865`).
pub type ModelsHere = BTreeMap<String, Vec<String>>;

/// **A caller that has asked no provider anything** — the map every [`ModelsHere`] slot takes where the
/// question cannot be put at all.
///
/// Handed back by reference rather than made at each call so a `Launcher` can hold it: a terminal is
/// outside the process that keeps the answers ([`crate::agent_models`]), and putting the question there
/// would start a provider per launch for a check the app has already made.
pub fn nothing_asked() -> &'static ModelsHere {
    static EMPTY: std::sync::OnceLock<ModelsHere> = std::sync::OnceLock::new();
    EMPTY.get_or_init(ModelsHere::new)
}

/// `<what> '<id>' not found`, the uncoded refusal the automation entities take
/// ([`crate::ops::automation`] says why).
fn not_found(what: &str, id: i64) -> Error {
    Error::not_found(format!("{what} '{id}' not found"))
}

/// **Is this automation ready to be launched?** An empty answer is yes.
///
/// The list is walked in display order, so a person reading it walks their own picture. An automation
/// kept only to be written out ([`Unmet::ExportOnly`]) has that one reason and no other: its picture is
/// not mended in place, so nothing found in it is worth saying. Otherwise the list opens with the
/// reasons that are about the automation's own settings rather than its picture: nobody chosen to
/// file a failed round to ([`Unmet::NoFailuresTo`]), and each axis the project requires that the task
/// a failed round is filed as gives no value ([`Unmet::FailureAxisEmpty`]). Both are said together, so
/// mending one does not bring the other to light afterwards. Two of the rest answer alone, beside those: an
/// automation with nothing placed on it has nothing else to say about it, and one where a run has
/// nowhere to start has nothing reachable to say it about — every other check is asked of the
/// placements a run would actually walk, and with nowhere to start that is none of them.
///
/// **A run starts where the round of its seat's role starts** (`AMB-D-1123`, [`start_of`]), so each
/// role is asked where that is: one naming no placement on the picture is
/// [`Unmet::RoleStartsNowhere`]. **What it may start at follows from how it starts** (`AMB-D-1127`,
/// `AMB-D-1132`): a role started by a task starting anywhere but the built-in that takes a task is
/// [`Unmet::RoleStartTakesNoTask`], and a role started by a trigger starting there is
/// [`Unmet::RoleStartTakesTask`]. A round started by a trigger holds no task, so one reaching a built-in
/// that works on the run's task before taking one is [`Unmet::NeedsTaskNotTaken`]
/// ([`needs_a_task_untaken`]). The other way round, the built-in that takes a task standing where no role
/// starts is [`Unmet::TakeTaskOffStart`] — once any role says where it starts; a picture whose roles all
/// start nowhere has that said of each of them instead.
///
/// **What is asked of a placement is asked of the action standing on it**, and then of every step the
/// action could open ([`steps_opened_by`]): a way out inside with nothing after it and a required input
/// inside that nothing reaches stop a run just as surely as the same gaps on the automation's picture
/// ([`inside`]). The agent and the model are asked of each step as it is placed here — the step's own
/// choice, else the default of the role whose round reaches it, else Amenbo's ([`carrier`]). A script
/// step is asked instead whether its program is a file this machine can run (`AMB-D-1016`).
///
/// `startable` is [`Launcher::startable`], and `None` leaves the agent check unmade. `models` is
/// [`Launcher::models`], and an agent it says nothing about leaves that step's model check unmade.
/// `default_agent` is [`Launcher::default_agent`], Amenbo's own default.
///
/// Asked of the draft — the automation's picture as it is written now. A launch asks it of the
/// picture it is about to read ([`check_picture`]). It is what the save asks, so it does not ask
/// whether the automation was ever saved; [`check_launch`] does.
pub fn check(
    conn: &Connection,
    automation_id: i64,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<Vec<Unmet>> {
    let automation = read::automation(conn, automation_id)?
        .ok_or_else(|| not_found("automation", automation_id))?;
    check_picture(conn, &automation, &Picture::read(conn, &automation)?, startable, models, default_agent)
}

/// **Can this automation be launched?** — [`check`], led by [`Unmet::NeverSaved`] where nobody has saved
/// it (`AMB-D-1219`). The other reasons are still said beside it, since the save refuses them too. An
/// automation kept only to be written out keeps its one reason: it is not saved either.
pub fn check_launch(
    conn: &Connection,
    automation_id: i64,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<Vec<Unmet>> {
    let mut unmet = check(conn, automation_id, startable, models, default_agent)?;
    if unmet != [Unmet::ExportOnly] && read::automation_version_latest_number(conn, automation_id)?.is_none() {
        unmet.insert(0, Unmet::NeverSaved);
    }
    Ok(unmet)
}

/// **Where the agent carrying a step out was chosen** — the first of three that names one: the step at
/// its placement, the role whose round reaches that placement, and Amenbo as a whole ([`carrier`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChosenAt {
    /// Chosen for this step where its action is placed ([`crate::model::AutomationPlacementStep`]).
    Step,
    /// The default of this role ([`AutomationRole`]).
    Role { role_id: i64 },
    /// Amenbo's own default ([`Launcher::default_agent`]).
    Amenbo,
}

/// **Who carries one step out at one placement**, and where that was chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Carrier {
    pub agent: String,
    /// `None` leaves the agent's own default model.
    pub model: Option<String>,
    pub at: ChosenAt,
    /// **Does the step's own choice set the agent apart** from the one it would otherwise fall back to
    /// (the role's, else Amenbo's)? A step that wrote down the same agent as its fallback does not. Always
    /// `false` away from [`ChosenAt::Step`].
    pub agent_by_step: bool,
    /// **Does the step's own choice set the model apart** from the one it would otherwise fall back to,
    /// as [`Carrier::agent_by_step`] does for the agent.
    pub model_by_step: bool,
}

/// **The role each placement falls back to** — for every role, in the order they are defined in, the
/// placements its round reaches ([`round_of`]). A placement more than one round reaches falls back to the
/// first of those roles. A role that names no agent is passed by: it has nothing for a step to fall back
/// to.
fn roles_by_placement<'p>(
    pic: &'p Picture,
    by_id: &BTreeMap<i64, &AutomationPlacement>,
    defs: &Defs,
) -> BTreeMap<i64, &'p AutomationRole> {
    first_round_reaching(pic, by_id, defs, pic.roles().iter().filter(|role| role.agent.is_some()))
}

/// **The first of `roles` whose round reaches each placement** — `roles` walked in the order given, a
/// placement more than one round reaches kept with the first ([`round_of`]). Every role's start still
/// stops a round, whether or not it is among `roles`.
fn first_round_reaching<'p>(
    pic: &'p Picture,
    by_id: &BTreeMap<i64, &AutomationPlacement>,
    defs: &Defs,
    roles: impl Iterator<Item = &'p AutomationRole>,
) -> BTreeMap<i64, &'p AutomationRole> {
    let starts: BTreeSet<i64> = pic.roles().iter().filter_map(|role| role.entry_placement_id).collect();
    let mut found = BTreeMap::new();
    for role in roles {
        let Some(entry) = role.entry_placement_id else { continue };
        for id in round_of(entry, pic, by_id, defs, &starts) {
            found.entry(id).or_insert(role);
        }
    }
    found
}

/// **The role whose round reaches each placement**, as placement id → role id, for the definition
/// `reads` names. Every role is walked in the order they are defined in, a role naming no agent
/// included: this is where a round goes, which a picture draws whether or not the role has an agent for
/// its steps to fall back to ([`roles_by_placement`] is that narrower one). A placement more than one
/// round reaches is the first role's; a placement no round reaches is left out.
pub fn rounds_by_placement(conn: &Connection, automation_id: i64, reads: ReadsFrom) -> Result<BTreeMap<i64, i64>> {
    let automation = read::automation(conn, automation_id)?
        .ok_or_else(|| not_found("automation", automation_id))?;
    let (pic, _) = definition(conn, &automation, reads)?;
    round_roles(conn, &pic)
}

/// **The role whose round reaches each placement of `pic`**, as [`rounds_by_placement`] reads it, for a
/// picture already read — the draft or a saved version alike.
pub(crate) fn round_roles(conn: &Connection, pic: &Picture) -> Result<BTreeMap<i64, i64>> {
    let by_id: BTreeMap<i64, &AutomationPlacement> = pic.placements.iter().map(|p| (p.id, p)).collect();
    let defs = defs_of(conn, &pic.placements)?;
    Ok(first_round_reaching(pic, &by_id, &defs, pic.roles().iter())
        .into_iter()
        .map(|(placement_id, role)| (placement_id, role.id))
        .collect())
}

/// **One task a role's round files for another role**, as the build screen draws it beside the role:
/// the placement of the built-in that files it ([`crate::ops::automation_builtin_make`]), inside the
/// round of `from_role_id`, answered with `to_role_id` as the role the task is worked under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RolePass {
    pub from_role_id: i64,
    pub to_role_id: i64,
    pub placement_id: i64,
    /// Whether the task it files is set to depend on another
    /// ([`crate::ops::automation_builtin_make::answered_depends`]).
    pub depends: bool,
    /// **The task this placement last passed to `to_role_id`**, by any run of the automation
    /// ([`crate::model::AutomationRunPass::placement_id`]) — what the build screen names the task it
    /// passes on by, the title being written only when a run files it. `None` where no run has passed one
    /// from here yet, or the ones it did have since been deleted.
    pub last_task_id: Option<i64>,
}

/// **What each role's round passes to another role**, for the definition `reads` names, in the order
/// the placements are — every placement of the built-in that files a task whose round is one role's
/// ([`rounds_by_placement`]) and whose role setting names exactly one other role. A placement filing
/// under its own round's role, or under a role its name does not settle, passes nothing. Neither does
/// one that takes the task it files ([`crate::ops::automation_builtin_make::answered_takes`]): the run
/// records no pass there, and the build screen says only what a run's pane can draw a line for.
pub fn passes_by_role(conn: &Connection, automation_id: i64, reads: ReadsFrom) -> Result<Vec<RolePass>> {
    let automation = read::automation(conn, automation_id)?
        .ok_or_else(|| not_found("automation", automation_id))?;
    let (pic, _) = definition(conn, &automation, reads)?;
    let by_id: BTreeMap<i64, &AutomationPlacement> = pic.placements.iter().map(|p| (p.id, p)).collect();
    let defs = defs_of(conn, &pic.placements)?;
    let rounds = first_round_reaching(&pic, &by_id, &defs, pic.roles().iter());
    let mut passes = Vec::new();
    for placement in &pic.placements {
        if action_builtin(conn, placement.action_id)?.as_deref() != Some(crate::ops::automation_builtin_make::KEY) {
            continue;
        }
        let Some(from) = rounds.get(&placement.id) else { continue };
        let settings = answers(&pic, placement, &defs[&placement.id]);
        let Some((_, Some(to))) = crate::ops::automation_builtin_make::answered_role(&settings, pic.roles()) else {
            continue;
        };
        if to != from.id && !crate::ops::automation_builtin_make::answered_takes(&settings) {
            let depends = crate::ops::automation_builtin_make::answered_depends(&settings);
            passes.push(RolePass {
                from_role_id: from.id,
                to_role_id: to,
                placement_id: placement.id,
                depends,
                last_task_id: None,
            });
        }
    }
    let spots: Vec<i64> = passes.iter().map(|p| p.placement_id).collect();
    let filed = read::automation_run_passes_at(conn, &spots)?;
    for pass in &mut passes {
        pass.last_task_id = filed
            .iter()
            .filter(|f| f.placement_id == Some(pass.placement_id) && f.to_role_id == Some(pass.to_role_id))
            .find_map(|f| f.task_id);
    }
    Ok(passes)
}

/// **One task a round of a run passed to another role** ([`crate::model::AutomationRunPass`]), with the
/// role it was passed from read off the round — what the run's pane draws a line between two roles by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunPass {
    /// The round that passed it.
    pub run_task_id: i64,
    /// The round's role. `None` where that role has since been taken out.
    pub from_role_id: Option<i64>,
    /// The role it was filed under. `None` where that role has since been taken out.
    pub to_role_id: Option<i64>,
    /// The task. `None` where it has since been deleted.
    pub task_id: Option<i64>,
}

/// **Every task one run's rounds passed to another role**, in the order they were filed.
pub fn passes_of_run(conn: &Connection, run_id: i64) -> Result<Vec<RunPass>> {
    let rounds: BTreeMap<i64, Option<i64>> =
        read::automation_run_tasks_of(conn, run_id)?.into_iter().map(|r| (r.id, r.role_id)).collect();
    Ok(read::automation_run_passes_of(conn, run_id)?
        .into_iter()
        .map(|pass| RunPass {
            run_task_id: pass.run_task_id,
            from_role_id: rounds.get(&pass.run_task_id).copied().flatten(),
            to_role_id: pass.to_role_id,
            task_id: pass.task_id,
        })
        .collect())
}

/// **One failed round's task waiting for the role it was filed to** — filed by a round of a launch
/// to the role the automation sends a failed round to, and not taken by any round yet. That role has
/// an incident in the launch while it waits, whether or not a round of the role is under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchIncident {
    /// The task the round was filed as.
    pub task_id: i64,
    /// The role it was filed to — the task's role.
    pub role_id: i64,
    /// The run whose round failed.
    pub run_id: i64,
    /// The round that failed.
    pub run_task_id: i64,
    /// The failed round's role. `None` where the round had none, and where it has since been taken
    /// out.
    pub from_role_id: Option<i64>,
    /// When the round failed and was filed.
    pub filed_at: Option<Timestamp>,
}

/// **Every failed round's task waiting in one launch for the role it was filed to**, in the order
/// they were filed — what says a role of the launch has an incident.
///
/// A task waits while it is `todo`, the AI's, and under one of the launch's automation's roles. It
/// stops waiting once a round takes it, once it is closed, and once a person takes it over or moves it
/// to another role. One filed to a person waits for no role and is left out. A launch that has ended
/// answers the same way, so what it left behind is still read.
pub fn incidents_waiting_in_launch(conn: &Connection, launch_id: i64) -> Result<Vec<LaunchIncident>> {
    let Some(launch) = read::automation_launch(conn, launch_id)? else { return Ok(Vec::new()) };
    let mut waiting = Vec::new();
    for run_id in read::automation_launch_run_ids(conn, launch_id)? {
        for round in read::automation_run_tasks_of(conn, run_id)? {
            let Some(task_id) = round.incident_task_id else { continue };
            let Some(task) = read::task(conn, task_id)? else { continue };
            if task.status != crate::model::TaskStatus::Todo || task.assignee_kind != Some(ActorKind::Ai) {
                continue;
            }
            let Some(role_id) = task.role_id else { continue };
            if read::automation_role(conn, role_id)?.is_none_or(|r| r.automation_id != launch.automation_id) {
                continue;
            }
            waiting.push(LaunchIncident {
                task_id,
                role_id,
                run_id,
                run_task_id: round.id,
                from_role_id: round.role_id,
                filed_at: round.ended_at,
            });
        }
    }
    waiting.sort_by_key(|incident| incident.task_id);
    Ok(waiting)
}

/// **Whether a run's step may be waiting for a person now** — the step it is on is still open, the run
/// is still going, and the step says it may wait for one (`interactive`). A step that has left, and a
/// run that has stopped or paused, waits for nobody. `last` is the run's newest step and `def` the step
/// it ran ([`def_of`]).
pub fn waits_for_person(
    run: &AutomationRun,
    last: Option<&crate::model::AutomationRunStep>,
    def: Option<&AutomationRunDef>,
) -> bool {
    run.status == AutomationRunStatus::Running
        && last.is_some_and(|step| step.ended_at.is_none())
        && def.is_some_and(|def| def.interactive)
}

/// What one line of a launch's "needs attention" says ([`LaunchAttention`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// A task a round failed on, kept from being taken until the task its failure was filed as closes.
    Stopped,
    /// A run standing on an open step that waits for a person.
    AwaitsPerson,
}

/// **One thing in a launch that needs a person's hand now** ([`attention_in_launch`]) — a task stopped
/// by the failure of its round, or a run waiting for a person. Only what stands now: a failure since
/// closed and a step since left are not in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchAttention {
    pub kind: AttentionKind,
    /// The task it is about — the stopped task, or the task the waiting run is on. `None` only for a run
    /// waiting for a person while on no task.
    pub task_id: Option<i64>,
    /// That task's title.
    pub title: Option<String>,
    /// The role whose seat it is in — the failed round's role, or the waiting run's. `None` where it had
    /// none, and where the role has since been taken out.
    pub role_id: Option<i64>,
    /// The run: the one whose round failed, or the one waiting.
    pub run_id: i64,
    /// The round: the one that failed, or the one under way. `None` for a waiting run on no round.
    pub run_task_id: Option<i64>,
    /// **The task the failure was filed as**, which the stopped task waits on. `None` for a waiting run.
    pub incident_task_id: Option<i64>,
    /// The step the run waits on. `None` for a stopped task.
    pub step_name: Option<String>,
    /// Since when: when the round failed and was filed, or when the waiting step was opened.
    pub since: Option<Timestamp>,
}

/// **What in one launch needs a person's hand now** — the stopped tasks first, in the order they were
/// filed, then the runs waiting for a person, oldest run first. Empty where nothing does, and the pane
/// then draws no such line.
///
/// - **A task is stopped** while a round of the launch failed on it, the task its failure was filed as
///   is still open, and the task still waits on that one. Whoever the failure was filed to, a person or
///   a role, the task is stopped the same way. One that failed again is named once, by its newest
///   failure. A round that failed on no task — one started by a trigger — stops no task and is not
///   named; the failure filed stands in the tasks as any other.
/// - **A run waits for a person** while it is going and stands on an open step that may wait for one
///   ([`waits_for_person`]).
///
/// What has ended is left to the history: a closed failure, a step that has left, a run that has
/// stopped.
pub fn attention_in_launch(conn: &Connection, launch_id: i64) -> Result<Vec<LaunchAttention>> {
    let mut stopped: BTreeMap<i64, LaunchAttention> = BTreeMap::new();
    for run_id in read::automation_launch_run_ids(conn, launch_id)? {
        for round in read::automation_run_tasks_of(conn, run_id)? {
            let (Some(task_id), Some(incident_id)) = (round.task_id, round.incident_task_id) else { continue };
            let Some(task) = read::task(conn, task_id)? else { continue };
            let Some(incident) = read::task(conn, incident_id)? else { continue };
            if task.status.is_closed()
                || incident.status.is_closed()
                || read::dependency_id(conn, task_id, incident_id)?.is_none()
            {
                continue;
            }
            let line = LaunchAttention {
                kind: AttentionKind::Stopped,
                task_id: Some(task_id),
                title: Some(task.title),
                role_id: round.role_id,
                run_id,
                run_task_id: Some(round.id),
                incident_task_id: Some(incident_id),
                step_name: None,
                since: round.ended_at,
            };
            let newer = |seen: &LaunchAttention| (seen.since, seen.run_task_id) <= (line.since, line.run_task_id);
            if stopped.get(&task_id).is_none_or(newer) {
                stopped.insert(task_id, line);
            }
        }
    }
    let mut found: Vec<LaunchAttention> = stopped.into_values().collect();
    found.sort_by_key(|line| (line.since, line.run_task_id));

    for run_id in read::automation_launch_run_ids_under_way(conn, launch_id)? {
        let Some(run) = read::automation_run(conn, run_id)? else { continue };
        let steps = read::automation_run_steps_of(conn, run_id)?;
        let Some(last) = steps.last() else { continue };
        let Some(def) = def_of(conn, last)? else { continue };
        if !waits_for_person(&run, Some(last), Some(&def)) {
            continue;
        }
        let round = read::automation_run_task_last(conn, run_id)?.filter(|round| round.ended_at.is_none());
        let task_id = round.as_ref().and_then(|round| round.task_id);
        let title = match task_id {
            Some(id) => read::task_title(conn, id)?,
            None => None,
        };
        found.push(LaunchAttention {
            kind: AttentionKind::AwaitsPerson,
            task_id: title.as_ref().and(task_id),
            title,
            role_id: run.role_id.or_else(|| round.as_ref().and_then(|round| round.role_id)),
            run_id,
            run_task_id: round.as_ref().map(|round| round.id),
            incident_task_id: None,
            step_name: Some(def.name),
            since: last.started_at,
        });
    }
    Ok(found)
}

/// **The placements one round reaches** — walked from where it starts, as [`reachable`] walks, but not
/// on into a placement in `starts` other than its own: that is where another role's round begins, and a line going there has left this round.
fn round_of(
    entry: i64,
    pic: &Picture,
    by_id: &BTreeMap<i64, &AutomationPlacement>,
    defs: &Defs,
    starts: &BTreeSet<i64>,
) -> BTreeSet<i64> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![entry];
    while let Some(id) = todo.pop() {
        if (id != entry && starts.contains(&id)) || !by_id.contains_key(&id) || !seen.insert(id) {
            continue;
        }
        for exit in defs[&id].action_exits() {
            if let Some(next) = pic.edge_for_exit(id, exit.id).and_then(|e| e.to_id) {
                todo.push(next);
            }
        }
    }
    seen
}

/// **Who carries one step out at one placement**: the agent chosen for the step there, else the default
/// of the role the placement falls back to ([`roles_by_placement`]), else Amenbo's own default. `None`
/// where none of the three names one.
///
/// **The model comes from where the agent did.** It is the agent's model and is named only beside it
/// (`AMB-D-865`), so a step's agent is never put with a role's model. Amenbo's default names no model,
/// which is the agent's own default.
///
/// **The agent and the model are each marked as the step's own or not** (`agent_by_step`,
/// `model_by_step`), so a step that set only the model apart shows only the model as its own.
fn carrier(
    pic: &Picture,
    roles: &BTreeMap<i64, &AutomationRole>,
    placement_id: i64,
    step_id: i64,
    default_agent: Option<&str>,
) -> Option<Carrier> {
    let fallen = fallen_back(roles, placement_id, default_agent);
    let Some(chosen) = pic.chosen(placement_id, step_id) else { return fallen };
    // Each of the two is the step's own only where it differs from what the step would fall back to, so
    // a choice that wrote the fallback's value down again is not told apart from it. A step that names no
    // model leaves it to the agent's own default and sets no model of its own, whatever it falls back to.
    // With nothing to fall back to, the agent is the step's.
    let agent_by_step = fallen.as_ref().is_none_or(|fallen| chosen.agent != fallen.agent);
    let model_by_step =
        chosen.model.is_some() && fallen.as_ref().is_none_or(|fallen| chosen.model != fallen.model);
    Some(Carrier {
        agent: chosen.agent.clone(),
        model: chosen.model.clone(),
        at: ChosenAt::Step,
        agent_by_step,
        model_by_step,
    })
}

/// **What a step falls back to where it chose nothing** — the default of the role the placement falls
/// back to ([`roles_by_placement`]), else Amenbo's own default ([`carrier`]).
fn fallen_back(
    roles: &BTreeMap<i64, &AutomationRole>,
    placement_id: i64,
    default_agent: Option<&str>,
) -> Option<Carrier> {
    let fallen = |agent: String, model: Option<String>, at: ChosenAt| Carrier {
        agent,
        model,
        at,
        agent_by_step: false,
        model_by_step: false,
    };
    if let Some(role) = roles.get(&placement_id) {
        if let Some(agent) = &role.agent {
            return Some(fallen(agent.clone(), role.model.clone(), ChosenAt::Role { role_id: role.id }));
        }
    }
    default_agent.map(|agent| fallen(agent.to_string(), None, ChosenAt::Amenbo))
}

/// **Who carries each step out**, keyed by (placement, step), for the definition `reads` names — every
/// step an agent carries out, wherever one of the three names somebody ([`carrier`]). A built-in and a
/// script are left out: Amenbo carries the one out and the other is its own program.
pub fn carriers(
    conn: &Connection,
    automation_id: i64,
    reads: ReadsFrom,
    default_agent: Option<&str>,
) -> Result<BTreeMap<(i64, i64), Carrier>> {
    let automation = read::automation(conn, automation_id)?
        .ok_or_else(|| not_found("automation", automation_id))?;
    let (pic, _) = definition(conn, &automation, reads)?;
    let by_id: BTreeMap<i64, &AutomationPlacement> = pic.placements.iter().map(|p| (p.id, p)).collect();
    let defs = defs_of(conn, &pic.placements)?;
    let roles = roles_by_placement(&pic, &by_id, &defs);
    let mut found = BTreeMap::new();
    for placement in &pic.placements {
        for step in &defs[&placement.id].steps {
            if step.builtin.is_some() || step.script.is_some() {
                continue;
            }
            if let Some(carried) = carrier(&pic, &roles, placement.id, step.id, default_agent) {
                found.insert((placement.id, step.id), carried);
            }
        }
    }
    Ok(found)
}

/// **The axes the automation's project requires that the classification a failed round's task is filed
/// with gives no value**, by name, in the project's order of axes ([`Unmet::FailureAxisEmpty`]). The time
/// axis's value for today is counted as given where the classification gives none on it, since the
/// failure is filed under it then ([`crate::ops::automation_stop`]).
fn failure_axes_empty(conn: &Connection, automation: &Automation) -> Result<Vec<String>> {
    let mut given: Vec<i64> = automation.failure_values.iter().map(|v| v.dimension_id).collect();
    let today = crate::time::today();
    if let Some((axis, _)) = crate::ops::task::time_axis_default(conn, automation.project_id, today, &given)? {
        given.push(axis);
    }
    Ok(read::required_dimensions(conn, automation.project_id, crate::model::ClassifiedSide::Task)?
        .into_iter()
        .filter(|(axis, _)| !given.contains(axis))
        .map(|(_, name)| name)
        .collect())
}

/// [`check`], asked of `pic` — the draft or a saved version of `automation` ([`ReadsFrom`]).
fn check_picture(
    conn: &Connection,
    automation: &Automation,
    pic: &Picture,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<Vec<Unmet>> {
    if automation.export_only {
        return Ok(vec![Unmet::ExportOnly]);
    }
    // Read off the automation, not off `pic`: where a failed round goes is not part of a saved version,
    // so a launch of one asks the automation as it stands now.
    let mut unmet = Vec::new();
    if automation.failures_to.is_none() {
        unmet.push(Unmet::NoFailuresTo);
    }
    for axis in failure_axes_empty(conn, automation)? {
        unmet.push(Unmet::FailureAxisEmpty { axis });
    }
    let placements = &pic.placements;
    if placements.is_empty() {
        unmet.push(Unmet::NoSteps);
        return Ok(unmet);
    }
    let by_id: BTreeMap<i64, &AutomationPlacement> = placements.iter().map(|p| (p.id, p)).collect();
    let routed = role_entries(pic, &by_id);
    let defs = defs_of(conn, placements)?;
    for role in pic.roles() {
        let Some(start) = role.entry_placement_id.and_then(|id| by_id.get(&id).copied()) else {
            unmet.push(Unmet::RoleStartsNowhere { role: role.name.clone() });
            continue;
        };
        // A role started by a task starts at the built-in that takes one, and a role started by a
        // trigger anywhere but there (`AMB-D-1132`).
        let takes = takes_a_task_first(conn, start)?;
        if takes == (role.starts_by == RoleStart::Task) {
            continue;
        }
        let (step, builtin) = (action_name(conn, start.action_id)?, action_builtin(conn, start.action_id)?);
        let (name, placement) = (role.name.clone(), start.id);
        unmet.push(match role.starts_by {
            RoleStart::Task => Unmet::RoleStartTakesNoTask { role: name, step, builtin, placement },
            RoleStart::Trigger => Unmet::RoleStartTakesTask { role: name, step, builtin, placement },
        });
    }
    for role in pic.roles().iter().filter(|role| role.starts_by == RoleStart::Trigger) {
        unmet.extend(needs_a_task_untaken(conn, pic, role, &routed, &by_id, &defs)?);
    }
    for placement in placements {
        if takes_a_task_off_start(conn, &routed, placement)? {
            unmet.push(Unmet::TakeTaskOffStart {
                step: action_name(conn, placement.action_id)?,
                builtin: Some(TAKE_TASK.key.to_string()),
                placement: placement.id,
            });
        }
    }
    let ways = WaysOn::of(pic, &routed, &defs);
    let live = reachable(&ways);
    let roles = roles_by_placement(pic, &by_id, &defs);

    for placement in placements {
        if let Some(action) = read::automation_action(conn, placement.action_id)?.filter(|a| a.draft) {
            unmet.push(Unmet::ActionDraft { action: action.name, placement: placement.id });
        }
    }
    for placement in placements.iter().filter(|p| live.contains(&p.id)) {
        let def = &defs[&placement.id];
        let name = action_name(conn, placement.action_id)?;
        let builtin = action_builtin(conn, placement.action_id)?;
        // A built-in whose setting chooses its way out never leaves by the other, so nothing has to
        // follow that one.
        let never_taken = never_taken(conn, pic, placement, def)?;
        let settings = answers(pic, placement, def);
        // What a run reaches before this placement: walked at most once, for all of its inputs and those
        // of the steps inside it, and never kept for another placement, which is walked around instead.
        let mut before = None;
        for exit in def.action_exits() {
            if never_taken.is_some() && Some(exit.name.as_str()) == never_taken {
                continue;
            }
            // The error way out is the one nobody has to answer for. Every step and every action is
            // born carrying it (crate::ops::automation), so asking for an edge on each of them
            // would put one more thing to write on every action somebody places — for the case that
            // is already handled. Left alone it halts the run and calls a person, and an edge on it
            // is how somebody says otherwise.
            if exit.name == ERROR_EXIT {
                continue;
            }
            // A way out that hands on the task taken goes where the task's role starts, in an automation
            // whose roles say where that is (`by_role`) — no line drawn from it is walked, unless the
            // built-in itself stands where a role starts.
            if goes_by_role(&routed, placement.id, def, exit.id) {
                continue;
            }
            // A way out of the split by an axis is one of the axis's values, and a value added to the
            // axis adds one without anybody touching the automation (`AMB-D-1140`). Leaving it without a
            // line is how somebody says a task of that value is not this automation's to take — the
            // role's take is narrowed to keep it out — and a run that gets one anyway stops there (`onward`).
            // The split by its input is let through the same way (`AMB-D-1234`): a value nobody drew a
            // line from stops the run that is handed it, and only that run.
            if splits(builtin.as_deref()) {
                continue;
            }
            if !decided(pic, placement.id, exit.id, &by_id) {
                unmet.push(Unmet::OpenExit {
                    step: name.clone(),
                    exit: exit.name.clone(),
                    builtin: builtin.clone(),
                    placement: Some(placement.id),
                    inside: None,
                });
            }
        }
        for port in def.action_inputs() {
            if port.required && !fed(pic, placement, port.id, &live, &ways, &defs, &mut before) {
                unmet.push(Unmet::UnwiredInput {
                    step: name.clone(),
                    port: port.name,
                    builtin: builtin.clone(),
                    placement: Some(placement.id),
                    inside: None,
                });
            }
        }
        for cfg in &settings {
            match cfg.value.as_deref() {
                None if cfg.required => unmet.push(Unmet::UnansweredCfg {
                    step: name.clone(),
                    cfg: cfg.name.clone(),
                    builtin: builtin.clone(),
                    placement: placement.id,
                }),
                None => {}
                Some(value) => {
                    let why = crate::ops::automation::answer_misfit(cfg.kind, cfg.options.as_deref(), value);
                    if let Some(why) = why {
                        unmet.push(Unmet::MisansweredCfg {
                            step: name.clone(),
                            cfg: cfg.name.clone(),
                            why,
                            builtin: builtin.clone(),
                            placement: placement.id,
                        });
                    }
                }
            }
        }
        if builtin.as_deref() == Some(crate::ops::automation_builtin_make::KEY) {
            let unfound = crate::ops::automation_builtin_make::unfound(conn, &settings, automation.project_id)?;
            let role = crate::ops::automation_builtin_make::unfound_role(&settings, pic.roles());
            for (cfg, line) in unfound.into_iter().chain(role) {
                unmet.push(Unmet::CfgNotFound {
                    step: name.clone(),
                    cfg: cfg.to_string(),
                    line,
                    builtin: builtin.clone(),
                    placement: placement.id,
                });
            }
            let classify = crate::ops::automation_builtin_make::CLASSIFY;
            for line in crate::ops::automation_builtin_make::closed_values(conn, &settings, automation.project_id)? {
                unmet.push(Unmet::CfgValueClosed {
                    step: name.clone(),
                    cfg: classify.to_string(),
                    line,
                    builtin: builtin.clone(),
                    placement: placement.id,
                });
            }
            let folder = crate::ops::automation_builtin_make::FOLDER;
            if let Some(count) =
                crate::ops::automation_builtin_make::folder_unchosen(conn, &settings, automation.project_id)?
            {
                unmet.push(Unmet::FolderUnchosen {
                    step: name.clone(),
                    cfg: folder.to_string(),
                    count,
                    builtin: builtin.clone(),
                    placement: placement.id,
                });
            }
        }
        if crate::ops::automation_builtin_split::lost_its_axis(conn, placement.action_id)? {
            unmet.push(Unmet::SplitAxisGone { step: name.clone(), placement: placement.id });
        }
        let steps = steps_opened_by(def);
        if builtin.is_none() {
            push_new(&mut unmet, hands_on_the_task(placement, def, &name, &steps));
        }
        if steps.is_empty() {
            unmet.push(Unmet::ActionEmpty { action: name.clone(), placement: Some(placement.id) });
            continue;
        }
        let fed_here = |port| Ok(fed(pic, placement, port, &live, &ways, &defs, &mut before));
        push_new(&mut unmet, inside(def, Some(placement.id), &steps, fed_here)?);
        if builtin.is_none() {
            push_new(&mut unmet, unfilled_exit_outputs(def, &name, Some(placement.id), &steps));
        }
        // A built-in names no agent and no model: Amenbo carries it out itself (`AMB-D-964`).
        for step in steps.iter().filter(|step| step.builtin.is_none()) {
            // Nor does a script: its program is what is started, so that is what is asked about.
            if let Some(script) = &step.script {
                push_new(&mut unmet, unrunnable(&script.program, &step.name, placement.id).into_iter().collect());
                continue;
            }
            let mut found = Vec::new();
            let Some(chosen) = carrier(pic, &roles, placement.id, step.id, default_agent) else {
                found.push(Unmet::AgentUnchosen { step: step.name.clone(), placement: placement.id });
                push_new(&mut unmet, found);
                continue;
            };
            if let Some(startable) = startable {
                if !startable.iter().any(|id| id == &chosen.agent) {
                    found.push(Unmet::AgentMissing {
                        step: step.name.clone(),
                        agent: chosen.agent.clone(),
                        placement: placement.id,
                    });
                }
            }
            // A clean room is started on a line of its own, and only the providers whose row spells one
            // can be (`AMB-D-1226`). Asked whatever this machine has, since it is the catalog's answer
            // and not the machine's.
            if step.clean_room && crate::harness::find_launch(&chosen.agent).and_then(|l| l.clean_room.as_ref()).is_none() {
                found.push(Unmet::CleanRoomUnsupported {
                    step: step.name.clone(),
                    agent: chosen.agent.clone(),
                    placement: placement.id,
                });
            }
            // Asked of the chosen model, and only where the agent offered a list (`ModelsHere`). A
            // choice naming no model is on whatever the provider's own settings have, which is not a
            // name this could judge.
            if let (Some(model), Some(offered)) = (chosen.model.as_deref(), models.get(&chosen.agent)) {
                if !offered.iter().any(|id| id == model) {
                    found.push(Unmet::ModelMissing {
                        step: step.name.clone(),
                        agent: chosen.agent.clone(),
                        model: model.to_string(),
                        placement: placement.id,
                    });
                }
            }
            push_new(&mut unmet, found);
        }
    }
    push_new(&mut unmet, leaves_task_open(conn, pic, &routed, &live, &by_id, &defs)?);
    Ok(unmet)
}

/// **The action each placement of one automation stands on**, by placement id — read once, as the
/// version the placement points at holds it ([`ActionDef::placed`]), and asked by every check and every
/// step assembled below rather than the action's rows as they stand now.
type Defs = BTreeMap<i64, ActionDef>;

fn defs_of(conn: &Connection, placements: &[AutomationPlacement]) -> Result<Defs> {
    placements.iter().map(|p| Ok((p.id, ActionDef::placed(conn, p)?))).collect()
}

/// **Is what is inside this action ready to be saved?** An empty answer is yes.
///
/// Only what the action answers for on its own is asked: that it has a step to open
/// ([`Unmet::ActionEmpty`]), of every step it could open, the two questions [`inside`] puts — a way
/// out with nothing after it, and a required input nothing inside reaches — and of its own ways out,
/// a required output no step inside hands anything to ([`unfilled_exit_outputs`]). An input wired in from the
/// action itself counts where the action declares it; whether something reaches that input is asked of
/// each placement, at the automation's launch check. So is everything chosen or answered where the action
/// is placed — the agents, the settings — and the lines out of the action.
pub fn check_action(conn: &Connection, action_id: i64) -> Result<Vec<Unmet>> {
    let action = read::automation_action(conn, action_id)?.ok_or_else(|| not_found("action", action_id))?;
    let def = ActionDef::live(conn, action_id)?;
    let steps = steps_opened_by(&def);
    if steps.is_empty() {
        return Ok(vec![Unmet::ActionEmpty { action: action.name, placement: None }]);
    }
    let mut unmet = inside(&def, None, &steps, |_| Ok(true))?;
    if action.builtin.is_none() {
        unmet.extend(unfilled_exit_outputs(&def, &action.name, None, &steps));
    }
    Ok(unmet)
}

/// **Why the program of a script step could not be started here**, or `None` when it could
/// (`AMB-D-1016`): no file at the path, or — on macOS and Linux — a file with no execute permission.
/// Windows runs a file by what it is rather than by a permission, so there a file standing there is
/// enough.
fn unrunnable(program: &str, step: &str, placement: i64) -> Option<Unmet> {
    let (step, program) = (step.to_string(), program.to_string());
    let meta = match std::fs::metadata(&program) {
        Ok(meta) if meta.is_file() => meta,
        _ => return Some(Unmet::ScriptMissing { step, program, placement }),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Some(Unmet::ScriptNotExecutable { step, program, placement });
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    None
}

/// **The lines that leave a taken task open** (`AMB-D-967`), walked from every way out that hands a
/// task on.
///
/// While a run holds the task it took, the walk goes on through the placements it reaches and stops at
/// the ones that settle the task: the built-ins that close it, hand it back to a person or put it off,
/// and a line that stops the run and calls a person (the error way out with nothing after it is one — it
/// halts). Reaching the run's end, or a placement that takes a task, before any of them is the line
/// refused — a line back to where a role's round starts among them, since that is the built-in that
/// takes a task (`AMB-D-1123`). A placement already walked is not walked again, so a line back within
/// the task — a review sending the work back — is followed once and asked nothing.
///
/// **The built-in that takes a task standing where no role starts is left out**, both as a line's end
/// and as where a walk begins: it is refused for where it stands ([`Unmet::TakeTaskOffStart`],
/// `AMB-D-1132`), and the same placement is not refused twice.
///
/// **The picture inside an action is opened too.** A line in there can end the run on its own, and
/// that is the same task left open. What takes a task and what closes one are asked of the action as a
/// whole: taking is declared on the action's ways out, and the built-in that closes stands on a
/// placement of its own (`AMB-D-969`).
fn leaves_task_open(
    conn: &Connection,
    pic: &Picture,
    routed: &[i64],
    live: &BTreeSet<i64>,
    by_id: &BTreeMap<i64, &AutomationPlacement>,
    defs: &Defs,
) -> Result<Vec<Unmet>> {
    let mut unmet = Vec::new();
    for &start in live {
        let Some(placement) = by_id.get(&start) else { continue };
        if takes_a_task_off_start(conn, routed, placement)? {
            continue;
        }
        let def = &defs[&placement.id];
        let never = never_taken(conn, pic, placement, def)?;
        let mut lines = Vec::new();
        for exit in def.action_exits() {
            if Some(exit.name.as_str()) == never {
                continue;
            }
            if hands_on_taken(def, exit.id) {
                lines.push((*placement, exit));
            }
        }
        let mut walked = BTreeSet::new();
        while let Some((from, exit)) = lines.pop() {
            // The way out that hands on the task taken goes on to where each role starts (`by_role`),
            // unless the built-in itself stands where a role starts; any other goes where its line is
            // drawn to.
            let tos: Vec<&AutomationPlacement> = if goes_by_role(routed, from.id, &defs[&from.id], exit.id) {
                routed.iter().filter_map(|id| by_id.get(id).copied()).collect()
            } else {
                let Some(edge) = pic.edge_for_exit(from.id, exit.id) else {
                    // Nothing drawn: the error way out halts, and any other is refused as an open way out.
                    continue;
                };
                match edge.ends {
                    AutomationEnds::Halt | AutomationEnds::Exit => continue,
                    AutomationEnds::Done => {
                        push_new(
                            &mut unmet,
                            vec![Unmet::LeavesTaskOpen {
                                step: action_name(conn, from.action_id)?,
                                exit: exit.name.clone(),
                                to: None,
                                builtin: action_builtin(conn, from.action_id)?,
                                to_builtin: None,
                                placement: from.id,
                                inside: None,
                            }],
                        );
                        continue;
                    }
                    AutomationEnds::Go => match edge.to_id.and_then(|id| by_id.get(&id)) {
                        Some(to) => vec![*to],
                        None => continue,
                    },
                }
            };
            for to in tos {
                if lets_go_of_the_task(conn, to.action_id)? || takes_a_task_off_start(conn, routed, to)? {
                    continue;
                }
                if takes_a_task(conn, pic, to, &defs[&to.id])? {
                    push_new(
                        &mut unmet,
                        vec![Unmet::LeavesTaskOpen {
                            step: action_name(conn, from.action_id)?,
                            exit: exit.name.clone(),
                            to: Some(action_name(conn, to.action_id)?),
                            builtin: action_builtin(conn, from.action_id)?,
                            to_builtin: action_builtin(conn, to.action_id)?,
                            placement: from.id,
                            inside: None,
                        }],
                    );
                    continue;
                }
                if !walked.insert(to.id) {
                    continue;
                }
                push_new(&mut unmet, ends_inside(to, &defs[&to.id]));
                for exit in defs[&to.id].action_exits() {
                    lines.push((to, exit));
                }
            }
        }
    }
    Ok(unmet)
}

/// **The ways out of a person's own action that hand on the task a run works** ([`Unmet::HandsOnTaskTaken`]),
/// asked of the action's own ways out and of every step inside it the action could open. A step's way
/// out mirrored on the action's under the same name is said once.
fn hands_on_the_task(
    placement: &AutomationPlacement,
    def: &ActionDef,
    action: &str,
    steps: &[AutomationStep],
) -> Vec<Unmet> {
    let mut owners = vec![(AutomationOwner::Action, def.action_id, action.to_string())];
    owners.extend(steps.iter().map(|step| (AutomationOwner::Step, step.id, step.name.clone())));
    let mut found = Vec::new();
    for (owner, owner_id, name) in owners {
        for exit in def.exits_of(owner, owner_id) {
            if hands_on_taken(def, exit.id) {
                push_new(
                    &mut found,
                    vec![Unmet::HandsOnTaskTaken { step: name.clone(), exit: exit.name, placement: placement.id }],
                );
            }
        }
    }
    found
}

/// Whether a placement of this action lets go of the task the run holds — the built-in that closes it
/// (`AMB-D-964`), the one that hands it back to a person and goes on, or the one that puts it off and
/// goes on.
fn lets_go_of_the_task(conn: &Connection, action_id: i64) -> Result<bool> {
    let lets_go = [
        crate::ops::automation_builtin_close::CLOSE_TASK.key,
        crate::ops::automation_builtin_hand_back::HAND_BACK_TASK.key,
        crate::ops::automation_builtin_defer::DEFER_TASK.key,
    ];
    Ok(action_builtin(conn, action_id)?.is_some_and(|key| lets_go.contains(&key.as_str())))
}

/// The lines inside the action standing on one placement that end the run, each named by the step and
/// the way out it leaves by.
fn ends_inside(placement: &AutomationPlacement, def: &ActionDef) -> Vec<Unmet> {
    let mut found = Vec::new();
    for step in steps_opened_by(def) {
        for exit in def.exits_of(AutomationOwner::Step, step.id) {
            if def.edge_for_exit(step.id, exit.id).is_some_and(|e| e.ends == AutomationEnds::Done) {
                found.push(Unmet::LeavesTaskOpen {
                    step: step.name.clone(),
                    exit: exit.name,
                    to: None,
                    builtin: step.builtin.clone(),
                    to_builtin: None,
                    placement: placement.id,
                    inside: Some(step.id),
                });
            }
        }
    }
    found
}

/// **The way out a line is keyed to**, where that row is one the given owner declares in `def` — `None`
/// for a line keyed to nothing, or to a row that is not there or belongs elsewhere.
fn declared_exit(
    def: &ActionDef,
    exit_id: Option<i64>,
    owner_kind: AutomationOwner,
    owner_id: i64,
) -> Option<&AutomationExit> {
    def.exit(exit_id?).filter(|exit| exit.owner_kind == owner_kind && exit.owner_id == owner_id)
}

/// **What is missing inside the action standing on one placement** — the same two questions the
/// placement is asked, put to every step a run could open inside it ([`steps_opened_by`]).
///
/// **A way out of a step is decided** where a line inside the action goes on from it: to another of its
/// steps, to closing or halting the run, or back to one of the action's ways out — and that last only
/// where the action really declares the way out it names. What follows the action's way out is the
/// automation's to say, and asked of the placement above. The error way out is left alone here for the
/// reason it is left alone there.
///
/// **A required input of a step is reached** by a wire inside the action from a step the run could
/// open, whose way out hands on a port of that name, or by a wire from the action itself
/// ([`ACTION_BOUNDARY`]) — which counts only where the action declares that input and `fed` says
/// something reaches it: on a placement, something on the automation's picture ([`fed`]); asked of the
/// action alone ([`check_action`]), the declaration is all there is to ask. It is the same walk a run
/// makes when it hands a step its values ([`crate::ops::automation_step`]).
///
/// `placement` is the one the reasons name, `None` when the action is asked on no picture.
fn inside(
    def: &ActionDef,
    placement: Option<i64>,
    steps: &[AutomationStep],
    mut fed: impl FnMut(i64) -> Result<bool>,
) -> Result<Vec<Unmet>> {
    let opened: BTreeSet<i64> = steps.iter().map(|s| s.id).collect();
    let mut unmet = Vec::new();
    for step in steps {
        for exit in def.exits_of(AutomationOwner::Step, step.id) {
            if exit.name == ERROR_EXIT {
                continue;
            }
            let decided = match def.edge_for_exit(step.id, exit.id) {
                None => false,
                Some(edge) => match edge.ends {
                    AutomationEnds::Done | AutomationEnds::Halt => true,
                    AutomationEnds::Go => edge.to_id.is_some_and(|to| opened.contains(&to)),
                    AutomationEnds::Exit => {
                        declared_exit(def, edge.exit_to_id, AutomationOwner::Action, def.action_id).is_some()
                    }
                },
            };
            if !decided {
                unmet.push(Unmet::OpenExit {
                    step: step.name.clone(),
                    exit: exit.name.clone(),
                    builtin: step.builtin.clone(),
                    placement,
                    inside: Some(step.id),
                });
            }
        }
        for port in def.ports_of(AutomationPortOwner::Step, step.id, AutomationPortDirection::In) {
            if !port.required {
                continue;
            }
            let mut reached = false;
            let mut before = None;
            for wire in def.wires.iter().filter(|w| w.to_id == step.id && w.to_port_id == port.id) {
                reached = if wire.from_id == ACTION_BOUNDARY {
                    let declared = def.action_inputs().iter().any(|p| p.id == wire.from_port_id);
                    declared && fed(wire.from_port_id)?
                } else if opened.contains(&wire.from_id) {
                    // Only a step a run opens before this one hands anything on to its first opening:
                    // its own way out, or that of a step only reached through it, leaves the input empty
                    // then (`AMB-T-5641`), as on the automation's picture (`fed`).
                    if before.is_none() {
                        before = Some(steps_reached(def, steps, Some(step.id)));
                    }
                    if !before.as_ref().is_some_and(|b| b.contains(&wire.from_id)) {
                        continue;
                    }
                    match declared_exit(def, wire.from_exit_id, AutomationOwner::Step, wire.from_id) {
                        Some(exit) => def.outs_of(exit.id).iter().any(|p| p.id == wire.from_port_id),
                        None => false,
                    }
                } else {
                    false
                };
                if reached {
                    break;
                }
            }
            if !reached {
                unmet.push(Unmet::UnwiredInput {
                    step: step.name.clone(),
                    port: port.name,
                    builtin: step.builtin.clone(),
                    placement,
                    inside: Some(step.id),
                });
            }
        }
    }
    Ok(unmet)
}

/// **The required outputs of the action's own ways out that no step inside fills**
/// ([`Unmet::UnfilledExitOutput`]).
///
/// **An output is filled** by a wire into the action's edge ([`ACTION_BOUNDARY`]) under that output,
/// drawn from an output a step the run could open declares on one of its ways out, where the line from
/// that way out returns to this very way out of the action ([`returns_to`]). It is the rule a launch
/// follows when it hands a step what the action before it handed on ([`wired_into`]): a wire from a way
/// out that leaves by another of the action's ways out, or by none, is never read for this one.
fn unfilled_exit_outputs(
    def: &ActionDef,
    action: &str,
    placement: Option<i64>,
    steps: &[AutomationStep],
) -> Vec<Unmet> {
    let opened: BTreeSet<i64> = steps.iter().map(|s| s.id).collect();
    let mut unmet = Vec::new();
    for exit in def.action_exits() {
        if exit.name == ERROR_EXIT {
            continue;
        }
        for port in def.outs_of(exit.id) {
            if !port.required {
                continue;
            }
            let filled = def.wires.iter().any(|wire| {
                wire.to_id == ACTION_BOUNDARY
                    && wire.to_port_id == port.id
                    && opened.contains(&wire.from_id)
                    && declared_exit(def, wire.from_exit_id, AutomationOwner::Step, wire.from_id).is_some_and(
                        |from| {
                            returns_to(def, wire.from_id, from.id) == Some(exit.id)
                                && def.outs_of(from.id).iter().any(|p| p.id == wire.from_port_id)
                        },
                    )
            });
            if !filled {
                unmet.push(Unmet::UnfilledExitOutput {
                    action: action.to_string(),
                    exit: exit.name.clone(),
                    port: port.name,
                    placement,
                });
            }
        }
    }
    unmet
}

/// Add what one placement is missing, leaving out what is already said. A reason names its placement, so
/// the same gap in an action placed twice is kept once per placement — what this leaves out is the same
/// line found again, as the walk for lines that leave a task open does from several starts.
fn push_new(unmet: &mut Vec<Unmet>, found: Vec<Unmet>) {
    for one in found {
        if !unmet.contains(&one) {
            unmet.push(one);
        }
    }
}

/// The key of the built-in standing on a placement, or `None` for an action somebody wrote — what lets
/// a screen turn [`action_name`] into its own language (`AMB-D-964`).
fn action_builtin(conn: &Connection, action_id: i64) -> Result<Option<String>> {
    Ok(read::automation_action(conn, action_id)?.and_then(|a| a.builtin))
}

/// What a placement is called in a refusal: the name of the action standing on it.
fn action_name(conn: &Connection, action_id: i64) -> Result<String> {
    Ok(read::automation_action(conn, action_id)?
        .map(|a| a.name)
        .unwrap_or_else(|| format!("action '{action_id}'")))
}

/// **The steps a run opens when it reaches one action** — the one it starts at, and every step the
/// picture inside leads on to from there. An action with no entry opens none of them, which is what
/// [`Unmet::ActionEmpty`] is raised on.
///
/// Which of them one run walks is decided by the ways out taken while it goes; this is every one it
/// could walk, in display order, and that is what the agent and the model are asked of ([`carrier`])
/// and what a run reads of the placement ([`step_def`]).
/// A step nothing inside leads to is left out for the reason [`reachable`] leaves a placement out: no
/// pane ever comes up on it, so refusing the launch over the agent it names would hold a run back for
/// a box still being drawn.
fn steps_opened_by(def: &ActionDef) -> Vec<AutomationStep> {
    let seen = steps_reached(def, &def.steps, None);
    def.steps.iter().filter(|step| seen.contains(&step.id)).cloned().collect()
}

/// **The steps of one action walked from its entry**, without passing through `avoiding` — with it,
/// what a run can open before it first comes to that step, the step itself not among them. The walk
/// [`reachable_without`] takes over the placements, taken over the picture inside.
fn steps_reached(def: &ActionDef, steps: &[AutomationStep], avoiding: Option<i64>) -> BTreeSet<i64> {
    let Some(entry) = def.entry_step_id else {
        return BTreeSet::new();
    };
    let ids: BTreeSet<i64> = steps.iter().map(|s| s.id).collect();
    let mut seen = BTreeSet::new();
    let mut todo = vec![entry];
    while let Some(id) = todo.pop() {
        if Some(id) == avoiding || !ids.contains(&id) || !seen.insert(id) {
            continue;
        }
        for edge in def.edges_from(id) {
            if let Some(next) = edge.to_id {
                todo.push(next);
            }
        }
    }
    seen
}

/// **Where a run goes on to from each placement**, put together once for every walk one check takes over
/// the picture ([`reachable`], [`reachable_without`]).
struct WaysOn<'a> {
    /// Where runs start ([`role_entries`]).
    starts: &'a [i64],
    /// The placements each one's ways out lead to, by placement id.
    next: BTreeMap<i64, Vec<i64>>,
}

impl<'a> WaysOn<'a> {
    /// Along the edges that go on to another placement, and, from a way out that hands on the task taken,
    /// on to where each role starts ([`goes_by_role`]). A way out with no line leads nowhere.
    fn of(pic: &Picture, starts: &'a [i64], defs: &Defs) -> WaysOn<'a> {
        let mut next = BTreeMap::new();
        for (&id, def) in defs {
            let mut tos = Vec::new();
            for exit in def.action_exits() {
                if goes_by_role(starts, id, def, exit.id) {
                    tos.extend_from_slice(starts);
                } else {
                    tos.extend(pic.edge_for_exit(id, exit.id).and_then(|e| e.to_id));
                }
            }
            next.insert(id, tos);
        }
        WaysOn { starts, next }
    }
}

#[cfg(test)]
thread_local! {
    /// **How many times [`reachable_without`] walked a picture on this thread** — what a test counts the
    /// walks one check takes by.
    static PICTURE_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The placements a run could actually reach, walked from where runs start — where each role starts
/// ([`role_entries`]), a run starting where its seat's role does ([`start_of`]) — along [`WaysOn`]. A
/// placement nothing reaches is not checked: it cannot stop a run, and refusing to launch over one would
/// make an automation undeletable-in-practice while its author was still drawing it.
fn reachable(ways: &WaysOn<'_>) -> BTreeSet<i64> {
    reachable_without(ways, None)
}

/// [`reachable`], walked without passing through `avoiding` — **what a run can reach before it first
/// comes to that placement**. The placement itself is not among them.
fn reachable_without(ways: &WaysOn<'_>, avoiding: Option<i64>) -> BTreeSet<i64> {
    #[cfg(test)]
    PICTURE_WALKS.with(|n| n.set(n.get() + 1));
    let mut seen = BTreeSet::new();
    let mut todo = ways.starts.to_vec();
    while let Some(id) = todo.pop() {
        if Some(id) == avoiding {
            continue;
        }
        // A line can lead to a placement that is not on the picture, which no run reaches.
        let Some(next) = ways.next.get(&id) else { continue };
        if seen.insert(id) {
            todo.extend_from_slice(next);
        }
    }
    seen
}

/// **The placements the automation's roles start their rounds at** (`AutomationRole::entry_placement_id`),
/// in the order the roles are defined in, each once — the ones on the picture. Empty where it defines no
/// role, or none of them names where its round starts: such a picture is walked as it is drawn.
///
/// Where there are any, **a way out that hands on the task taken goes on to the one its task's role
/// starts at** ([`by_role`]), so every one of them is where such a way out leads.
fn role_entries(pic: &Picture, by_id: &BTreeMap<i64, &AutomationPlacement>) -> Vec<i64> {
    let mut entries = Vec::new();
    for id in pic.roles().iter().filter_map(|r| r.entry_placement_id) {
        if by_id.contains_key(&id) && !entries.contains(&id) {
            entries.push(id);
        }
    }
    entries
}

/// Whether this way out of a placed action hands on the task a run works — the way out that takes one.
fn hands_on_taken(def: &ActionDef, exit_id: i64) -> bool {
    def.outs_of(exit_id).iter().any(|p| p.kind == AutomationPortKind::TaskTake)
}

/// **Whether this way out goes where the task's role starts** rather than along a line, where the
/// automation's roles say where that is (`routed`, [`role_entries`]; [`by_role`]): the way out of the
/// built-in that takes a task which hands it on. A task the run files itself and takes walks the line
/// drawn, even one a trigger files under a role. So does the built-in placed where a role starts: the
/// round it takes a task for already stands where that task's role starts.
fn goes_by_role(routed: &[i64], placement_id: i64, def: &ActionDef, exit_id: i64) -> bool {
    !routed.is_empty()
        && !routed.contains(&placement_id)
        && def.steps.iter().any(|s| s.builtin.as_deref() == Some(TAKE_TASK.key))
        && hands_on_taken(def, exit_id)
}

/// Whether a way out has something set to happen after it. An edge that goes on to a placement of some
/// other automation — or to none — decides nothing, so it counts as undecided rather than as an edge.
fn decided(pic: &Picture, placement_id: i64, exit_id: i64, by_id: &BTreeMap<i64, &AutomationPlacement>) -> bool {
    let Some(edge) = pic.edge_for_exit(placement_id, exit_id) else {
        return false;
    };
    match edge.to_id {
        Some(to) => by_id.contains_key(&to),
        None => true,
    }
}

/// Whether the action on a placement declares a `task_take` output on any of the ways out it can leave by
/// there: a run coming to it takes a task, and one it already holds would be left open
/// ([`leaves_task_open`]).
fn takes_a_task(
    conn: &Connection,
    pic: &Picture,
    placement: &AutomationPlacement,
    def: &ActionDef,
) -> Result<bool> {
    let never = never_taken(conn, pic, placement, def)?;
    for exit in def.action_exits() {
        if Some(exit.name.as_str()) == never {
            continue;
        }
        if hands_on_taken(def, exit.id) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// **The built-ins a role started by a trigger reaches before its round takes a task** — each one that
/// works on the run's task ([`crate::ops::automation_builtin::needs_task`], [`Unmet::NeedsTaskNotTaken`]),
/// as it is set where it is placed (`AMB-D-1127`).
///
/// The round is walked from where the role starts, along the lines drawn, and stops where it takes a task:
/// a way out that hands on a task taken is not followed, nor is one the built-in is set never to leave by.
/// Nor does it go into another role's round, which [`round_of`] stops at as well. A placement reached
/// twice is asked once, and one that is refused is not walked past: what comes after it is not reached
/// either.
fn needs_a_task_untaken(
    conn: &Connection,
    pic: &Picture,
    role: &AutomationRole,
    starts: &[i64],
    by_id: &BTreeMap<i64, &AutomationPlacement>,
    defs: &Defs,
) -> Result<Vec<Unmet>> {
    let Some(entry) = role.entry_placement_id.filter(|id| by_id.contains_key(id)) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let mut todo = vec![entry];
    while let Some(id) = todo.pop() {
        if (id != entry && starts.contains(&id)) || !seen.insert(id) {
            continue;
        }
        let Some(placement) = by_id.get(&id).copied() else { continue };
        let def = &defs[&id];
        if let Some(key) = action_builtin(conn, placement.action_id)? {
            let settings = answers(pic, placement, def);
            let answer = |name: &str| settings.iter().find(|c| c.name == name).and_then(|c| c.value.as_deref());
            if crate::ops::automation_builtin::needs_task(&key, answer) {
                found.push(Unmet::NeedsTaskNotTaken {
                    role: role.name.clone(),
                    step: action_name(conn, placement.action_id)?,
                    builtin: Some(key),
                    placement: id,
                });
                continue;
            }
        }
        let never = never_taken(conn, pic, placement, def)?;
        for exit in def.action_exits() {
            if Some(exit.name.as_str()) == never || hands_on_taken(def, exit.id) {
                continue;
            }
            if let Some(next) = pic.edge_for_exit(id, exit.id).and_then(|e| e.to_id) {
                todo.push(next);
            }
        }
    }
    Ok(found)
}

/// **Whether a round started at `placement` takes a task before anything else** — the action standing
/// there is the built-in that takes one, which is what every round of a role started by a task starts at
/// (`AMB-D-1123`), and what stands nowhere else (`AMB-D-1132`).
fn takes_a_task_first(conn: &Connection, placement: &AutomationPlacement) -> Result<bool> {
    Ok(action_builtin(conn, placement.action_id)?.as_deref() == Some(TAKE_TASK.key))
}

/// **Whether `placement` is the built-in that takes a task, standing where no role starts** — in an
/// automation whose roles say where they start (`routed`, [`role_entries`]). [`Unmet::TakeTaskOffStart`].
/// Which built-in that is, the definition says ([`crate::ops::automation_builtin::Builtin::starts_a_role_only`]),
/// the same mark a library reads to offer it nowhere.
fn takes_a_task_off_start(conn: &Connection, routed: &[i64], placement: &AutomationPlacement) -> Result<bool> {
    if routed.is_empty() || routed.contains(&placement.id) {
        return Ok(false);
    }
    let builtin = action_builtin(conn, placement.action_id)?;
    Ok(builtin.as_deref().and_then(crate::ops::automation_builtin::find).is_some_and(|b| b.starts_a_role_only()))
}

/// Whether anything actually reaches one input — the action's input port `port_id`, on this placement.
/// A wire counts only where **both** halves hold: its far end is declared — that placement's way out
/// really hands on the port it keys — and that placement is reachable from where runs start (`live`,
/// [`reachable`]) **without passing through this one**. A wire from a placement no run reaches would
/// never carry anything, and one from this placement's own way out, or from a placement only reached
/// after it, carries nothing the first time a run arrives — either way it feeds no input.
///
/// Nothing feeds where a run starts: what a launch is handed is filed as a task before the run starts
/// ([`HandedAtLaunch`]), so a placement standing there has nothing reaching its inputs the first time.
///
/// `before` is what a run reaches before this placement ([`reachable_without`]), walked by the first of
/// its inputs that needs it and read by the rest. It is this placement's alone.
fn fed(
    pic: &Picture,
    placement: &AutomationPlacement,
    port_id: i64,
    live: &BTreeSet<i64>,
    ways: &WaysOn<'_>,
    defs: &Defs,
    before: &mut Option<BTreeSet<i64>>,
) -> bool {
    for wire in pic.wires_to_port(placement.id, port_id) {
        if !live.contains(&wire.from_id) {
            continue;
        }
        // Only a placement a run can come to before this one hands anything on to its first visit
        // (`AMB-T-5641`): the placement's own way out, or one of a placement only reached through it,
        // leaves the input empty the first time the run arrives, and the run fails there on no_input.
        if !before.get_or_insert_with(|| reachable_without(ways, Some(placement.id))).contains(&wire.from_id) {
            continue;
        }
        let Some(far) = defs.get(&wire.from_id) else { continue };
        let Some(exit) = declared_exit(far, wire.from_exit_id, AutomationOwner::Action, far.action_id) else {
            continue;
        };
        if far.outs_of(exit.id).iter().any(|p| p.id == wire.from_port_id) {
            return true;
        }
    }
    false
}

/// **The way out a placement never leaves by**, as it is set there
/// ([`crate::ops::automation_builtin::never_leaves_by`]) — `None` for an action somebody wrote.
fn never_taken(
    conn: &Connection,
    pic: &Picture,
    placement: &AutomationPlacement,
    def: &ActionDef,
) -> Result<Option<&'static str>> {
    let Some(key) = action_builtin(conn, placement.action_id)? else {
        return Ok(None);
    };
    let settings = answers(pic, placement, def);
    Ok(crate::ops::automation_builtin::never_leaves_by(&key, |setting| {
        settings.iter().find(|cfg| cfg.name == setting).and_then(|cfg| cfg.value.as_deref())
    }))
}

/// One placement's settings, **declaration and answer together**, with the action the placement stands
/// on already read. The action declares and carries no answer; the placement answers on a row of its own
/// under the same name ([`crate::ops::automation::cfg_set`]), so the two have to be put back together
/// here. What is declared is read off the version the placement stands on ([`ActionDef::placed`]).
pub(crate) fn answered(
    conn: &Connection,
    placement: &AutomationPlacement,
    def: &ActionDef,
) -> Result<Vec<AutomationCfg>> {
    let mut out = Vec::with_capacity(def.cfgs.len());
    for mut cfg in def.cfgs.iter().cloned() {
        cfg.value = read::automation_cfg_by_name(
            conn,
            AutomationCfgOwner::Placement,
            placement.id,
            &cfg.name,
        )?
        .and_then(|answer| answer.value);
        out.push(cfg);
    }
    Ok(out)
}

/// One setting as a run reads it.
fn run_def_cfg(c: AutomationCfg) -> RunDefCfg {
    RunDefCfg { name: c.name, kind: c.kind, required: c.required, options: c.options, value: c.value }
}

/// [`answered`], with the answers read off `pic` — the draft or a saved version — rather than the store.
fn answers(pic: &Picture, placement: &AutomationPlacement, def: &ActionDef) -> Vec<AutomationCfg> {
    def.cfgs
        .iter()
        .cloned()
        .map(|mut cfg| {
            cfg.value = pic.answer(placement.id, &cfg.name);
            cfg
        })
        .collect()
}

/// **Launch an automation**: check it, point a run at its newest saved version, and start it.
///
/// Six things refuse, in this order.
///
/// - **Archived.** Archiving is what keeps an automation nobody launches any more out of the lists, and
///   launching one straight past that would make the word mean nothing.
/// - **Stopped.** A person stopped it so that it starts no new round ([`Automation::stopped`]); a launch
///   is one.
/// - **Never saved.** A run stands on a saved version, and an automation nobody has saved has none; its
///   draft is not launched ([`definition`]). One kept only to be written out is refused before this, as
///   the check refuses it ([`Unmet::ExportOnly`]): it cannot be saved.
/// - **The check** ([`check`]), as one `not_ready` refusal carrying a part per reason.
/// - **The workspace being closed**, last on purpose. What the check found is wrong with the automation
///   and stays wrong after a window is opened, so saying "open a window" first would send somebody to do
///   that and then tell them the automation was never going to run.
/// - **No free seat.** A launch is refused once every role of the picture launched has as many of its
///   runs `running` or `paused` as its headcount ([`seats`]) — one set of seats as many as its
///   roles' headcount added up, where no role names where its round starts. A paused one can be picked
///   up again, so it holds its seat as much as a running one. They are counted in the same transaction
///   the run is written in. Last, since it is the only one that goes away by waiting.
///
/// The run is born `running`, so a launch never waits (`AMB-D-947`): it is either refused or under
/// way. `started_at` is the moment of the launch itself.
///
/// It reads the newest saved version, and the run points at it ([`AutomationRun::automation_version`]).
/// It makes the run even where its round would start by waiting for a task, and the run then ends where
/// its round starts ([`end_with_no_task`]); a person's start asks that first and makes no run ([`start`]).
pub fn launch(tx: &WriteTx<'_>, automation_id: i64, by: &Launcher<'_>) -> Result<AutomationRun> {
    launch_handing(tx, automation_id, by, &HandedAtLaunch::default())
}

/// **What a start of an automation came to** ([`start`]).
#[derive(Clone, Debug)]
pub enum Started {
    /// A run was launched.
    Run(Box<AutomationRun>),
    /// **Every role with a seat open would start its round waiting for a task with none to take**, so
    /// no run was made (`AMB-D-1126`). The launch stands open, and a run is started into it once a task
    /// of a role with a free seat turns up ([`top_up`]). Nothing is marked on the automation. So too
    /// where every role is started by a trigger: a run of it starts once a trigger aimed at one writes a
    /// pending start ([`fire`], [`top_up`]).
    Waits(Box<Automation>),
}

impl Started {
    /// The run, for a launch that was never let wait.
    fn run(self) -> Result<AutomationRun> {
        match self {
            Started::Run(run) => Ok(*run),
            Started::Waits(automation) => Err(Error::invalid(format!(
                "automation '{}' was launched with no task to take, and only a start makes no run then",
                automation.name
            ))),
        }
    }
}

/// **Start an automation as a person does** — [`launch`] of the newest saved version, refused over
/// everything a launch is refused over, and in that order. It only opens the run, and hands it nothing:
/// work reaches the automation as a task filed with one of its roles (`AMB-D-1123`), which the run's
/// seat takes.
///
/// **Where every role with a seat open would start its round waiting for a task, and none can be taken
/// now, no run is made** ([`Started::Waits`]): the launch is opened and stands with no run, and the
/// app's look starts one in it once a task turns up for a role with a free seat ([`top_up`],
/// `AMB-D-1126`). A run made then would only stand where its round starts, counted among the runs under
/// way and doing nothing.
///
/// **A role started by a trigger is not one a person's start sits a run in** (`AMB-D-1127`): its runs
/// start for the pending starts a trigger aimed at it writes ([`fire`], [`top_up`]). An automation whose
/// every role is started by a trigger opens its launch and makes no run ([`Started::Waits`]).
pub fn start(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
) -> Result<Started> {
    launch_asking(tx, automation_id, by, &HandedAtLaunch::default(), Sit::Free, true, |_| true)
}

/// **Which definition of an automation is read** — by the check and by what a build screen draws of who
/// carries each step out and where each round goes. A launch always reads the newest saved version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadsFrom {
    /// Its newest saved version, so what is being written on the automation is not what runs. An
    /// automation nobody has saved has none, and is refused ([`definition`]).
    Saved,
    /// The draft — its picture as it is written now, saved or not.
    Draft,
}

/// **How many runs of a picture its roles hold between them** — its roles' headcount added up, each at
/// the headcount the launch standing holds for it (`counts`, [`in_launch`]), or one where it has none.
/// The seats of an automation none of whose roles names where its round starts ([`seats`]).
fn headcount_of(pic: &Picture, counts: &BTreeMap<i64, AutomationLaunchRole>) -> u32 {
    match pic.roles() {
        [] => 1,
        roles => roles.iter().map(|r| counted(r, counts)).sum(),
    }
}

/// **How many are in one role now** — the launch standing's headcount for it where it holds one
/// ([`in_launch`]), the role's own (its definition's) where it does not.
fn counted(role: &AutomationRole, counts: &BTreeMap<i64, AutomationLaunchRole>) -> u32 {
    counts.get(&role.id).map_or(role.headcount, |r| r.headcount)
}

/// **Whether one role is stopped taking tasks for the launch standing**
/// ([`crate::model::AutomationLaunchRole::held`]). A role the launch holds no row for is not.
fn role_held_in(role_id: i64, counts: &BTreeMap<i64, AutomationLaunchRole>) -> bool {
    counts.get(&role_id).is_some_and(|r| r.held)
}

/// **Each role as the launch of this automation standing holds it** — by role, its headcount as the
/// launch copied it when it opened and as it has been changed on it since, and whether it is stopped
/// taking tasks ([`crate::model::AutomationLaunchRole`]). Empty where no launch is standing: the
/// definition's headcount is what a launch opened now would copy, and nothing is stopped.
fn in_launch(conn: &Connection, automation_id: i64) -> Result<BTreeMap<i64, AutomationLaunchRole>> {
    let Some(launch) = read::automation_launch_standing(conn, automation_id)? else { return Ok(BTreeMap::new()) };
    launch_roles(conn, launch.id)
}

/// The rows one launch holds, by role ([`crate::model::AutomationLaunchRole`]).
fn launch_roles(conn: &Connection, launch_id: i64) -> Result<BTreeMap<i64, AutomationLaunchRole>> {
    Ok(read::automation_launch_roles(conn, launch_id)?.into_iter().map(|r| (r.role_id, r)).collect())
}

/// **The seats of one role of an automation** — as many as its headcount, each held by a run of it under
/// way (`AMB-D-1123`). How many tasks are under way at once is decided role by role; the most runs that
/// go at once in the whole automation only lies over the seats, and frees none ([`RunTotal`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seats {
    /// The role ([`AutomationRun::role_id`]). `None` for an automation none of whose roles names where
    /// its round starts: its runs walk the picture as it is drawn, and sit in one set of seats as many as
    /// its roles' headcount added up.
    pub role_id: Option<i64>,
    /// How many seats it has — the role's headcount for the launch standing ([`in_launch`]), its
    /// definition's where no launch holds one for it.
    pub headcount: u32,
    /// The runs `running` or `paused` sitting in them, a paused one holding its seat as much as a running
    /// one (`AMB-D-961`). A run bound to no role sits in no role's seat.
    pub under_way: Vec<i64>,
    /// **The role is stopped taking tasks for the launch standing**
    /// ([`crate::model::AutomationLaunchRole::held`]): no seat of it is free, and each run in it ends as
    /// it comes to take its next task ([`role_held`]). The headcount stays as it was.
    pub held: bool,
}

impl Seats {
    /// Whether a seat is free: the role is not stopped, and fewer runs are under way than the headcount.
    pub fn free(&self) -> bool {
        !self.held && self.under_way.len() < self.headcount as usize
    }

    /// **How many seats are still to go** — the runs under way past the headcount, after it was lowered
    /// on the launch. Each goes as its run comes to take its next task ([`over_headcount`]); none is
    /// recorded, so raising the headcount again calls the rest off.
    pub fn to_let_go(&self) -> u32 {
        u32::try_from(self.under_way.len()).unwrap_or(u32::MAX).saturating_sub(self.headcount)
    }

    /// The roles a run in these seats takes tasks of, as the waiting built-ins read them — none for the
    /// seats of an automation with no role naming where its round starts.
    fn roles(&self) -> Vec<i64> {
        self.role_id.into_iter().collect()
    }
}

/// **The seats of each role of an automation** ([`Seats`]), in the order its roles are defined in — of
/// the roles its newest saved version names where their round starts, each as many as the launch
/// standing holds for it ([`in_launch`]). A headcount saved while a launch runs takes hold from the next
/// launch. One set, as many as its roles' headcount added up, where none names one. A role stopped
/// taking tasks for the launch has no free seat ([`Seats::held`]).
pub fn seats(conn: &Connection, automation: &Automation) -> Result<Vec<Seats>> {
    let (pic, _) = definition(conn, automation, ReadsFrom::Saved)?;
    seats_of(conn, automation.id, &pic)
}

/// [`seats`] of a picture already read.
fn seats_of(conn: &Connection, automation_id: i64, pic: &Picture) -> Result<Vec<Seats>> {
    let on = roles_on(pic);
    let counts = in_launch(conn, automation_id)?;
    if on.is_empty() {
        // Read as the first role's, as `launch_headcounts` reads it: every automation has one.
        return Ok(vec![Seats {
            role_id: None,
            headcount: headcount_of(pic, &counts),
            under_way: read::automation_run_ids_under_way(conn, automation_id)?,
            held: pic.roles().first().is_some_and(|r| role_held_in(r.id, &counts)),
        }]);
    }
    let mut under_way = read::automation_run_ids_under_way_by_role(conn, automation_id)?;
    let mut seats = Vec::with_capacity(on.len());
    for role in pic.roles().iter().filter(|r| on.contains(&r.id)) {
        seats.push(Seats {
            role_id: Some(role.id),
            headcount: counted(role, &counts),
            under_way: under_way.remove(&role.id).unwrap_or_default(),
            held: role_held_in(role.id, &counts),
        });
    }
    Ok(seats)
}

/// **The runs of an automation under way, all its roles together, beside the most that go at once**
/// (`AMB-D-1145`, [`run_total`]). It lies over the seats of each role (`AMB-D-1123`): a free seat starts
/// no run while the automation is at its limit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RunTotal {
    /// The runs `running` or `paused`, in any role or in none, oldest first — counted as a role's seats
    /// count them. A test run is never kept, so it is never among them.
    under_way: Vec<i64>,
    /// The most that go at once. `None` is no limit: as many go as the headcounts come to.
    limit: Option<u32>,
}

impl RunTotal {
    /// **The limit, where no run more may start** — as many are under way as it, or more. `None` where
    /// there is room, or no limit.
    fn at_limit(&self) -> Option<u32> {
        self.limit.filter(|&limit| self.under_way.len() >= limit as usize)
    }

    /// **How many runs are under way past the limit**, after it was lowered on the launch. Each goes as
    /// its run comes to take its next task ([`over_run_limit`]); none is recorded, so raising the limit
    /// again calls the rest off.
    fn to_let_go(&self) -> usize {
        self.limit.map_or(0, |limit| self.under_way.len().saturating_sub(limit as usize))
    }
}

/// **The runs of an automation under way, beside the most that go at once** ([`RunTotal`]) — the limit
/// the launch standing holds, changed on it alone ([`launch_limit_set`]), or, where none stands, the one
/// `pic`, its newest saved version, gives: what a launch opened now would copy ([`join_launch`]).
fn run_total(conn: &Connection, automation_id: i64, pic: &Picture) -> Result<RunTotal> {
    let limit = match read::automation_launch_standing(conn, automation_id)? {
        Some(launch) => launch.run_limit,
        None => pic.run_limit(),
    };
    Ok(RunTotal { under_way: read::automation_run_ids_under_way(conn, automation_id)?, limit })
}

/// **The seat `run` sits in now**, counted from 1 — its place among the runs of its role under way,
/// oldest first, which is how a launch's pane numbers the seats it draws ([`Seats::under_way`]). Asked
/// as a round fails, while the run is still in its seat ([`crate::ops::automation_stop::ended`]), and
/// written on the round: once the run is over, the order it and the runs beside it left in is not
/// kept to better than the second. `None` for a run started in no launch, which sits in no seat, and
/// for one no longer under way.
pub fn seat_of(conn: &Connection, run: &AutomationRun) -> Result<Option<u32>> {
    if run.launch_id.is_none() {
        return Ok(None);
    }
    let seated = match run.role_id {
        Some(role_id) => read::automation_run_ids_under_way_as(conn, run.automation_id, role_id)?,
        None => read::automation_run_ids_under_way(conn, run.automation_id)?,
    };
    let at = seated.iter().position(|id| *id == run.id);
    Ok(at.map(|at| u32::try_from(at).unwrap_or(u32::MAX).saturating_add(1)))
}

/// **Whether a run in these seats stands about to take what its role waits for** — running, its next
/// step where its round starts ([`round_starts_at`]). That run would take what was found waiting for the
/// role ([`RoleWaits`]), so no run is started for it.
fn about_to_take(conn: &Connection, seats: &Seats) -> Result<bool> {
    for &run_id in &seats.under_way {
        let Some(run) = read::automation_run(conn, run_id)? else { continue };
        if run.status != AutomationRunStatus::Running {
            continue;
        }
        let Waiting::Step(def) = next_def(conn, run_id)? else { continue };
        if round_starts_at(conn, run_id, &def)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// **Of these seats, the one whose work goes next** — of the sets with work of their role waiting where
/// their round starts on `pic` ([`RoleWaits`]), a task to take or a pending start, and no run of them
/// standing about to take it ([`about_to_take`]), the one highest in `ranked` ([`ranked`], `AMB-D-1267`),
/// or, where the roles are not ranked, the one whose work has waited since the earliest
/// ([`RoleWaits::since`], `AMB-D-1145`) — answered with the time its work has waited since either way.
/// Weighed by the time rather than by the order the roles are defined in, so a role late in a line of
/// work is not left behind the ones before it. Either way a role started by a task and one started by a
/// trigger are weighed alike (`AMB-D-1260`). The seats of no role come below every ranked role. Seats
/// weighed the same, by their place and by the time their work came to wait, go in the order given.
/// `None` where none has work waiting, or where none of them waits for any.
fn with_a_task<'s>(
    conn: &Connection,
    project_id: i64,
    pic: &Picture,
    ranked: Option<&[i64]>,
    seats: &[&'s Seats],
) -> Result<Option<(&'s Seats, Timestamp)>> {
    let place = |s: &Seats| match ranked {
        Some(order) => s.role_id.and_then(|id| order.iter().position(|&r| r == id)).unwrap_or(usize::MAX),
        None => 0,
    };
    let roles: Vec<Option<i64>> = seats.iter().map(|s| s.role_id).collect();
    let (waiting, waits): (Vec<&'s Seats>, Vec<RoleWaits>) = seats
        .iter()
        .zip(RoleWaits::at(conn, pic, &roles)?)
        .filter_map(|(&s, waits)| Some((s, waits?)))
        .unzip();
    let found = RoleWaits::since(conn, project_id, &waits)?;
    let mut next: Option<(&'s Seats, Timestamp)> = None;
    for (s, since) in waiting.into_iter().zip(found) {
        let Some(since) = since else { continue };
        if next.is_some_and(|(best, at)| (place(best), at) <= (place(s), since)) || about_to_take(conn, s)? {
            continue;
        }
        next = Some((s, since));
    }
    Ok(next)
}

/// **The order the roles of an automation take free seats in, where it is ranked** (`AMB-D-1267`) — the
/// order of the launch standing ([`ranking_of`]), its roles' own numbers rather than the definition's,
/// top first: where the launch ranks its roles and holds a run limit. `None` otherwise, where the work
/// that has waited longest goes first (`AMB-D-1145`): with no launch standing, with its roles not ranked,
/// or with no limit, where no role waits for another's seat.
fn ranked(conn: &Connection, automation_id: i64, pic: &Picture) -> Result<Option<Vec<i64>>> {
    let Some(launch) = read::automation_launch_standing(conn, automation_id)? else { return Ok(None) };
    if !launch.prioritized || launch.run_limit.is_none() {
        return Ok(None);
    }
    Ok(Some(ranking_of(conn, &launch, pic)?.launch.order))
}

/// **What the seats of one role wait for where its round starts** — the one place a role's waiting is
/// read: since when it has waited, by [`with_a_task`] and through it [`seat`], [`tops_up`] and
/// [`yields_at_run_limit`], and what is waiting, by [`launch_state`]. The tasks of a role whose round
/// starts at the built-in that takes one, and the pending starts of a role started by a trigger.
///
/// Roles are read together: those that look for tasks alike in one search, and the pending starts of them
/// all at once, so a launch of many roles costs about the reads one of a single role does (`AMB-D-1282`).
enum RoleWaits {
    /// **Its tasks to take** — its round starts at the built-in that takes a task, answered `cfg` there
    /// ([`takes_at`]), for a seat of this role, or of no role in particular ([`Seats::role_id`]).
    Tasks { role_id: Option<i64>, cfg: Vec<RunDefCfg> },
    /// **Its pending starts** — a role started by a trigger (`AMB-D-1259`), whose round starts by taking
    /// the one that has waited longest ([`takeable_starts`]).
    Starts { role_id: i64 },
}

/// **What is waiting for one role**, as a launch's pane draws it ([`LaunchRoleState`]).
#[derive(Default)]
struct RoleWaiting {
    /// [`LaunchRoleState::waiting`].
    waiting: usize,
    /// [`LaunchRoleState::first_waiting`].
    first_waiting: Vec<WaitingWork>,
    /// [`LaunchRoleState::held_back`].
    held_back: Option<crate::ops::automation_builtin::HeldBack>,
    /// [`LaunchRoleState::awaits_person`].
    awaits_person: Option<AwaitsPerson>,
}

/// One of the [`RoleWaits`] read together that looks for tasks: its place among them, the role of the seat
/// and the answers it searches with.
type LooksForTasks<'w> = (usize, Option<i64>, &'w [RunDefCfg]);

impl RoleWaits {
    /// **What the seats of each of `roles` wait for** where their round starts on `pic`, in the order
    /// given — its pending starts where a role is started by a trigger, its tasks where its round starts
    /// at the built-in that takes one, and `None` where it starts nowhere on `pic`, or at anything else.
    /// The seats of no role (`None`) take tasks of no role in particular.
    fn at(conn: &Connection, pic: &Picture, roles: &[Option<i64>]) -> Result<Vec<Option<Self>>> {
        let takes = takes_at(conn, pic, roles)?;
        Ok(roles
            .iter()
            .zip(takes)
            .map(|(&role_id, cfg)| match role_id.filter(|&role| started_by_trigger(pic, Some(role))) {
                Some(role_id) => start_of(pic, Some(role_id)).map(|_| Self::Starts { role_id }),
                None => cfg.map(|cfg| Self::Tasks { role_id, cfg }),
            })
            .collect())
    }

    /// Those of `waits` that look for tasks.
    fn tasks<'w>(waits: impl IntoIterator<Item = &'w Self>) -> Vec<LooksForTasks<'w>> {
        waits
            .into_iter()
            .enumerate()
            .filter_map(|(i, waits)| match waits {
                Self::Tasks { role_id, cfg } => Some((i, *role_id, cfg.as_slice())),
                Self::Starts { .. } => None,
            })
            .collect()
    }

    /// The pending starts a round may take now, of those of `waits` that wait for them, by role
    /// ([`takeable_starts_of`]).
    fn starts<'w>(
        conn: &Connection,
        waits: impl IntoIterator<Item = &'w Self>,
    ) -> Result<BTreeMap<i64, Vec<AutomationPendingStart>>> {
        let roles: Vec<i64> = waits
            .into_iter()
            .filter_map(|waits| match waits {
                Self::Starts { role_id } => Some(*role_id),
                Self::Tasks { .. } => None,
            })
            .collect();
        takeable_starts_of(conn, &roles)
    }

    /// **Since when something has waited** in `project_id` for each of `waits` (`AMB-D-1145`), in the
    /// order given — for tasks, the earliest any of them came to be takeable
    /// ([`crate::ops::automation_builtin::takeable_since`]); for pending starts, when the oldest a round
    /// may take was written (`AMB-D-1260`). `None` for a seat with nothing waiting now. The seats that look
    /// for tasks with the same filter are read in one search, so a launch of many roles reads its tasks
    /// once rather than once a role.
    fn since(conn: &Connection, project_id: i64, waits: &[Self]) -> Result<Vec<Option<Timestamp>>> {
        let starts = Self::starts(conn, waits)?;
        let mut since: Vec<Option<Timestamp>> = waits
            .iter()
            .map(|waits| match waits {
                Self::Starts { role_id } => starts.get(role_id)?.first().map(|pending| pending.created_at),
                Self::Tasks { .. } => None,
            })
            .collect();
        let tasks = Self::tasks(waits);
        let looks: Vec<Option<String>> = tasks.iter().map(|(_, _, cfg)| looks_for_tasks(cfg)).collect();
        for alike in alike_in(&looks) {
            let seats: Vec<Option<i64>> = alike.iter().map(|&n| tasks[n].1).collect();
            let found = crate::ops::automation_builtin::takeable_since(
                conn,
                project_id,
                &seats,
                Some(TAKE_TASK.key),
                tasks[alike[0]].2,
            )?;
            for (n, at) in alike.into_iter().zip(found) {
                since[tasks[n].0] = at;
            }
        }
        Ok(since)
    }

    /// **What is waiting** in `project_id` for each of `roles`, as a launch's pane draws it
    /// ([`RoleWaiting`]), by the role drawn: the role, what it waits for, and the order it takes its tasks
    /// in. How many there are, the first `first` of them in the order the role takes them in (the one
    /// waiting longest first for pending starts), and, for tasks, what keeps the rest from being taken.
    ///
    /// The tasks to take are read once for the roles alike in both their filter and their order, and the
    /// tasks held back once for those alike in their filter.
    fn waiting(
        conn: &Connection,
        project_id: i64,
        roles: &[(i64, Self, Option<TakeOrder>)],
        first: usize,
    ) -> Result<BTreeMap<i64, RoleWaiting>> {
        let mut found: Vec<RoleWaiting> = roles.iter().map(|_| RoleWaiting::default()).collect();
        let starts = Self::starts(conn, roles.iter().map(|(_, waits, _)| waits))?;
        for ((_, waits, _), found) in roles.iter().zip(&mut found) {
            let Self::Starts { role_id } = waits else { continue };
            let Some(takeable) = starts.get(role_id) else { continue };
            found.waiting = takeable.len();
            found.first_waiting = takeable
                .iter()
                .take(first)
                .map(|pending| WaitingWork::PendingStart {
                    pending_start_id: pending.id,
                    trigger_name: pending.trigger_name.clone(),
                    title: pending.title.clone(),
                })
                .collect();
        }

        let tasks = Self::tasks(roles.iter().map(|(_, waits, _)| waits));
        let looks: Vec<Option<String>> = tasks.iter().map(|(_, _, cfg)| looks_for_tasks(cfg)).collect();
        let listed: Vec<(&Option<String>, Option<TakeOrder>)> =
            looks.iter().zip(&tasks).map(|(looks, (i, _, _))| (looks, roles[*i].2)).collect();
        // Each role's tasks to take, in the place of `tasks` it has.
        let mut to_take: Vec<read::RoleTasks> = vec![read::RoleTasks::default(); tasks.len()];
        for alike in alike_in(&listed) {
            let seats: Vec<Option<i64>> = alike.iter().map(|&n| tasks[n].1).collect();
            let of_each = crate::ops::automation_builtin_take::waiting_to_be_taken(
                conn,
                project_id,
                &seats,
                tasks[alike[0]].2,
                listed[alike[0]].1,
                first,
            )?;
            for (n, of_one) in alike.into_iter().zip(of_each) {
                to_take[n] = of_one;
            }
        }
        let named: Vec<i64> = to_take.iter().flat_map(|tasks| tasks.first.iter().map(|(id, _)| *id)).collect();
        let passed_from = read::automation_run_passed_from(conn, &named)?;
        for ((i, _, _), to_take) in tasks.iter().zip(to_take) {
            let role_id = roles[*i].0;
            found[*i].waiting = to_take.total;
            found[*i].first_waiting = to_take
                .first
                .into_iter()
                .map(|(task_id, title)| WaitingWork::Task {
                    from_role_id: passed_from.get(&(task_id, role_id)).copied().flatten(),
                    task_id,
                    title,
                })
                .collect();
        }

        // Read whether or not a task is there to take: a task waiting for a person's hand is that
        // person's to see, however busy the role is (`AMB-D-1144`). What keeps the rest from being taken
        // is named only where nothing is there to take — a role with a task to take is not kept waiting.
        for alike in alike_in(&looks) {
            let seats: Vec<&[i64]> = alike.iter().map(|&n| tasks[n].1.as_slice()).collect();
            let held = crate::ops::automation_builtin_take::held_back(conn, project_id, &seats, tasks[alike[0]].2)?;
            for (n, held) in alike.into_iter().zip(held) {
                let found = &mut found[tasks[n].0];
                found.awaits_person = AwaitsPerson::of(&held);
                found.held_back = Some(held).filter(|held| held.tasks > 0 && found.waiting == 0);
            }
        }
        Ok(roles.iter().map(|(role_id, _, _)| *role_id).zip(found).collect())
    }
}

/// What the built-in that takes a task, answered `cfg`, searches with
/// ([`crate::ops::automation_builtin::looks_for`]): two alike in it find the same tasks.
fn looks_for_tasks(cfg: &[RunDefCfg]) -> Option<String> {
    crate::ops::automation_builtin::looks_for(Some(TAKE_TASK.key), cfg)
}

/// The places of `keys`, those of equal keys together, in the order each key is first met. No set is empty.
fn alike_in<K: PartialEq>(keys: &[K]) -> Vec<Vec<usize>> {
    let mut sets: Vec<Vec<usize>> = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        match sets.iter_mut().find(|set| keys[set[0]] == *key) {
            Some(set) => set.push(i),
            None => sets.push(vec![i]),
        }
    }
    sets
}

/// **The pending starts of a role a round may take now** (`AMB-D-1259`), the one waiting longest first —
/// taken by no round, and not waiting for the task a failed round that held it was filed as until that
/// task is closed (`AMB-D-1263`). What a run in a seat of the role takes where its round starts
/// ([`take_start`]).
pub(crate) fn takeable_starts(conn: &Connection, role_id: i64) -> Result<Vec<AutomationPendingStart>> {
    Ok(takeable_starts_of(conn, &[role_id])?.remove(&role_id).unwrap_or_default())
}

/// [`takeable_starts`] of every one of these roles, read at once. A role with none is not among them.
fn takeable_starts_of(conn: &Connection, roles: &[i64]) -> Result<BTreeMap<i64, Vec<AutomationPendingStart>>> {
    let mut pending = read::automation_pending_starts_of_roles(conn, roles)?;
    pending.retain(|pending| pending.run_id.is_none());
    let incidents: BTreeSet<i64> = pending.iter().filter_map(|pending| pending.incident_task_id).collect();
    let statuses = read::task_statuses(conn, incidents)?;
    let mut found: BTreeMap<i64, Vec<AutomationPendingStart>> = BTreeMap::new();
    for pending in pending {
        let incident = pending.incident_task_id.and_then(|task_id| statuses.get(&task_id));
        if incident.is_none_or(|status| status.is_closed()) {
            found.entry(pending.role_id).or_default().push(pending);
        }
    }
    Ok(found)
}

/// **The role started by a trigger a run sits in** (`AMB-D-1259`) — the role of its seat, as it stands
/// now, where it is started by a trigger; `None` for a run in the seat of a role started by a task, or of
/// no role. Its rounds start by taking a pending start of the role ([`take_start`]).
pub(crate) fn trigger_role_of(conn: &Connection, run: &AutomationRun) -> Result<Option<i64>> {
    let Some(role_id) = run.role_id else { return Ok(None) };
    let role = read::automation_role(conn, role_id)?;
    Ok(role.filter(|role| role.starts_by == RoleStart::Trigger).map(|role| role.id))
}

/// **Take the pending start a run's next round starts with** (`AMB-D-1264`) — `next`, found waiting
/// ([`takeable_starts`]). The one the round before held is let go with its files, that round being over
/// ([`let_go_of_starts`]), and `next` is held by the run from now on, waiting for no failure.
pub(crate) fn take_start(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    next: &AutomationPendingStart,
) -> Result<AutomationPendingStart> {
    let_go_of_starts(tx, run.id)?;
    crate::ops::automation::pending_start_hold(tx, next, Some(run.id), None)
}

/// **Let go of the pending starts a run's round holds**, with their files — the round over, gone on to
/// the next or ended without failing ([`crate::ops::automation_stop::ended`]). The blobs the files pointed
/// at go once the transaction commits.
pub(crate) fn let_go_of_starts(tx: &WriteTx<'_>, run_id: i64) -> Result<()> {
    let mut orphaned = Vec::new();
    for held in read::automation_pending_starts_taken_by(tx.conn(), run_id)? {
        orphaned.extend(crate::ops::automation::pending_start_delete(tx, held.id)?);
    }
    tx.let_blobs_go(orphaned);
    Ok(())
}

/// **The picture `reads` names, and the saved version it is** — `None` for the draft. An automation
/// nobody has saved has no version to read, and [`ReadsFrom::Saved`] is refused for it: it is not
/// launched from its draft.
fn definition(conn: &Connection, automation: &Automation, reads: ReadsFrom) -> Result<(Picture, Option<i64>)> {
    match reads {
        ReadsFrom::Saved => match newest_saved(conn, automation)? {
            Some((pic, version)) => Ok((pic, Some(version))),
            None => Err(never_saved(automation)),
        },
        ReadsFrom::Draft => Ok((Picture::read(conn, automation)?, None)),
    }
}

/// **The picture of an automation's newest saved version, and its number** — `None` where nobody has
/// saved it.
fn newest_saved(conn: &Connection, automation: &Automation) -> Result<Option<(Picture, i64)>> {
    let Some(saved) = read::automation_version_latest(conn, automation.id)? else { return Ok(None) };
    Ok(Some((Picture::saved(&saved)?, saved.version)))
}

/// The refusal of an automation nobody has saved, where its saved version is asked for ([`definition`]):
/// the launch's own, with that one reason, so a screen says it in its reader's language.
fn never_saved(automation: &Automation) -> Error {
    not_ready("launch", &automation.name, &[Unmet::NeverSaved])
}

/// [`launch`], with what was handed over along with it ([`HandedAtLaunch`]). What was handed is filed as
/// a task before the run is written ([`file_handed`]).
pub fn launch_handing(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
    handed: &HandedAtLaunch,
) -> Result<AutomationRun> {
    launch_asking(tx, automation_id, by, handed, Sit::Free, false, |_| true)?.run()
}

/// **The seats a test run sits in, one after another** ([`seat_roles`]) — the roles of `automation_id`
/// that name where their round starts on the definition `reads` names, in the order they are defined
/// in, or the seats of no role alone where none does. Each comes with whether its role is started by a
/// trigger ([`started_by_trigger`]), whose run takes no task.
pub(crate) fn rehearsal_seats(
    conn: &Connection,
    automation_id: i64,
    reads: ReadsFrom,
) -> Result<Vec<(Option<i64>, bool)>> {
    let automation = read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let (pic, _) = definition(conn, &automation, reads)?;
    Ok(seat_roles(&pic).into_iter().map(|role| (role, started_by_trigger(&pic, role))).collect())
}

/// [`launch_handing`], sitting in the seat of `role_id` ([`rehearsal_seats`]) and not refused where
/// that seat is taken. For a test run, whose run is thrown away with its transaction and so never
/// stands beside the others.
pub(crate) fn launch_in_seat_past_the_limit(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
    handed: &HandedAtLaunch,
    role_id: Option<i64>,
) -> Result<AutomationRun> {
    launch_asking(tx, automation_id, by, handed, Sit::Rehearsal(role_id), false, |_| true)?.run()
}

/// **What the triggers say on one look** ([`triggers_due`]): the triggers due now, the ones due but for
/// what their scripts say, and when the soonest of the rest is. Each is named by its own id — an
/// automation may have several, and each is asked and fired on its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TriggersDue {
    /// The triggers to [`fire`], oldest automation first and then in their order.
    pub due: Vec<i64>,
    /// The triggers due but for their scripts, in the same order, each with them: run them outside any
    /// write ([`ask_trigger`]), and [`fire`] the trigger only where they said to start, handing it what
    /// they said.
    pub ask: Vec<(i64, TriggerScripts)>,
    /// **The triggers that would be due but for the triggers held** (`AMB-D-1275`), in the same order,
    /// and not yet kept as met while the hold in force holds
    /// ([`crate::model::AutomationTrigger::met_while`]): keep them so ([`note_met_while_held`]), so what
    /// the triggers held let pass is counted ([`TriggerTally::met_while_held`]).
    pub met_while_held: Vec<i64>,
    /// When the next trigger not yet due is, or a hold of the triggers runs out, whichever comes first —
    /// `None` where there is neither — so a look can sleep no longer than that.
    pub next_at: Option<Timestamp>,
}

/// **Which triggers are due at `now`** — the first part of each, asked of every enabled trigger of an
/// automation that may be started by one ([`read::automations_triggered`]), which leaves out a stopped
/// one. One nobody has saved starts nothing, so the triggers of it that are due are passed over. One held
/// back ([`TriggerHeld`]) — by the triggers held for every project or for its own (`AMB-D-1275`), by its
/// role stopped, by a pending start it wrote still left, by the runs in its role's seats where it is an
/// `idle`, or by its condition — is not due: it would decide not to start, so a look need not open a
/// write to hear it say so. Neither its role's free seats nor the most runs that go at once hold it back
/// (`AMB-D-1260`): they make the run wait, not the start. One with a script — one that asks whether to
/// start, or one that writes what it says — is put in `ask` rather than `due`: its program may run for
/// hours, so it is not run here. It writes nothing: [`fire`] asks all of it again, in the transaction it
/// writes in.
///
/// **Where the triggers are held, none of them is due** (`AMB-D-1275`). Each whose time has come is asked
/// the rest all the same, but for its launch paused and, for an `idle`, its role's seats taken — those
/// hold back the run, not that its time came (`AMB-D-1259`) — and one nothing else holds back is put in
/// `met_while_held`, unless it is already kept as met while this hold holds: so a look under a hold writes
/// only what it finds anew. Its scripts are not run: one with them is put there on its time and its
/// condition. The look wakes when the hold runs out as well as at the next time of a trigger, and a
/// trigger whose time came while they were held is due on the first look after the hold.
pub fn triggers_due(conn: &Connection, now: Timestamp) -> Result<TriggersDue> {
    let mut found = TriggersDue::default();
    let trigger_holds = read::automation_trigger_holds(conn)?;
    for automation in read::automations_triggered(conn)? {
        let enabled = || automation.triggers.iter().filter(|t| t.enabled);
        let hold = hold_in_force(&trigger_holds, Some(automation.project_id), now);
        if let Some(until) = hold.and_then(|hold| hold.until).filter(|_| enabled().next().is_some()) {
            found.next_at = Some(found.next_at.map_or(until, |soonest| soonest.min(until)));
        }
        // Whether a trigger whose time has come is asked: always but under a hold, where it is asked only
        // until it is kept as met while that hold holds.
        let asked = |t: &crate::model::AutomationTrigger| {
            t.next_at <= now && hold.is_none_or(|hold| !t.met_while(hold))
        };
        let (seats, paused) = if enabled().any(asked) {
            // One nobody has saved starts nothing, so it is passed over rather than stopping the look.
            let Some((pic, _)) = newest_saved(conn, &automation)? else { continue };
            // Under a hold, a launch paused holds back the run, not that the trigger's time came.
            let paused = hold.is_none() && launch_paused(conn, automation.id)?;
            (Some((seats_of(conn, automation.id, &pic)?, pic)), paused)
        } else {
            (None, false)
        };
        for trigger in enabled() {
            if trigger.next_at > now {
                if found.next_at.is_none_or(|soonest| trigger.next_at < soonest) {
                    found.next_at = Some(trigger.next_at);
                }
                continue;
            }
            let (true, Some((seats, pic))) = (asked(trigger), &seats) else { continue };
            let room = room_of(seats, trigger_role(pic, trigger));
            let left = pending_left(conn, trigger)?;
            // Its tasks are counted only once nothing cheaper holds it back — under a hold, nothing but an
            // `idle`'s seats taken either. A condition that no longer reads (an axis it names gone since)
            // is left for `fire` to refuse, as a launch refused is, rather than stopping every other
            // trigger on this look; under a hold, it is not counted as met.
            let held_by =
                |condition: Option<&ConditionCount>| held(&automation, None, trigger, room, paused, left, condition, now);
            let holds = match held_by(None) {
                None => match condition_count(conn, automation.project_id, trigger) {
                    Ok(condition) => held_by(condition.as_ref()),
                    Err(_) if hold.is_some() => Some(TriggerHeld::Condition),
                    Err(_) => None,
                },
                Some(TriggerHeld::NoRoom { .. }) if hold.is_some() => {
                    condition_count(conn, automation.project_id, trigger)
                        .map_or(Some(TriggerHeld::Condition), |condition| held_by(condition.as_ref()))
                }
                other => other,
            };
            match (hold, holds) {
                (None, None) => match TriggerScripts::of(trigger) {
                    Some(scripts) => found.ask.push((trigger.id, scripts)),
                    None => found.due.push(trigger.id),
                },
                (Some(_), None | Some(TriggerHeld::NoRoom { .. })) => found.met_while_held.push(trigger.id),
                _ => {}
            }
        }
    }
    Ok(found)
}

/// **What a trigger did where it started** ([`fire`]).
#[derive(Clone, Debug)]
pub enum Fired {
    /// **It filed this task** for the role it is aimed at, one started by a task, or for the automation's
    /// first role where it names none (`AMB-D-1142`). A run takes it once a seat of the role is free and
    /// the run limit leaves room ([`top_up`]).
    Task { task_id: i64 },
    /// **It wrote this pending start** of the role it is aimed at, one started by a trigger
    /// (`AMB-D-1259`). A run in a seat of the role takes it once one is free and the run limit leaves
    /// room ([`top_up`]).
    PendingStart(Box<AutomationPendingStart>),
}

/// **Fire one trigger of an automation** at `now`: decide whether to start, and write what it says — a
/// task filed or a pending start written ([`Fired`]), `None` when it decided not to. It starts no run
/// itself: whether or not a seat of its role is free, and whether or not the automation is at the most
/// runs that go at once, it starts the same way (`AMB-D-1259`, `AMB-D-1260`), and the run waits for room
/// instead — started by the launch standing, which it opens where none is ([`join_launch`], [`top_up`]).
///
/// **A trigger aimed at a role started by a trigger files no task** (`AMB-D-1127`,
/// [`started_by_trigger`]): it writes a pending start of the role, which a round of a run in one of the
/// role's seats takes. One aimed at a role started by a task, or at no role, files a task for a run to
/// take (`AMB-D-1142`), as below.
///
/// 1. **Whether to start.** Not while anything holds it back ([`TriggerHeld`]): not before the
///    trigger's `next_at`, not while the triggers are held for every project or for its automation's
///    (`AMB-D-1275`, [`trigger_hold_in_force`]), not while the launch standing is paused, not while its
///    role is stopped taking tasks for the launch, not while a pending start it wrote is left where it
///    is an `idle`, a `tasks` or a `script` (`AMB-D-1262`, [`pending_left`]), and, for an `idle`, not
///    while a seat of its role is taken ([`has_room`]). Nor while its condition does not hold. One with
///    a script starts only where `said` was heard from those very scripts — the ones [`ask_trigger`] ran
///    outside this write — so one rewritten since they were asked starts nothing. A trigger not enabled
///    starts nothing, nor does one of an archived automation, a stopped one or one kept for export only,
///    nor one taken away since it was found due.
///    One whose file or files were read for another trigger than the one that stands now — `from_file`
///    read from another path than it names, `files` naming other paths than it hands on, or other files
///    than its program left — starts nothing either. Nor, aimed at a role started by a trigger, while a
///    run of that role started with the same key as the one it hands on is running or paused, or a
///    pending start of the role with the same key is left (`AMB-D-1261`) — matched here, in the write
///    that would write it. One that hands on no key is not held by it, nor one that files a task, which
///    passes its key over (`AMB-D-1142`).
/// 2. **What it hands on** ([`crate::model::TriggerTask`]): the title, notes, data, key and files
///    written on the trigger, the ones its file said as [`read_trigger_file`] read it outside this
///    write, into `from_file`, or the title, notes, data and key its program wrote in `said`
///    ([`ScriptsSaid::handed`]) — the program that writes the task, or the one it asks first — with
///    the files that program left, as [`take_in_program_files`] took them in. The files named by their paths are read by
///    [`read_trigger_files`] outside this write (`AMB-D-1134`); all of them come in `files`. One that
///    files a task with a blank title is an error ([`untitled`]), as a launch refused is.
/// 3. **The launch checks, then the task or the pending start.** The automation is asked what a launch
///    of it is asked ([`launchable_now`]), so a picture that could not be launched files nothing. For a
///    role started by a trigger, the pending start keeps all it hands on — the title, notes, data and
///    key in its row, the files attached to it — and the round that takes it reads them from there
///    (`AMB-D-1264`, [`crate::ops::automation::pending_start_add`]). Otherwise the task is filed waiting
///    under the trigger's role to be taken — the automation's first role where the trigger names none —
///    and given to the AI, with a line in its timeline naming the trigger
///    ([`crate::activity_log::event::task_filed_by_trigger`]). It carries what the trigger hands on
///    (`AMB-D-1136`): the data at the end of its notes in a JSON code block, the files attached to it,
///    and the classification, priority and folder written on the trigger — a folder no longer linked to
///    the project counting as none chosen. With none chosen it is worked in the project's one linked
///    folder, and several linked is an error ([`crate::ops::automation_builtin_make::filing_folder`],
///    `AMB-D-1284`), and so files nothing. An axis the project requires that the classification leaves
///    with no value is an error ([`crate::ops::automation::trigger_axis_empty`]), and so files nothing;
///    the key its program wrote is not used (`AMB-D-1142`). Either way, in the same write, the launch
///    standing is joined, or opened by `by` where none is ([`join_launch`]), so the look tops it up once
///    there is room.
///
/// **A time it decides no here leaves nothing**: no task, no pending start, and `next_at` where it was, so
/// the next look asks again — so a trigger whose time came while the triggers were held starts once, on the
/// first look after the hold runs out or somebody resumes them. A launch refused by its checks is an
/// error, and the transaction it is written in takes nothing with it either. A trigger whose script said
/// no does not come here: what that writes is [`said_no`]'s. A time it starts moves this trigger's
/// `next_at` on, counted from `now` rather than from when it was due, so an app that was
/// closed for a day starts once when it comes back rather than a day's worth, sets its `last_filed_at` to
/// `now`, and clears the last time it could not start ([`refused`]) and when it was met while the triggers
/// were held ([`note_met_while_held`]): it has started the once they held it back from. The automation's
/// other triggers are left as they were.
pub fn fire(
    tx: &WriteTx<'_>,
    trigger_id: i64,
    by: &Launcher<'_>,
    now: Timestamp,
    said: Option<&ScriptsSaid>,
    from_file: Option<&TriggerFileSaid>,
    files: &[TriggerFileRead],
) -> Result<Option<Fired>> {
    let Some(trigger) = read::automation_trigger(tx.conn(), trigger_id)? else { return Ok(None) };
    let automation_id = trigger.automation_id;
    let automation =
        read::automation(tx.conn(), automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let (pic, _) = definition(tx.conn(), &automation, ReadsFrom::Saved)?;
    let room = room_of(&seats_of(tx.conn(), automation_id, &pic)?, trigger_role(&pic, &trigger));
    let paused = launch_paused(tx.conn(), automation_id)?;
    let left = pending_left(tx.conn(), &trigger)?;
    let hold = trigger_hold_in_force(tx.conn(), Some(automation.project_id), now)?;
    let hold = hold.as_ref();
    if held(&automation, hold, &trigger, room, paused, left, None, now).is_some() {
        return Ok(None);
    }
    let condition = condition_count(tx.conn(), automation.project_id, &trigger)?;
    let program_wrote = said.and_then(|said| said.handed(&trigger.task));
    let program_files = program_wrote.into_iter().flat_map(|wrote| wrote.files.iter().map(|(name, _)| name));
    if held(&automation, hold, &trigger, room, paused, left, condition.as_ref(), now).is_some()
        || TriggerScripts::of(&trigger).is_some_and(|scripts| said.map(|said| &said.scripts) != Some(&scripts))
        || !files.iter().filter_map(|f| f.path.as_ref()).eq(trigger_files(&trigger.task, from_file))
        || !files.iter().filter(|f| f.path.is_none()).map(|f| &f.filename).eq(program_files)
    {
        return Ok(None);
    }
    let (title, notes, data, key) = match &trigger.task {
        crate::model::TriggerTask::Fixed { title, notes, data, key, .. } => {
            (title.clone(), notes.clone(), data.clone(), key.clone())
        }
        crate::model::TriggerTask::File { path } => match from_file.filter(|read| read.path == *path) {
            Some(read) => {
                let said = &read.said;
                (said.title.clone(), said.notes.clone(), said.data.clone(), said.key.clone())
            }
            None => return Ok(None),
        },
        crate::model::TriggerTask::Script { .. } | crate::model::TriggerTask::Asked => match program_wrote {
            Some(wrote) => (wrote.title.clone(), wrote.notes.clone(), wrote.data.clone(), wrote.key.clone()),
            None => return Ok(None),
        },
    };
    if files_a_task(&pic, &trigger) && title.trim().is_empty() {
        return Err(untitled(&trigger.task));
    }
    let started_into = trigger.role_id.filter(|&role| started_by_trigger(&pic, Some(role)));
    // The key counts only where a pending start is written; one filing a task passes it over
    // (`AMB-D-1142`).
    let key = key.as_deref().and_then(crate::ops::automation::checked_trigger_key).filter(|_| started_into.is_some());
    if let (Some(role), Some(key)) = (started_into, key.as_deref()) {
        if !read::automation_run_ids_under_way_with_key(tx.conn(), automation_id, role, key)?.is_empty()
            || !read::automation_pending_start_ids_with_key(tx.conn(), role, key)?.is_empty()
        {
            return Ok(None);
        }
    }
    let (automation, pic, _) = launchable_now(tx, automation_id, by, |_| true)?;
    let fired = match started_into {
        Some(role) => {
            let new = crate::ops::automation::NewPendingStart {
                role_id: role,
                trigger_id: trigger.id,
                key: key.as_deref().unwrap_or_default(),
                title: &title,
                notes: &notes,
                data: data.as_deref().unwrap_or_default(),
                files,
            };
            let created_by = by.by.unwrap_or(ActorKind::Ai);
            Fired::PendingStart(Box::new(crate::ops::automation::pending_start_add(tx, &new, created_by)?))
        }
        None => {
            let handed = HandedAtLaunch {
                title: Some(title.clone()),
                notes: Some(notes.clone()),
                classification: Vec::new(),
                values: trigger.values.iter().map(|v| v.value_id).collect(),
                priority: trigger.priority,
                at_binding_id: crate::ops::automation_builtin_make::still_linked(
                    tx.conn(),
                    automation.project_id,
                    trigger.at_binding_id,
                )?,
                data: data.clone(),
                files: files.to_vec(),
                role_id: trigger.role_id,
                trigger: Some(trigger.name.clone()),
            };
            let filed = file_handed(tx, &automation, &pic, by, &handed)?;
            let task_id = filed.map(|filed| filed.task_id).ok_or_else(|| untitled(&trigger.task))?;
            Fired::Task { task_id }
        }
    };
    join_launch(tx, &automation, &pic, by.by)?;
    let after = crate::model::AutomationTrigger {
        next_at: trigger.when.after(now),
        last_filed_at: Some(now),
        last_refused: None,
        met_while_held_at: None,
        updated_at: now,
        ..trigger.clone()
    };
    crate::ops::emit_update(tx, record::automation_trigger(&trigger), record::automation_trigger(&after))?;
    Ok(Some(fired))
}

/// **Keep on trigger `trigger_id` that it was to start at `now` and could not, and why**
/// (`AMB-D-1136`) — what `why` says ([`crate::model::Refused::of`]), in place of the last time it could
/// not. Written in a write of its own, as the one that would have started takes everything it wrote with
/// it. Nothing else of the trigger moves: its `next_at` stays where it was, so it is asked again. A
/// trigger taken away since writes nothing.
pub fn refused(tx: &WriteTx<'_>, trigger_id: i64, why: &Error, now: Timestamp) -> Result<()> {
    let Some(trigger) = read::automation_trigger(tx.conn(), trigger_id)? else { return Ok(()) };
    let after = crate::model::AutomationTrigger {
        last_refused: Some(crate::model::TriggerRefusal { at: now, why: crate::model::Refused::of(why) }),
        updated_at: now,
        ..trigger.clone()
    };
    crate::ops::emit_update(tx, record::automation_trigger(&trigger), record::automation_trigger(&after))
}

/// **What trigger `trigger` comes to once its script said no at `now`** (`AMB-D-1278`) — an `every` is
/// next asked its interval on from `now`, rather than again a minute later, and any trigger loses the
/// last time it could not start ([`refused`]), its script having answered — or `None` where nothing
/// changes. `scripts` is the programs that were run: a trigger whose programs were rewritten while they
/// ran is left as it stands. `next_at` also stays where only the interval was rewritten, told by its
/// having been counted afresh, where the trigger was switched off since, and where it is not an `every`,
/// which is asked again as it always was. A script that fell over said nothing, so it does not come here
/// ([`ask_trigger`]).
pub(crate) fn after_said_no(
    trigger: &crate::model::AutomationTrigger,
    scripts: &TriggerScripts,
    now: Timestamp,
) -> Option<crate::model::AutomationTrigger> {
    if TriggerScripts::of(trigger).as_ref() != Some(scripts) {
        return None;
    }
    let moves = trigger.enabled
        && matches!(trigger.when, crate::model::TriggerWhen::Every { .. })
        && trigger.next_at <= now;
    (moves || trigger.last_refused.is_some()).then(|| crate::model::AutomationTrigger {
        next_at: if moves { trigger.when.after(now) } else { trigger.next_at },
        last_refused: None,
        updated_at: now,
        ..trigger.clone()
    })
}

/// **Write what trigger `trigger_id` comes to, its script having said no at `now`** ([`after_said_no`]).
/// Where nothing changes, or the trigger was taken away since, it writes nothing.
pub fn said_no(tx: &WriteTx<'_>, trigger_id: i64, scripts: &TriggerScripts, now: Timestamp) -> Result<()> {
    let Some(trigger) = read::automation_trigger(tx.conn(), trigger_id)? else { return Ok(()) };
    let Some(after) = after_said_no(&trigger, scripts, now) else { return Ok(()) };
    crate::ops::emit_update(tx, record::automation_trigger(&trigger), record::automation_trigger(&after))
}

/// **Keep on each of `trigger_ids` that it was met at `now` while the triggers are held** (`AMB-D-1275`,
/// [`crate::model::AutomationTrigger::met_while_held_at`]) — the ones a look found would be due but for
/// the hold ([`TriggersDue::met_while_held`]). Only the hold is asked again here: one no hold holds now,
/// or already kept as met while the hold in force holds, is left as it is, so the triggers held count each
/// trigger once however many looks find it. Nothing else of a trigger moves: its `next_at` stays where it
/// was, so it starts once on the first look after the hold ([`fire`]). A trigger taken away since writes
/// nothing.
pub fn note_met_while_held(tx: &WriteTx<'_>, trigger_ids: &[i64], now: Timestamp) -> Result<()> {
    let holds = read::automation_trigger_holds(tx.conn())?;
    for &trigger_id in trigger_ids {
        let Some(trigger) = read::automation_trigger(tx.conn(), trigger_id)? else { continue };
        let Some(automation) = read::automation(tx.conn(), trigger.automation_id)? else { continue };
        let Some(hold) = hold_in_force(&holds, Some(automation.project_id), now) else { continue };
        if trigger.met_while(hold) {
            continue;
        }
        let after =
            crate::model::AutomationTrigger { met_while_held_at: Some(now), updated_at: now, ..trigger.clone() };
        crate::ops::emit_update(tx, record::automation_trigger(&trigger), record::automation_trigger(&after))?;
    }
    Ok(())
}

/// **Where a run in the seats of `role_id` starts its rounds on `pic`** (`AMB-D-1123`) — the placement
/// the role names as where its round starts ([`AutomationRole::entry_placement_id`]), or `None` where it
/// names none on `pic`. A run in the seats of no role ([`Seats::role_id`]) starts nowhere.
fn start_of(pic: &Picture, role_id: Option<i64>) -> Option<&AutomationPlacement> {
    let role = pic.roles().iter().find(|r| Some(r.id) == role_id)?;
    role.entry_placement_id.and_then(|id| pic.placement(id))
}

/// **Whether the seats of `role_id` are a role started by a trigger on `pic`** ([`RoleStart::Trigger`],
/// `AMB-D-1127`) — a run sits there only for a pending start a trigger aimed at it wrote ([`fire`]),
/// started by [`top_up`], never by a person's start. The seats of no role are not.
fn started_by_trigger(pic: &Picture, role_id: Option<i64>) -> bool {
    pic.roles().iter().any(|r| Some(r.id) == role_id && r.starts_by == RoleStart::Trigger)
}

/// **The answers the built-in that takes a task is placed with where the seats of each of `roles` start**
/// ([`start_of`]), as a run would read them there, in the order given — `None` where they start nowhere on
/// `pic`, or at anything else. Roles starting at the same action read it once.
fn takes_at(conn: &Connection, pic: &Picture, roles: &[Option<i64>]) -> Result<Vec<Option<Vec<RunDefCfg>>>> {
    let starts: Vec<Option<&AutomationPlacement>> = roles.iter().map(|&role| start_of(pic, role)).collect();
    let actions: BTreeSet<i64> = starts.iter().flatten().map(|start| start.action_id).collect();
    let builtins = read::automation_action_builtins(conn, actions)?;
    let mut defs: BTreeMap<(i64, Option<i64>), ActionDef> = BTreeMap::new();
    let mut found = Vec::with_capacity(starts.len());
    for start in starts {
        let takes = |start: &&AutomationPlacement| {
            builtins.get(&start.action_id).is_some_and(|key| key.as_deref() == Some(TAKE_TASK.key))
        };
        let Some(start) = start.filter(takes) else {
            found.push(None);
            continue;
        };
        let def = match defs.entry((start.action_id, start.version)) {
            std::collections::btree_map::Entry::Occupied(held) => held.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert(ActionDef::placed(conn, start)?),
        };
        found.push(Some(answers(pic, start, def).into_iter().map(run_def_cfg).collect()));
    }
    Ok(found)
}

/// **The roles a run launched from `pic` would start rounds of** — the picture's roles that name a
/// placement on it as where their round starts, each once, in the order they are defined in. The run is
/// a seat of one of them ([`seat`]).
fn roles_on(pic: &Picture) -> Vec<i64> {
    pic.roles()
        .iter()
        .filter(|r| r.entry_placement_id.is_some_and(|id| pic.placement(id).is_some()))
        .map(|r| r.id)
        .collect()
}

/// **The seats a run launched from `pic` may sit in, by role** ([`Seats::role_id`]) — each role of
/// [`roles_on`], or the seats of no role alone where it is empty.
fn seat_roles(pic: &Picture) -> Vec<Option<i64>> {
    match roles_on(pic) {
        on if on.is_empty() => vec![None],
        on => on.into_iter().map(Some).collect(),
    }
}

/// **The role a run launched from `pic` sits in** ([`AutomationRun::role_id`]) — of the seats it may
/// take (`open`, in the order the roles are defined in), the one whose work to take where its round
/// starts goes next ([`with_a_task`]): the role highest in the launch's ranking where it ranks them and
/// holds a run limit ([`ranked`]), the one whose work has waited longest otherwise. The first of them
/// where none has any. `None` for the seats of no role. `open` is never empty.
fn seat(conn: &Connection, automation: &Automation, pic: &Picture, open: &[&Seats]) -> Result<Option<i64>> {
    let Some(first) = open.first() else { return Ok(None) };
    let ranked = ranked(conn, automation.id, pic)?;
    if let Some((s, _)) = with_a_task(conn, automation.project_id, pic, ranked.as_deref(), open)? {
        return Ok(s.role_id);
    }
    Ok(first.role_id)
}

/// **Whether every one of these seats would wait for a task where its round starts** (`AMB-D-969`,
/// `AMB-D-1130`) — each starts at the built-in that takes a task, with nothing of its role turned up
/// yet. A launch then makes no run ([`start`]). `false` for no seats at all.
fn waits_at_every_start(conn: &Connection, project_id: i64, pic: &Picture, open: &[&Seats]) -> Result<bool> {
    let roles: Vec<Option<i64>> = open.iter().map(|s| s.role_id).collect();
    for (s, cfg) in open.iter().zip(takes_at(conn, pic, &roles)?) {
        let Some(cfg) = cfg else { return Ok(false) };
        let waits =
            crate::ops::automation_builtin::waits_now(conn, project_id, &s.roles(), Some(TAKE_TASK.key), &cfg)?;
        if !waits {
            return Ok(false);
        }
    }
    Ok(!open.is_empty())
}

/// **End a run that came to the built-in that takes a task with none to take, as one that found
/// nothing to do** (`AMB-D-1126`, `AMB-D-1130`) — where the run came back to where its round starts —
/// and so a run of a role started by a trigger with no pending start to take there (`AMB-D-1259`).
///
/// **The run completes** there, its step never opened: it found nothing to do. It holds no task, so
/// there is none to hand back. Nothing is marked on the automation: the run's seat is free again, and
/// the launch standing fills it once a task or a pending start of that role turns up ([`top_up`]). So
/// waiting leaves no run standing, counted among those under way, and no step or stretch.
pub(crate) fn end_with_no_task(tx: &WriteTx<'_>, run: AutomationRun) -> Result<AutomationRun> {
    let ended = crate::ops::automation_stop::ended(tx, run, crate::ops::automation_stop::Ending::Completed)?;
    Ok(ended.run)
}

/// **The launch a run about to be made is started in** — the one standing for the automation, or a new
/// one opened by `by` where none is ([`AutomationLaunch`]). A new one copies the headcount of each role
/// of `pic`, the definition launched ([`crate::model::AutomationLaunchRole`]): from then on its seats
/// are as many as it holds, changed on it alone ([`launch_headcount_set`]). It copies the run limit of
/// `pic` the same way ([`launch_limit_set`]), and whether its roles are ranked and each role's place in
/// the ranking ([`launch_priority_set`]).
///
/// **A paused launch is refused.** A person paused it, and a run started in it would not be paused.
fn join_launch(
    tx: &WriteTx<'_>,
    automation: &Automation,
    pic: &Picture,
    by: Option<ActorKind>,
) -> Result<AutomationLaunch> {
    match read::automation_launch_standing(tx.conn(), automation.id)? {
        Some(launch) if launch.status == AutomationLaunchStatus::Paused => Err(Error::invalid(format!(
            "automation '{}' has its launch paused ({}) — pick it up again before launching it",
            automation.name, launch.id
        ))),
        Some(launch) => Ok(launch),
        None => {
            let now = Timestamp::now();
            let launch = AutomationLaunch {
                id: read::next_id(tx.conn(), "automation_launch")?,
                automation_id: automation.id,
                project_id: automation.project_id,
                status: AutomationLaunchStatus::Running,
                started_by_kind: by,
                ended_at: None,
                run_limit: pic.run_limit(),
                prioritized: pic.prioritized(),
                created_at: now,
                updated_at: now,
            };
            emit_create(tx, record::automation_launch(&launch))?;
            for role in pic.roles() {
                let row = AutomationLaunchRole {
                    id: read::next_id(tx.conn(), "automation_launch_role")?,
                    launch_id: launch.id,
                    role_id: role.id,
                    headcount: role.headcount,
                    held: false,
                    priority: role.priority,
                    created_at: now,
                    updated_at: now,
                };
                emit_create(tx, record::automation_launch_role(&row))?;
            }
            Ok(launch)
        }
    }
}

/// **Whether the launch standing for this automation is paused** — where nothing starts a run of it
/// until a person picks the launch up again.
fn launch_paused(conn: &Connection, automation_id: i64) -> Result<bool> {
    Ok(read::automation_launch_standing(conn, automation_id)?
        .is_some_and(|launch| launch.status == AutomationLaunchStatus::Paused))
}

/// **The hold of the triggers in force at `now` for `project_id`** (`AMB-D-1275`) — the hold of every
/// project or the project's own, whichever holds longer, the one of every project where both hold as
/// long. With `project_id` `None`, the hold of every project alone. `None` where none holds: a hold past
/// its end holds nothing, so the triggers resume by themselves.
pub fn trigger_hold_in_force(
    conn: &Connection,
    project_id: Option<i64>,
    now: Timestamp,
) -> Result<Option<AutomationTriggerHold>> {
    Ok(hold_in_force(&read::automation_trigger_holds(conn)?, project_id, now).cloned())
}

/// [`trigger_hold_in_force`] over holds already read — what a look reads once for every automation.
fn hold_in_force(
    holds: &[AutomationTriggerHold],
    project_id: Option<i64>,
    now: Timestamp,
) -> Option<&AutomationTriggerHold> {
    holds
        .iter()
        .filter(|hold| hold.holds_at(now) && (hold.project_id.is_none() || hold.project_id == project_id))
        .max_by_key(|hold| (hold.until.is_none(), hold.until, hold.project_id.is_none()))
}

/// **Which of these launches may be given one more run now** ([`top_ups_due`] without the times), in the
/// order asked — what the tests ask where the time is not the point.
#[cfg(test)]
pub(crate) fn launches_to_top_up(conn: &Connection, launches: &[i64]) -> Result<Vec<i64>> {
    Ok(top_ups_due(conn, launches)?.into_iter().map(|due| due.launch_id).collect())
}

/// **A launch that may be given one more run now, and since when its run has waited** ([`top_ups_due`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopUpDue {
    pub launch_id: i64,
    /// Since when the work the run would take has waited — the task of the role whose work goes next
    /// ([`with_a_task`]: the one highest in the launch's ranking where it ranks them and holds a run
    /// limit, `AMB-D-1267`, the one that has waited longest otherwise) since it stood takeable, or the
    /// pending start since it was written. What a look weighs it by against the other launches waiting
    /// for room, longest waiting first (`AMB-D-1145`, `AMB-D-1260`).
    pub since: Timestamp,
}

/// **Which of these launches may be given one more run now** ([`top_up`]), each with since when its run
/// has waited ([`TopUpDue`]), in the order asked.
///
/// It writes nothing: [`top_up`] asks all of it again, in the transaction it writes in.
pub fn top_ups_due(conn: &Connection, launches: &[i64]) -> Result<Vec<TopUpDue>> {
    let mut due = Vec::new();
    for &launch_id in launches {
        if let Some((_, since)) = tops_up(conn, launch_id)? {
            due.push(TopUpDue { launch_id, since });
        }
    }
    Ok(due)
}

/// **Whether a launch may be given one more run now, and since when that run has waited.** It is
/// running, and its automation is neither archived, stopped nor kept for export only. And one of the
/// automation's roles has a free seat ([`seats`]), work of its own waiting where its round starts in the
/// newest saved version — a task to take at the built-in that takes one, or, for a role started by a
/// trigger, a pending start (`AMB-D-1259`); a role starting anywhere else is never topped up, its run
/// walking the picture once — and no run of it standing about to take it, which would take the work found
/// here ([`with_a_task`]). Where several have, the one whose work goes next is the one answered, a task
/// and a pending start weighed alike (`AMB-D-1260`): the role highest in the launch's ranking where it
/// ranks them and holds a run limit (`AMB-D-1267`, [`ranked`]), the one whose work has waited longest
/// otherwise — answered with the time its work has waited since either way. The seats are as many as
/// the launch holds for each role ([`seats`]), so a headcount raised on the launch takes hold at once
/// ([`launch_headcount_set`]). Nor while the automation has as many runs under way as the most that go at
/// once (`AMB-D-1145`, [`RunTotal`]), whatever seats are free: nothing is written of it, and the next look
/// asks again. Answered with the role of the seat whose work goes next beside that time, so [`top_up`]
/// seats its run there without asking the seats again.
fn tops_up(conn: &Connection, launch_id: i64) -> Result<Option<(Option<i64>, Timestamp)>> {
    let Some(launch) = read::automation_launch(conn, launch_id)? else { return Ok(None) };
    if launch.status != AutomationLaunchStatus::Running {
        return Ok(None);
    }
    let Some(automation) = read::automation(conn, launch.automation_id)? else { return Ok(None) };
    if automation.archived || automation.stopped || automation.export_only {
        return Ok(None);
    }
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    if run_total(conn, automation.id, &pic)?.at_limit().is_some() {
        return Ok(None);
    }
    let seats = seats_of(conn, automation.id, &pic)?;
    let free: Vec<&Seats> = seats.iter().filter(|s| s.free()).collect();
    let ranked = ranked(conn, automation.id, &pic)?;
    Ok(with_a_task(conn, automation.project_id, &pic, ranked.as_deref(), &free)?.map(|(s, since)| (s.role_id, since)))
}

/// **Start one more run in a running launch**, where a role has a free seat and work to take
/// ([`tops_up`]) — a task, or a pending start of a role started by a trigger — the run sitting in the
/// seat of the role whose work goes next ([`tops_up`]), `Some(run)` where it did, `None` where
/// there was nothing to start, and nothing is written then. This is how one launch keeps its runs going
/// side by side, how a run that ended makes room for the next, and how a trigger's start comes to a
/// run (`AMB-D-1259`). The run takes its work where its round starts.
///
/// The run is a launch like any other ([`launch_asking`]) of the newest saved version, with nothing
/// handed to it, joining this launch, and started by whoever opened the launch: it is the same press. A
/// launch its checks refuse is an error, and the transaction takes nothing with it.
pub fn top_up(tx: &WriteTx<'_>, launch_id: i64, by: &Launcher<'_>) -> Result<Option<AutomationRun>> {
    let Some((role_id, _)) = tops_up(tx.conn(), launch_id)? else { return Ok(None) };
    let launch = read::automation_launch(tx.conn(), launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let by = Launcher { by: launch.started_by_kind, ..*by };
    launch_asking(tx, launch.automation_id, &by, &HandedAtLaunch::default(), Sit::Waiting(role_id), false, |_| true)?
        .run()
        .map(Some)
}

/// **How many are in one role for one launch, beside its definition** ([`launch_headcounts`]) — what the
/// run's pane reads to say a role is at a headcount of its own for this launch, how many seats are
/// still to go after it was lowered, and whether it is stopped taking tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RoleHeadcount {
    pub role_id: i64,
    /// The headcount the newest saved version gives it — what the next launch starts with.
    pub defined: u32,
    /// The headcount this launch holds for it. `defined` once the launch has ended.
    pub headcount: u32,
    /// Its runs `running` or `paused`, a paused one holding its seat as much as a running one. None once
    /// the launch has ended.
    pub under_way: Vec<i64>,
    /// The runs under way past `headcount` ([`Seats::to_let_go`]): each goes as it comes to take its next
    /// task, so this is how many seats are still to go. Counted whether or not the role is `held`.
    pub to_let_go: u32,
    /// **The role is stopped taking tasks for this launch** ([`crate::model::AutomationLaunchRole::held`],
    /// [`crate::ops::automation_stop::hold_launch_role`]): its runs under way finish the task they are on
    /// and take no new one, and its free seats stay empty. `headcount` stays as it was. Read apart from
    /// the launch's own status: a paused launch takes no task in any role, held or not. False once the
    /// launch has ended.
    pub held: bool,
}

/// **How many are in each role for one launch, beside its definition** ([`RoleHeadcount`]) — one for each
/// role the newest saved version of its automation holds, in the order they are defined in. The runs
/// under way and the seats still to go are read from the same seats a run is let go by
/// ([`seats`], [`over_headcount`]); where no role names where its round starts, they are the first
/// role's. Once the launch has ended, every role is back at its definition with nothing under way.
pub fn launch_headcounts(conn: &Connection, launch_id: i64) -> Result<Vec<RoleHeadcount>> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let automation =
        read::automation(conn, launch.automation_id)?.ok_or_else(|| not_found("automation", launch.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    if launch.status == AutomationLaunchStatus::Ended {
        return Ok(pic
            .roles()
            .iter()
            .map(|role| RoleHeadcount {
                role_id: role.id,
                defined: role.headcount,
                headcount: role.headcount,
                under_way: Vec::new(),
                to_let_go: 0,
                held: false,
            })
            .collect());
    }
    let counts = launch_roles(conn, launch.id)?;
    let seats = seats_of(conn, automation.id, &pic)?;
    let mut found = Vec::with_capacity(pic.roles().len());
    for (i, role) in pic.roles().iter().enumerate() {
        // Where no role names where its round starts, its runs sit in one set of seats bound to no role
        // (`seats_of`): that set is read as the first role's, as every automation has one.
        let sat = seats.iter().find(|s| match s.role_id {
            Some(id) => id == role.id,
            None => i == 0,
        });
        found.push(RoleHeadcount {
            role_id: role.id,
            defined: role.headcount,
            headcount: counted(role, &counts),
            under_way: sat.map(|s| s.under_way.clone()).unwrap_or_default(),
            to_let_go: sat.map_or(0, Seats::to_let_go),
            held: role_held_in(role.id, &counts),
        });
    }
    Ok(found)
}

/// **The most runs that go at once in one launch, beside its definition** ([`launch_limit`]) — read
/// beside [`launch_headcounts`]. `None` is no limit, where as many go as the headcounts come to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchLimit {
    /// The run limit the newest saved version gives — what the next launch starts with.
    pub defined: Option<u32>,
    /// The run limit this launch holds. `defined` once the launch has ended.
    pub limit: Option<u32>,
}

/// **The most runs that go at once in one launch, beside its definition** ([`LaunchLimit`]). Once the
/// launch has ended, it is back at its definition, as each role's headcount is ([`launch_headcounts`]).
pub fn launch_limit(conn: &Connection, launch_id: i64) -> Result<LaunchLimit> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let automation =
        read::automation(conn, launch.automation_id)?.ok_or_else(|| not_found("automation", launch.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    let defined = pic.run_limit();
    Ok(match launch.status {
        AutomationLaunchStatus::Ended => LaunchLimit { defined, limit: defined },
        _ => LaunchLimit { defined, limit: launch.run_limit },
    })
}

/// **One ranking of an automation's roles** (`AMB-D-1267`) — whether it is on, and the order it puts
/// the roles in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Ranking {
    /// Whether the roles are ranked: the role higher in `order` takes the next seat where the run limit
    /// holds the roles back. Off, the longest waiting does (`AMB-D-1145`).
    pub on: bool,
    /// The ids of every role of the newest saved version, once each, the top first. Kept while `on` is
    /// false. Where no role is numbered, the order they are defined in.
    pub order: Vec<i64>,
}

/// **The ranking of one launch's roles, beside its definition's** ([`launch_ranking`]) — read beside
/// [`launch_limit`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchRanking {
    /// The ranking the newest saved version gives — what the next launch starts with.
    pub defined: Ranking,
    /// The ranking this launch holds. `defined` once the launch has ended.
    pub launch: Ranking,
}

/// **The ranking of one launch's roles, beside its definition's** ([`LaunchRanking`]). The launch's
/// order is its rows' numbers ([`AutomationLaunchRole::priority`]); a role of the newest saved version
/// it holds no number for (one saved after it opened) comes at the bottom, in the order they are defined
/// in. Once the launch has ended, it is back at its definition, as its run limit is ([`launch_limit`]).
pub fn launch_ranking(conn: &Connection, launch_id: i64) -> Result<LaunchRanking> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let automation =
        read::automation(conn, launch.automation_id)?.ok_or_else(|| not_found("automation", launch.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    ranking_of(conn, &launch, &pic)
}

/// [`launch_ranking`], with the launch and its definition already read.
fn ranking_of(conn: &Connection, launch: &AutomationLaunch, pic: &Picture) -> Result<LaunchRanking> {
    let mut roles = pic.roles().to_vec();
    crate::ops::automation::rank_order(&mut roles);
    let defined = Ranking { on: pic.prioritized(), order: roles.iter().map(|r| r.id).collect() };
    if launch.status == AutomationLaunchStatus::Ended {
        return Ok(LaunchRanking { launch: defined.clone(), defined });
    }
    let rows = read::automation_launch_roles(conn, launch.id)?;
    let mut numbered: Vec<(Option<u32>, i64)> = pic
        .roles()
        .iter()
        .map(|role| (rows.iter().find(|r| r.role_id == role.id).and_then(|r| r.priority), role.id))
        .collect();
    // Stable, so the ones with no number stay in the order they are defined in.
    numbered.sort_by_key(|(n, _)| (n.is_none(), *n));
    let order = numbered.into_iter().map(|(_, id)| id).collect();
    Ok(LaunchRanking { defined, launch: Ranking { on: launch.prioritized, order } })
}

/// **How many of a role's tasks or pending starts waiting to be taken a launch's pane names** — the rest
/// it counts.
pub const WAITING_NAMED: usize = 3;

/// **One launch as its pane draws it, read at once** ([`launch_state`]): the launch, the automation it
/// is of, and each of its roles.
#[derive(Clone, Debug, Serialize)]
pub struct LaunchState {
    pub launch: AutomationLaunch,
    /// The automation's name as it stands now.
    pub automation_name: String,
    /// **The number of the automation's newest saved version** — the one a run of the launch switches to
    /// as it starts its next round (`AMB-D-1236`). A run whose version is older goes on with its own
    /// until then, so its pane compares the two to say a round from now runs this one.
    pub version: i64,
    /// Every role the newest saved version holds, in the order they are defined in — one with no task
    /// under way and none waiting among them.
    pub roles: Vec<LaunchRoleState>,
    /// **The most runs that go at once in it, beside its definition** ([`launch_limit`], `AMB-D-1145`).
    pub limit: LaunchLimit,
    /// **The ranking of its roles, beside its definition's** ([`launch_ranking`], `AMB-D-1267`) — what
    /// its pane lists under the limit, and puts back at the definition's.
    pub ranking: LaunchRanking,
    /// **How many runs of its automation are under way**, in every role — the ones the limit counts
    /// ([`RunTotal`]). 0 once the launch has ended.
    pub under_way: usize,
    /// **What needs a person's hand now** ([`attention_in_launch`]) — drawn under the launch's heading,
    /// and not at all where it is empty.
    pub attention: Vec<LaunchAttention>,
}

/// **One role of a launch** — what it is, how many are in it ([`RoleHeadcount`]), and the tasks or the
/// pending starts waiting for it to take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchRoleState {
    pub name: String,
    /// The icon it is drawn with, by the name the GUI knows it under. `None` for none chosen.
    pub icon: Option<String>,
    pub headcount: RoleHeadcount,
    /// **Its place in the launch's ranking** ([`LaunchState::ranking`]), 1 the top — read whether or not
    /// the ranking is on, which says whether to draw it.
    pub priority: u32,
    /// **How many of its tasks or pending starts are waiting to be taken** — the ones a seat of it would
    /// take where its round starts now ([`start_of`]). For a role started by a task, its tasks not
    /// started, ready, and matching the filter the "take a task" built-in placed there is answered with;
    /// for a role started by a trigger, its pending starts taken by no round and waiting for no failure
    /// ([`takeable_starts`], `AMB-D-1259`). One a seat has taken is under way, and not among them. None
    /// for a role no round starts at, and where a role started by a task starts at no "take a task".
    pub waiting: usize,
    /// The first [`WAITING_NAMED`] of them, in the order the role takes them in — tasks for a role
    /// started by a task, pending starts for one started by a trigger.
    pub first_waiting: Vec<WaitingWork>,
    /// **What keeps its tasks from being taken** (`AMB-D-999`) — read only where none is waiting to be
    /// taken, from the same filter, and counted by what stops them. `None` where one is waiting, where
    /// no task is held back either, and where its round starts at no "take a task".
    pub held_back: Option<crate::ops::automation_builtin::HeldBack>,
    /// **How many of its tasks wait for a person's hand** (`AMB-D-1144`), read whether or not one is
    /// waiting to be taken. `None` where none does.
    pub awaits_person: Option<AwaitsPerson>,
    /// **It waits for the run limit** (`AMB-D-1145`): a task or a pending start is waiting for it to take
    /// and a seat of it is free, but the launch has as many runs under way as it lets go at once
    /// ([`LaunchState::limit`]). False for a role stopped taking tasks, and in a launch paused or ended.
    pub at_run_limit: bool,
}

/// **A role's tasks that move only once a person has done something** (`AMB-D-1144`, `AMB-D-1155`) — a
/// value to close or a decision to settle ([`crate::ops::automation_builtin::HeldBack::awaits_person`]).
/// A task waiting for another task or for its start goes on by itself, and one still being created is in
/// the hands of whoever is creating it; neither is among them.
///
/// Only how many is given: a person looks for them in the list of tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AwaitsPerson {
    /// How many tasks, each counted once.
    pub tasks: usize,
}

impl AwaitsPerson {
    /// The tasks of `held` waiting for a person's hand, or `None` where none is.
    pub fn of(held: &crate::ops::automation_builtin::HeldBack) -> Option<Self> {
        if held.awaits_person == 0 {
            return None;
        }
        Some(Self { tasks: held.awaits_person })
    }
}

/// **One piece of work waiting for a role to take it** ([`LaunchRoleState::first_waiting`]) — a task of a
/// role started by a task, or a pending start of one started by a trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitingWork {
    /// A task waiting to be taken where the role's round starts.
    Task {
        task_id: i64,
        title: String,
        /// **The role it was passed on from** — the role of the round that last filed it for this role
        /// ([`crate::model::AutomationRunPass`]). `None` where no round passed it on, and where that
        /// round had no role or the role has since been taken out.
        from_role_id: Option<i64>,
    },
    /// A pending start waiting for a round of the role to take it ([`AutomationPendingStart`]).
    PendingStart {
        pending_start_id: i64,
        /// The name of the trigger that wrote it, as it was then ('' for blank).
        trigger_name: String,
        /// The title the trigger handed on, `None` for none.
        title: Option<String>,
    },
}

/// **The triggers that lead to one launch** — those of its automation that are switched on, in the
/// order they are written in. A trigger that fires joins the launch of its automation that has not
/// ended ([`fire`]), and one switched off fires nothing ([`triggers_due`]), so these are what would
/// open a fresh launch once this one is stopped. An ended launch answers the same way: what would
/// start its automation again. Empty where none is on.
pub fn launch_triggers(conn: &Connection, launch_id: i64) -> Result<Vec<crate::model::AutomationTrigger>> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let mut triggers = read::automation_triggers_of(conn, launch.automation_id)?;
    triggers.retain(|trigger| trigger.enabled);
    Ok(triggers)
}

/// **One launch as its pane draws it** ([`LaunchState`]) — the number of its automation's newest saved
/// version ([`LaunchState::version`]), its headcounts as [`launch_headcounts`] reads them, the ranking
/// of its roles as [`launch_ranking`] reads it, each role's
/// tasks or pending starts waiting to be taken ([`RoleWaits`]), and what keeps the tasks from being taken
/// where none is
/// ([`LaunchRoleState::held_back`]), how many of them wait for a person's hand
/// ([`LaunchRoleState::awaits_person`]), and what needs a person's hand ([`attention_in_launch`]). The tasks
/// are listed as the built-in that takes one lists them for a seat of the role, in the order the role
/// takes them in. An ended launch answers the
/// same way, its roles back at their definition, so what is still waiting for them is read.
pub fn launch_state(conn: &Connection, launch_id: i64) -> Result<LaunchState> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    let automation =
        read::automation(conn, launch.automation_id)?.ok_or_else(|| not_found("automation", launch.automation_id))?;
    let (pic, version) = newest_saved(conn, &automation)?.ok_or_else(|| never_saved(&automation))?;
    let on = roles_on(&pic);
    let mut headcounts = launch_headcounts(conn, launch_id)?.into_iter();
    let limit = launch_limit(conn, launch_id)?;
    let ranking = ranking_of(conn, &launch, &pic)?;
    let total = RunTotal {
        under_way: match launch.status {
            AutomationLaunchStatus::Ended => Vec::new(),
            _ => read::automation_run_ids_under_way(conn, automation.id)?,
        },
        limit: limit.limit,
    };
    // A paused launch takes no task in any role, so none of them waits for the limit.
    let at_limit = launch.status == AutomationLaunchStatus::Running && total.at_limit().is_some();
    // The roles whose waiting is read, each with the seats it is read for and the order it takes its tasks
    // in: none for the one set of seats bound to no role, read as the first role's.
    let drawn: Vec<(i64, Option<i64>, Option<TakeOrder>)> = match on.is_empty() {
        true => pic.roles().first().map(|role| (role.id, None, None)).into_iter().collect(),
        false => pic
            .roles()
            .iter()
            .filter(|role| on.contains(&role.id))
            .map(|role| (role.id, Some(role.id), Some(role.take_order)))
            .collect(),
    };
    let seats: Vec<Option<i64>> = drawn.iter().map(|(_, seat, _)| *seat).collect();
    let waits: Vec<(i64, RoleWaits, Option<TakeOrder>)> = drawn
        .into_iter()
        .zip(RoleWaits::at(conn, &pic, &seats)?)
        .filter_map(|((role_id, _, order), waits)| Some((role_id, waits?, order)))
        .collect();
    let mut waiting_for = RoleWaits::waiting(conn, launch.project_id, &waits, WAITING_NAMED)?;
    let mut roles = Vec::with_capacity(pic.roles().len());
    for (i, role) in pic.roles().iter().enumerate() {
        let Some(headcount) = headcounts.next() else { break };
        let RoleWaiting { waiting, first_waiting, held_back, awaits_person } =
            waiting_for.remove(&role.id).unwrap_or_default();
        let seat_free = !headcount.held && headcount.under_way.len() < headcount.headcount as usize;
        let place = ranking.launch.order.iter().position(|&id| id == role.id).unwrap_or(i);
        roles.push(LaunchRoleState {
            name: role.name.clone(),
            icon: role.icon.clone(),
            headcount,
            priority: u32::try_from(place + 1).unwrap_or(u32::MAX),
            waiting,
            first_waiting,
            held_back,
            awaits_person,
            at_run_limit: at_limit && waiting > 0 && seat_free,
        });
    }
    let attention = attention_in_launch(conn, launch.id)?;
    let under_way = total.under_way.len();
    Ok(LaunchState {
        launch,
        automation_name: automation.name,
        version,
        roles,
        limit,
        ranking,
        under_way,
        attention,
    })
}

/// **Change how many are in one role for this launch alone** — from 1 up to
/// [`crate::model::MAX_ROLE_HEADCOUNT`] (`AMB-D-1124`); to stop a role taking tasks is another thing
/// than a headcount of none ([`crate::ops::automation_stop::hold_launch_role`]), and a role stopped
/// stays stopped at its new headcount. The definition is left as it is, and once the launch ends the
/// next one copies the definition again.
///
/// - **Raised, it takes hold at once**: the seats added are free, and the app's look starts a run into
///   one where the role has a task to take ([`top_up`]).
/// - **Lowered, no task under way is stopped.** Free seats go at once. Where that is not enough, a run
///   under way past the headcount ends as it comes to take its next task ([`over_headcount`]) — the
///   seats go in the order their runs finish a task.
/// - **Raised again before they have gone**, the seats still to go are called off and the runs under way
///   keep their seats: what is to go is never recorded, only read as the runs under way past the
///   headcount ([`Seats::to_let_go`]).
///
/// Refused for a launch that has ended, and for a role the newest saved version of its automation does
/// not hold.
pub fn launch_headcount_set(
    tx: &WriteTx<'_>,
    launch_id: i64,
    role_id: i64,
    headcount: u32,
) -> Result<AutomationLaunchRole> {
    let headcount = crate::ops::automation::checked_headcount(headcount)?;
    let (launch, role) = launch_role(tx.conn(), launch_id, role_id)?;
    launch_role_write(tx, &launch, &role, |row| row.headcount = headcount)
}

/// **Write one role's row for a launch**, as `change` leaves it — the row the launch holds for it, or
/// a new one at the definition's headcount where it holds none (a role saved after the launch opened),
/// at the bottom of the launch's ranking where its roles are numbered (`AMB-D-1267`). A row `change`
/// leaves as it was is answered as it stands, and nothing is written.
pub(crate) fn launch_role_write(
    tx: &WriteTx<'_>,
    launch: &AutomationLaunch,
    role: &AutomationRole,
    change: impl FnOnce(&mut AutomationLaunchRole),
) -> Result<AutomationLaunchRole> {
    let now = Timestamp::now();
    match read::automation_launch_roles(tx.conn(), launch.id)?.into_iter().find(|r| r.role_id == role.id) {
        Some(before) => {
            let mut after = before.clone();
            change(&mut after);
            let same = after.headcount == before.headcount
                && after.held == before.held
                && after.priority == before.priority;
            if same {
                return Ok(before);
            }
            after.updated_at = now;
            crate::ops::emit_update(
                tx,
                record::automation_launch_role(&before),
                record::automation_launch_role(&after),
            )?;
            Ok(after)
        }
        None => {
            let bottom = read::automation_launch_roles(tx.conn(), launch.id)?.iter().filter_map(|r| r.priority).max();
            let mut row = AutomationLaunchRole {
                id: read::next_id(tx.conn(), "automation_launch_role")?,
                launch_id: launch.id,
                role_id: role.id,
                headcount: role.headcount,
                held: false,
                priority: bottom.map(|n| n + 1),
                created_at: now,
                updated_at: now,
            };
            change(&mut row);
            emit_create(tx, record::automation_launch_role(&row))?;
            Ok(row)
        }
    }
}

/// **Put one role of this launch back at its definition's headcount** — the one the newest saved version
/// of its automation gives it, as [`launch_headcount_set`] would set it, with what that says of a
/// headcount raised or lowered.
pub fn launch_headcount_reset(tx: &WriteTx<'_>, launch_id: i64, role_id: i64) -> Result<AutomationLaunchRole> {
    let (_, role) = launch_role(tx.conn(), launch_id, role_id)?;
    launch_headcount_set(tx, launch_id, role_id, role.headcount)
}

/// **Change the most runs that go at once in this launch alone**, across its roles — from 1 up to
/// [`crate::model::MAX_RUN_LIMIT`], or `None` for no limit (`AMB-D-1145`). The definition is left as it
/// is, and once the launch ends the next one copies the definition again, as a headcount changed on a
/// launch is ([`launch_headcount_set`]).
///
/// A limit the launch already holds is answered as it stands, and nothing is written. Refused for a
/// launch that has ended.
pub fn launch_limit_set(tx: &WriteTx<'_>, launch_id: i64, limit: Option<u32>) -> Result<AutomationLaunch> {
    let limit = limit.map(crate::ops::automation::checked_run_limit).transpose()?;
    let before = launch_under_way(tx.conn(), launch_id, "the most runs that go at once")?;
    if before.run_limit == limit {
        return Ok(before);
    }
    let after = AutomationLaunch { run_limit: limit, updated_at: Timestamp::now(), ..before.clone() };
    crate::ops::emit_update(tx, record::automation_launch(&before), record::automation_launch(&after))?;
    Ok(after)
}

/// **Put this launch back at its definition's run limit** — the one the newest saved version of its
/// automation gives, as [`launch_limit_set`] would set it, and refused where it is.
pub fn launch_limit_reset(tx: &WriteTx<'_>, launch_id: i64) -> Result<AutomationLaunch> {
    let defined = launch_limit(tx.conn(), launch_id)?.defined;
    launch_limit_set(tx, launch_id, defined)
}

/// **Change the ranking of this launch's roles alone** (`AMB-D-1267`) — whether it is on (`on`), the
/// order it puts them in (`order`, the top first), or both at once, as a pane applies what it was set
/// to. `None` leaves that part as the launch holds it. The definition is left as it is, and once the
/// launch ends the next one copies the definition again, as its run limit is ([`launch_limit_set`]).
///
/// - **`order` names every role of the newest saved version once, and nothing else**: one left out,
///   named twice or not among them is refused, and nothing is written. The roles are numbered 1, 2, 3…
///   in that order. A row the launch holds for a role no longer saved loses its number.
/// - **Turned on, the roles are numbered as the launch orders them** where no order is given, so every
///   role it holds a row for has a number. Turned off, the numbers stay, so turning it on again finds
///   the order it left.
/// - **No run under way is stopped**: what is written takes hold the next time a seat is filled.
///
/// Answers the ranking as it now stands, beside the definition's. A value the launch already holds is
/// not written again. Refused for a launch that has ended.
pub fn launch_priority_set(
    tx: &WriteTx<'_>,
    launch_id: i64,
    on: Option<bool>,
    order: Option<&[i64]>,
) -> Result<LaunchRanking> {
    let before = launch_under_way(tx.conn(), launch_id, "the ranking of the roles")?;
    let automation = read::automation(tx.conn(), before.automation_id)?
        .ok_or_else(|| not_found("automation", before.automation_id))?;
    let (pic, _) = definition(tx.conn(), &automation, ReadsFrom::Saved)?;
    let ranked = match order {
        Some(ids) => checked_launch_order(&pic, &automation, ids)?,
        None => ranking_of(tx.conn(), &before, &pic)?.launch.order,
    };
    let on = on.unwrap_or(before.prioritized);
    if on != before.prioritized {
        let after = AutomationLaunch { prioritized: on, updated_at: Timestamp::now(), ..before.clone() };
        crate::ops::emit_update(tx, record::automation_launch(&before), record::automation_launch(&after))?;
    }
    if order.is_some() || on {
        for (n, role_id) in (1u32..).zip(&ranked) {
            let role = pic.roles().iter().find(|r| r.id == *role_id).ok_or_else(|| not_found("role", *role_id))?;
            launch_role_write(tx, &before, role, |row| row.priority = Some(n))?;
        }
        let now = Timestamp::now();
        for row in read::automation_launch_roles(tx.conn(), launch_id)? {
            if row.priority.is_none() || ranked.contains(&row.role_id) {
                continue;
            }
            let after = AutomationLaunchRole { priority: None, updated_at: now, ..row.clone() };
            crate::ops::emit_update(tx, record::automation_launch_role(&row), record::automation_launch_role(&after))?;
        }
    }
    launch_ranking(tx.conn(), launch_id)
}

/// **The order `role_ids` names**, checked to name every role of `pic` once and nothing else, as the
/// definition's ranking is written ([`crate::ops::automation::priority_order_set`]).
fn checked_launch_order(pic: &Picture, automation: &Automation, role_ids: &[i64]) -> Result<Vec<i64>> {
    let mut left: Vec<&AutomationRole> = pic.roles().iter().collect();
    for &id in role_ids {
        let Some(at) = left.iter().position(|r| r.id == id) else {
            return Err(Error::invalid(format!(
                "role '{id}' is named twice, or is not a role of automation '{}' as it was last saved — name \
                 each of its roles once",
                automation.name
            )));
        };
        left.remove(at);
    }
    if let Some(left_out) = left.first() {
        return Err(Error::invalid(format!(
            "role '{}' of automation '{}' is left out — name each of its roles once",
            left_out.name, automation.name
        )));
    }
    Ok(role_ids.to_vec())
}

/// **Put the ranking of this launch's roles back at its definition's** — whether it is on, and the order,
/// as the newest saved version of its automation gives them ([`launch_priority_set`]), and refused where
/// that is.
pub fn launch_priority_reset(tx: &WriteTx<'_>, launch_id: i64) -> Result<LaunchRanking> {
    let defined = launch_ranking(tx.conn(), launch_id)?.defined;
    launch_priority_set(tx, launch_id, Some(defined.on), Some(&defined.order))
}

/// **A launch that has not ended** — what its run limit, or the ranking of its roles, is changed on;
/// `what` names which, for the refusal. A launch that does not exist is not_found (`AMB-D-986`).
fn launch_under_way(conn: &Connection, launch_id: i64, what: &str) -> Result<AutomationLaunch> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    if launch.status == AutomationLaunchStatus::Ended {
        return Err(Error::invalid(format!(
            "launch '{launch_id}' has ended — {what} is changed on a launch under way, and the next one \
             copies the definition"
        )));
    }
    Ok(launch)
}

/// **A launch not ended, and one role of the newest saved version of its automation** — what changing a
/// headcount on the launch, or stopping the role taking tasks, is asked of. A launch or a role that
/// does not exist is not_found (`AMB-D-986`).
pub(crate) fn launch_role(
    conn: &Connection,
    launch_id: i64,
    role_id: i64,
) -> Result<(AutomationLaunch, AutomationRole)> {
    let launch = read::automation_launch(conn, launch_id)?.ok_or_else(|| not_found("launch", launch_id))?;
    if launch.status == AutomationLaunchStatus::Ended {
        return Err(Error::invalid(format!(
            "launch '{launch_id}' has ended — how many are in a role is changed on a launch under way, and \
             the next one copies the definition"
        )));
    }
    let automation =
        read::automation(conn, launch.automation_id)?.ok_or_else(|| not_found("automation", launch.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    if let Some(role) = pic.roles().iter().find(|r| r.id == role_id).cloned() {
        return Ok((launch, role));
    }
    // A role id that names no role at all is not_found (`AMB-D-986`); one that names a role, just not
    // one of this automation as it was last saved, is refused as invalid.
    if read::automation_role(conn, role_id)?.is_none() {
        return Err(not_found("role", role_id));
    }
    Err(Error::invalid(format!(
        "role '{role_id}' is not one of automation '{}' as it was last saved",
        automation.name
    )))
}

/// **Whether a run's seat is one still to go** — the headcount of its role lowered on the launch below
/// the runs under way in it ([`Seats::to_let_go`]). Asked as the run comes to the step that takes its
/// next task: such a run ends there without taking one
/// ([`crate::ops::automation_step::Opened::LetGo`]), so the seats go in the order their runs finish a
/// task and no task under way is stopped.
pub(crate) fn over_headcount(conn: &Connection, run: &AutomationRun) -> Result<bool> {
    let automation =
        read::automation(conn, run.automation_id)?.ok_or_else(|| not_found("automation", run.automation_id))?;
    let seats = seats(conn, &automation)?;
    Ok(seats.iter().any(|s| s.under_way.contains(&run.id) && s.to_let_go() > 0))
}

/// **Whether a run sits in a role stopped taking tasks** for the launch standing ([`Seats::held`]). Asked
/// as the run comes to the step that takes its next task: such a run ends there without taking one, as
/// a seat still to go does ([`crate::ops::automation_step::Opened::LetGo`]), so no task under way is
/// stopped. Its seat stays empty while the role is stopped, and is filled again once it is taken up
/// ([`top_up`]).
pub(crate) fn role_held(conn: &Connection, run: &AutomationRun) -> Result<bool> {
    let automation =
        read::automation(conn, run.automation_id)?.ok_or_else(|| not_found("automation", run.automation_id))?;
    let seats = seats(conn, &automation)?;
    Ok(seats.iter().any(|s| s.under_way.contains(&run.id) && s.held))
}

/// **Whether a run is one still to go past the most that go at once** — the limit lowered on the launch
/// below the runs of the automation under way ([`RunTotal::to_let_go`]). Asked as the run comes to the
/// step that takes its next task, as a seat still to go is ([`over_headcount`]): such a run ends there
/// without taking one ([`crate::ops::automation_step::Opened::LetGo`]). **Which runs go** is whichever
/// come to their next task first, of any role, so no task under way is stopped; each one gone counts
/// one fewer under way, so no more go than were past the limit. Nothing is recorded of it: a limit
/// raised again before then leaves the rest in their seats.
pub(crate) fn over_run_limit(conn: &Connection, run: &AutomationRun) -> Result<bool> {
    let automation =
        read::automation(conn, run.automation_id)?.ok_or_else(|| not_found("automation", run.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    let total = run_total(conn, automation.id, &pic)?;
    Ok(total.under_way.contains(&run.id) && total.to_let_go() > 0)
}

/// **Whether a run gives its seat back for another role's work** (`AMB-D-1145`) — the automation at the
/// most runs that go at once, and another role with work waiting in a free seat of it: a task of its own
/// to take where its round starts, or a pending start of a role started by a trigger ([`with_a_task`], as
/// [`tops_up`] finds one). Where the launch ranks its roles ([`ranked`], `AMB-D-1267`), only a role above
/// the run's own counts: with work waiting only below it, or nowhere, the run keeps its seat and takes
/// its next. Asked as the run comes to where its round starts, once it has finished a round: such a run
/// ends there without starting another ([`crate::ops::automation_step::Opened::LetGo`]), so the seat goes
/// to whatever goes next ([`top_up`]) instead of the run keeping it round after round. A run that has taken
/// no task and holds no pending start yet keeps its seat, and so does a run in the seats of no role,
/// there being no other role to give it to. Nothing is recorded of it: work taken by
/// another run before then leaves the run in its seat.
pub(crate) fn yields_at_run_limit(conn: &Connection, run: &AutomationRun) -> Result<bool> {
    let Some(role_id) = run.role_id else { return Ok(false) };
    if read::automation_run_task_last(conn, run.id)?.is_none()
        && read::automation_pending_starts_taken_by(conn, run.id)?.is_empty()
    {
        return Ok(false);
    }
    let automation =
        read::automation(conn, run.automation_id)?.ok_or_else(|| not_found("automation", run.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    let total = run_total(conn, automation.id, &pic)?;
    if !total.under_way.contains(&run.id) || total.at_limit().is_none() {
        return Ok(false);
    }
    let seats = seats_of(conn, automation.id, &pic)?;
    let ranked = ranked(conn, automation.id, &pic)?;
    let above = |other: Option<i64>| match &ranked {
        Some(order) => {
            let place = |id: i64| order.iter().position(|&r| r == id).unwrap_or(usize::MAX);
            other.is_some_and(|other| place(other) < place(role_id))
        }
        None => other != Some(role_id),
    };
    let others: Vec<&Seats> = seats.iter().filter(|s| above(s.role_id) && s.free()).collect();
    Ok(with_a_task(conn, automation.project_id, &pic, ranked.as_deref(), &others)?.is_some())
}

/// **Whether the seats of a trigger's role leave it room to start** ([`room_of`]) — `under_way` being the
/// runs `running` or `paused` in them, and `max` how many there are. Only an `idle` asks: it starts once
/// none of them is taken, and with no seat at all, never — no run would sit there. An `every`, a `tasks`
/// or a `script` starts whatever the seats: they make the run wait, not the start (`AMB-D-1260`).
fn has_room(when: &crate::model::TriggerWhen, under_way: usize, max: u32) -> bool {
    match when {
        crate::model::TriggerWhen::Idle => under_way == 0 && max > 0,
        crate::model::TriggerWhen::Every { .. }
        | crate::model::TriggerWhen::Tasks
        | crate::model::TriggerWhen::Script => true,
    }
}

/// **The seats of a trigger's role, as they stand** ([`room_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Room {
    /// The runs `running` or `paused` in them.
    under_way: usize,
    /// How many seats there are.
    max: u32,
    /// The role is stopped taking tasks for the launch standing ([`Seats::held`]).
    held: bool,
}

/// **The seats of a trigger's role** ([`Room`]) — those of `role`, the role it is aimed at
/// (`AMB-D-1123`, [`trigger_role`]). Where no role names where its round starts, the one set of seats
/// of the automation ([`seats_of`]); where `role` names none while others do, no seat.
fn room_of(seats: &[Seats], role: Option<i64>) -> Room {
    let (under_way, max, held) = seats
        .iter()
        .find(|s| s.role_id.is_some() && s.role_id == role)
        .or_else(|| seats.iter().find(|s| s.role_id.is_none()))
        .map_or((0, 0, false), |s| (s.under_way.len(), s.headcount, s.held));
    Room { under_way, max, held }
}

/// **A pending start `trigger` wrote that is left** (`AMB-D-1262`) — waiting, held by a round under way,
/// or waiting for the task a failed round was filed as — for an `idle`, a `tasks` or a `script`, which
/// look again at the same state each minute: one written on each look would pile up while the run
/// waits. `None` for an `every`, which starts anew each time it comes round, and where none is left.
fn pending_left(conn: &Connection, trigger: &crate::model::AutomationTrigger) -> Result<Option<i64>> {
    if matches!(trigger.when, crate::model::TriggerWhen::Every { .. }) {
        return Ok(None);
    }
    Ok(read::automation_pending_start_ids_of_trigger(conn, trigger.id)?.first().copied())
}

/// **The role a trigger is aimed at** — its own, or the first of `pic` where it names none, as
/// [`file_handed`] files a task under it.
fn trigger_role(pic: &Picture, trigger: &crate::model::AutomationTrigger) -> Option<i64> {
    trigger.role_id.or_else(|| pic.roles().first().map(|r| r.id))
}

/// **The tasks a trigger's condition counts, as they stand now** ([`crate::model::TriggerCondition`]):
/// how many of the automation's tasks match it, and the count it files a task below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ConditionCount {
    /// The tasks of the automation's project that match its filter — and, where it names a role, are
    /// worked under that role.
    pub matched: usize,
    /// It files a task only while `matched` is below this.
    pub below: u32,
}

impl ConditionCount {
    /// Whether the condition lets the trigger file a task: fewer than `below` match.
    pub fn holds(&self) -> bool {
        self.matched < self.below as usize
    }
}

/// **Why a trigger does not start now** ([`TriggerCheck::held`]) — the first of these, in this order,
/// that holds it back. None of them is written down anywhere: a time a trigger decides no leaves
/// nothing ([`fire`]). Only a look under the triggers held keeps that a trigger would have started but
/// for them ([`note_met_while_held`]). The seats of its role and the most runs that go at once are not
/// among them but for an `idle`'s seats: they make the run wait, not the start (`AMB-D-1260`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerHeld {
    /// It is not enabled.
    Disabled,
    /// Its automation starts no run: it is archived, stopped, or kept for export only.
    NotStartable,
    /// Nobody has saved its automation, so it starts nothing ([`triggers_due`]). Only the list of the
    /// triggers says so ([`trigger_list`]): [`trigger_check`] is refused for it.
    NeverSaved,
    /// The triggers are held (`AMB-D-1275`, [`crate::model::AutomationTriggerHold`]) — those of every
    /// project where `all_projects`, or those of its automation's project — until `until`, or until
    /// somebody resumes them where it is `None`.
    TriggersHeld { all_projects: bool, until: Option<Timestamp> },
    /// The automation's launch standing is paused.
    Paused,
    /// Its role is stopped taking tasks for the launch standing ([`Seats::held`]): what it starts would
    /// have no seat to be taken in.
    RoleHeld,
    /// A pending start it wrote, `pending_start_id`, is left (`AMB-D-1262`, [`pending_left`]) — waiting,
    /// taken by a round under way, or waiting for the task a failed round was filed as: an `idle`, a
    /// `tasks` or a `script` writes no other until it is gone. An `every` is never held so.
    PendingLeft { pending_start_id: i64 },
    /// Its condition does not hold: as many tasks as it says, or more, match.
    Condition,
    /// It is not asked again before `next_at` — a minute after it was written or last started, or for
    /// an `every`, its minutes after that or after its script last said no.
    NotYet { next_at: Timestamp },
    /// An `idle` waits until no seat of its role is taken ([`has_room`]): `under_way` is the runs in
    /// them, and `max` how many seats there are.
    NoRoom { under_way: usize, max: u32 },
}

/// **The first thing that holds `trigger` back at `now`** ([`TriggerHeld`]), or `None` where nothing
/// does — `hold` being the hold of the triggers in force for its automation's project
/// ([`trigger_hold_in_force`]), `room` being its role's seats ([`room_of`]), `paused` whether its launch
/// standing is paused, and `left` a pending start it wrote that is left ([`pending_left`]). Neither a free
/// seat nor the run limit is asked, but an `idle`'s seats: what it starts waits for room (`AMB-D-1260`).
/// Its condition is weighed only where it is handed counted: `None` leaves it out, for a reader that
/// counts the tasks only once nothing cheaper has said no.
#[allow(clippy::too_many_arguments)]
fn held(
    automation: &Automation,
    hold: Option<&AutomationTriggerHold>,
    trigger: &crate::model::AutomationTrigger,
    room: Room,
    paused: bool,
    left: Option<i64>,
    condition: Option<&ConditionCount>,
    now: Timestamp,
) -> Option<TriggerHeld> {
    if !trigger.enabled {
        Some(TriggerHeld::Disabled)
    } else if automation.archived || automation.stopped || automation.export_only {
        Some(TriggerHeld::NotStartable)
    } else if let Some(hold) = hold.filter(|hold| hold.holds_at(now)) {
        Some(TriggerHeld::TriggersHeld { all_projects: hold.project_id.is_none(), until: hold.until })
    } else if paused {
        Some(TriggerHeld::Paused)
    } else if room.held {
        Some(TriggerHeld::RoleHeld)
    } else if let Some(pending_start_id) = left {
        Some(TriggerHeld::PendingLeft { pending_start_id })
    } else if condition.is_some_and(|condition| !condition.holds()) {
        Some(TriggerHeld::Condition)
    } else if now < trigger.next_at {
        Some(TriggerHeld::NotYet { next_at: trigger.next_at })
    } else if !has_room(&trigger.when, room.under_way, room.max) {
        Some(TriggerHeld::NoRoom { under_way: room.under_way, max: room.max })
    } else {
        None
    }
}

/// **Count the tasks a trigger's condition looks at** (`project_id` being its automation's) — `None`
/// where it has no condition.
fn condition_count(
    conn: &Connection,
    project_id: i64,
    trigger: &crate::model::AutomationTrigger,
) -> Result<Option<ConditionCount>> {
    let Some(condition) = &trigger.condition else { return Ok(None) };
    let roles: Vec<i64> = condition.role_id.into_iter().collect();
    let matched = crate::query::count(conn, crate::reach::Reach::binding(project_id), &condition.filter, &roles)?;
    Ok(Some(ConditionCount { matched, below: condition.below }))
}

/// **Count the tasks a condition not yet written would look at** — `condition` as a person setting up
/// a trigger of `automation_id` has it typed, before it is saved: how many of the automation's
/// project's tasks match its filter and, where it names a role, are worked under it. What is refused
/// is what writing it refuses ([`crate::ops::automation::trigger_add`]): a role of another automation,
/// and a filter that does not read or names a `project:`. It writes nothing.
pub fn condition_count_of(
    conn: &Connection,
    automation_id: i64,
    condition: &crate::model::TriggerCondition,
) -> Result<ConditionCount> {
    let automation = read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    if let Some(role_id) = condition.role_id {
        let role = read::automation_role(conn, role_id)?.ok_or_else(|| not_found("role", role_id))?;
        if role.automation_id != automation.id {
            return Err(Error::invalid(format!(
                "role '{role_id}' belongs to another automation, so this one's trigger cannot count the tasks \
                 worked under it"
            )));
        }
    }
    let filter = condition.filter.trim();
    if crate::query::Filter::parse(filter, crate::time::today())?.project_ref.is_some() {
        return Err(Error::invalid(
            "a trigger's condition counts the tasks of its own automation's project, so it names no `project:`",
        ));
    }
    let roles: Vec<i64> = condition.role_id.into_iter().collect();
    let matched = crate::query::count(conn, crate::reach::Reach::binding(automation.project_id), filter, &roles)?;
    Ok(ConditionCount { matched, below: condition.below })
}

/// **Whether a trigger would file a task now, and what holds it back** ([`trigger_check`]) — what a
/// person setting one up reads beside it: how many tasks its condition counts, and why it waits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TriggerCheck {
    pub trigger_id: i64,
    /// The tasks its condition counts now — `None` where it has no condition.
    pub condition: Option<ConditionCount>,
    /// What holds it back now — `None` where nothing does, and it would start on the next look, its
    /// programs saying so where it has any.
    pub held: Option<TriggerHeld>,
    /// Whether it runs programs before it files one ([`TriggerScripts::of`]) — which this does not run.
    pub runs_programs: bool,
    /// Whether it files a task when it fires ([`files_a_task`]), so what it hands on needs a title.
    pub files_a_task: bool,
}

/// **Ask one trigger whether it would start at `now`, writing nothing** — every part [`fire`] asks but
/// its programs and its key: whether it is enabled, whether its automation starts a run, whether the
/// triggers are held for every project or for its automation's, whether the launch standing is paused,
/// whether its role is stopped, whether a pending start it wrote is left, how many tasks its condition
/// counts, whether it is due, and, for an `idle`, whether a seat of its role is taken. Its programs may
/// run for hours, so they are left to [`trigger_try`].
pub fn trigger_check(conn: &Connection, trigger_id: i64, now: Timestamp) -> Result<TriggerCheck> {
    let trigger = read::automation_trigger(conn, trigger_id)?.ok_or_else(|| not_found("automation trigger", trigger_id))?;
    let automation =
        read::automation(conn, trigger.automation_id)?.ok_or_else(|| not_found("automation", trigger.automation_id))?;
    let (pic, _) = definition(conn, &automation, ReadsFrom::Saved)?;
    let room = room_of(&seats_of(conn, automation.id, &pic)?, trigger_role(&pic, &trigger));
    let paused = launch_paused(conn, automation.id)?;
    let left = pending_left(conn, &trigger)?;
    let condition = condition_count(conn, automation.project_id, &trigger)?;
    let hold = trigger_hold_in_force(conn, Some(automation.project_id), now)?;
    Ok(TriggerCheck {
        trigger_id,
        held: held(&automation, hold.as_ref(), &trigger, room, paused, left, condition.as_ref(), now),
        condition,
        runs_programs: TriggerScripts::of(&trigger).is_some(),
        files_a_task: files_a_task(&pic, &trigger),
    })
}

/// **The triggers as a list draws them, read at once** ([`trigger_list`], `AMB-D-1275`) — one row a
/// trigger, on or off, what holds the triggers of every project and of each project listed, and the
/// count of them as a whole, by project and by automation — the ones met while the triggers are held
/// among them ([`TriggerTally::met_while_held`]) — so the CLI and every screen that shows the triggers
/// read the same answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TriggerList {
    /// Each trigger, by project, then by automation, then in the order its automation's are written in
    /// — each in the order of projects and of automations.
    pub rows: Vec<TriggerListRow>,
    /// **The hold of every project's triggers in force** ([`AutomationTriggerHold`]) — `None` where none
    /// holds now.
    pub all_projects_hold: Option<AutomationTriggerHold>,
    /// Each project with a trigger listed, in the order of `rows` — and the project asked for, with its
    /// hold, even where it carries none.
    pub projects: Vec<TriggerListProject>,
    /// Each automation with a trigger listed, in the order of `rows`.
    pub automations: Vec<TriggerListAutomation>,
    /// The count of every row.
    pub tally: TriggerTally,
}

/// **One project of a [`TriggerList`]**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TriggerListProject {
    pub project_id: i64,
    pub project_name: String,
    /// **The hold of this project's own triggers in force** — `None` where none holds now. The hold of
    /// every project is [`TriggerList::all_projects_hold`].
    pub hold: Option<AutomationTriggerHold>,
    /// The count of its rows.
    pub tally: TriggerTally,
}

/// **One automation of a [`TriggerList`]**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TriggerListAutomation {
    pub automation_id: i64,
    pub project_id: i64,
    /// The count of its rows.
    pub tally: TriggerTally,
}

/// **How the triggers of a [`TriggerList`] stand, counted** — as a whole, for one project or for one
/// automation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TriggerTally {
    /// The triggers switched on ([`crate::model::AutomationTrigger::enabled`]), whatever holds them back.
    pub on: usize,
    /// Those of them held back by their launch paused ([`TriggerHeld::Paused`]).
    pub paused: usize,
    /// The triggers switched off.
    pub off: usize,
    /// **The next time one starts** — the soonest `next_at` of the triggers switched
    /// on that start on time ([`crate::model::AutomationTrigger::starts_on_time`], `AMB-D-1276`) and are
    /// held back by nothing but their time. `None` where there is none.
    pub next_start_at: Option<Timestamp>,
    /// The pending starts waiting, every row's [`TriggerListRow::pending`] added up.
    pub pending: usize,
    /// **The triggers met while the triggers are held** (`AMB-D-1275`) — the rows that are
    /// [`TriggerListRow::met_while_held`]: those that start once when the hold ends. A trigger counts once
    /// however many times its time came under the hold.
    pub met_while_held: usize,
}

impl TriggerTally {
    fn count(&mut self, row: &TriggerListRow) {
        if row.trigger.enabled {
            self.on += 1;
        } else {
            self.off += 1;
        }
        if row.held == Some(TriggerHeld::Paused) {
            self.paused += 1;
        }
        if let Some(at) = row.next_start_at() {
            self.next_start_at = Some(self.next_start_at.map_or(at, |soonest| soonest.min(at)));
        }
        self.pending += row.pending;
        if row.met_while_held {
            self.met_while_held += 1;
        }
    }
}

/// **One trigger as a list draws it** ([`TriggerList::rows`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TriggerListRow {
    pub project_id: i64,
    pub project_name: String,
    pub automation_id: i64,
    pub automation_name: String,
    /// **The role it is aimed at** — its own, or the automation's first where it names none
    /// ([`trigger_role`]). `None` where the automation has no role.
    pub role_id: Option<i64>,
    /// That role's name. `None` where there is no role.
    pub role_name: Option<String>,
    /// The trigger as it is written: its name, whether it is switched on, its `when`, its condition and
    /// its script, its `next_at`, and the last time it was to start and could not
    /// ([`crate::model::AutomationTrigger::last_refused`]).
    pub trigger: crate::model::AutomationTrigger,
    /// **Whether it starts at its `next_at`** ([`crate::model::AutomationTrigger::starts_on_time`],
    /// `AMB-D-1276`): where it does, `next_at` is when it next starts; where it does not, only when its
    /// condition is next looked at.
    pub starts_on_time: bool,
    /// **What holds it back now** ([`TriggerHeld`]) — `None` where nothing does. Its condition is counted
    /// only once nothing cheaper holds it back, and one that does not read is taken as holding nothing.
    pub held: Option<TriggerHeld>,
    /// The tasks its condition counts, where it has one and was counted — `None` otherwise.
    pub condition: Option<ConditionCount>,
    /// **The pending starts it wrote that wait to be taken** — none taken by a round. 0 for one that
    /// files a task.
    pub pending: usize,
    /// **What it started waits for the run limit** (`AMB-D-1145`): a pending start it wrote waits and its
    /// role has a free seat, but the launch standing, running, has as many runs under way as it lets go
    /// at once.
    pub at_run_limit: bool,
    /// The most runs of its automation that go at once — the launch standing's, or the newest saved
    /// version's where none stands. `None` for no limit.
    pub run_limit: Option<u32>,
    /// **Whether a look found it met while the hold of the triggers in force for its project holds**
    /// ([`crate::model::AutomationTrigger::met_while`], `AMB-D-1275`) — and it is still switched on with
    /// its time come, so it starts once when the hold ends. `false` where no hold holds it.
    pub met_while_held: bool,
}

impl TriggerListRow {
    /// When it next starts, where that is known ahead: switched on, starting on time, and held back by
    /// nothing but its time.
    fn next_start_at(&self) -> Option<Timestamp> {
        let free = matches!(self.held, None | Some(TriggerHeld::NotYet { .. }));
        (self.trigger.enabled && self.starts_on_time && free).then_some(self.trigger.next_at)
    }
}

/// **Every trigger as a list draws it, at `now`** ([`TriggerList`], `AMB-D-1275`) — those of every
/// project where `project_id` is `None`, of that project alone otherwise (`AMB-D-1277`). Switched off
/// ones are listed too, and so are those of an automation stopped or kept for export only; those of an
/// archived one are not. Each row says what holds it back as [`trigger_check`] does, but for its
/// condition, counted only once nothing cheaper holds it back; one of an automation nobody has saved is
/// held back by that ([`TriggerHeld::NeverSaved`]). It writes nothing.
pub fn trigger_list(conn: &Connection, project_id: Option<i64>, now: Timestamp) -> Result<TriggerList> {
    let holds = read::automation_trigger_holds(conn)?;
    let mut automations = read::automations_with_triggers(conn, project_id)?;
    let mut projects = BTreeMap::new();
    for automation in &automations {
        if let std::collections::btree_map::Entry::Vacant(slot) = projects.entry(automation.project_id) {
            let project = read::project(conn, automation.project_id)?
                .ok_or_else(|| not_found("project", automation.project_id))?;
            slot.insert(project);
        }
    }
    automations.sort_by_cached_key(|a| {
        (projects[&a.project_id].order_key.clone(), a.project_id, a.order_key.clone(), a.id)
    });

    let mut list = TriggerList {
        rows: Vec::new(),
        all_projects_hold: hold_in_force(&holds, None, now).cloned(),
        projects: Vec::new(),
        automations: Vec::new(),
        tally: TriggerTally::default(),
    };
    for automation in &automations {
        let project = &projects[&automation.project_id];
        // One nobody has saved starts nothing; its draft names its roles.
        let (pic, saved) = match newest_saved(conn, automation)? {
            Some((pic, _)) => (pic, true),
            None => (Picture::read(conn, automation)?, false),
        };
        let seats = seats_of(conn, automation.id, &pic)?;
        let paused = launch_paused(conn, automation.id)?;
        let standing = read::automation_launch_standing(conn, automation.id)?;
        let total = run_total(conn, automation.id, &pic)?;
        let at_limit = standing.as_ref().is_some_and(|l| l.status == AutomationLaunchStatus::Running)
            && total.at_limit().is_some();
        let hold = hold_in_force(&holds, Some(automation.project_id), now);
        if list.projects.last().is_none_or(|p| p.project_id != project.id) {
            list.projects.push(TriggerListProject {
                project_id: project.id,
                project_name: project.name.clone(),
                hold: holds.iter().find(|h| h.project_id == Some(project.id) && h.holds_at(now)).cloned(),
                tally: TriggerTally::default(),
            });
        }
        let mut tally = TriggerTally::default();
        for trigger in &automation.triggers {
            let role_id = trigger_role(&pic, trigger);
            let role_name = match role_id {
                Some(id) => match pic.roles().iter().find(|r| r.id == id) {
                    Some(role) => Some(role.name.clone()),
                    None => read::automation_role(conn, id)?.map(|role| role.name),
                },
                None => None,
            };
            let room = room_of(&seats, role_id);
            let pending = waiting_starts_of(conn, trigger)?;
            let (held, condition) = if !saved {
                let held = match held(automation, hold, trigger, room, paused, None, None, now) {
                    Some(TriggerHeld::Disabled) => TriggerHeld::Disabled,
                    Some(TriggerHeld::NotStartable) => TriggerHeld::NotStartable,
                    _ => TriggerHeld::NeverSaved,
                };
                (Some(held), None)
            } else {
                let left = pending_left(conn, trigger)?;
                let held_by =
                    |condition: Option<&ConditionCount>| held(automation, hold, trigger, room, paused, left, condition, now);
                match held_by(None) {
                    None | Some(TriggerHeld::NotYet { .. } | TriggerHeld::NoRoom { .. }) => {
                        let condition = condition_count(conn, automation.project_id, trigger).ok().flatten();
                        (held_by(condition.as_ref()), condition)
                    }
                    other => (other, None),
                }
            };
            let row = TriggerListRow {
                project_id: project.id,
                project_name: project.name.clone(),
                automation_id: automation.id,
                automation_name: automation.name.clone(),
                role_id,
                role_name,
                trigger: trigger.clone(),
                starts_on_time: trigger.starts_on_time(),
                held,
                condition,
                pending,
                at_run_limit: at_limit && pending > 0 && !room.held && room.under_way < room.max as usize,
                run_limit: total.limit,
                met_while_held: hold
                    .is_some_and(|hold| trigger.enabled && trigger.next_at <= now && trigger.met_while(hold)),
            };
            tally.count(&row);
            if let Some(p) = list.projects.last_mut() {
                p.tally.count(&row);
            }
            list.tally.count(&row);
            list.rows.push(row);
        }
        list.automations.push(TriggerListAutomation { automation_id: automation.id, project_id: project.id, tally });
    }
    // The project asked for is listed with its hold even where it carries no trigger.
    if let Some(project_id) = project_id.filter(|_| list.projects.is_empty()) {
        let project = read::project(conn, project_id)?.ok_or_else(|| not_found("project", project_id))?;
        list.projects.push(TriggerListProject {
            project_id,
            project_name: project.name,
            hold: holds.iter().find(|h| h.project_id == Some(project_id) && h.holds_at(now)).cloned(),
            tally: TriggerTally::default(),
        });
    }
    Ok(list)
}

/// **The pending starts `trigger` wrote that wait to be taken** — taken by no round, whether or not one
/// waits for the task a failed round was filed as.
fn waiting_starts_of(conn: &Connection, trigger: &crate::model::AutomationTrigger) -> Result<usize> {
    let mut waiting = 0;
    for id in read::automation_pending_start_ids_of_trigger(conn, trigger.id)? {
        if read::automation_pending_start(conn, id)?.is_some_and(|pending| pending.run_id.is_none()) {
            waiting += 1;
        }
    }
    Ok(waiting)
}

/// **What a trigger's own parts said, tried now** ([`trigger_try`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerTried {
    /// Its condition does not hold, so nothing further was asked.
    Condition,
    /// The program it asks first said not to file one.
    ProgramSaidNo,
    /// It could say nothing that can be filed — a program said neither, the file could not be read, a
    /// file it hands on is not there, or it gives no title for the task it files — `why` in a sentence.
    SaidNothing { why: String },
    /// It would fire handing on this — and, where it files a task, file one saying this: the
    /// title, the notes, the data as JSON (`None` for none), the key (never where it files a task,
    /// `AMB-D-1142`), and the names the files it hands on would be attached by, in order.
    Files { title: String, notes: String, data: Option<String>, key: Option<String>, files: Vec<String> },
}

/// **Try a trigger, filing nothing** — its condition as `check` counted it ([`trigger_check`]), then
/// the program it asks first, then what it would hand on: what is written on it, what its file says
/// read now ([`task_from_file`]), or what its program writes ([`ask_trigger`]) — nothing where a file it
/// hands on is not there (`AMB-D-1135`), or where it files a task and gives no title ([`untitled`]).
/// It answers whether the trigger's own parts would file a task now, and with what, leaving out what
/// holds it back from outside them (`check.held`, which the caller reads beside it), so a trigger
/// written a moment ago can be tried before it is first due. Its programs run as a look runs them, stopped at their timeout
/// or once `stop` answers `true`, so it is run outside any write; it writes nothing to the store.
pub fn trigger_try(
    trigger: &crate::model::AutomationTrigger,
    check: &TriggerCheck,
    stop: impl FnMut() -> bool,
) -> TriggerTried {
    tried(trigger, check.condition, check.files_a_task, stop)
}

/// **A trigger not yet written, ready to be tried** ([`trigger_draft`]): the trigger as it would be
/// written, and the tasks its condition counts now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerDraft {
    pub trigger: crate::model::AutomationTrigger,
    /// The tasks its condition counts now — `None` where it has no condition.
    pub condition: Option<ConditionCount>,
    /// Whether it files a task when it fires ([`files_a_task`]).
    pub files_a_task: bool,
}

/// **Make ready to try a trigger as a person has it typed, before it is saved** — `new` as it would be
/// written on automation `automation_id` ([`crate::ops::automation::trigger_drafted`]), refused where
/// writing it would be, and its condition counted now. It reads the store and writes nothing; the
/// trying itself ([`TriggerDraft::try_now`]) runs its programs and so is left to the caller, outside
/// any read or write.
///
/// Whether it files a task is read off the newest saved version, and off the draft of an automation
/// nobody has saved: trying starts no run, so it is not refused as a launch is ([`definition`]).
pub fn trigger_draft(
    conn: &Connection,
    automation_id: i64,
    new: crate::ops::automation::NewTrigger,
) -> Result<TriggerDraft> {
    let trigger = crate::ops::automation::trigger_drafted(conn, automation_id, new)?;
    let automation = read::automation(conn, automation_id)?.ok_or_else(|| not_found("automation", automation_id))?;
    let condition = condition_count(conn, automation.project_id, &trigger)?;
    let pic = match newest_saved(conn, &automation)? {
        Some((pic, _)) => pic,
        None => Picture::read(conn, &automation)?,
    };
    let files_a_task = files_a_task(&pic, &trigger);
    Ok(TriggerDraft { trigger, condition, files_a_task })
}

impl TriggerDraft {
    /// **Try the trigger as it was typed, filing nothing** — as [`trigger_try`] tries a written one: its
    /// condition as counted when it was made ready, then the program it asks first, then what the task
    /// would say. Its programs run stopped at their timeout or once `stop` answers `true`.
    pub fn try_now(&self, stop: impl FnMut() -> bool) -> TriggerTried {
        tried(&self.trigger, self.condition, self.files_a_task, stop)
    }
}

/// What a trigger's own parts say, its condition counted as `condition` ([`trigger_try`]), a blank title
/// saying nothing where it `files_a_task`.
fn tried(
    trigger: &crate::model::AutomationTrigger,
    condition: Option<ConditionCount>,
    files_a_task: bool,
    stop: impl FnMut() -> bool,
) -> TriggerTried {
    if condition.is_some_and(|condition| !condition.holds()) {
        return TriggerTried::Condition;
    }
    let said = match TriggerScripts::of(trigger) {
        None => None,
        Some(scripts) => match ask_trigger(&scripts, stop) {
            Ok(Some(said)) => Some(said),
            Ok(None) => return TriggerTried::ProgramSaidNo,
            Err(unanswered) => return TriggerTried::SaidNothing { why: unanswered.why },
        },
    };
    // What a program hands on is its own: the files it left are named, not read from paths.
    let (said, left) = match &trigger.task {
        crate::model::TriggerTask::Fixed { title, notes, data, files, key } => (
            TriggerSaid {
                title: title.clone(),
                notes: notes.clone(),
                data: data.clone(),
                files: files.clone(),
                key: key.clone(),
            },
            Vec::new(),
        ),
        crate::model::TriggerTask::File { path } => match task_from_file(path) {
            Ok(said) => (said, Vec::new()),
            Err(why) => return TriggerTried::SaidNothing { why },
        },
        crate::model::TriggerTask::Script { .. } | crate::model::TriggerTask::Asked => {
            match said.as_ref().and_then(|said| said.handed(&trigger.task)) {
                Some(wrote) => (
                    TriggerSaid {
                        title: wrote.title.clone(),
                        notes: wrote.notes.clone(),
                        data: wrote.data.clone(),
                        files: Vec::new(),
                        key: wrote.key.clone(),
                    },
                    wrote.files.iter().map(|(name, _)| name.clone()).collect(),
                ),
                None => return TriggerTried::SaidNothing { why: "the program wrote nothing to hand on".into() },
            }
        }
    };
    if let Some(why) = said.files.iter().find_map(|path| trigger_file_there(path).err()) {
        return TriggerTried::SaidNothing { why: why.to_string() };
    }
    if files_a_task && said.title.trim().is_empty() {
        return TriggerTried::SaidNothing { why: untitled(&trigger.task).to_string() };
    }
    let files = said.files.iter().map(|path| attached_name(path)).chain(left).collect();
    TriggerTried::Files {
        title: said.title,
        notes: said.notes,
        data: said.data,
        key: said.key.filter(|_| !files_a_task),
        files,
    }
}

/// The version of the `output.json` a trigger's program writes in which it hands on a title, notes, data,
/// a key and the files it leaves in `out/` ([`ask_script`], [`write_script`]). Version 1 is still read as
/// it always was.
pub const TRIGGER_OUTPUT_VERSION: u64 = 2;

/// **The programs a trigger runs outside any write** ([`TriggersDue::ask`]): the one it asks whether
/// to file a task ([`crate::model::AutomationTrigger::script`]), and the one that writes what the task
/// says ([`crate::model::TriggerTask::Script`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerScripts {
    pub ask: Option<StepScript>,
    pub write: Option<StepScript>,
}

impl TriggerScripts {
    /// The programs `trigger` runs — `None` where it runs none.
    pub fn of(trigger: &crate::model::AutomationTrigger) -> Option<Self> {
        let scripts = TriggerScripts { ask: trigger.script.clone(), write: trigger.task.script().cloned() };
        (scripts.ask.is_some() || scripts.write.is_some()).then_some(scripts)
    }
}

/// **What a trigger's program wrote to hand on** ([`ask_script`], [`write_script`], `AMB-D-1133`) — the
/// title and notes (blank for none), the data as JSON text of at most [`MAX_TRIGGER_DATA_BYTES`], the
/// key (`AMB-D-1137`), and the files it left in `out/` beside `output.json`, by name, in name order.
/// A program that answers in version 1 writes only a title and notes, or nothing at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptWrote {
    pub title: String,
    pub notes: String,
    pub data: Option<String>,
    pub key: Option<String>,
    pub files: Vec<(String, Vec<u8>)>,
}

/// **What a trigger's programs said** ([`ask_trigger`]) — that it is to fire, and handed to
/// [`fire`] with the programs that said so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptsSaid {
    /// The programs that were run, as they stood when they were.
    pub scripts: TriggerScripts,
    /// What the program the trigger asks first wrote beside its say to start ([`ask_script`]) — empty
    /// where it answered in version 1, `None` where the trigger asks none.
    pub asked: Option<ScriptWrote>,
    /// What the program that writes the task wrote ([`write_script`]) — `None` where there is none.
    pub wrote: Option<ScriptWrote>,
}

impl ScriptsSaid {
    /// **What it hands on for `task`** — what the program that writes the task wrote for a
    /// [`crate::model::TriggerTask::Script`], what the program asked first wrote for a
    /// [`crate::model::TriggerTask::Asked`], and nothing for the others, which hand on what is written on
    /// the trigger or read from its file.
    pub fn handed(&self, task: &crate::model::TriggerTask) -> Option<&ScriptWrote> {
        match task {
            crate::model::TriggerTask::Script { .. } => self.wrote.as_ref(),
            crate::model::TriggerTask::Asked => self.asked.as_ref(),
            crate::model::TriggerTask::Fixed { .. } | crate::model::TriggerTask::File { .. } => None,
        }
    }
}

/// **Why a trigger's program gave no answer** ([`ask_trigger`]), and the end of what it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unanswered {
    /// Why, in a sentence.
    pub why: String,
    /// The end of what it printed to stdout and stderr, at most [`UNANSWERED_TAIL_BYTES`] of it — `None`
    /// where it printed nothing but blanks, or was never heard from.
    pub output_tail: Option<String>,
}

/// How much of the end of what a trigger's program printed is kept where it gave no answer, in bytes.
/// Less than a step's ([`automation_script::TAIL_BYTES`]): it stands on the trigger's own row, which is
/// written again each time the program fails.
pub const UNANSWERED_TAIL_BYTES: usize = 4 * 1024;

impl Unanswered {
    /// `why`, with the end of what its program `printed`.
    fn printing(why: String, printed: &str) -> Self {
        let printed = printed.trim_end();
        let over = printed.len().saturating_sub(UNANSWERED_TAIL_BYTES);
        let tail = automation_script::whole_from_the_front(&printed.as_bytes()[over..]);
        Unanswered { why, output_tail: (!tail.trim().is_empty()).then_some(tail) }
    }
}

/// **Run a trigger's programs** — first the one that asks whether to file a task ([`ask_script`]),
/// then the one that writes what it says ([`write_script`]), each stopped at its timeout or once
/// `stop` answers `true`. `Ok(None)` is the first saying no, which leaves the second unrun, and is
/// handed to [`said_no`]. Like
/// [`ask_script`], it writes nothing to the store and may run for hours, so it is run outside any
/// write, and what it said is handed to [`fire`]. `Err` is why one of them said nothing, with
/// the end of what that one printed; the trigger files nothing then.
pub fn ask_trigger(
    scripts: &TriggerScripts,
    mut stop: impl FnMut() -> bool,
) -> std::result::Result<Option<ScriptsSaid>, Unanswered> {
    let asked = match &scripts.ask {
        None => None,
        Some(script) => match ask_script(script, &mut stop)? {
            None => return Ok(None),
            Some(asked) => Some(asked),
        },
    };
    let wrote = scripts.write.as_ref().map(|script| write_script(script, &mut stop)).transpose()?;
    Ok(Some(ScriptsSaid { scripts: scripts.clone(), asked, wrote }))
}

/// **Ask a trigger's script whether to fire** — run it once ([`automation_script::run`]), with
/// no inputs, stopping it at its timeout or once `stop` answers `true`, and read its answer. It writes
/// nothing to the store and may run for hours, so it is run outside any write, and what it said is
/// handed to [`fire`].
///
/// It answers in `output.json` (`AMB-D-1133`): `{"version":2,"start":true}` to start one and
/// `"start":false` not to, with what it hands on written beside it — `"title"`, `"notes"`, `"data"` (any
/// JSON, at most [`MAX_TRIGGER_DATA_BYTES`] written out) and `"key"`, each optional — and the files it
/// leaves in `out/`, which a [`crate::model::TriggerTask::Asked`] hands on. Version 1 is read as it
/// always was: `{"version":1,"file":true}` starts one handing on nothing, `"file":false` does not. `Some`
/// is to start one, with what it wrote; `None` not to. Never in its exit code, which says only whether it
/// ran to the end (`AMB-D-1016`): a script that fell over is not taken for one that said no. `Err` is why
/// it said neither, with the end of what it printed: it could not be started, ran out of time, was
/// stopped, ended other than with 0, or left no `output.json` or one not in either shape. The trigger
/// starts nothing then either.
pub fn ask_script(
    script: &StepScript,
    stop: impl FnMut() -> bool,
) -> std::result::Result<Option<ScriptWrote>, Unanswered> {
    let ran = automation_script::run(script, &[], stop);
    script_said(script, &ran.ended).map_err(|why| Unanswered::printing(why, &ran.output_tail))
}

/// **Have the program of a [`crate::model::TriggerTask::Script`] write what the trigger hands on** — run
/// as [`ask_script`] runs a trigger's own script, with no inputs, and answered the same way, in
/// `output.json` alone: `{"version":2,"title":"…","notes":"…","data":{…},"key":"…"}`, each part
/// optional, with the files it leaves in `out/` (`AMB-D-1133`). Whether a blank title will do is the
/// trigger's to say ([`fire`]): a run started by a trigger needs none, a task filed does. Version 1 is
/// read as it always was, `{"version":1,"title":"…","notes":"…"}` with the notes left out where there are
/// none and the title never blank. `Err` is why it wrote nothing that can be handed on, with the
/// end of what it printed.
pub fn write_script(
    script: &StepScript,
    stop: impl FnMut() -> bool,
) -> std::result::Result<ScriptWrote, Unanswered> {
    let ran = automation_script::run(script, &[], stop);
    script_wrote(script, &ran.ended).map_err(|why| Unanswered::printing(why, &ran.output_tail))
}

/// What a trigger's script said, from how its run `ended` ([`ask_script`]).
fn script_said(
    script: &StepScript,
    ended: &automation_script::Ended,
) -> std::result::Result<Option<ScriptWrote>, String> {
    let (output, files) = script_output(script, ended)?;
    let unshaped = |what: &str| {
        format!(
            "output.json is not in the shape {{\"version\":2,\"start\":true|false,…}} or \
             {{\"version\":1,\"file\":true|false}}: {what}"
        )
    };
    let (say, hands_on) = match output.get("version").and_then(|v| v.as_u64()) {
        Some(1) => ("file", false),
        Some(TRIGGER_OUTPUT_VERSION) => ("start", true),
        _ => return Err(unshaped("\"version\" is not 1 or 2")),
    };
    let starts = output
        .get(say)
        .and_then(|v| v.as_bool())
        .ok_or_else(|| unshaped(&format!("\"{say}\" is not true or false")))?;
    match (starts, hands_on) {
        (false, _) => Ok(None),
        (true, false) => Ok(Some(ScriptWrote::default())),
        (true, true) => written(output, files).map(Some).map_err(|what| unshaped(&what)),
    }
}

/// What the program of a trigger's task wrote, from how its run `ended` ([`write_script`]).
fn script_wrote(script: &StepScript, ended: &automation_script::Ended) -> std::result::Result<ScriptWrote, String> {
    let (output, files) = script_output(script, ended)?;
    match output.get("version").and_then(|v| v.as_u64()) {
        Some(TRIGGER_OUTPUT_VERSION) => written(output, files).map_err(|what| {
            format!("output.json is not in the shape {{\"version\":2,\"title\":\"…\",\"notes\":\"…\",…}}: {what}")
        }),
        Some(1) => {
            let unshaped = |what: &str| {
                format!("output.json is not in the shape {{\"version\":1,\"title\":\"…\",\"notes\":\"…\"}}: {what}")
            };
            let wrote = written(output, &[]).map_err(|what| unshaped(&what))?;
            if wrote.title.is_empty() {
                return Err(unshaped("\"title\" is blank"));
            }
            Ok(ScriptWrote { data: None, key: None, ..wrote })
        }
        _ => Err("output.json is not in the shape {\"version\":2,\"title\":\"…\",\"notes\":\"…\",…}: \"version\" is \
                  not 1 or 2"
            .to_string()),
    }
}

/// **What a program's `output.json` hands on** (`AMB-D-1133`) — its `"title"` (trimmed), `"notes"`,
/// `"data"` and `"key"` (trimmed), each left out or `null` for none, and the `files` it left beside it.
/// `Err` is which part is not in its shape: a title, notes or key that is not a string, or data over
/// [`MAX_TRIGGER_DATA_BYTES`] written out.
fn written(output: &serde_json::Value, files: &[(String, Vec<u8>)]) -> std::result::Result<ScriptWrote, String> {
    let text = |name: &str| match output.get(name) {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(text) => text.as_str().map(str::to_string).ok_or_else(|| format!("\"{name}\" is not a string")),
    };
    let data = match output.get("data") {
        None | Some(serde_json::Value::Null) => None,
        Some(data) => {
            let data = serde_json::to_string(data).expect("a JSON value serializes");
            if data.len() > MAX_TRIGGER_DATA_BYTES {
                return Err(format!(
                    "\"data\" is {} bytes, over the limit of {MAX_TRIGGER_DATA_BYTES}",
                    data.len()
                ));
            }
            Some(data)
        }
    };
    let key = text("key")?.trim().to_string();
    Ok(ScriptWrote {
        title: text("title")?.trim().to_string(),
        notes: text("notes")?,
        data,
        key: (!key.is_empty()).then_some(key),
        files: files.to_vec(),
    })
}

/// The `output.json` a trigger's program wrote, and the files (name and bytes) it left in `out/`.
type ProgramOutput<'a> = (&'a serde_json::Value, &'a [(String, Vec<u8>)]);

/// The `output.json` a trigger's program wrote and the files it left beside it, from how its run
/// `ended` — or why there is none.
fn script_output<'a>(
    script: &StepScript,
    ended: &'a automation_script::Ended,
) -> std::result::Result<ProgramOutput<'a>, String> {
    use automation_script::Ended;
    match ended {
        Ended::NotStarted(why) => Err(format!("the program could not be started: {why}")),
        Ended::TimedOut => Err(format!(
            "the program was still running after {} minutes, and was stopped",
            script.timeout_minutes
        )),
        Ended::Stopped => Err("the program was stopped before it ended".to_string()),
        Ended::Failed(status) => Err(match status.code() {
            Some(code) => format!("the program ended with exit code {code}"),
            None => format!("the program ended without an exit code ({status})"),
        }),
        Ended::NoOutput => Err("the program ended with exit code 0 and wrote no output.json".to_string()),
        Ended::NotJson(why) => Err(format!("output.json is not JSON: {why}")),
        Ended::Wrote { output, files } => Ok((output, files.as_slice())),
    }
}

/// **A file a trigger hands on, taken in before the write that starts the run** — read from its path
/// ([`read_trigger_files`]) or left in `out/` by its program ([`take_in_program_files`]) — its bytes
/// already in the blob store, so [`fire`] attaches it to the run it starts
/// ([`crate::model::AttachmentTarget::AutomationRun`]), and to the task it files where it files one
/// ([`crate::model::AttachmentTarget::Task`], `AMB-D-1136`), without reading anything itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerFileRead {
    /// The full path it was read from, as the trigger names it — `None` for one its program left.
    pub path: Option<String>,
    /// The name it is attached by: the last part of its path, or the name its program gave it.
    pub filename: String,
    /// Its type, from its name, where its name says one.
    pub mime: Option<String>,
    /// Its bytes, as put in the blob store.
    pub blob: crate::blob::BlobRef,
}

/// **The files a trigger hands on by their paths** — the paths written on a
/// [`crate::model::TriggerTask::Fixed`], the ones its file names for a [`crate::model::TriggerTask::File`]
/// as `from_file` read it ([`read_trigger_file`]) — none where that was read for another path — and none
/// for a program. What a program leaves in `out/` is handed on by [`ScriptsSaid::handed`].
pub fn trigger_files<'a>(task: &'a crate::model::TriggerTask, from_file: Option<&'a TriggerFileSaid>) -> &'a [String] {
    match task {
        crate::model::TriggerTask::Fixed { files, .. } => files,
        crate::model::TriggerTask::File { path } => {
            from_file.filter(|read| read.path == *path).map_or(&[][..], |read| read.said.files.as_slice())
        }
        crate::model::TriggerTask::Script { .. } | crate::model::TriggerTask::Asked => &[],
    }
}

/// The name a file a trigger hands on is attached by: the last part of its path.
fn attached_name(path: &str) -> String {
    std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("attachment").to_string()
}

/// **Take in the files a trigger's program left in `out/`** ([`ScriptWrote::files`]), as a script step's
/// are taken in: each held to the per-file limit of an attachment (`limits`) and put in `blobs` — run
/// outside any write and handed to [`fire`], beside the files read from their paths. `Err` is why one
/// could not be, in a sentence that names it; the trigger starts nothing then (`AMB-D-1135`). Bytes put
/// in the store for a time that starts nothing are left unreferenced, and the sweep collects them.
pub fn take_in_program_files(
    files: &[(String, Vec<u8>)],
    limits: &crate::blob::CapacityPolicy,
    blobs: &crate::blob::BlobStore,
) -> Result<Vec<TriggerFileRead>> {
    files
        .iter()
        .map(|(name, bytes)| {
            let mime = crate::blob::mime_from_filename(name);
            limits.check_per_file(mime, u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
            let blob = blobs
                .ingest_bytes(bytes)
                .map_err(|e| Error::invalid(format!("the file '{name}' the program left could not be kept: {e}")))?;
            Ok(TriggerFileRead { path: None, filename: name.clone(), mime: mime.map(str::to_string), blob })
        })
        .collect()
}

/// **Read the files a trigger hands on, as they stand now** (`AMB-D-1134`), each held to the per-file
/// limit of an attachment (`limits`) and put in `blobs` — run outside any write, as the trigger's
/// programs are, and handed to [`fire`]. `Err` is why one could not be read, in a sentence that names
/// it: one not there (`AMB-D-1135`), not a regular file, over its limit, or not readable. The trigger
/// starts nothing then. Bytes put in the store for a time that starts nothing are left unreferenced, and
/// the sweep collects them.
pub fn read_trigger_files(
    paths: &[String],
    limits: &crate::blob::CapacityPolicy,
    blobs: &crate::blob::BlobStore,
) -> Result<Vec<TriggerFileRead>> {
    paths
        .iter()
        .map(|path| {
            let at = std::path::Path::new(path);
            let meta = trigger_file_there(path)?;
            let filename = attached_name(path);
            let mime = crate::blob::mime_from_filename(&filename);
            limits.check_per_file(mime, meta.len())?;
            let blob = blobs.ingest_path(at).map_err(|e| unreadable(path, &e))?;
            Ok(TriggerFileRead { path: Some(path.clone()), filename, mime: mime.map(str::to_string), blob })
        })
        .collect()
}

/// **Whether a file a trigger hands on is there to be read** — its metadata where it is a regular file
/// at `path`, and otherwise why not, in a sentence that names it ([`read_trigger_files`], [`tried`]).
fn trigger_file_there(path: &str) -> Result<std::fs::Metadata> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Error::Invalid(
            Msg::new(format!("the file '{path}' is not there"))
                .coded(ErrorCode::InvalidTriggerFileMissing)
                .with("path", path),
        ),
        _ => unreadable(path, &e),
    })?;
    if !meta.is_file() {
        return Err(Error::Invalid(
            Msg::new(format!("'{path}' is not a regular file"))
                .coded(ErrorCode::InvalidTriggerFileNotRegular)
                .with("path", path),
        ));
    }
    Ok(meta)
}

/// **Why a file a trigger reads or hands on could not be read**, in a sentence that names it.
fn unreadable(path: &str, e: &dyn std::fmt::Display) -> Error {
    Error::Invalid(
        Msg::new(format!("the file '{path}' could not be read: {e}"))
            .coded(ErrorCode::InvalidTriggerFileUnreadable)
            .with("path", path),
    )
}

/// **What a trigger hands on, as it said it this time** — the title, notes, data as JSON, the full
/// paths of the files and the key, from its file ([`task_from_file`]). The title may be blank; whether
/// that starts anything is for where the trigger is aimed ([`untitled`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerSaid {
    pub title: String,
    pub notes: String,
    /// JSON of at most [`crate::model::MAX_TRIGGER_DATA_BYTES`], `None` for none.
    pub data: Option<String>,
    /// The files it hands on, by their full paths — read only when it fires ([`read_trigger_files`]).
    pub files: Vec<String>,
    /// The key, trimmed, `None` for none — matched only where the trigger writes a pending start of a
    /// role started by a trigger ([`fire`], `AMB-D-1137`, `AMB-D-1262`).
    pub key: Option<String>,
}

/// **What the file of a [`crate::model::TriggerTask::File`] said, read outside the write that fires the
/// trigger** ([`read_trigger_file`]) and handed to [`fire`] — with the path it was read from, so what was
/// read for a trigger rewritten since writes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerFileSaid {
    pub path: String,
    pub said: TriggerSaid,
}

/// **Read the file a trigger's task is read from, as it stands now** (`AMB-D-1134`) — `None` for a task
/// not read from a file. Run outside any write, as [`read_trigger_files`] is, and handed to [`fire`].
/// `Err` is why it says nothing ([`task_from_file`]) — one not there named by its own code
/// (`AMB-D-1135`); the trigger starts nothing then.
pub fn read_trigger_file(task: &crate::model::TriggerTask) -> Result<Option<TriggerFileSaid>> {
    match task {
        crate::model::TriggerTask::File { path } => {
            trigger_file_there(path)?;
            Ok(Some(TriggerFileSaid { path: path.clone(), said: task_from_file(path).map_err(Error::invalid)? }))
        }
        crate::model::TriggerTask::Fixed { .. }
        | crate::model::TriggerTask::Script { .. }
        | crate::model::TriggerTask::Asked => Ok(None),
    }
}

/// The `version` the JSON of a trigger's file may name: 2, the shape that hands on data and files.
const TRIGGER_FILE_VERSION: u64 = 2;

/// **Read what a [`crate::model::TriggerTask::File`] says** (`AMB-D-1133`) — the file at `path`, as it
/// stands now. A file that is a JSON object says it in
/// `{"version":2,"title":"…","notes":"…","data":{…},"files":["/full/path",…],"key":"…"}`, every key left
/// out where it has none and `version` too; any other key is passed over. Any other file says it in
/// lines: its first line that is not blank is the title, and what follows it the notes, blank lines
/// around them left out, with no key. A blank file says nothing but is no error, as a trigger aimed at
/// a role started by a trigger needs no title ([`untitled`]). The data is held to
/// [`crate::model::MAX_TRIGGER_DATA_BYTES`] and the files to full paths, as they are where written on the
/// trigger; the files are not read here. `Err` is why it says nothing that can be handed on: the file is
/// not there (`AMB-D-1135`), cannot be read as UTF-8 text, or is JSON not in that shape.
pub fn task_from_file(path: &str) -> std::result::Result<TriggerSaid, String> {
    trigger_file_there(path).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("the file '{path}' could not be read: {e}"))?;
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(said)) => said_in_json(path, &said),
        _ => Ok(said_in_lines(&text)),
    }
}

/// What a trigger's file says in JSON ([`task_from_file`]).
fn said_in_json(
    path: &str,
    said: &serde_json::Map<String, serde_json::Value>,
) -> std::result::Result<TriggerSaid, String> {
    use serde_json::Value;
    let unshaped = |what: &str| format!("the file '{path}' is JSON, but {what}");
    let given = |key: &str| said.get(key).filter(|v| !v.is_null());
    if given("version").is_some_and(|v| v.as_u64() != Some(TRIGGER_FILE_VERSION)) {
        return Err(unshaped("\"version\" is not 2"));
    }
    let text = |key: &str| match given(key) {
        None => Ok(String::new()),
        Some(v) => v.as_str().map(str::to_string).ok_or_else(|| unshaped(&format!("\"{key}\" is not a string"))),
    };
    let data = match given("data") {
        None => None,
        Some(data) => crate::ops::automation::checked_trigger_data(&data.to_string()).map_err(|e| unshaped(&e.to_string()))?,
    };
    let files = match given("files") {
        None => Vec::new(),
        Some(Value::Array(files)) => {
            let files = files.iter().map(|f| f.as_str().map(str::to_string)).collect::<Option<Vec<_>>>();
            let files = files.ok_or_else(|| unshaped("\"files\" is not a list of paths"))?;
            crate::ops::automation::checked_trigger_files(files).map_err(|e| unshaped(&e.to_string()))?
        }
        Some(_) => return Err(unshaped("\"files\" is not a list of paths")),
    };
    Ok(TriggerSaid {
        title: text("title")?.trim().to_string(),
        notes: text("notes")?,
        data,
        files,
        key: crate::ops::automation::checked_trigger_key(&text("key")?),
    })
}

/// What a trigger's file says in lines ([`task_from_file`]): the first line that is not blank is the
/// title, the rest the notes.
fn said_in_lines(text: &str) -> TriggerSaid {
    let text = text.trim_start();
    let (title, mut notes) = text.split_once('\n').unwrap_or((text, ""));
    // Blank lines before the notes are left out whole, so notes that open indented keep their indent.
    while let Some((line, rest)) = notes.split_once('\n') {
        if !line.trim().is_empty() {
            break;
        }
        notes = rest;
    }
    TriggerSaid {
        title: title.trim().to_string(),
        notes: notes.trim_end().to_string(),
        data: None,
        files: Vec::new(),
        key: None,
    }
}

/// **Why a trigger that files a task starts nothing with a blank title** (`AMB-D-1133`) — one aimed at a
/// role started by a task, or at no role, files a task, and the task needs one ([`fire`], [`tried`]).
fn untitled(task: &crate::model::TriggerTask) -> Error {
    let why = "a trigger aimed at a role started by a task, or at no role, files a task, and the task needs a title";
    Error::Invalid(match task {
        crate::model::TriggerTask::File { path } => Msg::new(format!("{why}, which the file '{path}' does not give"))
            .coded(ErrorCode::InvalidTriggerFileUntitled)
            .with("path", path),
        _ => Msg::new(why).coded(ErrorCode::InvalidTriggerUntitled),
    })
}

/// **Why a trigger whose programs gave no answer starts nothing** — `unanswered` is what [`ask_trigger`]
/// said, or that the answer was lost before it came. The end of what the program printed rides beside the
/// sentence's own values as `output_tail`, and is left out where there is none. Kept on the trigger
/// ([`refused`]) by whoever ran them.
pub fn unanswered(unanswered: &Unanswered) -> Error {
    let Unanswered { why, output_tail } = unanswered;
    let msg = Msg::new(format!("the trigger's script gave no answer: {why}"))
        .coded(ErrorCode::InvalidTriggerScriptUnanswered)
        .with("why", why);
    Error::Invalid(match output_tail {
        Some(tail) => msg.with("output_tail", tail),
        None => msg,
    })
}

/// **Whether `trigger` files a task when it fires** — aimed at no role, or at one not started by
/// a trigger on `pic` ([`started_by_trigger`]).
fn files_a_task(pic: &Picture, trigger: &crate::model::AutomationTrigger) -> bool {
    trigger.role_id.is_none_or(|role| !started_by_trigger(pic, Some(role)))
}

/// [`launch`], with the check's reasons about how a task is taken and held let through — a role
/// starting nowhere or somewhere that takes no task, the lines that leave a taken task open, and a
/// person's own action handing one on. For a test of how a run walks, opens, reports or stops, where the
/// picture's shape is not the subject, and for a test of the safety net a run carries for a line the
/// check missed (`AMB-D-967`).
///
/// A step of a person's own that hands on the task, standing where the run starts, is how those tests
/// draw a run coming to hold one without a built-in in front of it; the refusals of such a picture are
/// asked in this module's tests.
///
/// The draft is saved first ([`crate::ops::test_support::save_draft`]): a launch reads only a saved
/// version.
#[cfg(test)]
pub(crate) fn launch_past_the_task_checks(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
) -> Result<AutomationRun> {
    crate::ops::test_support::save_draft(tx, automation_id);
    launch_asking(tx, automation_id, by, &HandedAtLaunch::default(), Sit::Free, false, |unmet| {
        !past_the_task_checks(unmet)
    })?
    .run()
}

/// The reasons [`launch_past_the_task_checks`] lets through.
#[cfg(test)]
fn past_the_task_checks(unmet: &Unmet) -> bool {
    matches!(
        unmet,
        Unmet::RoleStartsNowhere { .. }
            | Unmet::RoleStartTakesNoTask { .. }
            | Unmet::RoleStartTakesTask { .. }
            | Unmet::TakeTaskOffStart { .. }
            | Unmet::NeedsTaskNotTaken { .. }
            | Unmet::LeavesTaskOpen { .. }
            | Unmet::HandsOnTaskTaken { .. }
    )
}

/// [`launch_past_the_task_checks`], with a setting that names what the project does not have let through
/// as well. For a test of what a built-in does when a run reaches such a setting: the check refuses it at
/// launch, and a run can still meet one, since what was there at launch can be gone by the time the run
/// gets to it (`AMB-D-987`).
#[cfg(test)]
pub(crate) fn launch_past_the_setting_checks(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
) -> Result<AutomationRun> {
    crate::ops::test_support::save_draft(tx, automation_id);
    launch_asking(tx, automation_id, by, &HandedAtLaunch::default(), Sit::Free, false, |unmet| {
        !past_the_task_checks(unmet)
            && !matches!(
                unmet,
                Unmet::CfgNotFound { .. } | Unmet::CfgValueClosed { .. } | Unmet::FolderUnchosen { .. }
            )
    })?
    .run()
}

/// **Which seats a launch may sit its run in** ([`launch_asking`]).
#[derive(Clone, Copy, Debug)]
enum Sit {
    /// A free seat of a role started by a task, or the seats of no role — a person's start and a launch
    /// handed a task. A role started by a trigger is left to its pending starts (`AMB-D-1127`,
    /// [`Sit::Waiting`]).
    Free,
    /// The free seat of this role, the one whose work waiting where its round starts goes next, as
    /// [`tops_up`] found it in the same transaction ([`with_a_task`]) — a task, or a pending start of a
    /// role started by a trigger. What [`top_up`] starts.
    Waiting(Option<i64>),
    /// This seat, free or not, joining no launch — a test run's ([`rehearsal_seats`]).
    Rehearsal(Option<i64>),
}

/// **Whether an automation may be launched now, as a launch asks it before anything is written** — not
/// archived, not stopped, not kept for export only, saved, its newest saved version passing the launch
/// check over what `counts` says counts ([`check_picture`]), and the workspace not closed where `by`
/// says so. Answers the automation, the picture of its newest saved version and that version's number.
/// What [`launch_asking`] asks first, and what a trigger asks before it files a task or writes a
/// pending start ([`fire`]), so a picture that could not be launched starts nothing.
fn launchable_now(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
    counts: impl Fn(&Unmet) -> bool,
) -> Result<(Automation, Picture, i64)> {
    let automation: Automation = read::automation(tx.conn(), automation_id)?
        .ok_or_else(|| not_found("automation", automation_id))?;
    if automation.archived {
        return Err(Error::Invalid(
            Msg::new(format!(
                "automation '{}' is archived — bring it back before launching it",
                automation.name
            ))
            .coded(ErrorCode::InvalidAutomationArchived)
            .with("automation", &automation.name),
        ));
    }
    if automation.stopped {
        return Err(Error::invalid(format!(
            "automation '{}' is stopped — start it again (`automation stop {} --off`) before launching it",
            automation.name, automation.id
        )));
    }
    // Refused as the check refuses it, before its version is read: it is not saved either, so one that
    // never was is not sent to save it.
    if automation.export_only {
        return Err(not_ready("launch", &automation.name, &[Unmet::ExportOnly]));
    }
    let (pic, version) = newest_saved(tx.conn(), &automation)?.ok_or_else(|| never_saved(&automation))?;
    let unmet: Vec<Unmet> = check_picture(tx.conn(), &automation, &pic, by.startable, by.models, by.default_agent)?
        .into_iter()
        .filter(|u| counts(u))
        .collect();
    if !unmet.is_empty() {
        return Err(not_ready("launch", &automation.name, &unmet));
    }
    // Only where somebody answered. A caller that cannot see the window says nothing rather than
    // `false`, and the run is made — a launch from a terminal is not a claim about what is on screen.
    if by.workspace_open == Some(false) {
        return Err(Error::Invalid(
            Msg::new(
                "the workspace is closed — a run draws its steps in its panes, so open it and launch again",
            )
            .coded(ErrorCode::InvalidAutomationWorkspaceClosed),
        ));
    }
    Ok((automation, pic, version))
}

/// [`launch`] of the newest saved version, refusing only over what `counts` says counts
/// ([`launchable_now`]) — and over the runs under way only where `sit` is not a test run's — and filing
/// what was `handed` as a task before the run is written ([`file_handed`]).
///
/// Where `may_wait`, seats that would each start their round waiting for a task with none to take
/// ([`waits_at_every_start`]) make no run, and the launch stands open for [`top_up`] to fill
/// ([`start`]). Asked last, once nothing refuses the launch: an automation that could not be launched
/// opens no launch to fill.
///
/// Unless `sit` is a test run's, the run sits in a free seat ([`seats`]) of the roles `sit` names — refused
/// where none has one, and where the automation already has as many runs under way as the most that go at
/// once (`AMB-D-1145`, [`RunTotal`]) — and joins the launch standing for the automation, or opens one
/// ([`join_launch`]); a paused launch is refused. A launch opened for seats that wait stands with no run, and
/// the run started in it once a task turns up ([`top_up`]) joins it. **The run sits in the seat of the role
/// the task handed was filed under** where that seat is free, so it takes that task. A test run sits in the
/// seat it names, free or not, and joins no launch. **It starts where the round of its seat's role starts**
/// ([`start_of`], `AMB-D-1123`). **The run points at the newest saved version** and keeps `by`'s default
/// agent beside it ([`AutomationRun::automation_version`], `AMB-D-1219`): nothing of the definition is
/// copied, the version being one nobody writes on again. An automation nobody has saved is refused
/// ([`definition`]).
fn launch_asking(
    tx: &WriteTx<'_>,
    automation_id: i64,
    by: &Launcher<'_>,
    handed: &HandedAtLaunch,
    sit: Sit,
    may_wait: bool,
    counts: impl Fn(&Unmet) -> bool,
) -> Result<Started> {
    let (automation, pic, version) = launchable_now(tx, automation_id, by, counts)?;
    // What was handed is filed before the room left is asked: a launch handed the wrong thing would not
    // go through with room to spare either, and what to fix is the person's to see first. A launch
    // refused after it takes the task with it, in the same transaction.
    let filed_under = file_handed(tx, &automation, &pic, by, handed)?.and_then(|filed| filed.role_id);
    // A test run sits in the seat it names, free or not.
    let limited = !matches!(sit, Sit::Rehearsal(_));
    let seats = seats_of(tx.conn(), automation_id, &pic)?;
    let may_sit: Vec<&Seats> = seats
        .iter()
        .filter(|s| match sit {
            Sit::Free => !started_by_trigger(&pic, s.role_id),
            Sit::Waiting(_) | Sit::Rehearsal(_) => true,
        })
        .collect();
    let open: Vec<&Seats> = may_sit.iter().copied().filter(|s| !limited || s.free()).collect();
    if may_sit.is_empty() {
        if may_wait {
            join_launch(tx, &automation, &pic, by.by)?;
            return Ok(Started::Waits(Box::new(automation)));
        }
        return Err(Error::invalid(format!(
            "automation '{}' has no seat to start this run in — a role started by a trigger is started only \
             for the pending starts a trigger aimed at it writes",
            automation.name
        )));
    }
    if open.is_empty() {
        let max: u32 = may_sit.iter().map(|s| s.headcount).sum();
        let mut runs: Vec<i64> = may_sit.iter().flat_map(|s| s.under_way.iter().copied()).collect();
        runs.sort_unstable();
        let runs = runs.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        return Err(Error::Invalid(
            Msg::new(format!(
                "automation '{}' already has {max} run(s) under way, every seat of its roles taken \
                 ({runs}) — wait for one to end before launching it again",
                automation.name
            ))
            .coded(ErrorCode::InvalidAutomationRunLimit)
            .with("automation", &automation.name)
            .with("max", max)
            .with("runs", runs),
        ));
    }
    // The most that go at once lies over the seats (`AMB-D-1145`): a free seat starts no run while the
    // automation is at it. A test run is not held to it, as it is not to the seats.
    let total = run_total(tx.conn(), automation_id, &pic)?;
    if let Some(max) = total.at_limit().filter(|_| limited) {
        let runs = total.under_way.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        return Err(Error::Invalid(
            Msg::new(format!(
                "automation '{}' already has {max} run(s) under way, the most it may have at once ({runs}) — \
                 wait for one to end before launching it again",
                automation.name
            ))
            .coded(ErrorCode::InvalidAutomationRunLimit)
            .with("automation", &automation.name)
            .with("max", max)
            .with("runs", runs),
        ));
    }
    // A test run is thrown away with its transaction, and belongs to no launch.
    let launch_id = match limited {
        true => Some(join_launch(tx, &automation, &pic, by.by)?.id),
        false => None,
    };
    if may_wait && waits_at_every_start(tx.conn(), automation.project_id, &pic, &open)? {
        return Ok(Started::Waits(Box::new(automation)));
    }
    let role_id = match (sit, filed_under.and_then(|role| open.iter().find(|s| s.role_id == Some(role)))) {
        (Sit::Rehearsal(role_id) | Sit::Waiting(role_id), _) => role_id,
        (Sit::Free, Some(s)) => s.role_id,
        (Sit::Free, None) => seat(tx.conn(), &automation, &pic, &open)?,
    };
    let now = Timestamp::now();
    let run = AutomationRun {
        id: read::next_id(tx.conn(), "automation_run")?,
        automation_id,
        project_id: automation.project_id,
        launch_id,
        status: AutomationRunStatus::Running,
        pause_requested: false,
        pause_before_next_task: false,
        pause_kind: None,
        stopped_reason: None,
        started_by_kind: by.by,
        started_at: Some(now),
        ended_at: None,
        acknowledged_at: None,
        handed_task: None,
        acknowledged_by_kind: None,
        stopped_detail: None,
        role_id,
        // What a trigger hands on is kept on the pending start it writes, and read from there by the round
        // that takes it (`AMB-D-1264`): none of it is the run's.
        start_trigger: None,
        start_title: None,
        start_notes: None,
        start_data: None,
        start_key: None,
        trigger_id: None,
        incident_task_id: None,
        automation_version: Some(version),
        default_agent: by.default_agent.map(str::to_string),
        created_at: now,
        updated_at: now,
    };
    emit_create(tx, record::automation_run(&run))?;
    Ok(Started::Run(Box::new(run)))
}

/// **What [`file_handed`] filed**: the task, and the role it was filed under.
#[derive(Clone, Copy, Debug)]
struct Filed {
    task_id: i64,
    role_id: Option<i64>,
}

/// **File what was handed over at launch as a task, before the run** ([`HandedAtLaunch`],
/// `AMB-D-1123`) — answering the task and the role it was filed under ([`Filed`]), or `None` where
/// nothing was handed for a task. A trigger aimed at a role started by a task files its task here too,
/// with no run after it ([`fire`]).
///
/// The task is filed in the automation's project, under the role handed — the automation's first role
/// where none was — and worked in the folder handed, or with none handed in the project's one linked
/// folder ([`crate::ops::automation_builtin_make::filing_folder`]). It is given to the AI, since it is
/// handed to the automation to be worked, and the built-in that takes a task looks for the AI's by
/// default. A classification handed by name is checked as the built-in that files a task checks it
/// ([`crate::ops::automation_builtin_make::launch_values`]); a trigger's, handed by value ids, is
/// carried, a value closed since included, after every axis the project requires is found given
/// ([`trigger_values`]). It takes the priority handed, its notes end with the data handed in a JSON code
/// block ([`notes_with_data`]), and the files handed are attached to it. A trigger's name goes on a line
/// in its timeline ([`crate::activity_log::event::task_filed_by_trigger`]). Its creation is finished
/// here, so it can be taken at once.
///
/// Refused where something was handed for a task with no title, and where no folder was handed and the
/// project has several linked (`AMB-D-1284`).
fn file_handed(
    tx: &WriteTx<'_>,
    automation: &Automation,
    pic: &Picture,
    by: &Launcher<'_>,
    handed: &HandedAtLaunch,
) -> Result<Option<Filed>> {
    if !handed.for_a_task() {
        return Ok(None);
    }
    let Some(title) = handed.title() else {
        return Err(Error::invalid(
            "a task handed over at launch needs a title — nothing can be filed without one",
        ));
    };
    let conn = tx.conn();
    let project_id = automation.project_id;
    let (values, carried) = match handed.trigger {
        Some(_) => (trigger_values(conn, project_id, &handed.values)?, true),
        None => {
            let named = crate::ops::automation_builtin_make::launch_values(conn, project_id, &handed.classification)?;
            (named, false)
        }
    };
    let role_id = handed.role_id.or_else(|| pic.roles().first().map(|r| r.id));
    let filed_by = match handed.trigger {
        Some(_) => ActorKind::Ai,
        None => by.by.unwrap_or(ActorKind::Ai),
    };
    let filed = crate::ops::task::add(
        tx,
        crate::ops::task::NewTask {
            title: title.to_string(),
            project_id: Some(project_id),
            due: None,
            start: None,
            priority: handed.priority,
            notes: notes_with_data(handed.notes().unwrap_or_default(), handed.data()),
            created_by_kind: Some(filed_by),
            at_binding_id: crate::ops::automation_builtin_make::filing_folder(conn, project_id, handed.at_binding_id)?,
            made_in: None,
            role_id,
            made_in_run_step_id: None,
        },
    )?;
    if let Some(trigger) = handed.trigger.as_deref() {
        crate::ops::task::record_filed_by_trigger(tx, &filed, trigger)?;
    }
    for (_, value) in values {
        match carried {
            true => crate::ops::dimension::carry_over(tx, filed.id, value)?,
            false => crate::ops::dimension::set(tx, filed.id, value)?,
        };
    }
    for file in &handed.files {
        crate::ops::attachment::add_blob(
            tx,
            crate::model::AttachmentTarget::Task,
            filed.id,
            &file.blob.hash,
            &file.filename,
            file.mime.as_deref(),
            i64::try_from(file.blob.size_bytes).unwrap_or(i64::MAX),
            filed_by,
        )?;
    }
    crate::ops::task::set_assignee(tx, filed.id, Some(ActorKind::Ai), filed_by)?;
    crate::ops::task::finish_creating(tx, filed.id, filed_by)?;
    Ok(Some(Filed { task_id: filed.id, role_id }))
}

/// **The classification a trigger files its task with** (`values`, value ids, checked when the trigger
/// was written) as (axis, value), with the time-axis value the task gets without anyone naming it.
/// Refused where a value is gone or is of another project's axis, or where an axis `project_id` requires
/// is left with no value ([`crate::ops::automation::trigger_axis_empty`]) — the first such axis named.
/// A closed value is not refused: it is the trigger's earlier choice.
fn trigger_values(conn: &Connection, project_id: i64, values: &[i64]) -> Result<Vec<(i64, i64)>> {
    let mut given: Vec<(i64, i64)> = Vec::new();
    for &value_id in values {
        let value = read::dimension_value(conn, value_id)?
            .ok_or_else(|| crate::ops::dimension::VALUE_NOUN.not_found(value_id.to_string()))?;
        let axis = read::dimension(conn, value.dimension_id)?
            .ok_or_else(|| crate::ops::dimension::NOUN.not_found(value.dimension_id.to_string()))?;
        crate::ops::guard_same_project(
            Some(project_id),
            Some(axis.project_id),
            "the classification of the task a trigger files",
        )?;
        given.push((axis.id, value_id));
    }
    if let Some(axis) = crate::ops::automation::trigger_axes_empty(conn, project_id, &given)?.into_iter().next() {
        return Err(crate::ops::automation::trigger_axis_empty(&axis));
    }
    let named: Vec<i64> = given.iter().map(|&(axis, _)| axis).collect();
    given.extend(crate::ops::task::time_axis_default(conn, project_id, crate::time::today(), &named)?);
    Ok(given)
}

/// **The notes of a task a trigger files, with the data it hands on at their end** (`AMB-D-1136`) — a
/// JSON code block after a blank line, or the block alone where there are no notes. Its fence is longer
/// than any run of backticks inside the data, so the data cannot close it. No data leaves the notes as
/// they are.
fn notes_with_data(notes: &str, data: Option<&str>) -> String {
    let Some(data) = data else { return notes.to_string() };
    let longest = data.split(|c: char| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let block = format!("{fence}json\n{data}\n{fence}");
    match notes.trim_end() {
        "" => block,
        notes => format!("{notes}\n\n{block}"),
    }
}

/// **Point a run paused before its next task at the automation's newest saved version** (`AMB-D-1015`,
/// `AMB-D-1219`), with `default_agent` as the default it reads it with from here on — answering the run
/// as it now stands and where the round of its seat's role starts on that version ([`entry_def`]), where
/// the run picks up.
///
/// The version is checked first, as a launch checks it ([`checked_saved`]): an archived automation, a
/// stopped one, or one [`check`] finds anything unmet in, is refused, and nothing is written. Only the run
/// row is written: the steps it ran before keep naming the version they ran on.
pub(crate) fn move_to_newest(
    tx: &WriteTx<'_>,
    run: &AutomationRun,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<(AutomationRun, AutomationRunDef)> {
    let version = checked_saved(tx.conn(), run, startable, models, default_agent)?;
    let run = point_at(tx, run, version, default_agent)?;
    let entry = entry_def(tx.conn(), run.id)?.ok_or_else(|| {
        Error::invalid(format!("run '{}' has no step to start at on version {version}", run.id))
    })?;
    Ok((run, entry))
}

/// **Point `run` at version `version`**, read with `default_agent` — the run row alone is written, and
/// only where either moves. What it answers is the run as it now stands.
fn point_at(tx: &WriteTx<'_>, run: &AutomationRun, version: i64, default_agent: Option<&str>) -> Result<AutomationRun> {
    if run.automation_version == Some(version) && run.default_agent.as_deref() == default_agent {
        return Ok(run.clone());
    }
    let mut moved = run.clone();
    moved.automation_version = Some(version);
    moved.default_agent = default_agent.map(str::to_string);
    moved.updated_at = Timestamp::now();
    crate::ops::emit_update(tx, record::automation_run(run), record::automation_run(&moved))?;
    Ok(moved)
}

/// **The automation's newest saved version, checked as a launch checks it** ([`launch_asking`]) — for a
/// run about to be pointed at it. An archived automation, a stopped one, or one [`check`] finds anything
/// unmet in, is refused, and so is one where the role the run is a seat of no longer starts its round
/// anywhere ([`start_of`]): the run would have nowhere to start.
fn checked_saved(
    conn: &Connection,
    run: &AutomationRun,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<i64> {
    let automation: Automation =
        read::automation(conn, run.automation_id)?.ok_or_else(|| not_found("automation", run.automation_id))?;
    if automation.archived {
        return Err(Error::Invalid(
            Msg::new(format!(
                "automation '{}' is archived — bring it back before picking up run '{}'",
                automation.name, run.id
            ))
            .coded(ErrorCode::InvalidAutomationArchived)
            .with("automation", &automation.name),
        ));
    }
    if automation.stopped {
        return Err(Error::invalid(format!(
            "automation '{}' is stopped, and picking up run '{}' would start a new round — start the \
             automation again (`automation stop {} --off`) first",
            automation.name, run.id, automation.id
        )));
    }
    let (pic, version) = newest_saved(conn, &automation)?.ok_or_else(|| never_saved(&automation))?;
    let unmet = check_picture(conn, &automation, &pic, startable, models, default_agent)?;
    if !unmet.is_empty() {
        return Err(not_ready("launch", &automation.name, &unmet));
    }
    if start_of(&pic, run.role_id).is_none() {
        return Err(Error::invalid(format!(
            "automation '{}' no longer says where the round of the role run '{}' sits in starts, so \
             the run has nowhere to start its next round",
            automation.name, run.id
        )));
    }
    Ok(version)
}

/// **What [`take_up_newer`] did to a run.**
#[derive(Clone, Debug)]
pub enum TakenUp {
    /// Nothing: the run is not standing where its round starts, or nothing newer than the version it
    /// points at has been saved.
    Same,
    /// The run was pointed at the newer version, and starts at this, where its round starts on that
    /// version. What was waiting to open the step of the old one is stale.
    Moved(Box<AutomationRunDef>),
    /// The newer version did not pass, so the run failed with
    /// [`AutomationStoppedReason::FailedCheck`]; this is the run as it ended.
    Failed(Box<AutomationRun>),
}

/// **Point a run standing where its round starts at a newer saved version, where the automation has been
/// saved since the one it points at** (`AMB-D-1015`, `AMB-D-1219`) — asked before that step is opened,
/// so a run starting its next round ([`goes_round`]), one a line brings back to where its round starts,
/// or one waiting there for a task to turn up, starts from the newest saved definition.
///
/// - **Standing where its round starts** is a `running` run with nothing under way whose next step is
///   where the round of its seat's role starts ([`next_def`], [`entry_def`]). Anywhere else the run may
///   be partway through a task, and is left alone.
/// - **Newer** is a saved version later than the one the run points at. A run pointing at none is older
///   than any saved version.
/// - **The newer version is checked as a launch checks it** ([`checked_saved`]). A refusal fails the
///   run, with what it did not pass kept on it ([`AutomationRun::stopped_detail`]), and the run keeps
///   pointing where it did. The run holds no task here, so there is nothing to hand back (`AMB-D-967`).
///
/// Only the run row is written ([`point_at`]): the steps it ran keep naming the version they ran on.
pub fn take_up_newer(
    tx: &WriteTx<'_>,
    run_id: i64,
    startable: Option<&[String]>,
    models: &ModelsHere,
    default_agent: Option<&str>,
) -> Result<TakenUp> {
    let run = read::automation_run(tx.conn(), run_id)?.ok_or_else(|| not_found("run", run_id))?;
    let Waiting::Step(standing) = next_def(tx.conn(), run_id)? else { return Ok(TakenUp::Same) };
    if entry_def(tx.conn(), run_id)?.is_none_or(|start| start.key() != standing.key()) {
        return Ok(TakenUp::Same);
    }
    let Some(saved) = read::automation_version_latest_number(tx.conn(), run.automation_id)? else {
        return Ok(TakenUp::Same);
    };
    if run.automation_version.is_some_and(|pointed| pointed >= saved) {
        return Ok(TakenUp::Same);
    }
    let refused = match checked_saved(tx.conn(), &run, startable, models, default_agent) {
        Ok(version) => {
            let moved = point_at(tx, &run, version, default_agent)?;
            let entry = entry_def(tx.conn(), moved.id)?.ok_or_else(|| {
                Error::invalid(format!("run '{}' has no step to start at on version {version}", moved.id))
            })?;
            return Ok(TakenUp::Moved(Box::new(entry)));
        }
        Err(refusal @ (Error::Invalid(_) | Error::NotReady(_))) => refusal.to_string(),
        Err(other) => return Err(other),
    };
    let mut detailed = run.clone();
    detailed.stopped_detail = Some(refused);
    crate::ops::emit_update(tx, record::automation_run(&run), record::automation_run(&detailed))?;
    let ended = crate::ops::automation_stop::ended(
        tx,
        detailed,
        crate::ops::automation_stop::Ending::Failed(AutomationStoppedReason::FailedCheck),
    )?;
    Ok(TakenUp::Failed(Box::new(ended.run)))
}

/// Build the body of the `not_ready` refusal: one refusal over a list of reasons whose length is only
/// known here. Each reason rides as a part rather than being folded into the sentence, because joining
/// them is punctuation and punctuation belongs to the language doing the reading — the same shape a
/// reservation's refusal takes ([`crate::ops::task`]). `doing` is what was refused — a launch, or a save
/// ([`crate::ops::automation::save`]), which asks the same check.
pub(crate) fn not_ready(doing: &str, name: &str, unmet: &[Unmet]) -> Error {
    refused_over(format!("cannot {doing} '{name}'"), ErrorCode::NotReadyAutomation, "automation", name, unmet)
}

/// The `not_ready` refusal of a save of an action ([`crate::ops::automation::action_save`]), over
/// [`check_action`]'s reasons. It names its own code: what was pressed is a save, not a launch.
pub(crate) fn not_ready_to_save_action(name: &str, unmet: &[Unmet]) -> Error {
    refused_over(format!("cannot save '{name}'"), ErrorCode::NotReadyActionSave, "action", name, unmet)
}

/// One `not_ready` refusal headed by `head`, named by `code` with `name` under `field`, over `unmet`.
fn refused_over(head: String, code: ErrorCode, field: &'static str, name: &str, unmet: &[Unmet]) -> Error {
    let sentence = format!("{head}: {}", unmet.iter().map(Unmet::say).collect::<Vec<_>>().join("; "));
    let msg = unmet
        .iter()
        .fold(Msg::new(sentence).coded(code).with(field, name), |msg, one| msg.part(one.msg()));
    Error::NotReady(msg)
}

/// **One step of one placement as a run reads it** — what [`assembled`] builds of each. It belongs to no
/// run and was never written, so `id` and `run_id` are 0 and `created_at` / `updated_at` the epoch
/// ([`Timestamp::default`]).
///
/// A placement is opened into **one step per step its action could open** ([`steps_opened_by`]), so the
/// run holds a single column of steps and never has to ask, while it moves, whether it is inside an
/// action. Each says which placement it was opened from, since one action placed twice gives two of
/// every step inside it and only `placement_id` tells them apart.
///
/// The ways out and the inputs are **the step's own**: they are what the agent is told it may leave by
/// and what it is handed, and the action's declarations are reached through the lines drawn across its
/// edge ([`onward`], [`wired_into`]). Each input carries the outputs wired into it, resolved here, so a
/// run hands a value along the wires of the version it points at (`AMB-D-961`). The files it is handed to
/// read, the MCP servers it is handed and where a file output's file is put back are the version's too, so writing on in the action
/// changes neither for a run already pointing at it. The settings are the placement's — the action's
/// declarations with this spot's answers written in. The agent and the model are `carried` — the step's
/// own choice at the placement, else its role's default, else Amenbo's ([`carrier`]).
///
/// **A step none of the three names an agent for is left out**, and `None` says so. The launch check
/// refuses a run that could open one ([`Unmet::AgentUnchosen`]), so the only such step left here stands
/// on a placement no run reaches. A built-in names nobody and has no prompt: Amenbo carries it out
/// itself (`AMB-D-964`). A script names nobody either: its program is what is started (`AMB-D-1016`).
fn step_def(
    conn: &Connection,
    automation_version: Option<i64>,
    pic: &Picture,
    placement: &AutomationPlacement,
    defs: &Defs,
    step: &AutomationStep,
    carried: Option<Carrier>,
) -> Result<Option<AutomationRunDef>> {
    let def = &defs[&placement.id];
    // A built-in is carried out by Amenbo and a script by its program, so nobody was chosen for either
    // and it names nobody.
    let (agent, model) = if step.builtin.is_some() || step.script.is_some() {
        (String::new(), None)
    } else {
        match carried {
            Some(carried) => (carried.agent, carried.model),
            None => return Ok(None),
        }
    };
    let mut exits = Vec::new();
    for exit in def.exits_of(AutomationOwner::Step, step.id) {
        let outs = def
            .outs_of(exit.id)
            .into_iter()
            .map(run_def_port)
            .collect();
        let (then, returns_to) = line_after(pic, placement, defs, step.id, exit.id);
        exits.push(RunDefExit { id: exit.id, name: exit.name.clone(), outs, then, returns_to });
    }
    let mut ins: Vec<RunDefIn> = Vec::new();
    for p in def.ports_of(AutomationPortOwner::Step, step.id, AutomationPortDirection::In) {
        let from = wired_into(pic, placement, defs, step.id, p.id);
        ins.push(RunDefIn { port: run_def_port(p), from });
    }
    let files: Vec<RunDefFile> = def
        .files_of(step.id)
        .into_iter()
        .map(|f| RunDefFile { id: f.id, name: f.name, path: f.path, room_path: f.room_path })
        .collect();
    let mcp: Vec<RunDefMcp> = def
        .mcp_of(step.id)
        .into_iter()
        .map(|m| RunDefMcp { id: m.id, name: m.name, command: m.command, args: m.args, tools: m.tools })
        .collect();
    // The version of the built-in the placed action was written from (`AMB-D-1000`) — the one whose ways
    // out were just read, and so the one its code is to behave as.
    let builtin_version = match &step.builtin {
        Some(_) => read::automation_action(conn, placement.action_id)?.and_then(|a| a.builtin_version),
        None => None,
    };
    let cfg: Vec<RunDefCfg> = answers(pic, placement, def).into_iter().map(run_def_cfg).collect();
    // The roles whose round starts here: those naming this placement, on its first step.
    let roles: Vec<i64> = match def.entry_step_id == Some(step.id) {
        true => pic.roles().iter().filter(|r| r.entry_placement_id == Some(placement.id)).map(|r| r.id).collect(),
        false => Vec::new(),
    };
    Ok(Some(AutomationRunDef {
        id: 0,
        run_id: 0,
        placement_id: Some(placement.id),
        action_id: Some(def.action_id),
        one_at_a_time: def.one_at_a_time,
        step_id: Some(step.id),
        name: step.name.clone(),
        prompt: step.builtin.is_none().then(|| step.prompt.clone()),
        builtin: step.builtin.clone(),
        builtin_version,
        automation_version,
        script: step.script.clone(),
        agent,
        model,
        interactive: step.interactive,
        work_dir_ref: step.work_dir_ref.clone(),
        report_to_task: step.report_to_task,
        // A step run in a clean room is handed none of what these switches hand, whatever they were
        // left at (`AMB-D-1229`): the run says so, for whoever reads the step back.
        show_history: step.show_history && !step.clean_room,
        show_notes: step.show_notes && !step.clean_room,
        show_decisions: step.show_decisions && !step.clean_room,
        show_comments: step.show_comments && !step.clean_room,
        // With the default already put in, so the step says what was expected even where a step names
        // nothing.
        expected_minutes: Some(step.expected_minutes.unwrap_or(DEFAULT_EXPECTED_MINUTES)),
        clean_room: step.clean_room,
        files: serde_json::to_string(&files).map_err(Error::from)?,
        mcp: serde_json::to_string(&mcp).map_err(Error::from)?,
        exits: serde_json::to_string(&exits).map_err(Error::from)?,
        ins: serde_json::to_string(&ins).map_err(Error::from)?,
        cfg: serde_json::to_string(&cfg).map_err(Error::from)?,
        roles: serde_json::to_string(&roles).map_err(Error::from)?,
        created_at: Timestamp::default(),
        updated_at: Timestamp::default(),
    }))
}

/// One port as a step's run definition holds it — with where a file output's file is put back and the
/// extension it is named with, as the version says.
fn run_def_port(p: AutomationPort) -> RunDefPort {
    RunDefPort {
        id: p.id,
        name: p.name,
        kind: p.kind,
        required: p.required,
        place_at: p.place_at,
        ext: p.ext,
        fills: p.fills,
        room_path: p.room_path,
        rewrites: p.rewrites,
    }
}

/// **The definition a run reads, assembled from the saved version it points at** (`AMB-D-1219`) — every
/// step of every placement of version `version` of the automation ([`step_def`]), for a run launched on
/// it with `default_agent` as Amenbo's own default ([`carrier`]). Only saved rows
/// are read: the version's picture ([`Picture::saved`]) and the version of the action each placement
/// stands on ([`ActionDef::placed`]), never the draft.
///
/// **The steps come in the order of the placements, and of each placement's steps**
/// ([`steps_opened_by`]). Where the run starts depends on the role the run is a seat of, which is not
/// part of what is assembled, so it is for the caller to find ([`AutomationRunDef::roles`],
/// [`entry_def`]).
///
/// Each step belongs to no run and was never written ([`step_def`]): `id` and `run_id` are 0, and
/// `created_at` / `updated_at` the epoch. Read through [`run_defs`] to have it kept in memory.
pub fn assemble(
    conn: &Connection,
    automation_id: i64,
    version: i64,
    default_agent: Option<&str>,
) -> Result<Vec<AutomationRunDef>> {
    Ok(assembled(conn, automation_id, version, default_agent)?.0)
}

/// [`assemble`], and what to watch where it is kept ([`Watch`]) — `None` where it may not be kept.
fn assembled(
    conn: &Connection,
    automation_id: i64,
    version: i64,
    default_agent: Option<&str>,
) -> Result<(Vec<AutomationRunDef>, Option<Watch>)> {
    #[cfg(test)]
    {
        ASSEMBLED.with(|n| n.set(n.get() + 1));
        if !conn.is_autocommit() {
            ASSEMBLED_IN_A_TRANSACTION.with(|n| n.set(n.get() + 1));
        }
    }
    let saved = read::automation_version_at(conn, automation_id, version)?.ok_or_else(|| {
        Error::not_found(format!("version {version} of automation '{automation_id}' not found"))
    })?;
    let pic = Picture::saved(&saved)?;
    // Read before the steps, so a change made between the two is caught on the next read rather than
    // kept as if it were already in.
    let watch = match moving(conn, &pic.placements)? {
        Some(actions) => Some(Watch { seen: standing(conn, &actions)?, actions }),
        None => None,
    };
    let defs = defs_of(conn, &pic.placements)?;
    let by_id: BTreeMap<i64, &AutomationPlacement> = pic.placements.iter().map(|p| (p.id, p)).collect();
    let roles = roles_by_placement(&pic, &by_id, &defs);
    let mut steps = Vec::new();
    for placement in &pic.placements {
        for step in steps_opened_by(&defs[&placement.id]) {
            let carried = carrier(&pic, &roles, placement.id, step.id, default_agent);
            if let Some(def) = step_def(conn, Some(version), &pic, placement, &defs, &step, carried)? {
                steps.push(def);
            }
        }
    }
    Ok((steps, watch))
}

/// **The actions these placements stand on that may still be written on** — `None` where one of them
/// is an action nobody has saved, whose rows anybody may write on at any time.
///
/// A placement pointing at a saved version of its action reads nothing that changes, and nor does one on
/// a built-in that follows no axis's values: a built-in's `action_id` already names one version of it
/// (`AMB-D-1000`). The built-in that splits by its input is no exception: a person writes its ways out
/// and saves them as versions, and its placement points at one. The built-in that splits by an axis
/// ([`crate::model::AutomationAction::builtin_dimension_id`]) is read as it stands now
/// ([`ActionDef::placed`]), and its ways out follow the axis's values ([`crate::ops::automation_builtin_split`]):
/// those are the actions answered.
pub(crate) fn moving(conn: &Connection, placements: &[AutomationPlacement]) -> Result<Option<Vec<i64>>> {
    let mut moving = BTreeSet::new();
    for placement in placements.iter().filter(|p| p.version.is_none()) {
        let action =
            read::automation_action(conn, placement.action_id)?.ok_or_else(|| not_found("action", placement.action_id))?;
        if action.builtin.is_none() {
            return Ok(None);
        }
        if action.builtin_dimension_id.is_some() {
            moving.insert(action.id);
        }
    }
    Ok(Some(moving.into_iter().collect()))
}

/// **What the ways out of these splits by an axis are made of, as it stands now** — each one's axis and
/// that axis's values ([`read::split_axes_standing`]), in one statement however many ways out they have.
///
/// Nothing else of a split by an axis is written on after it is made: its ways out are brought to the
/// axis's values in the same transaction as the value that moved
/// ([`crate::ops::automation_builtin_split::follow`]), and an axis that goes leaves it with none
/// ([`crate::ops::automation_builtin_split::forget`]). So two equal readings assemble the same, without
/// reading what is inside the actions again.
fn standing(conn: &Connection, actions: &[i64]) -> Result<Vec<read::SplitAxisValue>> {
    Ok(read::split_axes_standing(conn, actions)?)
}

/// How many assembled definitions [`run_defs`] keeps at once. A run points at one version, and the runs
/// going at once point at a handful between them; the one used longest ago goes first.
const RUN_DEFS_KEPT: usize = 16;

/// **The definitions assembled so far** ([`assemble`]), for [`run_defs`] — one for each database file
/// the process reads, kept for as long as the process lives.
static RUN_DEFS: RunDefCache = RunDefCache::new();

/// **The definition a run reads** — [`assemble`], kept in memory under the automation, the version and
/// `default_agent`, so the runs pointing at one version read it without assembling it again. A run asks
/// for it every time it looks at where it stands, so a round reads what was assembled as it started,
/// and assembles it again only where something it leans on has changed since.
///
/// **What is kept is only what can be told apart from what has changed since:**
/// - A saved version is never written on, and neither is a saved version of an action.
/// - A split by an axis is read as it stands ([`moving`]), so a value added to the axis after the launch
///   is a way out of the run's split too (`AMB-D-1238`). Its ways out follow its axis's values, so the
///   axis it splits by and those values — each one's id, name and order — are kept beside the
///   definition ([`Watch`]) and read again each time; where they differ, the definition is assembled
///   again. They are compared as written, not by when they were written: a value renamed twice within
///   one second leaves its `updated_at` as it was.
/// - One that stands on an action nobody has saved is assembled every time: any of its rows may change.
/// - It is kept only when it is read with no transaction open. A version saved inside one that is then
///   rolled back — a test run's (`AMB-D-1219`) — leaves its number free for the next save, which may
///   hold something else. Inside a transaction what was kept is still read: anything kept was read
///   outside one, so it was committed, and a number once committed is never given out again.
/// - **A write on a run takes it before its transaction opens** ([`DefsTaken`]), and inside the write
///   what was taken is read first, so the store is not held while a definition is assembled. Where it
///   watches something ([`Watch`]), it is read only where that still stands ([`Watch::holds`]).
/// - It is kept per database file, under its path. A database held only in memory has none, and is
///   assembled every time.
pub fn run_defs(
    conn: &Connection,
    automation_id: i64,
    version: i64,
    default_agent: Option<&str>,
) -> Result<std::sync::Arc<[AutomationRunDef]>> {
    if let Some(defs) = DefsTaken::handed_in(conn, automation_id, version, default_agent)? {
        return Ok(defs);
    }
    let store = conn.path().filter(|path| !path.is_empty());
    RUN_DEFS.defs(store, conn.is_autocommit(), conn, automation_id, version, default_agent)
}

/// One definition taken, with what it leans on where that may still change ([`assembled`]).
type Taken = (std::sync::Arc<[AutomationRunDef]>, Option<std::sync::Arc<Watch>>);

/// **The definitions a write on one run reads, taken before its transaction opens** ([`take_defs`]) —
/// so the transaction does not hold every other writer to the store while one is assembled
/// (`AMB-D-154`). [`DefsTaken::hand_in`] hands them to the write, and [`run_defs`] reads them first.
///
/// What is taken is only saved versions, read with no transaction open: a test run's version, saved
/// inside one that is rolled back (`AMB-D-1219`), is never taken, and is assembled inside as before.
/// One that stands on an action nobody has saved, which is never kept ([`run_defs`]), is taken too, for
/// this one write only: it is read just before the transaction opens, and a write on a run writes on no
/// action.
#[derive(Default)]
pub struct DefsTaken {
    defs: BTreeMap<(i64, i64, Option<String>), Taken>,
}

thread_local! {
    /// What the write under way on this thread was handed ([`DefsTaken::hand_in`]).
    static HANDED_IN: std::cell::RefCell<Option<std::rc::Rc<DefsTaken>>> = const { std::cell::RefCell::new(None) };
}

impl DefsTaken {
    /// **Run `write` with these definitions handed in** — [`run_defs`] reads them first for as long as it
    /// runs, on this thread. What was handed in before is handed back as `write` ends, a panic and all.
    pub fn hand_in<T>(self, write: impl FnOnce() -> T) -> T {
        struct HandBack(Option<std::rc::Rc<DefsTaken>>);
        impl Drop for HandBack {
            fn drop(&mut self) {
                let before = self.0.take();
                HANDED_IN.with(|h| *h.borrow_mut() = before);
            }
        }
        let before = HANDED_IN.with(|h| h.borrow_mut().replace(std::rc::Rc::new(self)));
        let _back = HandBack(before);
        write()
    }

    /// The definition handed in under these, where what it leans on still stands as it was read
    /// ([`Watch::holds`]) — a write may itself add a value to the axis a split follows.
    fn handed_in(
        conn: &Connection,
        automation_id: i64,
        version: i64,
        default_agent: Option<&str>,
    ) -> Result<Option<std::sync::Arc<[AutomationRunDef]>>> {
        let Some(taken) = HANDED_IN.with(|h| h.borrow().clone()) else { return Ok(None) };
        let Some((defs, watch)) = taken.defs.get(&(automation_id, version, default_agent.map(str::to_string))) else {
            return Ok(None);
        };
        if let Some(watch) = watch {
            if !watch.holds(conn)? {
                return Ok(None);
            }
        }
        Ok(Some(defs.clone()))
    }
}

/// **Take, before a write on run `run_id` opens its transaction, the definitions it will read**
/// ([`DefsTaken`]) — the version the run points at, and every version a step it ran names, which for a
/// step of an earlier round may be older (`AMB-D-1236`, `AMB-D-1015`), each read with the run's default
/// agent as [`defs_at`] reads it. Read through what is kept ([`run_defs`]), so a version already read
/// is not assembled again.
///
/// **Nothing that cannot be taken here is an error here**: a run that is gone, or a version that cannot
/// be assembled, is left out, and the write reads it inside as it did before — and answers whatever
/// it answered.
pub fn take_defs(conn: &Connection, run_id: i64) -> Result<DefsTaken> {
    let mut taken = DefsTaken::default();
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(taken) };
    let mut versions: BTreeSet<i64> =
        read::automation_run_steps_of(conn, run_id)?.iter().filter_map(|step| step.automation_version).collect();
    versions.extend(run.automation_version);
    let store = conn.path().filter(|path| !path.is_empty());
    for version in versions {
        let agent = run.default_agent.as_deref();
        if let Ok(one) = RUN_DEFS.taken(store, conn.is_autocommit(), conn, run.automation_id, version, agent) {
            taken.defs.insert((run.automation_id, version, run.default_agent.clone()), one);
        }
    }
    Ok(taken)
}

/// How many definitions were assembled on this thread with a transaction open — for a test that a write
/// handed what it reads ([`DefsTaken`]) assembles none.
#[cfg(test)]
pub(crate) fn assembled_in_a_transaction() -> u64 {
    ASSEMBLED_IN_A_TRANSACTION.with(std::cell::Cell::get)
}

/// How many definitions were assembled on this thread, with a transaction open or not — for a test that
/// a look at the runs that follows no write reads what was kept rather than assembling it again.
#[cfg(test)]
pub(crate) fn assemblies() -> u64 {
    ASSEMBLED.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    static ASSEMBLED_IN_A_TRANSACTION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static ASSEMBLED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What one assembled definition is kept under ([`run_defs`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct KeptUnder {
    /// The path of the database file it was read from.
    store: String,
    automation_id: i64,
    version: i64,
    default_agent: Option<String>,
}

/// **What a kept definition leans on that may still change** ([`moving`]), and what it read of them
/// ([`standing`]) as it was assembled.
struct Watch {
    actions: Vec<i64>,
    seen: Vec<read::SplitAxisValue>,
}

impl Watch {
    /// Whether these splits' axes and their values still stand as they were read — one statement,
    /// whatever the number of placements or ways out.
    fn holds(&self, conn: &Connection) -> Result<bool> {
        Ok(self.actions.is_empty() || standing(conn, &self.actions)? == self.seen)
    }
}

/// **Assembled definitions kept in memory** ([`run_defs`]), at most [`RUN_DEFS_KEPT`] of them.
pub(crate) struct RunDefCache {
    held: std::sync::Mutex<RunDefsHeld>,
}

/// One assembled definition kept, with what it leans on.
type Kept = (std::sync::Arc<[AutomationRunDef]>, std::sync::Arc<Watch>);

struct RunDefsHeld {
    /// Counts up on every read, so the one read longest ago can be told.
    tick: u64,
    /// Each definition, with the tick it was last read at.
    defs: BTreeMap<KeptUnder, (u64, Kept)>,
}

impl RunDefCache {
    pub(crate) const fn new() -> Self {
        RunDefCache { held: std::sync::Mutex::new(RunDefsHeld { tick: 0, defs: BTreeMap::new() }) }
    }

    /// The definition kept for `store` and the rest, where what it leans on still stands as it was read
    /// ([`Watch::holds`]), or else [`assembled`] — and kept, where `keep` says it may be and nothing it
    /// leans on is an action nobody has saved. `store` is `None` for a database with no file: nothing is
    /// looked up or kept for it. It is compared and assembled with no lock held, so two reads that miss
    /// at once both assemble it, and the second one kept stays.
    pub(crate) fn defs(
        &self,
        store: Option<&str>,
        keep: bool,
        conn: &Connection,
        automation_id: i64,
        version: i64,
        default_agent: Option<&str>,
    ) -> Result<std::sync::Arc<[AutomationRunDef]>> {
        Ok(self.taken(store, keep, conn, automation_id, version, default_agent)?.0)
    }

    /// [`Self::defs`], with what it leans on that may still change ([`Watch`]) — `None` where it may not
    /// be kept.
    fn taken(
        &self,
        store: Option<&str>,
        keep: bool,
        conn: &Connection,
        automation_id: i64,
        version: i64,
        default_agent: Option<&str>,
    ) -> Result<Taken> {
        let Some(store) = store else {
            let (defs, watch) = assembled(conn, automation_id, version, default_agent)?;
            return Ok((defs.into(), watch.map(std::sync::Arc::new)));
        };
        let key = KeptUnder {
            store: store.to_string(),
            automation_id,
            version,
            default_agent: default_agent.map(str::to_string),
        };
        let kept = self.held().read(&key);
        if let Some((defs, watch)) = kept {
            if watch.holds(conn)? {
                return Ok((defs, Some(watch)));
            }
        }
        let (defs, watch) = assembled(conn, automation_id, version, default_agent)?;
        let defs: std::sync::Arc<[AutomationRunDef]> = defs.into();
        let watch = watch.map(std::sync::Arc::new);
        if let (true, Some(watch)) = (keep, &watch) {
            self.held().keep(key, (defs.clone(), watch.clone()));
        }
        Ok((defs, watch))
    }

    /// What is kept. A thread that panicked holding it left nothing half-written — each change is one
    /// insert or one remove — so a poisoned lock is read through.
    fn held(&self) -> std::sync::MutexGuard<'_, RunDefsHeld> {
        self.held.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl RunDefsHeld {
    fn read(&mut self, key: &KeptUnder) -> Option<Kept> {
        self.tick += 1;
        let tick = self.tick;
        self.defs.get_mut(key).map(|(read_at, kept)| {
            *read_at = tick;
            kept.clone()
        })
    }

    fn keep(&mut self, key: KeptUnder, kept: Kept) {
        self.tick += 1;
        self.defs.insert(key, (self.tick, kept));
        while self.defs.len() > RUN_DEFS_KEPT {
            let Some(oldest) = self.defs.iter().min_by_key(|(_, (read_at, _))| *read_at).map(|(k, _)| k.clone())
            else {
                break;
            };
            self.defs.remove(&oldest);
        }
    }
}

/// **What follows one way out of one step of one placement**, read off the two pictures at launch —
/// the line the step keeps ([`RunDefExit::then`]), and the action's way out it returns to where it
/// leaves the action ([`RunDefExit::returns_to`]).
///
/// The step's own action is asked first: the line drawn inside it from this way out either goes on to
/// another of its steps, ends or halts the run, or returns to one of the action's ways out
/// ([`AutomationEnds::Exit`]). Only in that last case is the automation's picture asked, from this
/// placement, on the action's way out that line keys — so a run crosses the action's edge exactly
/// where its author drew it, and the line kept is the one it walks.
fn line_after(
    pic: &Picture,
    placement: &AutomationPlacement,
    defs: &Defs,
    step_id: i64,
    exit_id: i64,
) -> (Option<RunDefLine>, Option<i64>) {
    let def = &defs[&placement.id];
    let Some(inner) = def.edge_for_exit(step_id, exit_id) else {
        return (None, None);
    };
    if inner.ends != AutomationEnds::Exit {
        let step = match inner.ends {
            AutomationEnds::Go => inner.to_id,
            _ => None,
        };
        let line = kept(pic, def, inner, Some(placement.id).filter(|_| step.is_some()), step);
        return (Some(line), None);
    }
    let Some(action_exit) = inner.exit_to_id else { return (None, None) };
    let line = match pic.edge_for_exit(placement.id, action_exit) {
        // An automation's picture has no edge of its own to return to, and the write side refuses one.
        None => None,
        Some(outer) if outer.ends == AutomationEnds::Exit => None,
        Some(outer) => {
            let (to, step) = match (outer.ends, outer.to_id) {
                (AutomationEnds::Go, Some(to)) => (Some(to), defs.get(&to).and_then(|d| d.entry_step_id)),
                _ => (None, None),
            };
            Some(kept(pic, def, outer, to, step))
        }
    };
    (line, Some(action_exit))
}

/// One live line as the step keeps it, going on to `placement_id` / `step_id` where it goes on at all.
///
/// **The limit is kept on a line that goes back, and on no other**
/// ([`crate::ops::automation::lines_back`]). A line going down carries the standing limit it was drawn
/// with, and nobody is shown it — so counting it would stop a loop drawn to go round twenty times at the
/// ten its way down happened to carry.
/// A line inside the action is asked of `def`, the version the placement stands on, and one on the
/// automation's picture of `pic`, the definition the launch read.
fn kept(
    pic: &Picture,
    def: &ActionDef,
    edge: &AutomationEdge,
    placement_id: Option<i64>,
    step_id: Option<i64>,
) -> RunDefLine {
    let goes_back = match (edge.max_times, edge.owner_kind) {
        (None, _) => false,
        (Some(_), AutomationPictureOwner::Action) => def.lines_back().contains(&edge.id),
        (Some(_), AutomationPictureOwner::Automation) => pic.lines_back().contains(&edge.id),
    };
    RunDefLine {
        edge_id: edge.id,
        picture: edge.owner_kind,
        from_id: edge.from_id,
        exit_id: edge.exit_id,
        ends: edge.ends,
        placement_id,
        step_id,
        max_times: edge.max_times.filter(|_| goes_back),
    }
}

/// **Every step output the wires join to one input of one step**, followed across the action's edge —
/// resolved once, at launch, into the copy's [`RunDefIn::from`].
///
/// A wire inside the action from another of its steps is a source as it stands. A wire from the
/// action itself ([`ACTION_BOUNDARY`]) hands on one of the action's inputs, so it is followed out to the
/// automation's picture: to the wires feeding that input on this placement, and from each of them back
/// into the action placed at the far end, to the wires that fill the output it keys. Those are drawn
/// into the boundary from a step's way out, and they count only where that way out returns to the very
/// way out of the action the automation's wire leaves by ([`returns_to`]) — the wire into the boundary
/// does not name one, and the line from the step's way out is what says which.
///
/// **An output Amenbo fills on the action's error way out needs no wire inside** ([`filled_through`]):
/// it is filled from the same output of each step whose error way out returns to it.
fn wired_into(
    pic: &Picture,
    placement: &AutomationPlacement,
    defs: &Defs,
    step_id: i64,
    port_id: i64,
) -> Vec<RunDefSource> {
    let mut out = Vec::new();
    for wire in &defs[&placement.id].wires {
        if wire.to_id != step_id || wire.to_port_id != port_id {
            continue;
        }
        if wire.from_id != ACTION_BOUNDARY {
            out.push(RunDefSource {
                placement_id: placement.id,
                step_id: wire.from_id,
                exit_id: wire.from_exit_id,
                port_id: wire.from_port_id,
            });
            continue;
        }
        for outer in pic.wires_to_port(placement.id, wire.from_port_id) {
            let Some(far) = defs.get(&outer.from_id) else { continue };
            for inner in &far.wires {
                if inner.to_id != ACTION_BOUNDARY || inner.to_port_id != outer.from_port_id {
                    continue;
                }
                let Some(inner_exit) = inner.from_exit_id else { continue };
                let leaves_by = returns_to(far, inner.from_id, inner_exit);
                if leaves_by.is_some() && leaves_by == outer.from_exit_id {
                    out.push(RunDefSource {
                        placement_id: outer.from_id,
                        step_id: inner.from_id,
                        exit_id: inner.from_exit_id,
                        port_id: inner.from_port_id,
                    });
                }
            }
            for source in filled_through(far, outer) {
                if !out.contains(&source) {
                    out.push(source);
                }
            }
        }
    }
    out
}

/// **Where an output Amenbo fills on an action's error way out comes from** (`AMB-D-1234`): the output
/// that fills the same thing on the error way out of each step inside, where the line from that way out
/// returns to the action's error way out ([`returns_to`]). Nobody draws that wire: the step that fell
/// over is the one the failure is about, whichever step it was, and a person cannot reach inside a
/// built-in to draw one. Empty for any other output.
fn filled_through(far: &ActionDef, outer: &AutomationWire) -> Vec<RunDefSource> {
    let Some(fills) = far.ports.iter().find(|p| p.id == outer.from_port_id).and_then(|p| p.fills) else {
        return Vec::new();
    };
    let Some(leaves_by) = outer.from_exit_id else { return Vec::new() };
    let mut out = Vec::new();
    for step in &far.steps {
        for exit in far.exits_of(AutomationOwner::Step, step.id) {
            if exit.name != ERROR_EXIT || returns_to(far, step.id, exit.id) != Some(leaves_by) {
                continue;
            }
            if let Some(port) = far.outs_of(exit.id).into_iter().find(|p| p.fills == Some(fills)) {
                out.push(RunDefSource {
                    placement_id: outer.from_id,
                    step_id: step.id,
                    exit_id: Some(exit.id),
                    port_id: port.id,
                });
            }
        }
    }
    out
}

/// **The steps a run reads at version `version`** of its automation — that version assembled with the
/// run's default agent ([`run_defs`], [`AutomationRun::default_agent`]), each marked as the run's
/// ([`AutomationRunDef::run_id`]).
fn defs_at(conn: &Connection, run: &AutomationRun, version: i64) -> Result<Vec<AutomationRunDef>> {
    let defs = run_defs(conn, run.automation_id, version, run.default_agent.as_deref())?;
    Ok(defs.iter().map(|def| AutomationRunDef { run_id: run.id, ..def.clone() }).collect())
}

/// **The steps a run reads now** — the saved version it points at ([`AutomationRun::automation_version`],
/// `AMB-D-1219`), as [`defs_at`] reads it. None for a run that points at no version — one that had ended
/// before runs pointed at one — and for one whose version cannot be read any more: a run that is over
/// holds no action it stands on back from being deleted ([`crate::ops::automation::action_delete`]).
pub fn current_defs(conn: &Connection, run_id: i64) -> Result<Vec<AutomationRunDef>> {
    let run = read::automation_run(conn, run_id)?.ok_or_else(|| not_found("run", run_id))?;
    let Some(version) = run.automation_version else { return Ok(Vec::new()) };
    match defs_at(conn, &run, version) {
        Err(Error::NotFound(_)) => Ok(Vec::new()),
        defs => defs,
    }
}

/// **The step `at` names, as run `run_id` reads it** — in the version `at` names, which for a step of an
/// earlier round may be older than the one the run points at now. `None` where the run, that version or
/// the step is gone: a run that is over may name a version of an action deleted since.
pub fn def_at(conn: &Connection, run_id: i64, at: RunDefKey) -> Result<Option<AutomationRunDef>> {
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(None) };
    let Some(version) = at.automation_version else { return Ok(None) };
    let defs = match run_defs(conn, run.automation_id, version, run.default_agent.as_deref()) {
        Ok(defs) => defs,
        Err(Error::NotFound(_)) => return Ok(None),
        Err(other) => return Err(other),
    };
    Ok(defs
        .iter()
        .find(|def| def.placement_id == at.placement_id && def.step_id == at.step_id)
        .map(|def| AutomationRunDef { run_id: run.id, ..def.clone() }))
}

/// **The step one execution ran**, as its run reads it ([`def_at`]).
pub fn def_of(conn: &Connection, step: &AutomationRunStep) -> Result<Option<AutomationRunDef>> {
    crate::perf::count_def_lookup();
    def_at(conn, step.run_id, step.def_key())
}

/// **Every step `steps` name**, as `run` reads them, by [`RunDefKey`] — each version they name assembled
/// once ([`defs_at`]). A version that cannot be assembled any more — an action it stands on deleted
/// since — is left out, and so are its steps.
pub fn defs_named(
    conn: &Connection,
    run: &AutomationRun,
    steps: &[AutomationRunStep],
) -> Result<BTreeMap<RunDefKey, AutomationRunDef>> {
    let versions: BTreeSet<i64> = steps.iter().filter_map(|step| step.automation_version).collect();
    let mut named = BTreeMap::new();
    for version in versions {
        let defs = match defs_at(conn, run, version) {
            Ok(defs) => defs,
            Err(Error::NotFound(_)) => continue,
            Err(other) => return Err(other),
        };
        named.extend(defs.into_iter().map(|def| (def.key(), def)));
    }
    Ok(named)
}

/// The step `step_id` of the placement `placement_id`, as the run reads it now ([`current_defs`]).
fn copy_of(
    conn: &Connection,
    run_id: i64,
    placement_id: i64,
    step_id: i64,
) -> Result<Option<AutomationRunDef>> {
    Ok(current_defs(conn, run_id)?
        .into_iter()
        .find(|def| def.placement_id == Some(placement_id) && def.step_id == Some(step_id)))
}

/// **The spot a run starts its rounds at** (`AMB-D-1123`), on the version it points at now — the step
/// the round of its seat's role starts at ([`AutomationRun::role_id`], [`AutomationRunDef::roles`]), or
/// `None` where that version names no such step or the run sits in the seats of no role.
pub fn entry_def(conn: &Connection, run_id: i64) -> Result<Option<AutomationRunDef>> {
    let run = read::automation_run(conn, run_id)?.ok_or_else(|| not_found("run", run_id))?;
    if run.role_id.is_none() {
        return Ok(None);
    }
    Ok(entry_in(&run, &current_defs(conn, run_id)?))
}

/// [`entry_def`], found in `defs` — the steps `run` reads now ([`current_defs`]).
fn entry_in(run: &AutomationRun, defs: &[AutomationRunDef]) -> Option<AutomationRunDef> {
    let role = run.role_id?;
    defs.iter().find(|def| def.role_ids().contains(&role)).cloned()
}

/// **Whether a run starts its rounds by taking a task** — where its round starts ([`entry_def`]) is the
/// built-in that takes one. Only such a run goes round ([`goes_round`]).
pub(crate) fn starts_by_taking_a_task(conn: &Connection, run_id: i64) -> Result<bool> {
    Ok(entry_def(conn, run_id)?.is_some_and(|start| crate::ops::automation_stop::takes_a_task(&start)))
}

/// **Whether `def` is where this run takes its next task** — where its round starts ([`entry_def`]), on
/// the version it points at, being the built-in that takes one.
pub(crate) fn takes_its_task_at(conn: &Connection, run_id: i64, def: &AutomationRunDef) -> Result<bool> {
    if !crate::ops::automation_stop::takes_a_task(def) {
        return Ok(false);
    }
    Ok(entry_def(conn, run_id)?.is_some_and(|start| start.key() == def.key()))
}

/// **Whether `def` is where this run's round starts** — where the round of its seat's role starts
/// ([`entry_def`]), on the version it points at. For a run whose round starts by taking a task, that is where it takes its next
/// one ([`takes_its_task_at`]); for one of a role started by a trigger, the step it starts at, which
/// takes none. Where a pause before the next task takes hold (`AMB-D-1019`), and where a seat still to
/// go is let go.
pub(crate) fn round_starts_at(conn: &Connection, run_id: i64, def: &AutomationRunDef) -> Result<bool> {
    Ok(entry_def(conn, run_id)?.is_some_and(|start| start.key() == def.key()))
}

/// **What follows one way out of one step**, as the step says ([`RunDefExit::then`]) — resolved from the
/// version the run points at, so a run under way reads no picture being written (`AMB-D-961`).
pub(crate) enum Onward {
    /// Open this step next. `line` is the line that leads to it — the one inside the action for a step
    /// of the same placement, the automation's for the first step of another — which is what a limit on
    /// how often it may be taken is counted against ([`crate::ops::automation_report`]).
    Go { def: Box<AutomationRunDef>, line: RunDefLine },
    /// The way out closes the run.
    Done,
    /// The way out halts the run and calls a person — drawn so, or an error way out with no line after
    /// it.
    Halt,
    /// Nothing says what follows, or what it leads to is not in the version the run points at.
    Nowhere,
}

pub(crate) fn onward(conn: &Connection, def: &AutomationRunDef, exit: Option<i64>) -> Result<Onward> {
    let Some(exit) = exit else { return Ok(Onward::Nowhere) };
    let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).map_err(Error::from)?;
    let Some(taken) = exits.into_iter().find(|e| e.id == exit) else { return Ok(Onward::Nowhere) };
    if let Some(routed) = by_role(conn, def, &taken)? {
        return Ok(routed);
    }
    let Some(line) = taken.then else {
        // **An error way out nobody drew a line from halts the run**, and the round is filed as a failure
        // — which is why the launch check never asks for one. That holds for the step's own error way
        // out left without a line inside the action, and for one returned to an action's way out the
        // automation draws nothing after: the launch check lets that through for the action's error way
        // out, and a run holds its pictures still.
        if taken.name == ERROR_EXIT {
            return Ok(Onward::Halt);
        }
        // **A value's way out of a split left without a line** is the other one the launch check
        // lets through (`AMB-D-1140`, `AMB-D-1234`): nothing says what follows it, so the run stops there
        // and the round is filed as a failure like any other with nowhere to go.
        if taken.returns_to.is_some() && !splits(def.builtin.as_deref()) {
            return Ok(Onward::Halt);
        }
        return Ok(Onward::Nowhere);
    };
    Ok(match line.ends {
        AutomationEnds::Done => Onward::Done,
        AutomationEnds::Halt => Onward::Halt,
        AutomationEnds::Exit => Onward::Nowhere,
        AutomationEnds::Go => {
            let (Some(placement_id), Some(step_id)) = (line.placement_id, line.step_id) else {
                return Ok(Onward::Nowhere);
            };
            match copy_of(conn, def.run_id, placement_id, step_id)? {
                Some(next) => Onward::Go { def: Box::new(next), line },
                None => Onward::Nowhere,
            }
        }
    })
}

/// **Where the built-in that takes a task goes once it has taken one, in a run whose steps start roles'
/// rounds** — on to the step the round's role starts at ([`AutomationRunDef::roles`]), whatever line is
/// drawn from it. `None` for any other way out, for every way out of a run whose automation defines no
/// role that names where its round starts, and where the built-in is itself where the round's role
/// starts (`AMB-D-1123`): those walk the picture as it is drawn.
///
/// The role is the one the round was taken under ([`crate::model::AutomationRunTask::role_id`]), which is
/// the run's own: only a task of that role is taken ([`roles_started`]). A round with none has nowhere to
/// go ([`Onward::Nowhere`]) — which a task whose role was changed under the run as it was being taken
/// reaches, and so does a run whose role no step starts any longer, the run having been pointed at a
/// version without it ([`move_to_newest`], [`take_up_newer`]).
///
/// No line is drawn for it, so the line it hands back is made up: on the automation's picture, from the
/// placement it leaves, with no edge (`edge_id` 0) and no limit on how often it is taken. That it is on the
/// automation's picture is what lets a pause asked for take hold on it, as on any line between two
/// placements.
fn by_role(conn: &Connection, def: &AutomationRunDef, taken: &RunDefExit) -> Result<Option<Onward>> {
    if def.builtin.as_deref() != Some(TAKE_TASK.key)
        || !taken.outs.iter().any(|p| p.kind == AutomationPortKind::TaskTake)
    {
        return Ok(None);
    }
    let defs = current_defs(conn, def.run_id)?;
    if defs.iter().all(|d| d.role_ids().is_empty()) {
        return Ok(None);
    }
    let role = read::automation_run_task_last(conn, def.run_id)?.and_then(|stretch| stretch.role_id);
    let Some(next) = role.and_then(|role| defs.into_iter().find(|d| d.role_ids().contains(&role))) else {
        return Ok(Some(Onward::Nowhere));
    };
    if next.key() == def.key() {
        return Ok(None);
    }
    let line = RunDefLine {
        edge_id: 0,
        picture: AutomationPictureOwner::Automation,
        from_id: def.placement_id.unwrap_or_default(),
        exit_id: taken.returns_to.unwrap_or(taken.id),
        ends: AutomationEnds::Go,
        placement_id: next.placement_id,
        step_id: next.step_id,
        max_times: None,
    };
    Ok(Some(Onward::Go { def: Box::new(next), line }))
}

/// **The roles a run takes tasks of** — the one role it is a seat of ([`AutomationRun::role_id`]), which
/// it keeps until it ends, whichever version it is pointed at.
///
/// A run with no role takes those the steps of its version start rounds of ([`AutomationRunDef::roles`]),
/// each once: what a run launched before runs were given a role (v128) did, and what one
/// does whose role has since been taken out. Empty for a run whose automation defines no role that names
/// where its round starts.
///
/// Where there are any, the built-in that takes a task takes only a task of one of them, so a task with
/// no role, or one of another role, is not taken.
pub(crate) fn roles_started(conn: &Connection, run_id: i64) -> Result<Vec<i64>> {
    if let Some(role) = read::automation_run(conn, run_id)?.and_then(|run| run.role_id) {
        return Ok(vec![role]);
    }
    let mut roles = Vec::new();
    for role in current_defs(conn, run_id)?.iter().flat_map(|d| d.role_ids()) {
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    Ok(roles)
}

/// **The order a run takes its tasks in** — that of the one role it takes tasks of ([`roles_started`]), as
/// the automation's newest saved version holds the role, and the role as it stands where no version holds
/// it — nothing saved, for a test run of an automation nobody has saved. Read as it stands each time it is
/// asked, as [`seats`] are, so an order saved while a run goes on takes hold from its next task.
///
/// `None` where the run takes tasks of no role, or of more than one — a run launched before runs were
/// given a role — which then lists them as the setting of the built-in that takes a task asks.
pub(crate) fn take_order(conn: &Connection, run: &AutomationRun) -> Result<Option<TakeOrder>> {
    let roles = roles_started(conn, run.id)?;
    let &[role_id] = roles.as_slice() else { return Ok(None) };
    let Some(automation) = read::automation(conn, run.automation_id)? else { return Ok(None) };
    let saved = newest_saved(conn, &automation)?
        .and_then(|(pic, _)| pic.roles().iter().find(|role| role.id == role_id).map(|role| role.take_order));
    if let Some(order) = saved {
        return Ok(Some(order));
    }
    Ok(read::automation_role(conn, role_id)?.map(|role| role.take_order))
}

/// **Which of an action's ways out one way out of a step inside it returns to** — the action's way out
/// the line drawn from it inside the action keys, where that line is an [`AutomationEnds::Exit`].
/// `None` where it leaves the action by no way out. Read off the version a placement stands on, which is
/// what a run's steps are resolved from; a run under way reads [`RunDefExit::returns_to`] instead.
fn returns_to(def: &ActionDef, step_id: i64, exit: i64) -> Option<i64> {
    def.edge_for_exit(step_id, exit)
        .filter(|edge| edge.ends == AutomationEnds::Exit)
        .and_then(|edge| edge.exit_to_id)
}

/// **What a run is waiting for**, in the three shapes a watcher has to tell apart.
///
/// The two that are not a step were one answer once, and a watcher that cannot tell them apart reads
/// a run it must leave alone and a run nobody will ever move again as the same thing — so the second
/// sits `running` for good, holding a task nobody is working.
#[derive(Debug, Clone)]
pub enum Waiting {
    /// This step is waiting to be opened. Boxed because the other two carry nothing, and a step as a
    /// run reads it is the whole of what one is.
    Step(Box<AutomationRunDef>),
    /// Nothing for anybody to do: a step is under way, or the run is not running at all.
    Nothing,
    /// **The run cannot go on.** Nothing is under way and nothing leads anywhere — its version says
    /// nothing follows the way out it took, or marks no step to start at. It will never move again on
    /// its own, so it is ended rather than looked at every second.
    ///
    /// **Nobody can walk a run into this on purpose**, which is why it is held by the tests below and
    /// by no scenario (`AMB-T-5307`). A version resolves every line and marks where each round starts
    /// (`AMB-D-961`); what is left is a store carried in from before it did, whose runs hold neither.
    NoWayOn,
}

/// **The step this run is waiting to have opened**, or why there is none ([`Waiting`]).
///
/// A run that is `running` is either carrying a step out or standing between two of them, and only the
/// second is anybody's to act on. So this answers a step in exactly two cases — a run that has just
/// been launched and has no execution yet, or was pointed at a newer version as it was picked up and has
/// none on it, where the answer is where its round starts ([`entry_def`]); and a run whose last
/// execution has reported, where the answer is read off the way out it took — where its round starts
/// again where that way out ended one round ([`goes_round`]).
///
/// **It derives rather than remembers**, because the report already wrote down everything it takes:
/// the execution carries the way out, and the step it ran says what follows one
/// ([`crate::ops::automation_report::done`] resolved the same line to decide whether the run goes on
/// at all). A second copy kept for the watcher's benefit would be a second thing to keep true.
///
/// **Deriving is also what puts a run in the way of `NoWayOn`**: a run carried in from before a launch
/// resolved the lines can say nothing follows the way out it has already taken.
pub fn next_def(conn: &Connection, run_id: i64) -> Result<Waiting> {
    let Some(run) = read::automation_run(conn, run_id)? else {
        return Err(not_found("run", run_id));
    };
    if run.status != AutomationRunStatus::Running {
        return Ok(Waiting::Nothing);
    }
    let last = read::automation_run_steps_of(conn, run_id)?.pop();
    if last.as_ref().is_some_and(|last| last.status == AutomationRunStepStatus::Running) {
        return Ok(Waiting::Nothing);
    }
    // The version the run points at is read once. Where its round starts is found in it, and so is the
    // step the run stands after, which is looked for only where it ran on that version.
    let defs = current_defs(conn, run_id)?;
    let start = || entry_in(&run, &defs).map_or(Waiting::NoWayOn, |def| Waiting::Step(Box::new(def)));
    // Nothing has run yet, so what is waiting to be opened is where the run starts. A run whose
    // version marks none cannot start at all.
    let Some(last) = last else { return Ok(start()) };
    // A step opened on an earlier version is behind a run pointed at a newer one as it was picked up
    // (`AMB-D-1015`), which starts afresh where its round starts on that version.
    if last.automation_version != run.automation_version {
        return Ok(start());
    }
    // Everything below is a run standing between two steps. A way out that closed or halted the run
    // would have done so in the report that took it, so a run still `running` here is standing
    // towards the step the version says comes next — or towards nothing, where it says nothing.
    let at = last.def_key();
    let found = at.automation_version.and_then(|_| {
        defs.iter().find(|def| def.placement_id == at.placement_id && def.step_id == at.step_id)
    });
    let Some(from) = found else {
        return Ok(Waiting::NoWayOn);
    };
    Ok(match onward(conn, from, last.exit_id)? {
        Onward::Go { def, .. } => Waiting::Step(def),
        // A round that came to the end of the picture is over, and the run goes round again where its
        // round starts (`goes_round`) — the report that took the way out left it `running` for that.
        Onward::Done
            if closed_its_task(conn, &last)?
                && entry_in(&run, &defs).is_some_and(|start| crate::ops::automation_stop::takes_a_task(&start)) =>
        {
            start()
        }
        Onward::Done | Onward::Halt | Onward::Nowhere => Waiting::NoWayOn,
    })
}

/// **Whether the end of the picture is the end of one round rather than of the run** — one task a
/// round, each round walking the picture from where the round of the run's seat starts to its end.
///
/// It is, where the run's round, as the version it points at holds it, starts at the built-in that takes a task
/// ([`starts_by_taking_a_task`]), and the step that came to the end belongs to a stretch that held one
/// ([`AutomationRunTask`]): that built-in then takes the next task, and the round after starts there.
/// **A round never goes without a task.** A step that went looking for one and found none keeps no
/// stretch, so a run that finds nothing to take where its round starts comes to its end; and a run
/// whose round starts by filing a task, or with anything else, walks the picture once — what it was
/// handed at launch is one task's (`AMB-D-971`).
///
/// **Only a round whose task was closed goes round.** A task put off or handed back is `todo` again,
/// and the start could take the very same one straight back, round after round; so a round that let
/// its task go without closing it ends the run at the end of the picture, as before.
///
/// [`AutomationRunTask`]: crate::model::AutomationRunTask
pub(crate) fn goes_round(
    conn: &Connection,
    run_id: i64,
    ended: &crate::model::AutomationRunStep,
) -> Result<bool> {
    Ok(closed_its_task(conn, ended)? && starts_by_taking_a_task(conn, run_id)?)
}

/// **Whether the step that came to the end of the picture belongs to a stretch whose task was closed** —
/// the half of [`goes_round`] that does not read the definition.
fn closed_its_task(conn: &Connection, ended: &crate::model::AutomationRunStep) -> Result<bool> {
    let Some(stretch) = ended.run_task_id else { return Ok(false) };
    let Some(task_id) = read::automation_run_task(conn, stretch)?.and_then(|s| s.task_id) else {
        return Ok(false);
    };
    Ok(read::task_status(conn, task_id)?.is_some_and(|s| s.is_closed()))
}

/// **Whether this run stands before a built-in that would wait** for something to turn up
/// (`AMB-D-969`) — `running`, with nothing under way, and the step it would open next the built-in that
/// takes a task, with none yet for it to take. Such a run is ended the next time that step is opened,
/// its seat left for the launch to fill once a task turns up ([`end_with_no_task`]); until then a pause
/// before its next task takes hold at once.
pub fn is_waiting(conn: &Connection, run_id: i64) -> Result<bool> {
    let Waiting::Step(def) = next_def(conn, run_id)? else { return Ok(false) };
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(false) };
    crate::ops::automation_builtin::waiting(conn, &run, &def)
}

/// **What is keeping a run waiting** (`AMB-D-999`) — `None` for a run that is not standing before a
/// built-in that would wait ([`is_waiting`]).
pub fn held_back(conn: &Connection, run_id: i64) -> Result<Option<crate::ops::automation_builtin::HeldBack>> {
    let Waiting::Step(def) = next_def(conn, run_id)? else { return Ok(None) };
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(None) };
    if !crate::ops::automation_builtin::waiting(conn, &run, &def)? {
        return Ok(None);
    }
    let cfg: Vec<RunDefCfg> = serde_json::from_str(&def.cfg).map_err(Error::from)?;
    let roles = roles_started(conn, run.id)?;
    crate::ops::automation_builtin::held_back(conn, run.project_id, &roles, def.builtin.as_deref(), &cfg)
}

/// **A run kept out of an action that takes one run at a time** ([`waits_for_room`]): the action, and
/// the run it waits behind — the one inside it, or, where none is, the one that came to it first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ForRoom {
    pub action_id: i64,
    pub behind: i64,
}

/// **Whether this run stands before an action that takes one run at a time, waiting for room** — and
/// whom it waits behind. `None` for a run that is not `running`, that has a step under way, or that
/// stands before anything else; and for one waiting on a built-in first ([`is_waiting`]), which is
/// that wait and not this one. Asked by a face that says so beside the run.
pub fn waits_for_room(conn: &Connection, run_id: i64) -> Result<Option<ForRoom>> {
    let Waiting::Step(def) = next_def(conn, run_id)? else { return Ok(None) };
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(None) };
    if crate::ops::automation_builtin::waiting(conn, &run, &def)? {
        return Ok(None);
    }
    room_for(conn, &run, &def)
}

/// **Whether opening `def` would put `run` inside an action somebody else is in, or ahead of a run
/// that came to it first** — answered as the run whom it waits behind, or `None` where it goes in now.
///
/// Read off the version the run points at (`AMB-D-961`): only a step that says its action takes one run
/// at a time waits, and only on its way into that action — a step after another step of the same spot is
/// already inside. Nothing is remembered for it. **Who is inside** is read off each other run's last
/// step: one under way in the action, or one that left by a line that stays inside it. A run paused
/// there still holds the action, since picking it up goes on inside; one paused before its next task
/// does not, since picking it up starts afresh where its round starts. Whether that other run's version
/// takes one run at a time does not matter: it is in the same action.
///
/// **Arrival order** is when each run came to stand before the action ([`arrived`]). A run waiting on
/// a built-in first ([`crate::ops::automation_builtin::waiting`]) is not in the line: it is not ready
/// to go in, and holding the others back for it would leave the action empty. Ties go to the lower
/// run id.
pub(crate) fn room_for(conn: &Connection, run: &AutomationRun, def: &AutomationRunDef) -> Result<Option<ForRoom>> {
    let (true, Some(action_id)) = (def.one_at_a_time, def.action_id) else { return Ok(None) };
    if action_held_by(conn, run.id)?.is_some() {
        return Ok(None);
    }
    let mine = (arrived(conn, run)?, run.id);
    let mut ahead: Option<(Timestamp, i64)> = None;
    for other in read::automation_runs_live(conn)? {
        if other.id == run.id {
            continue;
        }
        let holds = match other.status {
            AutomationRunStatus::Running => true,
            AutomationRunStatus::Paused => {
                other.pause_kind != Some(crate::model::AutomationPauseKind::BeforeNextTask)
            }
            _ => false,
        };
        if !holds {
            continue;
        }
        if let Some(at) = action_held_by(conn, other.id)? {
            if at.action_id == Some(action_id) {
                return Ok(Some(ForRoom { action_id, behind: other.id }));
            }
            continue;
        }
        if other.status != AutomationRunStatus::Running {
            continue;
        }
        let Waiting::Step(theirs) = next_def(conn, other.id)? else { continue };
        if !theirs.one_at_a_time || theirs.action_id != Some(action_id) {
            continue;
        }
        if crate::ops::automation_builtin::waiting(conn, &other, &theirs)? {
            continue;
        }
        let place = (arrived(conn, &other)?, other.id);
        if place < mine && ahead.is_none_or(|first| place < first) {
            ahead = Some(place);
        }
    }
    Ok(ahead.map(|(_, behind)| ForRoom { action_id, behind }))
}

/// **The step whose action this run is inside**, or `None` where it stands between two actions. Inside
/// is its last step still under way, or left by a line that stays inside the action — the run is going
/// on to another of the action's steps. A step of a version older than the one the run points at is
/// behind it: the run starts afresh where its round starts.
fn action_held_by(conn: &Connection, run_id: i64) -> Result<Option<AutomationRunDef>> {
    let Some(last) = read::automation_run_steps_of(conn, run_id)?.pop() else { return Ok(None) };
    let Some(run) = read::automation_run(conn, run_id)? else { return Ok(None) };
    if last.automation_version != run.automation_version {
        return Ok(None);
    }
    let Some(def) = def_of(conn, &last)? else { return Ok(None) };
    let stays = match last.status {
        AutomationRunStepStatus::Running => true,
        _ => matches!(
            onward(conn, &def, last.exit_id)?,
            Onward::Go { line, .. } if line.picture == AutomationPictureOwner::Action
        ),
    };
    Ok(stays.then_some(def))
}

/// **When a run came to stand where it stands now**: when its last step ended; with none on the version
/// it points at, when it was pointed at that version — the pick-up after a pause before its next task,
/// or the start of a round on a newer one ([`AutomationRun::updated_at`], which pointing moves); and with
/// none at all, the launch. A pause at the end of an action moves nothing, so a run picked up from one
/// keeps the place it had.
fn arrived(conn: &Connection, run: &AutomationRun) -> Result<Timestamp> {
    Ok(match read::automation_run_steps_of(conn, run.id)?.pop() {
        Some(last) if last.automation_version == run.automation_version => last.ended_at.unwrap_or(last.updated_at),
        Some(_) => run.updated_at,
        None => run.started_at.unwrap_or(run.created_at),
    })
}

/// **The way a run has come on the task it is working** — the spots of the automation's picture it
/// passed, in the order it passed them, the spot it stands at now, and the steps it passed inside
/// that spot and the one it stands at ([`trail`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Trail {
    pub passed: Vec<Passed>,
    /// The placement whose step is under way, or the one the run is about to open or waiting on.
    /// `None` for a run that is not `running`, and where the step names no spot.
    pub at: Option<i64>,
    /// The steps the run passed inside the spot it is in, in the order it passed them — empty once it
    /// has left that spot, and before it opens one there. A step passed twice is two of these.
    pub steps: Vec<PassedStep>,
    /// The step under way, or the one the run is about to open or waiting on — the first step of the
    /// spot for a run that has not opened one there yet. `None` where [`Trail::at`] is `None`, and where the step
    /// names no step.
    pub step: Option<i64>,
}

/// **One pass through one step inside a spot**, keyed the way the action's picture keys its boxes
/// and lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PassedStep {
    /// `None` where the step names no step of the action.
    pub step_id: Option<i64>,
    pub status: AutomationRunStepStatus,
    /// The line on the action's picture the run walked from there to the next step. `None` while the
    /// step is under way, and where the run left the spot from it.
    pub edge_id: Option<i64>,
}

/// **One pass through one spot.** A spot passed twice — sent back to it by a review — is two of these,
/// in the order the run came to them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Passed {
    /// `None` where the step names no spot.
    pub placement_id: Option<i64>,
    /// How the last step the run opened there stands.
    pub status: AutomationRunStepStatus,
    /// The action's way out the run left the spot by — the id the automation's picture keys its lines
    /// by. `None` while the run is still inside the spot, and where it left by no way out of the action.
    pub exit_id: Option<i64>,
    /// The line on the automation's picture the run walked from there — one going on to another spot,
    /// or one ending the run. `None` while the run is still inside the spot, and where nothing was drawn
    /// after the way out it left by.
    pub edge_id: Option<i64>,
}

/// **The spots a run has passed on the task it is working, and where it is now** — what the picture
/// on a run's pane lights up.
///
/// Only the stretch the run is in counts ([`read::automation_run_task_last`]): the step that takes the
/// next task opens a new one, so what lights up starts again with each task. The steps inside one
/// spot fold into one pass, so the picture — which draws spots, not steps — reads one box per pass;
/// the steps of the spot the run is in are kept beside them, for the action's picture inside it.
/// Read off the version each step ran on, the same as the run goes on by them (`AMB-D-961`).
pub fn trail(conn: &Connection, run_id: i64) -> Result<Trail> {
    let Some(run) = read::automation_run(conn, run_id)? else {
        return Err(not_found("run", run_id));
    };
    let walked = read::automation_run_steps_of(conn, run_id)?;
    let defs = defs_named(conn, &run, &walked)?;
    let mut passed: Vec<Passed> = Vec::new();
    let mut steps: Vec<PassedStep> = Vec::new();
    // Whether the run is still in the spot of the last pass — its step is under way, or went on to
    // another of the action's.
    let mut open = false;
    if let Some(stretch) = read::automation_run_task_last(conn, run_id)? {
        // Whether the last pass is still inside its spot — its step went on to another of the action's.
        let mut inside = false;
        for step in walked.iter().filter(|step| step.run_task_id == Some(stretch.id)) {
            let Some(def) = defs.get(&step.def_key()) else { continue };
            let taken = match step.exit_id {
                Some(id) => {
                    let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).map_err(Error::from)?;
                    exits.into_iter().find(|exit| exit.id == id)
                }
                None => None,
            };
            let then = taken.as_ref().and_then(|exit| exit.then.as_ref());
            let stays = then.is_some_and(|line| {
                line.picture == AutomationPictureOwner::Action && line.ends == AutomationEnds::Go
            });
            let pass = Passed {
                placement_id: def.placement_id,
                status: step.status,
                exit_id: taken.as_ref().filter(|_| !stays).and_then(|exit| exit.returns_to),
                edge_id: then
                    .filter(|line| line.picture == AutomationPictureOwner::Automation)
                    .map(|line| line.edge_id),
            };
            let walked = PassedStep {
                step_id: def.step_id,
                status: step.status,
                edge_id: then.filter(|_| stays).map(|line| line.edge_id),
            };
            match passed.last_mut() {
                Some(last) if inside && last.placement_id == pass.placement_id => *last = pass,
                _ => {
                    passed.push(pass);
                    steps.clear();
                }
            }
            steps.push(walked);
            inside = stays;
            open = stays || step.status == AutomationRunStepStatus::Running;
        }
    }
    if !open {
        steps.clear();
    }
    let (at, step) = match walked.last() {
        Some(last) if last.status == AutomationRunStepStatus::Running => defs
            .get(&last.def_key())
            .map_or((None, None), |def| (def.placement_id, def.step_id)),
        _ => match next_def(conn, run_id)? {
            Waiting::Step(def) => (def.placement_id, def.step_id),
            Waiting::Nothing | Waiting::NoWayOn => (None, None),
        },
    };
    Ok(Trail { passed, at, steps, step })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AutomationAction, AutomationEdge, AutomationPlacement};
    use crate::ops::automation::{self, EdgeTarget, NewAutomation, NewRole, NewScript, NewStep};
    use crate::ops::automation_builtin_take::TAKEN;
    use crate::ops::test_support::{
        exit_id, give_to, mk_exit, mk_in, mk_out, mk_placed, mk_project, only_step, start_at, with_tx,
    };
    // A launch reads only a saved version, so the tests here launch what they have drawn by saving it
    // first. A test of what a launch reads names `super::launch` itself.
    use crate::ops::test_support::{fire_saved as fire, fired_run, launch_saved as launch, start_saved as start};

    fn mk_automation(tx: &WriteTx<'_>, name: &str) -> Automation {
        let project = mk_project(tx, "amenbo");
        automation::add(tx, project, NewAutomation { name: name.into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
            .expect("add automation")
    }

    /// What every test here starts from: one automation whose role starts its round at the built-in that
    /// takes a task (`AMB-D-1123`), one action of one step that works on it, the built-in that closes it,
    /// and the end of the run — every way out decided. It launches as it stands, so each test can take one
    /// thing back off and watch the check find it. What is handed back is the action that works, and its
    /// placement.
    fn launchable(tx: &WriteTx<'_>) -> (Automation, AutomationAction, AutomationPlacement) {
        let automation = mk_automation(tx, "1件やりきる");
        let taking = takes_first(tx, &automation);
        let (action, placement) = mk_placed(tx, &automation, "直す", "fix it", "claude");
        automation::edge_add(
            tx,
            AutomationPictureOwner::Automation,
            taking.id,
            Some(TAKEN),
            EdgeTarget::Go(placement.id),
            None,
        )
        .expect("take → work");
        crate::ops::test_support::mk_closed_after(tx, &automation, placement.id, None);
        // Nothing is written for the error way out: it is carried from birth and halts unless
        // somebody says otherwise, which is what `an_error_way_out_nobody_answered_for_is_not_open`
        // holds this to.
        start_at(tx, automation.id, taking.id);
        (automation, action, placement)
    }

    /// **The built-in that takes a task, placed on `automation`** — the only thing that takes one
    /// (`AMB-D-964`). With nothing to take, the run ends before it; what follows a task taken is the
    /// caller's to draw.
    fn takes_first(tx: &WriteTx<'_>, automation: &Automation) -> AutomationPlacement {
        let take = crate::ops::automation_builtin::action(tx, "take_task").expect("the built-in's action");
        automation::placement_add(tx, automation.id, take.id).expect("place it")
    }

    /// Declare a `task_take` output on one way out of a person's own action — what a store written
    /// before that was refused can hold (`AMB-D-964`), past the refusal the way the tests of the run
    /// side draw one ([`mk_out`]).
    fn takes_task_on(tx: &WriteTx<'_>, action: &AutomationAction, exit_name: Option<&str>) {
        mk_out(tx, action, exit_name, "タスク", AutomationPortKind::TaskTake, true);
    }

    /// Name a model for the one step an action holds, where it is placed — the agent stays the one
    /// chosen there.
    fn names_model(
        tx: &WriteTx<'_>,
        placement: &AutomationPlacement,
        action: &AutomationAction,
        model: &str,
    ) {
        let step = only_step(tx, action);
        let chosen = read::automation_placement_step_for(tx.conn(), placement.id, step.id)
            .expect("read the choice")
            .expect("an agent chosen");
        automation::placement_step_set(tx, placement.id, step.id, &chosen.agent, Some(model))
            .expect("name a model");
    }

    /// The machine every test launches on: one that can start `claude`, with a window
    /// open.
    fn here<'a>(startable: &'a [String]) -> Launcher<'a> {
        Launcher {
            default_agent: None,
            startable: Some(startable),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        }
    }

    fn claude() -> Vec<String> {
        vec!["claude".to_string()]
    }

    #[test]
    fn a_finished_automation_passes_the_check_and_launches_running() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
            );
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            assert_eq!(run.status, AutomationRunStatus::Running);
            assert!(run.started_at.is_some(), "a launch starts on the spot");
            assert_eq!(run.project_id, automation.project_id);
        });
    }

    #[test]
    fn an_automation_with_nothing_placed_on_it_says_only_that() {
        with_tx(|tx| {
            let automation = mk_automation(tx, "空");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::NoSteps],
                "nothing else is worth saying about it",
            );
        });
    }

    /// **With no role naming where its round starts, every role starting nowhere is what is said**
    /// (`AMB-D-1123`) — a role's round starts only where it names, and the first thing placed, an agent's
    /// step here, is no start for one.
    #[test]
    fn an_automation_with_nowhere_to_start_says_only_that() {
        with_tx(|tx| {
            let automation = mk_automation(tx, "1件やりきる");
            let (_, placement) = mk_placed(tx, &automation, "取る", "take one", "claude");
            automation::edge_add(
                tx,
                AutomationPictureOwner::Automation,
                placement.id,
                None,
                EdgeTarget::Done,
                None,
            )
            .expect("edge");
            let nowhere = Unmet::RoleStartsNowhere { role: "1件やりきるの係".into() };
            assert_eq!(checked(tx, &automation), vec![nowhere.clone()]);
            assert_eq!(nowhere.placement(), None);
            assert_eq!(nowhere.code(), ErrorCode::NotReadyAutomationRoleStartsNowhere);
            let msg = nowhere.msg();
            let named: Vec<(&str, &str)> = msg.fields().iter().collect();
            assert_eq!(named, vec![("role", "1件やりきるの係")]);
        });
    }

    /// The one role an automation is born with ([`automation::born_role`]).
    fn born(tx: &WriteTx<'_>, automation: &Automation) -> crate::model::AutomationRole {
        read::automation_roles_of(tx.conn(), automation.id).expect("roles").remove(0)
    }

    /// **Nobody chosen to file a failed round to is refused** — by the check, by a launch and by a save —
    /// and said beside the two reasons that otherwise answer alone. Choosing a person, or one of the
    /// automation's own roles, is what lets it go.
    #[test]
    fn an_automation_with_nobody_to_file_a_failed_round_to_is_refused() {
        use crate::model::FailuresTo;
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let empty = automation::add(tx, project, NewAutomation { name: "空".into(), ..Default::default() })
                .expect("add automation");
            assert_eq!(empty.failures_to, None, "born with nobody unless somebody is named");
            assert_eq!(
                check(tx.conn(), empty.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::NoFailuresTo, Unmet::NoSteps],
            );

            let (automation, _, _) = launchable(tx);
            automation::update(tx, automation.id, None, None, None, Some(None), None).expect("leave it unsaid");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::NoFailuresTo],
            );
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("nobody to file to");
            assert_eq!(refused.error_code(), ErrorCode::NotReadyAutomation, "{refused}");
            assert!(refused.to_string().contains("failed round"), "{refused}");
            let refused = automation::save(tx, automation.id, None).expect_err("a save asks the same");
            assert!(matches!(refused, Error::NotReady(_)), "{refused}");
            assert_eq!(Unmet::NoFailuresTo.placement(), None);
            assert_eq!(Unmet::NoFailuresTo.code(), ErrorCode::NotReadyAutomationNoFailuresTo);

            let start = born(tx, &automation).entry_placement_id;
            let role = automation::role_add(
                tx,
                automation.id,
                automation::NewRole { name: "見る".into(), entry_placement_id: start, ..Default::default() },
            )
            .expect("a role");
            let to_role = Some(Some(FailuresTo::Role { role_id: role.id }));
            automation::update(tx, automation.id, None, None, None, to_role, None).expect("to the role");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);
            launch(tx, automation.id, &here(&claude())).expect("launch");
        });
    }

    /// **An axis the project requires that the failed round's classification gives no value is refused**
    /// — by the check, by a launch and by a save, once per axis and beside nobody being chosen to file to
    /// — while writing the classification itself is not. Naming a value on each is what lets it go. A
    /// value of another project's, two values of one axis and a closed value are refused where they are
    /// written. Removing a value the classification names takes it off, or moves it where the value's
    /// tasks move.
    #[test]
    fn a_required_axis_the_failed_rounds_classification_leaves_empty_is_refused() {
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let project = automation.project_id;
            let named = |name: &str| NewDimension { name: name.into(), ..Default::default() };
            // An axis is required only once it offers a value.
            let require = |tx: &WriteTx<'_>, axis: i64| {
                dimension::update(tx, axis, None, None, None, None, None, None, Some(true), None, None, None)
                    .expect("required");
            };
            let theme = dimension::add(tx, project, named("テーマ")).expect("an axis");
            let first = dimension::value_add(tx, theme.id, "画面", None).expect("a value");
            let second = dimension::value_add(tx, theme.id, "記録", None).expect("a value");
            require(tx, theme.id);
            let closable = NewDimension { role: crate::model::DimensionRole::Closable, ..named("作業種別") };
            let kind = dimension::add(tx, project, closable).expect("an axis");
            let build = dimension::value_add(tx, kind.id, "実装", None).expect("a value");
            let closed = dimension::value_add(tx, kind.id, "調査", None).expect("a value");
            dimension::value_set_closed(tx, closed.id, true).expect("close it");
            require(tx, kind.id);
            let empty = |axis: &str| Unmet::FailureAxisEmpty { axis: axis.into() };

            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![empty("テーマ"), empty("作業種別")],
            );
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("no value on a required axis");
            assert_eq!(refused.error_code(), ErrorCode::NotReadyAutomation, "{refused}");
            assert!(refused.to_string().contains("テーマ"), "{refused}");
            let refused = automation::save(tx, automation.id, None).expect_err("a save asks the same");
            assert!(matches!(refused, Error::NotReady(_)), "{refused}");
            assert_eq!(empty("テーマ").placement(), None);
            assert_eq!(empty("テーマ").code(), ErrorCode::NotReadyAutomationFailureAxisEmpty);

            let written = automation::update(tx, automation.id, None, None, None, Some(None), Some(&[first.id][..]))
                .expect("one axis at a time is written");
            assert_eq!(written.failure_values.len(), 1);
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::NoFailuresTo, empty("作業種別")],
                "both said together",
            );

            let other = mk_project(tx, "other");
            let elsewhere = dimension::add(tx, other, named("テーマ")).expect("an axis");
            let theirs = dimension::value_add(tx, elsewhere.id, "画面", None).expect("a value");
            let both = [first.id, theirs.id];
            automation::update(tx, automation.id, None, None, None, None, Some(&both[..]))
                .expect_err("another project's value");
            let both = [first.id, second.id];
            automation::update(tx, automation.id, None, None, None, None, Some(&both[..]))
                .expect_err("two values of one axis");
            let both = [first.id, closed.id];
            automation::update(tx, automation.id, None, None, None, None, Some(&both[..]))
                .expect_err("a closed value");
            let kept: Vec<i64> = read::automation(tx.conn(), automation.id)
                .expect("read")
                .expect("there")
                .failure_values
                .iter()
                .map(|v| v.value_id)
                .collect();
            assert_eq!(kept, vec![first.id], "a refusal writes nothing");

            let both = [first.id, build.id];
            let to = Some(Some(crate::model::FailuresTo::Human));
            automation::update(tx, automation.id, None, None, None, to, Some(&both[..])).expect("both axes");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);
            launch(tx, automation.id, &here(&claude())).expect("launch");

            dimension::value_delete(tx, first.id, Some(second.id)).expect("move what is on it");
            let values_on = |tx: &WriteTx<'_>| -> Vec<i64> {
                read::automation(tx.conn(), automation.id)
                    .expect("read")
                    .expect("there")
                    .failure_values
                    .iter()
                    .map(|v| v.value_id)
                    .collect()
            };
            assert_eq!(values_on(tx), vec![second.id, build.id], "moved where the tasks move");
            dimension::delete(tx, kind.id).expect("the axis goes");
            assert_eq!(values_on(tx), vec![second.id], "and its value with it");
        });
    }

    /// **An automation kept only to be written out is refused**, with that one reason and no other, by
    /// the check and by a launch — however ready its picture is.
    #[test]
    fn an_automation_kept_only_to_be_written_out_is_refused() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let old = crate::model::Automation { export_only: true, failures_to: None, ..automation.clone() };
            crate::ops::emit_update(
                tx,
                crate::store_engine::record::automation(&automation),
                crate::store_engine::record::automation(&old),
            )
            .expect("written before automations had roles");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::ExportOnly],
                "nothing else is worth saying about it",
            );
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("kept only to be written out");
            assert_eq!(refused.error_code(), ErrorCode::NotReadyAutomation, "{refused}");
            assert!(refused.to_string().contains("automation export"), "{refused}");
            assert_eq!(Unmet::ExportOnly.placement(), None);
            assert_eq!(Unmet::ExportOnly.code(), ErrorCode::NotReadyAutomationExportOnly);
        });
    }

    /// **An action still being written is refused** (`AMB-D-1005`), and saving it, which finishes it, is
    /// what lets the automation go.
    #[test]
    fn a_placement_standing_on_an_action_still_being_written_is_refused_until_it_is_finished() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let before = crate::store_engine::read::automation_action(tx.conn(), action.id)
                .expect("read it")
                .expect("there");
            let draft = crate::model::AutomationAction { draft: true, ..before.clone() };
            crate::ops::emit_update(
                tx,
                crate::store_engine::record::automation_action(&before),
                crate::store_engine::record::automation_action(&draft),
            )
            .expect("mark it as still being written");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::ActionDraft { action: "直す".into(), placement: placement.id }],
            );

            automation::action_save(tx, action.id).expect("save it");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
            );
        });
    }

    /// **An action with nothing to open is refused** (`AMB-D-949`). A placement of it is drawn on the
    /// picture like any other, and a run reaching it would have no terminal to put up.
    #[test]
    fn a_placement_standing_on_an_action_with_no_step_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            automation::action_set_entry(tx, action.id, None).expect("take the entry off");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::ActionEmpty { action: "直す".into(), placement: Some(placement.id) }],
            );
        });
    }

    /// **A role that names no start is refused once another role names one** (`AMB-D-1123`): its seats
    /// would have nowhere to start a round. The entry no longer stands in for it.
    #[test]
    fn a_role_that_starts_nowhere_is_refused() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            assert_eq!(checked(tx, &automation), vec![], "the one role starts where the task is taken");

            automation::role_add(tx, automation.id, NewRole { name: "見る".into(), ..NewRole::default() })
                .expect("a role starting nowhere");
            assert_eq!(checked(tx, &automation), vec![Unmet::RoleStartsNowhere { role: "見る".into() }]);
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("refused");
            assert!(refused.to_string().contains("'見る' starts its round nowhere"), "{refused}");
        });
    }

    /// **A role starting its round anywhere but the built-in that takes a task is refused**
    /// (`AMB-D-1123`), named by the placement it starts at. A run starts there all the same, so what is
    /// reachable is walked from there.
    #[test]
    fn a_role_that_starts_at_what_takes_no_task_is_refused() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            start_at(tx, automation.id, placement.id);
            let role = born(tx, &automation);
            let refused = Unmet::RoleStartTakesNoTask {
                role: role.name.clone(),
                step: "直す".into(),
                builtin: None,
                placement: placement.id,
            };
            // The take the role started at before stands where no role starts now — a reason of its own.
            let unmet = checked(tx, &automation);
            assert!(
                matches!(unmet.as_slice(), [first, Unmet::TakeTaskOffStart { .. }] if *first == refused),
                "{unmet:?}",
            );
            assert_eq!(refused.placement(), Some(placement.id));
            assert_eq!(refused.code(), ErrorCode::NotReadyAutomationRoleStartTakesNoTask);
            let id = placement.id.to_string();
            let msg = refused.msg();
            let named: Vec<(&str, &str)> = msg.fields().iter().collect();
            assert_eq!(named, vec![("placement", id.as_str()), ("role", role.name.as_str()), ("step", "直す")]);
        });
    }

    /// Have the role `automation` was born with start by a trigger, at `placement`.
    fn started_by_a_trigger(tx: &WriteTx<'_>, automation: &Automation, placement: i64) -> crate::model::AutomationRole {
        let change = automation::RoleChange {
            starts_by: Some(RoleStart::Trigger),
            entry_placement_id: Some(Some(placement)),
            ..automation::RoleChange::default()
        };
        automation::role_update(tx, born(tx, automation).id, change).expect("start by a trigger, there")
    }

    /// **A role started by a trigger starting its round at the built-in that takes a task is refused**
    /// (`AMB-D-1127`, `AMB-D-1132`): a trigger files no task for it to take there.
    #[test]
    fn a_role_started_by_a_trigger_that_starts_at_what_takes_a_task_is_refused() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let taking = born(tx, &automation).entry_placement_id.expect("where it starts");
            let role = started_by_a_trigger(tx, &automation, taking);
            let take = read::automation_action(tx.conn(), born_action(tx, taking)).expect("read").expect("action");
            let refused = Unmet::RoleStartTakesTask {
                role: role.name.clone(),
                step: take.name.clone(),
                builtin: Some(TAKE_TASK.key.into()),
                placement: taking,
            };
            assert_eq!(checked(tx, &automation), vec![refused.clone()]);
            assert_eq!(refused.placement(), Some(taking));
            assert_eq!(refused.code(), ErrorCode::NotReadyAutomationRoleStartTakesTask);
            let id = taking.to_string();
            let msg = refused.msg();
            let named: Vec<(&str, &str)> = msg.fields().iter().collect();
            assert_eq!(
                named,
                vec![
                    ("builtin", TAKE_TASK.key),
                    ("placement", id.as_str()),
                    ("role", role.name.as_str()),
                    ("step", take.name.as_str())
                ]
            );
        });
    }

    /// The action standing on a placement.
    fn born_action(tx: &WriteTx<'_>, placement: i64) -> i64 {
        read::automation_placement(tx.conn(), placement).expect("read").expect("placement").action_id
    }

    /// **A role started by a trigger starts anywhere but the built-in that takes a task**, and its round
    /// is refused where it reaches a built-in that works on the run's task before taking one
    /// (`AMB-D-1127`). Filing a task and taking it on the way is what lets the round go on to close it.
    #[test]
    fn a_round_started_by_a_trigger_may_not_reach_what_needs_a_task_before_taking_one() {
        use crate::ops::automation_builtin_make::{MADE_AND_TAKEN, TAKE_IT, TITLE, WHAT_THEN};
        with_tx(|tx| {
            let automation = mk_automation(tx, "次の仕事を決める");
            let (look, looking) = mk_placed(tx, &automation, "決める", "decide the next work", "claude");
            let role = started_by_a_trigger(tx, &automation, looking.id);
            assert_eq!(checked(tx, &automation), vec![Unmet::OpenExit {
                step: "決める".into(),
                exit: crate::model::DONE_EXIT.into(),
                builtin: None,
                placement: Some(looking.id),
                inside: None,
            }], "it starts where it is set to, at what takes no task");

            let close = crate::ops::test_support::mk_closed_after(tx, &automation, looking.id, None);
            let closing = read::automation_action(tx.conn(), close.action_id).expect("read").expect("action");
            let refused = Unmet::NeedsTaskNotTaken {
                role: role.name.clone(),
                step: closing.name.clone(),
                builtin: Some(crate::ops::automation_builtin_close::CLOSE_TASK.key.into()),
                placement: close.id,
            };
            assert_eq!(checked(tx, &automation), vec![refused.clone()]);
            assert_eq!(refused.placement(), Some(close.id));
            assert_eq!(refused.code(), ErrorCode::NotReadyAutomationNeedsTaskNotTaken);

            let on = AutomationPictureOwner::Automation;
            let line = read::automation_edge_for_exit(
                tx.conn(),
                on,
                looking.id,
                exit_id(tx, crate::model::AutomationOwner::Action, look.id, None),
            )
            .expect("read")
            .expect("the line to the close");
            automation::edge_delete(tx, line.id).expect("unhook the close");
            let make = crate::ops::automation_builtin::action(tx, "make_task").expect("the built-in's action");
            let making = automation::placement_add(tx, automation.id, make.id).expect("place it");
            automation::cfg_set(tx, making.id, WHAT_THEN, Some(&serde_json::to_string(TAKE_IT).expect("json")))
                .expect("take it");
            mk_out(tx, &look, None, TITLE, AutomationPortKind::Value, true);
            automation::wire_add(tx, on, looking.id, None, TITLE, making.id, TITLE).expect("the title");
            automation::edge_add(tx, on, looking.id, None, EdgeTarget::Go(making.id), None).expect("decide → file");
            automation::edge_add(tx, on, making.id, Some(MADE_AND_TAKEN), EdgeTarget::Go(close.id), None)
                .expect("file and take → close");
            assert_eq!(checked(tx, &automation), vec![], "the close comes after a task is taken");
        });
    }

    /// **A line back to where a role starts with the task still open is refused** (`AMB-D-967`): a role
    /// starts at the built-in that takes a task, so going back there takes another one.
    #[test]
    fn a_line_back_to_where_the_role_starts_with_the_task_open_is_refused() {
        with_tx(|tx| {
            let (automation, taking, _, working) = taken_then_worked(tx);
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, working.id, None, EdgeTarget::Go(taking.id), None).expect("back to the start");
            let unmet = checked(tx, &automation);
            assert!(
                matches!(
                    unmet.as_slice(),
                    [Unmet::LeavesTaskOpen { to: Some(_), to_builtin: Some(key), placement, .. }]
                        if key == TAKE_TASK.key && *placement == working.id
                ),
                "{unmet:?}",
            );
        });
    }

    /// **The built-in that takes a task, placed partway through a role, is refused for where it stands**
    /// (`AMB-D-1132`) — and only for that: the line going on to it is not also refused as one that
    /// leaves the task open.
    #[test]
    fn a_take_placed_partway_through_a_role_is_refused_for_where_it_stands() {
        with_tx(|tx| {
            let (automation, _, _, working) = taken_then_worked(tx);
            let again = takes_first(tx, &automation);
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, working.id, None, EdgeTarget::Go(again.id), None).expect("work → take");
            let take = read::automation_action(tx.conn(), again.action_id).expect("read").expect("the built-in's action");
            let refused = Unmet::TakeTaskOffStart {
                step: take.name.clone(),
                builtin: Some(TAKE_TASK.key.into()),
                placement: again.id,
            };
            assert_eq!(checked(tx, &automation), vec![refused.clone()]);
            assert_eq!(refused.placement(), Some(again.id));
            assert_eq!(refused.code(), ErrorCode::NotReadyAutomationTakeTaskOffStart);
            let id = again.id.to_string();
            let msg = refused.msg();
            let named: Vec<(&str, &str)> = msg.fields().iter().collect();
            assert_eq!(
                named,
                vec![("builtin", TAKE_TASK.key), ("placement", id.as_str()), ("step", take.name.as_str())],
            );
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("refused");
            assert!(refused.to_string().contains("can only stand where a role starts"), "{refused}");
        });
    }

    /// **One that no line reaches is refused all the same** (`AMB-D-1132`): it is refused for standing
    /// there, not for what a run would meet.
    #[test]
    fn a_take_standing_where_no_role_starts_is_refused_though_nothing_reaches_it() {
        with_tx(|tx| {
            let (automation, _, _, working) = taken_then_worked(tx);
            let close = crate::ops::automation_builtin::action(tx, "close_task").expect("close");
            let closing = automation::placement_add(tx, automation.id, close.id).expect("place close");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, working.id, None, EdgeTarget::Go(closing.id), None).expect("work → close");
            automation::edge_add(tx, on, closing.id, None, EdgeTarget::Done, None).expect("close → end");
            assert_eq!(checked(tx, &automation), vec![], "the take stands where the role starts");

            let aside = takes_first(tx, &automation);
            let unmet = checked(tx, &automation);
            assert!(
                matches!(unmet.as_slice(), [Unmet::TakeTaskOffStart { placement, .. }] if *placement == aside.id),
                "{unmet:?}",
            );
        });
    }

    /// A task is taken by the built-in and worked by the next placement; what follows the work is each
    /// test's to draw.
    fn taken_then_worked(tx: &WriteTx<'_>) -> (Automation, AutomationPlacement, AutomationAction, AutomationPlacement) {
        let automation = mk_automation(tx, "閉じ忘れ");
        let taking = takes_first(tx, &automation);
        let (work, working) = mk_placed(tx, &automation, "直す", "fix it", "claude");
        let on = AutomationPictureOwner::Automation;
        automation::edge_add(tx, on, taking.id, Some(TAKEN), EdgeTarget::Go(working.id), None).expect("take → work");
        start_at(tx, automation.id, taking.id);
        (automation, taking, work, working)
    }

    fn checked(tx: &WriteTx<'_>, automation: &Automation) -> Vec<Unmet> {
        check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check")
    }

    /// **A line that ends the run with the task still open is refused** (`AMB-D-967`), named by the way
    /// out it leaves by.
    #[test]
    fn a_line_that_ends_the_run_with_the_task_open_is_refused() {
        with_tx(|tx| {
            let (automation, _, _, working) = taken_then_worked(tx);
            automation::edge_add(tx, AutomationPictureOwner::Automation, working.id, None, EdgeTarget::Done, None)
                .expect("work → end");
            assert_eq!(
                checked(tx, &automation),
                vec![Unmet::LeavesTaskOpen {
                    step: "直す".into(),
                    exit: crate::model::DONE_EXIT.into(),
                    to: None,
                    builtin: None,
                    to_builtin: None,
                    placement: working.id,
                    inside: None,
                }],
            );
        });
    }

    /// **A line that goes on to take another task with this one open is refused**, naming where it goes.
    #[test]
    fn a_line_that_takes_another_task_with_this_one_open_is_refused() {
        with_tx(|tx| {
            let (automation, taking, _, working) = taken_then_worked(tx);
            automation::edge_add(
                tx,
                AutomationPictureOwner::Automation,
                working.id,
                None,
                EdgeTarget::Go(taking.id),
                None,
            )
            .expect("work → take again");
            let take = read::automation_action(tx.conn(), taking.action_id).expect("read").expect("the built-in's action");
            assert_eq!(
                checked(tx, &automation),
                vec![Unmet::LeavesTaskOpen {
                    step: "直す".into(),
                    exit: crate::model::DONE_EXIT.into(),
                    to: Some(take.name),
                    builtin: None,
                    to_builtin: Some("take_task".into()),
                    placement: working.id,
                    inside: None,
                }],
            );
        });
    }

    /// **Closing the task, or calling a person, settles it** — and from the close the run may go back
    /// for the next one.
    #[test]
    fn closing_the_task_or_calling_a_person_settles_it() {
        with_tx(|tx| {
            let (automation, taking, work, working) = taken_then_worked(tx);
            let stuck = automation::exit_add(tx, AutomationOwner::Action, work.id, Some("人に聞く"))
                .expect("exit");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, working.id, Some(&stuck.name), EdgeTarget::Halt, None)
                .expect("call a person");
            let close = crate::ops::test_support::mk_closed_after(tx, &automation, working.id, None);
            // The close goes back to take the next one rather than on to the end.
            let closed = read::automation_edge_for_exit(
                tx.conn(),
                on,
                close.id,
                exit_id(tx, AutomationOwner::Action, close.action_id, None),
            )
            .expect("read")
            .expect("the close's line");
            automation::edge_delete(tx, closed.id).expect("unhook the end");
            automation::edge_add(tx, on, close.id, None, EdgeTarget::Go(taking.id), None).expect("close → take");
            assert_eq!(checked(tx, &automation), vec![]);
        });
    }

    /// **A start that files a task has nothing reaching its title** (`AMB-D-1123`): what a launch is
    /// handed is filed as a task before the run starts, so nothing is handed to where a round starts.
    #[test]
    fn a_start_that_files_a_task_has_nothing_reaching_its_title() {
        with_tx(|tx| {
            use crate::ops::automation_builtin_make::{MADE_AND_TAKEN, TAKE_IT, TITLE, WHAT_THEN};
            let automation = mk_automation(tx, "起票してやりきる");
            let make = crate::ops::automation_builtin::action(tx, "make_task").expect("the built-in's action");
            let making = automation::placement_add(tx, automation.id, make.id).expect("place it");
            automation::cfg_set(tx, making.id, WHAT_THEN, Some(&serde_json::to_string(TAKE_IT).expect("json")))
                .expect("take it");
            let (_, working) = mk_placed(tx, &automation, "直す", "fix it", "claude");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, making.id, Some(MADE_AND_TAKEN), EdgeTarget::Go(working.id), None)
                .expect("file → work");
            crate::ops::test_support::mk_closed_after(tx, &automation, working.id, None);
            start_at(tx, automation.id, making.id);
            let unmet = checked(tx, &automation);
            assert!(
                unmet.iter().any(|u| matches!(
                    u,
                    Unmet::UnwiredInput { port, placement, .. } if port == TITLE && *placement == Some(making.id)
                )),
                "{unmet:?}",
            );
        });
    }

    /// **A line back within one task is not asked about** — a review sending the work back is walked
    /// once, and what counts is that every way out of the task closes it.
    #[test]
    fn a_line_back_within_the_task_is_not_asked_about() {
        with_tx(|tx| {
            let (automation, _, _, working) = taken_then_worked(tx);
            let (review, reviewing) = mk_placed(tx, &automation, "見る", "review it", "claude");
            mk_exit(tx, &review, "戻す");
            let on = AutomationPictureOwner::Automation;
            automation::edge_add(tx, on, working.id, None, EdgeTarget::Go(reviewing.id), None).expect("work → review");
            automation::edge_add(tx, on, reviewing.id, Some("戻す"), EdgeTarget::Go(working.id), None)
                .expect("review → back to work");
            crate::ops::test_support::mk_closed_after(tx, &automation, reviewing.id, None);
            assert_eq!(checked(tx, &automation), vec![]);
        });
    }

    /// **A person's own action handing on the task a run works is refused** (`AMB-D-964`), named by the
    /// way out that declares it. Only a built-in takes that task, and declaring one is refused while
    /// building — a store written before that can still hold one, and a run would stand still at it.
    ///
    /// The step inside declares it too, under the same name, and that is said once.
    #[test]
    fn a_way_out_of_a_person_s_own_action_handing_on_the_task_is_refused() {
        with_tx(|tx| {
            let automation = mk_automation(tx, "自分で取る");
            let (action, placement) = mk_placed(tx, &automation, "取る", "take one", "claude");
            takes_task_on(tx, &action, None);
            crate::ops::test_support::mk_closed_after(tx, &automation, placement.id, None);
            start_at(tx, automation.id, placement.id);
            let refused = Unmet::HandsOnTaskTaken {
                step: "取る".into(),
                exit: crate::model::DONE_EXIT.into(),
                placement: placement.id,
            };
            // Where the role starts, it is no built-in that takes a task either (`AMB-D-1123`).
            let elsewhere = Unmet::RoleStartTakesNoTask {
                role: "自分で取るの係".into(),
                step: "取る".into(),
                builtin: None,
                placement: placement.id,
            };
            assert_eq!(checked(tx, &automation), vec![elsewhere, refused.clone()]);
            assert!(refused.say().contains("take_task"), "{}", refused.say());

            let err = launch(tx, automation.id, &here(&claude())).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a launch that cannot go ahead is not_ready") };
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![
                    Some(ErrorCode::NotReadyAutomationRoleStartTakesNoTask),
                    Some(ErrorCode::NotReadyAutomationHandsOnTaskTaken),
                ],
            );
            let named: Vec<(&str, &str)> = msg.parts()[1].fields().iter().collect();
            let id = placement.id.to_string();
            assert_eq!(named, vec![("placement", id.as_str()), ("step", "取る"), ("exit", crate::model::DONE_EXIT)]);
        });
    }

    /// **A step inside the action handing it on is refused on its own**, where the action's way out
    /// declares nothing — the step is what could never leave by it.
    #[test]
    fn a_step_inside_a_person_s_own_action_handing_on_the_task_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            let exit = exit_id(tx, AutomationOwner::Step, step.id, None);
            crate::ops::automation::declare_port(
                tx,
                AutomationPortOwner::Exit,
                exit,
                AutomationPortDirection::Out,
                "タスク",
                AutomationPortKind::TaskTake,
                true,
            )
            .expect("declared past the refusal");
            assert_eq!(
                checked(tx, &automation),
                vec![Unmet::HandsOnTaskTaken {
                    step: "直す".into(),
                    exit: crate::model::DONE_EXIT.into(),
                    placement: placement.id,
                }],
            );
        });
    }

    #[test]
    fn a_way_out_with_nothing_after_it_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let exit =
                automation::exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある"))
                    .expect("exit");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::OpenExit {
                    step: "直す".into(),
                    exit: exit.name.clone(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: None,
                }],
                "it saves while building, and is refused at launch",
            );
        });
    }

    #[test]
    fn an_error_way_out_nobody_answered_for_is_not_open() {
        with_tx(|tx| {
            // `launchable` writes no edge on the error way out, so a check that asked for one would
            // refuse the automation every other test here launches.
            let (automation, _, _) = launchable(tx);
            let unmet =
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check");
            assert_eq!(unmet, vec![], "the error way out is carried from birth, not written");
        });
    }

    #[test]
    fn a_required_input_nothing_reaches_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            automation::port_add(
                tx,
                AutomationPortOwner::Action,
                action.id,
                AutomationPortDirection::In,
                "下書き",
                AutomationPortKind::Value,
                true,
            )
            .expect("port");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: None,
                }],
            );
        });
    }

    /// **A wire from the placement's own way out does not feed its input** (`AMB-T-5641`): the first
    /// time a run arrives nothing has left by it yet, so the input is empty and the run fails there on
    /// no_input. Reached from the entry is not enough — the far end has to be reached before this one.
    #[test]
    fn a_wire_from_the_placements_own_way_out_does_not_feed_its_input() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Action, action.id, None)
                .expect("read")
                .expect("way out");
            automation::port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "下書き",
                AutomationPortKind::Value,
                false,
            )
            .expect("out");
            automation::port_add(
                tx,
                AutomationPortOwner::Action,
                action.id,
                AutomationPortDirection::In,
                "下書き",
                AutomationPortKind::Value,
                true,
            )
            .expect("in");
            automation::wire_add(
                tx,
                AutomationPictureOwner::Automation,
                placement.id,
                None,
                "下書き",
                placement.id,
                "下書き",
            )
            .expect("wire back into itself");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: None,
                }],
                "the only wire into it comes back from its own way out",
            );
        });
    }

    /// **One check walks the picture once for each placement something is wired into, however many inputs
    /// it has** — two on the action and the same two on the step inside, here — and once more for what a
    /// run reaches at all. The lines are gone through when the picture is read and not again by the check.
    #[test]
    fn a_check_walks_the_picture_once_for_each_placement_wired_into() {
        use crate::ops::automation::EDGES_INDEXED;
        let on = AutomationPictureOwner::Automation;
        let value = AutomationPortKind::Value;
        let ports = ["下書き", "メモ"];
        for size in [50, 100, 200] {
            with_tx(|tx| {
                let automation = mk_automation(tx, "続けて直す");
                let taking = takes_first(tx, &automation);
                start_at(tx, automation.id, taking.id);
                let (writes, first) = mk_placed(tx, &automation, "書く", "write it", "claude");
                let (works, second) = mk_placed(tx, &automation, "直す", "fix it", "claude");
                for port in ports {
                    mk_out(tx, &writes, None, port, value, false);
                    mk_in(tx, &works, port, value, true);
                    mk_out(tx, &works, None, port, value, false);
                }
                automation::edge_add(tx, on, taking.id, Some(TAKEN), EdgeTarget::Go(first.id), None)
                    .expect("take → write");
                // The take, the write and the close are the three nothing is wired into.
                let wired_into = size - 3;
                let mut chain = vec![second.id];
                while chain.len() < wired_into {
                    let again = automation::placement_add(tx, automation.id, works.id).expect("place it again");
                    automation::placement_step_set(tx, again.id, only_step(tx, &works).id, "claude", None)
                        .expect("choose who carries it out");
                    chain.push(again.id);
                }
                let mut from = first.id;
                for &to in &chain {
                    automation::edge_add(tx, on, from, None, EdgeTarget::Go(to), None).expect("on to the next");
                    for port in ports {
                        automation::wire_add(tx, on, from, None, port, to, port).expect("wire");
                    }
                    from = to;
                }
                crate::ops::test_support::mk_closed_after(tx, &automation, from, None);

                EDGES_INDEXED.with(|n| n.set(0));
                let pic = Picture::read(tx.conn(), &automation).expect("read the picture");
                assert_eq!(pic.placements.len(), size);
                assert_eq!(EDGES_INDEXED.with(|n| n.get()), 1, "the lines are gone through once");
                PICTURE_WALKS.with(|n| n.set(0));
                let unmet = check_picture(tx.conn(), &automation, &pic, Some(&claude()), nothing_asked(), None)
                    .expect("check");
                assert_eq!(unmet, vec![], "every input is fed by the placement before it");
                assert_eq!(PICTURE_WALKS.with(|n| n.get()), wired_into + 1, "{size} placements");
                assert_eq!(EDGES_INDEXED.with(|n| n.get()), 1, "and not again by the check");
            });
        }
    }

    #[test]
    fn a_wire_from_a_placement_no_run_reaches_does_not_feed_an_input() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            // A second placement, wired into the worker's input but reached by nothing: the run would
            // walk straight past it, so what it hands on never arrives.
            let (orphan_action, orphan) = mk_placed(tx, &automation, "書く", "write it", "claude");
            let exit = read::automation_exit_by_name(
                tx.conn(),
                AutomationOwner::Action,
                orphan_action.id,
                None,
            )
            .expect("read")
            .expect("way out");
            automation::port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "下書き",
                AutomationPortKind::Value,
                false,
            )
            .expect("out");
            automation::port_add(
                tx,
                AutomationPortOwner::Action,
                action.id,
                AutomationPortDirection::In,
                "下書き",
                AutomationPortKind::Value,
                true,
            )
            .expect("in");
            automation::wire_add(
                tx,
                AutomationPictureOwner::Automation,
                orphan.id,
                None,
                "下書き",
                placement.id,
                "下書き",
            )
            .expect("wire");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: None,
                }],
                "and the orphan's own ways out are not checked either — no run reaches them",
            );
        });
    }

    #[test]
    fn a_required_setting_nobody_answered_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            automation::cfg_add(
                tx,
                action.id,
                "作業フォルダ",
                crate::model::AutomationCfgKind::Folder,
                true,
                None,
            )
            .expect("cfg");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnansweredCfg {
                    step: "直す".into(),
                    cfg: "作業フォルダ".into(),
                    builtin: None,
                    placement: placement.id,
                }],
                "the declaration is the action's and the answer is the placement's",
            );
            automation::cfg_set(tx, placement.id, "作業フォルダ", Some("\"~/work\"")).expect("answer");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);
        });
    }

    /// **An answer its setting no longer takes is refused at the launch** — here a choice taken off the
    /// list after it was answered, which the answer's own check could not see coming.
    #[test]
    fn an_answer_the_setting_does_not_take_is_refused_at_launch() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let cfg = automation::cfg_add(
                tx,
                action.id,
                "どれ",
                crate::model::AutomationCfgKind::Choice,
                false,
                Some(r#"["a","b"]"#),
            )
            .expect("cfg");
            automation::cfg_set(tx, placement.id, "どれ", Some(r#""b""#)).expect("answer");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);
            automation::cfg_update(tx, cfg.id, None, None, None, Some(Some(r#"["a"]"#))).expect("take b off");
            let unmet = check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check");
            assert!(
                matches!(
                    unmet.as_slice(),
                    [Unmet::MisansweredCfg { step, cfg, placement: p, .. }]
                        if step == "直す" && cfg == "どれ" && *p == placement.id
                ),
                "{unmet:?}",
            );
        });
    }

    /// **A step run in a clean room is refused on an agent Amenbo cannot start in one**
    /// (`AMB-D-1226`), whatever this machine has — Claude Code alone is, to begin with — and passes on
    /// the one that can.
    #[test]
    fn a_clean_room_step_is_refused_on_an_agent_with_no_clean_room_line() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = crate::ops::test_support::only_step(tx, &action);
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("run it in a clean room");
            let refused = |agent: &str| {
                vec![Unmet::CleanRoomUnsupported { step: "直す".into(), agent: agent.into(), placement: placement.id }]
            };
            for agent in ["codex-cli", "github-copilot", "gemini-cli", "opencode", "cursor", "claude"] {
                automation::placement_step_set(tx, placement.id, step.id, agent, None).expect("choose");
                let unmet = check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check");
                assert_eq!(unmet, refused(agent), "{agent}");
                assert_eq!(unmet[0].code(), ErrorCode::NotReadyAutomationCleanRoomUnsupported);
            }
            automation::placement_step_set(tx, placement.id, step.id, "claude-code", None).expect("choose");
            assert_eq!(check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check"), vec![]);
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(false))
                .expect("out of the clean room");
            automation::placement_step_set(tx, placement.id, step.id, "codex-cli", None).expect("choose");
            assert_eq!(
                check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check"),
                vec![],
                "a step not run in a clean room is started as it always was",
            );
        });
    }

    #[test]
    fn an_agent_this_machine_cannot_start_is_refused_and_an_unasked_machine_is_not() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            assert_eq!(
                check(tx.conn(), automation.id, Some(&[]), nothing_asked(), None).expect("check"),
                vec![Unmet::AgentMissing { step: "直す".into(), agent: "claude".into(), placement: placement.id }],
            );
            assert_eq!(
                check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check"),
                vec![],
                "a machine nobody asked is not a machine with nothing on it (AMB-D-792)",
            );
        });
    }

    /// **A second step inside an action**, put in on the line its first step leaves the action by — so
    /// the one it starts at goes on to this one, and this one is what leaves the action from here.
    /// `agent` is chosen for it at `placement`.
    fn goes_on_to(
        tx: &WriteTx<'_>,
        action: &AutomationAction,
        placement: &AutomationPlacement,
        name: &str,
        agent: &str,
    ) {
        let entry = only_step(tx, action);
        let leaves_by =
            read::automation_edge_for_exit(
                tx.conn(),
                AutomationPictureOwner::Action,
                entry.id,
                exit_id(tx, AutomationOwner::Step, entry.id, None),
            )
                .expect("read the line out of the action")
                .expect("the step an action is written with leaves it by its done way out");
        let step = automation::step_insert(tx, leaves_by.id, NewStep::new(name, "続ける"), &[], &[])
            .expect("the second step");
        automation::placement_step_set(tx, placement.id, step.id, agent, None)
            .expect("choose who carries it out");
    }

    /// **A step none of the three chooses for is refused** — not at its placement, not by a role, and
    /// with no default of Amenbo's — even on a machine nobody has asked what it can start: there is no
    /// agent to ask about at all.
    #[test]
    fn a_step_nobody_is_chosen_for_where_it_is_placed_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_clear(tx, placement.id, step.id).expect("take the choice back");
            assert_eq!(
                check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check"),
                vec![Unmet::AgentUnchosen { step: "直す".into(), placement: placement.id }],
            );
            let err = launch(tx, automation.id, &here(&claude())).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a launch that cannot go ahead is not_ready") };
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationAgentUnchosen)],
            );
        });
    }

    /// A carrier a step fell back to: neither its agent nor its model is the step's own.
    fn fell_back(agent: &str, model: Option<&str>, at: ChosenAt) -> Carrier {
        Carrier {
            agent: agent.into(),
            model: model.map(str::to_string),
            at,
            agent_by_step: false,
            model_by_step: false,
        }
    }

    /// Who carries `step` at `placement` in the draft, with `default_agent` as Amenbo's own.
    fn carried(
        tx: &WriteTx<'_>,
        automation: &Automation,
        placement: &AutomationPlacement,
        step: &AutomationStep,
        default_agent: Option<&str>,
    ) -> Option<Carrier> {
        carriers(tx.conn(), automation.id, ReadsFrom::Draft, default_agent)
            .expect("carriers")
            .remove(&(placement.id, step.id))
    }

    /// A role named `name` whose round starts at `entry`, falling back to `agent` and `model`.
    fn role_at(
        tx: &WriteTx<'_>,
        automation: &Automation,
        name: &str,
        entry: i64,
        agent: Option<&str>,
        model: Option<&str>,
    ) -> crate::model::AutomationRole {
        let new = NewRole {
            name: name.into(),
            entry_placement_id: Some(entry),
            agent: agent.map(str::to_string),
            model: model.map(str::to_string),
            ..NewRole::default()
        };
        automation::role_add(tx, automation.id, new).expect("a role")
    }

    /// **A step's agent is chosen from three, in order** — the step at its placement, then the role whose
    /// round reaches the placement, then Amenbo's own default — and the model comes from wherever the
    /// agent did: Amenbo's names none, and a step's own choice never takes its role's model.
    #[test]
    fn a_step_falls_back_to_its_role_and_then_to_amenbo() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_clear(tx, placement.id, step.id).expect("take the choice back");

            assert_eq!(carried(tx, &automation, &placement, &step, None), None, "none of the three");
            assert_eq!(
                carried(tx, &automation, &placement, &step, Some("codex")),
                Some(fell_back("codex", None, ChosenAt::Amenbo)),
            );
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), Some("claude")).expect("check"),
                vec![],
                "Amenbo's default carries a step nobody chose for",
            );

            // The role starts where the task is taken, as every role does, and its round reaches the step.
            let born = born(tx, &automation);
            let entry = born.entry_placement_id.expect("where the role starts");
            let role = role_at(tx, &automation, "実装", entry, Some("claude"), Some("opus"));
            automation::role_delete(tx, born.id).expect("the one it was born with goes");
            assert_eq!(
                carried(tx, &automation, &placement, &step, Some("codex")),
                Some(fell_back("claude", Some("opus"), ChosenAt::Role { role_id: role.id })),
                "the role comes before Amenbo, with its model",
            );
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);

            automation::placement_step_set(tx, placement.id, step.id, "gemini", None).expect("choose");
            assert_eq!(
                carried(tx, &automation, &placement, &step, Some("codex")),
                Some(Carrier {
                    agent: "gemini".into(),
                    model: None,
                    at: ChosenAt::Step,
                    agent_by_step: true,
                    model_by_step: false,
                }),
                "the step's own choice comes first, and the role's model does not come with it",
            );
        });
    }

    /// **A step's choice marks as its own only what it sets apart** from the role it falls back to: the
    /// agent and the model each, neither where it wrote the role's down again, and not the model where it
    /// named none and left it to the agent's own default.
    #[test]
    fn a_step_marks_as_its_own_only_what_differs_from_its_fallback() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            role_at(tx, &automation, "実装", placement.id, Some("claude"), Some("opus"));
            let choices = [
                ("claude", Some("haiku"), (false, true), "only the model"),
                ("gemini", Some("opus"), (true, false), "only the agent"),
                ("gemini", None, (true, false), "only the agent, with the agent's own default model"),
                ("claude", Some("opus"), (false, false), "the role's, written down again"),
            ];
            for (agent, model, marked, why) in choices {
                automation::placement_step_set(tx, placement.id, step.id, agent, model).expect("choose");
                let carried = carried(tx, &automation, &placement, &step, Some("codex")).expect("a carrier");
                assert_eq!(carried.at, ChosenAt::Step, "{why}");
                assert_eq!((carried.agent_by_step, carried.model_by_step), marked, "{why}");
            }
        });
    }

    /// **A placement more than one round reaches takes the first role defined** that names an agent, and
    /// a round stops where another role's round begins.
    #[test]
    fn a_placement_falls_back_to_the_first_role_whose_round_reaches_it() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_clear(tx, placement.id, step.id).expect("take the choice back");
            let entry = born(tx, &automation).entry_placement_id.expect("where the role starts");

            // The first naming an agent, and starting where the task is taken — but the work placement
            // is where another role's round begins, so this round stops short of it.
            role_at(tx, &automation, "受付", entry, Some("codex"), None);
            role_at(tx, &automation, "名無し", placement.id, None, None);
            let first = role_at(tx, &automation, "実装", placement.id, Some("claude"), None);
            role_at(tx, &automation, "予備", placement.id, Some("gemini"), None);

            assert_eq!(
                carried(tx, &automation, &placement, &step, None),
                Some(fell_back("claude", None, ChosenAt::Role { role_id: first.id })),
            );
        });
    }

    /// **The round reaching a placement is the first role defined whose round does**, a role naming no
    /// agent included — unlike the role a step falls back to, which passes such a role by.
    #[test]
    fn a_placement_is_in_the_round_of_the_first_role_reaching_it_with_or_without_an_agent() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            let born = born(tx, &automation);
            let entry = born.entry_placement_id.expect("where the role starts");
            let nowhere = automation::RoleChange { entry_placement_id: Some(None), ..automation::RoleChange::default() };
            automation::role_update(tx, born.id, nowhere).expect("the role it was born with starts nowhere");
            let rounds = || rounds_by_placement(tx.conn(), automation.id, ReadsFrom::Draft).expect("rounds");
            assert_eq!(rounds(), BTreeMap::new(), "no role starting anywhere, no round");

            let reception = role_at(tx, &automation, "受付", entry, Some("codex"), None);
            let unnamed = role_at(tx, &automation, "名無し", placement.id, None, None);
            role_at(tx, &automation, "実装", placement.id, Some("claude"), None);

            let rounds = rounds();
            assert_eq!(rounds.get(&entry), Some(&reception.id));
            assert_eq!(rounds.get(&placement.id), Some(&unnamed.id), "the role defined first, though it names no agent");
        });
    }

    /// **A run reads the agent a step falls back to** on the launch's default, so the pane opens on it.
    #[test]
    fn a_launch_copies_the_agent_a_step_falls_back_to() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_clear(tx, placement.id, step.id).expect("take the choice back");
            let startable = claude();
            let by = Launcher { default_agent: Some("claude"), ..here(&startable) };
            let run = launch(tx, automation.id, &by).expect("launch");
            let copy = current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|def| def.step_id == Some(step.id))
                .expect("the step is copied");
            assert_eq!((copy.agent.as_str(), copy.model.as_deref()), ("claude", None));
        });
    }

    /// Turn the one step `action` holds into a script that runs `program` (`AMB-D-1016`).
    fn runs_a_script(tx: &WriteTx<'_>, action: &AutomationAction, program: &std::path::Path) {
        let step = only_step(tx, action);
        let script =
            NewScript { program: program.to_string_lossy().into_owned(), args: Vec::new(), timeout_minutes: None };
        let script = Some(Some(script));
        automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, script, None, None)
            .expect("make it a script");
    }

    /// A folder of its own under the system's temporary one, for the program a test points a script at.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("amenbo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("make the folder");
        dir
    }

    /// **A script step is asked whether its program is there, and not who carries it out**
    /// (`AMB-D-1016`): nobody is chosen for it, and only a path with no file is refused — a folder
    /// standing there included.
    #[test]
    fn a_script_whose_program_is_not_there_is_refused_and_no_agent_is_asked_for() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let dir = scratch("script-missing");
            let program = dir.join("check.sh");
            runs_a_script(tx, &action, &program);
            automation::placement_step_clear(tx, placement.id, only_step(tx, &action).id).expect("nobody chosen");
            let missing = vec![Unmet::ScriptMissing {
                step: "直す".into(),
                program: program.to_string_lossy().into_owned(),
                placement: placement.id,
            }];
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), missing);
            std::fs::create_dir(&program).expect("a folder where the program should be");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), missing);
            let err = launch(tx, automation.id, &here(&claude())).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a launch that cannot go ahead is not_ready") };
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationScriptMissing)],
            );
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// **A program this machine will not run is refused, and one it will launches** — on macOS and
    /// Linux, a file with no permission to execute.
    #[cfg(unix)]
    #[test]
    fn a_script_whose_program_is_not_executable_is_refused_until_it_is() {
        use std::os::unix::fs::PermissionsExt;
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let dir = scratch("script-not-executable");
            let program = dir.join("check.sh");
            std::fs::write(&program, "#!/bin/sh\n").expect("write the program");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).expect("not executable");
            runs_a_script(tx, &action, &program);
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::ScriptNotExecutable {
                    step: "直す".into(),
                    program: program.to_string_lossy().into_owned(),
                    placement: placement.id,
                }],
            );
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("executable");
            assert_eq!(check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"), vec![]);
            automation::placement_step_clear(tx, placement.id, only_step(tx, &action).id).expect("nobody chosen");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
                "a script needs nobody chosen to carry it out",
            );
            launch(tx, automation.id, &here(&claude())).expect("launches");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// **The run carries out a step by whoever is chosen where it is placed** — the agent and the model
    /// are read off the saved version the run points at, and choosing again afterwards leaves what the
    /// run reads as it was.
    #[test]
    fn a_run_copies_the_agent_and_the_model_chosen_where_the_step_is_placed() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_set(tx, placement.id, step.id, "claude", Some("opus"))
                .expect("choose");
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            crate::ops::automation_stop::stop(tx, run.id, crate::ops::automation_stop::Ending::Canceled)
                .expect("stop");
            automation::placement_step_set(tx, placement.id, step.id, "codex", None)
                .expect("choose again once the run is over");
            let copy = current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| d.placement_id == Some(placement.id))
                .expect("the placement's copy");
            assert_eq!(copy.agent, "claude");
            assert_eq!(copy.model.as_deref(), Some("opus"));
        });
    }

    #[test]
    fn a_step_further_inside_an_action_is_asked_for_its_agent_too() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            goes_on_to(tx, &action, &placement, "書く", "codex");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::AgentMissing { step: "書く".into(), agent: "codex".into(), placement: placement.id }],
                "the check walks the picture inside the action, not its entry alone",
            );
        });
    }

    #[test]
    fn a_step_inside_an_action_that_nothing_leads_to_is_left_out() {
        with_tx(|tx| {
            let (automation, action, _) = launchable(tx);
            automation::step_add(tx, action.id, NewStep::new("書く", "続ける"))
                .expect("a step with no line into it");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
                "no pane comes up on it, so the agent it names cannot hold the launch back",
            );
        });
    }

    /// The models an agent said it can be started on, as the app remembers them.
    fn offering(agent: &str, models: &[&str]) -> ModelsHere {
        ModelsHere::from([(
            agent.to_string(),
            models.iter().map(|one| (*one).to_string()).collect::<Vec<String>>(),
        )])
    }

    #[test]
    fn a_model_the_agent_does_not_offer_here_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            names_model(tx, &placement, &action, "opus-9");
            assert_eq!(
                check(
                    tx.conn(),
                    automation.id,
                    Some(&claude()),
                    &offering("claude", &["sonnet", "haiku"]),
                    None,
                )
                .expect("check"),
                vec![Unmet::ModelMissing {
                    step: "直す".into(),
                    agent: "claude".into(),
                    model: "opus-9".into(),
                    placement: placement.id,
                }],
            );
            assert_eq!(
                check(
                    tx.conn(),
                    automation.id,
                    Some(&claude()),
                    &offering("claude", &["sonnet", "opus-9"]),
                    None,
                )
                .expect("check"),
                vec![],
                "a model the agent does offer is no reason at all",
            );
        });
    }

    #[test]
    fn a_model_is_judged_only_against_an_agent_that_answered() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            names_model(tx, &placement, &action, "opus-9");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
                "an agent nobody has asked says nothing about its models (AMB-D-865)",
            );
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), &offering("codex-cli", &["gpt"]), None)
                    .expect("check"),
                vec![],
                "another agent's list is not this one's",
            );
        });
    }

    #[test]
    fn a_step_naming_no_model_is_not_judged_on_one() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            assert_eq!(
                check(
                    tx.conn(),
                    automation.id,
                    Some(&claude()),
                    &offering("claude", &["sonnet"]),
                    None,
                )
                .expect("check"),
                vec![],
                "no model named is the provider's own settings, which this cannot judge",
            );
        });
    }

    #[test]
    fn an_archived_automation_and_a_closed_workspace_each_refuse_the_launch() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let startable = claude();
            let closed = Launcher { workspace_open: Some(false), ..here(&startable) };
            assert!(launch(tx, automation.id, &closed).is_err());
            automation::update(tx, automation.id, None, None, Some(true), None, None).expect("archive");
            assert!(launch(tx, automation.id, &here(&claude())).is_err());
        });
    }

    #[test]
    fn the_refusal_carries_one_part_per_reason() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある"))
                .expect("exit");
            let err = launch(tx, automation.id, &here(&[])).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a launch that cannot go ahead is not_ready") };
            assert_eq!(msg.parts().len(), 2, "one open way out and one agent this machine has not");
            // Every sentence names itself, so a screen writes the whole refusal in the reader's own
            // language rather than the outer line in theirs and the reasons in English (`AMB-D-413`).
            assert_eq!(msg.code(), Some(ErrorCode::NotReadyAutomation));
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![
                    Some(ErrorCode::NotReadyAutomationOpenExit),
                    Some(ErrorCode::NotReadyAutomationAgentMissing),
                ],
            );
            // And carries the values those sentences are built from, under the names the templates
            // interpolate them by — a part with a hole where the step's name goes reads as `{step}` —
            // and the placement it is about, which no template writes but a screen opens.
            let named: Vec<(&str, &str)> = msg.parts()[1].fields().iter().collect();
            let id = placement.id.to_string();
            assert_eq!(named, vec![("placement", id.as_str()), ("step", "直す"), ("agent", "claude")]);
        });
    }

    /// **A save asks the launch check**, and one that would not launch is refused with its reasons and
    /// leaves no version behind.
    #[test]
    fn a_draft_that_would_not_launch_is_not_saved() {
        with_tx(|tx| {
            let (automation, action, _) = launchable(tx);
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある"))
                .expect("exit");
            let err = automation::save(tx, automation.id, None).expect_err("refused");
            let Error::NotReady(msg) = err else { panic!("a save that cannot go ahead is not_ready") };
            assert_eq!(msg.code(), Some(ErrorCode::NotReadyAutomation));
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationOpenExit)],
                "the agents this machine has are the launch's to ask, not the save's",
            );
            assert!(read::automation_version_ids(tx.conn(), automation.id).expect("read").is_empty());
            assert!(automation::unsaved(tx.conn(), automation.id).expect("unsaved"));
        });
    }

    /// **What is written after a save is unsaved until the next one**, and a save with nothing written
    /// since adds no version.
    #[test]
    fn a_save_takes_the_draft_and_what_is_written_after_it_waits_for_the_next() {
        with_tx(|tx| {
            let empty = mk_automation(tx, "まだ何も無い");
            assert!(!automation::unsaved(tx.conn(), empty.id).expect("unsaved"), "nothing to save yet");

            let (automation, _, placement) = launchable(tx);
            assert!(automation::unsaved(tx.conn(), automation.id).expect("unsaved"), "never saved");
            let first = automation::save(tx, automation.id, None).expect("save");
            assert_eq!(first.version, 1);
            assert!(!automation::unsaved(tx.conn(), automation.id).expect("unsaved"));
            let again = automation::save(tx, automation.id, None).expect("save with nothing written");
            assert_eq!(again.id, first.id, "nothing written since, so no new version");

            automation::update(tx, automation.id, Some("2件やりきる"), None, None, None, None).expect("rename");
            assert!(
                !automation::unsaved(tx.conn(), automation.id).expect("unsaved"),
                "the name is not part of a version",
            );
            automation::placement_move(tx, placement.id, crate::ops::Position::Top).expect("move");
            assert!(automation::unsaved(tx.conn(), automation.id).expect("unsaved"));
            super::launch(tx, automation.id, &here(&claude())).expect("launch");
            let second = automation::save(tx, automation.id, None).expect("saved while a run goes on");
            assert_eq!(second.version, 2);
            assert!(!automation::unsaved(tx.conn(), automation.id).expect("unsaved"));
        });
    }

    /// **A launch read at once names its automation's newest saved version** (`AMB-D-1236`) — the one
    /// its runs switch to at their next round — and a save made while it runs raises it.
    #[test]
    fn a_launch_read_at_once_names_the_newest_saved_version() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            automation::save(tx, automation.id, None).expect("first save");
            automation::placement_move(tx, placement.id, crate::ops::Position::Top).expect("move");
            assert_eq!(automation::save(tx, automation.id, None).expect("second save").version, 2);
            let run = super::launch(tx, automation.id, &here(&claude())).expect("launch");
            let launch = run.launch_id.expect("a launch");
            assert_eq!(launch_state(tx.conn(), launch).expect("read").version, 2);

            automation::placement_move(tx, placement.id, crate::ops::Position::Bottom).expect("move back");
            assert_eq!(automation::save(tx, automation.id, None).expect("saved while it runs").version, 3);
            assert_eq!(launch_state(tx.conn(), launch).expect("read").version, 3, "the newest, not the run's");
        });
    }

    #[test]
    fn the_two_refusals_that_stand_alone_name_themselves_too() {
        with_tx(|tx| {
            let startable = claude();
            let (automation, _, _) = launchable(tx);
            automation::update(tx, automation.id, None, None, Some(true), None, None).expect("archive");
            let err = launch(tx, automation.id, &here(&startable)).expect_err("archived");
            let Error::Invalid(msg) = err else { panic!("an archived automation is invalid") };
            assert_eq!(msg.code(), Some(ErrorCode::InvalidAutomationArchived));
            assert_eq!(
                msg.fields().iter().map(|(key, _)| key).collect::<Vec<_>>(),
                vec!["automation"],
            );

            automation::update(tx, automation.id, None, None, Some(false), None, None).expect("bring back");
            let closed = Launcher { workspace_open: Some(false), ..here(&startable) };
            let err = launch(tx, automation.id, &closed).expect_err("closed");
            let Error::Invalid(msg) = err else { panic!("a closed workspace is invalid") };
            assert_eq!(msg.code(), Some(ErrorCode::InvalidAutomationWorkspaceClosed));
        });
    }

    /// **What is handed at launch is filed as a task before the run** (`AMB-D-1123`) — under the
    /// automation's first role, given to the AI — and the run takes it. Nothing is kept on the run.
    /// Handed for a task with no title, the launch is refused and nothing is filed.
    #[test]
    fn what_is_handed_is_filed_as_a_task_before_the_run() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let startable = claude();
            let tasks = |tx: &WriteTx<'_>| read::task_ids_in_project(tx.conn(), automation.project_id).expect("tasks");
            for (handed, by, why) in [
                (HandedAtLaunch { notes: Some("what to do".into()), ..Default::default() }, here(&startable), "needs a title"),
                (
                    HandedAtLaunch { classification: vec![("職能".into(), "実装".into())], ..Default::default() },
                    here(&startable),
                    "needs a title",
                ),
            ] {
                let err = crate::ops::test_support::launch_handing_saved(tx, automation.id, &by, &handed).expect_err(why);
                assert!(err.to_string().contains(why), "{err}");
            }
            assert!(read::automation_run_ids(tx.conn(), automation.id).expect("runs").is_empty());
            assert!(tasks(tx).is_empty(), "nothing filed");

            let handed = HandedAtLaunch {
                title: Some("  an issue  ".into()),
                notes: Some("what to do".into()),
                ..Default::default()
            };
            let run = crate::ops::test_support::launch_handing_saved(tx, automation.id, &here(&startable), &handed).expect("launch");
            assert_eq!(run.handed_task, None, "nothing is kept on the run");
            let filed = tasks(tx);
            assert_eq!(filed.len(), 1, "{filed:?}");
            let filed = read::task(tx.conn(), filed[0]).expect("read").expect("the task");
            assert_eq!((filed.title.as_str(), filed.notes.as_str()), ("an issue", "what to do"));
            let first_role = read::automation_roles_of(tx.conn(), automation.id).expect("roles")[0].id;
            assert_eq!(filed.role_id, Some(first_role), "under the first role");
            assert_eq!(filed.assignee_kind, Some(ActorKind::Ai));
            assert_eq!(filed.status, crate::model::TaskStatus::Todo, "waiting to be taken");
        });
    }

    /// **What is placed is read off the versions the run points at, and stops following the definition**
    /// (`AMB-D-1219`): the automation's saved version, and the saved version of the action its placement
    /// stands on.
    #[test]
    fn what_is_placed_is_read_off_its_versions_and_stops_following_the_definition() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            let saved = automation::action_save(tx, action.id).expect("save the action");
            automation::placement_version_set(tx, placement.id, saved.version).expect("stand on that version");
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            let copy_of_it = |tx: &WriteTx<'_>| {
                current_defs(tx.conn(), run.id)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's step")
            };
            assert_eq!(
                current_defs(tx.conn(), run.id).expect("defs").len(),
                3,
                "and the take's and the close's",
            );
            let copy = copy_of_it(tx);
            assert_eq!(copy.name, "直す");
            assert_eq!(copy.prompt.as_deref(), Some("fix it"));
            assert_eq!(copy.step_id, Some(step.id));
            let exits: Vec<RunDefExit> = serde_json::from_str(&copy.exits).expect("exits");
            assert_eq!(exits.len(), 2, "the done way out and the error one");

            // Once the run is ended, the versions are what its record reads from (`AMB-D-961`), whatever
            // the definition becomes.
            crate::ops::automation_stop::stop(tx, run.id, crate::ops::automation_stop::Ending::Canceled)
                .expect("stop");
            automation::action_update(tx, action.id, Some("取り直す"), None)
                .expect("edit the definition once the run is over");
            automation::step_update(tx, step.id, None, Some("take another"), None, None, None, None, None, None, None, None, None, None)
            .expect("rewrite the prompt once the run is over");
            let copy = copy_of_it(tx);
            assert_eq!(copy.name, "直す", "the version is what the run reads from here on");
            assert_eq!(copy.prompt.as_deref(), Some("fix it"));
        });
    }

    /// **A run reads how long each step is expected to take**, with the default put in where the step
    /// says nothing, off the version the placement stands on — so it keeps saying it once the step is
    /// written on.
    #[test]
    fn a_run_reads_how_long_a_step_is_expected_to_take() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            let stand_on_it = |tx: &WriteTx<'_>| {
                let saved = automation::action_save(tx, action.id).expect("save the action");
                automation::placement_version_set(tx, placement.id, saved.version).expect("stand on it");
            };
            let expected_of = |tx: &WriteTx<'_>, run: i64| {
                current_defs(tx.conn(), run)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's step")
                    .expected_minutes
            };
            let expect = |tx: &WriteTx<'_>, minutes| {
                automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, minutes, None)
                    .expect("write how long it takes")
            };
            let stop = |tx: &WriteTx<'_>, run: i64| {
                crate::ops::automation_stop::stop(tx, run, crate::ops::automation_stop::Ending::Canceled)
                    .expect("stop")
            };

            stand_on_it(tx);
            let first = launch(tx, automation.id, &here(&claude())).expect("launch");
            assert_eq!(expected_of(tx, first.id), Some(DEFAULT_EXPECTED_MINUTES), "a step that says nothing");
            stop(tx, first.id);

            expect(tx, Some(Some(25)));
            stand_on_it(tx);
            let second = launch(tx, automation.id, &here(&claude())).expect("launch");
            assert_eq!(expected_of(tx, second.id), Some(25));
            stop(tx, second.id);

            expect(tx, Some(Some(40)));
            assert_eq!(expected_of(tx, second.id), Some(25), "the version is what the run reads from");
        });
    }

    /// **A run reads the MCP servers a clean-room step is handed off the version the placement stands on**
    /// (`AMB-D-1219`), so writing on in the action changes them for no run already going. A step handed
    /// none reads as none, and its agent is then handed no MCP server.
    #[test]
    fn a_run_reads_the_mcp_servers_a_step_is_handed_off_the_version() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::step_update(tx, step.id, None, None, None, None, None, None, None, None, None, None, None, Some(true))
                .expect("into a clean room");
            // Claude Code is the one provider a clean room is started on (`AMB-D-1226`).
            automation::placement_step_set(tx, placement.id, step.id, "claude-code", None).expect("its agent");
            let claude_code = vec!["claude-code".to_string()];
            let stand_on_it = |tx: &WriteTx<'_>| {
                let saved = automation::action_save(tx, action.id).expect("save the action");
                automation::placement_version_set(tx, placement.id, saved.version).expect("stand on it");
            };
            let def_of = |tx: &WriteTx<'_>, run: i64| {
                current_defs(tx.conn(), run)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's step")
            };
            let stop = |tx: &WriteTx<'_>, run: i64| {
                crate::ops::automation_stop::stop(tx, run, crate::ops::automation_stop::Ending::Canceled)
                    .expect("stop")
            };

            stand_on_it(tx);
            let first = launch(tx, automation.id, &here(&claude_code)).expect("launch");
            assert!(def_of(tx, first.id).read_mcp().is_empty(), "a step handed none");
            stop(tx, first.id);

            let args = vec!["--stdio".to_string()];
            let tools = vec!["check".to_string()];
            let lint = automation::step_mcp_add(tx, step.id, "lint", "lint-mcp", &args, &tools).expect("hand it a server");
            stand_on_it(tx);
            let second = launch(tx, automation.id, &here(&claude_code)).expect("launch");
            let handed = vec![RunDefMcp { id: lint.id, name: "lint".into(), command: "lint-mcp".into(), args, tools }];
            assert_eq!(def_of(tx, second.id).read_mcp(), handed);

            automation::step_mcp_update(tx, lint.id, None, Some("other-mcp"), None, Some(&[][..])).expect("rewrite it");
            assert_eq!(def_of(tx, second.id).read_mcp(), handed, "the version is what the run reads from");
        });
    }

    /// **A run reads the files a step is handed and where a file output's file goes off the version the
    /// placement stands on** (`AMB-D-1219`), so writing on in the action changes neither for it. A step
    /// handed nothing, and an output that says nothing, read as such.
    #[test]
    fn a_run_reads_the_files_a_step_reads_and_where_its_file_goes_off_the_version() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            let done = exit_id(tx, AutomationOwner::Step, step.id, None);
            let out = AutomationPortDirection::Out;
            let plan = automation::port_add(tx, AutomationPortOwner::Exit, done, out, "計画", AutomationPortKind::File, false)
                .expect("a file output");
            let stand_on_it = |tx: &WriteTx<'_>| {
                let saved = automation::action_save(tx, action.id).expect("save the action");
                automation::placement_version_set(tx, placement.id, saved.version).expect("stand on it");
            };
            let def_of = |tx: &WriteTx<'_>, run: i64| {
                current_defs(tx.conn(), run)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's step")
            };
            let plan_of = |def: &AutomationRunDef| {
                let exits: Vec<RunDefExit> = serde_json::from_str(&def.exits).expect("exits");
                exits.into_iter().flat_map(|e| e.outs).find(|p| p.id == plan.id).expect("the file output")
            };
            let stop = |tx: &WriteTx<'_>, run: i64| {
                crate::ops::automation_stop::stop(tx, run, crate::ops::automation_stop::Ending::Canceled)
                    .expect("stop")
            };

            stand_on_it(tx);
            let first = launch(tx, automation.id, &here(&claude())).expect("launch");
            let def = def_of(tx, first.id);
            assert!(def.read_files().is_empty(), "a step handed nothing");
            assert_eq!((plan_of(&def).place_at, plan_of(&def).ext), (None, None), "an output that says nothing");
            stop(tx, first.id);

            let spec = automation::step_file_add(tx, step.id, "仕様", "docs/spec.md").expect("hand it a file");
            let memo = automation::step_file_add(tx, step.id, "メモ", "memo.md").expect("and another");
            automation::port_update(tx, plan.id, None, None, None, Some(Some("docs/plan.md")), Some(Some(".txt")), None, None)
                .expect("say where the file goes");
            stand_on_it(tx);
            let second = launch(tx, automation.id, &here(&claude())).expect("launch");
            let def = def_of(tx, second.id);
            let handed = vec![
                RunDefFile { id: spec.id, name: "仕様".into(), path: "docs/spec.md".into(), room_path: None },
                RunDefFile { id: memo.id, name: "メモ".into(), path: "memo.md".into(), room_path: None },
            ];
            assert_eq!(def.read_files(), handed);
            assert_eq!(plan_of(&def).place_at.as_deref(), Some("docs/plan.md"));
            assert_eq!(plan_of(&def).ext.as_deref(), Some(".txt"));

            automation::step_file_update(tx, spec.id, None, Some("docs/other.md"), None).expect("rewrite the file");
            automation::step_file_delete(tx, memo.id).expect("take one off");
            automation::port_update(tx, plan.id, None, None, None, Some(None), Some(None), None, None).expect("take the place off");
            let def = def_of(tx, second.id);
            assert_eq!(def.read_files(), handed, "the version is what the run reads from");
            assert_eq!(plan_of(&def).place_at.as_deref(), Some("docs/plan.md"));
            assert_eq!(plan_of(&def).ext.as_deref(), Some(".txt"));
        });
    }

    /// **A placement standing on a saved version is checked and read as that version holds the
    /// action**, not as the action has been written on since: a way out and a required input written
    /// after the save ask nothing of it, and the run reads the prompt as it was saved.
    #[test]
    fn a_placement_is_checked_and_copied_as_the_version_it_stands_on() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::action_version_add(tx, action.id).expect("save the action");
            let stand_on = |version: Option<i64>| {
                tx.conn()
                    .execute(
                        "UPDATE automation_placement SET version = ?1 WHERE id = ?2",
                        rusqlite::params![version, placement.id],
                    )
                    .expect("stand the placement on a version");
            };
            stand_on(Some(1));
            let again = Some("fix it again");
            automation::step_update(tx, step.id, None, again, None, None, None, None, None, None, None, None, None, None)
                .expect("write on");
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some("直すところがある"))
                .expect("a way out written since");
            mk_in(tx, &action, "仕様", AutomationPortKind::Value, true);
            let unmet = checked(tx, &automation);
            assert!(unmet.is_empty(), "version 1 has neither: {unmet:?}");

            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            let copy = current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| d.placement_id == Some(placement.id))
                .expect("the placement's copy");
            assert_eq!(copy.prompt.as_deref(), Some("fix it"), "the prompt as it was saved");

            stand_on(None);
            assert!(!checked(tx, &automation).is_empty(), "the action as it is written now has both");
        });
    }

    /// **A step names the action its placement stands on, and whether one run at a time may be inside
    /// it, as the version stood on says** — and keeps both once the placement is taken off.
    #[test]
    fn a_copy_keeps_the_action_and_its_one_run_at_a_time_after_the_placement_goes() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            automation::action_set_one_at_a_time(tx, action.id, true).expect("turn it on");
            automation::action_save(tx, action.id).expect("save the action");
            tx.conn()
                .execute("UPDATE automation_placement SET version = 1 WHERE id = ?1", [placement.id])
                .expect("stand the placement on version 1");
            automation::action_set_one_at_a_time(tx, action.id, false).expect("turned off since");

            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            let copy_of_it = |tx: &WriteTx<'_>| {
                current_defs(tx.conn(), run.id)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's copy")
            };
            let copy = copy_of_it(tx);
            assert_eq!(copy.action_id, Some(action.id));
            assert!(copy.one_at_a_time, "as version 1 holds it, not as the action is written now");
            let others = current_defs(tx.conn(), run.id).expect("defs");
            assert!(
                others.iter().filter(|d| d.placement_id != Some(placement.id)).all(|d| !d.one_at_a_time),
                "the take's and the close's are off",
            );

            automation::placement_delete(tx, placement.id).expect("take the placement off");
            let copy = copy_of_it(tx);
            assert_eq!(copy.action_id, Some(action.id), "kept after the placement goes");
            assert!(copy.one_at_a_time, "kept after the placement goes");
        });
    }

    /// **A launch reads the saved definition** (`AMB-D-1219`) — checked and pointed at alike. Before anybody
    /// saves, a launch has no version to read and is refused, with no run made, however it is asked for;
    /// what is written on the draft since a save is not what runs. A test run tries the draft by saving it
    /// in a transaction it throws away ([`crate::ops::automation_rehearse`]).
    #[test]
    fn a_launch_reads_the_saved_definition() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            crate::ops::test_support::room_for_runs(tx, automation.id);
            let step = only_step(tx, &action);
            let startable = vec!["claude".to_string(), "codex".to_string()];
            let read_by = |tx: &WriteTx<'_>, run: &AutomationRun| {
                let def = current_defs(tx.conn(), run.id)
                    .expect("defs")
                    .into_iter()
                    .find(|d| d.placement_id == Some(placement.id))
                    .expect("the placement's step");
                (def.agent, def.automation_version, run.automation_version)
            };
            let refused = super::launch(tx, automation.id, &here(&startable)).expect_err("never saved");
            let Error::NotReady(msg) = &refused else { panic!("{refused:?}") };
            assert_eq!(msg.code(), Some(ErrorCode::NotReadyAutomation));
            assert_eq!(
                msg.parts().iter().map(|part| part.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationNeverSaved)],
                "{refused}"
            );
            assert!(refused.to_string().contains("has never been saved"), "{refused}");
            let handed = launch_handing(tx, automation.id, &here(&startable), &HandedAtLaunch::default())
                .expect_err("nor is one handed something");
            assert!(matches!(handed, Error::NotReady(_)), "{handed:?}");
            assert!(read::automation_run_ids(tx.conn(), automation.id).expect("runs").is_empty(), "no run made");

            automation::save(tx, automation.id, None).expect("save");
            automation::placement_step_set(tx, placement.id, step.id, "codex", None).expect("choose another");
            let saved = super::launch(tx, automation.id, &here(&startable)).expect("launch");
            assert_eq!(read_by(tx, &saved), ("claude".to_string(), Some(1), Some(1)), "the saved version");

            start_at(tx, automation.id, placement.id);
            super::launch(tx, automation.id, &here(&startable)).expect("the saved version still starts by taking a task");
        });
    }

    /// **The launch check names an automation nobody has saved**, ahead of what the draft lacks, and the
    /// save's own check does not: the save is what mends it. Saved, the reason goes.
    #[test]
    fn the_launch_check_names_an_automation_never_saved_and_the_save_check_does_not() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let asked =
                |tx: &WriteTx<'_>| check_launch(tx.conn(), automation.id, None, nothing_asked(), None).expect("check");
            assert_eq!(asked(tx), vec![Unmet::NeverSaved]);
            assert_eq!(check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check"), Vec::new());
            assert_eq!(Unmet::NeverSaved.placement(), None);
            assert_eq!(Unmet::NeverSaved.code(), ErrorCode::NotReadyAutomationNeverSaved);

            automation::save(tx, automation.id, None).expect("save");
            assert_eq!(asked(tx), Vec::new(), "saved");

            // One that lacks more is told all of it, saving first.
            let empty = mk_automation(tx, "空のまま");
            let lacks = check(tx.conn(), empty.id, None, nothing_asked(), None).expect("check");
            assert!(!lacks.is_empty() && !lacks.contains(&Unmet::NeverSaved), "{lacks:?}");
            let mut told = vec![Unmet::NeverSaved];
            told.extend(lacks);
            assert_eq!(check_launch(tx.conn(), empty.id, None, nothing_asked(), None).expect("check"), told);
        });
    }

    /// **An automation a run was launched from is not deleted while it is not archived, and the refusal
    /// says so by its code** — the code is what the CLI answers with archiving, after which it can go.
    #[test]
    fn an_automation_its_runs_are_filed_under_is_refused_as_having_runs() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            crate::ops::automation_stop::stop(tx, run.id, crate::ops::automation_stop::Ending::Canceled)
                .expect("stop");
            let err = automation::delete(tx, automation.id).expect_err("a run is filed under it");
            let Error::Invalid(msg) = err else { panic!("an automation with runs is invalid to delete") };
            assert_eq!(msg.code(), Some(ErrorCode::InvalidAutomationHasRuns));
            assert_eq!(msg.fields().iter().collect::<Vec<_>>(), vec![("count", "1")]);
            automation::update(tx, automation.id, None, None, Some(true), None, None).expect("archiving is the way instead");
        });
    }

    /// **An archived automation is deleted with every run launched from it** (`AMB-D-1143`) — the run,
    /// its rounds, its launch and what was attached to it go, and the blob comes back to be reclaimed.
    /// The task it worked on stays, with the role taken off it. Before that, a run still under way and
    /// a launch that has not ended are each refused.
    #[test]
    fn an_archived_automation_is_deleted_with_its_runs() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let role = born(tx, &automation);
            let task = crate::ops::test_support::mk_task_in(tx, "一件", Some(automation.project_id));
            give_to(tx, task, role.id);
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            let launch_id = run.launch_id.expect("a launch opened for it");
            let now = Timestamp::now();
            let round = crate::model::AutomationRunTask {
                id: read::next_id(tx.conn(), "automation_run_task").expect("id"),
                run_id: run.id,
                seq: 1,
                task_id: Some(task),
                role_id: Some(role.id),
                created_at: now,
                updated_at: now,
                ..Default::default()
            };
            emit_create(tx, record::automation_run_task(&round)).expect("round");
            let hash = "e".repeat(64);
            let attachment = crate::ops::attachment::add_blob(
                tx,
                crate::model::AttachmentTarget::AutomationRun,
                run.id,
                &hash,
                "issue.md",
                Some("text/markdown"),
                12,
                ActorKind::Human,
            )
            .expect("hand a file over");
            automation::update(tx, automation.id, None, None, Some(true), None, None).expect("archive");
            let history = read::automation_history(tx.conn(), automation.id).expect("count");
            assert_eq!(history.runs, 1);
            assert!(history.rounds >= 1, "{history:?}");

            let refused = automation::delete(tx, automation.id).expect_err("its run is still running");
            assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");
            crate::ops::automation_stop::stop(tx, run.id, crate::ops::automation_stop::Ending::Canceled)
                .expect("stop the run");
            let refused = automation::delete(tx, automation.id).expect_err("its launch has not ended");
            assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");
            crate::ops::automation_stop::stop_launch(tx, launch_id).expect("end the launch");

            let orphaned = automation::delete(tx, automation.id).expect("archived, and nothing at work");
            assert!(orphaned.contains(&hash), "the blob it pointed at comes back as a candidate");
            assert!(read::automation_run(tx.conn(), run.id).expect("read").is_none(), "the run went");
            assert!(read::automation_run_task_ids(tx.conn(), run.id).expect("read").is_empty(), "its rounds went");
            assert!(read::automation_launch(tx.conn(), launch_id).expect("read").is_none(), "its launch went");
            assert!(read::attachment(tx.conn(), attachment.id).expect("read").is_none(), "the file went");
            let kept = read::task(tx.conn(), task).expect("read").expect("the task stays");
            assert_eq!(kept.role_id, None, "with the role taken off it");
        });
    }

    /// What a run is waiting to have opened, at each of the three moments there is an answer to it.
    ///
    /// **It is derived and not remembered**, which is what this holds: the report writes the way out
    /// down, and the picture says what follows one — so a watcher asking later reads the same answer
    /// the report acted on, without a second copy being kept for it (`AMB-D-945`).
    #[test]
    fn what_a_run_is_waiting_to_have_opened_is_read_off_what_it_has_already_done() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            let task = crate::ops::test_support::mk_task_in(tx, "一件", Some(automation.project_id));
            give_to(tx, task, born(tx, &automation).id);
            crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");

            // Nothing has run yet, so what is waiting is where the run starts: the built-in that takes
            // a task.
            let Waiting::Step(first) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the entry is what a fresh run waits for")
            };
            assert_eq!(first.builtin.as_deref(), Some("take_task"));

            // Carried out on the spot, it takes the task, and the answer is read off the way out it
            // took — the one leading on to the step that works on it.
            match crate::ops::test_support::open(tx, run.id, first.key(), None).expect("take") {
                crate::ops::automation_step::Opened::Carried { .. } => {}
                other => panic!("a built-in is carried out, not {other:?}"),
            }
            let Waiting::Step(work) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the step that works on the task is what it waits for next")
            };
            assert_eq!(work.placement_id, Some(placement.id));

            // A step under way is nobody's to open a second time.
            let opening = match crate::ops::test_support::open(tx, run.id, work.key(), None)
                .expect("open")
            {
                crate::ops::automation_step::Opened::Ready(ready) => *ready,
                crate::ops::automation_step::Opened::Stopped { missing, .. } => {
                    panic!("stopped for {missing:?}")
                }
                crate::ops::automation_step::Opened::NoAgent { agent, .. } => {
                    panic!("cannot start {agent}")
                }
                crate::ops::automation_step::Opened::Carried { .. } | crate::ops::automation_step::Opened::Waiting { .. } | crate::ops::automation_step::Opened::LeftToWait { .. } | crate::ops::automation_step::Opened::LetGo { .. } | crate::ops::automation_step::Opened::Holding { .. } => panic!("not a built-in"),
                crate::ops::automation_step::Opened::LeftTaskOpen { .. } => panic!("left a task open"),
                crate::ops::automation_step::Opened::Script(_) => panic!("not a script"),
                crate::ops::automation_step::Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
            };
            assert!(matches!(next_def(tx.conn(), run.id).expect("next"), Waiting::Nothing));

            // Once it has reported, the answer is read off the way out it took — here the done one,
            // which goes on to the built-in that closes the task.
            crate::ops::automation_report::done(tx, opening.run_step.id, None, "did it")
                .expect("report");
            let Waiting::Step(close) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the close is what it waits for next")
            };
            assert_eq!(close.builtin.as_deref(), Some("close_task"));

            // Carried out on the spot, it closes the task and the round with it: the run goes round,
            // and what it waits for is its entry again.
            crate::ops::test_support::open(tx, run.id, close.key(), None).expect("close");
            let Waiting::Step(again) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the next round starts at the entry")
            };
            assert_eq!(again.key(), first.key(), "the entry of the version it points at");

            // With nothing left to take, the run comes to its end: nothing is waiting, and the run is no
            // longer running.
            crate::ops::test_support::open(tx, run.id, again.key(), None).expect("take again");
            assert!(matches!(next_def(tx.conn(), run.id).expect("next"), Waiting::Nothing));
            assert_eq!(
                read::automation_run(tx.conn(), run.id).expect("read").expect("the run").status,
                AutomationRunStatus::Completed,
            );
        });
    }

    /// **A run with nowhere to go says so**, rather than reading as a run somebody is about to move.
    ///
    /// The two are one answer to look at — nothing is open either way — and telling them apart is the
    /// whole of why there are three. A run reads where it starts off its version (`AMB-D-961`), and a
    /// store carried in from before a version marked it can hold a run whose version marks none; left
    /// as "nothing to do" it holds its task for the rest of the session.
    #[test]
    fn a_run_whose_version_marks_no_start_says_it_cannot_go_on() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let run = launch(tx, automation.id, &here(&claude())).expect("launch");
            let Waiting::Step(entry) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the entry is what a fresh run waits for")
            };
            assert!(run.role_id.is_some(), "it sits in the seat of the role that starts there");
            assert!(!entry.role_ids().is_empty(), "the step its role starts at is marked on the version");

            // A run in a role's seat reads where it starts off the roles its version holds.
            tx.conn()
                .execute("UPDATE automation_version SET roles = '[]' WHERE automation_id = ?1", [automation.id])
                .expect("unmark it");

            assert!(matches!(next_def(tx.conn(), run.id).expect("next"), Waiting::NoWayOn));
            assert_eq!(
                read::automation_run(tx.conn(), run.id).expect("read").expect("the run").status,
                AutomationRunStatus::Running,
                "reading it says nothing about it — ending it is the watch's",
            );
        });
    }

    /// A picture with somewhere to stand towards: where the role starts, a task is taken and it leaves
    /// through its done way out into a second placement, which closes the run. What the tests about a
    /// run standing between two spots start from — [`launchable`]'s single placement closes the run on
    /// the spot and never stands anywhere.
    fn two_spots(tx: &WriteTx<'_>) -> (Automation, AutomationPlacement, AutomationEdge) {
        let automation = mk_automation(tx, "取って読む");
        let (first_action, first) = mk_placed(tx, &automation, "取る", "take one", "claude");
        takes_task_on(tx, &first_action, None);
        let (_, second) = mk_placed(tx, &automation, "読む", "read it back", "claude");
        automation::edge_add(
            tx,
            AutomationPictureOwner::Automation,
            second.id,
            None,
            EdgeTarget::Done,
            None,
        )
        .expect("edge");
        let onward = automation::edge_add(
            tx,
            AutomationPictureOwner::Automation,
            first.id,
            None,
            EdgeTarget::Go(second.id),
            None,
        )
        .expect("edge");
        start_at(tx, automation.id, first.id);
        (automation, first, onward)
    }

    /// Walk that picture as far as the gap between its two spots: the entry opened, a task taken, and
    /// a report that left through the way out leading on. The run is left `running` with nothing
    /// open, which is the one state [`Waiting`]'s three answers are told apart in.
    fn standing_between(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        // Its second spot ends the run with the task open; where the run goes is what is asked here.
        let run = crate::ops::automation_run::launch_past_the_task_checks(tx, automation.id, &here(&claude()))
            .expect("launch");
        let Waiting::Step(entry) = next_def(tx.conn(), run.id).expect("next") else {
            panic!("the entry is what a fresh run waits for")
        };
        let opening = match crate::ops::test_support::open(tx, run.id, entry.key(), None).expect("open") {
            crate::ops::automation_step::Opened::Ready(ready) => *ready,
            crate::ops::automation_step::Opened::Stopped { missing, .. } => {
                panic!("stopped for {missing:?}")
            }
            crate::ops::automation_step::Opened::NoAgent { agent, .. } => {
                panic!("cannot start {agent}")
            }
            crate::ops::automation_step::Opened::Carried { .. } | crate::ops::automation_step::Opened::Waiting { .. } | crate::ops::automation_step::Opened::LeftToWait { .. } | crate::ops::automation_step::Opened::LetGo { .. } | crate::ops::automation_step::Opened::Holding { .. } => panic!("not a built-in"),
            crate::ops::automation_step::Opened::LeftTaskOpen { .. } => panic!("left a task open"),
            crate::ops::automation_step::Opened::Script(_) => panic!("not a script"),
            crate::ops::automation_step::Opened::WaitsForRoom { .. } => panic!("not kept out of an action"),
        };
        let task = crate::ops::test_support::mk_task_in(tx, "一件", Some(automation.project_id));
        crate::ops::automation_report::take(tx, opening.run_step.id, task).expect("take");
        crate::ops::automation_report::done(tx, opening.run_step.id, None, "did it")
            .expect("report");
        assert!(
            matches!(next_def(tx.conn(), run.id).expect("next"), Waiting::Step(_)),
            "with the picture as it stands, the second spot is what it waits for",
        );
        read::automation_run(tx.conn(), run.id).expect("read").expect("the run")
    }

    /// **A run goes on by its version, whatever the picture has become** (`AMB-D-961`). What follows a
    /// way out is read off the saved version it points at, so a picture moved under the run — the spot it left taken off, the
    /// line out of it pointed at an ending, or at a placement added since — changes nothing about where
    /// it goes next (`AMB-D-1015`).
    #[test]
    fn a_run_goes_on_by_its_copies_whatever_the_picture_has_become() {
        with_tx(|tx| {
            let (automation, _, onward) = two_spots(tx);
            let run = standing_between(tx, &automation);
            let waits_for = |tx: &WriteTx<'_>| match next_def(tx.conn(), run.id).expect("next") {
                Waiting::Step(def) => def.name,
                other => panic!("the run should still stand towards its second spot: {other:?}"),
            };
            assert_eq!(waits_for(tx), "読む");

            automation::edge_update(tx, onward.id, Some(EdgeTarget::Halt), None)
                .expect("point it at an ending");
            assert_eq!(waits_for(tx), "読む", "the line its version holds still leads on");

            let (_, late) = mk_placed(tx, &automation, "直す", "fix it", "claude");
            automation::edge_update(tx, onward.id, Some(EdgeTarget::Go(late.id)), None)
                .expect("point it at a new placement");
            assert_eq!(waits_for(tx), "読む", "a placement added since is not in its version");

            automation::edge_delete(tx, onward.id).expect("delete the edge");
            // The spot taken off is the one added since.
            automation::placement_delete(tx, late.id)
                .expect("take the placement off");
            assert_eq!(waits_for(tx), "読む", "nor is a line or a spot taken off");
        });
    }

    /// **A version that says nothing follows a way out leaves the run nowhere to go**, and it says so. A
    /// version always holds the line; a store carried in from before one did is the shape that holds
    /// none.
    #[test]
    fn a_run_whose_version_says_nothing_follows_says_it_cannot_go_on() {
        with_tx(|tx| {
            let (automation, _, _) = two_spots(tx);
            let run = standing_between(tx, &automation);
            tx.conn()
                .execute("UPDATE automation_version SET edges = '[]' WHERE automation_id = ?1", [automation.id])
                .expect("strip the lines");

            assert!(matches!(next_def(tx.conn(), run.id).expect("next"), Waiting::NoWayOn));
        });
    }

    /// Open the step `run` waits for, and hand back the execution it opened.
    fn open_next(tx: &WriteTx<'_>, run_id: i64) -> crate::model::AutomationRunStep {
        let Waiting::Step(def) = next_def(tx.conn(), run_id).expect("next") else {
            panic!("the run waits for a step")
        };
        match crate::ops::test_support::open(tx, run_id, def.key(), None).expect("open") {
            crate::ops::automation_step::Opened::Ready(ready) => ready.run_step,
            _ => panic!("a person's step opens a terminal"),
        }
    }

    /// **A run's trail is the spots it passed on its task, the way out it left each by and the line
    /// it walked, and where it stands** — read off the versions its steps ran on, one pass per spot.
    #[test]
    fn a_run_s_trail_is_the_spots_it_passed_and_the_one_it_stands_at() {
        with_tx(|tx| {
            let (automation, first, onward) = two_spots(tx);
            let second = onward.to_id.expect("the line goes on to the second spot");
            let run = standing_between(tx, &automation);
            let left_by = exit_id(tx, AutomationOwner::Action, first.action_id, None);

            let between = trail(tx.conn(), run.id).expect("trail");
            assert_eq!(
                between.passed,
                vec![Passed {
                    placement_id: Some(first.id),
                    status: AutomationRunStepStatus::Done,
                    exit_id: Some(left_by),
                    edge_id: Some(onward.id),
                }],
            );
            assert_eq!(between.at, Some(second), "the spot it is about to open is where it stands");
            let placement = read::automation_placement(tx.conn(), second).expect("read").expect("the spot");
            let action =
                read::automation_action(tx.conn(), placement.action_id).expect("read").expect("its action");
            let step = only_step(tx, &action).id;
            assert!(between.steps.is_empty(), "it has opened nothing in the spot yet");
            assert_eq!(between.step, Some(step), "the step it is about to open is the one it stands at");

            open_next(tx, run.id);
            let on = trail(tx.conn(), run.id).expect("trail");
            assert_eq!(on.passed.len(), 2);
            assert_eq!(
                on.passed[1],
                Passed {
                    placement_id: Some(second),
                    status: AutomationRunStepStatus::Running,
                    exit_id: None,
                    edge_id: None,
                },
            );
            assert_eq!(on.at, Some(second));
            assert_eq!(
                on.steps,
                vec![PassedStep { step_id: Some(step), status: AutomationRunStepStatus::Running, edge_id: None }],
            );
            assert_eq!(on.step, Some(step));
        });
    }

    /// **A run just launched stands at the step it opens first** — the built-in that takes a task,
    /// though nothing is open there yet.
    #[test]
    fn a_run_just_launched_stands_at_the_step_it_opens_first() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let run = crate::ops::automation_run::launch_past_the_task_checks(tx, automation.id, &here(&claude()))
                .expect("launch");
            let Waiting::Step(entry) = next_def(tx.conn(), run.id).expect("next") else {
                panic!("the entry is what a fresh run waits for")
            };

            let waiting = trail(tx.conn(), run.id).expect("trail");
            assert!(waiting.passed.is_empty());
            assert_eq!(waiting.at, born(tx, &automation).entry_placement_id);
            assert!(waiting.steps.is_empty());
            assert!(entry.step_id.is_some());
            assert_eq!(waiting.step, entry.step_id);
        });
    }

    /// **The steps inside one spot fold into one pass** — the picture draws spots, so going from one
    /// step of an action to the next lights no new box and walks no line of the automation's.
    #[test]
    fn the_steps_inside_one_spot_fold_into_one_pass() {
        with_tx(|tx| {
            let (automation, first, onward) = two_spots(tx);
            let second = onward.to_id.expect("the line goes on to the second spot");
            let placement = read::automation_placement(tx.conn(), second).expect("read").expect("the spot");
            let action =
                read::automation_action(tx.conn(), placement.action_id).expect("read").expect("its action");
            let outer = only_step(tx, &action);
            let inner = a_second_step(tx, &action, &placement);
            automation::edge_add(tx, AutomationPictureOwner::Action, inner.id, None, EdgeTarget::Exit(None), None)
                .expect("the second step leaves the action by its done way out");
            let between_steps = read::automation_edge_for_exit(
                tx.conn(),
                AutomationPictureOwner::Action,
                outer.id,
                exit_id(tx, AutomationOwner::Step, outer.id, None),
            )
            .expect("read")
            .expect("the line from the first step to the second");
            let run = standing_between(tx, &automation);

            let opened = open_next(tx, run.id);
            crate::ops::automation_report::done(tx, opened.id, None, "read it").expect("report");
            let inside = trail(tx.conn(), run.id).expect("trail");
            assert_eq!(inside.passed.len(), 2, "going on inside the spot is not a new pass");
            assert_eq!(inside.passed[1].placement_id, Some(second));
            assert_eq!(inside.passed[1].exit_id, None, "it has not left the spot yet");
            assert_eq!(inside.passed[1].edge_id, None);
            assert_eq!(inside.at, Some(second));
            let first_step = PassedStep {
                step_id: Some(outer.id),
                status: AutomationRunStepStatus::Done,
                edge_id: Some(between_steps.id),
            };
            assert_eq!(inside.steps, vec![first_step.clone()], "the step it passed, and the line it walked on");
            assert_eq!(inside.step, Some(inner.id), "the step it is about to open");

            let last = open_next(tx, run.id);
            let on = trail(tx.conn(), run.id).expect("trail");
            assert_eq!(on.passed.len(), 2);
            assert_eq!(
                on.steps,
                vec![
                    first_step,
                    PassedStep { step_id: Some(inner.id), status: AutomationRunStepStatus::Running, edge_id: None },
                ],
            );
            assert_eq!(on.step, Some(inner.id));
            crate::ops::automation_report::done(tx, last.id, None, "read it again").expect("report");
            let left = trail(tx.conn(), run.id).expect("trail");
            assert_eq!(left.passed.len(), 2);
            assert_eq!(left.passed[0].placement_id, Some(first.id));
            assert_eq!(
                left.passed[1].exit_id,
                Some(exit_id(tx, AutomationOwner::Action, action.id, None)),
                "the pass ends on the action's way out the last step returned to",
            );
            assert!(left.passed[1].edge_id.is_some(), "the line the automation draws after it");
            assert!(left.steps.is_empty(), "once it has left the spot, no step inside it is lit");
        });
    }

    /// **A second launch does not wait for the first** (`AMB-D-947`). With room for two, both are
    /// `running` from the moment they are made and both carry a `started_at`.
    #[test]
    fn a_second_launch_starts_beside_the_first_rather_than_behind_it() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            crate::ops::test_support::room_for(tx, automation.id, 2);
            let startable = claude();
            let first = launch(tx, automation.id, &here(&startable)).expect("launch");
            let second = launch(tx, automation.id, &here(&startable)).expect("launch");

            for run in [&first, &second] {
                assert_eq!(run.status, AutomationRunStatus::Running);
                assert!(run.started_at.is_some(), "a launch starts on the spot");
            }
            assert_eq!(
                read::automation_run_ids_running(tx.conn()).expect("running").len(),
                2,
                "both are going at once",
            );
        });
    }

    /// **A launch past the most runs an automation may have going is refused** — and a paused run holds
    /// its place as much as a running one (`AMB-D-961`), so pausing one does not make room.
    #[test]
    fn a_launch_past_the_most_runs_under_way_is_refused_and_a_paused_one_counts() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            crate::ops::test_support::room_for(tx, automation.id, 2);
            let startable = claude();
            let first = launch(tx, automation.id, &here(&startable)).expect("the first is under the most");
            let second = launch(tx, automation.id, &here(&startable)).expect("the second reaches it");
            let refused = |tx: &WriteTx<'_>| {
                let err = launch(tx, automation.id, &here(&startable)).expect_err("a third is past the most");
                let Error::Invalid(msg) = err else { panic!("a launch past the most is invalid") };
                assert_eq!(msg.code(), Some(ErrorCode::InvalidAutomationRunLimit));
                assert_eq!(
                    msg.fields().iter().collect::<Vec<_>>(),
                    vec![
                        ("automation", automation.name.as_str()),
                        ("max", "2"),
                        ("runs", format!("{}, {}", first.id, second.id).as_str()),
                    ],
                );
            };
            refused(tx);

            crate::ops::automation_stop::pause(tx, first.id).expect("pause");
            let pausing = read::automation_run(tx.conn(), first.id).expect("read").expect("the run");
            let at_end = crate::model::AutomationPauseKind::EndOfAction;
            crate::ops::automation_stop::settle(tx, pausing, at_end).expect("settle");
            let paused = read::automation_run(tx.conn(), first.id).expect("read").expect("the run");
            assert_eq!(paused.status, AutomationRunStatus::Paused);
            refused(tx);
        });
    }

    /// **A launch at the most runs that go at once is refused, whatever seats are free** (`AMB-D-1145`) —
    /// the runs counted in every role, as many as the launch standing holds. A test run is not held to
    /// it. With the limit lifted, the free seat takes a run again.
    #[test]
    fn a_launch_at_the_run_limit_is_refused_whatever_seats_are_free() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            crate::ops::test_support::room_for(tx, automation.id, 3);
            let startable = claude();
            let first = launch(tx, automation.id, &here(&startable)).expect("the first");
            let launch_id = first.launch_id.expect("a launch");
            let second = launch(tx, automation.id, &here(&startable)).expect("no limit yet");
            launch_limit_set(tx, launch_id, Some(2)).expect("two at once");

            let err =
                launch(tx, automation.id, &here(&startable)).expect_err("a seat is free, but two is the most");
            let Error::Invalid(msg) = err else { panic!("a launch at the limit is invalid") };
            assert_eq!(msg.code(), Some(ErrorCode::InvalidAutomationRunLimit));
            assert_eq!(
                msg.fields().iter().collect::<Vec<_>>(),
                vec![
                    ("automation", automation.name.as_str()),
                    ("max", "2"),
                    ("runs", format!("{}, {}", first.id, second.id).as_str()),
                ],
            );

            launch_limit_set(tx, launch_id, None).expect("no limit");
            launch(tx, automation.id, &here(&startable)).expect("the free seat takes a run");

            launch_limit_set(tx, launch_id, Some(1)).expect("below the runs under way");
            let role = rehearsal_seats(tx.conn(), automation.id, ReadsFrom::Saved).expect("seats")[0].0;
            let tried = launch_in_seat_past_the_limit(
                tx,
                automation.id,
                &here(&startable),
                &HandedAtLaunch::default(),
                role,
            )
            .expect("a test run is not held to it");
            assert_eq!(tried.launch_id, None, "and joins no launch");
        });
    }

    /// **A trigger is not held back by the most runs that go at once** (`AMB-D-1259`): it writes its
    /// pending start all the same, and the start waits for room. The launch is given no run while it is
    /// at the limit, and is given one that takes the start once the limit is lifted.
    #[test]
    fn a_trigger_at_the_run_limit_writes_its_pending_start_and_the_start_waits_for_room() {
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            let due = trigger.next_at;
            let startable = claude();
            let by = here(&startable);
            let run = fired_run(tx, trigger.id, &by, due, None, None, &[]).expect("fire").expect("a run");
            crate::ops::test_support::open_next(tx, run.id, Some(&startable));
            let launch = run.launch_id.expect("a launch");
            let then = crate::model::TriggerWhen::Every { minutes: 24 * 60 }.after(due);
            launch_headcount_set(tx, launch, role.id, 2).expect("a second seat");
            launch_limit_set(tx, launch, Some(1)).expect("one at once");

            assert_eq!(trigger_check(tx.conn(), trigger.id, then).expect("check").held, None, "not held back");
            assert_eq!(triggers_due(tx.conn(), then).expect("ask").due, vec![trigger.id], "due at the limit");
            let Some(Fired::PendingStart(pending)) = fire(tx, trigger.id, &by, then, None, None, &[]).expect("fire")
            else {
                panic!("a pending start is written");
            };
            assert!(top_up(tx, launch, &by).expect("top up").is_none(), "no run at the limit");
            let waits = launch_state(tx.conn(), launch).expect("state");
            let waiting = waits.roles.iter().find(|r| r.name == role.name).expect("the role");
            assert!(waiting.at_run_limit, "the role waits for room");

            launch_limit_reset(tx, launch).expect("back to no limit");
            let second = top_up(tx, launch, &by).expect("top up").expect("a run for the start");
            assert_eq!(second.role_id, Some(role.id));
            crate::ops::test_support::open_next(tx, second.id, Some(&startable));
            let held = read::automation_pending_starts_taken_by(tx.conn(), second.id).expect("read");
            assert_eq!(held.iter().map(|h| h.id).collect::<Vec<_>>(), vec![pending.id], "and takes it");
        });
    }

    /// **A trigger's pending start is weighed by the launch's ranking as a task is** (`AMB-D-1267`,
    /// `AMB-D-1260`): with room under the run limit again, the seat goes to the role started by a trigger
    /// where the launch ranks it above the role started by a task, though the task has waited longer —
    /// and to the task where the ranking is off.
    #[test]
    fn a_pending_start_takes_the_seat_by_the_ranking_as_a_task_does() {
        use crate::ops::test_support::mk_task_in;
        for (on, goes_first) in [(false, "the task"), (true, "the pending start")] {
            with_tx(|tx| {
                let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
                let taking = born(tx, &automation);
                for title in ["一件", "もう一件"] {
                    let task = mk_task_in(tx, title, Some(automation.project_id));
                    give_to(tx, task, taking.id);
                    crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai)
                        .expect("give it to the AI");
                    tx.conn()
                        .execute(
                            "UPDATE task SET created_at = ?1, status_changed_at = ?1 WHERE id = ?2",
                            rusqlite::params!["2026-01-01T00:00:00Z", task],
                        )
                        .expect("made long ago");
                }
                let startable = claude();
                let by = here(&startable);
                let first = start(tx, automation.id, &by).expect("start").run().expect("a run");
                assert_eq!(first.role_id, Some(taking.id));
                crate::ops::test_support::open_next(tx, first.id, Some(&startable));
                let launch = first.launch_id.expect("a launch");
                launch_headcount_set(tx, launch, taking.id, 2).expect("a second seat");
                launch_limit_set(tx, launch, Some(1)).expect("one at once");
                let mut order = launch_ranking(tx.conn(), launch).expect("read").launch.order;
                order.retain(|&id| id != role.id);
                order.insert(0, role.id);
                launch_priority_set(tx, launch, Some(on), Some(&order)).expect("the trigger's role first");

                let trigger = aimed_at(tx, &automation, role.id);
                let Some(Fired::PendingStart(_)) =
                    fire(tx, trigger.id, &by, trigger.next_at, None, None, &[]).expect("fire")
                else {
                    panic!("a pending start is written at the limit");
                };
                launch_limit_set(tx, launch, Some(2)).expect("room for one more");
                let next = top_up(tx, launch, &by).expect("top up").expect("a run");
                let expected = if on { role.id } else { taking.id };
                assert_eq!(next.role_id, Some(expected), "{goes_first} goes first");
            });
        }
    }

    /// **What was handed is refused before the most runs under way is**: a launch handed the wrong
    /// thing would not go through with room to spare either, so that is the refusal it gets.
    #[test]
    fn what_was_handed_is_refused_before_the_most_runs_under_way() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            crate::ops::test_support::room_for(tx, automation.id, 1);
            let startable = claude();
            launch(tx, automation.id, &here(&startable)).expect("the first reaches the most");
            let untitled = HandedAtLaunch { notes: Some("what to do".into()), ..Default::default() };
            let err = crate::ops::test_support::launch_handing_saved(tx, automation.id, &here(&startable), &untitled)
                .expect_err("handed a task with no title");
            assert!(err.to_string().contains("needs a title"), "{err}");
        });
    }

    /// The action a placement of `launchable` stands on, given a second step its one step goes on to.
    fn a_second_step(
        tx: &WriteTx<'_>,
        action: &AutomationAction,
        placement: &AutomationPlacement,
    ) -> crate::model::AutomationStep {
        let first = only_step(tx, action);
        let second = automation::step_add(tx, action.id, NewStep::new("見直す", "review"))
            .expect("second step");
        automation::placement_step_set(tx, placement.id, second.id, "claude", None)
            .expect("choose who carries it out");
        let on = AutomationPictureOwner::Action;
        let done_exit = exit_id(tx, AutomationOwner::Step, first.id, None);
        let leaves = read::automation_edge_for_exit(tx.conn(), on, first.id, done_exit)
            .expect("read")
            .expect("the line out of the first step");
        automation::edge_update(tx, leaves.id, Some(EdgeTarget::Go(second.id)), None).expect("on");
        second
    }

    #[test]
    fn a_way_out_inside_an_action_with_nothing_after_it_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let second = a_second_step(tx, &action, &placement);
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::OpenExit {
                    step: "見直す".into(),
                    exit: crate::model::DONE_EXIT.into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: Some(second.id),
                }],
                "the second step's done way out leads nowhere inside the action",
            );
        });
    }

    /// **A line returning to a way out of the action stays on it when the way out is renamed, and goes
    /// with it when it is deleted** (`AMB-D-961`). The line keys the row, so a rename changes nothing
    /// the check reads; a delete takes the line, which leaves the step's way out leading nowhere.
    #[test]
    fn a_way_out_inside_follows_the_action_s_way_out_through_a_rename_and_goes_with_it() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let second = a_second_step(tx, &action, &placement);
            let mine = automation::exit_add(tx, AutomationOwner::Action, action.id, Some("差し戻し"))
                .expect("the action's way out");
            // The run holds the task here, so the line out of it closes the task on the way.
            crate::ops::test_support::mk_closed_after(tx, &automation, placement.id, Some("差し戻し"));
            automation::edge_add(
                tx,
                AutomationPictureOwner::Action,
                second.id,
                None,
                EdgeTarget::Exit(Some("差し戻し".into())),
                None,
            )
            .expect("return to it");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
            );

            automation::exit_rename(tx, mine.id, Some("戻す")).expect("rename");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
                "both lines stay on the way out they key",
            );

            automation::exit_delete(tx, mine.id).expect("delete");
            let unmet =
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check");
            assert!(
                unmet.contains(&Unmet::OpenExit {
                    step: "見直す".into(),
                    exit: crate::model::DONE_EXIT.into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: Some(second.id),
                }),
                "the line returning to it went with it: {unmet:?}",
            );
        });
    }

    #[test]
    fn a_required_input_inside_an_action_nothing_reaches_is_refused() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let second = a_second_step(tx, &action, &placement);
            let on = AutomationPictureOwner::Action;
            automation::edge_add(tx, on, second.id, None, EdgeTarget::Exit(None), None).expect("edge");
            automation::port_add(
                tx,
                AutomationPortOwner::Step,
                second.id,
                AutomationPortDirection::In,
                "下書き",
                AutomationPortKind::Value,
                true,
            )
            .expect("in");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "見直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: Some(second.id),
                }],
            );

            // Wired from the first step's way out, which hands on nothing of that name yet.
            let first = only_step(tx, &action);
            automation::wire_add(tx, on, first.id, None, "下書き", second.id, "下書き")
                .expect_err("a wire from an output nobody declared is refused while building");
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, first.id, None)
                .expect("read")
                .expect("way out");
            automation::port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "下書き",
                AutomationPortKind::Value,
                false,
            )
            .expect("out");
            automation::wire_add(tx, on, first.id, None, "下書き", second.id, "下書き")
                .expect("wire");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![],
                "the first step inside hands it on",
            );
        });
    }

    /// **The action's own way out with a required output, and a way out of its step returning to it.**
    /// The output is declared on the action's way out alone: nothing inside hands anything to it yet.
    fn fails_with_a_report(tx: &WriteTx<'_>, action: &AutomationAction) -> i64 {
        mk_exit(tx, action, "落ちた");
        let failed = exit_id(tx, AutomationOwner::Action, action.id, Some("落ちた"));
        automation::port_add(
            tx,
            AutomationPortOwner::Exit,
            failed,
            AutomationPortDirection::Out,
            "報告",
            AutomationPortKind::Value,
            true,
        )
        .expect("the action's output");
        failed
    }

    /// Declare the output on the step's way out of the same name, and wire it into the action's edge.
    fn the_step_hands_on_the_report(tx: &WriteTx<'_>, action: &AutomationAction) {
        let step = only_step(tx, action);
        let failed = exit_id(tx, AutomationOwner::Step, step.id, Some("落ちた"));
        automation::port_add(
            tx,
            AutomationPortOwner::Exit,
            failed,
            AutomationPortDirection::Out,
            "報告",
            AutomationPortKind::Value,
            false,
        )
        .expect("the step's output");
        automation::wire_add(
            tx,
            AutomationPictureOwner::Action,
            step.id,
            Some("落ちた"),
            "報告",
            ACTION_BOUNDARY,
            "報告",
        )
        .expect("the wire out to the action");
    }

    fn unfilled_report(placement: Option<i64>) -> Unmet {
        Unmet::UnfilledExitOutput {
            action: "直す".into(),
            exit: "落ちた".into(),
            port: "報告".into(),
            placement,
        }
    }

    /// **A required output of one of the action's ways out that no step inside hands anything to is
    /// refused on save**, named by the action, the way out and the output. The wire from the step whose
    /// way out returns to it lets the action be saved.
    #[test]
    fn a_required_output_of_an_actions_way_out_nothing_inside_fills_is_refused_on_save() {
        with_tx(|tx| {
            let (_, action, _) = launchable(tx);
            fails_with_a_report(tx, &action);
            assert_eq!(check_action(tx.conn(), action.id).expect("check"), vec![unfilled_report(None)]);
            let Error::NotReady(msg) = automation::action_save(tx, action.id).expect_err("refused") else {
                panic!("a save that cannot go ahead is not_ready")
            };
            assert_eq!(
                msg.parts().iter().map(|p| p.code()).collect::<Vec<_>>(),
                vec![Some(ErrorCode::NotReadyAutomationUnfilledExitOutput)],
            );
            let fields: Vec<(&str, &str)> = msg.parts()[0].fields().iter().collect();
            for named in [("action", "直す"), ("exit", "落ちた"), ("port", "報告")] {
                assert!(fields.contains(&named), "{fields:?}");
            }
            let en = msg.parts()[0].en();
            for name in ["'直す'", "'落ちた'", "'報告'", "automation wire-add"] {
                assert!(en.contains(name), "{en}");
            }

            the_step_hands_on_the_report(tx, &action);
            assert_eq!(check_action(tx.conn(), action.id).expect("check"), vec![]);
            automation::action_save(tx, action.id).expect("saved once the step inside hands it on");
        });
    }

    /// **A wire into the action's edge from a way out that returns to another of its ways out fills
    /// nothing** — a run leaving by the one the output hangs on never read it ([`wired_into`]).
    #[test]
    fn a_wire_from_a_way_out_returning_elsewhere_does_not_fill_the_actions_output() {
        with_tx(|tx| {
            let (_, action, _) = launchable(tx);
            fails_with_a_report(tx, &action);
            the_step_hands_on_the_report(tx, &action);
            let step = only_step(tx, &action);
            let failed = exit_id(tx, AutomationOwner::Step, step.id, Some("落ちた"));
            let line = read::automation_edge_for_exit(tx.conn(), AutomationPictureOwner::Action, step.id, failed)
                .expect("read")
                .expect("the line back to the action");
            automation::edge_update(tx, line.id, Some(EdgeTarget::Exit(None)), None)
                .expect("return to the done way out instead");
            assert_eq!(check_action(tx.conn(), action.id).expect("check"), vec![unfilled_report(None)]);
        });
    }

    /// **A placement standing on a saved version missing the wire is refused at launch**, though the
    /// action as it is written now has it: the check reads the version the placement stands on.
    #[test]
    fn a_saved_version_with_an_unfilled_output_is_refused_at_launch() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            fails_with_a_report(tx, &action);
            crate::ops::test_support::mk_closed_after(tx, &automation, placement.id, Some("落ちた"));
            automation::action_version_add(tx, action.id).expect("a version saved before the check was");
            tx.conn()
                .execute("UPDATE automation_placement SET version = 1 WHERE id = ?1", [placement.id])
                .expect("stand the placement on version 1");
            the_step_hands_on_the_report(tx, &action);
            assert_eq!(check_action(tx.conn(), action.id).expect("check"), vec![], "written now, it has the wire");
            assert_eq!(checked(tx, &automation), vec![unfilled_report(Some(placement.id))]);
            // The wire written now reaches the launch only once saved and stood on, so the line says so.
            let said = unfilled_report(Some(placement.id)).say();
            for named in ["automation wire-add", "automation action-save", "automation place-version"] {
                assert!(said.contains(named), "{said}");
            }
        });
    }

    /// **A wire from a step's own way out inside the action does not feed its input** (`AMB-T-5641`), as
    /// on the automation's picture: the first time the step opens nothing has left by it yet.
    #[test]
    fn a_wire_from_a_steps_own_way_out_inside_does_not_feed_its_input() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let second = a_second_step(tx, &action, &placement);
            let on = AutomationPictureOwner::Action;
            automation::edge_add(tx, on, second.id, None, EdgeTarget::Exit(None), None).expect("edge");
            automation::port_add(
                tx,
                AutomationPortOwner::Step,
                second.id,
                AutomationPortDirection::In,
                "下書き",
                AutomationPortKind::Value,
                true,
            )
            .expect("in");
            let exit = read::automation_exit_by_name(tx.conn(), AutomationOwner::Step, second.id, None)
                .expect("read")
                .expect("way out");
            automation::port_add(
                tx,
                AutomationPortOwner::Exit,
                exit.id,
                AutomationPortDirection::Out,
                "下書き",
                AutomationPortKind::Value,
                false,
            )
            .expect("out");
            automation::wire_add(tx, on, second.id, None, "下書き", second.id, "下書き")
                .expect("wire back into itself");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "見直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: Some(second.id),
                }],
                "the only wire into it comes back from its own way out",
            );
        });
    }

    #[test]
    fn an_input_inside_handed_on_by_the_action_counts_only_where_the_action_is_fed() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            // Optional on the action, so only the step inside asks for it.
            mk_in(tx, &action, "下書き", AutomationPortKind::Value, false);
            let step = only_step(tx, &action);
            let port = read::automation_ports_of(
                tx.conn(),
                AutomationPortOwner::Step,
                step.id,
                AutomationPortDirection::In,
            )
            .expect("read")
            .into_iter()
            .find(|p| p.name == "下書き")
            .expect("the step's input");
            automation::port_update(tx, port.id, None, None, Some(true), None, None, None, None).expect("required inside");
            assert_eq!(
                check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check"),
                vec![Unmet::UnwiredInput {
                    step: "直す".into(),
                    port: "下書き".into(),
                    builtin: None,
                    placement: Some(placement.id),
                    inside: Some(step.id),
                }],
                "the wire from the action carries nothing while nothing reaches the action",
            );
        });
    }

    /// **The same gap in an action placed twice is two reasons, one per placement** — a name cannot say
    /// which of the two boxes a reason is about, and the placement can. The one reason about the
    /// automation as a whole names none.
    #[test]
    fn the_same_gap_in_an_action_placed_twice_is_named_once_per_placement() {
        with_tx(|tx| {
            let automation = mk_automation(tx, "二度置く");
            let (action, first) = mk_placed(tx, &automation, "直す", "fix it", "claude");
            let second = a_second_step(tx, &action, &first);
            let again = automation::placement_add(tx, automation.id, action.id).expect("place it again");
            automation::edge_add(
                tx,
                AutomationPictureOwner::Automation,
                first.id,
                None,
                EdgeTarget::Go(again.id),
                None,
            )
            .expect("on to the second placement");
            start_at(tx, automation.id, first.id);
            let unmet = check(tx.conn(), automation.id, Some(&claude()), nothing_asked(), None).expect("check");
            let about = |at: i64| Unmet::OpenExit {
                step: "見直す".into(),
                exit: crate::model::DONE_EXIT.into(),
                builtin: None,
                placement: Some(at),
                inside: Some(second.id),
            };
            assert!(unmet.contains(&about(first.id)), "{unmet:?}");
            assert!(unmet.contains(&about(again.id)), "{unmet:?}");
            let fields = about(again.id).msg().fields().iter().map(|(k, v)| (k, v.to_string())).collect::<Vec<_>>();
            assert!(fields.contains(&("placement", again.id.to_string())), "{fields:?}");
            assert!(fields.contains(&("inside_step", second.id.to_string())), "{fields:?}");
            assert_eq!(Unmet::RoleStartsNowhere { role: "見る".into() }.placement(), None);
        });
    }

    /// **What a trigger's script said is read from its `output.json` alone** — `"file"` true or false
    /// under version 1, which hands on nothing, and `"start"` under version 2. Every other way it ended,
    /// an exit code of 0 with no answer included, is not an answer.
    #[test]
    fn a_trigger_script_answers_in_its_output_not_its_exit_code() {
        use automation_script::Ended;
        let script = StepScript { program: "/usr/local/bin/judge".into(), args: Vec::new(), timeout_minutes: 5 };
        let wrote = |output: serde_json::Value| Ended::Wrote { output, files: Vec::new() };
        assert_eq!(
            script_said(&script, &wrote(serde_json::json!({ "version": 1, "file": true }))),
            Ok(Some(ScriptWrote::default()))
        );
        assert_eq!(script_said(&script, &wrote(serde_json::json!({ "version": 1, "file": false }))), Ok(None));
        assert_eq!(script_said(&script, &wrote(serde_json::json!({ "version": 2, "start": false }))), Ok(None));
        assert_eq!(
            script_said(&script, &wrote(serde_json::json!({ "version": 2, "start": true }))),
            Ok(Some(ScriptWrote::default()))
        );
        for unshaped in [
            serde_json::json!({ "file": true }),
            serde_json::json!({ "version": 2, "file": true }),
            serde_json::json!({ "version": 1, "start": true }),
            serde_json::json!({ "version": 3, "start": true }),
            serde_json::json!({ "version": 1 }),
            serde_json::json!({ "version": 1, "file": "yes" }),
            serde_json::json!({ "version": 2, "start": true, "title": 3 }),
            serde_json::json!({ "version": 2, "start": true, "key": ["a"] }),
        ] {
            let said = script_said(&script, &wrote(unshaped.clone()));
            assert!(said.as_ref().is_err_and(|why| why.contains("not in the shape")), "{unshaped}: {said:?}");
        }
        for ended in [Ended::NotStarted("no such file".into()), Ended::TimedOut, Ended::Stopped, Ended::NoOutput] {
            assert!(script_said(&script, &ended).is_err(), "{ended:?} is no answer");
        }
        assert_eq!(
            script_said(&script, &Ended::TimedOut),
            Err("the program was still running after 5 minutes, and was stopped".to_string())
        );
    }

    /// **A trigger's script is run and heard**: what it writes to `AMENBO_OUTPUT` is its answer, and one
    /// that ends other than with 0 has none, whatever it wrote.
    #[cfg(unix)]
    #[test]
    fn a_trigger_script_is_run_and_its_answer_read() {
        let sh = |body: &str| StepScript {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), body.into()],
            timeout_minutes: crate::model::DEFAULT_SCRIPT_TIMEOUT_MINUTES,
        };
        let yes = sh(r#"echo '{"version":1,"file":true}' > "$AMENBO_OUTPUT""#);
        assert_eq!(ask_script(&yes, || false), Ok(Some(ScriptWrote::default())));
        let no = sh(r#"echo '{"version":1,"file":false}' > "$AMENBO_OUTPUT""#);
        assert_eq!(ask_script(&no, || false), Ok(None));
        let fell = sh(r#"echo '{"version":1,"file":true}' > "$AMENBO_OUTPUT"; exit 3"#);
        assert_eq!(
            ask_script(&fell, || false),
            Err(Unanswered { why: "the program ended with exit code 3".into(), output_tail: None })
        );
    }

    /// **A trigger's program that gives no answer keeps the end of what it printed** — the one that asks
    /// and the one that writes the task alike, whether it ended other than with 0 or its `output.json` is
    /// not in the shape — as the refusal's `output_tail`, apart from its sentence. One that printed
    /// nothing keeps none.
    #[cfg(unix)]
    #[test]
    fn a_trigger_script_that_fails_keeps_the_end_of_what_it_printed() {
        let sh = |body: &str| StepScript {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), body.into()],
            timeout_minutes: crate::model::DEFAULT_SCRIPT_TIMEOUT_MINUTES,
        };
        let asking = |body: &str| TriggerScripts { ask: Some(sh(body)), write: None };
        let writing = |body: &str| TriggerScripts { ask: None, write: Some(sh(body)) };
        let kept = |scripts: &TriggerScripts| {
            let why = ask_trigger(scripts, || false).expect_err("no answer");
            crate::model::Refused::of(&unanswered(&why))
        };

        for scripts in [asking("echo 'not logged in' >&2; exit 1"), writing("echo 'not logged in' >&2; exit 1")] {
            let why = kept(&scripts);
            assert_eq!(why.code, "invalid_trigger_script_unanswered");
            assert_eq!(why.message, "the trigger's script gave no answer: the program ended with exit code 1");
            assert_eq!(why.fields.get("output_tail").map(String::as_str), Some("not logged in"), "{scripts:?}");
        }
        let unshaped = kept(&asking(r#"echo looked; echo '{}' > "$AMENBO_OUTPUT""#));
        assert_eq!(unshaped.fields.get("output_tail").map(String::as_str), Some("looked"));
        for silent in [asking("exit 1"), writing("exit 1"), asking("echo; echo '  '; exit 1")] {
            let why = kept(&silent);
            assert_eq!(why.fields.keys().collect::<Vec<_>>(), ["why"], "{silent:?}");
        }
    }

    /// **What is kept of what a trigger's program printed is its end**, within
    /// [`UNANSWERED_TAIL_BYTES`], with no character cut in two.
    #[test]
    fn what_a_failed_trigger_script_printed_is_kept_to_a_limit() {
        let printed = format!("{}の終わり\n", "あ".repeat(UNANSWERED_TAIL_BYTES));
        let tail = Unanswered::printing("why".into(), &printed).output_tail.expect("it printed");
        assert!(tail.len() <= UNANSWERED_TAIL_BYTES && tail.len() > UNANSWERED_TAIL_BYTES - "あ".len());
        assert!(tail.starts_with('あ') && tail.ends_with("あの終わり"), "{tail}");
    }

    /// A refusal kept before the end of what was printed was kept with it still reads.
    #[test]
    fn a_refusal_kept_with_no_output_still_reads() {
        let kept = r#"{"code":"invalid_trigger_script_unanswered","message":"m","fields":{"why":"w"}}"#;
        let read: crate::model::Refused = serde_json::from_str(kept).expect("reads");
        assert_eq!(read.fields.get("why").map(String::as_str), Some("w"));
        assert_eq!(read.fields.get("output_tail"), None);
        assert_eq!(serde_json::to_string(&read).expect("writes"), kept, "and is written as it was");
    }

    /// **What the program of a trigger's task wrote is read from its `output.json` alone** — a title
    /// that is not blank, and notes that may be left out, under version 1. Any other shape, and any
    /// other way it ended, is nothing to file. Version 2 is read by
    /// [`a_program_writes_what_it_hands_on_in_version_2`].
    #[test]
    fn a_trigger_task_script_writes_its_title_and_notes_in_its_output() {
        use automation_script::Ended;
        let script = StepScript { program: "/usr/local/bin/write-task".into(), args: Vec::new(), timeout_minutes: 5 };
        let wrote = |output: serde_json::Value| Ended::Wrote { output, files: Vec::new() };
        assert_eq!(
            script_wrote(&script, &wrote(serde_json::json!({ "version": 1, "title": " 受信箱を見る ", "notes": "三通" }))),
            Ok(ScriptWrote { title: "受信箱を見る".into(), notes: "三通".into(), ..ScriptWrote::default() })
        );
        assert_eq!(
            script_wrote(&script, &wrote(serde_json::json!({ "version": 1, "title": "見る" }))),
            Ok(ScriptWrote { title: "見る".into(), ..ScriptWrote::default() }),
            "no notes"
        );
        assert_eq!(
            script_wrote(
                &script,
                &Ended::Wrote {
                    output: serde_json::json!({ "version": 1, "title": "見る", "data": { "a": 1 }, "key": "k" }),
                    files: vec![("a.txt".into(), b"a".to_vec())],
                }
            ),
            Ok(ScriptWrote { title: "見る".into(), ..ScriptWrote::default() }),
            "version 1 hands on a title and notes, nothing more"
        );
        for unshaped in [
            serde_json::json!({ "title": "見る" }),
            serde_json::json!({ "version": 3, "title": "見る" }),
            serde_json::json!({ "version": 1 }),
            serde_json::json!({ "version": 1, "title": "  " }),
            serde_json::json!({ "version": 1, "title": 3 }),
            serde_json::json!({ "version": 1, "title": "見る", "notes": ["a"] }),
        ] {
            let said = script_wrote(&script, &wrote(unshaped.clone()));
            assert!(said.as_ref().is_err_and(|why| why.contains("not in the shape")), "{unshaped}: {said:?}");
        }
        for ended in [Ended::NotStarted("no such file".into()), Ended::TimedOut, Ended::Stopped, Ended::NoOutput] {
            assert!(script_wrote(&script, &ended).is_err(), "{ended:?} is nothing to file");
        }
    }

    /// **A trigger's programs are run in turn**: the one that asks first, and the one that writes the
    /// task only once it said yes. One saying no leaves the other unrun, and either falling over is no
    /// answer at all.
    #[cfg(unix)]
    #[test]
    fn a_trigger_asks_first_and_then_has_its_task_written() {
        let sh = |body: &str| StepScript {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), body.into()],
            timeout_minutes: crate::model::DEFAULT_SCRIPT_TIMEOUT_MINUTES,
        };
        let yes = sh(r#"echo '{"version":1,"file":true}' > "$AMENBO_OUTPUT""#);
        let no = sh(r#"echo '{"version":1,"file":false}' > "$AMENBO_OUTPUT""#);
        let write = sh(r#"echo '{"version":1,"title":"見る","notes":"三通"}' > "$AMENBO_OUTPUT""#);
        let fell = sh("exit 3");

        let both = TriggerScripts { ask: Some(yes.clone()), write: Some(write.clone()) };
        assert_eq!(
            ask_trigger(&both, || false),
            Ok(Some(ScriptsSaid {
                scripts: both.clone(),
                asked: Some(ScriptWrote::default()),
                wrote: Some(ScriptWrote { title: "見る".into(), notes: "三通".into(), ..ScriptWrote::default() }),
            }))
        );
        let asked = TriggerScripts { ask: Some(yes), write: None };
        assert_eq!(
            ask_trigger(&asked, || false),
            Ok(Some(ScriptsSaid { scripts: asked.clone(), asked: Some(ScriptWrote::default()), wrote: None }))
        );
        let written = TriggerScripts { ask: None, write: Some(write.clone()) };
        assert!(ask_trigger(&written, || false).is_ok_and(|said| said.is_some_and(|said| said.wrote.is_some())));

        // Saying no, the writer is never run: one that would fall over is not heard from.
        assert_eq!(ask_trigger(&TriggerScripts { ask: Some(no), write: Some(fell.clone()) }, || false), Ok(None));
        assert_eq!(
            ask_trigger(&TriggerScripts { ask: Some(fell.clone()), write: Some(write) }, || false),
            Err(Unanswered { why: "the program ended with exit code 3".into(), output_tail: None })
        );
        assert!(ask_trigger(&TriggerScripts { ask: None, write: Some(fell) }, || false).is_err());
    }

    /// **Version 2 hands on what the program writes** (`AMB-D-1133`) — the title and key trimmed, the
    /// notes as written, the data as JSON text, each optional, and the files it left beside
    /// `output.json` — whether it is the program asked first, beside `"start"`, or the one that writes the
    /// task. Data over [`MAX_TRIGGER_DATA_BYTES`] is not in the shape.
    #[test]
    fn a_program_writes_what_it_hands_on_in_version_2() {
        use automation_script::Ended;
        let script = StepScript { program: "/usr/local/bin/watch".into(), args: Vec::new(), timeout_minutes: 5 };
        let files = vec![("issue.md".to_string(), b"# 123".to_vec())];
        let issue = ScriptWrote {
            title: "issue #123".into(),
            notes: "画面が開かない\n".into(),
            data: Some(r#"{"issue":123}"#.into()),
            key: Some("issue-123".into()),
            files: files.clone(),
        };
        let said = Ended::Wrote {
            output: serde_json::json!({
                "version": 2, "start": true, "title": " issue #123 ", "notes": "画面が開かない\n",
                "data": { "issue": 123 }, "key": " issue-123 ",
            }),
            files: files.clone(),
        };
        assert_eq!(script_said(&script, &said), Ok(Some(issue.clone())));
        let wrote = Ended::Wrote {
            output: serde_json::json!({
                "version": 2, "title": "issue #123", "notes": "画面が開かない\n", "data": { "issue": 123 },
                "key": "issue-123",
            }),
            files: files.clone(),
        };
        assert_eq!(script_wrote(&script, &wrote), Ok(issue));

        let nothing =
            Ended::Wrote { output: serde_json::json!({ "version": 2, "key": "  ", "data": null }), files: Vec::new() };
        assert_eq!(script_wrote(&script, &nothing), Ok(ScriptWrote::default()), "a blank title is the trigger's to say");

        let data = |chars: usize| Ended::Wrote {
            output: serde_json::json!({ "version": 2, "start": true, "data": "a".repeat(chars) }),
            files: Vec::new(),
        };
        let over = data(MAX_TRIGGER_DATA_BYTES);
        assert!(script_said(&script, &over).is_err_and(|why| why.contains("over the limit")));
        assert!(script_wrote(&script, &over).is_err_and(|why| why.contains("over the limit")));
        let at_most = script_wrote(&script, &data(MAX_TRIGGER_DATA_BYTES - 2));
        assert!(at_most.is_ok_and(|wrote| wrote.data.is_some_and(|data| data.len() == MAX_TRIGGER_DATA_BYTES)));
    }

    /// **A program run for real hands on the files it leaves in `out/`**, beside `output.json`, by name.
    #[cfg(unix)]
    #[test]
    fn a_trigger_script_hands_on_the_files_it_leaves() {
        let sh = |body: &str| StepScript {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), body.into()],
            timeout_minutes: crate::model::DEFAULT_SCRIPT_TIMEOUT_MINUTES,
        };
        let watch = sh(r#"out="$(dirname "$AMENBO_OUTPUT")"; printf '# 123' > "$out/issue.md"; \
            echo '{"version":2,"start":true,"title":"issue #123","key":"issue-123"}' > "$AMENBO_OUTPUT""#);
        let said = ask_script(&watch, || false).expect("an answer").expect("to start");
        assert_eq!((said.title.as_str(), said.key.as_deref()), ("issue #123", Some("issue-123")));
        assert_eq!(said.files, vec![("issue.md".to_string(), b"# 123".to_vec())]);
    }

    /// **What a trigger hands on from its programs is picked by its task** — the program that writes the
    /// task for a `script`, the one asked first for an `asked`, and neither for the others.
    #[test]
    fn what_a_trigger_hands_on_from_its_programs_is_picked_by_its_task() {
        let script = StepScript { program: "/bin/true".into(), args: Vec::new(), timeout_minutes: 5 };
        let asked = ScriptWrote { title: "asked".into(), ..ScriptWrote::default() };
        let wrote = ScriptWrote { title: "wrote".into(), ..ScriptWrote::default() };
        let said = ScriptsSaid {
            scripts: TriggerScripts { ask: Some(script.clone()), write: Some(script.clone()) },
            asked: Some(asked.clone()),
            wrote: Some(wrote.clone()),
        };
        assert_eq!(said.handed(&crate::model::TriggerTask::Asked), Some(&asked));
        assert_eq!(said.handed(&crate::model::TriggerTask::Script { script }), Some(&wrote));
        assert_eq!(said.handed(&crate::model::TriggerTask::File { path: "/a".into() }), None);
    }

    /// **A trigger's task is read from its file as it stands** (`AMB-D-1133`) — a JSON object says its
    /// title, notes, data, files and key (`AMB-D-1137`), the key trimmed; any other file says it in
    /// lines, the first line that is not blank the title and the rest the notes. A blank file says
    /// nothing but is no error. A file not there, or JSON not in that shape, says nothing that can be
    /// handed on.
    #[test]
    fn a_trigger_task_is_read_from_its_file() {
        let dir = std::env::temp_dir().join(format!("amenbo-trigger-task-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let at = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).expect("write");
            path.to_string_lossy().into_owned()
        };
        let lines = |title: &str, notes: &str| {
            let (title, notes) = (title.into(), notes.into());
            Ok::<_, String>(TriggerSaid { title, notes, data: None, files: Vec::new(), key: None })
        };
        assert_eq!(task_from_file(&at("full.md", "\n  受信箱を見る  \r\n\n- 三通\n- 急ぎ\n\n")), lines("受信箱を見る", "- 三通\n- 急ぎ"));
        assert_eq!(
            task_from_file(&at("indented.md", "見る\n  \n\n    code\n")),
            lines("見る", "    code"),
            "a line of spaces is a blank line, and the indent of the notes is kept"
        );
        assert_eq!(task_from_file(&at("title.md", "見る")), lines("見る", ""));
        assert_eq!(task_from_file(&at("blank.md", " \n\n")), lines("", ""), "no title, and no error");
        assert_eq!(task_from_file(&at("list.json", "[1, 2]")), lines("[1, 2]", ""), "JSON but not an object");
        let gone = dir.join("gone.md").to_string_lossy().into_owned();
        assert!(task_from_file(&gone).is_err_and(|why| why.contains(&format!("the file '{gone}' is not there"))));

        let brief = dir.join("brief.md").to_string_lossy().into_owned();
        let json = |v: serde_json::Value| task_from_file(&at("task.json", &v.to_string()));
        assert_eq!(
            json(serde_json::json!({
                "version": 2,
                "title": "  issue #123  ",
                "notes": "見てほしい\n",
                "data": { "issue": 123 },
                "files": [&brief],
                "key": " issue-123 ",
            })),
            Ok(TriggerSaid {
                title: "issue #123".into(),
                notes: "見てほしい\n".into(),
                data: Some(r#"{"issue":123}"#.into()),
                files: vec![brief.clone()],
                key: Some("issue-123".into()),
            }),
        );
        assert_eq!(json(serde_json::json!({})), lines("", ""), "every key may be left out");
        assert_eq!(json(serde_json::json!({ "title": "見る", "key": "  " })), lines("見る", ""), "a blank key is none");
        assert_eq!(json(serde_json::json!({ "title": "見る", "notes": null, "data": null })), lines("見る", ""));
        let refused = |v: serde_json::Value, why: &str| {
            let said = json(v);
            assert!(said.as_ref().is_err_and(|e| e.contains(why)), "{said:?} for {why}");
        };
        refused(serde_json::json!({ "version": 1, "title": "見る" }), "\"version\" is not 2");
        refused(serde_json::json!({ "title": 1 }), "\"title\" is not a string");
        refused(serde_json::json!({ "notes": ["a"] }), "\"notes\" is not a string");
        refused(serde_json::json!({ "key": 123 }), "\"key\" is not a string");
        refused(serde_json::json!({ "files": "/a" }), "\"files\" is not a list of paths");
        refused(serde_json::json!({ "files": [1] }), "\"files\" is not a list of paths");
        refused(serde_json::json!({ "files": ["brief.md"] }), "full path");
        refused(serde_json::json!({ "data": "a".repeat(crate::model::MAX_TRIGGER_DATA_BYTES) }), "over the limit");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A trigger's room is counted in the seats of its own role** (`AMB-D-1123`): another role's seats
    /// all taken leave it room, and an `idle` writes only while none of its own is taken. Every other
    /// trigger writes whatever the seats (`AMB-D-1260`): the run waits, not the start. Where no role names
    /// where its round starts, the one set of seats counts; where its role has no seat while others do,
    /// an `idle` writes nothing.
    #[test]
    fn a_trigger_weighs_its_room_in_the_seats_of_its_own_role() {
        use crate::model::TriggerWhen;
        let seat = |role_id, headcount, under_way: &[i64]| Seats { role_id, headcount, under_way: under_way.to_vec(), held: false };
        let by_role = [seat(Some(1), 2, &[10, 11]), seat(Some(2), 2, &[12])];
        let tasks = TriggerWhen::Tasks;
        let idle = TriggerWhen::Idle;

        let room = |under_way, max| Room { under_way, max, held: false };
        assert_eq!(room_of(&by_role, Some(1)), room(2, 2));
        assert!(has_room(&tasks, 2, 2), "its own seats all taken do not hold a `tasks` back");
        assert_eq!(room_of(&by_role, Some(2)), room(1, 2));
        assert!(!has_room(&idle, 1, 2), "an idle waits until none of its own is taken");

        let idle_role = [seat(Some(1), 2, &[10, 11]), seat(Some(2), 1, &[])];
        let Room { under_way, max, .. } = room_of(&idle_role, Some(2));
        assert!(has_room(&idle, under_way, max), "the other role's runs do not hold an idle back");

        let Room { under_way, max, .. } = room_of(&by_role, Some(3));
        assert_eq!((under_way, max), (0, 0), "a role with no seat");
        assert!(!has_room(&idle, under_way, max), "no run would sit where an idle aims");

        let one_set = [seat(None, 3, &[10])];
        assert_eq!(room_of(&one_set, Some(1)), room(1, 3), "no role names a start: the one set counts");
        assert_eq!(room_of(&one_set, None), room(1, 3));

        let stopped = [Seats { held: true, ..seat(Some(1), 2, &[]) }];
        assert!(room_of(&stopped, Some(1)).held, "a role stopped taking tasks is read as stopped");
    }

    /// **An automation with a role started by a trigger beside the one started by a task**
    /// (`AMB-D-1127`) — [`launchable`], and a second role started by a trigger at an agent's step whose
    /// way out ends the run. Answers the automation, that role and where its round starts.
    fn with_a_role_started_by_a_trigger(
        tx: &WriteTx<'_>,
    ) -> (Automation, crate::model::AutomationRole, AutomationPlacement) {
        let (automation, _, _) = launchable(tx);
        let (_, deciding) = mk_placed(tx, &automation, "決める", "decide the next work", "claude");
        automation::edge_add(tx, AutomationPictureOwner::Automation, deciding.id, None, EdgeTarget::Done, None)
            .expect("decide → end");
        let filer = NewRole {
            name: "起票係".into(),
            starts_by: Some(RoleStart::Trigger),
            entry_placement_id: Some(deciding.id),
            ..NewRole::default()
        };
        let role = automation::role_add(tx, automation.id, filer).expect("a role started by a trigger");
        assert_eq!(checked(tx, &automation), vec![], "it launches as it stands");
        (automation, role, deciding)
    }

    /// A trigger aimed at `role_id`, once a day.
    fn aimed_at(tx: &WriteTx<'_>, automation: &Automation, role_id: i64) -> crate::model::AutomationTrigger {
        let trigger = automation::NewTrigger {
            name: "毎朝の在庫確認".into(),
            role_id: Some(role_id),
            when: crate::model::TriggerWhen::Every { minutes: 24 * 60 },
            condition: None,
            script: None,
            task: automation::NewTriggerTask::Fixed { title: "在庫を見る".into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
            values: Vec::new(),
            priority: None,
            at_binding_id: None,
        };
        automation::trigger_set(tx, automation.id, Some(trigger)).expect("trigger").triggers.remove(0)
    }

    /// **A trigger of an automation nobody has saved is passed over, and starts no run**: the look does
    /// not stop on it, and a fire is refused as a launch is. Saved, the same trigger is due.
    #[test]
    fn a_trigger_of_an_automation_never_saved_is_passed_over() {
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            let due = trigger.next_at;
            let startable = claude();

            let found = triggers_due(tx.conn(), due).expect("the look goes on");
            assert!(found.due.is_empty() && found.ask.is_empty(), "{found:?}");
            let refused = super::fire(tx, trigger.id, &here(&startable), due, None, None, &[]).expect_err("never saved");
            assert!(refused.to_string().contains("has never been saved"), "{refused}");
            assert!(read::automation_run_ids(tx.conn(), automation.id).expect("runs").is_empty(), "no run made");

            automation::save(tx, automation.id, None).expect("save");
            assert_eq!(triggers_due(tx.conn(), due).expect("ask").due, vec![trigger.id]);
        });
    }

    /// The pending starts `role_id` has, however many.
    fn pending_of(tx: &WriteTx<'_>, role_id: i64) -> usize {
        read::automation_pending_starts_of_roles(tx.conn(), &[role_id]).expect("read").len()
    }

    /// `at` moved on by `seconds`, back where it is negative.
    fn moved(at: Timestamp, seconds: i64) -> Timestamp {
        Timestamp(at.0 + chrono::Duration::seconds(seconds))
    }

    /// **While every project's triggers are held for an hour, a trigger whose time has come does not
    /// start** (`AMB-D-1275`): a second before the hour is up it is held back, the look is not told it
    /// is due but wakes when the hour is up, and a fire writes nothing and leaves its time where it was.
    /// When the hour is up it starts once — its time counted on from then, so the same look does not
    /// start it a second time.
    #[test]
    fn a_trigger_held_for_an_hour_starts_once_when_the_hour_is_up() {
        use crate::ops::automation::{triggers_hold, TriggerHoldFor};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            crate::ops::test_support::save_draft(tx, automation.id);
            let startable = claude();
            let by = here(&startable);
            let held_at = trigger.next_at;
            let until = TriggerHoldFor::Hour.until(held_at).expect("an hour has an end");
            assert_eq!(until, moved(held_at, 3600));
            triggers_hold(tx, None, Some(until), Some(ActorKind::Human), held_at).expect("hold");

            let before = moved(until, -1);
            let held = TriggerHeld::TriggersHeld { all_projects: true, until: Some(until) };
            assert_eq!(trigger_check(tx.conn(), trigger.id, before).expect("check").held, Some(held));
            let found = triggers_due(tx.conn(), before).expect("ask");
            assert!(found.due.is_empty() && found.ask.is_empty(), "not due while held: {found:?}");
            assert_eq!(found.next_at, Some(until), "the look wakes when the hour is up");
            assert!(fire(tx, trigger.id, &by, before, None, None, &[]).expect("fire").is_none(), "nothing written");
            assert_eq!(pending_of(tx, role.id), 0);
            let kept = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            assert_eq!((kept.next_at, kept.last_filed_at), (trigger.next_at, None), "its time stays where it was");

            assert_eq!(trigger_check(tx.conn(), trigger.id, until).expect("check").held, None, "resumed by itself");
            assert_eq!(triggers_due(tx.conn(), until).expect("ask").due, vec![trigger.id]);
            assert!(matches!(fire(tx, trigger.id, &by, until, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            assert!(fire(tx, trigger.id, &by, until, None, None, &[]).expect("fire").is_none(), "once only");
            assert_eq!(pending_of(tx, role.id), 1);
            let after = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            let then = crate::model::TriggerWhen::Every { minutes: 24 * 60 }.after(until);
            assert_eq!((after.next_at, after.last_filed_at), (then, Some(until)), "counted on from when it started");
        });
    }

    /// **A project's triggers held for the rest of today start again as the next day begins**, on the
    /// reader's clock (`AMB-D-1275`) — here Tokyo, where the day turns at 15:00 UTC. A second before, the
    /// trigger is held back by its own project's hold; at the turn it starts once. Another project's
    /// triggers are not held by it.
    #[test]
    fn a_projects_triggers_held_for_today_start_again_as_the_next_day_begins() {
        use crate::ops::automation::{triggers_hold, TriggerHoldFor};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            crate::ops::test_support::save_draft(tx, automation.id);
            let other = mk_project(tx, "隣のPJ");
            let startable = claude();
            let by = here(&startable);
            let tokyo = chrono::FixedOffset::east_opt(9 * 3600).expect("+09:00 is a zone offset");
            // 19:00 in Tokyo, well after the trigger's time came.
            let held_at = Timestamp::parse_rfc3339("2030-06-01T10:00:00Z").expect("a time");
            assert!(trigger.next_at < held_at);
            let until = TriggerHoldFor::Today.until_in(held_at, &tokyo).expect("today has an end");
            assert_eq!(until.to_rfc3339_z(), "2030-06-01T15:00:00Z", "midnight in Tokyo");
            let hold = triggers_hold(tx, Some(automation.project_id), Some(until), Some(ActorKind::Ai), held_at)
                .expect("hold");
            assert_eq!((hold.project_id, hold.held_at, hold.until), (Some(automation.project_id), held_at, Some(until)));
            assert_eq!(trigger_hold_in_force(tx.conn(), Some(other), held_at).expect("read"), None, "not the next project's");
            assert_eq!(trigger_hold_in_force(tx.conn(), None, held_at).expect("read"), None, "nor every project's");

            let before = moved(until, -1);
            let held = TriggerHeld::TriggersHeld { all_projects: false, until: Some(until) };
            assert_eq!(trigger_check(tx.conn(), trigger.id, before).expect("check").held, Some(held));
            assert!(triggers_due(tx.conn(), before).expect("ask").due.is_empty());
            assert!(fire(tx, trigger.id, &by, before, None, None, &[]).expect("fire").is_none());
            assert_eq!(pending_of(tx, role.id), 0);

            assert_eq!(trigger_hold_in_force(tx.conn(), Some(automation.project_id), until).expect("read"), None);
            assert_eq!(triggers_due(tx.conn(), until).expect("ask").due, vec![trigger.id]);
            assert!(matches!(fire(tx, trigger.id, &by, until, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            assert!(fire(tx, trigger.id, &by, until, None, None, &[]).expect("fire").is_none(), "once only");
            assert_eq!(pending_of(tx, role.id), 1);
        });
    }

    /// **Triggers held until somebody resumes them stay held however long it is**, and the look is given
    /// no time to wake for them (`AMB-D-1275`). Resumed, the trigger whose time came while they were held
    /// starts once, on the next look. Where every project's and the project's own both hold, the one that
    /// holds longer is the one read.
    #[test]
    fn triggers_held_until_resumed_start_once_when_resumed() {
        use crate::ops::automation::{triggers_hold, triggers_resume};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            crate::ops::test_support::save_draft(tx, automation.id);
            let startable = claude();
            let by = here(&startable);
            let held_at = trigger.next_at;
            let an_hour = moved(held_at, 3600);
            triggers_hold(tx, None, Some(an_hour), Some(ActorKind::Human), held_at).expect("every project's");
            triggers_hold(tx, Some(automation.project_id), None, Some(ActorKind::Human), held_at).expect("its own");

            let a_week_on = moved(held_at, 7 * 24 * 3600);
            let held = TriggerHeld::TriggersHeld { all_projects: false, until: None };
            assert_eq!(trigger_check(tx.conn(), trigger.id, held_at).expect("check").held, Some(held.clone()), "the longer");
            assert_eq!(trigger_check(tx.conn(), trigger.id, a_week_on).expect("check").held, Some(held));
            let found = triggers_due(tx.conn(), a_week_on).expect("ask");
            assert_eq!((found.due.len(), found.next_at), (0, None), "{found:?}");
            assert!(fire(tx, trigger.id, &by, a_week_on, None, None, &[]).expect("fire").is_none());

            let gone = triggers_resume(tx, Some(automation.project_id)).expect("resume").expect("there was one");
            assert_eq!(gone.until, None);
            assert_eq!(triggers_resume(tx, Some(automation.project_id)).expect("resume"), None, "nothing left");
            assert_eq!(trigger_check(tx.conn(), trigger.id, a_week_on).expect("check").held, None);
            assert_eq!(triggers_due(tx.conn(), a_week_on).expect("ask").due, vec![trigger.id]);
            assert!(matches!(fire(tx, trigger.id, &by, a_week_on, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            assert!(fire(tx, trigger.id, &by, a_week_on, None, None, &[]).expect("fire").is_none(), "once only");
            assert_eq!(pending_of(tx, role.id), 1);
        });
    }

    /// **A trigger whose time came while the triggers are held is kept as met, once, and counted on the
    /// list** (`AMB-D-1275`). Held for another project only, it is due, not met. Held for every project,
    /// one whose time has not come is not met, and the look wakes at its time; one whose condition does
    /// not hold is not met either. Kept, it is not asked again however many looks there are, and its time
    /// stays where it was. The list counts it, as a whole and for its project. The hold run out and made
    /// again, it counts afresh. Resumed, it starts once, and starting clears it.
    #[test]
    fn a_trigger_met_while_held_is_counted_once_and_cleared_when_it_starts() {
        use crate::model::{TriggerCondition, TriggerWhen};
        use crate::ops::automation::{trigger_add, triggers_hold, triggers_resume};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let every = aimed_at(tx, &automation, role.id);
            let short = automation::NewTrigger {
                name: "足りなければ".into(),
                role_id: Some(role.id),
                when: TriggerWhen::Every { minutes: 24 * 60 },
                condition: Some(TriggerCondition { filter: "status:todo".into(), role_id: None, below: 1 }),
                script: None,
                task: automation::NewTriggerTask::Fixed { title: "在庫を足す".into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let short = trigger_add(tx, automation.id, short).expect("one with a condition");
            crate::ops::test_support::save_draft(tx, automation.id);
            crate::ops::test_support::mk_task_in(tx, "待っている", Some(automation.project_id));
            let kept = |tx: &WriteTx<'_>| read::automation_trigger(tx.conn(), every.id).expect("read").expect("there");
            let list = |tx: &WriteTx<'_>, at: Timestamp| trigger_list(tx.conn(), None, at).expect("list");
            let due = every.next_at.max(short.next_at);
            let held_at = moved(every.next_at.min(short.next_at), -60);

            let other = mk_project(tx, "隣のPJ");
            triggers_hold(tx, Some(other), None, Some(ActorKind::Human), held_at).expect("another project's");
            let found = triggers_due(tx.conn(), due).expect("ask");
            assert_eq!((found.due, found.met_while_held), (vec![every.id], vec![]), "a project not held is not counted");

            let until = moved(due, 3600);
            triggers_hold(tx, None, Some(until), Some(ActorKind::Human), held_at).expect("every project's");
            let early = triggers_due(tx.conn(), held_at).expect("ask");
            assert!(early.met_while_held.is_empty(), "no time has come yet");
            assert_eq!(early.next_at, Some(every.next_at.min(short.next_at)), "the look wakes at the first time");
            let found = triggers_due(tx.conn(), due).expect("ask");
            assert!(found.due.is_empty() && found.ask.is_empty(), "not due while held: {found:?}");
            assert_eq!(found.met_while_held, vec![every.id], "the one whose condition does not hold is not met");
            assert_eq!(found.next_at, Some(until));
            assert_eq!(list(tx, due).tally.met_while_held, 0, "nothing kept yet");

            note_met_while_held(tx, &found.met_while_held, due).expect("keep");
            assert_eq!((kept(tx).met_while_held_at, kept(tx).next_at), (Some(due), every.next_at), "its time stays");
            let later = moved(due, 60);
            assert!(triggers_due(tx.conn(), later).expect("ask").met_while_held.is_empty(), "not asked again");
            note_met_while_held(tx, &[every.id], later).expect("keep again");
            assert_eq!(kept(tx).met_while_held_at, Some(due), "kept once");
            let listed = list(tx, later);
            assert_eq!(listed.tally.met_while_held, 1);
            let by_project: Vec<(i64, usize)> =
                listed.projects.iter().map(|p| (p.project_id, p.tally.met_while_held)).collect();
            assert_eq!(by_project, vec![(automation.project_id, 1)]);
            let met: Vec<i64> = listed.rows.iter().filter(|row| row.met_while_held).map(|row| row.trigger.id).collect();
            assert_eq!(met, vec![every.id]);

            assert_eq!(list(tx, until).tally.met_while_held, 0, "the hold ran out");
            triggers_hold(tx, None, Some(moved(until, 3600)), Some(ActorKind::Human), until).expect("held again");
            assert_eq!(list(tx, until).tally.met_while_held, 0, "a hold begun again counts afresh");
            let found = triggers_due(tx.conn(), until).expect("ask");
            assert_eq!(found.met_while_held, vec![every.id]);
            note_met_while_held(tx, &found.met_while_held, until).expect("keep");
            assert_eq!(list(tx, until).tally.met_while_held, 1);

            triggers_resume(tx, None).expect("resume").expect("there was one");
            assert_eq!(list(tx, until).tally.met_while_held, 0, "nothing holds it");
            assert_eq!(triggers_due(tx.conn(), until).expect("ask").due, vec![every.id]);
            let startable = claude();
            let fired = fire(tx, every.id, &here(&startable), until, None, None, &[]).expect("fire");
            assert!(matches!(fired, Some(Fired::PendingStart(_))));
            assert_eq!(kept(tx).met_while_held_at, None, "a start clears it");
        });
    }

    /// **A trigger whose launch is paused is met all the same while the triggers are held**
    /// (`AMB-D-1259`, `AMB-D-1275`): a launch paused holds back the run, not that the trigger's time came.
    #[test]
    fn a_trigger_whose_launch_is_paused_is_met_while_held() {
        use crate::ops::automation::triggers_hold;
        use crate::ops::automation_stop::pause_launch;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            crate::ops::test_support::save_draft(tx, automation.id);
            let startable = claude();
            let fired = fire(tx, trigger.id, &here(&startable), trigger.next_at, None, None, &[]).expect("fire");
            assert!(fired.is_some(), "it opens the launch");
            let launch = read::automation_launch_standing(tx.conn(), automation.id).expect("read").expect("opened");
            pause_launch(tx, launch.id).expect("pause");
            let then = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there").next_at;
            assert!(triggers_due(tx.conn(), then).expect("ask").due.is_empty(), "paused, it is not due");

            triggers_hold(tx, None, None, Some(ActorKind::Human), then).expect("hold");
            assert_eq!(triggers_due(tx.conn(), then).expect("ask").met_while_held, vec![trigger.id]);
        });
    }

    /// **The list of the triggers reads every project's, on and off, in their order** (`AMB-D-1275`,
    /// `AMB-D-1276`, `AMB-D-1277`): an `every` with no script starts on time, so its `next_at` is the
    /// next start the counts give; one switched off is listed and counted off; one of an automation nobody
    /// has saved is held back by that and gives no next start. Narrowed to one project, only its own are
    /// read. Each hold in force is read where it holds — a project's on the project, every project's on
    /// the list — and the rows it holds back give no next start.
    #[test]
    fn the_list_of_triggers_reads_every_project_on_and_off_and_what_holds_them() {
        use crate::model::TriggerWhen;
        use crate::ops::automation::{trigger_add, trigger_set_enabled, triggers_hold};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let every = aimed_at(tx, &automation, role.id);
            let idle = automation::NewTrigger {
                name: "言葉係".into(),
                role_id: Some(role.id),
                when: TriggerWhen::Idle,
                condition: None,
                script: None,
                task: automation::NewTriggerTask::Fixed { title: "言葉を見る".into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let idle = trigger_add(tx, automation.id, idle).expect("an idle");
            trigger_set_enabled(tx, idle.id, false).expect("switch it off");
            crate::ops::test_support::save_draft(tx, automation.id);

            let other = mk_project(tx, "さくら");
            let unsaved = automation::add(
                tx,
                other,
                NewAutomation { name: "記事".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
            )
            .expect("an automation nobody saves");
            let filer = automation::NewTrigger {
                name: "記事の作業の起票".into(),
                role_id: None,
                when: TriggerWhen::Every { minutes: 30 },
                condition: None,
                script: None,
                task: automation::NewTriggerTask::Fixed { title: "記事を書く".into(), notes: String::new(), data: String::new(), files: Vec::new(), key: String::new() },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let filer = trigger_add(tx, unsaved.id, filer).expect("a trigger of it");

            let now = moved(every.next_at, -60);
            let list = trigger_list(tx.conn(), None, now).expect("list");
            let ids: Vec<i64> = list.rows.iter().map(|row| row.trigger.id).collect();
            assert_eq!(ids, vec![every.id, idle.id, filer.id], "by project, then automation, then trigger");

            let first = &list.rows[0];
            assert_eq!((first.project_id, first.automation_id), (automation.project_id, automation.id));
            assert_eq!((first.automation_name.as_str(), first.role_id, first.role_name.as_deref()), (automation.name.as_str(), Some(role.id), Some("起票係")));
            assert!(first.trigger.enabled && first.starts_on_time);
            assert_eq!(first.held, Some(TriggerHeld::NotYet { next_at: every.next_at }));
            assert_eq!((first.pending, first.at_run_limit, first.run_limit), (0, false, None));

            let off = &list.rows[1];
            assert!(!off.trigger.enabled && !off.starts_on_time, "an idle is asked, not started on time");
            assert_eq!(off.held, Some(TriggerHeld::Disabled));

            let never = &list.rows[2];
            assert_eq!((never.project_id, never.project_name.as_str()), (other, "さくら"));
            assert_eq!(never.held, Some(TriggerHeld::NeverSaved));
            assert!(never.role_name.is_some(), "the role it is aimed at, read off the draft");

            let tally =
                TriggerTally { on: 2, paused: 0, off: 1, next_start_at: Some(every.next_at), pending: 0, met_while_held: 0 };
            assert_eq!(list.tally, tally);
            let by_project: Vec<(i64, TriggerTally)> = list.projects.iter().map(|p| (p.project_id, p.tally)).collect();
            assert_eq!(
                by_project,
                vec![
                    (automation.project_id, TriggerTally { on: 1, off: 1, ..tally }),
                    (other, TriggerTally { on: 1, off: 0, next_start_at: None, ..tally }),
                ],
            );
            let by_automation: Vec<i64> = list.automations.iter().map(|a| a.automation_id).collect();
            assert_eq!(by_automation, vec![automation.id, unsaved.id]);
            assert_eq!((list.all_projects_hold.clone(), list.projects[1].hold.clone()), (None, None));

            let only = trigger_list(tx.conn(), Some(other), now).expect("list one project");
            assert_eq!(only.rows.iter().map(|row| row.trigger.id).collect::<Vec<_>>(), vec![filer.id]);
            assert_eq!(only.projects.len(), 1);

            triggers_hold(tx, Some(other), None, Some(ActorKind::Ai), now).expect("hold one project's");
            let list = trigger_list(tx.conn(), None, now).expect("list");
            let holding = |hold: &Option<AutomationTriggerHold>| hold.as_ref().map(|h| (h.project_id, h.until));
            assert_eq!(holding(&list.projects[0].hold), None);
            assert_eq!(holding(&list.projects[1].hold), Some((Some(other), None)));
            assert_eq!(list.all_projects_hold, None, "not every project's");
            let bare = mk_project(tx, "なにもない");
            triggers_hold(tx, Some(bare), None, Some(ActorKind::Ai), now).expect("hold a project with no trigger");
            let only = trigger_list(tx.conn(), Some(bare), now).expect("list a project with no trigger");
            assert!(only.rows.is_empty());
            let held: Vec<_> = only.projects.iter().map(|p| (p.project_id, holding(&p.hold), p.tally)).collect();
            assert_eq!(held, vec![(bare, Some((Some(bare), None)), TriggerTally::default())], "its hold, with no row");

            let until = moved(now, 3600);
            triggers_hold(tx, None, Some(until), Some(ActorKind::Human), now).expect("hold every project's");
            let list = trigger_list(tx.conn(), None, now).expect("list");
            assert_eq!(holding(&list.all_projects_hold), Some((None, Some(until))));
            assert_eq!(list.rows[0].held, Some(TriggerHeld::TriggersHeld { all_projects: true, until: Some(until) }));
            assert_eq!((list.tally.on, list.tally.next_start_at), (2, None), "on, but held: no next start");
            assert_eq!(trigger_list(tx.conn(), None, until).expect("list").all_projects_hold, None, "run out");
        });
    }

    /// **The list of the triggers counts the pending starts a trigger wrote that wait, and says where they
    /// wait for the run limit** (`AMB-D-1145`, `AMB-D-1275`): an `every` writes one each time it comes
    /// round, whatever is left. With a free seat of its role but the launch at its limit, the row waits
    /// for it, and gives the limit. Its launch paused, it is held back by that, counted among those
    /// paused, and waits for no limit.
    #[test]
    fn the_list_of_triggers_counts_the_starts_waiting_and_the_run_limit() {
        use crate::ops::automation_stop::pause_launch;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            crate::ops::test_support::save_draft(tx, automation.id);
            let startable = claude();
            let by = here(&startable);
            let due = trigger.next_at;
            assert!(matches!(fire(tx, trigger.id, &by, due, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            let row = |at: Timestamp| trigger_list(tx.conn(), None, at).expect("list").rows.remove(0);
            assert_eq!((row(due).pending, row(due).at_run_limit), (1, false), "waiting, with no limit");
            assert_eq!(trigger_list(tx.conn(), None, due).expect("list").tally.pending, 1);

            let launch = read::automation_launch_standing(tx.conn(), automation.id).expect("read").expect("opened");
            launch_headcount_set(tx, launch.id, role.id, 2).expect("two seats");
            top_up(tx, launch.id, &by).expect("top up").expect("a run for it, in one of the two seats");

            let then = crate::model::TriggerWhen::Every { minutes: 24 * 60 }.after(due);
            assert!(matches!(fire(tx, trigger.id, &by, then, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            launch_limit_set(tx, launch.id, Some(1)).expect("one run at once");
            let waits = row(then);
            assert_eq!((waits.pending, waits.at_run_limit, waits.run_limit), (2, true, Some(1)), "a free seat, but the limit");

            pause_launch(tx, launch.id).expect("pause");
            let paused = row(then);
            assert_eq!((paused.held, paused.at_run_limit), (Some(TriggerHeld::Paused), false));
            let tally = trigger_list(tx.conn(), None, then).expect("list").tally;
            assert_eq!((tally.on, tally.paused, tally.pending, tally.next_start_at), (1, 1, 2, None));
        });
    }

    /// **A trigger aimed at a role started by a trigger writes a pending start of it, and files no task**
    /// (`AMB-D-1259`) — moving the trigger on as a task filed would, and joining the launch standing or
    /// opening one. The launch gives the role a run in its free seat, which starts from where the role's
    /// round starts. While the role's one seat is taken the trigger writes its next pending start all the
    /// same, and the launch gives it no run; while the role is stopped taking tasks it writes none.
    #[test]
    fn a_trigger_aimed_at_a_role_started_by_a_trigger_writes_a_pending_start_and_files_no_task() {
        use crate::model::TriggerWhen;
        with_tx(|tx| {
            let (automation, role, deciding) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            let due = trigger.next_at;
            let tasks = |tx: &WriteTx<'_>| read::task_ids_in_project(tx.conn(), automation.project_id).expect("read");
            let startable = claude();
            let by = here(&startable);

            crate::ops::test_support::save_draft(tx, automation.id);
            assert_eq!(triggers_due(tx.conn(), due).expect("ask").due, vec![trigger.id]);
            let Some(Fired::PendingStart(pending)) = fire(tx, trigger.id, &by, due, None, None, &[]).expect("fire")
            else {
                panic!("a pending start is written");
            };
            assert_eq!((pending.role_id, pending.trigger_id), (role.id, Some(trigger.id)), "of the role it is aimed at");
            assert!(tasks(tx).is_empty(), "no task filed");
            assert!(
                tx.queued_activity().iter().all(|l| l.event["kind"] != "task.filed_by_trigger"),
                "and no line naming the trigger on one",
            );
            let after = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            let then = TriggerWhen::Every { minutes: 24 * 60 }.after(due);
            assert_eq!((after.next_at, after.last_filed_at), (then, Some(due)), "moved on from when it fired");

            let launch = read::automation_launch_standing(tx.conn(), automation.id).expect("read").expect("opened");
            let run = top_up(tx, launch.id, &by).expect("top up").expect("a run for the start");
            assert_eq!(run.role_id, Some(role.id), "in a seat of the role it is aimed at");
            let Waiting::Step(first) = next_def(tx.conn(), run.id).expect("next") else { panic!("a step to open") };
            assert_eq!(first.placement_id, Some(deciding.id), "from where its round starts");

            assert_eq!(trigger_check(tx.conn(), trigger.id, then).expect("check").held, None, "its seat taken");
            assert!(matches!(fire(tx, trigger.id, &by, then, None, None, &[]).expect("fire"), Some(Fired::PendingStart(_))));
            assert!(top_up(tx, launch.id, &by).expect("top up").is_none(), "no seat for it yet");

            let later = TriggerWhen::Every { minutes: 24 * 60 }.after(then);
            crate::ops::automation_stop::hold_launch_role(tx, launch.id, role.id).expect("stop the role");
            assert_eq!(trigger_check(tx.conn(), trigger.id, later).expect("check").held, Some(TriggerHeld::RoleHeld));
            assert!(triggers_due(tx.conn(), later).expect("ask").due.is_empty(), "not due while it is stopped");
            assert!(fire(tx, trigger.id, &by, later, None, None, &[]).expect("fire").is_none(), "nor written");
            assert_eq!(read::automation_run_ids_under_way(tx.conn(), automation.id).expect("read"), vec![run.id]);
            assert!(tasks(tx).is_empty());
        });
    }

    /// **A trigger writes no pending start while one of the same role with the same key is left**
    /// (`AMB-D-1137`, `AMB-D-1262`) — waiting, or taken by a round under way: a time it is due writes
    /// nothing and leaves it due. Once the round that took it is over, it writes one again; a round that
    /// failed puts its start back, which keeps the key. Another key, no key, or the same key in another
    /// role started by a trigger writes one. Aimed at a role started by a task, it files a task whatever
    /// its key (`AMB-D-1142`).
    #[test]
    fn a_trigger_writes_no_pending_start_while_one_with_its_key_is_left() {
        use crate::ops::automation_stop::{stop, Ending};
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let roomy = |role_id| {
                let change = automation::RoleChange { headcount: Some(9), ..automation::RoleChange::default() };
                automation::role_update(tx, role_id, change).expect("room for more");
            };
            roomy(role.id);
            let (_, looking) = mk_placed(tx, &automation, "調べる", "look into it", "claude");
            automation::edge_add(tx, AutomationPictureOwner::Automation, looking.id, None, EdgeTarget::Done, None)
                .expect("look → end");
            let other = NewRole {
                name: "調査係".into(),
                starts_by: Some(RoleStart::Trigger),
                entry_placement_id: Some(looking.id),
                ..NewRole::default()
            };
            let other = automation::role_add(tx, automation.id, other).expect("another role started by a trigger");
            roomy(other.id);
            let by_task = read::automation_roles_of(tx.conn(), automation.id).expect("read").remove(0);
            assert_eq!(by_task.starts_by, RoleStart::Task);
            // The automation's one trigger, rewritten to hand on `key` to `role_id`.
            let keyed = |role_id: Option<i64>, key: &str| {
                let new = automation::NewTrigger {
                    name: "issue の監視".into(),
                    role_id,
                    when: crate::model::TriggerWhen::Every { minutes: 24 * 60 },
                    condition: None,
                    script: None,
                    task: automation::NewTriggerTask::Fixed {
                        title: "issue #123".into(),
                        notes: String::new(),
                        data: String::new(),
                        files: Vec::new(),
                        key: key.into(),
                    },
                    values: Vec::new(),
                    priority: None,
                    at_binding_id: None,
                };
                automation::trigger_set(tx, automation.id, Some(new)).expect("trigger").triggers.remove(0)
            };
            let startable = claude();
            let by = here(&startable);
            let fire_now = |trigger: &crate::model::AutomationTrigger| {
                let due = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there").next_at;
                fire(tx, trigger.id, &by, due, None, None, &[]).expect("fire")
            };
            let written = |fired: Option<Fired>| match fired {
                Some(Fired::PendingStart(pending)) => *pending,
                other => panic!("a pending start is written, not {other:?}"),
            };

            let trigger = keyed(Some(role.id), "issue-123");
            let tried_key = |files_a_task| match tried(&trigger, None, files_a_task, || false) {
                TriggerTried::Files { key, .. } => key,
                other => panic!("it would write a pending start: {other:?}"),
            };
            assert_eq!(tried_key(false), Some("issue-123".into()), "trying it shows the key");
            assert_eq!(tried_key(true), None, "but not where it files a task");
            let first = written(fire_now(&trigger));
            assert_eq!(first.key.as_deref(), Some("issue-123"));
            let waiting = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            assert!(fire_now(&trigger).is_none(), "the same key is waiting");
            let after = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            assert_eq!(after, waiting, "a time it writes nothing leaves it due");
            assert_eq!(
                trigger_check(tx.conn(), trigger.id, waiting.next_at).expect("check").held,
                None,
                "an `every` is not held back by what it left",
            );

            assert_eq!(written(fire_now(&keyed(Some(role.id), "issue-124"))).key.as_deref(), Some("issue-124"));
            assert_eq!(written(fire_now(&keyed(Some(role.id), "  "))).key, None, "no key writes one");
            let elsewhere = written(fire_now(&keyed(Some(other.id), "issue-123")));
            assert_eq!((elsewhere.role_id, elsewhere.key.as_deref()), (other.id, Some("issue-123")));

            let trigger = keyed(Some(role.id), "issue-123");
            let launch = read::automation_launch_standing(tx.conn(), automation.id).expect("read").expect("opened");
            let taken_by = |tx: &WriteTx<'_>| loop {
                let run = top_up(tx, launch.id, &by).expect("top up").expect("a run for each start");
                crate::ops::test_support::open_next(tx, run.id, Some(&startable));
                let held = read::automation_pending_starts_taken_by(tx.conn(), run.id).expect("read");
                if held.iter().any(|h| h.key.as_deref() == Some("issue-123") && h.role_id == role.id) {
                    break run;
                }
            };
            let run = taken_by(tx);
            assert!(fire_now(&trigger).is_none(), "the same key is under way");
            stop(tx, run.id, Ending::Canceled).expect("cancel");
            let again = written(fire_now(&trigger));
            assert_eq!(again.key.as_deref(), Some("issue-123"), "the round that took it is over");

            let run = taken_by(tx);
            stop(tx, run.id, Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            let back = read::automation_pending_start(tx.conn(), again.id).expect("read").expect("put back");
            assert_eq!(back.run_id, None);
            assert!(back.incident_task_id.is_some(), "waiting for the failure filed");
            assert!(fire_now(&trigger).is_none(), "the start put back keeps the key");

            let tasks = |tx: &WriteTx<'_>| read::task_ids_in_project(tx.conn(), automation.project_id).expect("read");
            let before = tasks(tx).len();
            let filing = keyed(Some(by_task.id), "issue-123");
            assert!(matches!(fire_now(&filing), Some(Fired::Task { .. })), "a task filed whatever its key");
            assert_eq!(tasks(tx).len(), before + 1);
        });
    }

    /// **What a trigger hands on is kept on the pending start it writes** (`AMB-D-1133`, `AMB-D-1264`) —
    /// aimed at a role started by a trigger, which files no task: the trigger's name, the title, notes,
    /// data and key on the pending start, and its file, read from its path before the write, attached to
    /// it. Files read for other paths than the trigger names write nothing, and a file not there is
    /// refused before anything is written, in a sentence that names it (`AMB-D-1135`) — which trying the
    /// trigger says too.
    #[test]
    fn a_trigger_keeps_what_it_hands_on_with_the_pending_start_it_writes() {
        use crate::model::AttachmentTarget;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let dir = std::env::temp_dir().join(format!("amenbo-trigger-hands-on-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("dir");
            let brief = dir.join("brief.md");
            std::fs::write(&brief, "# 方針\n").expect("written");
            let brief = brief.to_string_lossy().into_owned();
            let new = automation::NewTrigger {
                name: "issue の監視".into(),
                role_id: Some(role.id),
                when: crate::model::TriggerWhen::Every { minutes: 24 * 60 },
                condition: None,
                script: None,
                task: automation::NewTriggerTask::Fixed {
                    title: "issue #123".into(),
                    notes: "見てほしい".into(),
                    data: r#"{"issue": 123}"#.into(),
                    files: vec![brief.clone()],
                    key: "issue-123".into(),
                },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let trigger = automation::trigger_set(tx, automation.id, Some(new)).expect("trigger").triggers.remove(0);
            let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
            let limits = crate::blob::CapacityPolicy::default();
            let files = read_trigger_files(trigger_files(&trigger.task, None), &limits, &blobs).expect("read");
            let startable = claude();
            let by = here(&startable);

            assert!(
                fire(tx, trigger.id, &by, trigger.next_at, None, None, &[]).expect("fire").is_none(),
                "files read for other paths write nothing",
            );
            let Some(Fired::PendingStart(pending)) =
                fire(tx, trigger.id, &by, trigger.next_at, None, None, &files).expect("fire")
            else {
                panic!("a pending start is written");
            };
            let kept = read::automation_pending_start(tx.conn(), pending.id).expect("read").expect("there");
            assert_eq!(
                (kept.trigger_name.as_str(), kept.title.as_deref(), kept.notes.as_deref()),
                ("issue の監視", Some("issue #123"), Some("見てほしい")),
            );
            assert_eq!(kept.data.as_deref(), Some(r#"{"issue": 123}"#));
            assert_eq!(kept.key.as_deref(), Some("issue-123"));
            assert_eq!((pending.id, pending.title.as_deref()), (kept.id, kept.title.as_deref()), "answered as kept");
            let attached = read::attachments_for_target(tx.conn(), AttachmentTarget::AutomationPendingStart, pending.id)
                .expect("read");
            assert_eq!(attached.len(), 1, "{attached:?}");
            assert_eq!(attached[0].filename.as_deref(), Some("brief.md"));
            assert_eq!(attached[0].mime.as_deref(), Some("text/markdown"));
            assert_eq!(attached[0].blob_hash.as_deref(), Some(files[0].blob.hash.as_str()));
            assert_eq!(attached[0].size_bytes, Some("# 方針\n".len() as i64));

            std::fs::remove_file(&brief).expect("gone");
            let missing = read_trigger_files(trigger_files(&trigger.task, None), &limits, &blobs).expect_err("not there");
            assert!(missing.to_string().contains(&format!("the file '{brief}' is not there")), "{missing}");
            let TriggerTried::SaidNothing { why } = tried(&trigger, None, false, || false) else {
                panic!("trying it says nothing either");
            };
            assert!(why.contains(&format!("the file '{brief}' is not there")), "{why}");
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **What a trigger's file says is handed on as what is written on one is** (`AMB-D-1133`,
    /// `AMB-D-1134`) — aimed at a role started by a trigger: its JSON read before the write, and the
    /// files it names read from their paths then, so the title may be left out, and the data and files
    /// are kept on the pending start. A file it names that is not there is refused before anything is
    /// written, in a sentence that names it (`AMB-D-1135`), and files read for other paths write nothing.
    #[test]
    fn a_trigger_hands_on_what_its_file_says() {
        use crate::model::AttachmentTarget;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let dir = std::env::temp_dir().join(format!("amenbo-trigger-file-hands-on-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("dir");
            let brief = dir.join("brief.md");
            std::fs::write(&brief, "# 方針\n").expect("written");
            let brief = brief.to_string_lossy().into_owned();
            let task = dir.join("start.json");
            let says =
                serde_json::json!({ "notes": "見てほしい", "data": { "stage": 5 }, "files": [&brief], "key": "plan-5" });
            std::fs::write(&task, says.to_string()).expect("written");
            let new = automation::NewTrigger {
                name: "計画の監視".into(),
                role_id: Some(role.id),
                when: crate::model::TriggerWhen::Every { minutes: 24 * 60 },
                condition: None,
                script: None,
                task: automation::NewTriggerTask::File { path: task.to_string_lossy().into_owned() },
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let trigger = automation::trigger_set(tx, automation.id, Some(new)).expect("trigger").triggers.remove(0);
            let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
            let limits = crate::blob::CapacityPolicy::default();
            let from_file = read_trigger_file(&trigger.task).expect("read").expect("a file");
            assert_eq!(trigger_files(&trigger.task, Some(&from_file)), std::slice::from_ref(&brief));
            let files = read_trigger_files(trigger_files(&trigger.task, Some(&from_file)), &limits, &blobs).expect("read");
            assert_eq!(
                tried(&trigger, None, false, || false),
                TriggerTried::Files {
                    title: String::new(),
                    notes: "見てほしい".into(),
                    data: Some(r#"{"stage":5}"#.into()),
                    key: Some("plan-5".into()),
                    files: vec!["brief.md".into()],
                },
                "no title needed where no task is filed",
            );
            let startable = claude();
            let by = here(&startable);

            assert!(
                fire(tx, trigger.id, &by, trigger.next_at, None, Some(&from_file), &[]).expect("fire").is_none(),
                "files read for other paths write nothing",
            );
            let Some(Fired::PendingStart(kept)) =
                fire(tx, trigger.id, &by, trigger.next_at, None, Some(&from_file), &files).expect("fire")
            else {
                panic!("a pending start is written");
            };
            assert_eq!(
                (kept.trigger_name.as_str(), kept.title.as_deref(), kept.notes.as_deref()),
                ("計画の監視", None, Some("見てほしい")),
            );
            assert_eq!(kept.data.as_deref(), Some(r#"{"stage":5}"#));
            assert_eq!(kept.key.as_deref(), Some("plan-5"));
            let attached = read::attachments_for_target(tx.conn(), AttachmentTarget::AutomationPendingStart, kept.id)
                .expect("read");
            assert_eq!(attached.len(), 1, "{attached:?}");
            assert_eq!(attached[0].filename.as_deref(), Some("brief.md"));
            assert_eq!(attached[0].blob_hash.as_deref(), Some(files[0].blob.hash.as_str()));

            std::fs::remove_file(&brief).expect("gone");
            let from_file = read_trigger_file(&trigger.task).expect("read").expect("a file");
            let missing = read_trigger_files(trigger_files(&trigger.task, Some(&from_file)), &limits, &blobs)
                .expect_err("not there");
            assert!(missing.to_string().contains(&format!("the file '{brief}' is not there")), "{missing}");
            let TriggerTried::SaidNothing { why } = tried(&trigger, None, false, || false) else {
                panic!("trying it says nothing either");
            };
            assert!(why.contains(&format!("the file '{brief}' is not there")), "{why}");
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **What a trigger's own script writes beside its say is handed on** (`AMB-D-1133`) — a trigger
    /// handing on what it asks ([`crate::model::TriggerTask::Asked`]) keeps the title, notes and data that
    /// script wrote on the pending start it writes, and attaches the files it left in `out/`, taken in
    /// before the write ([`take_in_program_files`]). Files taken in for another answer write nothing.
    /// Aimed at no role, it files a task, so an answer with no title is refused.
    #[test]
    fn a_trigger_hands_on_what_its_script_writes_beside_its_say() {
        use crate::model::AttachmentTarget;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let program = std::env::temp_dir().join("watch").to_string_lossy().into_owned();
            let watch = automation::NewScript { program, args: Vec::new(), timeout_minutes: None };
            let new = |role_id| automation::NewTrigger {
                name: "issue の監視".into(),
                role_id,
                when: crate::model::TriggerWhen::Script,
                condition: None,
                script: Some(watch.clone()),
                task: automation::NewTriggerTask::Asked,
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let startable = claude();
            let by = here(&startable);
            let filing = automation::trigger_set(tx, automation.id, Some(new(None))).expect("trigger").triggers.remove(0);
            let scripts = TriggerScripts::of(&filing).expect("it asks a script");
            let blank = ScriptsSaid { scripts: scripts.clone(), asked: Some(ScriptWrote::default()), wrote: None };
            let refused = fire(tx, filing.id, &by, filing.next_at, Some(&blank), None, &[]).expect_err("no title to file");
            assert!(refused.to_string().contains("needs a title"), "{refused}");

            let trigger =
                automation::trigger_set(tx, automation.id, Some(new(Some(role.id)))).expect("trigger").triggers.remove(0);
            assert_eq!(trigger.task, crate::model::TriggerTask::Asked);
            let said = ScriptsSaid {
                scripts: scripts.clone(),
                asked: Some(ScriptWrote {
                    title: "issue #123".into(),
                    notes: "見てほしい".into(),
                    data: Some(r#"{"issue":123}"#.into()),
                    key: Some("issue-123".into()),
                    files: vec![("issue.md".into(), b"# 123".to_vec())],
                }),
                wrote: None,
            };
            let dir = std::env::temp_dir().join(format!("amenbo-trigger-asked-{}", std::process::id()));
            let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
            let limits = crate::blob::CapacityPolicy::default();
            let wrote = said.handed(&trigger.task).expect("what it asked wrote");
            let files = take_in_program_files(&wrote.files, &limits, &blobs).expect("taken in");

            assert!(
                fire(tx, trigger.id, &by, trigger.next_at, Some(&said), None, &[]).expect("fire").is_none(),
                "files taken in for another answer write nothing",
            );
            let Some(Fired::PendingStart(kept)) =
                fire(tx, trigger.id, &by, trigger.next_at, Some(&said), None, &files).expect("fire")
            else {
                panic!("a pending start is written");
            };
            assert_eq!(
                (kept.trigger_name.as_str(), kept.title.as_deref(), kept.notes.as_deref()),
                ("issue の監視", Some("issue #123"), Some("見てほしい")),
            );
            assert_eq!(kept.data.as_deref(), Some(r#"{"issue":123}"#));
            assert_eq!(kept.key.as_deref(), Some("issue-123"));
            let attached = read::attachments_for_target(tx.conn(), AttachmentTarget::AutomationPendingStart, kept.id)
                .expect("read");
            assert_eq!(attached.len(), 1, "{attached:?}");
            assert_eq!(attached[0].filename.as_deref(), Some("issue.md"));
            assert_eq!(attached[0].blob_hash.as_deref(), Some(files[0].blob.hash.as_str()));
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **A trigger that files a task hands what it hands on to that task** (`AMB-D-1136`) — aimed at no
    /// role, and whichever way it is written: what is written on it, what its file says, what the program
    /// that writes the task writes, and what the script it asks first writes. The data closes the task's
    /// notes in a JSON code block, the file is attached to the task, and the task carries the
    /// classification and the priority written on the trigger. The key a program wrote is not used
    /// (`AMB-D-1142`), and no run is made: the launch gives one once there is room (`AMB-D-1259`).
    #[test]
    fn a_trigger_that_files_a_task_hands_it_what_it_hands_on() {
        use crate::model::{AttachmentTarget, Priority, TriggerWhen};
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let project = automation.project_id;
            let theme = dimension::add(tx, project, NewDimension { name: "テーマ".into(), ..Default::default() })
                .expect("an axis");
            let sound = dimension::value_add(tx, theme.id, "音", None).expect("a value");
            dimension::update(tx, theme.id, None, None, None, None, None, None, Some(true), None, None, None)
                .expect("required");
            automation::update(tx, automation.id, None, None, None, None, Some(&[sound.id][..]))
                .expect("the failed round's classification");
            let dir = std::env::temp_dir().join(format!("amenbo-trigger-files-a-task-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("dir");
            let brief = dir.join("brief.md");
            std::fs::write(&brief, "# 方針\n").expect("written");
            let brief = brief.to_string_lossy().into_owned();
            let start = dir.join("start.json");
            let says = serde_json::json!({
                "title": "ボス戦の曲",
                "notes": "テンポを上げる",
                "data": { "stage": 5 },
                "files": [&brief],
            });
            std::fs::write(&start, says.to_string()).expect("written");
            let blobs = crate::blob::BlobStore::at(dir.join("blobs"));
            let limits = crate::blob::CapacityPolicy::default();
            let program = std::env::temp_dir().join("compose").to_string_lossy().into_owned();
            let compose = automation::NewScript { program, args: Vec::new(), timeout_minutes: None };
            let wrote = ScriptWrote {
                title: "ボス戦の曲".into(),
                notes: "テンポを上げる".into(),
                data: Some(r#"{"stage":5}"#.into()),
                key: Some("boss-5".into()),
                files: vec![("brief.md".into(), "# 方針\n".as_bytes().to_vec())],
            };
            let startable = claude();
            let by = here(&startable);
            let kinds = [
                ("fixed", None, automation::NewTriggerTask::Fixed {
                    title: "ボス戦の曲".into(),
                    notes: "テンポを上げる".into(),
                    data: r#"{"stage":5}"#.into(),
                    files: vec![brief.clone()],
                    key: "boss-5".into(),
                }),
                ("file", None, automation::NewTriggerTask::File { path: start.to_string_lossy().into_owned() }),
                ("script", None, automation::NewTriggerTask::Script(compose.clone())),
                ("asked", Some(compose.clone()), automation::NewTriggerTask::Asked),
            ];
            for (kind, script, task) in kinds {
                let new = automation::NewTrigger {
                    name: "ボス戦の曲を足す".into(),
                    role_id: None,
                    when: TriggerWhen::Every { minutes: 24 * 60 },
                    condition: None,
                    script,
                    task,
                    values: vec![sound.id],
                    priority: Some(Priority::Medium),
                    at_binding_id: None,
                };
                let trigger = automation::trigger_set(tx, automation.id, Some(new)).expect("trigger").triggers.remove(0);
                let from_file = read_trigger_file(&trigger.task).expect("read");
                let said = TriggerScripts::of(&trigger).map(|scripts| match kind {
                    "asked" => ScriptsSaid { scripts, asked: Some(wrote.clone()), wrote: None },
                    _ => ScriptsSaid { scripts, asked: None, wrote: Some(wrote.clone()) },
                });
                let files = match said.as_ref().and_then(|said| said.handed(&trigger.task)) {
                    Some(wrote) => take_in_program_files(&wrote.files, &limits, &blobs).expect("taken in"),
                    None => read_trigger_files(trigger_files(&trigger.task, from_file.as_ref()), &limits, &blobs)
                        .expect("read"),
                };
                let before = read::task_ids_in_project(tx.conn(), project).expect("read");

                let fired = fire(tx, trigger.id, &by, trigger.next_at, said.as_ref(), from_file.as_ref(), &files)
                    .expect("fire");
                let Some(Fired::Task { task_id }) = fired else { panic!("{kind}: a task filed, not {fired:?}") };
                let filed: Vec<i64> = read::task_ids_in_project(tx.conn(), project)
                    .expect("read")
                    .into_iter()
                    .filter(|id| !before.contains(id))
                    .collect();
                assert_eq!(filed, vec![task_id], "{kind}: one task filed");
                let filed = task_id;
                let task = read::task(tx.conn(), filed).expect("read").expect("there");
                assert_eq!(task.title, "ボス戦の曲", "{kind}");
                assert_eq!(task.notes, "テンポを上げる\n\n```json\n{\"stage\":5}\n```", "{kind}: the data closes the notes");
                assert_eq!(task.priority, Some(Priority::Medium), "{kind}");
                assert!(
                    read::assignment_id(tx.conn(), filed, sound.id).expect("read").is_some(),
                    "{kind}: filed under the trigger's classification",
                );
                let attached = read::attachments_for_target(tx.conn(), AttachmentTarget::Task, filed).expect("read");
                assert_eq!(attached.len(), 1, "{kind}: {attached:?}");
                assert_eq!(attached[0].filename.as_deref(), Some("brief.md"), "{kind}");
                assert_eq!(attached[0].blob_hash.as_deref(), Some(files[0].blob.hash.as_str()), "{kind}");
                assert!(!task.notes.contains("boss-5"), "{kind}: the key is not used");
                assert!(read::automation_run_ids(tx.conn(), automation.id).expect("read").is_empty(), "{kind}: no run");
            }
            std::fs::remove_dir_all(&dir).ok();
        });
    }

    /// **The data closes a task's notes in a code block its own backticks cannot end**, after a blank
    /// line, or stands alone where there are no notes; no data leaves the notes as they are.
    #[test]
    fn the_data_closes_the_notes_in_a_json_code_block() {
        assert_eq!(notes_with_data("見て", None), "見て");
        assert_eq!(notes_with_data("", Some(r#"{"a":1}"#)), "```json\n{\"a\":1}\n```");
        assert_eq!(notes_with_data("見て\n\n", Some("[]")), "見て\n\n```json\n[]\n```");
        assert_eq!(
            notes_with_data("", Some(r#"{"md":"````"}"#)),
            "`````json\n{\"md\":\"````\"}\n`````",
            "a fence longer than the backticks inside",
        );
    }

    /// **A trigger whose project came to require an axis after it was written files nothing**
    /// (`AMB-D-1136`) — its start is refused naming the axis, and its `next_at` stays where it was. Its
    /// save is refused the same way until a value is named; a value it names that closed since is still
    /// carried, as the trigger's earlier choice.
    #[test]
    fn a_trigger_with_a_required_axis_left_empty_files_nothing() {
        use crate::model::TriggerWhen;
        use crate::ops::dimension::{self, NewDimension};
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let project = automation.project_id;
            let new = |values: Vec<i64>| automation::NewTrigger {
                name: "ボス戦の曲を足す".into(),
                role_id: None,
                when: TriggerWhen::Every { minutes: 24 * 60 },
                condition: None,
                script: None,
                task: automation::NewTriggerTask::Fixed {
                    title: "ボス戦の曲".into(),
                    notes: String::new(),
                    data: String::new(),
                    files: Vec::new(),
                    key: String::new(),
                },
                values,
                priority: None,
                at_binding_id: None,
            };
            let trigger =
                automation::trigger_set(tx, automation.id, Some(new(Vec::new()))).expect("trigger").triggers.remove(0);
            let closable = NewDimension {
                name: "テーマ".into(),
                role: crate::model::DimensionRole::Closable,
                ..Default::default()
            };
            let theme = dimension::add(tx, project, closable).expect("an axis");
            let sound = dimension::value_add(tx, theme.id, "音", None).expect("a value");
            dimension::value_add(tx, theme.id, "絵", None).expect("a value left open once 音 is closed");
            dimension::update(tx, theme.id, None, None, None, None, None, None, Some(true), None, None, None)
                .expect("required");
            automation::update(tx, automation.id, None, None, None, None, Some(&[sound.id][..]))
                .expect("the failed round's classification");
            let startable = claude();
            let by = here(&startable);
            let before = read::task_ids_in_project(tx.conn(), project).expect("read");
            let tasks = |tx: &WriteTx<'_>| -> Vec<i64> {
                let now = read::task_ids_in_project(tx.conn(), project).expect("read");
                now.into_iter().filter(|id| !before.contains(id)).collect()
            };

            let refused = fire(tx, trigger.id, &by, trigger.next_at, None, None, &[]).expect_err("an axis left empty");
            assert_eq!(refused.error_code(), ErrorCode::InvalidTriggerAxisEmpty, "{refused}");
            let named: Vec<(&str, &str)> = refused.fields().expect("its values").iter().collect();
            assert_eq!(named, vec![("axis", "テーマ")]);
            assert!(tasks(tx).is_empty(), "nothing filed");
            let kept = read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            assert_eq!((kept.next_at, kept.last_filed_at), (trigger.next_at, None), "not moved on");

            let refused = automation::trigger_update(tx, trigger.id, new(Vec::new())).expect_err("its save too");
            assert_eq!(refused.error_code(), ErrorCode::InvalidTriggerAxisEmpty, "{refused}");
            let trigger = automation::trigger_update(tx, trigger.id, new(vec![sound.id])).expect("a value named");
            dimension::value_set_closed(tx, sound.id, true).expect("close it");
            automation::trigger_update(tx, trigger.id, new(vec![sound.id])).expect("a value it names already stays");
            fire(tx, trigger.id, &by, trigger.next_at, None, None, &[]).expect("fire").expect("a task");
            let [filed] = tasks(tx)[..] else { panic!("one task filed") };
            assert!(read::assignment_id(tx.conn(), filed, sound.id).expect("read").is_some(), "closed since, carried");
        });
    }

    /// **The task a trigger files is worked in the folder chosen on the trigger** (`AMB-D-1284`). With none
    /// chosen — or the one chosen no longer linked — it is worked in the project's one folder, or in none
    /// where it has none; with several it files nothing, saying how many, and its `next_at` stays.
    #[test]
    fn a_trigger_files_its_task_in_the_folder_chosen_on_it() {
        use crate::model::TriggerWhen;
        use crate::ops::test_support::link_folders;
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            let project = automation.project_id;
            let new = |at_binding_id| automation::NewTrigger {
                name: "毎朝".into(),
                role_id: None,
                when: TriggerWhen::Every { minutes: 60 },
                condition: None,
                script: None,
                task: automation::NewTriggerTask::Fixed {
                    title: "受信箱を見る".into(),
                    notes: String::new(),
                    data: String::new(),
                    files: Vec::new(),
                    key: String::new(),
                },
                values: Vec::new(),
                priority: None,
                at_binding_id,
            };
            let startable = claude();
            let by = here(&startable);
            let trigger = automation::trigger_set(tx, automation.id, Some(new(None))).expect("trigger").triggers.remove(0);
            let kept = |tx: &WriteTx<'_>| read::automation_trigger(tx.conn(), trigger.id).expect("read").expect("there");
            let filed_in = |tx: &WriteTx<'_>| {
                match fire(tx, trigger.id, &by, kept(tx).next_at, None, None, &[]).expect("fire") {
                    Some(Fired::Task { task_id }) => {
                        read::task(tx.conn(), task_id).expect("read").expect("the task").at_binding_id
                    }
                    other => panic!("a task is filed: {other:?}"),
                }
            };

            assert_eq!(filed_in(tx), None, "no folder linked");
            let one = link_folders(tx, project, &["/work/here"]);
            assert_eq!(filed_in(tx), Some(one[0]), "the one folder linked");

            let two = link_folders(tx, project, &["/work/here", "/work/there"]);
            let before = (kept(tx), read::task_ids_in_project(tx.conn(), project).expect("read"));
            let refused = fire(tx, trigger.id, &by, before.0.next_at, None, None, &[]).expect_err("which one is not said");
            assert_eq!(refused.error_code(), ErrorCode::InvalidTriggerFolderUnchosen, "{refused}");
            let named: Vec<(&str, &str)> = refused.fields().expect("its values").iter().collect();
            assert_eq!(named, vec![("count", "2")]);
            let after = (kept(tx), read::task_ids_in_project(tx.conn(), project).expect("read"));
            assert_eq!(after, before, "nothing filed, and not moved on");
            super::refused(tx, trigger.id, &refused, before.0.next_at).expect("keep why");
            let why = kept(tx).last_refused.expect("why it could not start").why;
            assert_eq!(why.code, "invalid_trigger_folder_unchosen");

            automation::trigger_update(tx, trigger.id, new(Some(two[1]))).expect("choose one");
            assert_eq!(filed_in(tx), Some(two[1]), "the folder chosen");
            let left = link_folders(tx, project, &["/work/here"]);
            assert_eq!(kept(tx).at_binding_id, Some(two[1]), "still naming the folder unlinked");
            assert_eq!(filed_in(tx), Some(left[0]), "taken as none chosen");
        });
    }

    /// **Trying a trigger shows what its script would hand on** — the title, notes, data, key and the
    /// names of the files it leaves. Where the trigger files a task, the key is left out (`AMB-D-1142`),
    /// and an answer with no title says nothing.
    #[cfg(unix)]
    #[test]
    fn trying_a_trigger_shows_what_its_script_would_hand_on() {
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let sh = |body: &str| automation::NewScript {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), body.into()],
                timeout_minutes: None,
            };
            let new = |script| automation::NewTrigger {
                name: "issue の監視".into(),
                role_id: Some(role.id),
                when: crate::model::TriggerWhen::Script,
                condition: None,
                script: Some(script),
                task: automation::NewTriggerTask::Asked,
                values: Vec::new(),
                priority: None,
                at_binding_id: None,
            };
            let watch = sh(concat!(
                r#"printf '# 123' > "$(dirname "$AMENBO_OUTPUT")/issue.md"; "#,
                r#"echo '{"version":2,"start":true,"title":"issue #123","data":{"issue":123},"key":"issue-123"}' > "$AMENBO_OUTPUT""#,
            ));
            let trigger = automation::trigger_set(tx, automation.id, Some(new(watch))).expect("trigger").triggers.remove(0);
            let shown = TriggerTried::Files {
                title: "issue #123".into(),
                notes: String::new(),
                data: Some(r#"{"issue":123}"#.into()),
                key: Some("issue-123".into()),
                files: vec!["issue.md".into()],
            };
            assert_eq!(tried(&trigger, None, false, || false), shown);
            let TriggerTried::Files { key, .. } = tried(&trigger, None, true, || false) else { panic!("it hands on") };
            assert_eq!(key, None, "a trigger that files a task reads no key");

            let untitled = sh(r#"echo '{"version":2,"start":true}' > "$AMENBO_OUTPUT""#);
            let trigger = automation::trigger_set(tx, automation.id, Some(new(untitled))).expect("trigger").triggers.remove(0);
            assert!(matches!(tried(&trigger, None, false, || false), TriggerTried::Files { .. }), "no title needed");
            let TriggerTried::SaidNothing { why } = tried(&trigger, None, true, || false) else {
                panic!("a task needs a title");
            };
            assert!(why.contains("needs a title"), "{why}");
        });
    }

    /// **A round that took a pending start and failed files a task, and puts the start back to wait for
    /// it** (`AMB-D-1263`) — with no task of its own, the failure is filed in the automation's project to
    /// the person, naming the run. While it is open no round takes the start; closed, the launch gives it
    /// a run again. The trigger is not held back by it. A round a person canceled files nothing, and lets
    /// its start go.
    #[test]
    fn a_failed_round_files_a_task_and_its_pending_start_waits_until_it_is_closed() {
        use crate::model::TriggerWhen;
        use crate::ops::automation_stop::{stop, Ending};
        use crate::ops::test_support::open_next;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            let due = trigger.next_at;
            let startable = claude();
            let by = here(&startable);
            let run = fired_run(tx, trigger.id, &by, due, None, None, &[]).expect("fire").expect("a run");
            open_next(tx, run.id, Some(&startable));
            let held = read::automation_pending_starts_taken_by(tx.conn(), run.id).expect("read");
            let [pending] = &held[..] else { panic!("the round holds its pending start") };
            assert_eq!(pending.trigger_id, Some(trigger.id), "written by the trigger");

            stop(tx, run.id, Ending::Failed(AutomationStoppedReason::Crashed)).expect("fail");
            let back = read::automation_pending_start(tx.conn(), pending.id).expect("read").expect("put back");
            let filed = back.incident_task_id.expect("a failure filed");
            assert_eq!(back.run_id, None, "taken by no round");
            assert_eq!(read::task_ids_in_project(tx.conn(), automation.project_id).expect("read"), vec![filed]);
            let task = read::task(tx.conn(), filed).expect("read").expect("there");
            assert_eq!(task.status, crate::model::TaskStatus::Todo);
            assert_eq!(task.assignee_kind, Some(ActorKind::Human), "to whoever the automation sends one to");
            assert!(task.notes.contains(&run.id.to_string()), "naming the run: {}", task.notes);
            assert!(!task.notes.contains("AMB-T-"), "and no task of the run's own: {}", task.notes);
            assert!(read::task_dependency_ids(tx.conn(), filed).expect("read").is_empty(), "nothing waits on it");

            assert!(takeable_starts(tx.conn(), role.id).expect("read").is_empty(), "not taken while it is open");
            let launch = run.launch_id.expect("a launch");
            assert!(top_up(tx, launch, &by).expect("top up").is_none(), "no run for it");
            let then = TriggerWhen::Every { minutes: 24 * 60 }.after(due);
            assert_eq!(trigger_check(tx.conn(), trigger.id, then).expect("check").held, None, "the trigger goes on");

            crate::ops::task::set_status(tx, filed, crate::model::TaskStatus::Done, ActorKind::Human).expect("close");
            let again = top_up(tx, launch, &by).expect("top up").expect("a run for it again");
            open_next(tx, again.id, Some(&startable));
            let held = read::automation_pending_starts_taken_by(tx.conn(), again.id).expect("read");
            assert_eq!(held.iter().map(|h| (h.id, h.incident_task_id)).collect::<Vec<_>>(), vec![(pending.id, None)]);

            stop(tx, again.id, Ending::Canceled).expect("cancel");
            assert_eq!(read::task_ids_in_project(tx.conn(), automation.project_id).expect("read"), vec![filed]);
            assert!(read::automation_pending_start(tx.conn(), pending.id).expect("read").is_none(), "let go");
        });
    }

    /// **A person's start and a top-up leave a role started by a trigger to its triggers**
    /// (`AMB-D-1127`): with the seat of the role started by a task taken, a second start is refused
    /// rather than sat in the other role's free seat, and a top-up starts nothing, a task of the role
    /// started by a task still there to take.
    #[test]
    fn a_start_and_a_top_up_leave_a_role_started_by_a_trigger_to_its_triggers() {
        use crate::ops::test_support::mk_task_in;
        with_tx(|tx| {
            let (automation, role, _) = with_a_role_started_by_a_trigger(tx);
            let taking = born(tx, &automation);
            for title in ["一件", "もう一件"] {
                let task = mk_task_in(tx, title, Some(automation.project_id));
                give_to(tx, task, taking.id);
                crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
            }
            let startable = claude();
            let by = here(&startable);
            let first = start(tx, automation.id, &by).expect("start").run().expect("a run");
            assert_ne!(first.role_id, Some(role.id), "in the seat of the role started by a task");

            let refused = start(tx, automation.id, &by).expect_err("every seat a start may take is taken");
            assert_eq!(refused.error_code(), ErrorCode::InvalidAutomationRunLimit, "{refused}");
            let launch = first.launch_id.expect("a launch");
            assert!(top_up(tx, launch, &by).expect("top up").is_none(), "nor is one topped up");
            let in_it = read::automation_run_ids_under_way_as(tx.conn(), automation.id, role.id).expect("read");
            assert!(in_it.is_empty(), "no run in the role started by a trigger");
        });
    }

    /// **A start of an automation whose every role is started by a trigger makes no run**
    /// (`AMB-D-1127`): it opens the launch for its triggers, and a launch that may not wait is refused.
    #[test]
    fn a_start_of_an_automation_whose_every_role_is_started_by_a_trigger_makes_no_run() {
        with_tx(|tx| {
            let automation = mk_automation(tx, "起票だけ");
            let (_, deciding) = mk_placed(tx, &automation, "決める", "decide the next work", "claude");
            automation::edge_add(tx, AutomationPictureOwner::Automation, deciding.id, None, EdgeTarget::Done, None)
                .expect("decide → end");
            started_by_a_trigger(tx, &automation, deciding.id);
            assert_eq!(checked(tx, &automation), vec![]);

            let started = start(tx, automation.id, &here(&claude())).expect("start");
            assert!(matches!(started, Started::Waits(_)), "{started:?}");
            assert!(read::automation_launch_standing(tx.conn(), automation.id).expect("read").is_some(), "opened");
            assert!(read::automation_run_ids_under_way(tx.conn(), automation.id).expect("read").is_empty());
            let refused = launch(tx, automation.id, &here(&claude())).expect_err("only a trigger starts a run");
            assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");
        });
    }

    /// **A launch that has not ended is read as one, with no run and paused alike** (`AMB-D-1154`): a
    /// launch waiting for a task opens no run, and a paused one can be picked up again. One that has
    /// ended is left out.
    #[test]
    fn a_launch_waiting_with_no_run_or_paused_is_read_as_not_ended() {
        use crate::ops::automation_stop::{cancel_launch, pause_launch};
        with_tx(|tx| {
            let automation = mk_automation(tx, "起票だけ");
            let (_, deciding) = mk_placed(tx, &automation, "決める", "decide the next work", "claude");
            automation::edge_add(tx, AutomationPictureOwner::Automation, deciding.id, None, EdgeTarget::Done, None)
                .expect("decide → end");
            started_by_a_trigger(tx, &automation, deciding.id);
            assert!(matches!(start(tx, automation.id, &here(&claude())).expect("start"), Started::Waits(_)));
            let launch = read::automation_launch_standing(tx.conn(), automation.id).expect("read").expect("opened");
            let not_ended = |tx: &WriteTx<'_>| {
                read::automation_launches_not_ended(tx.conn()).expect("read").into_iter().map(|one| one.id).collect::<Vec<_>>()
            };
            assert_eq!(not_ended(tx), vec![launch.id], "waiting with no run");

            pause_launch(tx, launch.id).expect("pause");
            assert_eq!(not_ended(tx), vec![launch.id], "paused");
            assert!(read::automation_launches_running(tx.conn()).expect("read").is_empty(), "the top-up's read leaves it out");

            cancel_launch(tx, launch.id).expect("cancel");
            assert!(not_ended(tx).is_empty(), "ended");
        });
    }

    /// **A run started by a trigger is asked to pause before its next task, and is not refused**
    /// (`AMB-D-1019`, `AMB-D-1127`): it pauses where its round starts, holding no task.
    #[test]
    fn a_run_started_by_a_trigger_pauses_before_its_next_task_where_its_round_starts() {
        use crate::ops::automation_step::Opened;
        use crate::ops::automation_stop::{pause_run_before_next_task, pauses_before_next_task, Paused};
        with_tx(|tx| {
            let (automation, role, deciding) = with_a_role_started_by_a_trigger(tx);
            let trigger = aimed_at(tx, &automation, role.id);
            let run =
                fired_run(tx, trigger.id, &here(&claude()), trigger.next_at, None, None, &[]).expect("fire").expect("a run");
            assert!(pauses_before_next_task(&run), "asking it would do something");
            let Paused::Asked(asked) = pause_run_before_next_task(tx, run.id).expect("asked, not refused") else {
                panic!("it is asked, not paused at once");
            };
            assert!(asked.pause_before_next_task);

            let start = entry_def(tx.conn(), run.id).expect("read").expect("where its round starts");
            assert_eq!(start.placement_id, Some(deciding.id));
            assert!(round_starts_at(tx.conn(), run.id, &start).expect("read"));
            match crate::ops::test_support::open(tx, run.id, start.key(), Some(&claude())).expect("open") {
                Opened::Waiting { run } => {
                    assert_eq!(run.status, AutomationRunStatus::Paused);
                    assert_eq!(run.pause_kind, Some(crate::model::AutomationPauseKind::BeforeNextTask));
                }
                other => panic!("it pauses where its round starts, not {other:?}"),
            }
        });
    }

    /// Steps as [`assemble`] gives them, whoever wrote them: no id, no run, written at the epoch, in the
    /// order of their placement and step — and as JSON, which is how two of them are compared.
    fn as_assembled(defs: &[AutomationRunDef]) -> Vec<serde_json::Value> {
        let mut defs: Vec<AutomationRunDef> = defs
            .iter()
            .cloned()
            .map(|def| AutomationRunDef {
                id: 0,
                run_id: 0,
                created_at: Timestamp::default(),
                updated_at: Timestamp::default(),
                ..def
            })
            .collect();
        defs.sort_by_key(|def| (def.placement_id, def.step_id));
        defs.iter().map(|def| serde_json::to_value(def).expect("a step reads as JSON")).collect()
    }

    /// **What a launched run reads is what is assembled from the saved version it points at**
    /// (`AMB-D-1219`) — step for step, the agent a step falls back to on the launch's default included,
    /// which the run keeps beside the version.
    #[test]
    fn a_run_reads_what_is_assembled_from_its_version() {
        with_tx(|tx| {
            let (automation, action, placement) = launchable(tx);
            let step = only_step(tx, &action);
            automation::placement_step_clear(tx, placement.id, step.id).expect("take the choice back");
            automation::save(tx, automation.id, Some("claude")).expect("save");
            let startable = claude();
            let by = Launcher { default_agent: Some("claude"), ..here(&startable) };
            let run = launch(tx, automation.id, &by).expect("launch");
            assert_eq!(run.default_agent.as_deref(), Some("claude"), "the launch's default is kept on the run");
            let copied = current_defs(tx.conn(), run.id).expect("defs");
            let version = copied[0].automation_version.expect("a launch reads a saved version");
            assert_eq!(run.automation_version, Some(version));

            let assembled = assemble(tx.conn(), automation.id, version, Some("claude")).expect("assemble");
            assert!(copied.len() >= 3, "the built-in that takes the task, the action, and the close");
            assert_eq!(as_assembled(&assembled), as_assembled(&copied));
            assert_eq!(
                serde_json::to_value(run_defs(tx.conn(), automation.id, version, Some("claude")).expect("read").to_vec())
                    .expect("as JSON"),
                serde_json::to_value(&assembled).expect("as JSON"),
                "read through what is kept, it is the same",
            );

            let other = assemble(tx.conn(), automation.id, version, Some("codex")).expect("assemble");
            let fallen = other.iter().find(|def| def.step_id == Some(step.id)).expect("the step");
            assert_eq!(fallen.agent, "codex", "Amenbo's default is part of what is assembled");
        });
    }

    /// A version nobody saved is not there to assemble: the draft is never read in its place.
    #[test]
    fn a_version_nobody_saved_is_not_assembled() {
        with_tx(|tx| {
            let (automation, _, _) = launchable(tx);
            assert!(read::automation_version_latest(tx.conn(), automation.id).expect("read").is_none());
            let refused = assemble(tx.conn(), automation.id, 1, Some("claude")).expect_err("no version 1");
            assert!(matches!(refused, Error::NotFound(_)), "{refused:?}");
        });
    }

    /// **An automation of `n` saved actions, one step each, saved as a version** — every placement on a
    /// saved version of its action after the built-in that takes a task, each step's prompt `prompt_len`
    /// bytes long, and each joined on to the next. Its newest version's number comes back with it.
    fn saved_in_full(tx: &WriteTx<'_>, n: usize, prompt_len: usize) -> (Automation, i64) {
        let automation = mk_automation(tx, "大きい定義");
        let mut from = takes_first(tx, &automation);
        let mut exit = Some(TAKEN.to_string());
        start_at(tx, automation.id, from.id);
        for i in 0..n {
            let prompt = format!("{i}: {}", "直す。".repeat(prompt_len / "直す。".len()));
            let action = automation::action_from_prompt(
                tx,
                Some(automation.project_id),
                NewStep::new(&format!("手順{i}"), &prompt),
                &[],
                &[],
            )
            .expect("write the action");
            mk_exit(tx, &action, "直した");
            automation::action_version_add(tx, action.id).expect("save the action");
            let placement = automation::placement_add(tx, automation.id, action.id).expect("place it");
            assert!(placement.version.is_some(), "it stands on the version just saved");
            let step = action.entry_step_id.expect("an entry step");
            automation::placement_step_set(tx, placement.id, step, "claude", None).expect("choose");
            automation::edge_add(
                tx,
                AutomationPictureOwner::Automation,
                from.id,
                exit.as_deref(),
                EdgeTarget::Go(placement.id),
                None,
            )
            .expect("on to the next");
            from = placement;
            exit = Some("直した".to_string());
        }
        let saved = automation::version_add(tx, automation.id).expect("save the automation");
        (automation, saved.version)
    }

    /// **A version that leans on nothing that can change is kept, and read back without assembling it
    /// again** — under the automation, the version and Amenbo's default, each its own.
    #[test]
    fn a_version_read_twice_is_assembled_once() {
        with_tx(|tx| {
            let (automation, version) = saved_in_full(tx, 2, 10);
            let cache = RunDefCache::new();
            let fetch = |keep: bool, default_agent: Option<&str>| {
                cache.defs(Some("store"), keep, tx.conn(), automation.id, version, default_agent).expect("read")
            };
            let first = fetch(true, None);
            assert!(!first.is_empty());
            assert!(std::sync::Arc::ptr_eq(&first, &fetch(true, None)), "the second read is the one kept");
            assert!(std::sync::Arc::ptr_eq(&first, &fetch(false, None)), "what is kept is read inside a transaction");

            let other = fetch(true, Some("codex"));
            assert!(!std::sync::Arc::ptr_eq(&first, &other), "another default is kept apart");
            assert!(std::sync::Arc::ptr_eq(&other, &fetch(true, Some("codex"))));
        });
    }

    /// **What is read inside a transaction, and what has no file to be kept under, is not kept** — a
    /// version saved inside a transaction that is rolled back leaves its number to the next save.
    #[test]
    fn a_version_read_inside_a_transaction_is_not_kept() {
        with_tx(|tx| {
            let (automation, version) = saved_in_full(tx, 1, 10);
            let cache = RunDefCache::new();
            let first = cache.defs(Some("store"), false, tx.conn(), automation.id, version, None).expect("read");
            let again = cache.defs(Some("store"), false, tx.conn(), automation.id, version, None).expect("read");
            assert!(!std::sync::Arc::ptr_eq(&first, &again));
            let first = cache.defs(None, true, tx.conn(), automation.id, version, None).expect("read");
            let again = cache.defs(None, true, tx.conn(), automation.id, version, None).expect("read");
            assert!(!std::sync::Arc::ptr_eq(&first, &again));
        });
    }

    /// **A version whose placement stands on an action nobody has saved is assembled every time** — those
    /// rows are read as they stand now ([`ActionDef::placed`]), and may be written on afterwards.
    #[test]
    fn a_version_on_an_action_nobody_saved_is_not_kept() {
        with_tx(|tx| {
            let (automation, _, placement) = launchable(tx);
            assert!(placement.version.is_none());
            let version = automation::save(tx, automation.id, None).expect("save").version;
            let cache = RunDefCache::new();
            let first = cache.defs(Some("store"), true, tx.conn(), automation.id, version, None).expect("read");
            let again = cache.defs(Some("store"), true, tx.conn(), automation.id, version, None).expect("read");
            assert!(!std::sync::Arc::ptr_eq(&first, &again));
        });
    }

    /// **Past [`RUN_DEFS_KEPT`], the one read longest ago goes.**
    #[test]
    fn past_the_most_kept_the_one_read_longest_ago_goes() {
        with_tx(|tx| {
            let (automation, version) = saved_in_full(tx, 1, 10);
            let cache = RunDefCache::new();
            let fetch = |agent: &str| {
                cache.defs(Some("store"), true, tx.conn(), automation.id, version, Some(agent)).expect("read")
            };
            let first = fetch("agent-0");
            let second = fetch("agent-1");
            for i in 2..RUN_DEFS_KEPT {
                fetch(&format!("agent-{i}"));
            }
            assert!(std::sync::Arc::ptr_eq(&first, &fetch("agent-0")), "read again, it is the newest read");
            fetch("agent-past");
            assert!(std::sync::Arc::ptr_eq(&first, &fetch("agent-0")));
            assert!(!std::sync::Arc::ptr_eq(&second, &fetch("agent-1")), "the one read longest ago went");
        });
    }

    /// **How long a large version takes to assemble, and to read once kept** — one the size of the
    /// largest seen in use: 92 actions, each saved, placed and joined on to the next, with a 4.5KB prompt
    /// on each step. The times are printed, and held to a bound far above what they cost, so this fails
    /// only where assembling goes wrong by an order of magnitude.
    #[test]
    fn a_large_version_is_assembled_and_read_back_in_time() {
        with_tx(|tx| {
            let (automation, version) = saved_in_full(tx, 92, 4_500);
            let saved = read::automation_version_at(tx.conn(), automation.id, version).expect("read").expect("saved");
            let pic = Picture::saved(&saved).expect("the picture");
            let mut action_bytes = 0;
            for placement in &pic.placements {
                let Some(v) = placement.version else { continue };
                let action = read::automation_action_version(tx.conn(), placement.action_id, v)
                    .expect("read")
                    .expect("the action's version");
                action_bytes += action.steps.len()
                    + action.exits.len()
                    + action.ports.len()
                    + action.cfgs.len()
                    + action.edges.len()
                    + action.wires.len();
            }
            let version_bytes = saved.placements.len()
                + saved.cfgs.len()
                + saved.placement_steps.len()
                + saved.edges.len()
                + saved.wires.len()
                + saved.roles.len();

            let rounds = 5;
            let began = std::time::Instant::now();
            for _ in 0..rounds {
                let defs = assemble(tx.conn(), automation.id, version, Some("claude")).expect("assemble");
                assert!(defs.len() > 92, "every action's step, and the built-in's");
            }
            let assembling = began.elapsed() / rounds;

            let cache = RunDefCache::new();
            let kept = cache.defs(Some("store"), true, tx.conn(), automation.id, version, Some("claude")).expect("read");
            let began = std::time::Instant::now();
            for _ in 0..rounds {
                let again =
                    cache.defs(Some("store"), true, tx.conn(), automation.id, version, Some("claude")).expect("read");
                assert!(std::sync::Arc::ptr_eq(&kept, &again));
            }
            let reading_kept = began.elapsed() / rounds;

            eprintln!(
                "assembled a version of {version_bytes} bytes on {} placements ({action_bytes} bytes of saved \
                 actions) in {assembling:?}; read back once kept in {reading_kept:?}",
                pic.placements.len()
            );
            assert!(assembling < std::time::Duration::from_secs(2), "assembling took {assembling:?}");
            assert!(reading_kept < assembling, "reading what is kept took {reading_kept:?}");
        });
    }
}
