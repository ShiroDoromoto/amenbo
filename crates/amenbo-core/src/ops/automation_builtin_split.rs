//! **The built-in that splits by an axis** — send the task the run is on down the way out named by its
//! value on one axis (`AMB-D-972`).
//!
//! What a task needs after it is taken can differ by its classification — an engineer's task, a
//! designer's, a planner's. Splitting on the axis lets one automation hold the worktree and the close
//! for all of them, and the branch is still only "which way out it left by": a line carries no
//! condition (`AutomationEdge`).
//!
//! **A role says where a round starts; this splits past it.** A role and a classification are not one
//! thing: which placement a round begins at is the role its run is a seat of (`automation_run::roles_started`), and
//! from there on a split may branch it like any other step. A line off one of its ways out is a line like
//! any other built-in's, so one drawn to where another role starts is not refused at launch.
//!
//! **Its ways out are the axis's values**, not names the code holds, so it is the one built-in there is
//! one of per axis. Its library action is written in the axis's project the first time it is placed on
//! that axis ([`action`]), marked with the axis, and found again by it. The axis is chosen where it is
//! placed and not changed after: another axis is another action.
//!
//! **The ways out follow the axis** ([`follow`]). A value added, renamed, moved or deleted is written
//! onto every action that splits by the axis in the same transaction — renamed rather than rewritten, so
//! the lines an automation hangs on it stay. A run reads a split's ways out as they stand, not as they
//! were saved, so a value added after a run was launched is a way out of that run's split too
//! (`AMB-D-1238`). The definition a run reads is kept in memory (`automation_run::run_defs`), and it is
//! assembled again where the split's ways out are no longer what it read. A task carrying a value the
//! split has no way out for leaves by [`UNSORTED`], as a task carrying no value does.
//!
//! **A way out left without a line is not refused** (`AMB-D-1140`). A value added to the axis adds a
//! way out to every split by it, and refusing the save and the launch until a line is drawn from it
//! would stop an automation for a change made to the classification alone. Which values a role works
//! is said by narrowing its take; a run that is handed a task of a value with no line anyway stops
//! there, and the round is filed as a failure.
//!
//! **Only an axis a task holds one value of** can be split by, since a task holding two would have two
//! ways out to leave by. An axis split by is not widened to hold several afterwards
//! ([`refuse_to_widen`]).
//!
//! **The built-in that splits by its input, [`SPLIT_BY_VALUE`], leaves by the way out named as the value
//! it is handed** (`AMB-D-1234`) — what a step before it put down, wired to its one input. The value is
//! compared with each way out's name as it is, its surrounding whitespace dropped and nothing else; a
//! value no way out is named, and an empty one, leave by [`UNMATCHED`]. That is not the step failing, so
//! it is a way out of its own and not the error one. The split by an axis chooses by the task's value the
//! same way, falling through to [`UNSORTED`]: the two differ only in where the value comes from and who
//! writes the ways out, so they share the choosing ([`choose`]).
//!
//! **Its ways out are the list of values**, and a person writes them: one library action per list, in a
//! project's library, made by [`value_action`] and named by whoever made it. What it does stays
//! Amenbo's (`AMB-D-969`); its name and its ways out are all a person writes on it, adding, renaming,
//! moving and deleting them as on an action they wrote (`automation`'s `rewritable`). Saved, those make a
//! new version, and a placement stands on a version as it does on any action a person wrote
//! (`AMB-D-1219`): a run goes on leaving by the ways out of the version it was launched on, whatever is
//! written since. Neither [`ERROR_EXIT`] nor [`UNMATCHED`] can be given as a value's name.
//!
//! **A way out left without a line is let through** at the launch, as the split by an axis's is, and a
//! run that leaves by it stops there and the round is filed as a failure.

use rusqlite::Connection;

use crate::error::{Error, Result};
use crate::model::{AutomationPortKind, DimensionAppliesTo, DimensionCardinality, RunDefExit, ERROR_EXIT};
use crate::ops::automation;
use crate::ops::automation_builtin::{
    write_action, Builtin, BuiltinExit, BuiltinPort, Carry, Named, NeedsTask, Work,
};
use crate::run_wording::builtin as say;
use crate::store_engine::{read, record, WriteTx};
use crate::time::Timestamp;

/// The way out a task carrying no value on the axis leaves by — and one carrying a value the split has no
/// way out for.
pub const UNSORTED: &str = "分類なし";

/// **The way out [`SPLIT_BY_VALUE`] leaves by where no way out is named as the value it was handed**, and
/// where it was handed none. Amenbo puts it on every action of it, and nobody renames or deletes it.
pub const UNMATCHED: &str = "当てはまらない";

/// The one input of [`SPLIT_BY_VALUE`]: the value it chooses its way out by.
pub const SPLIT_INPUT: &str = "値";

pub(crate) const SPLIT_BY_DIM: Builtin = Builtin {
    key: "split_by_dim",
    version: 1,
    name: "分類で分岐する",
    does: "いま扱っているタスクを、選んだ軸の値で分ける。値ごとに出口があり、値が付いていないタスクは「分類なし」から出る",
    steps: &[
        "いま扱っているタスクの、選んだ軸の値を読む",
        "その値の出口から出る。値が付いていないか、起動のあとで足された値なら、「分類なし」から出る",
    ],
    halts: &[
        "この実行がまだタスクを扱っていない",
        "分ける軸が、オートメーションを作ったあとで消された",
    ],
    settings: &[],
    ins: &[],
    exits: &[BuiltinExit { name: UNSORTED, outs: &[] }],
    chooses: None,
    needs_task: NeedsTask::Always,
    work: Work::Named(split),
};

pub const SPLIT_BY_VALUE: Builtin = Builtin {
    key: "split_by_value",
    version: 1,
    name: "入力で分岐する",
    does: "受け取った値と同じ名前の出口から出る。出口の名前と完全一致で選び、どの出口とも合わないか、値が空なら、「当てはまらない」から出る",
    steps: &[
        "入力「値」で受け取った値の、前後の空白を落とす",
        "名前がその値と完全に一致する出口から出る。一致する出口が無いか、値が空なら、「当てはまらない」から出る",
    ],
    halts: &[],
    settings: &[],
    ins: &[BuiltinPort { name: SPLIT_INPUT, kind: AutomationPortKind::Value, required: false }],
    exits: &[BuiltinExit { name: UNMATCHED, outs: &[] }],
    chooses: None,
    needs_task: NeedsTask::No,
    work: Work::Named(split_by_value),
};

/// **Whether the built-in `key` leaves by ways out the data names** — the split by an axis and the split
/// by its input. A way out of either left without a line is let through at the launch, and a run that
/// leaves by it stops there (`AMB-D-1140`, `AMB-D-1234`).
pub(crate) fn splits(key: Option<&str>) -> bool {
    key.is_some_and(|key| key == SPLIT_BY_DIM.key || key == SPLIT_BY_VALUE.key)
}

/// **Make a library action of [`SPLIT_BY_VALUE`]** in `project_id`'s library, called `name`, and save it
/// as its version 1. It is born with [`UNMATCHED`] as its one way out besides the error one; the values
/// are added to it as ways out afterwards, and saved as its next version.
pub(crate) fn value_action(tx: &WriteTx<'_>, project_id: i64, name: &str) -> Result<crate::model::AutomationAction> {
    let written = write_action(tx, &SPLIT_BY_VALUE, Some(project_id), None)?;
    let named = automation::action_update(tx, written.id, Some(name), None)?;
    automation::action_save(tx, named.id)?;
    Ok(named)
}

/// **Whether `name` may be a value's way out** on an action of [`SPLIT_BY_VALUE`]: [`UNMATCHED`] is
/// Amenbo's own there. [`ERROR_EXIT`] is refused for every owner already.
pub(crate) fn refuse_unmatched(name: &str) -> Result<()> {
    if name.trim() == UNMATCHED {
        return Err(Error::invalid(format!(
            "'{UNMATCHED}' is the way out Amenbo leaves by where no way out is named as the value — it is \
             there already, so no value can be given that name"
        )));
    }
    Ok(())
}

/// **The library action that splits by this axis**, written in the axis's project the first time it is
/// asked for and found again by the axis after that.
///
/// Refused for an axis a task can hold several values of, and for one that classifies decisions alone.
pub(crate) fn action(tx: &WriteTx<'_>, axis: i64) -> Result<crate::model::AutomationAction> {
    let dimension = read::dimension(tx.conn(), axis)?
        .ok_or_else(|| crate::ops::dimension::NOUN.not_found(axis.to_string()))?;
    if dimension.cardinality != DimensionCardinality::Single {
        return Err(Error::invalid(format!(
            "'{}' lets a task hold several values, so a task would have more than one way out to leave by \
             — split by an axis that holds one",
            dimension.name
        )));
    }
    if dimension.applies_to == DimensionAppliesTo::Decision {
        return Err(Error::invalid(format!(
            "'{}' classifies decisions alone, so no task carries a value on it to split by",
            dimension.name
        )));
    }
    if let Some(written) = read::automation_action_builtin_on(tx.conn(), SPLIT_BY_DIM.key, axis, SPLIT_BY_DIM.version)? {
        return Ok(written);
    }
    let action = write_action(tx, &SPLIT_BY_DIM, Some(dimension.project_id), Some(axis))?;
    automation::builtin_exits_follow(tx, action.id, &ways_out(tx, axis)?, None)?;
    Ok(action)
}

/// **The ways out a split by this axis leaves by**, in the axis's order: one per value, closed ones
/// too — a task already filed under a closed value still carries it — and [`UNSORTED`] last.
///
/// A value whose name is already a way out here gives none of its own: two values of one name, or a
/// value named [`UNSORTED`], leave by the one that name already has. A value named as the error way out
/// leaves by [`UNSORTED`] — the error way out is for a step that failed, not for a task's value.
fn ways_out(tx: &WriteTx<'_>, axis: i64) -> Result<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for (value_id, _) in read::dimension_value_siblings(tx.conn(), axis, None)? {
        let Some(value) = read::dimension_value(tx.conn(), value_id)? else { continue };
        if value.name != UNSORTED && value.name != ERROR_EXIT && !names.contains(&value.name) {
            names.push(value.name);
        }
    }
    names.push(UNSORTED.to_string());
    Ok(names)
}

/// **Bring every action that splits by this axis to its values**, after a value was added, renamed,
/// moved or deleted. `renamed` is the value's name before and after, where it was renamed.
pub(crate) fn follow(tx: &WriteTx<'_>, axis: i64, renamed: Option<(&str, &str)>) -> Result<()> {
    let actions = read::automation_actions_splitting(tx.conn(), axis)?;
    if actions.is_empty() {
        return Ok(());
    }
    let wanted = ways_out(tx, axis)?;
    for action in actions {
        automation::builtin_exits_follow(tx, action.id, &wanted, renamed)?;
    }
    Ok(())
}

/// **An axis that is going leaves the actions that split by it with none**, said as a write so the
/// change is carried like any other. The launch check refuses an automation placing one
/// ([`lost_its_axis`]), and a run launched before the axis went falls over there rather than guess.
pub(crate) fn forget(tx: &WriteTx<'_>, axis: i64) -> Result<()> {
    for before in read::automation_actions_splitting(tx.conn(), axis)? {
        let after = crate::model::AutomationAction {
            builtin_dimension_id: None,
            updated_at: Timestamp::now(),
            ..before.clone()
        };
        crate::ops::emit_update(tx, record::automation_action(&before), record::automation_action(&after))?;
    }
    Ok(())
}

/// **Is this the action that splits by an axis, left with none by [`forget`]?** The launch check asks
/// it of every placement (`AMB-D-987`), so a run is refused before it reaches a split with nothing to
/// split by rather than halting there.
pub(crate) fn lost_its_axis(conn: &Connection, action_id: i64) -> Result<bool> {
    Ok(read::automation_action(conn, action_id)?
        .is_some_and(|a| a.builtin.as_deref() == Some(SPLIT_BY_DIM.key) && a.builtin_dimension_id.is_none()))
}

/// **An axis split by stays one a task holds one value of** — widened, a task could carry two values and
/// have two ways out to leave by.
pub(crate) fn refuse_to_widen(tx: &WriteTx<'_>, axis: i64, name: &str) -> Result<()> {
    if read::automation_actions_splitting(tx.conn(), axis)?.is_empty() {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "an automation splits tasks by '{name}', so a task has to go on holding one value of it — a task \
         holding two would have two ways out to leave by"
    )))
}

/// **What a value chooses among a split's ways out** — the one part the split by an axis and the split
/// by its input share, so the two compare a value and fall through to their way out for no match alike
/// (`AMB-D-1234`).
#[derive(Debug, PartialEq, Eq)]
enum Chosen<'v> {
    /// A way out is named as the value, and it leaves by that one.
    Named(&'v str),
    /// The value is empty, or there is none.
    Empty,
    /// The value is named as the error way out, or as the way out for no match: neither is chosen by name.
    Reserved(&'v str),
    /// No way out is named as the value.
    Unmatched(&'v str),
}

impl Chosen<'_> {
    /// The way out it leaves by: the one named as the value, or `unmatched`.
    fn exit(&self, unmatched: &str) -> String {
        match self {
            Chosen::Named(name) => name.to_string(),
            _ => unmatched.to_string(),
        }
    }
}

/// **Choose the way out `value` names among `exits`.** The value is compared with each name as it is,
/// its surrounding whitespace dropped and nothing else — case is not folded. Neither [`ERROR_EXIT`] nor
/// `unmatched` is chosen by name: the first is for a step that failed, and the second is where a value
/// that matches nothing goes.
fn choose<'v>(value: Option<&'v str>, exits: &[RunDefExit], unmatched: &str) -> Chosen<'v> {
    let value = value.map(str::trim).unwrap_or_default();
    if value.is_empty() {
        Chosen::Empty
    } else if value == ERROR_EXIT || value == unmatched {
        Chosen::Reserved(value)
    } else if exits.iter().any(|e| e.name == value) {
        Chosen::Named(value)
    } else {
        Chosen::Unmatched(value)
    }
}

/// Leave by the way out of the task's value on the axis, or by [`UNSORTED`].
fn split(carry: &Carry<'_, '_>) -> Result<Named> {
    let tx = carry.tx;
    let lang = tx.language();
    let task_id = carry.task_id.ok_or_else(|| Error::invalid(say(lang, "noTaskToSplit", &[])))?;
    let axis = axis_of(carry)?;
    let dimension = read::dimension(tx.conn(), axis)?
        .ok_or_else(|| crate::ops::dimension::NOUN.not_found(axis.to_string()))?;
    let value = match read::task_dimension_assignments(tx.conn(), task_id)?
        .into_iter()
        .find(|(on, _)| *on == axis)
    {
        Some((_, value_id)) => read::dimension_value(tx.conn(), value_id)?,
        None => None,
    };
    let chosen = choose(value.as_ref().map(|v| v.name.as_str()), carry.exits, UNSORTED);
    let task = format!("AMB-T-{task_id}");
    let axis = dimension.name.as_str();
    let report = match chosen {
        // A value named `UNSORTED` leaves by that way out as its own (`ways_out`).
        Chosen::Named(value) | Chosen::Reserved(value @ UNSORTED) => {
            say(lang, "split", &[("task", &task), ("value", value), ("axis", axis)])
        }
        // Its name is the error way out's, which gives no way out of its own (`ways_out`). It was on
        // the axis all along, so it is not said to have come after the launch.
        Chosen::Reserved(value) => {
            say(lang, "splitReserved", &[("task", &task), ("value", value), ("axis", axis), ("exit", UNSORTED)])
        }
        Chosen::Unmatched(value) => say(lang, "splitLate", &[("task", &task), ("value", value), ("axis", axis)]),
        Chosen::Empty => say(lang, "splitNone", &[("task", &task), ("axis", axis)]),
    };
    Ok(Named { exit: chosen.exit(UNSORTED), report })
}

/// **Leave by the way out named as the value handed in**, or by [`UNMATCHED`] where no way out is named
/// so or nothing was handed in ([`choose`]).
fn split_by_value(carry: &Carry<'_, '_>) -> Result<Named> {
    let lang = carry.tx.language();
    let chosen = choose(carry.input(SPLIT_INPUT), carry.exits, UNMATCHED);
    let report = match chosen {
        Chosen::Named(value) => say(lang, "splitValue", &[("value", value)]),
        Chosen::Empty => say(lang, "splitValueEmpty", &[("exit", UNMATCHED)]),
        Chosen::Reserved(value) | Chosen::Unmatched(value) => {
            say(lang, "splitValueUnmatched", &[("value", value), ("exit", UNMATCHED)])
        }
    };
    Ok(Named { exit: chosen.exit(UNMATCHED), report })
}

/// The axis the action this step stands in splits by. A step deleted since the launch, or an axis
/// deleted from under the action, leaves nothing to split by.
fn axis_of(carry: &Carry<'_, '_>) -> Result<i64> {
    let conn = carry.tx.conn();
    let step = match carry.run_step.step_id {
        Some(id) => read::automation_action_step(conn, id)?,
        None => None,
    };
    let action = match step {
        Some(step) => read::automation_action(conn, step.action_id)?,
        None => None,
    };
    action
        .and_then(|a| a.builtin_dimension_id)
        .ok_or_else(|| Error::invalid(say(carry.tx.language(), "axisGone", &[])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ActorKind, Automation, AutomationOwner, AutomationPictureOwner, AutomationPlacement,
        AutomationRun, AutomationRunStatus, AutomationStoppedReason, DimensionRole,
    };
    use crate::ops::automation::{EdgeTarget, NewAutomation, NewRole};
    use crate::ops::automation_builtin_take::TAKEN;
    use crate::ops::automation_report::Next;
    use crate::ops::automation_run::{check, nothing_asked, Launcher, Unmet};
    use crate::ops::test_support::launch_saved as launch;
    use crate::ops::automation_step::Opened;
    use crate::ops::dimension::{self, NewDimension};
    use crate::ops::test_support::{give_to, mk_project, mk_task_in, open, start_at, with_tx};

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

    fn value_id(tx: &WriteTx<'_>, axis: i64, name: &str) -> i64 {
        read::dimension_value_siblings(tx.conn(), axis, None)
            .expect("values")
            .into_iter()
            .map(|(id, _)| id)
            .find(|id| read::dimension_value(tx.conn(), *id).expect("read").expect("row").name == name)
            .expect("the value")
    }

    fn exit_names(tx: &WriteTx<'_>, owner: AutomationOwner, id: i64) -> Vec<String> {
        read::automation_exits_of(tx.conn(), owner, id).expect("exits").into_iter().map(|e| e.name).collect()
    }

    /// Both halves of the action: its own ways out, and those of the one step inside it.
    fn both(tx: &WriteTx<'_>, action_id: i64) -> (Vec<String>, Vec<String>) {
        let action = read::automation_action(tx.conn(), action_id).expect("read").expect("action");
        let step = action.entry_step_id.expect("the step");
        (exit_names(tx, AutomationOwner::Action, action_id), exit_names(tx, AutomationOwner::Step, step))
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn ways(list: &[&str]) -> Vec<RunDefExit> {
        list.iter()
            .enumerate()
            .map(|(i, name)| RunDefExit { id: i as i64, name: name.to_string(), outs: vec![], then: None, returns_to: None })
            .collect()
    }

    /// **Both splits choose their way out alike** ([`choose`]): a name matched as it is, its surrounding
    /// whitespace dropped and case not folded; nothing, or only whitespace, is empty; neither the error
    /// way out nor the one for no match is chosen by name.
    #[test]
    fn a_value_chooses_the_way_out_of_its_name_alike_for_both_splits() {
        for unmatched in [UNSORTED, UNMATCHED] {
            let exits = ways(&[ERROR_EXIT, "技術", "OK", unmatched]);
            let cases = [
                (Some("技術"), Chosen::Named("技術")),
                (Some(" 技術\n"), Chosen::Named("技術")),
                (Some("ok"), Chosen::Unmatched("ok")),
                (Some("企画"), Chosen::Unmatched("企画")),
                (Some(ERROR_EXIT), Chosen::Reserved(ERROR_EXIT)),
                (Some(unmatched), Chosen::Reserved(unmatched)),
                (Some("  "), Chosen::Empty),
                (None, Chosen::Empty),
            ];
            for (value, expected) in cases {
                let chosen = choose(value, &exits, unmatched);
                let leaves_by = match &expected {
                    Chosen::Named(name) => name.to_string(),
                    _ => unmatched.to_string(),
                };
                assert_eq!(chosen, expected, "{value:?} with {unmatched}");
                assert_eq!(chosen.exit(unmatched), leaves_by, "{value:?} with {unmatched}");
            }
        }
    }

    /// **One action per axis, in the axis's project, with a way out per value and [`UNSORTED`] last.**
    #[test]
    fn the_action_is_written_once_per_axis_with_a_way_out_per_value() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let role = axis(tx, project, "職能", &["技術", "デザイン"]);
            let written = action(tx, role).expect("write");
            assert_eq!(written.builtin.as_deref(), Some("split_by_dim"));
            assert_eq!(written.builtin_dimension_id, Some(role));
            assert_eq!(written.project_id, Some(project), "the axis's project's library");
            assert_eq!(action(tx, role).expect("again").id, written.id, "one per axis");
            let expected = names(&[ERROR_EXIT, "技術", "デザイン", UNSORTED]);
            assert_eq!(both(tx, written.id), (expected.clone(), expected));

            let other = axis(tx, project, "規模", &["小"]);
            assert_ne!(action(tx, other).expect("another axis").id, written.id, "another axis, another action");

            let refused = crate::ops::automation_builtin::action(tx, "split_by_dim");
            assert!(refused.is_err(), "the split is asked for with an axis");
            let refused = crate::ops::automation_builtin::action_on(tx, "close_task", Some(role));
            assert!(refused.is_err(), "an axis is refused for a built-in that splits by none");
        });
    }

    /// **Only an axis a task holds one value of**, and one tasks carry at all.
    #[test]
    fn an_axis_holding_several_values_is_not_split_by_nor_widened_once_it_is() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let tags = axis(tx, project, "タグ", &["a"]);
            dimension::update(tx, tags, None, None, Some(DimensionCardinality::Multi), None, None, None, None, None, None, None)
                .expect("widen");
            assert!(action(tx, tags).is_err(), "a task could hold two of its values");

            let role = axis(tx, project, "職能", &["技術"]);
            action(tx, role).expect("split by it");
            let widened =
                dimension::update(tx, role, None, None, Some(DimensionCardinality::Multi), None, None, None, None, None, None, None);
            assert!(widened.is_err(), "an axis split by keeps holding one value");
        });
    }

    /// **The ways out follow the axis**: a value added gets one, a rename keeps the line hung on it, a
    /// move reorders them, and a delete takes its way out with it.
    #[test]
    fn the_ways_out_follow_the_axis_values() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let role = axis(tx, project, "職能", &["技術", "デザイン"]);
            let split = action(tx, role).expect("write");
            let automation =
                automation::add(tx, project, NewAutomation { name: "split".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                    .expect("automation");
            let placed = automation::placement_add(tx, automation.id, split.id).expect("place");
            let on = AutomationPictureOwner::Automation;
            let line = automation::edge_add(tx, on, placed.id, Some("技術"), EdgeTarget::Done, None).expect("line");

            let planning = dimension::value_add(tx, role, "企画", None).expect("add");
            assert_eq!(both(tx, split.id).0, names(&[ERROR_EXIT, "技術", "デザイン", "企画", UNSORTED]));

            let tech = value_id(tx, role, "技術");
            dimension::value_rename(tx, tech, "エンジニア").expect("rename");
            let (on_action, on_step) = both(tx, split.id);
            assert_eq!(on_action, names(&[ERROR_EXIT, "エンジニア", "デザイン", "企画", UNSORTED]));
            assert_eq!(on_step, on_action);
            let kept = read::automation_edge(tx.conn(), line.id).expect("read");
            assert!(kept.is_some(), "the line hung on the renamed value's way out stays");

            dimension::value_move(tx, planning.id, crate::ops::Position::Top).expect("move");
            assert_eq!(both(tx, split.id).0, names(&[ERROR_EXIT, "企画", "エンジニア", "デザイン", UNSORTED]));

            dimension::value_delete(tx, tech, None).expect("delete");
            assert_eq!(both(tx, split.id).0, names(&[ERROR_EXIT, "企画", "デザイン", UNSORTED]));
            assert!(read::automation_edge(tx.conn(), line.id).expect("read").is_none(), "its line goes with it");

            dimension::delete(tx, role).expect("delete the axis");
            let split = read::automation_action(tx.conn(), split.id).expect("read").expect("action");
            assert_eq!(split.builtin_dimension_id, None, "an axis gone leaves it with none");
        });
    }

    struct Picture {
        automation: Automation,
        project: i64,
        role: i64,
        split: AutomationPlacement,
        /// The automation's role whose round starts at the take.
        taker: i64,
    }

    /// Take a task, split it by the axis of roles, and close the run from every way out of the split.
    fn picture(tx: &WriteTx<'_>) -> Picture {
        let project = mk_project(tx, "amenbo");
        let role = axis(tx, project, "職能", &["技術", "デザイン"]);
        let automation =
            automation::add(tx, project, NewAutomation { name: "split".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                .expect("automation");
        let on = AutomationPictureOwner::Automation;
        let take = crate::ops::automation_builtin::action(tx, "take_task").expect("take");
        let take = automation::placement_add(tx, automation.id, take.id).expect("place take");
        let split = automation::placement_add(tx, automation.id, action(tx, role).expect("split").id)
            .expect("place the split");
        automation::edge_add(tx, on, take.id, Some(TAKEN), EdgeTarget::Go(split.id), None).expect("take → split");
        for name in ["技術", "デザイン", UNSORTED] {
            crate::ops::test_support::mk_closed_after(tx, &automation, split.id, Some(name));
        }
        let taker = start_at(tx, automation.id, take.id);
        Picture { automation, project, role, split, taker }
    }

    /// **Deleted, and nothing else** — its name stays Amenbo's, and while it stands on a picture the
    /// delete is refused as for any action. Taken off, it goes.
    #[test]
    fn the_split_is_deleted_but_not_renamed() {
        with_tx(|tx| {
            let p = picture(tx);
            let action_id = p.split.action_id;
            assert!(automation::action_update(tx, action_id, Some("職能で分ける"), None).is_err(), "not renamed");
            let placed = automation::action_delete(tx, action_id).expect_err("placed");
            assert_eq!(placed.code(), "invalid_action_still_placed");
            assert!(read::automation_action(tx.conn(), action_id).expect("read").is_some(), "still there");

            automation::placement_delete(tx, p.split.id).expect("take it off the picture");
            automation::action_delete(tx, action_id).expect("deleted once nothing stands on it");
            assert!(read::automation_action(tx.conn(), action_id).expect("read").is_none(), "gone");
        });
    }

    fn launched(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let by = Launcher { startable: None, models: nothing_asked(), default_agent: None, workspace_open: Some(true), by: Some(ActorKind::Ai) };
        launch(tx, automation.id, &by).expect("launch")
    }

    /// Launch, take the one task there is, and carry the split out. What comes back is the way out it
    /// left by and its report.
    fn walked(tx: &WriteTx<'_>, p: &Picture) -> (String, String) {
        let run = launched(tx, &p.automation);
        let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| !d.role_ids().is_empty())
            .expect("the entry");
        let Opened::Carried { next: Next::Step(split), .. } = open(tx, run.id, entry.key(), None).expect("take") else {
            panic!("the take goes on to the split");
        };
        let run_step_id = match open(tx, run.id, split.key(), None).expect("split") {
            Opened::Carried { run_step_id, .. } => run_step_id,
            other => panic!("the split is carried out, not {other:?}"),
        };
        let ran = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
        let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&split.exits).expect("exits");
        let left = exits.into_iter().find(|e| Some(e.id) == ran.exit_id).expect("a way out it declares");
        (left.name, ran.report)
    }

    fn for_ai(tx: &WriteTx<'_>, p: &Picture) -> i64 {
        let id = mk_task_in(tx, "やること", Some(p.project));
        crate::ops::task::set_assignee(tx, id, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
        give_to(tx, id, p.taker);
        id
    }

    /// **A task leaves by the way out of its value.**
    #[test]
    fn a_task_leaves_by_the_way_out_of_its_value() {
        with_tx(|tx| {
            let p = picture(tx);
            let unmet = check(tx.conn(), p.automation.id, None, nothing_asked(), None).expect("check");
            assert!(unmet.is_empty(), "every way out of the split has a line: {unmet:?}");
            let task = for_ai(tx, &p);
            dimension::set(tx, task, value_id(tx, p.role, "デザイン")).expect("classify");
            let (left, report) = walked(tx, &p);
            assert_eq!(left, "デザイン");
            assert!(report.contains("デザイン"), "{report}");
        });
    }

    /// **A task with no value leaves by [`UNSORTED`]**, and one whose value was added after the launch by
    /// that value's own way out: a split follows its axis, so a run reads its ways out as they stand
    /// (`automation_run::run_defs`). Nothing is drawn from that way out yet, so the run stops there
    /// (`AMB-D-1140`).
    #[test]
    fn a_task_with_no_value_leaves_unsorted_and_one_added_since_by_its_own_way_out() {
        with_tx(|tx| {
            let p = picture(tx);
            for_ai(tx, &p);
            assert_eq!(walked(tx, &p).0, UNSORTED);
        });
        with_tx(|tx| {
            let p = picture(tx);
            let task = for_ai(tx, &p);
            let run = launched(tx, &p.automation);
            let planning = dimension::value_add(tx, p.role, "企画", None).expect("added under the run");
            dimension::set(tx, task, planning.id).expect("classify");
            let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| !d.role_ids().is_empty())
                .expect("the entry");
            let Opened::Carried { next: Next::Step(split), .. } = open(tx, run.id, entry.key(), None).expect("take")
            else {
                panic!("the take goes on to the split");
            };
            let Opened::Carried { run_step_id, next } = open(tx, run.id, split.key(), None).expect("split") else {
                panic!("the split is carried out");
            };
            let ran = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
            let exits: Vec<crate::model::RunDefExit> = serde_json::from_str(&split.exits).expect("exits");
            let left = exits.into_iter().find(|e| Some(e.id) == ran.exit_id).expect("declared");
            assert_eq!(left.name, "企画", "the value's own way out, added under the run");
            assert!(ran.report.contains("企画"), "{}", ran.report);
            assert!(matches!(next, Next::Halted(_)), "nothing is drawn from it yet: {next:?}");
        });
    }

    /// **What is kept of a definition with a split by an axis follows the axis** (`AMB-D-1238`): read
    /// twice as it stands, it is assembled once; a value added, renamed — twice within one second
    /// included — or deleted, and the axis itself deleted, has it assembled again with the split's ways
    /// out as they now stand.
    #[test]
    fn what_is_kept_of_a_split_by_an_axis_follows_the_axis() {
        with_tx(|tx| {
            let p = picture(tx);
            let version = automation::save(tx, p.automation.id, None).expect("save").version;
            let cache = crate::ops::automation_run::RunDefCache::new();
            let fetch = || cache.defs(Some("store"), true, tx.conn(), p.automation.id, version, None).expect("read");
            let ways_of = |defs: &[crate::model::AutomationRunDef]| -> Vec<String> {
                let split = defs.iter().find(|d| d.placement_id == Some(p.split.id)).expect("the split");
                let exits: Vec<RunDefExit> = serde_json::from_str(&split.exits).expect("exits");
                exits.into_iter().map(|e| e.name).filter(|n| n != ERROR_EXIT).collect()
            };

            let first = fetch();
            assert!(std::sync::Arc::ptr_eq(&first, &fetch()), "nothing changed, so it is not assembled again");
            assert_eq!(ways_of(&first), names(&["技術", "デザイン", UNSORTED]));

            let planning = dimension::value_add(tx, p.role, "企画", None).expect("add");
            let added = fetch();
            assert!(!std::sync::Arc::ptr_eq(&first, &added));
            assert_eq!(ways_of(&added), names(&["技術", "デザイン", "企画", UNSORTED]));
            assert!(std::sync::Arc::ptr_eq(&added, &fetch()), "the one assembled again is kept");

            dimension::value_rename(tx, planning.id, "計画").expect("rename");
            assert_eq!(ways_of(&fetch()), names(&["技術", "デザイン", "計画", UNSORTED]));
            dimension::value_rename(tx, planning.id, "構想").expect("rename again, within the same second or not");
            assert_eq!(ways_of(&fetch()), names(&["技術", "デザイン", "構想", UNSORTED]));

            dimension::value_delete(tx, planning.id, None).expect("delete");
            let deleted = fetch();
            assert_eq!(ways_of(&deleted), names(&["技術", "デザイン", UNSORTED]));

            dimension::delete(tx, p.role).expect("delete the axis");
            assert!(!std::sync::Arc::ptr_eq(&deleted, &fetch()), "the split lost its axis, so it is assembled again");
        });
    }

    /// **What is kept of a split by an axis is checked in one statement, however many ways out it has**
    /// (`AMB-D-1282`): a run checks it each time it reads its definition, so the check reads the axis's
    /// values and not what is inside the action.
    #[test]
    fn what_is_kept_of_a_split_by_an_axis_is_checked_in_one_statement_whatever_its_ways_out() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let checked_in = |values_added: usize| -> usize {
            let mut engine = crate::ops::test_support::new_engine();
            let counted = std::sync::Arc::new(AtomicUsize::new(0));
            let count = counted.clone();
            engine
                .conn_mut()
                .trace_v2(
                    rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                        count.fetch_add(1, Ordering::SeqCst);
                    }),
                )
                .expect("trace");
            let tx = engine.write().expect("write transaction");
            let p = picture(&tx);
            for n in 0..values_added {
                dimension::value_add(&tx, p.role, &format!("値{n}"), None).expect("add");
            }
            let version = automation::save(&tx, p.automation.id, None).expect("save").version;
            let cache = crate::ops::automation_run::RunDefCache::new();
            let fetch = || cache.defs(Some("store"), true, tx.conn(), p.automation.id, version, None).expect("read");
            let first = fetch();
            counted.store(0, Ordering::SeqCst);
            assert!(std::sync::Arc::ptr_eq(&first, &fetch()), "nothing changed, so what was kept is read");
            counted.load(Ordering::SeqCst)
        };
        assert_eq!(checked_in(0), 1, "three ways out");
        assert_eq!(checked_in(40), 1, "forty-three ways out");
    }

    /// **A value named as a way out the split already has is not said to have come after the launch.**
    /// One named [`UNSORTED`] leaves by that way out as its own; one named as the error way out has none
    /// and leaves by [`UNSORTED`], and the report says why.
    #[test]
    fn a_value_named_as_a_way_out_already_there_is_not_said_to_be_late() {
        for (name, why) in [(UNSORTED, "is '分類なし' on '職能'"), (ERROR_EXIT, "the error way out")] {
            with_tx(|tx| {
                let p = picture(tx);
                let value = dimension::value_add(tx, p.role, name, None).expect("added before the launch");
                let task = for_ai(tx, &p);
                dimension::set(tx, task, value.id).expect("classify");
                let (left, report) = walked(tx, &p);
                assert_eq!(left, UNSORTED, "{name}");
                assert!(!report.contains("after the launch"), "{report}");
                assert!(report.contains(why), "{report}");
            });
        }
    }

    /// **A value added gives a way out with no line, and neither the save nor the launch asks for one**
    /// (`AMB-D-1140`). A task of that value that reaches the split stops the run there, and the round
    /// is filed as a failure.
    #[test]
    fn a_value_added_with_no_line_is_launched_and_a_task_of_it_stops_the_run() {
        with_tx(|tx| {
            let p = picture(tx);
            let planning = dimension::value_add(tx, p.role, "企画", None).expect("add");
            let unmet = check(tx.conn(), p.automation.id, None, nothing_asked(), None).expect("check");
            assert!(unmet.is_empty(), "a way out of the split with no line is not refused: {unmet:?}");
            automation::save(tx, p.automation.id, None).expect("saved with the new way out left bare");

            let task = for_ai(tx, &p);
            dimension::set(tx, task, planning.id).expect("classify");
            let run = launched(tx, &p.automation);
            let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| !d.role_ids().is_empty())
                .expect("the entry");
            let Opened::Carried { next: Next::Step(split), .. } = open(tx, run.id, entry.key(), None).expect("take") else {
                panic!("the take goes on to the split");
            };
            let Opened::Carried { next: Next::Halted(_), .. } = open(tx, run.id, split.key(), None).expect("split") else {
                panic!("the split has nowhere to send a task of the value with no line");
            };
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            assert_eq!(run.status, AutomationRunStatus::Failed);
            assert_eq!(run.stopped_reason, Some(AutomationStoppedReason::NoWayOn));
            let round = read::automation_run_task_last(tx.conn(), run.id).expect("read").expect("a round");
            assert!(round.incident_task_id.is_some(), "the round is filed as a failure");
        });
    }

    /// **A line from a way out of the split to where another role's round starts is a line like any
    /// other**: the launch check does not refuse the line — only the other role's starting at what takes
    /// no task (`AMB-D-1123`) — and a task of the role whose round goes on to the split goes down it.
    #[test]
    fn a_line_to_where_another_role_starts_is_walked_like_any_other() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let role = axis(tx, project, "職能", &["技術", "デザイン"]);
            let automation =
                automation::add(tx, project, NewAutomation { name: "split".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() })
                    .expect("automation");
            let on = AutomationPictureOwner::Automation;
            let take = crate::ops::automation_builtin::action(tx, "take_task").expect("take");
            let take = automation::placement_add(tx, automation.id, take.id).expect("place take");
            let split = automation::placement_add(tx, automation.id, action(tx, role).expect("split").id)
                .expect("place the split");
            automation::edge_add(tx, on, take.id, Some(TAKEN), EdgeTarget::Go(split.id), None).expect("take → split");
            let close = crate::ops::test_support::mk_closed_after(tx, &automation, split.id, Some("技術"));
            for name in ["デザイン", UNSORTED] {
                crate::ops::test_support::mk_closed_after(tx, &automation, split.id, Some(name));
            }
            let born = read::automation_roles_of(tx.conn(), automation.id).expect("roles").remove(0);
            let sorting = NewRole { name: "仕分け".into(), entry_placement_id: Some(take.id), ..NewRole::default() };
            let sorting = automation::role_add(tx, automation.id, sorting).expect("a role");
            let closing = NewRole { name: "仕上げ".into(), entry_placement_id: Some(close.id), ..NewRole::default() };
            automation::role_add(tx, automation.id, closing).expect("another role");
            automation::role_delete(tx, born.id).expect("the role it was born with");

            let unmet = check(tx.conn(), automation.id, None, nothing_asked(), None).expect("check");
            assert!(
                matches!(
                    unmet.as_slice(),
                    [Unmet::RoleStartTakesNoTask { role, placement, .. }] if role == "仕上げ" && *placement == close.id
                ),
                "a line to another role's start is not refused: {unmet:?}",
            );

            let task = mk_task_in(tx, "やること", Some(project));
            crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
            crate::ops::task::update(tx, task, crate::ops::task::TaskPatch { role_id: Some(sorting.id), ..Default::default() })
                .expect("the role");
            dimension::set(tx, task, value_id(tx, role, "技術")).expect("classify");
            let by = Launcher { startable: None, models: nothing_asked(), default_agent: None, workspace_open: Some(true), by: Some(ActorKind::Ai) };
            let run = crate::ops::automation_run::launch_past_the_task_checks(tx, automation.id, &by).expect("launch");
            let entry = crate::ops::automation_run::current_defs(tx.conn(), run.id)
                .expect("defs")
                .into_iter()
                .find(|d| !d.role_ids().is_empty())
                .expect("the entry");
            let Opened::Carried { next: Next::Step(at_split), .. } = open(tx, run.id, entry.key(), None).expect("take") else {
                panic!("the take goes on down the line drawn from it");
            };
            assert_eq!(at_split.placement_id, Some(split.id));
            let Opened::Carried { next: Next::Step(after), .. } = open(tx, run.id, at_split.key(), None).expect("split") else {
                panic!("the split goes on down the line of the task's value");
            };
            assert_eq!(after.placement_id, Some(close.id), "where the other role's round starts");
        });
    }

    /// **An axis deleted from under a placed split refuses the launch** (`AMB-D-987`), naming the
    /// placement — every split shares one name, so the name alone says nothing of which it is.
    #[test]
    fn an_axis_deleted_refuses_the_launch_at_the_split() {
        with_tx(|tx| {
            let p = picture(tx);
            dimension::delete(tx, p.role).expect("delete the axis");
            let unmet = check(tx.conn(), p.automation.id, None, nothing_asked(), None).expect("check");
            let gone = unmet
                .iter()
                .find(|u| matches!(u, Unmet::SplitAxisGone { placement, .. } if *placement == p.split.id))
                .unwrap_or_else(|| panic!("the split has nothing to split by: {unmet:?}"));
            assert_eq!(gone.code(), crate::ErrorCode::NotReadyAutomationSplitAxisGone);
            assert!(gone.say().contains(&format!("placement {}", p.split.id)), "{}", gone.say());
            let by = Launcher { startable: None, models: nothing_asked(), default_agent: None, workspace_open: Some(true), by: Some(ActorKind::Ai) };
            assert!(launch(tx, p.automation.id, &by).is_err(), "the launch is refused");
        });
    }
}

#[cfg(test)]
mod value_tests {
    use super::*;
    use crate::model::{
        ActorKind, Automation, AutomationAction, AutomationCfgKind, AutomationOwner, AutomationPictureOwner,
        AutomationPlacement, AutomationPortDirection, AutomationPortOwner, AutomationRun, AutomationRunStatus,
        AutomationStoppedReason, RunDefExit,
    };
    use crate::ops::automation::{EdgeTarget, NewAutomation};
    use crate::ops::automation_report::{self, Next, Produced};
    use crate::ops::automation_run::{check, launch_past_the_task_checks as launch, nothing_asked, Launcher, Unmet};
    use crate::ops::automation_step::Opened;
    use crate::ops::test_support::{
        exit_id, mk_exit, mk_out, mk_placed, mk_project, open, out_port, start_at, way_out, with_tx,
    };
    use crate::ops::Position;

    fn exit_names(tx: &WriteTx<'_>, owner: AutomationOwner, id: i64) -> Vec<String> {
        read::automation_exits_of(tx.conn(), owner, id).expect("exits").into_iter().map(|e| e.name).collect()
    }

    /// Both halves of the action: its own ways out, and those of the one step inside it.
    fn both(tx: &WriteTx<'_>, action_id: i64) -> (Vec<String>, Vec<String>) {
        let action = read::automation_action(tx.conn(), action_id).expect("read").expect("action");
        let step = action.entry_step_id.expect("the step");
        (exit_names(tx, AutomationOwner::Action, action_id), exit_names(tx, AutomationOwner::Step, step))
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn way(tx: &WriteTx<'_>, action_id: i64, name: &str) -> i64 {
        exit_id(tx, AutomationOwner::Action, action_id, Some(name))
    }

    /// An action of the split in `project`'s library, with a way out per value, saved.
    fn values(tx: &WriteTx<'_>, project: i64, list: &[&str]) -> AutomationAction {
        let action = value_action(tx, project, "判定で分岐する").expect("make the action");
        for value in list {
            automation::exit_add(tx, AutomationOwner::Action, action.id, Some(*value)).expect("a value");
        }
        automation::action_save(tx, action.id).expect("save the values");
        action
    }

    /// **One action per list of values, in the project's library, under the name it was given** — born
    /// with [`UNMATCHED`] alone and saved, and asked for by name rather than by its key.
    #[test]
    fn an_action_is_made_per_list_of_values_named_and_saved() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let made = value_action(tx, project, "判定で分岐する").expect("make");
            assert_eq!(made.builtin.as_deref(), Some(SPLIT_BY_VALUE.key));
            assert_eq!(made.name, "判定で分岐する");
            assert_eq!(made.project_id, Some(project), "the project's library");
            assert_eq!(made.builtin_dimension_id, None, "no axis");
            assert!(!made.draft);
            let saved = read::automation_action_version_latest(tx.conn(), made.id).expect("read").expect("saved");
            assert_eq!(saved.version, 1);
            let born = names(&[ERROR_EXIT, UNMATCHED]);
            assert_eq!(both(tx, made.id), (born.clone(), born));
            let input = read::automation_ports_of(tx.conn(), AutomationPortOwner::Action, made.id, AutomationPortDirection::In)
                .expect("inputs");
            assert_eq!(input.len(), 1);
            assert_eq!((input[0].name.as_str(), input[0].kind, input[0].required), (SPLIT_INPUT, AutomationPortKind::Value, false));

            let another = value_action(tx, project, "失敗で分岐する").expect("another list");
            assert_ne!(another.id, made.id, "another list, another action");

            assert!(crate::ops::automation_builtin::action(tx, SPLIT_BY_VALUE.key).is_err(), "not found by its key");
            assert!(
                crate::ops::automation_builtin::named_action(tx, "close_task", project, "閉じる").is_err(),
                "no other built-in is made by name"
            );
        });
    }

    /// **Its name and its ways out are all a person writes on it** — a way out added, renamed, moved or
    /// deleted, with the step inside following and [`UNMATCHED`] kept last. What it does is refused, and
    /// so is [`UNMATCHED`] as a value's name or a way out to take off.
    #[test]
    fn only_its_name_and_ways_out_are_written_and_the_step_follows() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = values(tx, project, &["合格", "要修正"]);
            let (on_action, on_step) = both(tx, action.id);
            assert_eq!(on_action, names(&[ERROR_EXIT, "合格", "要修正", UNMATCHED]), "the values before {UNMATCHED}");
            assert_eq!(on_step, on_action);

            automation::exit_add(tx, AutomationOwner::Action, action.id, Some("保留")).expect("add");
            automation::exit_rename(tx, way(tx, action.id, "合格"), Some("OK")).expect("rename");
            automation::exit_move(tx, way(tx, action.id, "保留"), Position::Top).expect("move");
            automation::exit_delete(tx, way(tx, action.id, "要修正")).expect("delete");
            let (on_action, on_step) = both(tx, action.id);
            assert_eq!(on_action, names(&["保留", ERROR_EXIT, "OK", UNMATCHED]));
            let values = |list: Vec<String>| list.into_iter().filter(|n| n != ERROR_EXIT).collect::<Vec<_>>();
            assert_eq!(values(on_step), values(on_action), "the step inside follows the action");
            let step = read::automation_action(tx.conn(), action.id).expect("read").expect("row").entry_step_id.expect("step");
            for name in ["保留", "OK", UNMATCHED, ERROR_EXIT] {
                let from = exit_id(tx, AutomationOwner::Step, step, Some(name));
                let line = read::automation_edge_for_exit(tx.conn(), AutomationPictureOwner::Action, step, from)
                    .expect("read")
                    .unwrap_or_else(|| panic!("the step's '{name}' returns by the action's"));
                assert_eq!(line.exit_to_id, Some(way(tx, action.id, name)));
            }

            let unmatched = way(tx, action.id, UNMATCHED);
            assert!(automation::exit_rename(tx, unmatched, Some("その他")).is_err(), "not renamed");
            assert!(automation::exit_delete(tx, unmatched).is_err(), "not deleted");
            assert!(automation::exit_move(tx, unmatched, Position::Top).is_err(), "not moved");
            assert!(automation::exit_add(tx, AutomationOwner::Action, action.id, Some(UNMATCHED)).is_err());
            assert!(automation::exit_add(tx, AutomationOwner::Action, action.id, Some(ERROR_EXIT)).is_err());
            assert!(automation::exit_rename(tx, way(tx, action.id, "OK"), Some(UNMATCHED)).is_err());
            assert!(automation::exit_add(tx, AutomationOwner::Step, step, Some("中から")).is_err(), "the step is Amenbo's");
            assert!(
                automation::cfg_add(tx, action.id, "深さ", AutomationCfgKind::Number, false, None).is_err(),
                "no setting"
            );
            assert!(
                automation::port_add(tx, AutomationPortOwner::Action, action.id, AutomationPortDirection::In, "もう1つ", AutomationPortKind::Value, false)
                    .is_err(),
                "no other input"
            );
            assert!(
                automation::port_add(tx, AutomationPortOwner::Exit, way(tx, action.id, "OK"), AutomationPortDirection::Out, "理由", AutomationPortKind::Value, false)
                    .is_err(),
                "no output on a way out"
            );

            let renamed = automation::action_update(tx, action.id, Some("判定で分ける"), None).expect("its name is written");
            assert_eq!(renamed.name, "判定で分ける");
            assert!(automation::action_unsaved(tx.conn(), action.id).expect("read"), "the ways out are unsaved");
            let saved = automation::action_save(tx, action.id).expect("save");
            assert_eq!(saved.version, 3);
            assert!(!automation::action_unsaved(tx.conn(), action.id).expect("read"));
        });
    }

    /// **Deleted whole, though its insides are Amenbo's** — an action standing on no picture and read by
    /// no run goes with its step, its ways out and its versions. Naming another step to open first is
    /// still refused.
    #[test]
    fn an_action_on_no_picture_is_deleted_whole() {
        with_tx(|tx| {
            let project = mk_project(tx, "amenbo");
            let action = values(tx, project, &["合格", "要修正"]);
            let step = read::automation_action(tx.conn(), action.id).expect("read").expect("row").entry_step_id.expect("step");
            assert!(automation::action_set_entry(tx, action.id, None).is_err(), "its entry is Amenbo's");

            automation::action_delete(tx, action.id).expect("delete");
            assert!(read::automation_action(tx.conn(), action.id).expect("read").is_none(), "the action");
            assert!(read::automation_action_step_ids(tx.conn(), action.id).expect("read").is_empty(), "its step");
            assert!(exit_names(tx, AutomationOwner::Action, action.id).is_empty(), "its ways out");
            assert!(exit_names(tx, AutomationOwner::Step, step).is_empty(), "the step's ways out");
            assert!(read::automation_action_version_ids(tx.conn(), action.id).expect("read").is_empty(), "its versions");
        });
    }

    struct Picture {
        automation: Automation,
        review: AutomationPlacement,
        split: AutomationPlacement,
        action: AutomationAction,
    }

    /// A review hands on its verdict through "found", wired to the split's input; each value's way out
    /// and [`UNMATCHED`] end the run.
    fn picture(tx: &WriteTx<'_>) -> Picture {
        let project = mk_project(tx, "amenbo");
        let automation = automation::add(
            tx,
            project,
            NewAutomation { name: "review".into(), failures_to: Some(crate::model::FailuresTo::Human), ..Default::default() },
        )
        .expect("automation");
        let (review_action, review) = mk_placed(tx, &automation, "レビューする", "見る", "claude");
        mk_exit(tx, &review_action, "found");
        mk_out(tx, &review_action, Some("found"), "判定", AutomationPortKind::Value, false);
        let action = values(tx, project, &["合格", "要修正"]);
        let split = automation::placement_add(tx, automation.id, action.id).expect("place the split");
        let on = AutomationPictureOwner::Automation;
        automation::wire_add(tx, on, review.id, Some("found"), "判定", split.id, SPLIT_INPUT).expect("the verdict in");
        automation::edge_add(tx, on, review.id, Some("found"), EdgeTarget::Go(split.id), None).expect("on to the split");
        automation::edge_add(tx, on, review.id, None, EdgeTarget::Done, None).expect("ends");
        for name in ["合格", "要修正", UNMATCHED] {
            automation::edge_add(tx, on, split.id, Some(name), EdgeTarget::Done, None).expect("ends");
        }
        start_at(tx, automation.id, review.id);
        Picture { automation, review, split, action }
    }

    fn launched(tx: &WriteTx<'_>, automation: &Automation) -> AutomationRun {
        let startable = vec!["claude".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&startable),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        launch(tx, automation.id, &by).expect("launch")
    }

    /// Report the review with `verdict` handed on (nothing where `None`), and carry the split out. What
    /// comes back is the way out it left by, its report, and what the run does next.
    fn walk(tx: &WriteTx<'_>, p: &Picture, run: &AutomationRun, verdict: Option<&str>) -> (String, String, Next) {
        let startable = vec!["claude".to_string()];
        let first = crate::ops::automation_run::current_defs(tx.conn(), run.id)
            .expect("defs")
            .into_iter()
            .find(|d| d.placement_id == Some(p.review.id))
            .expect("the review");
        let opening = match open(tx, run.id, first.key(), Some(&startable)).expect("open the review") {
            Opened::Ready(opening) => *opening,
            other => panic!("the review opens a terminal, not {other:?}"),
        };
        if let Some(verdict) = verdict {
            let port = out_port(tx, opening.run_step.id, None, "判定");
            automation_report::out(tx, opening.run_step.id, port, Produced::Value(verdict)).expect("the verdict");
        }
        let found = way_out(tx, opening.run_step.id, "found");
        let Next::Step(split) = automation_report::done(tx, opening.run_step.id, found, "見た").expect("done") else {
            panic!("the run goes on to the split");
        };
        let Opened::Carried { run_step_id, next } = open(tx, run.id, split.key(), None).expect("the split") else {
            panic!("the split is carried out where it is opened");
        };
        let ran = read::automation_run_step(tx.conn(), run_step_id).expect("read").expect("row");
        let exits: Vec<RunDefExit> = serde_json::from_str(&split.exits).expect("exits");
        let left = exits.into_iter().find(|e| Some(e.id) == ran.exit_id).expect("a way out it declares");
        (left.name, ran.report, next)
    }

    /// **The value leaves by the way out of its name** — its surrounding whitespace dropped, nothing
    /// else. A value no way out is named, one differing only in case, and none at all leave by
    /// [`UNMATCHED`].
    #[test]
    fn the_value_leaves_by_the_way_out_of_its_name_and_any_other_by_unmatched() {
        for (verdict, leaves_by) in [
            (Some("要修正"), "要修正"),
            (Some("  合格 \n"), "合格"),
            (Some("保留"), UNMATCHED),
            (Some("合格です"), UNMATCHED),
            (Some(ERROR_EXIT), UNMATCHED),
            (Some(UNMATCHED), UNMATCHED),
            (None, UNMATCHED),
        ] {
            with_tx(|tx| {
                let p = picture(tx);
                let startable = vec!["claude".to_string()];
                let unmet = check(tx.conn(), p.automation.id, Some(&startable), nothing_asked(), None).expect("check");
                assert!(
                    !unmet.iter().any(|u| matches!(u, Unmet::OpenExit { .. } | Unmet::UnwiredInput { .. })),
                    "{unmet:?}"
                );
                let run = launched(tx, &p.automation);
                let (left, report, _) = walk(tx, &p, &run, verdict);
                assert_eq!(left, leaves_by, "{verdict:?}");
                assert!(!report.is_empty());
            });
        }
        with_tx(|tx| {
            let p = picture(tx);
            automation::exit_add(tx, AutomationOwner::Action, p.action.id, Some("OK")).expect("a value");
            automation::action_save(tx, p.action.id).expect("save");
            let version = read::automation_action_version_latest(tx.conn(), p.action.id).expect("read").expect("v").version;
            automation::placement_version_set(tx, p.split.id, version).expect("onto it");
            automation::edge_add(tx, AutomationPictureOwner::Automation, p.split.id, Some("OK"), EdgeTarget::Done, None)
                .expect("ends");
            let run = launched(tx, &p.automation);
            assert_eq!(walk(tx, &p, &run, Some("ok")).0, UNMATCHED, "case is not folded");
        });
    }

    /// **A run leaves by the ways out of the version it was launched on** (`AMB-D-1219`): a way out renamed
    /// and another deleted under it, and saved, change nothing for it. The placement moved onto the new
    /// version keeps the line on the renamed way out and loses the one on the deleted one. Its placement
    /// points at a saved version, so the run reads nothing that may change under it (`automation_run::moving`).
    #[test]
    fn a_run_goes_by_the_ways_out_of_the_version_it_was_launched_on() {
        with_tx(|tx| {
            let p = picture(tx);
            let placed = read::automation_placement(tx.conn(), p.split.id).expect("read").expect("row");
            assert_eq!(placed.version, Some(2), "the newest saved version");
            let moving = crate::ops::automation_run::moving(tx.conn(), std::slice::from_ref(&placed)).expect("read");
            assert_eq!(moving, Some(vec![]));

            let run = launched(tx, &p.automation);
            let renamed = way(tx, p.action.id, "要修正");
            automation::exit_rename(tx, renamed, Some("直す")).expect("rename under the run");
            automation::exit_delete(tx, way(tx, p.action.id, "合格")).expect("delete under the run");
            let saved = automation::action_save(tx, p.action.id).expect("save under the run");
            assert_eq!(walk(tx, &p, &run, Some("要修正")).0, "要修正", "the version it was launched on");

            automation::placement_version_set(tx, p.split.id, saved.version).expect("onto the new version");
            let lines: Vec<i64> = read::automation_edges_of(tx.conn(), AutomationPictureOwner::Automation, p.automation.id)
                .expect("edges")
                .into_iter()
                .filter(|e| e.from_id == p.split.id)
                .map(|e| e.exit_id)
                .collect();
            assert!(lines.contains(&renamed), "the line on the renamed way out stays");
            assert_eq!(lines.len(), 2, "the deleted way out's line goes with it: {lines:?}");
        });
    }

    /// **A value with no line is let through the launch, and a run handed it stops there** — the round
    /// filed as a failure (`AMB-D-1234`).
    #[test]
    fn a_value_with_no_line_is_launched_and_a_run_handed_it_stops() {
        with_tx(|tx| {
            let p = picture(tx);
            automation::exit_add(tx, AutomationOwner::Action, p.action.id, Some("保留")).expect("a value");
            let saved = automation::action_save(tx, p.action.id).expect("save");
            automation::placement_version_set(tx, p.split.id, saved.version).expect("onto it");
            let startable = vec!["claude".to_string()];
            let unmet = check(tx.conn(), p.automation.id, Some(&startable), nothing_asked(), None).expect("check");
            assert!(!unmet.iter().any(|u| matches!(u, Unmet::OpenExit { .. })), "{unmet:?}");

            let run = launched(tx, &p.automation);
            let (left, _, next) = walk(tx, &p, &run, Some("保留"));
            assert_eq!(left, "保留");
            assert!(matches!(next, Next::Halted(_)), "nothing is drawn from it: {next:?}");
            let run = read::automation_run(tx.conn(), run.id).expect("read").expect("the run");
            assert_eq!(run.status, AutomationRunStatus::Failed);
            assert_eq!(run.stopped_reason, Some(AutomationStoppedReason::NoWayOn));
        });
    }
}
