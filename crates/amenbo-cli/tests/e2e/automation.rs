//! `automation …`, end to end: the building side of an automation — the library, the steps inside each
//! action, the ways out, what runs after each one, and what is handed along.
//!
//! Driven as a process because what is being read here is the **command surface**: which flags stand
//! for what, what a refusal says, and what each `add` hands back for the next command to take. The
//! writes themselves are core's, and tested there.

mod harness;

use harness::*;

use serde_json::Value;

/// The id a write handed back, as a string to pass to the next command.
fn id_of(v: &Value, key: &str) -> String {
    id_str(&v[key]["id"])
}

/// One library action holding one step, opened first — the unit an automation places. Answers the
/// action's id and the step's.
fn an_action(cli: &Cli, project: &str, name: &str, prompt: &str) -> (String, String) {
    let action = id_of(
        &cli.json(&["automation", "action-add", "--project", project, "--name", name, "--json"]),
        "automation_action",
    );
    let step = id_of(
        &cli.json(&[
            "automation", "step-add", &action, "--name", name, "--prompt", prompt, "--json",
        ]),
        "automation_step",
    );
    cli.json(&["automation", "action-entry-set", &action, "--step", &step, "--json"]);
    (action, step)
}

/// Put the built-in of `key` on an automation, as where the round of the role it was born with starts
/// (`AMB-D-1123`). Answers the placement.
fn a_start(cli: &Cli, automation: &str, key: &str) -> String {
    let placement = id_of(
        &cli.json(&["automation", "place-add", automation, "--builtin", key, "--json"]),
        "automation_placement",
    );
    let born = born_role(cli, automation);
    cli.json(&["automation", "role-update", &born, "--entry", &placement, "--json"]);
    placement
}

/// The role an automation was born with — the first of its roles.
fn born_role(cli: &Cli, automation: &str) -> String {
    let listed = cli.json(&["automation", "role-list", automation, "--json"]);
    id_str(&listed["roles"][0]["id"])
}

/// An automation with one action placed on it, after the built-in its role starts at — the shape most of
/// these tests start from. Answers the project it is in, the automation, the action and the placement
/// of the action. The project is named rather than left to the folder: the harness runs in a home
/// nothing has bound.
fn an_automation(cli: &Cli) -> (String, String, String, String) {
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(cli, &a, "take_task");
    let (action, _) = an_action(cli, &p, "one", "do it");
    let placement = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]),
        "automation_placement",
    );
    (p, a, action, placement)
}

/// The whole picture, built the way it is meant to be built: two actions in the library, an automation
/// they are placed on, a second way out of one of them, what happens after each, and a file handed
/// across. Each command is worth anything only if the next one takes what it handed back, so the run is
/// one test rather than seven.
#[test]
fn a_picture_is_built_from_the_ids_each_command_hands_back() {
    let cli = Cli::new();

    let p = cli.a_project();
    let (review_action, _) = an_action(&cli, &p, "Review", "review it");
    let (fix_action, _) = an_action(&cli, &p, "Fix", "fix it");
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "Review and fix", "--failures-to", "human", "--json"]), "automation");

    // The role it was born with starts its round at the built-in that takes a task (`AMB-D-1123`).
    let take = a_start(&cli, &a, "take_task");
    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(shown["roles"][0]["entry_placement_id"].to_string(), take);
    let review = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &review_action, "--json"]),
        "automation_placement",
    );
    let fix = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &fix_action, "--json"]),
        "automation_placement",
    );

    // The way out is declared on the action: a placement carries nothing of its own but the answers.
    let found = id_of(
        &cli.json(&["automation", "exit-add", "--action", &review_action, "--name", "something to fix", "--json"]),
        "automation_exit",
    );
    // What that way out hands on, and what the later action takes in.
    let hands_on = id_of(
        &cli.json(&["automation", "port-add", "--exit", &found, "--name", "report", "--kind", "file", "--json"]),
        "automation_port",
    );
    cli.json(&["automation", "port-add", "--action", &fix_action, "--name", "report", "--kind", "file", "--required", "--json"]);

    cli.json(&["automation", "edge-add", "--from", &format!("{take}:着手した"), "--to", &review, "--json"]);
    let onward = cli.json(&["automation", "edge-add", "--from", &format!("{review}:something to fix"), "--to", &fix, "--json"]);
    assert_eq!(onward["automation_edge"]["ends"].as_str(), Some("go"));
    assert_eq!(onward["automation_edge"]["to_id"], serde_json::json!(fix.parse::<i64>().unwrap()));
    let closes = cli.json(&["automation", "edge-add", "--from", &format!("{review}:"), "--done", "--json"]);
    assert_eq!(closes["automation_edge"]["ends"].as_str(), Some("done"));

    let wire = cli.json(&[
        "automation", "wire-add",
        "--from", &format!("{review}:something to fix"), "--from-port", "report",
        "--to", &fix, "--to-port", "report", "--json",
    ]);
    // The wire is written by the names a person types and keys the port rows they name (`AMB-D-961`).
    assert_eq!(wire["automation_wire"]["from_port_id"], serde_json::json!(hands_on.parse::<i64>().unwrap()));
    assert_eq!(wire["noop"], serde_json::json!(false), "{wire}");

    // Drawn again, it is the one wire already there, and the answer says nothing was added (`AMB-T-5660`).
    let again = cli.json(&[
        "automation", "wire-add",
        "--from", &format!("{review}:something to fix"), "--from-port", "report",
        "--to", &fix, "--to-port", "report", "--json",
    ]);
    assert_eq!(again["automation_wire"]["id"], wire["automation_wire"]["id"], "{again}");
    assert_eq!(again["noop"], serde_json::json!(true), "the same wire drawn again was said to be added: {again}");
}

/// What every step is told before its own prompt is Amenbo's own and the same on every automation
/// (`AMB-D-952`), so a definition carries no field for it and the door offers no way to write one.
#[test]
fn an_automation_carries_no_preamble_of_its_own() {
    let cli = Cli::new();

    let p = cli.a_project();
    let stood = cli.json(&["automation", "add", "--project", &p, "--name", "A", "--json"]);
    assert!(stood["automation"]["preamble"].is_null(), "{stood}");

    let (said, code) = cli.run_err(&["automation", "add", "--project", &p, "--name", "B", "--preamble", "mine"]);
    assert_ne!(code, 0, "--preamble is not a flag any more: {said}");
}

/// `--from` is one token, `<box>:<way out>`, because a way out is named against whichever of the box
/// and the action standing on it declares it — a name without its box names nothing. The colon with
/// nothing after it is the done way out every box is born with, and `*` the error one. What the edge keeps is the way
/// out's row (`AMB-D-961`), so two names give two keys.
#[test]
fn an_edge_names_its_way_out_on_the_box_it_leaves_from() {
    let cli = Cli::new();
    let (_, _, _, placement) = an_automation(&cli);

    let done = cli.json(&["automation", "edge-add", "--from", &format!("{placement}:"), "--halt", "--json"]);
    let done_exit = done["automation_edge"]["exit_id"].as_i64().expect("keyed");
    assert_eq!(done["automation_edge"]["ends"].as_str(), Some("halt"));

    let errored = cli.json(&["automation", "edge-add", "--from", &format!("{placement}:*"), "--done", "--json"]);
    let errored_exit = errored["automation_edge"]["exit_id"].as_i64().expect("keyed");
    assert_ne!(done_exit, errored_exit, "the done way out and the error one are two rows");

    // No colon at all reads as the done way out too — and that one already says what happens.
    let (again, code) = cli.run_err(&["automation", "edge-add", "--from", &placement, "--done", "--json"]);
    assert_ne!(code, 0, "the done way out already says what happens after it");
    assert!(again.contains("already says what happens"), "{again}");

    let (refused, code) = cli.run_err(&["automation", "edge-add", "--from", "not-a-box", "--done", "--json"]);
    assert_eq!(code, 2, "{refused}");
    assert!(refused.contains("<box>:<way out>"), "the refusal says how to write it: {refused}");
}

/// Both pictures are drawn with the same verb, and `--in-action` is what says which: an automation's
/// boxes are placements, an action's are the steps inside it.
#[test]
fn a_line_is_drawn_on_an_automation_or_inside_an_action() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, first) = an_action(&cli, &p, "Review", "review it");
    let second = id_of(
        &cli.json(&["automation", "step-add", &action, "--name", "again", "--prompt", "look again", "--json"]),
        "automation_step",
    );

    let inside = cli.json(&[
        "automation", "edge-add", "--in-action", "--from", &format!("{first}:"), "--to", &second,
        "--json",
    ]);
    assert_eq!(inside["automation_edge"]["owner_kind"].as_str(), Some("action"));
    assert_eq!(inside["automation_edge"]["owner_id"], serde_json::json!(action.parse::<i64>().unwrap()));

    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let placement = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]),
        "automation_placement",
    );
    let outside = cli.json(&["automation", "edge-add", "--from", &format!("{placement}:"), "--done", "--json"]);
    assert_eq!(outside["automation_edge"]["owner_kind"].as_str(), Some("automation"));
    assert_eq!(outside["automation_edge"]["owner_id"], serde_json::json!(a.parse::<i64>().unwrap()));
}

/// Inside an action, a step's way out can leave the action by one the action declares (`--exit-to`,
/// bare for its done one), and `0` on a wire is the action itself: what it takes in is handed to a
/// step, and what a step hands on fills the way out of the action it returns to. Driven as the AI in its
/// bound project, since the boundary is no step and must not be read as one outside its reach.
#[test]
fn inside_an_action_a_step_returns_to_the_action_and_wires_reach_the_action_itself() {
    let cli = Cli::new();
    cli.run(&["init", "--name", "tester"]);
    let p = cli.bound_project();
    let ai = |args: &[&str]| {
        let mut with = args.to_vec();
        with.extend(["--actor", "ai", "--json"]);
        cli.json(&with)
    };
    let action = id_of(&ai(&["automation", "action-add", "--project", &p, "--name", "Review"]), "automation_action");
    let step = id_of(
        &ai(&["automation", "step-add", &action, "--name", "check", "--prompt", "check it"]),
        "automation_step",
    );
    let step_exit = id_of(&ai(&["automation", "exit-add", "--step", &step, "--name", "approved"]), "automation_exit");
    let action_exit = id_of(&ai(&["automation", "exit-add", "--action", &action, "--name", "approved"]), "automation_exit");
    ai(&["automation", "port-add", "--action", &action, "--name", "task", "--kind", "value"]);
    ai(&["automation", "port-add", "--step", &step, "--name", "task", "--kind", "value"]);
    ai(&["automation", "port-add", "--exit", &step_exit, "--name", "report", "--kind", "file"]);
    ai(&["automation", "port-add", "--exit", &action_exit, "--name", "report", "--kind", "file"]);

    let named = ai(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:approved"), "--exit-to", "approved"]);
    assert_eq!(named["automation_edge"]["ends"].as_str(), Some("exit"));
    assert_eq!(named["automation_edge"]["exit_to_id"].as_i64(), action_exit.parse().ok());
    assert_eq!(named["automation_edge"]["max_times"], Value::Null, "leaving the action counts nothing");

    let bare = ai(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to"]);
    assert_eq!(bare["automation_edge"]["ends"].as_str(), Some("exit"));
    let done = bare["automation_edge"]["exit_to_id"].as_i64().expect("keyed");
    assert_ne!(Some(done), action_exit.parse().ok(), "bare is the action's done way out");
    let edge = id_of(&bare, "automation_edge");
    let moved = ai(&["automation", "edge-update", &edge, "--exit-to", "approved"]);
    assert_eq!(moved["automation_edge"]["exit_to_id"].as_i64(), action_exit.parse().ok());

    let into = ai(&[
        "automation", "wire-add", "--in-action", "--from", "0", "--from-port", "task", "--to", &step,
        "--to-port", "task",
    ]);
    assert_eq!(into["automation_wire"]["from_id"], serde_json::json!(0));
    let out = ai(&[
        "automation", "wire-add", "--in-action", "--from", &format!("{step}:approved"), "--from-port",
        "report", "--to", "0", "--to-port", "report",
    ]);
    assert_eq!(out["automation_wire"]["to_id"], serde_json::json!(0));

    let (refused, code) = cli.run_err(&[
        "automation", "edge-add", "--in-action", "--from", &format!("{step}:*"), "--exit-to", "--done",
    ]);
    assert_eq!(code, 2, "one edge says one thing: {refused}");
}

/// The cap guards a loop that never converges, and a caller who never thought about it is the one that
/// loop happens to — so an edge into a box carries it unless somebody takes it off. An edge that
/// closes or stops the run is taken once and carries none at all.
#[test]
fn an_edge_into_a_box_is_capped_unless_the_cap_is_taken_off() {
    let cli = Cli::new();
    let (p, a, _, one) = an_automation(&cli);
    let (other, _) = an_action(&cli, &p, "two", "again");
    let two = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &other, "--json"]),
        "automation_placement",
    );

    let capped = cli.json(&["automation", "edge-add", "--from", &format!("{one}:"), "--to", &two, "--json"]);
    assert_eq!(capped["automation_edge"]["max_times"], serde_json::json!(10));

    let open = cli.json(&["automation", "edge-add", "--from", &format!("{two}:"), "--to", &one, "--no-max", "--json"]);
    assert_eq!(open["automation_edge"]["max_times"], Value::Null);

    let edge = id_of(&open, "automation_edge");
    let again = cli.json(&["automation", "edge-update", &edge, "--max-times", "3", "--json"]);
    assert_eq!(again["automation_edge"]["max_times"], serde_json::json!(3));

    let closes = cli.json(&["automation", "edge-add", "--from", &format!("{one}:*"), "--done", "--json"]);
    assert_eq!(closes["automation_edge"]["max_times"], Value::Null, "an edge that closes the run counts nothing");
}

/// A task filter is written in parts, never as one string: the same option twice is any-of and two
/// different options are both. What the parts build is read as the filter it will be run as, so a value
/// nothing accepts is refused while the person who wrote it is still here.
#[test]
fn a_task_filter_is_answered_in_parts_and_read_before_it_is_written() {
    let cli = Cli::new();
    let (_, _, action, placement) = an_automation(&cli);
    cli.json(&["automation", "cfg-add", "--action", &action, "--name", "queue", "--kind", "taskfilter", "--json"]);

    let set = cli.json(&[
        "automation", "cfg-set", &placement, "--name", "queue",
        "--status", "todo", "--status", "in_progress", "--priority", "high", "--json",
    ]);
    let written: Value = serde_json::from_str(set["automation_cfg"]["value"].as_str().unwrap()).unwrap();
    assert_eq!(written["status"], serde_json::json!(["todo", "in_progress"]));
    assert_eq!(written["priority"], serde_json::json!(["high"]));

    let (refused, code) = cli.run_err(&["automation", "cfg-set", &placement, "--name", "queue", "--status", "sideways", "--json"]);
    assert_ne!(code, 0, "a status nothing accepts is refused here: {refused}");
}

/// A task filter's order rides beside its parts, in the keys `task list --sort` takes. A key the list
/// has no order for is refused before it is written, and so is an order with no parts to put in it.
#[test]
fn a_task_filter_names_the_order_its_tasks_are_taken_in() {
    let cli = Cli::new();
    let (_, _, action, placement) = an_automation(&cli);
    cli.json(&["automation", "cfg-add", "--action", &action, "--name", "queue", "--kind", "taskfilter", "--json"]);

    let set = cli.json(&[
        "automation", "cfg-set", &placement, "--name", "queue", "--status", "todo", "--sort", "-due", "--json",
    ]);
    let written: Value = serde_json::from_str(set["automation_cfg"]["value"].as_str().unwrap()).unwrap();
    assert_eq!(written["status"], serde_json::json!(["todo"]));
    assert_eq!(written["sort"], serde_json::json!("-due"));

    let (unknown, code) = cli.run_err(&[
        "automation", "cfg-set", &placement, "--name", "queue", "--status", "todo", "--sort", "sideways", "--json",
    ]);
    assert_eq!(code, 2, "an order `task list` does not have is refused: {unknown}");

    let (alone, code) = cli.run_err(&["automation", "cfg-set", &placement, "--name", "queue", "--sort", "due", "--json"]);
    assert_eq!(code, 2, "an order with no parts narrows nothing: {alone}");
}

/// A setting takes one answer, in the shape its kind takes. Two shapes at once is a caller who has not
/// decided which setting they are answering; none at all is one who said nothing.
#[test]
fn a_setting_takes_one_answer_or_none_at_all() {
    let cli = Cli::new();
    let (_, _, action, placement) = an_automation(&cli);
    cli.json(&["automation", "cfg-add", "--action", &action, "--name", "depth", "--kind", "text", "--json"]);

    let (both, code) = cli.run_err(&["automation", "cfg-set", &placement, "--name", "depth", "--text", "deep", "--number", "3", "--json"]);
    assert_eq!(code, 2, "{both}");

    let (silent, code) = cli.run_err(&["automation", "cfg-set", &placement, "--name", "depth", "--json"]);
    assert_eq!(code, 2, "{silent}");

    cli.json(&["automation", "cfg-set", &placement, "--name", "depth", "--text", "deep", "--json"]);
    let cleared = cli.json(&["automation", "cfg-set", &placement, "--name", "depth", "--clear", "--json"]);
    assert_eq!(cleared["automation_cfg"]["value"], Value::Null);
}

/// **An answer in another kind's shape is refused when it is written** (`AMB-T-5648`): a task filter
/// answered with a choice was read as no narrowing, and the run took a person's task. So is a choice
/// that is not listed, a number below zero, and a choice list that is not one.
#[test]
fn an_answer_in_another_kinds_shape_is_refused() {
    let cli = Cli::new();
    let (_, _, action, placement) = an_automation(&cli);
    cli.json(&["automation", "cfg-add", "--action", &action, "--name", "queue", "--kind", "taskfilter", "--json"]);
    cli.json(&["automation", "cfg-add", "--action", &action, "--name", "wait", "--kind", "number", "--json"]);
    cli.json(&[
        "automation", "cfg-add", "--action", &action, "--name", "which", "--kind", "choice",
        "--options", r#"["a","b"]"#, "--json",
    ]);

    for wrong in [
        vec!["--name", "queue", "--choice", "x"],
        vec!["--name", "wait", "--number=-5"],
        vec!["--name", "which", "--choice", "c"],
    ] {
        let mut args = vec!["automation", "cfg-set", placement.as_str()];
        args.extend(wrong.iter().copied());
        args.push("--json");
        let (refused, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{wrong:?} is refused: {refused}");
    }
    cli.json(&["automation", "cfg-set", &placement, "--name", "which", "--choice", "b", "--json"]);

    for broken in ["notjson", "[]", r#"["a","a"]"#] {
        let (refused, code) = cli.run_err(&[
            "automation", "cfg-add", "--action", &action, "--name", "other", "--kind", "choice",
            "--options", broken, "--json",
        ]);
        assert_ne!(code, 0, "{broken} is not a list of choices: {refused}");
    }
}

/// The direction is never asked for: an input belongs to the step or the action that reads it, an
/// output to the way out that produced it. Naming none of the three is the one mistake the flags leave
/// open, and it is refused with the three to pick from.
#[test]
fn a_port_takes_its_direction_from_what_it_hangs_off() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (_, step) = an_action(&cli, &p, "one", "do it");
    let exit = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]),
        "automation_exit",
    );

    let takes = cli.json(&["automation", "port-add", "--step", &step, "--name", "in", "--kind", "value", "--json"]);
    assert_eq!(takes["automation_port"]["direction"].as_str(), Some("in"));

    let hands = cli.json(&["automation", "port-add", "--exit", &exit, "--name", "out", "--kind", "file", "--json"]);
    assert_eq!(hands["automation_port"]["direction"].as_str(), Some("out"));

    let (refused, code) = cli.run_err(&["automation", "port-add", "--name", "x", "--kind", "value", "--json"]);
    assert_eq!(code, 2, "{refused}");
    assert!(refused.contains("--step"), "the refusal names the three: {refused}");
}

/// **A way out does not hand on the task the run works** — only a built-in takes it, so the refusal
/// points at the two that do. Reading that task is an input, and that is still declared.
#[test]
fn a_way_out_is_refused_the_task_the_run_works() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (_, step) = an_action(&cli, &p, "one", "do it");
    let exit = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]),
        "automation_exit",
    );

    let (refused, code) =
        cli.run_err(&["automation", "port-add", "--exit", &exit, "--name", "task", "--kind", "task_take", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("take_task") && refused.contains("make_task"), "{refused}");

    let reads = cli.json(&["automation", "port-add", "--step", &step, "--name", "task", "--kind", "task_take", "--json"]);
    assert_eq!(reads["automation_port"]["direction"].as_str(), Some("in"));
}

/// Deleting an automation takes every placement, edge and wire with it, so it is confirmed like every
/// other destructive command — and `--json` has nobody to ask.
#[test]
fn deleting_an_automation_is_confirmed() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let (refused, code) = cli.run_err(&["automation", "rm", &a, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("confirmation"), "{refused}");

    let gone = cli.json(&["automation", "rm", &a, "--yes", "--json"]);
    assert_eq!(gone["automation"]["deleted"], serde_json::json!(true));
    assert_eq!(gone["automation"]["runs"], serde_json::json!(0), "{gone}");
    assert_eq!(gone["automation"]["rounds"], serde_json::json!(0), "{gone}");
}

/// **An automation a run was launched from is deleted only once archived** (`AMB-D-1143`): before that
/// the refusal points at archiving and then `rm`, and after it a launch that has not ended still holds
/// it back — the confirmation it would have asked for names the runs and rounds that would go.
#[test]
fn an_automation_with_runs_is_deleted_only_once_archived_and_nothing_is_at_work() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let run = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    cli.json(&["automation", "cancel", &run, "--force", "--json"]);

    let (refused, code) = cli.run_err(&["automation", "rm", &a, "--yes", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("invalid_automation_has_runs"), "{refused}");
    assert!(refused.contains("automation rm"), "the hint names deleting it after archiving: {refused}");

    let (asked, code) = cli.run_err(&["automation", "rm", &a, "--json"]);
    assert_ne!(code, 0, "{asked}");
    assert!(asked.contains("with its 1 run(s)"), "{asked}");

    cli.json(&["automation", "update", &a, "--archived", "true", "--json"]);
    let (refused, code) = cli.run_err(&["automation", "rm", &a, "--yes", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("has not ended"), "{refused}");
}

/// **The last role is not taken out, and the refusal names the ways round it** (`AMB-D-1143`): rewrite
/// the role with `role-update`, or archive the automation and delete it with `automation rm`.
#[test]
fn taking_out_the_last_role_is_refused_with_the_ways_round_it() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);
    let born = id_str(&cli.json(&["automation", "role-list", &a, "--json"])["roles"][0]["id"]);

    let (refused, code) = cli.run_err(&["automation", "role-rm", &born, "--yes", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("invalid_automation_role_last"), "{refused}");
    assert!(refused.contains("automation role-update"), "the hint names rewriting the role: {refused}");
    assert!(refused.contains("--archived true") && refused.contains("automation rm"), "and archiving, then deleting: {refused}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(1), "the role stays: {listed}");
}

/// A run is reached from a record already in hand — the task it worked, or the automation it came
/// from. Naming neither is the one mistake the flags leave open, and it is refused with both roads
/// rather than with a listing of every run there has ever been.
#[test]
fn a_run_is_reached_from_a_task_or_from_an_automation_and_never_listed_whole() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let (refused, code) = cli.run_err(&["automation", "run-list", "--json"]);
    assert_eq!(code, 2, "{refused}");
    assert!(refused.contains("--task"), "the refusal names both roads: {refused}");
    assert!(refused.contains("--automation"), "{refused}");

    let none = cli.json(&["automation", "run-list", "--automation", &a, "--json"]);
    assert_eq!(none["count"], serde_json::json!(0));
    assert_eq!(none["about"].as_str(), Some(format!("automation {a}").as_str()));
}

/// The task side of the same road: a task nothing has run reads as none, rather than as an error.
#[test]
fn a_task_no_run_has_worked_reads_as_none() {
    let cli = Cli::new();
    let p = cli.a_project();
    let task = id_str(&cli.json(&["task", "add", "--project", &p, "--title", "T", "--json"])["task"]["id"]);

    let none = cli.json(&["automation", "run-list", "--task", &task_ref(&task), "--json"]);
    assert_eq!(none["count"], serde_json::json!(0));
    assert_eq!(none["about"].as_str(), Some(task_ref(&task).as_str()));
}

/// A run that was never launched is not found, said as a refusal rather than as an empty account.
#[test]
fn a_run_that_does_not_exist_is_said_to_be_missing() {
    let cli = Cli::new();
    let (refused, code) = cli.run_err(&["automation", "run-show", "404", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("404"), "{refused}");
}

// ───────────────────────────── reading one back ─────────────────────────────

/// The whole definition comes back off one command, with each placement's declarations resolved to the
/// action standing on it. Building it and reading it back is one test: what `show` is for is saying
/// what the `add`s just built, so anything asserted against a hand-written fixture would pass while the
/// two sides disagreed.
#[test]
fn a_definition_is_read_back_whole_with_each_placement_resolved() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (review_action, _) = an_action(&cli, &p, "Review", "review it");
    let (fix_action, _) = an_action(&cli, &p, "Fix", "fix it");
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "Review and fix", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let review = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &review_action, "--json"]),
        "automation_placement",
    );
    let fix = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &fix_action, "--json"]),
        "automation_placement",
    );
    let found = id_of(
        &cli.json(&["automation", "exit-add", "--action", &review_action, "--name", "something to fix", "--json"]),
        "automation_exit",
    );
    cli.json(&["automation", "port-add", "--exit", &found, "--name", "report", "--kind", "file", "--json"]);
    cli.json(&["automation", "port-add", "--action", &fix_action, "--name", "report", "--kind", "file", "--required", "--json"]);
    cli.json(&["automation", "cfg-add", "--action", &review_action, "--name", "depth", "--kind", "number", "--json"]);
    cli.json(&["automation", "cfg-set", &review, "--name", "depth", "--number", "3", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{review}:something to fix"), "--to", &fix, "--json"]);
    cli.json(&["automation", "wire-add", "--from", &format!("{review}:something to fix"), "--from-port", "report", "--to", &fix, "--to-port", "report", "--json"]);

    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(shown["automation"]["name"].as_str(), Some("Review and fix"));
    assert_eq!(shown["placements"].as_array().map(|s| s.len()), Some(3), "the entry and the two");

    // The ways out a spot can be left by are the action's — resolved here rather than left for the
    // reader to go and look up.
    let first = &shown["placements"][1];
    assert_eq!(first["action"]["name"].as_str(), Some("Review"));
    // Every declarer is born carrying the done way out and the error one, so the one built here
    // is found by name rather than by where it sits.
    let found = first["exits"]
        .as_array()
        .expect("the ways out")
        .iter()
        .find(|x| x["exit"]["name"].as_str() == Some("something to fix"))
        .expect("the way out declared on the action");
    assert_eq!(found["outputs"][0]["name"].as_str(), Some("report"));
    // An action declares and the placement answers, and the two rows come back as one.
    assert_eq!(first["settings"][0]["name"].as_str(), Some("depth"));
    assert_eq!(first["settings"][0]["value"].as_str(), Some("3"));

    assert_eq!(shown["placements"][2]["inputs"][0]["name"].as_str(), Some("report"));
    assert_eq!(shown["edges"][0]["to_id"], serde_json::json!(fix.parse::<i64>().unwrap()));
    assert_eq!(shown["wires"][0]["to_port_id"], shown["placements"][2]["inputs"][0]["id"]);

    // And the prompts are inside the action, which is the picture `action show` reads.
    let inside = cli.json(&["automation", "action-show", &review_action, "--json"]);
    assert_eq!(inside["steps"].as_array().map(|s| s.len()), Some(1));
    assert_eq!(inside["steps"][0]["step"]["prompt"].as_str(), Some("review it"));
}

/// The listing counts what is placed and keeps an archived automation on it: archiving puts one out of
/// the way rather than removing it, and a listing that hid them would leave an id nothing explains.
#[test]
fn the_listing_counts_the_placements_and_keeps_an_archived_one() {
    let cli = Cli::new();
    let (p, a, _, _) = an_automation(&cli);

    let listed = cli.json(&["automation", "list", "--project", &p, "--json"]);
    assert_eq!(listed["count"], serde_json::json!(1));
    assert_eq!(listed["automations"][0]["placements"], serde_json::json!(2), "the entry and the action");
    assert_eq!(listed["automations"][0]["automation"]["archived"], serde_json::json!(false));

    cli.json(&["automation", "update", &a, "--archived", "true", "--json"]);
    let after = cli.json(&["automation", "list", "--project", &p, "--json"]);
    assert_eq!(after["count"], serde_json::json!(1));
    assert_eq!(after["automations"][0]["automation"]["archived"], serde_json::json!(true));
}

/// How many are in a role is 1 until it is said, and an update that leaves it out keeps it. It runs
/// from 1 to the cap: zero and anything past the cap are refused, and the role is left as it was.
#[test]
fn a_role_holds_one_to_the_cap() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let added = cli.json(&["automation", "role-add", &a, "--name", "Alice", "--json"]);
    let role = id_of(&added, "automation_role");
    assert_eq!(added["automation_role"]["headcount"], serde_json::json!(1), "one by default: {added}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("role {role}  Alice  1 in it")), "{text}");

    let set = cli.json(&["automation", "role-update", &role, "--headcount", "2", "--json"]);
    assert_eq!(set["automation_role"]["headcount"], serde_json::json!(2), "{set}");
    let kept = cli.json(&["automation", "role-update", &role, "--name", "Bob", "--json"]);
    assert_eq!(kept["automation_role"]["headcount"], serde_json::json!(2), "{kept}");

    let cap = amenbo_core::model::MAX_ROLE_HEADCOUNT;
    let capped = cli.json(&["automation", "role-update", &role, "--headcount", &cap.to_string(), "--json"]);
    assert_eq!(capped["automation_role"]["headcount"], serde_json::json!(cap), "{capped}");

    let (_, code) = cli.run_err(&["automation", "role-update", &role, "--headcount", "0"]);
    assert_ne!(code, 0, "zero is refused");
    let (_, code) = cli.run_err(&["automation", "role-update", &role, "--headcount", &(cap + 1).to_string()]);
    assert_ne!(code, 0, "past the cap is refused");
    let (_, code) = cli.run_err(&["automation", "role-add", &a, "--name", "Carol", "--headcount", "0"]);
    assert_ne!(code, 0, "a role is not born with zero");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(2), "the one it was born with, and Bob: {listed}");
    assert_eq!(listed["roles"][1]["headcount"], serde_json::json!(cap), "a refused update changes nothing: {listed}");
}

/// **The roles are ranked from the command line** (`AMB-D-1267`): `update --priority on` ranks them in
/// the order they are defined in, `--priority-order` ranks them as it names them — every role once, or it
/// is refused with nothing written — and `role-update --priority` moves one, up to how many roles there
/// are. `role-list` keeps the order they are defined in (`AMB-D-1266`) and says each one's place, and
/// `--priority off` stops ranking them without losing the ranking.
#[test]
fn the_roles_are_ranked_with_update_and_role_update() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);
    let born = id_str(&cli.json(&["automation", "role-list", &a, "--json"])["roles"][0]["id"]);
    let bob = id_of(&cli.json(&["automation", "role-add", &a, "--name", "Bob", "--json"]), "automation_role");
    let carol = id_of(&cli.json(&["automation", "role-add", &a, "--name", "Carol", "--json"]), "automation_role");
    let priorities = |listed: &serde_json::Value| -> Vec<(String, Option<u64>)> {
        listed["roles"].as_array().unwrap().iter().map(|r| (id_str(&r["id"]), r["priority"].as_u64())).collect()
    };

    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["prioritized"], serde_json::json!(false), "off by default: {listed}");
    let (text, _) = cli.run(&["automation", "role-list", &a]);
    assert!(text.contains("3 role(s) — automation") && text.contains("not ranked"), "{text}");
    assert!(!text.contains(&format!("{bob}  Bob  #")), "{text}");

    let on = cli.json(&["automation", "update", &a, "--priority", "on", "--json"]);
    assert_eq!(on["automation"]["prioritized"], serde_json::json!(true), "{on}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["prioritized"], serde_json::json!(true), "{listed}");
    assert_eq!(
        priorities(&listed),
        vec![(born.clone(), Some(1)), (bob.clone(), Some(2)), (carol.clone(), Some(3))],
        "ranked in the order they are defined in: {listed}"
    );
    let (text, _) = cli.run(&["automation", "role-list", &a]);
    assert!(text.contains("  ranked"), "{text}");
    assert!(text.contains(&format!("{bob}  Bob  #2  1 in it")), "{text}");

    let order = format!("{carol},{born},{bob}");
    let ordered = cli.json(&["automation", "update", &a, "--priority-order", &order, "--json"]);
    assert_eq!(ordered["automation"]["prioritized"], serde_json::json!(true), "left as it was: {ordered}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(
        priorities(&listed),
        vec![(born.clone(), Some(2)), (bob.clone(), Some(3)), (carol.clone(), Some(1))],
        "listed in the order they are defined in, ranked as named: {listed}"
    );

    for refused_order in [format!("{carol},{born}"), format!("{carol},{born},{bob},{bob}"), format!("{carol},{carol},{bob}")] {
        let (refused, code) = cli.run_err(&["automation", "update", &a, "--priority-order", &refused_order, "--name", "Renamed", "--json"]);
        assert_ne!(code, 0, "{refused_order}: {refused}");
        assert!(refused.contains("invalid"), "{refused}");
    }
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(priorities(&listed)[2], (carol.clone(), Some(1)), "a refusal changes nothing: {listed}");
    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_ne!(shown["automation"]["name"], serde_json::json!("Renamed"), "nor the rest of it: {shown}");

    let moved = cli.json(&["automation", "role-update", &bob, "--priority", "1", "--json"]);
    assert_eq!(moved["automation_role"]["priority"].as_u64(), Some(1), "{moved}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(
        priorities(&listed),
        vec![(born.clone(), Some(3)), (bob.clone(), Some(1)), (carol.clone(), Some(2))],
        "the roles between each move one place: {listed}"
    );
    let both = cli.json(&["automation", "role-update", &bob, "--name", "Bobby", "--priority", "2", "--json"]);
    assert_eq!(both["automation_role"]["name"], serde_json::json!("Bobby"), "{both}");
    assert_eq!(both["automation_role"]["priority"].as_u64(), Some(2), "{both}");
    for past in ["0", "4"] {
        let (refused, code) = cli.run_err(&["automation", "role-update", &bob, "--priority", past, "--name", "Bob", "--json"]);
        assert_ne!(code, 0, "{past}: {refused}");
        assert!(refused.contains("invalid"), "{refused}");
    }
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["roles"][1]["name"], serde_json::json!("Bobby"), "a refusal changes nothing: {listed}");
    assert_eq!(priorities(&listed)[1], (bob.clone(), Some(2)), "{listed}");

    let off = cli.json(&["automation", "update", &a, "--priority", "off", "--json"]);
    assert_eq!(off["automation"]["prioritized"], serde_json::json!(false), "{off}");
    let (text, _) = cli.run(&["automation", "role-list", &a]);
    assert!(text.contains("not ranked"), "{text}");
    assert!(!text.contains(&format!("{bob}  Bobby  #")), "no place is shown while they are not ranked: {text}");
    let on = cli.json(&["automation", "update", &a, "--priority", "on", "--json"]);
    assert_eq!(on["automation"]["prioritized"], serde_json::json!(true), "{on}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(priorities(&listed)[1], (bob, Some(2)), "turned on again, the ranking it left: {listed}");

    let (refused, code) = cli.run_err(&["automation", "update", &a, "--priority", "maybe", "--json"]);
    assert_ne!(code, 0, "only on and off: {refused}");
}

/// `automation stop` stops an automation, `show` says so, and `--off` lets it start new rounds again.
#[test]
fn an_automation_is_stopped_and_started_again() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let stopped = cli.json(&["automation", "stop", &a, "--json"]);
    assert_eq!(stopped["automation"]["stopped"], serde_json::json!(true), "{stopped}");
    assert_eq!(stopped["automation"]["paused_runs"], serde_json::json!([]), "no run was waiting: {stopped}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("  stopped"), "{text}");

    let again = cli.json(&["automation", "stop", &a, "--off", "--json"]);
    assert_eq!(again["automation"]["stopped"], serde_json::json!(false), "{again}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(!text.contains("  stopped"), "{text}");
}

/// `automation trigger` adds a trigger — every so many minutes, whenever no run is under way, whenever
/// few enough tasks match a filter, or whenever a program says so, the last two laid on the others too
/// — and `show` says, for each one, what it files and when it is next asked. A wait under a minute, a
/// trigger with no title or no when, `--every` beside `--when-idle`, a filter with no count or a count
/// of 0, a filter that does not read or names a project, a program not named by its full path, a
/// script's argument or timeout with no program, and a timeout out of range are refused. The task may be
/// read from a file or written by a program instead of `--title`; either beside `--title` or the other,
/// a path that is not a full one, and a task script's argument or timeout with no program are refused.
#[test]
fn triggers_are_added_and_shown() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let set = cli.json(&["automation", "trigger", &a, "--every", "60", "--title", "Look over the inbox", "--notes", "what to do", "--json"]);
    let trigger = &set["automation_trigger"];
    assert_eq!(trigger["when"], serde_json::json!({ "kind": "every", "minutes": 60 }), "{set}");
    assert_eq!(
        trigger["task"],
        serde_json::json!({ "kind": "fixed", "title": "Look over the inbox", "notes": "what to do" }),
        "{set}"
    );
    assert!(trigger["next_at"].is_string(), "{set}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("every 60 minute(s), filing \"Look over the inbox\""), "{text}");

    let idle = cli.json(&["automation", "trigger", &a, "--when-idle", "--title", "Look over the inbox", "--json"]);
    assert_eq!(idle["automation_trigger"]["when"], serde_json::json!({ "kind": "idle" }), "{idle}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("whenever no seat of its role is taken, filing \"Look over the inbox\" — not before"), "{text}");

    let counted = cli.json(&[
        "automation", "trigger", &a, "--when-idle", "--if-tasks", "status:todo", "--fewer-than", "3", "--title", "Look over the inbox", "--json",
    ]);
    let trigger = &counted["automation_trigger"];
    assert_eq!(trigger["when"], serde_json::json!({ "kind": "idle" }), "{counted}");
    assert_eq!(trigger["condition"], serde_json::json!({ "filter": "status:todo", "below": 3 }), "{counted}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("whenever no seat of its role is taken while fewer than 3 task(s) match \"status:todo\""), "{text}");

    let alone = cli.json(&["automation", "trigger", &a, "--if-tasks", "status:todo", "--fewer-than", "1", "--title", "x", "--json"]);
    assert_eq!(alone["automation_trigger"]["when"], serde_json::json!({ "kind": "tasks" }), "{alone}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("whenever fewer than 1 task(s) match \"status:todo\", filing \"x\" — not before"), "{text}");

    // A program is registered by its full path, and Windows only counts a path with its drive as one.
    let program = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/bin/echo" };
    let asked = cli.json(&[
        "automation", "trigger", &a, "--if-script", program, "--script-arg", "--quiet", "--script-timeout-minutes", "5",
        "--title", "x", "--json",
    ]);
    let trigger = &asked["automation_trigger"];
    assert_eq!(trigger["when"], serde_json::json!({ "kind": "script" }), "{asked}");
    assert_eq!(
        trigger["script"],
        serde_json::json!({ "program": program, "args": ["--quiet"], "timeout_minutes": 5 }),
        "{asked}"
    );
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("whenever \"{program}\" says so, filing \"x\" — not before")), "{text}");

    let both = cli.json(&[
        "automation", "trigger", &a, "--every", "60", "--if-tasks", "status:todo", "--fewer-than", "3", "--if-script", program,
        "--title", "x", "--json",
    ]);
    assert_eq!(both["automation_trigger"]["script"]["timeout_minutes"], serde_json::json!(30), "{both}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(
        text.contains(&format!("every 60 minute(s) while fewer than 3 task(s) match \"status:todo\" and \"{program}\" says so")),
        "{text}"
    );

    let file = if cfg!(windows) { r"C:\amenbo\task.md" } else { "/tmp/amenbo/task.md" };
    let read = cli.json(&["automation", "trigger", &a, "--every", "60", "--task-from-file", file, "--json"]);
    assert_eq!(read["automation_trigger"]["task"], serde_json::json!({ "kind": "file", "path": file }), "{read}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("every 60 minute(s), filing the task \"{file}\" says")), "{text}");

    let written = cli.json(&[
        "automation", "trigger", &a, "--when-idle", "--task-from-script", program, "--task-script-arg", "--quiet",
        "--task-script-timeout-minutes", "5", "--json",
    ]);
    assert_eq!(
        written["automation_trigger"]["task"],
        serde_json::json!({ "kind": "script", "script": { "program": program, "args": ["--quiet"], "timeout_minutes": 5 } }),
        "{written}"
    );
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("filing the task \"{program}\" writes")), "{text}");

    for wrong in [
        vec!["automation", "trigger", a.as_str(), "--every", "0", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5"],
        vec!["automation", "trigger", a.as_str(), "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--when-idle", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-tasks", "status:todo", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--fewer-than", "3", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-tasks", "status:todo", "--fewer-than", "0", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-tasks", "status:nope", "--fewer-than", "3", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-tasks", "project:1", "--fewer-than", "3", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-script", "judge", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--script-arg", "a", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--script-timeout-minutes", "5", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-script", program, "--script-timeout-minutes", "0", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--if-script", program, "--script-timeout-minutes", "361", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--title", "x", "--task-from-file", file],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--notes", "y", "--task-from-script", program],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-from-file", file, "--task-from-script", program],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-from-file", "task.md"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-from-script", "write-task"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-script-arg", "a", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-script-timeout-minutes", "5", "--title", "x"],
        vec!["automation", "trigger", a.as_str(), "--every", "5", "--task-from-script", program, "--task-script-timeout-minutes", "0"],
    ] {
        let (_, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused");
    }

    let shown = cli.json(&["automation", "show", &a, "--json"]);
    let triggers = shown["automation"]["triggers"].as_array().cloned().unwrap_or_default();
    assert_eq!(triggers.len(), 8, "each one is added after the others: {shown}");
}

/// **One trigger is picked out by its id**: `--trigger` with a when and a task writes that one afresh,
/// `--off` and `--on` switch it, and `--rm` takes it away, the others left as they were. `show` lists
/// every trigger with its id, whether it is on, when it is next asked (none, while off) and when it last
/// filed a task. `--rm`, `--on` and `--off` with no `--trigger`, beside the automation, beside each other
/// or beside a part of a trigger, and `--trigger` beside the automation, are refused, as is an id no
/// trigger has.
#[test]
fn one_trigger_is_rewritten_switched_and_taken_away_by_its_id() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);

    let first = cli.json(&["automation", "trigger", &a, "--every", "60", "--name", "Inbox", "--title", "Look over the inbox", "--json"]);
    let one = id_of(&first, "automation_trigger");
    assert_eq!(first["automation_trigger"]["enabled"], serde_json::json!(true), "a trigger is added on: {first}");
    assert_eq!(id_str(&first["automation_trigger"]["automation_id"]), a, "{first}");
    let second = cli.json(&["automation", "trigger", &a, "--when-idle", "--name", "Check", "--title", "Check daily", "--json"]);
    let two = id_of(&second, "automation_trigger");
    assert_ne!(one, two, "{second}");

    let (text, _) = cli.run(&["automation", "show", &a]);
    let first_line = format!("trigger {one} on: starts a run on its own as \"Inbox\" every 60 minute(s), filing \"Look over the inbox\" — next at");
    let second_line = format!("trigger {two} on: starts a run on its own as \"Check\" whenever no seat of its role is taken, filing \"Check daily\" — not before");
    let (at_first, at_second) = (text.find(&first_line), text.find(&second_line));
    assert!(at_first.is_some() && at_second.is_some(), "both are listed: {text}");
    assert!(at_first < at_second, "in the order they were added: {text}");
    assert_eq!(text.matches("; has filed none yet").count(), 2, "neither has filed a task: {text}");

    let rewritten = cli.json(&["automation", "trigger", "--trigger", &one, "--every", "30", "--title", "Look again", "--json"]);
    let t = &rewritten["automation_trigger"];
    assert_eq!(id_str(&t["id"]), one, "it keeps its id: {rewritten}");
    assert_eq!(t["when"], serde_json::json!({ "kind": "every", "minutes": 30 }), "{rewritten}");
    assert_eq!(t["name"].as_str(), Some(""), "written afresh, the name left out is blank: {rewritten}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("trigger {one} on: starts a run on its own every 30 minute(s), filing \"Look again\"")), "{text}");
    assert!(text.contains(&second_line), "the other is left as it was: {text}");

    let off = cli.json(&["automation", "trigger", "--trigger", &two, "--off", "--json"]);
    assert_eq!(off["automation_trigger"]["enabled"], serde_json::json!(false), "{off}");
    assert_eq!(off["automation_trigger"]["next_at"], second["automation_trigger"]["next_at"], "its next time stays where it was: {off}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(
        text.contains(&format!("trigger {two} off: starts a run on its own as \"Check\" whenever no seat of its role is taken, filing \"Check daily\" — asked no more until --on; has filed none yet")),
        "{text}"
    );
    assert!(text.contains(&format!("trigger {one} on:")), "{text}");

    let on = cli.json(&["automation", "trigger", "--trigger", &two, "--on", "--json"]);
    assert_eq!(on["automation_trigger"]["enabled"], serde_json::json!(true), "{on}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&second_line), "{text}");

    for wrong in [
        vec!["automation", "trigger", "--rm"],
        vec!["automation", "trigger", "--on"],
        vec!["automation", "trigger", "--off"],
        vec!["automation", "trigger", a.as_str(), "--rm"],
        vec!["automation", "trigger", a.as_str(), "--on"],
        vec!["automation", "trigger", a.as_str(), "--off"],
        vec!["automation", "trigger", a.as_str(), "--trigger", one.as_str(), "--every", "5", "--title", "x"],
        vec!["automation", "trigger", "--trigger", one.as_str()],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--on", "--off"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--rm", "--off"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--off", "--every", "5"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--on", "--title", "x"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--rm", "--when-idle"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--off", "--if-tasks", "status:todo", "--fewer-than", "3"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--rm", "--task-from-file", "/tmp/amenbo/task.md"],
        vec!["automation", "trigger", "--trigger", "999999", "--off"],
        vec!["automation", "trigger", "--trigger", "999999", "--every", "5", "--title", "x"],
    ] {
        let (_, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused");
    }

    let gone = cli.json(&["automation", "trigger", "--trigger", &one, "--rm", "--yes", "--json"]);
    assert_eq!(gone["automation_trigger"], serde_json::json!({ "id": one.parse::<i64>().unwrap(), "deleted": true }), "{gone}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(!text.contains(&format!("trigger {one} ")), "{text}");
    assert!(text.contains(&second_line), "the other stays: {text}");
    let (_, code) = cli.run_err(&["automation", "trigger", "--trigger", &one, "--rm", "--yes"]);
    assert_ne!(code, 0, "a trigger taken away is not found");
}

/// **`--skip-next` skips the next time of a trigger that starts on time**: on an `every` trigger with no
/// `--if-script` it moves `next_at` on by one `--every` and leaves the trigger on. A trigger that fires
/// on a condition (`--when-idle`, `--every` with `--if-script`), one switched off and an id no trigger
/// has are refused, as is `--skip-next` with no `--trigger`, beside the automation, or beside a part of a
/// trigger or another of `--on`, `--off` and `--rm`.
#[test]
fn skip_next_moves_the_next_time_of_a_trigger_on_time_on_by_one_every() {
    let cli = Cli::new();
    let (_, a, _, _) = an_automation(&cli);
    let at = |v: &serde_json::Value| chrono::DateTime::parse_from_rfc3339(v["automation_trigger"]["next_at"].as_str().unwrap()).unwrap();

    let every = cli.json(&["automation", "trigger", &a, "--every", "60", "--title", "Look over the inbox", "--json"]);
    let one = id_of(&every, "automation_trigger");
    let skipped = cli.json(&["automation", "trigger", "--trigger", &one, "--skip-next", "--json"]);
    assert_eq!(id_str(&skipped["automation_trigger"]["id"]), one, "{skipped}");
    assert_eq!(skipped["automation_trigger"]["enabled"], serde_json::json!(true), "it stays on: {skipped}");
    assert_eq!(at(&skipped) - at(&every), chrono::Duration::minutes(60), "moved on by one --every: {skipped}");
    let (text, _) = cli.run(&["automation", "trigger", "--trigger", &one, "--skip-next"]);
    assert!(text.contains(&format!("✓ Skipped the next time of a trigger of automation {a} — trigger {one} on:")), "{text}");

    let idle = id_of(&cli.json(&["automation", "trigger", &a, "--when-idle", "--title", "x", "--json"]), "automation_trigger");
    // A program is registered by its full path, and Windows only counts a path with its drive as one.
    let program = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/bin/echo" };
    let scripted = id_of(&cli.json(&["automation", "trigger", &a, "--every", "60", "--if-script", program, "--title", "x", "--json"]), "automation_trigger");
    let off = id_of(&cli.json(&["automation", "trigger", &a, "--every", "60", "--title", "x", "--json"]), "automation_trigger");
    cli.json(&["automation", "trigger", "--trigger", &off, "--off", "--json"]);

    for wrong in [
        vec!["automation", "trigger", "--trigger", idle.as_str(), "--skip-next"],
        vec!["automation", "trigger", "--trigger", scripted.as_str(), "--skip-next"],
        vec!["automation", "trigger", "--trigger", off.as_str(), "--skip-next"],
        vec!["automation", "trigger", "--trigger", "999999", "--skip-next"],
        vec!["automation", "trigger", "--skip-next"],
        vec!["automation", "trigger", a.as_str(), "--skip-next"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--skip-next", "--off"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--skip-next", "--on"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--skip-next", "--rm"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--skip-next", "--every", "5"],
        vec!["automation", "trigger", "--trigger", one.as_str(), "--skip-next", "--title", "x"],
    ] {
        let (_, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused");
    }
}

/// **`trigger-list` reads the triggers of every project, or of one, and an AI its own project's**: on and
/// off, one that starts on time beside one that fires on a condition, what holds each back, the holds of
/// the triggers and the count of them. A human names one project with `--project`, this command's or
/// the global one; an AI names none — not even its own — and reads its bound project's alone.
#[test]
fn trigger_list_reads_every_project_or_one_and_an_ai_its_own() {
    let cli = Cli::new();
    cli.run(&["init", "--name", "tester"]);
    let bound = cli.bound_project();
    let other = id_str(&cli.json(&["project", "add", "--name", "Other", "--json"])["project"]["id"]);
    let a_trigger = |project: &str, when: &[&str]| -> (String, String) {
        let a = id_of(&cli.json(&["automation", "add", "--project", project, "--name", "A", "--failures-to", "human", "--json"]), "automation");
        a_start(&cli, &a, "take_task");
        let added = cli.json(&[&["automation", "trigger", a.as_str()][..], when, &["--title", "x", "--json"][..]].concat());
        (a, id_of(&added, "automation_trigger"))
    };
    let (mine, on_time) = a_trigger(&bound, &["--every", "60"]);
    let off = id_of(&cli.json(&["automation", "trigger", &mine, "--every", "30", "--title", "y", "--json"]), "automation_trigger");
    cli.json(&["automation", "trigger", "--trigger", &off, "--off", "--json"]);
    let (_, on_condition) = a_trigger(&other, &["--if-tasks", "status:todo", "--fewer-than", "3"]);

    let ids = |v: &Value| {
        let mut ids: Vec<String> = v["rows"].as_array().expect("rows").iter().map(|r| id_str(&r["trigger"]["id"])).collect();
        ids.sort();
        ids
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let projects = |v: &Value| -> Vec<String> { v["projects"].as_array().expect("projects").iter().map(|p| id_str(&p["project_id"])).collect() };
    let row = |v: &Value, id: &str| v["rows"].as_array().unwrap().iter().find(|r| id_str(&r["trigger"]["id"]) == id).cloned().expect("listed");

    let every = cli.json(&["automation", "trigger-list", "--json"]);
    assert_eq!(ids(&every), sorted(vec![on_time.clone(), off.clone(), on_condition.clone()]), "{every}");
    assert_eq!(sorted(projects(&every)), sorted(vec![bound.clone(), other.clone()]), "{every}");
    assert!(every["all_projects_hold"].is_null(), "nothing holds every project's: {every}");
    assert!(every["projects"].as_array().unwrap().iter().all(|p| p["hold"].is_null()), "{every}");
    assert_eq!((every["tally"]["on"].as_u64(), every["tally"]["off"].as_u64()), (Some(2), Some(1)), "{every}");
    assert_eq!(row(&every, &on_time)["starts_on_time"], true, "{every}");
    assert_eq!(row(&every, &on_condition)["starts_on_time"], false, "{every}");
    assert_eq!(row(&every, &on_time)["held"]["kind"], "never_saved", "{every}");
    assert_eq!(row(&every, &off)["held"]["kind"], "disabled", "{every}");

    let (text, _) = cli.run(&["automation", "trigger-list"]);
    assert!(text.contains("3 trigger(s) — every project: 2 on (0 paused), 1 off"), "{text}");
    assert!(text.contains(&format!("trigger {on_time} on")) && text.contains("next start at"), "{text}");
    assert!(text.contains(&format!("trigger {on_condition} on")) && text.contains("next looked at"), "{text}");
    assert!(text.contains(&format!("trigger {off} off")), "{text}");
    assert!(text.contains("held: its automation has never been saved"), "{text}");

    for one in [
        cli.json(&["automation", "trigger-list", "--project", &other, "--json"]),
        cli.json(&["--project", &other, "automation", "trigger-list", "--json"]),
    ] {
        assert_eq!(ids(&one), vec![on_condition.clone()], "{one}");
        assert_eq!(projects(&one), vec![other.clone()], "{one}");
    }

    let ai = cli.json(&["automation", "trigger-list", "--actor", "ai", "--json"]);
    assert_eq!(ids(&ai), sorted(vec![on_time.clone(), off.clone()]), "an AI reads its own project's: {ai}");
    assert_eq!(projects(&ai), vec![bound.clone()], "{ai}");
    let (text, _) = cli.run(&["automation", "trigger-list", "--actor", "ai"]);
    assert!(text.contains(&format!("2 trigger(s) — project {bound} ")), "{text}");
    for args in [
        vec!["automation", "trigger-list", "--project", bound.as_str(), "--actor", "ai", "--json"],
        vec!["automation", "trigger-list", "--project", other.as_str(), "--actor", "ai", "--json"],
        vec!["--project", other.as_str(), "automation", "trigger-list", "--actor", "ai", "--json"],
    ] {
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{args:?} is a human's to name");
        assert!(err.contains("out_of_reach"), "{args:?}: {err}");
    }
}

/// **A trigger is named and files its task under one of its automation's roles**: `--name` and
/// `--role` are read back by `show`, both left out leave it blank and with no role of its own (so
/// it files under the automation's first role), another automation's role is refused, and neither
/// goes beside `--rm`, `--on` or `--off`. Its condition counts the tasks of one of those roles with
/// `--if-tasks-role`, which is refused for another automation's role, with no `--if-tasks`, and
/// beside `--off`.
#[test]
fn a_trigger_is_named_and_files_under_a_role_of_its_own() {
    let cli = Cli::new();
    let (p, a, _, _) = an_automation(&cli);
    let role = id_of(&cli.json(&["automation", "role-add", &a, "--name", "Review", "--json"]), "automation_role");

    let set = cli.json(&[
        "automation", "trigger", &a, "--every", "60", "--name", "Inbox", "--role", &role, "--title", "Look over the inbox", "--json",
    ]);
    let trigger = &set["automation_trigger"];
    assert_eq!(trigger["name"].as_str(), Some("Inbox"), "{set}");
    assert_eq!(id_str(&trigger["role_id"]), role, "{set}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(
        text.contains(&format!("starts a run on its own as \"Inbox\" every 60 minute(s), filing \"Look over the inbox\" under role {role} — next at")),
        "{text}"
    );

    let named = id_of(&set, "automation_trigger");
    let plain = cli.json(&["automation", "trigger", "--trigger", &named, "--every", "60", "--title", "Look over the inbox", "--json"]);
    let trigger = &plain["automation_trigger"];
    assert_eq!(trigger["name"].as_str(), Some(""), "written again, it is blank: {plain}");
    assert!(trigger.get("role_id").is_none(), "and with no role of its own: {plain}");

    let other = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "B", "--failures-to", "human", "--json"]), "automation");
    let theirs = id_of(&cli.json(&["automation", "role-add", &other, "--name", "Theirs", "--json"]), "automation_role");
    let (err, code) = cli.run_err(&["automation", "trigger", &a, "--every", "60", "--role", &theirs, "--title", "x", "--json"]);
    assert_ne!(code, 0, "another automation's role is refused: {err}");
    assert!(err.contains("belongs to another automation"), "{err}");

    let counted = cli.json(&[
        "automation", "trigger", &a, "--when-idle", "--if-tasks", "status:todo", "--fewer-than", "3", "--if-tasks-role", &role,
        "--role", &role, "--title", "Look over the inbox", "--json",
    ]);
    let condition = &counted["automation_trigger"]["condition"];
    assert_eq!(id_str(&condition["role_id"]), role, "{counted}");
    assert_eq!(condition["below"], serde_json::json!(3), "{counted}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(
        text.contains(&format!("whenever no seat of its role is taken while fewer than 3 task(s) under role {role} match \"status:todo\"")),
        "{text}"
    );
    let (err, code) = cli.run_err(&[
        "automation", "trigger", &a, "--when-idle", "--if-tasks", "status:todo", "--fewer-than", "3", "--if-tasks-role", &theirs,
        "--title", "x", "--json",
    ]);
    assert_ne!(code, 0, "another automation's role is refused for the condition too: {err}");
    assert!(err.contains("belongs to another automation"), "{err}");

    for wrong in [
        vec!["automation", "trigger", "--trigger", named.as_str(), "--off", "--name", "Inbox"],
        vec!["automation", "trigger", "--trigger", named.as_str(), "--on", "--role", role.as_str()],
        vec!["automation", "trigger", "--trigger", named.as_str(), "--rm", "--role", role.as_str()],
        vec!["automation", "trigger", a.as_str(), "--when-idle", "--if-tasks-role", role.as_str(), "--title", "x"],
        vec!["automation", "trigger", "--trigger", named.as_str(), "--off", "--if-tasks-role", role.as_str()],
    ] {
        let (_, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused");
    }
}

/// **A trigger hands on data, files and a key, and classifies and ranks the task it files**: `--data`,
/// `--file` (repeated), `--key`, `--dim` and `--priority` are read back by `--json` and `show`. Where it
/// files a task, an axis the project requires must be given a value, and `--trigger` rewrites the
/// classification as given. Aimed at a role started by a trigger, the title may be left out, and `--dim`
/// and `--priority` are refused. `--task-from-if-script` hands on what the `--if-script` program writes,
/// and is refused with no `--if-script` or beside `--title`. Data that is not JSON, a file not named by its
/// full path, an unknown priority, and any of them beside `--rm`, `--on`, `--off` or another way of
/// writing the task are refused.
#[test]
fn a_trigger_hands_on_data_files_and_a_key_and_classifies_the_task_it_files() {
    let cli = Cli::new();
    let (p, a, _, _) = an_automation(&cli);
    cli.json(&["dimension", "add", "--project", &p, "--name", "Area", "--json"]);
    cli.json(&["dimension", "value-add", "Area", "--name", "core", "--json"]);
    cli.json(&["dimension", "update", "Area", "--required", "true", "--json"]);
    cli.json(&["dimension", "add", "--project", &p, "--name", "Kind", "--json"]);
    cli.json(&["dimension", "value-add", "Kind", "--name", "bug", "--json"]);
    let (one, two) = if cfg!(windows) {
        (r"C:\amenbo\a.log", r"C:\amenbo\b.log")
    } else {
        ("/tmp/amenbo/a.log", "/tmp/amenbo/b.log")
    };

    let set = cli.json(&[
        "automation", "trigger", &a, "--every", "60", "--title", "Look at the issue", "--data", r#"{"issue":123}"#,
        "--file", one, "--file", two, "--key", "issue-123", "--dim", "Area=core", "--priority", "high", "--json",
    ]);
    let trigger = &set["automation_trigger"];
    assert_eq!(
        trigger["task"],
        serde_json::json!({
            "kind": "fixed", "title": "Look at the issue", "notes": "", "data": r#"{"issue":123}"#,
            "files": [one, two], "key": "issue-123",
        }),
        "{set}"
    );
    assert_eq!(trigger["values"].as_array().map(Vec::len), Some(1), "{set}");
    assert_eq!(trigger["priority"].as_str(), Some("high"), "{set}");
    let filed = id_of(&set, "automation_trigger");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(
        text.contains("filing \"Look at the issue\" with data and 2 file(s) keyed \"issue-123\" as Area=core, priority high — next at"),
        "{text}"
    );

    let (err, code) = cli.run_err(&["automation", "trigger", &a, "--every", "60", "--title", "x", "--json"]);
    assert_ne!(code, 0, "a required axis with no value is refused: {err}");
    assert!(err.contains("Area"), "{err}");
    let (_, code) = cli.run_err(&["automation", "trigger", "--trigger", &filed, "--every", "60", "--title", "x", "--dim", "Kind=bug"]);
    assert_ne!(code, 0, "written afresh, the required axis left out is taken off and refused");
    let both = cli.json(&[
        "automation", "trigger", "--trigger", &filed, "--every", "60", "--title", "x", "--dim", "Area=core", "--dim", "Kind=bug", "--json",
    ]);
    assert_eq!(both["automation_trigger"]["values"].as_array().map(Vec::len), Some(2), "{both}");
    assert!(both["automation_trigger"].get("priority").is_none(), "written afresh, the priority left out is none: {both}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("filing \"x\" as Area=core, Kind=bug — next at"), "{text}");

    let started = id_of(
        &cli.json(&["automation", "role-add", &a, "--name", "Bob", "--starts-by", "trigger", "--json"]),
        "automation_role",
    );
    let direct = cli.json(&["automation", "trigger", &a, "--every", "60", "--role", &started, "--key", "inbox", "--json"]);
    assert_eq!(
        direct["automation_trigger"]["task"],
        serde_json::json!({ "kind": "fixed", "title": "", "notes": "", "key": "inbox" }),
        "a trigger aimed at a role started by a trigger needs no title: {direct}"
    );
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("filing an untitled one keyed \"inbox\" under role {started} — next at")), "{text}");
    for wrong in [
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--role", started.as_str(), "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--role", started.as_str(), "--priority", "low"],
    ] {
        let (err, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused: {err}");
        assert!(err.contains("files no task"), "{err}");
    }

    // A program is registered by its full path, and Windows only counts a path with its drive as one.
    let program = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/bin/echo" };
    let asked = cli.json(&[
        "automation", "trigger", &a, "--if-script", program, "--task-from-if-script", "--role", &started, "--json",
    ]);
    assert_eq!(asked["automation_trigger"]["task"], serde_json::json!({ "kind": "asked" }), "{asked}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("whenever \"{program}\" says so, filing what its script writes under role {started}")), "{text}");

    for wrong in [
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--task-from-if-script", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--if-script", program, "--task-from-if-script", "--title", "x", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--if-script", program, "--task-from-if-script", "--data", "{}", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--title", "x", "--data", "not json", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--title", "x", "--file", "a.log", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--title", "x", "--priority", "urgent", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--title", "x", "--dim", "Area", "--dim", "Kind=bug"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--task-from-file", one, "--data", "{}", "--dim", "Area=core"],
        vec!["automation", "trigger", a.as_str(), "--every", "60", "--task-from-script", program, "--key", "k", "--dim", "Area=core"],
        vec!["automation", "trigger", "--trigger", filed.as_str(), "--rm", "--key", "k"],
        vec!["automation", "trigger", "--trigger", filed.as_str(), "--on", "--dim", "Area=core"],
        vec!["automation", "trigger", "--trigger", filed.as_str(), "--off", "--priority", "high"],
        vec!["automation", "trigger", "--trigger", filed.as_str(), "--off", "--file", one],
    ] {
        let (_, code) = cli.run_err(&wrong);
        assert_ne!(code, 0, "{wrong:?} is refused");
    }
}

/// **A trigger names the folder its task is worked in** (`AMB-D-1284`): `--at` takes one of the
/// project's linked folders by its name or its path, and `show` and `trigger-list` read the path back.
/// Left out, the one folder linked is let be as none chosen, and with two it is refused — typed inside
/// one of them too, since the folder it is typed in is not taken for it. Written afresh with `--trigger`
/// and no `--at`, the folder is taken off. A folder not linked is refused, as is one on a trigger aimed
/// at a role started by a trigger, or beside `--rm`, `--on`, `--off` or `--skip-next`.
#[test]
fn a_trigger_names_the_folder_its_task_is_worked_in() {
    let cli = Cli::new();
    let first = amenbo_scratch::scratch("trigger-at-first");
    let second = amenbo_scratch::scratch("trigger-at-second");
    let name_of = |dir: &std::path::Path| dir.file_name().unwrap().to_string_lossy().to_string();
    let (first_path, second_path) = (first.to_string_lossy().to_string(), second.to_string_lossy().to_string());
    let (first_name, second_name) = (name_of(&first), name_of(&second));
    let p = id_str(&cli.json(&["project", "add", "--name", "P", "--dir", &first_path, "--json"])["project"]["id"]);
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let add = ["automation", "trigger", a.as_str(), "--every", "60", "--title", "x"];
    let with = |more: &[&'static str]| [&add[..], more].concat();

    let one = cli.json(&with(&["--json"]));
    assert!(one["automation_trigger"].get("at_binding_id").is_none(), "none chosen is kept as none: {one}");
    let kept = id_of(&one, "automation_trigger");
    cli.json(&["bind", "--project", &p, "--dir", &second_path, "--json"]);

    let by_name = cli.json(&[&add[..], &["--at", &second_name, "--json"][..]].concat());
    let chosen = by_name["automation_trigger"]["at_binding_id"].as_i64().expect("the folder's id");
    let named = id_of(&by_name, "automation_trigger");
    let by_path = cli.json(&["automation", "trigger", "--trigger", &kept, "--every", "60", "--title", "x", "--at", &second_path, "--json"]);
    assert_eq!(by_path["automation_trigger"]["at_binding_id"].as_i64(), Some(chosen), "{by_path}");

    // The path is read back, as the registry spells it.
    let (text, _) = cli.run(&["automation", "show", &a]);
    let line = text.lines().find(|l| l.contains(&format!("trigger {named} on"))).expect("the trigger's line");
    assert!(line.contains("filing \"x\" in ") && line.contains(&format!("{second_name} — next at")), "{text}");
    let (text, _) = cli.run(&["automation", "trigger-list", "--project", &p]);
    let line = text.lines().find(|l| l.contains(&format!("trigger {named} on"))).expect("the trigger's row");
    assert!(line.contains("its task is worked in ") && line.contains(&second_name), "{text}");
    let listed = cli.json(&["automation", "trigger-list", "--project", &p, "--json"]);
    let rows = listed["rows"].as_array().expect("rows");
    assert!(rows.iter().all(|r| r["trigger"]["at_binding_id"].as_i64() == Some(chosen)), "{listed}");

    // With two linked and none named: refused, wherever it is typed.
    let (err, code) = cli.run_err(&with(&["--json"]));
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("2 linked folders"), "{err}");
    let inside = amenbo_scratch::command(env!("CARGO_BIN_EXE_amenbo"))
        .env("AMENBO_HOME", &cli.home)
        .env("AMENBO_UPDATE_CHECK", "0")
        .current_dir(&second)
        .args(with(&["--actor", "human", "--json"]))
        .output()
        .expect("failed to run the binary");
    let err = String::from_utf8_lossy(&inside.stderr).to_string();
    assert!(!inside.status.success() && err.contains("2 linked folders"), "the folder typed in is not taken: {err}");
    let (err, code) = cli.run_err(&["automation", "trigger", "--trigger", &named, "--every", "60", "--title", "x", "--json"]);
    assert_ne!(code, 0, "written afresh with no --at, none is chosen: {err}");
    assert!(err.contains("2 linked folders"), "{err}");

    let (err, code) = cli.run_err(&with(&["--at", "nowhere", "--json"]));
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("nowhere") && err.contains(&first_name) && err.contains(&second_name), "{err}");
    let started = id_of(
        &cli.json(&["automation", "role-add", &a, "--name", "Bob", "--starts-by", "trigger", "--json"]),
        "automation_role",
    );
    let (err, code) = cli.run_err(&[&add[..], &["--role", &started, "--at", &second_name, "--json"][..]].concat());
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("files no task"), "{err}");
    for flag in ["--rm", "--on", "--off", "--skip-next"] {
        let (_, code) = cli.run_err(&["automation", "trigger", "--trigger", &named, flag, "--at", &second_name]);
        assert_eq!(code, 2, "{flag} beside --at is refused");
    }

    // Back to one folder: written afresh with no --at, the folder is taken off.
    cli.json(&["unbind", "--dir", &first_path, "--yes", "--json"]);
    let off = cli.json(&["automation", "trigger", "--trigger", &named, "--every", "60", "--title", "x", "--json"]);
    assert!(off["automation_trigger"].get("at_binding_id").is_none(), "{off}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    let line = text.lines().find(|l| l.contains(&format!("trigger {named} on"))).expect("the trigger's line");
    assert!(line.contains("filing \"x\" — next at"), "{text}");
}

/// The library answers as the one list an automation could place, and `--global` narrows it to the
/// device's shelf rather than opening a second place to look.
#[test]
fn the_library_is_one_list_and_global_narrows_it() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, _) = an_action(&cli, &p, "Review", "review it");

    let listed = cli.json(&["automation", "action-list", "--project", &p, "--json"]);
    assert_eq!(listed["count"], serde_json::json!(1));
    assert_eq!(listed["actions"][0]["action"]["name"].as_str(), Some("Review"));
    assert_eq!(listed["actions"][0]["steps"], serde_json::json!(1));
    assert_eq!(listed["actions"][0]["used_by"], serde_json::json!(0));

    let device = cli.json(&["automation", "action-list", "--global", "--json"]);
    assert_eq!(device["count"], serde_json::json!(0));

    // One action placed twice on one automation is one automation whose runs change when the prompt
    // is rewritten, which is what the count is about.
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    for _ in 0..2 {
        cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]);
    }
    let again = cli.json(&["automation", "action-list", "--project", &p, "--json"]);
    let id = serde_json::json!(action.parse::<i64>().unwrap());
    let card = again["actions"].as_array().expect("the actions").iter().find(|card| card["action"]["id"] == id);
    assert_eq!(card.expect("the action is listed")["used_by"], serde_json::json!(1), "{again}");

    let shown = cli.json(&["automation", "action-show", &action, "--json"]);
    assert_eq!(shown["steps"][0]["step"]["prompt"].as_str(), Some("review it"));
    assert_eq!(shown["used_by"], serde_json::json!(1));
    // Every declarer is born carrying the done way out and the error one.
    assert_eq!(shown["exits"].as_array().map(|x| x.len()), Some(2));
}

/// **What an action is for is written on the action** (`AMB-D-952`), and it is the build screen's
/// alone: a launch carries the preamble and the step's own prompt, and never this. An action written
/// without one carries the empty string rather than nothing, which is what lets it be rewritten later
/// without a second shape to read.
#[test]
fn an_action_says_what_it_is_for_and_a_rewrite_reaches_it() {
    let cli = Cli::new();
    let p = cli.a_project();

    let bare = cli.json(&["automation", "action-add", "--project", &p, "--name", "Review", "--json"]);
    assert_eq!(bare["automation_action"]["note"].as_str(), Some(""));

    let told = cli.json(&[
        "automation", "action-add", "--project", &p, "--name", "Fix",
        "--note", "点検で見つかった分だけ直す", "--json",
    ]);
    assert_eq!(told["automation_action"]["note"].as_str(), Some("点検で見つかった分だけ直す"));

    let id = id_of(&told, "automation_action");
    let rewritten =
        cli.json(&["automation", "action-update", &id, "--note", "直すのは一度に1件", "--json"]);
    assert_eq!(rewritten["automation_action"]["note"].as_str(), Some("直すのは一度に1件"));
    assert_eq!(
        rewritten["automation_action"]["name"].as_str(),
        Some("Fix"),
        "only the fields given change",
    );
}

/// **An action moves between the two libraries** (`AMB-D-954`): out to the device's is never refused,
/// and into a project is refused while an automation of another project places it — the refusal names
/// that automation, and the action stays where it was.
#[test]
fn an_action_moves_between_libraries_and_is_refused_where_another_project_places_it() {
    let cli = Cli::new();
    let (p, _, action, _) = an_automation(&cli);

    let out = cli.json(&["automation", "action-scope-set", &action, "--global", "--json"]);
    assert_eq!(out["automation_action"]["project_id"], Value::Null);
    let device = cli.json(&["automation", "action-list", "--global", "--json"]);
    let id = serde_json::json!(action.parse::<i64>().unwrap());
    let on_the_device = device["actions"].as_array().expect("the actions").iter().any(|card| card["action"]["id"] == id);
    assert!(on_the_device, "it is on the device's shelf now: {device}");

    let other = cli.a_project();
    let (refused, code) = cli.run_err(&["automation", "action-scope-set", &action, "--project", &other, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("'A'"), "it names the automation that places it: {refused}");
    let still = cli.json(&["automation", "action-show", &action, "--json"]);
    assert_eq!(still["action"]["project_id"], Value::Null, "and nothing moved");

    let back = cli.json(&["automation", "action-scope-set", &action, "--project", &p, "--json"]);
    assert_eq!(back["automation_action"]["project_id"].to_string(), p, "every placement is in this project");
}

/// `--axis` belongs to the built-in that splits by one. Passed with a library action it is refused
/// rather than dropped, and nothing is placed.
#[test]
fn an_axis_given_with_a_library_action_is_refused() {
    let cli = Cli::new();
    let (p, a, action, _) = an_automation(&cli);
    let before = cli.json(&["automation", "show", &a, "--json"]);
    let (refused, code) = cli.run_err(&["automation", "place-add", &a, "--action", &action, "--axis", "x", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("--axis"), "{refused}");
    let after = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(before, after, "nothing was placed in project {p}");
}

/// **`split_by_dim` is placed on the axis `--axis` names** (`AMB-D-973`): its ways out are that axis's
/// values and the one for a task with none, so a line hangs off each of them by its name.
#[test]
fn split_by_dim_is_placed_on_the_axis_given_and_leaves_by_its_values() {
    let cli = Cli::new();
    let p = cli.a_project();
    cli.json(&["dimension", "add", "--project", &p, "--name", "Kind", "--json"]);
    cli.json(&["dimension", "value-add", "Kind", "--name", "build", "--json"]);
    cli.json(&["dimension", "value-add", "Kind", "--name", "investigate", "--json"]);
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");

    let split = id_of(
        &cli.json(&["automation", "place-add", &a, "--builtin", "split_by_dim", "--axis", "Kind", "--json"]),
        "automation_placement",
    );
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:build"), "--done", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:investigate"), "--halt", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:分類なし"), "--halt", "--json"]);
}

/// **`split_by_value` is made in the project's library under a name** (`AMB-D-1234`): born with the way
/// out for a value that matches none, and saved, its values are added as ways out and saved, and it is
/// placed like any action — a line hangs off each value by its name. It is not placed by its key, and the
/// way out for a value that matches none is not a value's name.
#[test]
fn split_by_value_is_made_by_name_and_its_values_are_its_ways_out() {
    let cli = Cli::new();
    let p = cli.a_project();
    let made = cli.json(&["automation", "action-add", "--project", &p, "--builtin", "split_by_value", "--name", "判定で分岐する", "--json"]);
    assert_eq!(made["automation_action"]["builtin"].as_str(), Some("split_by_value"), "{made}");
    assert_eq!(made["automation_action"]["name"].as_str(), Some("判定で分岐する"), "{made}");
    let action = id_of(&made, "automation_action");
    for value in ["合格", "要修正"] {
        cli.json(&["automation", "exit-add", "--action", &action, "--name", value, "--json"]);
    }
    let (refused, code) = cli.run_err(&["automation", "exit-add", "--action", &action, "--name", "当てはまらない", "--json"]);
    assert_ne!(code, 0, "{refused}");
    let saved = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(saved["automation_action_version"]["version"], serde_json::json!(2), "{saved}");

    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let (refused, code) = cli.run_err(&["automation", "place-add", &a, "--builtin", "split_by_value", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("action-add --builtin split_by_value"), "{refused}");
    let split = id_of(&cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]), "automation_placement");
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:合格"), "--done", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:要修正"), "--halt", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{split}:当てはまらない"), "--halt", "--json"]);

    let (refused, code) =
        cli.run_err(&["automation", "action-add", "--global", "--builtin", "split_by_value", "--name", "x", "--json"]);
    assert_ne!(code, 0, "the device's library takes none: {refused}");
}

/// An id naming nothing is a refusal, not an empty account — the same road `run show` takes.
#[test]
fn a_definition_that_does_not_exist_is_said_to_be_missing() {
    let cli = Cli::new();
    let both: [&[&str]; 2] = [
        &["automation", "show", "404", "--json"],
        &["automation", "action-show", "404", "--json"],
    ];
    for args in both {
        let (refused, code) = cli.run_err(args);
        assert_ne!(code, 0, "{refused}");
        assert!(refused.contains("404"), "{refused}");
    }
}

/// **A show says which version was saved last and whether the draft holds more**, and each placement
/// which version of its action it stands on beside the newest there is. One nobody has saved is shown
/// as such, and `--saved` is refused for it rather than answered with the draft.
#[test]
fn a_show_names_the_versions_and_saved_is_refused_where_nothing_is_saved() {
    let cli = Cli::new();
    let (_, a, action, placement) = an_automation(&cli);

    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert!(shown.contains("not saved yet · the draft has unsaved changes"), "{shown}");
    assert!(shown.contains(&format!("placement {placement} — action {action} (one) no saved version")), "{shown}");
    let json = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(json["showing"].as_str(), Some("draft"));
    assert_eq!(json["unsaved"], serde_json::json!(true));
    let entry = &json["placements"][0];
    assert!(entry["version"].is_i64(), "a built-in stands on the version its record is: {entry}");
    assert_eq!(entry["version"], entry["latest_version"], "{entry}");

    let (inside, _) = cli.run(&["automation", "action-show", &action]);
    assert!(inside.contains("not saved yet · the draft has unsaved changes"), "{inside}");
    assert!(inside.contains(&format!("placed at: automation {a} no version")), "{inside}");

    for args in [["automation", "show", a.as_str(), "--saved"], ["automation", "action-show", action.as_str(), "--saved"]] {
        let (refused, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{refused}");
        assert!(refused.contains("no saved version"), "{refused}");
    }
}

/// **An automation is written out as a file of its newest saved version**, with the action it places
/// in it. One nobody has saved is refused, and so is a file already there unless `--force`.
#[test]
fn an_automation_is_written_out_once_it_is_saved() {
    let cli = Cli::new();
    let (a, placement, _, _) = a_picture(&cli, false);
    let out = cli.home.join("automation.json");
    let out = out.to_str().unwrap();

    let (refused, code) = cli.run_err(&["automation", "export", &a, "--out", out, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("never been saved"), "{refused}");
    assert!(!std::path::Path::new(out).exists(), "nothing is written for a refusal");

    saved_with_its_action(&cli, &a, &placement);

    let written = cli.json(&["automation", "export", &a, "--out", out, "--json"]);
    assert_eq!(written["automation"]["format"].as_str(), Some("amenbo-automation/v1"), "{written}");
    let file: Value = serde_json::from_str(&std::fs::read_to_string(out).unwrap()).unwrap();
    assert_eq!(file["format"].as_str(), Some("amenbo-automation/v1"), "{file}");
    assert_eq!(file["name"].as_str(), Some("Do one"), "{file}");
    assert_eq!(file["actions"].as_array().map(Vec::len), Some(1), "the action it places is in the file: {file}");

    let (refused, code) = cli.run_err(&["automation", "export", &a, "--out", out, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("file_exists"), "{refused}");
    cli.json(&["automation", "export", &a, "--out", out, "--force", "--json"]);
}

/// **A file written out is taken in as a new automation**, into the project named, and a second import
/// of the same file makes another. A file that is not one Amenbo wrote out is refused, and so is one
/// that is not there.
#[test]
fn a_written_out_automation_is_taken_in_as_new() {
    let cli = Cli::new();
    let (a, placement, _, _) = a_picture(&cli, false);
    saved_with_its_action(&cli, &a, &placement);
    let out = cli.home.join("automation.json");
    let out = out.to_str().unwrap();
    cli.json(&["automation", "export", &a, "--out", out, "--json"]);

    let q = cli.a_project();
    let first = cli.json(&["automation", "import", out, "--project", &q, "--json"]);
    assert_eq!(first["automation"]["name"].as_str(), Some("Do one"), "{first}");
    let imported = id_of(&first, "automation");
    assert_ne!(imported, a, "an import is a new automation");
    let second = id_of(&cli.json(&["automation", "import", out, "--project", &q, "--json"]), "automation");
    assert_ne!(second, imported, "the same file taken in twice makes two");
    let listed = cli.json(&["automation", "list", "--project", &q, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(2), "{listed}");

    let broken = cli.home.join("broken.json");
    std::fs::write(&broken, "{").unwrap();
    let (refused, code) = cli.run_err(&["automation", "import", broken.to_str().unwrap(), "--project", &q, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("not an automation written out"), "{refused}");

    let missing = cli.home.join("missing.json");
    let (refused, code) = cli.run_err(&["automation", "import", missing.to_str().unwrap(), "--project", &q, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("io_error"), "{refused}");
}

/// Save the action placed at `placement`, move the placement onto that version, and save the
/// automation — what an export asks of the saved version it writes out.
fn saved_with_its_action(cli: &Cli, a: &str, placement: &str) {
    let shown = cli.json(&["automation", "show", a, "--json"]);
    let action = shown["placements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| id_str(&p["placement"]["id"]) == placement)
        .map(|p| id_str(&p["action"]["id"]))
        .unwrap();
    cli.json(&["automation", "action-save", &action, "--json"]);
    // A placement keeps the draft it was placed on until it is moved onto a saved version.
    cli.json(&["automation", "place-version", placement, "1", "--json"]);
    saved(cli, a);
}

// ───────────────────────────── saving one ─────────────────────────────

/// An automation is saved once the launch check passes, and a save with nothing written since is said
/// to be one. What is written after it is thrown away by `discard`, which confirms first.
#[test]
fn an_automation_is_saved_and_what_is_written_after_is_thrown_away() {
    let cli = Cli::new();
    let (half, _, _, _) = an_automation(&cli);
    let (err, code) = cli.run_err(&["automation", "save", &half, "--json"]);
    assert_ne!(code, 0, "a half-drawn automation is not saved: {err}");
    assert!(err.contains("not_ready"), "{err}");
    let (err, code) = cli.run_err(&["automation", "discard", &half, "--yes", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("never been saved"), "{err}");

    let (a, _, _) = a_launchable(&cli);
    let saved = cli.json(&["automation", "save", &a, "--json"]);
    assert_eq!(saved["automation_version"]["version"].as_i64(), Some(1), "{saved}");
    assert_eq!(saved["noop"], serde_json::json!(false));
    let again = cli.json(&["automation", "save", &a, "--json"]);
    assert_eq!(again["automation_version"]["version"].as_i64(), Some(1), "{again}");
    assert_eq!(again["noop"], serde_json::json!(true), "nothing was written since");

    cli.json(&["automation", "place-add", &a, "--builtin", "close_task", "--json"]);
    let (refused, code) = cli.run_err(&["automation", "discard", &a, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("confirmation"), "{refused}");
    let discarded = cli.json(&["automation", "discard", &a, "--yes", "--json"]);
    assert_eq!(discarded["automation_version"]["version"].as_i64(), Some(1), "{discarded}");
    assert_eq!(discarded["noop"], serde_json::json!(false));
    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(shown["placements"].as_array().map(Vec::len), Some(3), "the placement added since went: {shown}");
}

/// An action is saved as versions of its own, and a placement keeps the one it stands on until
/// `place-version` moves it. What is written inside it after a save is thrown away by `action-discard`.
#[test]
fn an_action_is_saved_and_a_placement_is_moved_onto_its_version() {
    let cli = Cli::new();
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let (action, step) = an_action(&cli, &p, "one", "do it");
    let placement = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]),
        "automation_placement",
    );
    let (err, code) = cli.run_err(&["automation", "action-discard", &action, "--yes", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("never been saved"), "{err}");
    let (err, code) = cli.run_err(&["automation", "action-save", &action, "--json"]);
    assert_ne!(code, 0, "the step inside leaves by a way out with nothing after it: {err}");
    assert!(err.contains("not_ready"), "{err}");

    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);
    let first = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(first["automation_action_version"]["version"].as_i64(), Some(1), "{first}");
    assert_eq!(first["noop"], serde_json::json!(false));
    let again = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(again["noop"], serde_json::json!(true), "nothing was written since: {again}");

    cli.json(&["automation", "step-update", &step, "--prompt", "do it again", "--json"]);
    let second = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(second["automation_action_version"]["version"].as_i64(), Some(2), "{second}");

    let moved = cli.json(&["automation", "place-version", &placement, "2", "--json"]);
    assert_eq!(moved["automation_placement"]["version"].as_i64(), Some(2), "{moved}");
    let back = cli.json(&["automation", "place-version", &placement, "1", "--json"]);
    assert_eq!(back["automation_placement"]["version"].as_i64(), Some(1), "{back}");
    let (err, code) = cli.run_err(&["automation", "place-version", &placement, "3", "--json"]);
    assert_ne!(code, 0, "a version the action does not have: {err}");
    assert!(err.contains("not_found"), "{err}");

    cli.json(&["automation", "step-update", &step, "--prompt", "never mind", "--json"]);
    let (refused, code) = cli.run_err(&["automation", "action-discard", &action, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("confirmation"), "{refused}");
    let discarded = cli.json(&["automation", "action-discard", &action, "--yes", "--json"]);
    assert_eq!(discarded["automation_action_version"]["version"].as_i64(), Some(2), "{discarded}");
    assert_eq!(discarded["noop"], serde_json::json!(false));
    let after = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(after["noop"], serde_json::json!(true), "the draft is version 2 again: {after}");
}

/// **A rewrite says whose draft it went into and the command that saves it**, the automation's for
/// what is drawn on it and the action's for what is inside one — a port on a step's way out included.
/// A rewrite a version does not hold, such as a name, says nothing of a draft.
#[test]
fn a_rewrite_names_the_draft_it_went_into_and_how_to_save_it() {
    let cli = Cli::new();
    let (_, a, action, placement) = an_automation(&cli);

    let placed = cli.json(&["automation", "place-add", &a, "--builtin", "close_task", "--json"]);
    assert_eq!(placed["draft"]["kind"].as_str(), Some("automation"), "{placed}");
    assert_eq!(placed["draft"]["id"].as_i64().map(|i| i.to_string()), Some(a.clone()), "{placed}");
    assert_eq!(placed["draft"]["save"].as_str(), Some(format!("amenbo automation save {a}").as_str()));
    let (told, _) = cli.run(&["automation", "edge-add", "--from", &format!("{placement}:"), "--halt"]);
    assert!(told.contains(&format!("in the unsaved draft of automation {a}")), "{told}");
    assert!(told.contains(&format!("`amenbo automation save {a}`")), "{told}");

    let (told, _) = cli.run(&["automation", "step-add", &action, "--name", "two", "--prompt", "then this"]);
    assert!(told.contains(&format!("`amenbo automation action-save {action}`")), "{told}");
    let step = id_of(
        &cli.json(&["automation", "step-add", &action, "--name", "three", "--prompt", "last", "--json"]),
        "automation_step",
    );
    let exit = id_of(&cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]), "automation_exit");
    let port = cli.json(&["automation", "port-add", "--exit", &exit, "--name", "report", "--kind", "file", "--json"]);
    assert_eq!(port["draft"]["kind"].as_str(), Some("action"), "{port}");
    assert_eq!(port["draft"]["save"].as_str(), Some(format!("amenbo automation action-save {action}").as_str()));
    let gone = cli.json(&["automation", "step-rm", &step, "--yes", "--json"]);
    assert_eq!(gone["draft"]["kind"].as_str(), Some("action"), "a deleted row still names its draft: {gone}");

    let renamed = cli.json(&["automation", "update", &a, "--name", "B", "--json"]);
    assert!(renamed.get("draft").is_none(), "a name is not part of a version: {renamed}");
    let shelved = cli.json(&["automation", "action-update", &action, "--name", "uno", "--json"]);
    assert!(shelved.get("draft").is_none(), "{shelved}");
}

/// **`action-update --one-at-a-time` says whether an action takes one run at a time.** It is kept in
/// a version, so the answer names the action's draft and `action-save` puts it in the next version;
/// `off` turns it back. A built-in's action is Amenbo's, so it is refused there.
#[test]
fn an_action_is_set_to_take_one_run_at_a_time_in_its_draft() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");
    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);

    let (told, _) = cli.run(&["automation", "action-update", &action, "--one-at-a-time", "on"]);
    assert!(told.contains(&format!("Action {action} takes one run at a time")), "{told}");
    assert!(told.contains(&format!("`amenbo automation action-save {action}`")), "{told}");
    let (inside, _) = cli.run(&["automation", "action-show", &action]);
    assert!(inside.contains("one run at a time — "), "{inside}");

    let first = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(first["automation_action_version"]["version"].as_i64(), Some(1), "{first}");
    let saved = cli.json(&["automation", "action-show", &action, "--saved", "--json"]);
    assert_eq!(saved["action"]["one_at_a_time"], serde_json::json!(true), "the version holds it: {saved}");

    let off = cli.json(&["automation", "action-update", &action, "--one-at-a-time", "off", "--json"]);
    assert_eq!(off["automation_action"]["one_at_a_time"], serde_json::json!(false), "{off}");
    assert_eq!(off["draft"]["kind"].as_str(), Some("action"), "{off}");
    assert_eq!(off["draft"]["save"].as_str(), Some(format!("amenbo automation action-save {action}").as_str()));
    let saved = cli.json(&["automation", "action-show", &action, "--saved", "--json"]);
    assert_eq!(saved["action"]["one_at_a_time"], serde_json::json!(true), "the saved version is untouched: {saved}");
    let second = cli.json(&["automation", "action-save", &action, "--json"]);
    assert_eq!(second["automation_action_version"]["version"].as_i64(), Some(2), "{second}");
    let saved = cli.json(&["automation", "action-show", &action, "--saved", "--json"]);
    assert_eq!(saved["action"]["one_at_a_time"], serde_json::json!(false), "{saved}");

    let both = cli.json(&["automation", "action-update", &action, "--name", "uno", "--one-at-a-time", "on", "--json"]);
    assert_eq!(both["automation_action"]["name"].as_str(), Some("uno"), "{both}");
    assert_eq!(both["automation_action"]["one_at_a_time"], serde_json::json!(true), "{both}");

    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");
    let builtin = id_str(&cli.json(&["automation", "show", &a, "--json"])["placements"][0]["placement"]["action_id"]);
    let (err, code) = cli.run_err(&["automation", "action-update", &builtin, "--one-at-a-time", "on", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("built into Amenbo"), "{err}");
}

/// A built-in's action is Amenbo's, one version already, so its placement is not moved and the
/// action is neither saved nor thrown back by hand.
#[test]
fn a_built_in_is_not_saved_or_moved_by_hand() {
    let cli = Cli::new();
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "A", "--failures-to", "human", "--json"]), "automation");
    let take = a_start(&cli, &a, "take_task");
    let (err, code) = cli.run_err(&["automation", "place-version", &take, "1", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("built into Amenbo"), "{err}");

    let builtin = id_str(&cli.json(&["automation", "show", &a, "--json"])["placements"][0]["placement"]["action_id"]);
    let (err, code) = cli.run_err(&["automation", "action-save", &builtin, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("built into Amenbo"), "{err}");
    let (err, code) = cli.run_err(&["automation", "action-discard", &builtin, "--yes", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("built into Amenbo"), "{err}");
}

// ───────────────────────────── running one ─────────────────────────────

/// An automation that launches as it stands: the built-in that takes a task, with one there for it to
/// take, then one action of one step that works on it, then the built-in that closes it — every way
/// out decided and an agent chosen for the step where it is placed. Answers the automation's id, the
/// action's placement and the step's.
fn a_launchable(cli: &Cli) -> (String, String, String) {
    let (a, placement, step, _) = a_picture(cli, true);
    (a, placement, step)
}

/// [`a_launchable`], saved — a launch starts from the newest saved version.
fn a_saved_launchable(cli: &Cli) -> (String, String, String) {
    let (a, placement, step) = a_launchable(cli);
    saved(cli, &a);
    (a, placement, step)
}

/// Save the automation as its next version.
fn saved(cli: &Cli, a: &str) {
    cli.json(&["automation", "save", a, "--json"]);
}

/// Let the automation have two runs going at once: the role it was born with made one of two, saved,
/// since the runs under way are measured against its newest saved version.
fn room_for_two(cli: &Cli, a: &str) {
    let born = born_role(cli, a);
    cli.json(&["automation", "role-update", &born, "--headcount", "2", "--json"]);
    saved(cli, a);
}

/// [`a_launchable`], with the placement of its entry handed back too, and a task for it to take only
/// where one is asked for.
fn a_picture(cli: &Cli, with_task: bool) -> (String, String, String, String) {
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "Do one", "--failures-to", "human", "--json"]), "automation");
    if with_task {
        let born = born_role(cli, &a);
        let t = id_str(&cli.json(&["task", "add", "--title", "one", "--project", &p, "--role", &born, "--json"])["task"]["id"]);
        cli.finish_creating(&t);
    }
    // The role it was born with starts its round at the built-in that takes a task (`AMB-D-1123`), set
    // to take any task of the role that is ready.
    let take = a_start(cli, &a, "take_task");
    cli.json(&["automation", "cfg-set", &take, "--name", "絞り込み", "--status", "todo", "--json"]);
    let (action, step) = an_action(cli, &p, "work", "work on it");
    // The step inside leaves the action by its done way out — the launch check asks the picture
    // inside an action the same question it asks the automation's.
    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);
    let placement = id_of(
        &cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]),
        "automation_placement",
    );
    cli.json(&["automation", "agent-set", &placement, "--step", &step, "--agent", "claude", "--json"]);
    // Every way out of a reachable spot is answered for, and the task taken is closed before the run
    // ends (`AMB-D-967`) — the two things the launch check asks about the picture.
    let close = id_of(
        &cli.json(&["automation", "place-add", &a, "--builtin", "close_task", "--json"]),
        "automation_placement",
    );
    cli.json(&["automation", "edge-add", "--from", &format!("{take}:着手した"), "--to", &placement, "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{placement}:"), "--to", &close, "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{close}:"), "--done", "--json"]);
    (a, placement, step, take)
}

/// A launch makes a run, and the run is the record every later command names.
///
/// **Nothing is claimed about the workspace.** A terminal cannot see what is on screen, so the launch
/// says nothing about it rather than refusing a launch the reader can see perfectly well — and the run
/// waits for whatever opens its first step.
#[test]
fn a_launch_makes_a_run_and_the_run_is_what_pause_and_cancel_name() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);

    let started = cli.json(&["automation", "start", &a, "--json"]);
    assert_eq!(started["automation_run"]["status"].as_str(), Some("running"));
    let run = id_of(&started, "automation_run");

    // A running run pauses at the end of the action under way, so what comes back is the asking rather
    // than the pause.
    let paused = cli.json(&["automation", "pause", &run, "--json"]);
    assert_eq!(paused["automation_run"]["state"].as_str(), Some("asked"));

    // Still going, so a plain cancel is refused (`AMB-D-1002`), naming both ways on.
    let (refused, code) = cli.run_err(&["automation", "cancel", &run, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("only a paused run is canceled"), "{refused}");
    assert!(refused.contains(&format!("automation pause {run}")), "{refused}");
    assert!(refused.contains(&format!("automation cancel {run} --force")), "{refused}");

    let canceled = cli.json(&["automation", "cancel", &run, "--force", "--json"]);
    assert_eq!(canceled["automation_run"]["status"].as_str(), Some("canceled"));
    assert!(canceled["automation_run"]["stopped_reason"].is_null(), "a cancel carries no reason");
}

/// **A run is asked to pause before its next task** (`AMB-D-1019`), by its id. Asked again, it is
/// answered as it stands, still asked, and a whole project is no longer something to ask.
#[test]
fn pause_before_next_task_asks_the_run() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let run = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    let project = cli.json(&["automation", "run-show", &run, "--json"])["run"]["project_id"].to_string();

    let asked = cli.json(&["automation", "pause", &run, "--before-next-task", "--json"]);
    assert_eq!(asked["automation_run"]["run"].to_string(), run, "{asked}");
    assert_eq!(asked["automation_run"]["state"].as_str(), Some("asked"), "{asked}");
    let shown = cli.json(&["automation", "run-show", &run, "--json"]);
    assert_eq!(shown["run"]["status"].as_str(), Some("running"), "{shown}");
    assert_eq!(shown["run"]["pause_before_next_task"].as_bool(), Some(true), "{shown}");
    assert_eq!(shown["run"]["pause_requested"].as_bool(), Some(false), "{shown}");

    let again = cli.json(&["automation", "pause", &run, "--before-next-task", "--json"]);
    assert_eq!(again["automation_run"]["state"].as_str(), Some("asked"), "{again}");

    let (refused, code) = cli.run_err(&["automation", "pause", "--before-next-task", "--project", &project, "--json"]);
    assert_ne!(code, 0, "{refused}");

    cli.json(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **How many are in a role is changed on the launch alone** (`AMB-D-1015`, `AMB-D-1124`): the launch
/// holds its own headcount beside the definition, which stays as it was saved. Lowered below the runs
/// under way, the seats go as their runs finish a task rather than at once; put back, the launch is at
/// the definition again. None and past the cap are refused, the refusal of none naming the way to stop
/// the role instead. Stopping the role once its task is done leaves the headcount as it was, and taking
/// it up again lifts the stop. A launch or a role that does not exist is not_found (`AMB-D-986`).
#[test]
fn a_launch_holds_its_own_headcount_and_a_role_of_it_is_stopped_and_taken_up_again() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    room_for_two(&cli, &a);
    let role = id_str(&cli.json(&["automation", "role-list", &a, "--json"])["roles"][0]["id"]);
    let first = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&first["automation_run"]["launch_id"]);
    let run = id_of(&first, "automation_run");
    let second = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");

    let (text, _) = cli.run(&["automation", "run-show", &run]);
    assert!(text.contains(&format!("launch {launch}")), "a run names its launch: {text}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["count"].as_u64(), Some(1), "{shown}");
    let at = &shown["roles"][0];
    assert_eq!(id_str(&at["role_id"]), role, "{shown}");
    assert_eq!(at["defined"].as_u64(), Some(2), "{shown}");
    assert_eq!(at["headcount"].as_u64(), Some(2), "{shown}");
    assert_eq!(at["under_way"].as_array().map(Vec::len), Some(2), "{shown}");

    // Lowered below the runs under way: no run is stopped, one seat is still to go.
    let set = cli.json(&["automation", "launch-headcount-set", &launch, "--role", &role, "--headcount", "1", "--json"]);
    assert_eq!(set["automation_launch_role"]["headcount"].as_u64(), Some(1), "{set}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["roles"][0]["defined"].as_u64(), Some(2), "the definition is left as it is: {shown}");
    assert_eq!(shown["roles"][0]["headcount"].as_u64(), Some(1), "{shown}");
    assert_eq!(shown["roles"][0]["to_let_go"].as_u64(), Some(1), "{shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains(&format!("role {role}  defined 2  this launch 1  2 under way  1 to let go")), "{text}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["roles"][0]["headcount"].as_u64(), Some(2), "the role as defined: {listed}");

    let (refused, code) = cli.run_err(&["automation", "launch-headcount-set", &launch, "--role", &role, "--headcount", "0", "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("launch-role-hold"), "none names the way to stop the role: {refused}");
    let cap = amenbo_core::model::MAX_ROLE_HEADCOUNT;
    let (refused, code) =
        cli.run_err(&["automation", "launch-headcount-set", &launch, "--role", &role, "--headcount", &(cap + 1).to_string(), "--json"]);
    assert_ne!(code, 0, "past the cap is refused: {refused}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["roles"][0]["headcount"].as_u64(), Some(1), "a refusal changes nothing: {shown}");

    let reset = cli.json(&["automation", "launch-headcount-reset", &launch, "--role", &role, "--json"]);
    assert_eq!(reset["automation_launch_role"]["headcount"].as_u64(), Some(2), "{reset}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["roles"][0]["to_let_go"].as_u64(), Some(0), "the seat to go is called off: {shown}");

    let held = cli.json(&["automation", "launch-role-hold", &launch, "--role", &role, "--json"]);
    assert_eq!(held["automation_launch_role"]["held"].as_bool(), Some(true), "{held}");
    assert_eq!(held["automation_launch_role"]["headcount"].as_u64(), Some(2), "the headcount stays: {held}");
    assert!(held["runs_ended"].is_array(), "{held}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("stops once its task is done"), "{text}");
    let released = cli.json(&["automation", "launch-role-release", &launch, "--role", &role, "--json"]);
    assert_eq!(released["automation_launch_role"]["held"].as_bool(), Some(false), "{released}");
    assert_eq!(released["automation_launch_role"]["headcount"].as_u64(), Some(2), "{released}");

    let (err, code) = cli.run_err(&["automation", "launch-show", "999999", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");
    let (err, code) = cli.run_err(&["automation", "launch-role-hold", "999999", "--role", &role, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");
    let (err, code) = cli.run_err(&["automation", "launch-headcount-set", &launch, "--role", "999999", "--headcount", "2", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "a role that does not exist: {err}");

    for r in [&run, &second] {
        cli.run(&["automation", "cancel", r, "--force", "--json"]);
    }
}

/// **The most runs that go at once is set on the automation and changed on the launch alone**
/// (`AMB-D-1145`): `update --run-limit` writes it on the draft, which the launch copies once saved, and
/// `--no-run-limit` takes it off. The launch holds its own beside the definition: changed, set to none and
/// put back, the definition stays as it was saved. Out of 1 to 100 is refused with nothing changed, and a
/// launch that does not exist is not_found (`AMB-D-986`).
#[test]
fn the_most_runs_at_once_is_set_on_the_automation_and_changed_on_the_launch_alone() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);

    let set = cli.json(&["automation", "update", &a, "--run-limit", "2", "--json"]);
    assert_eq!(set["automation"]["run_limit"].as_u64(), Some(2), "{set}");
    let cap = amenbo_core::model::MAX_RUN_LIMIT;
    for out_of_range in ["0".to_string(), (cap + 1).to_string()] {
        let (refused, code) = cli.run_err(&["automation", "update", &a, "--run-limit", &out_of_range, "--json"]);
        assert_ne!(code, 0, "{refused}");
        assert!(refused.contains("invalid"), "{refused}");
    }
    let (refused, code) = cli.run_err(&["automation", "update", &a, "--run-limit", "2", "--no-run-limit", "--json"]);
    assert_ne!(code, 0, "the two are not given together: {refused}");
    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(shown["automation"]["run_limit"].as_u64(), Some(2), "a refusal changes nothing: {shown}");
    saved(&cli, &a);

    let first = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&first["automation_run"]["launch_id"]);
    let run = id_of(&first, "automation_run");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["run_limit"].as_u64(), Some(2), "the launch copies the saved version's: {shown}");
    assert_eq!(shown["defined_run_limit"].as_u64(), Some(2), "{shown}");

    let set = cli.json(&["automation", "launch-limit-set", &launch, "--limit", "1", "--json"]);
    assert_eq!(set["automation_launch"]["run_limit"].as_u64(), Some(1), "{set}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["run_limit"].as_u64(), Some(1), "{shown}");
    assert_eq!(shown["defined_run_limit"].as_u64(), Some(2), "the definition is left as it is: {shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("at most 1 at once  (defined: 2)"), "{text}");

    for out_of_range in ["0".to_string(), (cap + 1).to_string()] {
        let (refused, code) = cli.run_err(&["automation", "launch-limit-set", &launch, "--limit", &out_of_range, "--json"]);
        assert_ne!(code, 0, "{refused}");
        assert!(refused.contains("invalid"), "{refused}");
    }
    let (refused, code) = cli.run_err(&["automation", "launch-limit-set", &launch, "--json"]);
    assert_ne!(code, 0, "a limit or none is named: {refused}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["run_limit"].as_u64(), Some(1), "a refusal changes nothing: {shown}");

    let none = cli.json(&["automation", "launch-limit-set", &launch, "--no-limit", "--json"]);
    assert!(none["automation_launch"]["run_limit"].is_null(), "{none}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("no limit on runs at once  (defined: 2)"), "{text}");

    let reset = cli.json(&["automation", "launch-limit-reset", &launch, "--json"]);
    assert_eq!(reset["automation_launch"]["run_limit"].as_u64(), Some(2), "back at the definition: {reset}");

    let off = cli.json(&["automation", "update", &a, "--no-run-limit", "--json"]);
    assert!(off["automation"]["run_limit"].is_null(), "{off}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["run_limit"].as_u64(), Some(2), "the launch keeps its own until the next: {shown}");
    assert_eq!(shown["defined_run_limit"].as_u64(), Some(2), "the draft is not saved yet: {shown}");

    let (err, code) = cli.run_err(&["automation", "launch-limit-set", "999999", "--limit", "2", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");
    let (err, code) = cli.run_err(&["automation", "launch-limit-reset", "999999", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");

    cli.run(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **The ranking of the roles is changed on the launch alone** (`AMB-D-1267`): the launch copies the
/// saved version's, `launch-priority-set` turns it on or off and orders the roles for that launch with the
/// definition left as it is — `launch-show` says both — and `launch-priority-reset` puts it back. An order
/// that names a role twice or one not of the automation is refused with nothing written; --on with --off,
/// or none of the three, is refused by the command line; a launch that does not exist is not_found.
#[test]
fn the_ranking_of_the_roles_is_changed_on_the_launch_alone() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let role = id_str(&cli.json(&["automation", "role-list", &a, "--json"])["roles"][0]["id"]);

    let first = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&first["automation_run"]["launch_id"]);
    let run = id_of(&first, "automation_run");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["prioritized"], serde_json::json!(false), "the launch copies the saved version's: {shown}");
    assert_eq!(shown["defined_prioritized"], serde_json::json!(false), "{shown}");
    assert_eq!(shown["priority_order"], serde_json::json!([role.parse::<i64>().unwrap()]), "{shown}");
    assert_eq!(shown["defined_priority_order"], shown["priority_order"], "{shown}");
    assert_eq!(shown["roles"][0]["priority"].as_u64(), Some(1), "{shown}");

    let on = cli.json(&["automation", "launch-priority-set", &launch, "--on", "--order", &role, "--json"]);
    assert_eq!(on["automation_launch_ranking"]["launch"]["on"], serde_json::json!(true), "{on}");
    assert_eq!(on["automation_launch_ranking"]["defined"]["on"], serde_json::json!(false), "{on}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["prioritized"], serde_json::json!(true), "{shown}");
    assert_eq!(shown["defined_prioritized"], serde_json::json!(false), "the definition is left as it is: {shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains(&format!("ranked role {role}  (defined: not ranked)")), "{text}");
    assert!(text.contains("  #1"), "{text}");
    let defined = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(defined["prioritized"], serde_json::json!(false), "the automation is left as it is: {defined}");

    for refused_order in [format!("{role},{role}"), format!("{role},999999")] {
        let (refused, code) = cli.run_err(&["automation", "launch-priority-set", &launch, "--off", "--order", &refused_order, "--json"]);
        assert_ne!(code, 0, "{refused}");
        assert!(refused.contains("invalid"), "{refused}");
    }
    let (refused, code) = cli.run_err(&["automation", "launch-priority-set", &launch, "--on", "--off", "--json"]);
    assert_ne!(code, 0, "the two are not given together: {refused}");
    let (refused, code) = cli.run_err(&["automation", "launch-priority-set", &launch, "--json"]);
    assert_ne!(code, 0, "one of the three is named: {refused}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["prioritized"], serde_json::json!(true), "a refusal changes nothing: {shown}");

    let off = cli.json(&["automation", "launch-priority-set", &launch, "--off", "--json"]);
    assert_eq!(off["automation_launch_ranking"]["launch"]["on"], serde_json::json!(false), "{off}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("not ranked  (defined: not ranked)"), "{text}");
    assert!(!text.contains("  #1"), "the place is said only while ranked: {text}");

    cli.json(&["automation", "launch-priority-set", &launch, "--on", "--json"]);
    let reset = cli.json(&["automation", "launch-priority-reset", &launch, "--json"]);
    assert_eq!(reset["automation_launch_ranking"]["launch"]["on"], serde_json::json!(false), "back at the definition: {reset}");

    let (err, code) = cli.run_err(&["automation", "launch-priority-set", "999999", "--on", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");
    let (err, code) = cli.run_err(&["automation", "launch-priority-reset", "999999", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");

    cli.run(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **A pending start waits for the most runs at once as a task does** (`AMB-D-1259`, `AMB-D-1260`): a
/// trigger aimed at a role started by a trigger writes its pending start while the launch is at its
/// limit, and `launch-show` names the start among what the role waits for and says the role waits for
/// the limit — on the text and on `--json` (`at_run_limit`). Lifted, the role no longer waits for it.
#[test]
fn launch_show_says_a_pending_start_waits_for_the_most_runs_at_once() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, placement, step) = a_launchable(&cli);
    // A second role, started by a trigger, whose round starts at a placement of the same action and ends
    // where it leaves it.
    let action = id_str(
        &cli.json(&["automation", "show", &a, "--json"])["placements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| id_str(&p["placement"]["id"]) == placement)
            .unwrap()["action"]["id"],
    );
    let entry = id_of(&cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]), "automation_placement");
    cli.json(&["automation", "agent-set", &entry, "--step", &step, "--agent", "claude", "--json"]);
    cli.json(&["automation", "edge-add", "--from", &format!("{entry}:"), "--done", "--json"]);
    let started = id_of(
        &cli.json(&["automation", "role-add", &a, "--name", "Bob", "--starts-by", "trigger", "--entry", &entry, "--json"]),
        "automation_role",
    );
    let trigger = id_of(
        &cli.json(&[
            "automation", "trigger", &a, "--every", "60", "--name", "Inbox", "--role", &started, "--title", "Look over the inbox", "--json",
        ]),
        "automation_trigger",
    );
    saved(&cli, &a);

    // The role started by a task takes the one run the launch lets go at once.
    let first = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&first["automation_run"]["launch_id"]);
    let run = id_of(&first, "automation_run");
    cli.json(&["automation", "launch-limit-set", &launch, "--limit", "1", "--json"]);
    // A trigger's first time is counted from when it was written, so it is made due at once here.
    rusqlite::Connection::open(cli.home.join("store.sqlite"))
        .unwrap()
        .execute(
            "UPDATE automation_trigger SET next_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
            [trigger.parse::<i64>().unwrap()],
        )
        .unwrap();
    // No command fires a trigger, so it is fired on the store, as the app's watch would.
    {
        let paths = amenbo_core::config::Paths::at(cli.home.clone());
        let mut store = amenbo_core::Store::open_at(paths).expect("the store");
        let by = amenbo_core::ops::automation_run::Launcher {
            default_agent: None,
            startable: None,
            models: amenbo_core::ops::automation_run::nothing_asked(),
            workspace_open: None,
            by: None,
        };
        let fired = store.automation_trigger_fire(trigger.parse().unwrap(), &by, None).expect("fire");
        assert!(
            matches!(fired, Some(amenbo_core::ops::automation_run::Fired::PendingStart(_))),
            "a pending start is written at the limit"
        );
    }

    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    let role = shown["roles"].as_array().unwrap().iter().find(|r| id_str(&r["role_id"]) == started).expect("the role");
    assert_eq!(role["waiting"].as_u64(), Some(1), "{shown}");
    assert_eq!(role["first_waiting"][0]["kind"].as_str(), Some("pending_start"), "{shown}");
    assert_eq!(role["first_waiting"][0]["title"].as_str(), Some("Look over the inbox"), "{shown}");
    assert_eq!(role["at_run_limit"].as_bool(), Some(true), "the start waits for room: {shown}");
    let busy = shown["roles"].as_array().unwrap().iter().find(|r| id_str(&r["role_id"]) != started).expect("the other");
    assert_eq!(busy["at_run_limit"].as_bool(), Some(false), "nothing of it is waiting: {shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("1 waiting to be taken: start from 'Inbox': Look over the inbox"), "{text}");
    assert!(text.contains("waiting: the limit of 1 runs at once is reached"), "{text}");

    cli.json(&["automation", "launch-limit-set", &launch, "--no-limit", "--json"]);
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    let role = shown["roles"].as_array().unwrap().iter().find(|r| id_str(&r["role_id"]) == started).expect("the role");
    assert_eq!(role["at_run_limit"].as_bool(), Some(false), "no limit to wait for: {shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(!text.contains("runs at once is reached"), "{text}");

    cli.run(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **A step does not pause or force-cancel its own run** (`AMB-D-1020`): typed in a step's terminal, both
/// are refused, naming why and that a person can stop the run from its pane. Aimed at another run, they
/// go through as they would outside a step.
#[test]
fn inside_a_step_its_own_run_is_not_paused_or_force_canceled() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    room_for_two(&cli, &a);
    let own = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    let other = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    // No watch opens a step here, so the run's first one — the built-in that takes a task — is opened
    // on the store, as the app's watch would.
    let step = {
        let run: i64 = own.parse().unwrap();
        let paths = amenbo_core::config::Paths::at(cli.home.clone());
        let mut store = amenbo_core::Store::open_at(paths).expect("the store");
        let entry = store.automation_run_defs(run).expect("defs").into_iter().find(|d| !d.role_ids().is_empty()).expect("an entry");
        match store.automation_step_open(run, entry.key(), None).expect("open") {
            amenbo_core::ops::automation_step::Opened::Carried { run_step_id, .. } => run_step_id.to_string(),
            _ => panic!("the entry takes a task and is carried out"),
        }
    };
    let inside = [("AMENBO_AUTOMATION_STEP", step.as_str())];

    for args in [
        vec!["automation", "pause", &own, "--json"],
        vec!["automation", "pause", &own, "--before-next-task", "--json"],
        vec!["automation", "cancel", &own, "--force", "--json"],
    ] {
        let (refused, code) = cli.run_env_err(&inside, &args);
        assert_eq!(code, 2, "{args:?}: {refused}");
        assert!(refused.contains("unable to finish its work"), "{args:?}: {refused}");
        assert!(refused.contains("from its pane"), "{args:?}: {refused}");
    }
    let shown = cli.json(&["automation", "run-show", &own, "--json"]);
    assert_eq!(shown["run"]["status"].as_str(), Some("running"), "{shown}");
    assert_eq!(shown["run"]["pause_requested"].as_bool(), Some(false), "{shown}");
    assert_eq!(shown["run"]["pause_before_next_task"].as_bool(), Some(false), "{shown}");

    for args in [
        vec!["automation", "pause", &other, "--json"],
        vec!["automation", "pause", &other, "--before-next-task", "--json"],
        vec!["automation", "cancel", &other, "--force", "--json"],
    ] {
        let (out, code) = cli.run_env(&inside, &args);
        assert_eq!(code, 0, "{args:?}: {out}");
    }

    cli.json(&["automation", "cancel", &own, "--force", "--json"]);
}

/// **A person stops a launch from the terminal** (`AMB-D-1154`), as closing its pane does: each run of
/// it still going is force-canceled, and `launch-show` reads the launch as ended. Inside a step — an AI
/// step's terminal or a script step's program — it is refused whichever launch it names, and nothing is
/// stopped. A launch that has ended already is refused, and one that does not exist is not_found.
#[test]
fn a_person_stops_a_launch_and_a_step_does_not() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let started = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&started["automation_run"]["launch_id"]);
    let run = id_of(&started, "automation_run");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["status"].as_str(), Some("running"), "{shown}");

    // No watch opens a step here, so the run's first one is opened on the store, as the app's watch
    // would.
    let step = {
        let run: i64 = run.parse().unwrap();
        let paths = amenbo_core::config::Paths::at(cli.home.clone());
        let mut store = amenbo_core::Store::open_at(paths).expect("the store");
        let entry = store.automation_run_defs(run).expect("defs").into_iter().find(|d| !d.role_ids().is_empty()).expect("an entry");
        match store.automation_step_open(run, entry.key(), None).expect("open") {
            amenbo_core::ops::automation_step::Opened::Carried { run_step_id, .. } => run_step_id.to_string(),
            _ => panic!("the entry takes a task and is carried out"),
        }
    };
    for var in ["AMENBO_AUTOMATION_STEP", "AMENBO_RUN_STEP"] {
        let (refused, code) = cli.run_env_err(&[(var, step.as_str())], &["automation", "launch-stop", &launch, "--json"]);
        assert_eq!(code, 2, "{var}: {refused}");
        assert!(refused.contains("refused inside a step"), "{var}: {refused}");
        assert!(refused.contains("closing its pane"), "{var}: {refused}");
    }
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["status"].as_str(), Some("running"), "a refusal stops nothing: {shown}");

    let stopped = cli.json(&["automation", "launch-stop", &launch, "--json"]);
    assert_eq!(stopped["automation_launch"]["status"].as_str(), Some("ended"), "{stopped}");
    assert_eq!(stopped["runs_ended"].as_array().map(Vec::len), Some(1), "{stopped}");
    assert_eq!(id_str(&stopped["runs_ended"][0]), run, "{stopped}");
    assert_eq!(stopped["triggers_off"], serde_json::json!([]), "{stopped}");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["status"].as_str(), Some("ended"), "{shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains(&format!("Launch {launch} — ended")), "{text}");
    let ran = cli.json(&["automation", "run-show", &run, "--json"]);
    assert_eq!(ran["run"]["status"].as_str(), Some("canceled"), "{ran}");

    let (refused, code) = cli.run_err(&["automation", "launch-stop", &launch, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("has ended"), "{refused}");
    let (err, code) = cli.run_err(&["automation", "launch-stop", "999999", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_found"), "{err}");
}

/// **Stopping a launch with --stop-triggers switches off the triggers that lead to it** (`AMB-D-1277`),
/// as closing its pane with its triggers stopped too does: the ones on are switched off in the same
/// write and named in `triggers_off`, and one already off is left out. Without the flag they are left
/// on and `triggers_off` is empty. Inside a step it is refused as a plain stop is, and no trigger is
/// switched off.
#[test]
fn stopping_a_launch_with_stop_triggers_switches_its_triggers_off() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_launchable(&cli);
    let on = id_of(&cli.json(&["automation", "trigger", &a, "--every", "60", "--title", "Look over the inbox", "--json"]), "automation_trigger");
    let off = id_of(&cli.json(&["automation", "trigger", &a, "--every", "30", "--title", "Check daily", "--json"]), "automation_trigger");
    cli.json(&["automation", "trigger", "--trigger", &off, "--off", "--json"]);
    saved(&cli, &a);
    let enabled = |id: &str| -> Option<bool> {
        let shown = cli.json(&["automation", "show", &a, "--json"]);
        let triggers = shown["automation"]["triggers"].as_array().cloned().unwrap_or_default();
        triggers.iter().find(|t| id_str(&t["id"]) == id).and_then(|t| t["enabled"].as_bool())
    };

    // Without the flag, the triggers are left as they are.
    let started = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&started["automation_run"]["launch_id"]);
    let (text, code) = cli.run(&["automation", "launch-stop", &launch]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(&format!("✓ Launch {launch} stopped — 1 run(s) ended")), "{text}");
    assert!(!text.contains("trigger(s)"), "{text}");
    assert_eq!(enabled(&on), Some(true), "a plain stop leaves the trigger on");

    let started = cli.json(&["automation", "start", &a, "--json"]);
    let launch = id_str(&started["automation_run"]["launch_id"]);
    let run = id_of(&started, "automation_run");
    let step = {
        let run: i64 = run.parse().unwrap();
        let paths = amenbo_core::config::Paths::at(cli.home.clone());
        let mut store = amenbo_core::Store::open_at(paths).expect("the store");
        let entry = store.automation_run_defs(run).expect("defs").into_iter().find(|d| !d.role_ids().is_empty()).expect("an entry");
        match store.automation_step_open(run, entry.key(), None).expect("open") {
            amenbo_core::ops::automation_step::Opened::Carried { run_step_id, .. } => run_step_id.to_string(),
            _ => panic!("the entry takes a task and is carried out"),
        }
    };
    let (refused, code) =
        cli.run_env_err(&[("AMENBO_AUTOMATION_STEP", step.as_str())], &["automation", "launch-stop", &launch, "--stop-triggers", "--json"]);
    assert_eq!(code, 2, "{refused}");
    assert!(refused.contains("refused inside a step"), "{refused}");
    assert_eq!(enabled(&on), Some(true), "a refused stop switches no trigger off");
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["status"].as_str(), Some("running"), "{shown}");

    let stopped = cli.json(&["automation", "launch-stop", &launch, "--stop-triggers", "--json"]);
    assert_eq!(stopped["automation_launch"]["status"].as_str(), Some("ended"), "{stopped}");
    assert_eq!(stopped["runs_ended"].as_array().map(Vec::len), Some(1), "{stopped}");
    let switched: Vec<String> = stopped["triggers_off"].as_array().expect("triggers_off").iter().map(id_str).collect();
    assert_eq!(switched, vec![on.clone()], "only the one that was on: {stopped}");
    assert_eq!(enabled(&on), Some(false));
    assert_eq!(enabled(&off), Some(false));

    let back = cli.json(&["automation", "trigger", "--trigger", &on, "--on", "--json"]);
    assert_eq!(back["automation_trigger"]["enabled"], serde_json::json!(true), "{back}");
}

/// **A task filed inside a step says which step it was filed in** — in an AI step's terminal, which
/// names its step in `AMENBO_AUTOMATION_STEP`, and in a script step's program, which names it in
/// `AMENBO_RUN_STEP` instead. Filed outside every run, or under a step this store has no row for, it
/// says none, and the filing is not refused for it.
#[test]
fn a_task_filed_inside_a_step_remembers_the_step() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let run: i64 = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run").parse().unwrap();
    let open = || amenbo_core::Store::open_at(amenbo_core::config::Paths::at(cli.home.clone())).expect("the store");
    // No watch opens a step here, so the run's first one is opened on the store, as the app's watch would.
    let step = {
        let mut store = open();
        let entry = store.automation_run_defs(run).expect("defs").into_iter().find(|d| !d.role_ids().is_empty()).expect("an entry");
        match store.automation_step_open(run, entry.key(), None).expect("open") {
            amenbo_core::ops::automation_step::Opened::Carried { run_step_id, .. } => run_step_id,
            _ => panic!("the entry takes a task and is carried out"),
        }
    };
    let p = cli.a_project();
    let step_text = step.to_string();
    let filed = |env: &[(&str, &str)], title: &str| -> i64 {
        let t = cli.json_env(env, &["task", "add", "--title", title, "--project", &p, "--json"]);
        id_str(&t["task"]["id"]).parse().unwrap()
    };
    let by_agent = filed(&[("AMENBO_AUTOMATION_STEP", &step_text)], "AI のステップで立てた");
    let by_script = filed(&[("AMENBO_RUN", &run.to_string()), ("AMENBO_RUN_STEP", &step_text)], "スクリプトで立てた");
    let outside = cli.json(&["task", "add", "--title", "外で立てた", "--project", &p, "--json"]);
    let outside: i64 = id_str(&outside["task"]["id"]).parse().unwrap();
    let unknown = filed(&[("AMENBO_RUN_STEP", "999999")], "知らないステップで立てた");

    let store = open();
    let made_in = |id: i64| store.task(id).expect("read").expect("the task").made_in_run_step_id;
    assert_eq!(made_in(by_agent), Some(step), "an AI step's terminal names its step");
    assert_eq!(made_in(by_script), Some(step), "a script step's program names its step");
    assert_eq!(made_in(outside), None, "a terminal outside every run names none");
    assert_eq!(made_in(unknown), None, "a step this store has no row for is dropped");
    let steps = store.automation_run_steps(run).expect("read");
    assert!(steps.iter().any(|s| s.id == step), "the run is read off the step");
    drop(store);

    cli.json(&["automation", "cancel", &run.to_string(), "--force", "--json"]);
}

/// **Only a failure is waiting to be seen** (`AMB-D-989`): a run a person stopped needs nobody, so
/// saying it has been seen is refused, and its account says nothing about being seen. That a failure
/// takes the mark, with whoever set it, is held by the core's own tests — a terminal has no way to make
/// a run fail on purpose.
#[test]
fn only_a_failed_run_is_acknowledged() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);
    let run = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    cli.json(&["automation", "cancel", &run, "--force", "--json"]);

    let (refused, code) = cli.run_err(&["automation", "acknowledge", &run, "--json"]);
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("only a failed run"), "{refused}");

    let (shown, _) = cli.run(&["automation", "run-show", &run]);
    assert!(shown.contains("status: canceled"), "{shown}");
    assert!(!shown.contains("acknowledged:"), "a cancel is not waiting on anyone: {shown}");
}

/// **A start with nothing to take makes no run** where the round starts at a take_task, which always
/// waits for a task: nothing is marked on the automation, and `show` says nothing of a wait — the
/// launch stands open, and the app starts a run in it once a task turns up. What each role waits for
/// is read on the launch (`launch-show`), and a task still being created is named as waiting on a
/// person. There is no `stop-waiting`, since the automation as a whole waits for nothing.
#[test]
fn a_start_with_nothing_to_take_makes_no_run_and_shows_the_wait_on_the_launch() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _, _) = a_picture(&cli, false);
    saved(&cli, &a);

    let started = cli.json(&["automation", "start", &a, "--json"]);
    assert!(started["automation_run"].is_null(), "no run is made: {started}");
    assert!(started["automation"].get("waits_for_task_since").is_none(), "{started}");
    let launch = id_str(&started["launch_id"]);
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(!text.contains("waiting for a task"), "{text}");
    let (text, _) = cli.run(&["automation", "start", &a]);
    assert!(text.contains(&format!("automation launch-show {launch}")), "the start names where to read the wait: {text}");

    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    let role = &shown["roles"][0];
    assert_eq!(role["waiting"].as_u64(), Some(0), "{shown}");
    assert_eq!(role["first_waiting"].as_array().map(Vec::len), Some(0), "{shown}");
    assert!(role["held_back"].is_null(), "nothing is held back with no task at all: {shown}");

    // A task of the role still being created waits on a person, and is counted on the launch alone.
    let project = id_str(&cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"]);
    let born = born_role(&cli, &a);
    cli.json(&["task", "add", "--title", "not ready yet", "--project", &project, "--role", &born, "--json"]);
    let shown = cli.json(&["automation", "launch-show", &launch, "--json"]);
    assert_eq!(shown["roles"][0]["waiting"].as_u64(), Some(0), "{shown}");
    assert_eq!(shown["roles"][0]["held_back"]["drafts"].as_u64(), Some(1), "{shown}");
    assert!(shown["roles"][0]["awaits_person"].is_null(), "its creator has it in hand, so the pane counts none: {shown}");
    let (text, _) = cli.run(&["automation", "launch-show", &launch]);
    assert!(text.contains("waiting on a person: 1 task(s) still being created"), "{text}");

    let (refused, code) = cli.run_err(&["automation", "stop-waiting", &a]);
    assert_ne!(code, 0, "the command is gone: {refused}");
}

/// **A run waiting for room says so** on `run-show`: two runs come to an action that takes one run at a
/// time, and the one that came second waits behind the first, naming the action. The first has nobody
/// ahead of it, and a run that is no longer running waits for nothing.
#[test]
fn run_show_says_when_a_run_is_waiting_for_room() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, placement, _, _) = a_picture(&cli, true);
    let action = id_str(
        &cli.json(&["automation", "show", &a, "--json"])["placements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| id_str(&p["placement"]["id"]) == placement)
            .unwrap()["action"]["id"],
    );
    cli.json(&["automation", "action-update", &action, "--one-at-a-time", "on", "--json"]);
    saved_with_its_action(&cli, &a, &placement);
    room_for_two(&cli, &a);
    let first = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    let project = cli.json(&["automation", "run-show", &first, "--json"])["run"]["project_id"].to_string();
    let born = born_role(&cli, &a);
    let t = id_str(&cli.json(&["task", "add", "--title", "two", "--project", &project, "--role", &born, "--json"])["task"]["id"]);
    cli.finish_creating(&t);
    let second = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    // No watch opens a step here, so where each run's round starts — the built-in that takes a task — is opened on
    // the store, as the app's watch would. Both then stand before the action.
    {
        let paths = amenbo_core::config::Paths::at(cli.home.clone());
        let mut store = amenbo_core::Store::open_at(paths).expect("the store");
        for run in [&first, &second] {
            let run: i64 = run.parse().unwrap();
            let entry = store.automation_run_defs(run).expect("defs").into_iter().find(|d| !d.role_ids().is_empty()).expect("an entry");
            match store.automation_step_open(run, entry.key(), None).expect("open") {
                amenbo_core::ops::automation_step::Opened::Carried { .. } => {}
                _ => panic!("the entry takes a task and is carried out"),
            }
        }
    }

    let shown = cli.json(&["automation", "run-show", &second, "--json"]);
    assert_eq!(shown["run"]["status"].as_str(), Some("running"), "{shown}");
    assert_eq!(id_str(&shown["waits_for_room"]["action_id"]), action, "{shown}");
    assert_eq!(id_str(&shown["waits_for_room"]["behind"]), first, "{shown}");
    let (text, _) = cli.run(&["automation", "run-show", &second]);
    assert!(
        text.contains(&format!("waiting: for room — action {action} takes one run at a time; behind run {first}")),
        "{text}"
    );
    let shown = cli.json(&["automation", "run-show", &first, "--json"]);
    assert!(shown["waits_for_room"].is_null(), "nobody is ahead of the first: {shown}");

    cli.json(&["automation", "cancel", &second, "--force", "--json"]);
    let shown = cli.json(&["automation", "run-show", &second, "--json"]);
    assert!(shown["waits_for_room"].is_null(), "{shown}");
    let (text, _) = cli.run(&["automation", "run-show", &second]);
    assert!(!text.contains("waiting:"), "{text}");
    cli.json(&["automation", "cancel", &first, "--force", "--json"]);
}

/// **A run picked up after a pause before its next task goes on from the newest saved version**
/// (`AMB-D-1015`), and `run-show` says which version it goes by. A run standing at its entry has run no
/// step yet, and a run points at one version at a time (`AMB-D-1219`): the version it was pointed at
/// before, with no step run on it, leaves no record.
#[test]
fn run_show_names_the_version_a_run_goes_by() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _, take) = a_picture(&cli, false);
    saved(&cli, &a);
    // A start with nothing to take makes no run, so there is one to take as it starts. Taken by
    // somebody else straight after, it leaves the run standing before a take that would wait.
    let project = cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"].to_string();
    let born = born_role(&cli, &a);
    let t = id_str(&cli.json(&["task", "add", "--title", "one", "--project", &project, "--role", &born, "--json"])["task"]["id"]);
    cli.finish_creating(&t);
    let run = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    cli.json(&["task", "status", &t, "in_progress", "--json"]);
    let shown = cli.json(&["automation", "run-show", &run, "--json"]);
    let versions: Vec<Option<i64>> =
        shown["versions"].as_array().unwrap().iter().map(|v| v["version"].as_i64()).collect();
    assert_eq!(versions, vec![Some(1)], "{shown}");
    let (text, _) = cli.run(&["automation", "run-show", &run]);
    assert!(text.contains("goes by: version 1"), "{text}");
    assert!(!text.contains("taken up at"), "{text}");

    cli.json(&["automation", "pause", &run, "--before-next-task", "--json"]);
    cli.json(&["automation", "cfg-set", &take, "--name", "絞り込み", "--status", "in_progress", "--json"]);
    saved(&cli, &a);
    cli.json(&["automation", "resume", &run, "--json"]);

    let shown = cli.json(&["automation", "run-show", &run, "--json"]);
    let versions: Vec<Option<i64>> =
        shown["versions"].as_array().unwrap().iter().map(|v| v["version"].as_i64()).collect();
    assert_eq!(versions, vec![Some(2)], "{shown}");
    assert_eq!(shown["run"]["automation_version"], 2, "{shown}");
    let (text, _) = cli.run(&["automation", "run-show", &run]);
    assert!(text.contains("goes by: version 2"), "{text}");

    cli.json(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **A run folder an older build wrote still reads in `run-show`**: that build kept the run's copies of
/// its steps under their row ids (`defs/<id>.json`), and its round files name a step's copy by that id
/// (`run_def_id`) rather than by version and step. The step is shown by the name its copy holds, with the
/// way out it left through and what it reported.
#[test]
fn run_show_reads_a_run_folder_an_older_build_wrote() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _, _) = a_picture(&cli, false);
    saved(&cli, &a);
    let project = cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"].to_string();
    let born = born_role(&cli, &a);
    let t = id_str(&cli.json(&["task", "add", "--title", "one", "--project", &project, "--role", &born, "--json"])["task"]["id"]);
    cli.finish_creating(&t);
    let run = id_of(&cli.json(&["automation", "start", &a, "--json"]), "automation_run");
    cli.json(&["task", "status", &t, "in_progress", "--json"]);
    let shown = cli.json(&["automation", "run-show", &run, "--json"]);
    let created_at = shown["run"]["created_at"].as_str().unwrap().to_string();

    // A finished round the store holds the row of, and whose steps only the run log holds.
    let seq: i64 = {
        let conn = rusqlite::Connection::open(cli.home.join("store.sqlite")).unwrap();
        conn.query_row(
            "INSERT INTO automation_run_task (run_id, seq, started_at, ended_at, created_at, updated_at)
             SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2, ?2, ?2, ?2 FROM automation_run_task WHERE run_id = ?1
             RETURNING seq",
            rusqlite::params![run.parse::<i64>().unwrap(), created_at],
            |r| r.get(0),
        )
        .unwrap()
    };
    let stamp: String = created_at.chars().filter(char::is_ascii_alphanumeric).collect();
    let folder = cli.home.join("runs").join(format!("{run}-{stamp}"));
    std::fs::create_dir_all(folder.join("defs")).unwrap();
    let copy = serde_json::json!({ "v": 1, "def": {
        "id": 5, "run_id": run.parse::<i64>().unwrap(), "placement_id": 9002, "step_id": 9003,
        "automation_version": 1, "name": "Alice", "agent": "claude", "interactive": false,
        "report_to_task": false, "show_history": false,
        "exits": serde_json::json!([{ "id": 9077, "name": "やった", "outs": [] }]).to_string(),
        "ins": "[]", "cfg": "[]", "roles": "[]",
        "created_at": created_at, "updated_at": created_at
    } });
    std::fs::write(folder.join("defs/5.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
    let step = serde_json::json!({ "v": 1, "kind": "step", "values": [], "step": {
        "id": 9010, "run_id": run.parse::<i64>().unwrap(), "run_def_id": 5, "seq": 1, "exit_id": 9077,
        "report": "山田", "status": "done", "started_at": created_at, "ended_at": created_at,
        "created_at": created_at, "updated_at": created_at
    } });
    std::fs::write(folder.join(format!("round-{seq}.jsonl")), format!("{step}\n")).unwrap();

    let shown = cli.json(&["automation", "run-show", &run, "--json"]);
    let read = shown["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"]["id"] == 9010)
        .expect("the older step reads");
    assert_eq!(read["name"], "Alice", "{shown}");
    assert_eq!(read["automation_version"], 1, "{shown}");
    let (text, _) = cli.run(&["automation", "run-show", &run]);
    assert!(text.contains("Alice  left through \"やった\""), "{text}");
    assert!(text.contains("| 山田"), "{text}");

    cli.json(&["automation", "cancel", &run, "--force", "--json"]);
}

/// **A launch only opens the run** (`AMB-D-1123`): work reaches an automation as a task filed with one
/// of its roles, so `automation start` takes no title, notes, classification or file. Each is refused
/// before anything is started, and the launch with none of them goes through.
#[test]
fn a_launch_takes_nothing_to_hand_over() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_saved_launchable(&cli);

    let brief = cli.home.join("brief.md");
    std::fs::write(&brief, "the login page loses the password field\n").expect("write the brief");
    for (flag, value) in [
        ("--title", "file this"),
        ("--notes", "# a draft"),
        ("--dim", "職能=実装"),
        ("--file", brief.to_str().unwrap()),
    ] {
        let (err, code) = cli.run_err(&["automation", "start", &a, flag, value, "--json"]);
        assert_ne!(code, 0, "{flag} is gone: {err}");
        assert!(err.contains(flag), "the refusal names {flag}: {err}");
    }
    let runs = cli.json(&["automation", "run-list", "--automation", &a, "--json"]);
    assert_eq!(runs["count"].as_u64(), Some(0), "nothing was started: {runs}");

    cli.json(&["automation", "start", &a, "--json"]);
}

/// **With no app up on the store, nothing is started** (`AMB-D-995`). A step's terminal is opened by the
/// app, so a run accepted now would stand `running` with nothing moving until the next launch ended it
/// `crashed`. The refusal says to start the app, and the same launch goes through once it is up.
#[test]
fn a_launch_is_refused_while_the_app_is_not_running() {
    let cli = Cli::new();
    let (a, _, _) = a_saved_launchable(&cli);

    let (err, code) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("app_not_running"), "{err}");
    assert!(err.contains("Start the app"), "the hint says what to do: {err}");
    let runs = cli.json(&["automation", "run-list", "--automation", &a, "--json"]);
    assert_eq!(runs["count"].as_u64(), Some(0), "no run was made: {runs}");

    let app = cli.the_app_up();
    cli.json(&["automation", "start", &a, "--json"]);
    app.release();
    let (err, _) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert!(err.contains("app_not_running"), "an app that quit is no app: {err}");
}

/// The launch check refuses an unfinished automation and names what is missing. It is asked on the
/// save, since a launch starts from a saved version and only one that passes it is saved. Nothing on
/// the building side ever did: a picture is half-built for as long as somebody is drawing it.
#[test]
fn a_save_is_refused_while_a_way_out_has_nothing_after_it() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "Half drawn", "--failures-to", "human", "--json"]), "automation");
    a_start(&cli, &a, "take_task");

    let (err, code) = cli.run_err(&["automation", "save", &a, "--json"]);
    assert_ne!(code, 0, "an unfinished automation is not saved: {err}");
    assert!(err.contains("not_ready"), "{err}");
    assert!(err.contains("nothing is set to happen after"), "it names what is missing: {err}");
    let (err, code) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert_ne!(code, 0, "so it does not launch either: {err}");
}

/// **Where a failed round is filed is said on `add` or `update`** — a person, or one of the automation's
/// own roles by id — and `show` reads it back. Left unsaid, a start is refused and names it; a value
/// that is neither is refused, and a role taken out leaves it unsaid again.
#[test]
fn a_start_is_refused_until_somebody_is_named_to_file_a_failed_round_to() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _, take) = a_picture(&cli, true);
    saved(&cli, &a);

    let shown = cli.json(&["automation", "show", &a, "--json"]);
    assert_eq!(shown["automation"]["failures_to"]["kind"].as_str(), Some("human"), "{shown}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("failed rounds go to a person"), "{text}");

    let unsaid = cli.json(&["automation", "update", &a, "--no-failures-to", "--json"]);
    assert!(unsaid["automation"]["failures_to"].is_null(), "{unsaid}");
    let (err, code) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_ready"), "{err}");
    assert!(err.contains("nobody is chosen to file a failed round to"), "{err}");
    assert!(err.contains("--failures-to"), "the refusal names the way to say it: {err}");
    let runs = cli.json(&["automation", "run-list", "--automation", &a, "--json"]);
    assert_eq!(runs["count"].as_u64(), Some(0), "no run was made: {runs}");

    let (err, code) = cli.run_err(&["automation", "update", &a, "--failures-to", "team", "--json"]);
    assert_ne!(code, 0, "neither a person nor a role: {err}");
    let (_, code) = cli.run_err(&["automation", "update", &a, "--failures-to", "human", "--no-failures-to"]);
    assert_ne!(code, 0, "saying it and leaving it unsaid at once is refused");

    // Every role says where its round starts, or the save is refused (`AMB-D-1123`).
    let role = id_of(
        &cli.json(&["automation", "role-add", &a, "--name", "Review", "--entry", &take, "--json"]),
        "automation_role",
    );
    let set = cli.json(&["automation", "update", &a, "--failures-to", &role, "--json"]);
    assert_eq!(set["automation"]["failures_to"]["kind"].as_str(), Some("role"), "{set}");
    assert_eq!(id_str(&set["automation"]["failures_to"]["role_id"]), role, "{set}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains(&format!("failed rounds go to role {role}  Review")), "{text}");
    saved(&cli, &a);
    cli.json(&["automation", "start", &a, "--json"]);

    cli.json(&["automation", "role-rm", &role, "--yes", "--json"]);
    let after = cli.json(&["automation", "show", &a, "--json"]);
    assert!(after["automation"]["failures_to"].is_null(), "a role taken out is filed nothing: {after}");
}

/// **The classification a failed round's task is filed with is given on `update --failure-dim`**, one
/// axis at a time: an axis named takes the value given in place of its old one, the others keep theirs,
/// and `--no-failure-dim` takes them all off. While an axis the project requires has no value, the save
/// and the start are refused and name the flag; `show` reads the classification back.
#[test]
fn a_failed_rounds_classification_is_given_one_axis_at_a_time_on_update() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _, _) = a_picture(&cli, true);
    let p = id_str(&cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"]);
    cli.json(&["dimension", "add", "--project", &p, "--name", "FailArea", "--json"]);
    cli.json(&["dimension", "value-add", "FailArea", "--name", "core", "--json"]);
    cli.json(&["dimension", "value-add", "FailArea", "--name", "ui", "--json"]);
    cli.json(&["dimension", "update", "FailArea", "--required", "true", "--json"]);
    cli.json(&["dimension", "add", "--project", &p, "--name", "FailKind", "--json"]);
    cli.json(&["dimension", "value-add", "FailKind", "--name", "bug", "--json"]);

    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("failed rounds are filed with no classification"), "{text}");
    let (err, code) = cli.run_err(&["automation", "save", &a, "--json"]);
    assert_ne!(code, 0, "a required axis with no value holds the save: {err}");
    assert!(err.contains("not_ready"), "{err}");
    assert!(err.contains("FailArea"), "{err}");
    assert!(err.contains("--failure-dim"), "the refusal names the way to give it: {err}");

    let one = cli.json(&["automation", "update", &a, "--failure-dim", "FailKind=bug", "--json"]);
    assert_eq!(one["automation"]["failure_values"].as_array().map(Vec::len), Some(1), "{one}");
    let (_, code) = cli.run_err(&["automation", "save", &a, "--json"]);
    assert_ne!(code, 0, "the required axis is still empty");

    let two = cli.json(&["automation", "update", &a, "--failure-dim", "FailArea=core", "--json"]);
    assert_eq!(two["automation"]["failure_values"].as_array().map(Vec::len), Some(2), "the other axis kept its value: {two}");
    saved(&cli, &a);

    let moved = cli.json(&["automation", "update", &a, "--failure-dim", "FailArea=ui", "--json"]);
    assert_eq!(moved["automation"]["failure_values"].as_array().map(Vec::len), Some(2), "a value replaces the axis's old one: {moved}");
    let (text, _) = cli.run(&["automation", "show", &a]);
    assert!(text.contains("failed rounds are filed as FailKind=bug, FailArea=ui"), "{text}");

    let (_, code) = cli.run_err(&["automation", "update", &a, "--failure-dim", "FailArea"]);
    assert_ne!(code, 0, "a pair with no `=` is refused");
    let (_, code) = cli.run_err(&["automation", "update", &a, "--failure-dim", "FailArea=core", "--no-failure-dim"]);
    assert_ne!(code, 0, "giving one and taking them all off at once is refused");

    let none = cli.json(&["automation", "update", &a, "--no-failure-dim", "--json"]);
    assert_eq!(none["automation"]["failure_values"].as_array().map(Vec::len), Some(0), "{none}");
    let (err, code) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("not_ready"), "{err}");
    assert!(err.contains("--failure-dim"), "{err}");

    cli.json(&["automation", "update", &a, "--failure-dim", "FailArea=core", "--json"]);
    cli.json(&["automation", "start", &a, "--json"]);
}

/// **A launch starts from the newest saved version, and a test run tries the draft.** An automation
/// never saved is refused before anything is started, and the refusal names the save; a test run of
/// the same draft needs no save and says it read the draft.
#[test]
fn a_launch_is_refused_until_the_automation_is_saved_and_a_test_run_tries_the_draft() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_launchable(&cli);

    let (err, code) = cli.run_err(&["automation", "start", &a, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("conflict"), "{err}");
    assert!(err.contains("never been saved"), "{err}");
    assert!(err.contains(&format!("automation save {a}")), "the hint names the save: {err}");
    let runs = cli.json(&["automation", "run-list", "--automation", &a, "--json"]);
    assert_eq!(runs["count"].as_u64(), Some(0), "no run was made: {runs}");

    let (shown, code) = cli.run(&["automation", "test-run", &a]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("Test run of the draft, unsaved changes included"), "{shown}");
    let walked = cli.json(&["automation", "test-run", &a, "--json"]);
    assert_eq!(walked["reads"].as_str(), Some("draft"), "{walked}");

    saved(&cli, &a);
    let (out, code) = cli.run(&["automation", "start", &a]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("started from version 1"), "{out}");
}

/// **The task a test run is handed names its folder with `--at`** (`AMB-D-1284`), as a trigger's does:
/// with two folders linked and none named it is refused, and `--at` with no `--title` is refused too,
/// there being no task to work in it.
#[test]
fn a_test_run_files_its_task_in_the_folder_named() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, _, _) = a_launchable(&cli);
    let project = id_str(&cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"]);
    // Beside the folder the project was raised with.
    let second = amenbo_scratch::scratch("test-run-at-second");
    cli.json(&["bind", "--project", &project, "--dir", &second.to_string_lossy(), "--json"]);
    let name = second.file_name().unwrap().to_string_lossy().to_string();

    let walked = cli.json(&["automation", "test-run", &a, "--title", "x", "--at", &name, "--json"]);
    assert_eq!(walked["reads"].as_str(), Some("draft"), "{walked}");
    let (err, code) = cli.run_err(&["automation", "test-run", &a, "--title", "x", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("2 linked folders"), "{err}");
    let (err, code) = cli.run_err(&["automation", "test-run", &a, "--at", &name, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("needs a title"), "{err}");
}

/// Who carries a step out is chosen where its action is placed, ahead of its role's default and
/// Amenbo's: with none of the three naming one the launch is refused and says so, `show` lists the
/// choice at each spot, and `--clear` takes it back.
#[test]
fn a_step_is_carried_out_by_whoever_is_chosen_where_it_is_placed() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, placement, step) = a_launchable(&cli);

    let chosen = cli.json(&[
        "automation", "agent-set", &placement, "--step", &step, "--agent", "codex", "--model", "gpt-5",
        "--json",
    ]);
    assert_eq!(chosen["automation_placement_step"]["agent"].as_str(), Some("codex"));
    assert_eq!(chosen["automation_placement_step"]["model"].as_str(), Some("gpt-5"));
    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert!(shown.contains("carried out by codex (gpt-5)"), "{shown}");
    // The built-in that closes the task is Amenbo's own, so nobody is left unchosen for it
    // (`AMB-D-964`).
    assert!(shown.contains("carried out by Amenbo (built-in close_task)"), "{shown}");
    assert!(!shown.contains("nobody chosen"), "{shown}");

    cli.json(&["automation", "agent-set", &placement, "--step", &step, "--clear", "--json"]);
    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert_eq!(shown.matches("nobody chosen to carry it out").count(), 1, "only the agent's step: {shown}");
    // The launch check is asked on the save, and a draft that fails it is not saved.
    let (err, code) = cli.run_err(&["automation", "save", &a, "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("nobody is chosen to carry out"), "{err}");

    let (err, code) = cli.run_err(&["automation", "agent-set", &placement, "--step", &step, "--json"]);
    assert_eq!(code, 2, "an agent or --clear has to be said: {err}");
}

/// A step nobody chose for where it is placed falls back to the default of the role whose round reaches
/// it: `show` says whose default carries it, and the save passes on it.
#[test]
fn a_step_nobody_chose_for_is_carried_out_by_its_roles_default() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, placement, step, take) = a_picture(&cli, true);
    cli.json(&["automation", "agent-set", &placement, "--step", &step, "--clear", "--json"]);

    // The role's round starts where a task is taken, and it is the only role, so every role has a start
    // the launch check lets through.
    let born = id_str(&cli.json(&["automation", "role-list", &a, "--json"])["roles"][0]["id"]);
    let added = cli.json(&[
        "automation", "role-add", &a, "--name", "実装", "--entry", &take, "--agent", "codex", "--model",
        "gpt-5", "--json",
    ]);
    let role = id_of(&added, "automation_role");
    cli.json(&["automation", "role-rm", &born, "--yes", "--json"]);
    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert!(shown.contains(&format!("carried out by codex (gpt-5)  — role {role} 実装's default")), "{shown}");
    assert!(!shown.contains("nobody chosen to carry it out"), "{shown}");
    cli.json(&["automation", "save", &a, "--json"]);
}

/// A step neither the placement nor its role chose for falls back to the agent chosen for the project,
/// and `show` says that is whose it is — never the one a pane was last opened with.
#[test]
fn a_step_nobody_chose_for_is_carried_out_by_the_projects_agent() {
    let cli = Cli::new();
    let _app = cli.the_app_up();
    let (a, placement, step) = a_launchable(&cli);
    cli.json(&["automation", "agent-set", &placement, "--step", &step, "--clear", "--json"]);
    let project = id_str(&cli.json(&["automation", "show", &a, "--json"])["automation"]["project_id"]);
    let project: i64 = project.parse().unwrap();

    // What the app's Project settings write: the agent this project's panes and steps are given.
    let file = cli.home.join("config.json");
    let mut config = amenbo_core::config::Config::load(&file);
    config.remember_agent(project, "codex");
    config.last_agent = Some("claude".to_string());
    config.save(&file).unwrap();

    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert!(shown.contains("carried out by codex  — the project's agent (Amenbo's default)"), "{shown}");
    assert!(!shown.contains("nobody chosen to carry it out"), "{shown}");
}

/// **A role is defined in an automation by the ids the other commands hand back**: its round starts at
/// a placement, its agent and model are defaults, `role-list` and `show` read it back, and it goes into
/// the draft and out again.
#[test]
fn a_role_is_defined_listed_changed_and_taken_out() {
    let cli = Cli::new();
    let (_, a, _, placement) = an_automation(&cli);

    let added = cli.json(&[
        "automation", "role-add", &a, "--name", "レビュー", "--icon", "eye", "--entry", &placement,
        "--agent", "codex", "--model", "gpt-5", "--json",
    ]);
    let role = id_of(&added, "automation_role");
    assert_eq!(added["automation_role"]["entry_placement_id"].to_string(), placement);
    assert_eq!(added["draft"]["kind"].as_str(), Some("automation"), "it goes into the draft: {added}");

    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(2), "after the one it was born with: {listed}");
    assert_eq!(listed["roles"][0]["name"].as_str(), Some("Aの係"), "named after it: {listed}");
    assert_eq!(listed["roles"][1]["agent"].as_str(), Some("codex"));
    let (shown, code) = cli.run(&["automation", "show", &a]);
    assert_eq!(code, 0, "{shown}");
    assert!(
        shown.contains(&format!("role {role}  レビュー  1 in it  starts by a task  icon eye  starts at placement {placement}  agent codex (gpt-5)")),
        "{shown}"
    );

    let changed = cli.json(&["automation", "role-update", &role, "--clear-agent", "--clear-entry", "--json"]);
    assert!(changed["automation_role"]["agent"].is_null() && changed["automation_role"]["model"].is_null(), "{changed}");
    assert!(changed["automation_role"]["entry_placement_id"].is_null(), "{changed}");
    let (err, code) = cli.run_err(&["automation", "role-update", &role, "--model", "opus", "--json"]);
    assert_ne!(code, 0, "a model is named beside an agent: {err}");
    let (err, code) = cli.run_err(&["automation", "role-add", &a, "--name", "x", "--model", "opus", "--json"]);
    assert_eq!(code, 2, "clap asks for the agent beside the model: {err}");

    cli.json(&["automation", "role-rm", &role, "--yes", "--json"]);
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(1), "{listed}");
    let born = id_str(&listed["roles"][0]["id"]);
    let (err, code) = cli.run_err(&["automation", "role-rm", &born, "--yes", "--json"]);
    assert_ne!(code, 0, "the last role is not taken out: {err}");
    let listed = cli.json(&["automation", "role-list", &a, "--json"]);
    assert_eq!(listed["count"].as_u64(), Some(1), "{listed}");
}

/// **How a role's round starts is written with `--starts-by`** (`task` or `trigger`): left out, it is
/// a task; switching it takes away where the round starts unless `--entry` comes with it; and a role
/// failed rounds are filed to cannot start by a trigger.
#[test]
fn a_role_is_given_how_its_round_starts() {
    let cli = Cli::new();
    let (_, a, _, placement) = an_automation(&cli);

    let by_task = cli.json(&["automation", "role-add", &a, "--name", "Alice", "--entry", &placement, "--json"]);
    assert_eq!(by_task["automation_role"]["starts_by"].as_str(), Some("task"), "a task unless given: {by_task}");
    let by_trigger = cli.json(&["automation", "role-add", &a, "--name", "Bob", "--starts-by", "trigger", "--json"]);
    assert_eq!(by_trigger["automation_role"]["starts_by"].as_str(), Some("trigger"), "{by_trigger}");
    let bob = id_of(&by_trigger, "automation_role");
    let (listed, code) = cli.run(&["automation", "role-list", &a]);
    assert_eq!(code, 0, "{listed}");
    assert!(listed.contains("Alice  1 in it  starts by a task"), "{listed}");
    assert!(listed.contains(&format!("{bob}  Bob  1 in it  starts by a trigger")), "{listed}");

    let alice = id_of(&by_task, "automation_role");
    let switched = cli.json(&["automation", "role-update", &alice, "--starts-by", "trigger", "--json"]);
    assert_eq!(switched["automation_role"]["starts_by"].as_str(), Some("trigger"), "{switched}");
    assert!(switched["automation_role"]["entry_placement_id"].is_null(), "switching takes the start away: {switched}");
    let back = cli.json(&[
        "automation", "role-update", &alice, "--starts-by", "task", "--entry", &placement, "--json",
    ]);
    assert_eq!(back["automation_role"]["starts_by"].as_str(), Some("task"), "{back}");
    assert_eq!(back["automation_role"]["entry_placement_id"].to_string(), placement, "--entry given with it stays: {back}");

    cli.json(&["automation", "update", &a, "--failures-to", &alice, "--json"]);
    let (err, code) = cli.run_err(&["automation", "role-update", &alice, "--starts-by", "trigger", "--json"]);
    assert_ne!(code, 0, "the role failed rounds are filed to takes a task: {err}");
    let (err, code) = cli.run_err(&["automation", "role-add", &a, "--name", "Carol", "--starts-by", "schedule"]);
    assert_eq!(code, 2, "clap knows only task and trigger: {err}");
}

/// **A task is worked under a role by the id `role-list` hands back**: set on add, read back by `task
/// show`, taken off with `--clear-role`, and taken off the task when the role itself is taken out.
#[test]
fn a_task_is_worked_under_a_role_its_project_defines() {
    let cli = Cli::new();
    let (p, a, _, _) = an_automation(&cli);
    let role = id_of(&cli.json(&["automation", "role-add", &a, "--name", "レビュー", "--json"]), "automation_role");

    let t = cli.json(&["task", "add", "--title", "名前を直す", "--project", &p, "--role", &role, "--json"]);
    let tid = id_str(&t["task"]["id"]);
    assert_eq!(id_str(&t["task"]["role"]["role_id"]), role, "{t}");
    assert_eq!(t["task"]["role"]["name"].as_str(), Some("レビュー"));
    let (shown, code) = cli.run(&["task", "show", &tid]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains(&format!("role: レビュー ({role}) — automation A")), "{shown}");

    let cleared = cli.json(&["task", "update", &tid, "--clear-role", "--json"]);
    assert!(cleared["task"]["role"].is_null(), "{cleared}");
    assert!(cleared["changed"].as_array().unwrap().iter().any(|c| c == "role_id"), "{cleared}");

    cli.json(&["task", "update", &tid, "--role", &role, "--json"]);
    cli.json(&["automation", "role-rm", &role, "--yes", "--json"]);
    let after = cli.json(&["task", "show", &tid, "--json"]);
    assert!(after["role"].is_null(), "a role taken out is no task's role: {after}");
}

/// A script step runs its own program (`AMB-D-1016`), so `show` names the program and its arguments
/// where an agent's step names the agent — never the agent chosen by default where it was placed.
#[test]
fn a_script_step_is_shown_carried_out_by_its_program() {
    let cli = Cli::new();
    // A program is registered by its full path, and Windows only counts a path with its drive as one.
    let program = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/bin/echo" };
    let (p, a, _, _) = an_automation(&cli);
    let action = id_of(
        &cli.json(&["automation", "action-add", "--project", &p, "--name", "run it", "--json"]),
        "automation_action",
    );
    let step = id_of(
        &cli.json(&[
            "automation", "step-add", &action, "--name", "run it", "--program", program, "--arg",
            "--verbose", "--arg", "hello", "--json",
        ]),
        "automation_step",
    );
    cli.json(&["automation", "action-entry-set", &action, "--step", &step, "--json"]);
    cli.json(&["automation", "place-add", &a, "--action", &action, "--json"]);

    let (shown, _) = cli.run(&["automation", "show", &a]);
    assert!(shown.contains(&format!("run it  carried out by a script: {program} --verbose hello")), "{shown}");
    assert!(!shown.contains("run it  carried out by claude"), "{shown}");
}

/// The two verbs a step's own agent types refuse outside a step, and say why.
///
/// **There is no "the current step" to fall back on.** Several runs go at once, so a command that
/// guessed would put one step's report on another's record — and the guess would look like it worked.
#[test]
fn the_verbs_a_step_types_refuse_outside_a_step() {
    let cli = Cli::new();

    for args in [
        vec!["automation", "step-out", "12=done", "--json"],
        vec!["automation", "step-done", "--report", "did it", "--json"],
    ] {
        let (err, code) = cli.run_err(&args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains("this is not a step of a run"), "{args:?}: {err}");
    }
}

/// A step execution named by the environment is read from there and nowhere else — and one that names
/// no row is refused rather than falling back to whatever is newest.
#[test]
fn a_step_execution_that_does_not_exist_is_refused_rather_than_guessed_at() {
    let cli = Cli::new();
    let (err, code) = cli.run_env_err(
        &[("AMENBO_AUTOMATION_STEP", "9999")],
        &["automation", "step-done", "--report", "did it", "--json"],
    );
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("9999"), "it names the row it was pointed at: {err}");
}

/// **Inside a step, every command is typed as it is outside a run** (`AMB-D-1011`) — what moves a
/// task, what writes a decision, and what builds an automation alike. Nothing is refused for being
/// typed in a step's terminal.
#[test]
fn inside_a_step_what_was_once_refused_goes_through() {
    let cli = Cli::new();
    cli.run(&["init", "--name", "tester"]);
    // What the AI reaches is the bound project, so the task is filed there.
    let p = cli.bound_project();
    let t = id_str(&cli.json(&["task", "add", "--title", "one", "--project", &p, "--json"])["task"]["id"]);
    cli.finish_creating(&t);

    for args in [
        vec!["--actor", "ai", "task", "status", &t, "in_progress", "--json"],
        vec!["--actor", "ai", "decision", "add", "--title", "why", "--json"],
        vec!["automation", "add", "--project", &p, "--name", "one", "--json"],
    ] {
        let (out, code) = cli.run_env(&[("AMENBO_AUTOMATION_STEP", "1")], &args);
        assert_eq!(code, 0, "{args:?}: {out}");
    }
    let shown = cli.json(&["task", "show", &t, "--json"]);
    assert_eq!(shown["status"], "in_progress", "{shown}");
}

/// The reading verbs answer inside a step, so the agent carrying it out can see where it stands — and
/// the action layer is among them, because the prompts moved there. `show` alone would hand back the
/// placements and nothing of what stands at one.
#[test]
fn inside_a_step_the_reading_verbs_still_answer() {
    let cli = Cli::new();
    let p = cli.a_project();
    let a = id_of(&cli.json(&["automation", "add", "--project", &p, "--name", "one", "--failures-to", "human", "--json"]), "automation");
    let (action, _) = an_action(&cli, &p, "Review", "review it");

    for args in [
        vec!["automation", "list", "--project", &p, "--json"],
        vec!["automation", "show", &a, "--json"],
        vec!["automation", "action-list", "--project", &p, "--json"],
        vec!["automation", "action-show", &action, "--json"],
        vec!["automation", "run-list", "--automation", &a, "--json"],
    ] {
        let (out, code) = cli.run_env(&[("AMENBO_AUTOMATION_STEP", "1")], &args);
        assert_eq!(code, 0, "{args:?}: {out}");
    }
}

/// **Inside a step, a task's edges and fields can be changed** (`AMB-D-1011`), on any task in the
/// project as outside a run — a step that files several tasks orders them and hangs them on their
/// premise.
#[test]
fn inside_a_step_a_tasks_edges_and_fields_can_be_changed() {
    let cli = Cli::new();
    cli.run(&["init", "--name", "tester"]);
    // What the AI reaches is the bound project, so the tasks are filed there.
    let p = cli.bound_project();
    let t = id_str(&cli.json(&["task", "add", "--title", "one", "--project", &p, "--json"])["task"]["id"]);
    let u = id_str(&cli.json(&["task", "add", "--title", "two", "--project", &p, "--json"])["task"]["id"]);
    let d = id_str(&cli.json(&["decision", "add", "--project", &p, "--title", "why", "--json"])["decision"]["id"]);
    cli.json(&["dimension", "add", "--project", &p, "--name", "Area", "--json"]);
    cli.json(&["dimension", "value-add", "Area", "--name", "core", "--json"]);
    let (tr, ur) = (task_ref(&t), task_ref(&u));

    for args in [
        vec!["--actor", "ai", "task", "depend", &tr, "--on", &ur, "--json"],
        vec!["--actor", "ai", "task", "undepend", &tr, "--on", &ur, "--json"],
        vec!["--actor", "ai", "decision", "link", &d, &tr, "--json"],
        vec!["--actor", "ai", "decision", "link", &d, &tr, "--unlink", "--json"],
        vec!["--actor", "ai", "dimension", "set", &tr, "Area", "core", "--json"],
        vec!["--actor", "ai", "dimension", "unset", &tr, "Area", "core", "--json"],
        vec!["--actor", "ai", "task", "update", &tr, "--priority", "high", "--json"],
    ] {
        let (err, code) = cli.run_env_err(&[("AMENBO_AUTOMATION_STEP", "1")], &args);
        assert_eq!(code, 0, "{args:?}: {err}");
    }
    let shown = cli.json(&["task", "show", &t, "--json"]);
    assert_eq!(shown["priority"], "high", "{shown}");
}

/// **Inside a step, `agent --json` is the step's own entry** (`AMB-T-5385`): the folder sends every
/// step's fresh session there first, and the whole entry is about a mailbox a step does not work. The
/// two verbs that hand the work back come in full; `--full` still answers with everything.
#[test]
fn inside_a_step_the_entry_is_the_steps_own() {
    let cli = Cli::new();
    let (out, code) = cli.run_env(&[("AMENBO_AUTOMATION_STEP", "1")], &["agent", "--json"]);
    assert_eq!(code, 0, "{out}");
    let entry: serde_json::Value = serde_json::from_str(&out).expect("json");
    assert_eq!(entry["mode"], "step", "{out}");
    assert!(entry.get("agentCycle").is_none(), "none of the mailbox comes with it: {out}");
    let names: Vec<&str> =
        entry["commands"].as_array().expect("commands").iter().filter_map(|c| c["name"].as_str()).collect();
    assert_eq!(names, ["automation step-out", "automation step-done"]);

    let (out, code) = cli.run_env(&[("AMENBO_AUTOMATION_STEP", "1")], &["agent", "--json", "--full"]);
    assert_eq!(code, 0, "{out}");
    let full: serde_json::Value = serde_json::from_str(&out).expect("json");
    assert_eq!(full["mode"], "personal", "--full is asked for on purpose");

    let (out, _) = cli.run_env(&[], &["agent", "--json"]);
    let outside: serde_json::Value = serde_json::from_str(&out).expect("json");
    assert!(outside.get("agentCycle").is_some(), "outside a step the entry is the whole one");
}

/// **A step says how long it is expected to take** with `--expected-minutes`, is put back on the
/// default with `--clear-expected-minutes`, and a time outside 1 to 360 minutes is refused.
#[test]
fn a_step_says_how_long_it_is_expected_to_take() {
    let cli = Cli::new();
    let p = cli.a_project();
    let action = id_of(&cli.json(&["automation", "action-add", "--project", &p, "--name", "A", "--json"]), "automation_action");
    let added = cli.json(&[
        "automation", "step-add", &action, "--name", "write", "--prompt", "write it", "--expected-minutes", "20", "--json",
    ]);
    assert_eq!(added["automation_step"]["expected_minutes"].as_i64(), Some(20), "{added}");
    let step = id_of(&added, "automation_step");

    let updated = cli.json(&["automation", "step-update", &step, "--expected-minutes", "45", "--json"]);
    assert_eq!(updated["automation_step"]["expected_minutes"].as_i64(), Some(45), "{updated}");
    let cleared = cli.json(&["automation", "step-update", &step, "--clear-expected-minutes", "--json"]);
    assert!(cleared["automation_step"]["expected_minutes"].is_null(), "back on the default: {cleared}");

    let (err, code) = cli.run_err(&["automation", "step-update", &step, "--expected-minutes", "361", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("1 to 360 minutes"), "{err}");
    let (err, code) = cli.run_err(&[
        "automation", "step-update", &step, "--expected-minutes", "5", "--clear-expected-minutes", "--json",
    ]);
    assert_ne!(code, 0, "the two say opposite things: {err}");
}

/// **A step is put in a clean room** with `step-add --clean-room` and switched with
/// `step-update --clean-room true|false`, as `--interactive` is (`AMB-D-1227`). It can be interactive
/// too. clap refuses it next to `--program`, and core refuses it on a script step unless the same
/// update takes the script off.
#[test]
fn a_step_is_put_in_a_clean_room_and_taken_out_of_it() {
    let cli = Cli::new();
    let p = cli.a_project();
    let action = id_of(&cli.json(&["automation", "action-add", "--project", &p, "--name", "A", "--json"]), "automation_action");
    let added = cli.json(&[
        "automation", "step-add", &action, "--name", "draft", "--prompt", "write it", "--clean-room", "--interactive",
        "--work-dir", "folder", "--json",
    ]);
    assert_eq!(added["automation_step"]["clean_room"].as_bool(), Some(true), "{added}");
    assert_eq!(added["automation_step"]["interactive"].as_bool(), Some(true), "{added}");
    let step = id_of(&added, "automation_step");

    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains("clean room — hands it none of the task, the run or its settings"), "{shown}");

    // What the step says of `show_*` is not shown in a clean room: it is handed none of them anyway.
    let quiet = cli.json(&[
        "automation", "step-add", &action, "--name", "quiet", "--prompt", "say nothing", "--clean-room", "--no-history",
        "--no-task-notes", "--json",
    ]);
    assert_eq!(quiet["automation_step"]["show_history"].as_bool(), Some(false), "{quiet}");
    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(!shown.contains("no history"), "{shown}");
    assert!(!shown.contains("no task notes"), "{shown}");
    // Out of the room, what it says of `show_*` is shown again.
    cli.json(&["automation", "step-update", &id_of(&quiet, "automation_step"), "--clean-room", "false", "--json"]);
    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains("no history"), "{shown}");
    assert!(shown.contains("no task notes"), "{shown}");

    let off = cli.json(&["automation", "step-update", &step, "--clean-room", "false", "--json"]);
    assert_ne!(off["automation_step"]["clean_room"].as_bool(), Some(true), "{off}");
    let on = cli.json(&["automation", "step-update", &step, "--clean-room", "true", "--json"]);
    assert_eq!(on["automation_step"]["clean_room"].as_bool(), Some(true), "{on}");

    let program = if cfg!(windows) { r"C:\Windows\System32\cmd.exe" } else { "/bin/echo" };
    let (err, code) = cli.run_err(&[
        "automation", "step-add", &action, "--name", "run", "--program", program, "--clean-room", "--json",
    ]);
    assert_ne!(code, 0, "a script is no clean room: {err}");
    let (err, code) = cli.run_err(&["automation", "step-update", &step, "--clean-room", "true", "--program", program, "--json"]);
    assert_ne!(code, 0, "a script is no clean room: {err}");

    let script = id_of(
        &cli.json(&["automation", "step-add", &action, "--name", "run", "--program", program, "--json"]),
        "automation_step",
    );
    let (err, code) = cli.run_err(&["automation", "step-update", &script, "--clean-room", "true", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("is a script"), "{err}");
    let moved = cli.json(&["automation", "step-update", &script, "--clean-room", "true", "--clear-script", "--json"]);
    assert_eq!(moved["automation_step"]["clean_room"].as_bool(), Some(true), "{moved}");
    assert!(moved["automation_step"]["script"].is_null(), "{moved}");
}

/// **A clean room step's files say where they go inside the room** (`AMB-D-1240`): `port-add` and
/// `step-file-add` take `--room-path` as they make the port or the file, and `port-update` and
/// `step-file-update` take it and `--clear-room-path` after. Core does the checking: an empty path, an
/// absolute one, a `..`, two paths of one step that overlap and a step not run in a clean room are
/// refused, and a refused path leaves no port or file behind. Outputs of different ways out may name
/// the same file, but not one where the other makes a folder (`AMB-D-1245`). action-show writes the
/// path on the line, and `action-save` is refused until every file of the step has one.
#[test]
fn a_clean_room_steps_files_say_where_they_go_inside_the_room() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");

    let (err, code) = cli.run_err(&[
        "automation", "step-file-add", "--step", &step, "--name", "spec", "--path", "docs/spec.md", "--room-path",
        "spec.md", "--json",
    ]);
    assert_ne!(code, 0, "a step that is not a clean room is refused: {err}");
    assert!(err.contains("not run in a clean room"), "{err}");
    let files = cli.json(&["automation", "action-show", &action, "--json"]);
    assert!(files["steps"][0]["files"].as_array().is_none_or(|f| f.is_empty()), "nothing is left behind: {files}");
    cli.json(&["automation", "step-update", &step, "--clean-room", "true", "--json"]);

    let input = cli.json(&[
        "automation", "port-add", "--step", &step, "--name", "score", "--kind", "file", "--room-path", "src/score.abc",
        "--json",
    ]);
    assert_eq!(input["automation_port"]["room_path"].as_str(), Some("src/score.abc"), "{input}");
    let input = id_of(&input, "automation_port");
    let file = cli.json(&[
        "automation", "step-file-add", "--step", &step, "--name", "spec", "--path", "docs/spec.md", "--room-path",
        "spec.md", "--json",
    ]);
    assert_eq!(file["automation_step_file"]["room_path"].as_str(), Some("spec.md"), "{file}");
    let file = id_of(&file, "automation_step_file");
    let exit = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]),
        "automation_exit",
    );
    let output = id_of(
        &cli.json(&["automation", "port-add", "--exit", &exit, "--name", "plan", "--kind", "file", "--json"]),
        "automation_port",
    );

    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains(&format!("score  file  optional  in the room: src/score.abc  [{input}]")), "{shown}");
    assert!(shown.contains(&format!("spec  docs/spec.md  in the room: spec.md  [{file}]")), "{shown}");

    let refused: [&[&str]; 7] = [
        &["port-update", output.as_str(), "--room-path", ""],
        &["port-update", output.as_str(), "--room-path", "/tmp/plan.md"],
        &["port-update", output.as_str(), "--room-path", "../plan.md"],
        &["port-update", output.as_str(), "--room-path", "SRC/Score.abc"],
        &["port-update", output.as_str(), "--room-path", "spec.md/plan.md"],
        &["step-file-update", file.as_str(), "--room-path", "src"],
        &["port-add", "--step", step.as_str(), "--name", "notes", "--kind", "value", "--room-path", "spec.md"],
    ];
    for bad in refused {
        let mut args = vec!["automation"];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{bad:?} is refused: {err}");
    }
    let view = cli.json(&["automation", "action-show", &action, "--json"]);
    let inputs: Vec<&str> =
        view["steps"][0]["inputs"].as_array().unwrap().iter().filter_map(|i| i["name"].as_str()).collect();
    assert_eq!(inputs, ["score"], "a refused path leaves no port behind: {view}");

    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);
    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:found"), "--exit-to", "--json"]);
    let (err, code) = cli.run_err(&["automation", "action-save", &action, "--json"]);
    assert_ne!(code, 0, "the output says no path inside the room: {err}");
    assert!(err.contains("the output 'plan'"), "{err}");

    let placed = cli.json(&["automation", "port-update", &output, "--room-path", "out/plan.md", "--json"]);
    assert_eq!(placed["automation_port"]["room_path"].as_str(), Some("out/plan.md"), "{placed}");
    let moved = cli.json(&["automation", "step-file-update", &file, "--room-path", "docs/spec.md", "--json"]);
    assert_eq!(moved["automation_step_file"]["room_path"].as_str(), Some("docs/spec.md"), "{moved}");

    let missed = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "missed", "--json"]),
        "automation_exit",
    );
    let again = id_of(
        &cli.json(&["automation", "port-add", "--exit", &missed, "--name", "plan", "--kind", "file", "--json"]),
        "automation_port",
    );
    for folder in ["out", "out/plan.md/more.md"] {
        let (err, code) = cli.run_err(&["automation", "port-update", &again, "--room-path", folder, "--json"]);
        assert_ne!(code, 0, "{folder} overlaps an output of another way out as a folder: {err}");
    }
    let shared = cli.json(&["automation", "port-update", &again, "--room-path", "out/plan.md", "--json"]);
    assert_eq!(shared["automation_port"]["room_path"].as_str(), Some("out/plan.md"), "{shared}");
    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:missed"), "--exit-to", "--json"]);
    cli.json(&["automation", "action-save", &action, "--json"]);

    let cleared = cli.json(&["automation", "port-update", &output, "--clear-room-path", "--json"]);
    assert!(cleared["automation_port"]["room_path"].is_null(), "{cleared}");
    let cleared = cli.json(&["automation", "step-file-update", &file, "--clear-room-path", "--json"]);
    assert!(cleared["automation_step_file"]["room_path"].is_null(), "{cleared}");
    let (err, code) =
        cli.run_err(&["automation", "port-update", &output, "--room-path", "a.md", "--clear-room-path", "--json"]);
    assert_eq!(code, 2, "clap refuses both at once: {err}");
}

/// **A file output of a clean room step names the file of the room it rewrites in place**
/// (`AMB-D-1245`): `port-add` and `port-update` take `--rewrites <input>` or `--rewrites-file <file>`, by
/// the name the step knows it by, and `port-update --clear-rewrites` takes it off. Core does the
/// checking: a step not run in a clean room, an input carrying a value, a second output of the same way
/// out rewriting the same file and a path of the output's own are refused, and a refused file leaves no
/// port behind. Outputs of different ways out may rewrite the same file.
#[test]
fn a_clean_room_steps_output_names_the_file_it_rewrites() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");
    let input = id_of(
        &cli.json(&["automation", "port-add", "--step", &step, "--name", "score", "--kind", "file", "--json"]),
        "automation_port",
    );
    cli.json(&["automation", "port-add", "--step", &step, "--name", "notes", "--kind", "value", "--json"]);
    let exit = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]),
        "automation_exit",
    );
    let outputs_of = |name: &str| -> Vec<String> {
        let view = cli.json(&["automation", "action-show", &action, "--json"]);
        view["steps"][0]["exits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["exit"]["name"].as_str() == Some(name))
            .and_then(|e| e["outputs"].as_array())
            .map(|o| o.iter().filter_map(|p| p["name"].as_str().map(String::from)).collect())
            .unwrap_or_default()
    };

    let (err, code) = cli.run_err(&[
        "automation", "port-add", "--exit", &exit, "--name", "fixed", "--kind", "file", "--rewrites", "score", "--json",
    ]);
    assert_ne!(code, 0, "a step that is not a clean room is refused: {err}");
    assert!(err.contains("not run in a clean room"), "{err}");
    assert!(outputs_of("found").is_empty(), "a refused file leaves no port behind");

    cli.json(&["automation", "step-update", &step, "--clean-room", "true", "--json"]);
    cli.json(&["automation", "port-update", &input, "--room-path", "src/score.abc", "--json"]);
    let file = id_of(
        &cli.json(&[
            "automation", "step-file-add", "--step", &step, "--name", "spec", "--path", "docs/spec.md", "--room-path",
            "spec.md", "--json",
        ]),
        "automation_step_file",
    );

    let fixed = cli.json(&[
        "automation", "port-add", "--exit", &exit, "--name", "fixed", "--kind", "file", "--rewrites", "score", "--json",
    ]);
    assert_eq!(fixed["automation_port"]["rewrites"], serde_json::json!({ "input": input.parse::<i64>().unwrap() }), "{fixed}");
    assert!(fixed["automation_port"]["room_path"].is_null(), "it says no path of its own: {fixed}");
    let fixed = id_of(&fixed, "automation_port");

    let refused: [(&[&str], &str); 7] = [
        (&["port-add", "--exit", exit.as_str(), "--name", "twin", "--kind", "file", "--rewrites", "score"], "already rewrites that file"),
        (&["port-add", "--exit", exit.as_str(), "--name", "twin", "--kind", "file", "--rewrites", "notes"], "only an input carrying a file"),
        (&["port-add", "--exit", exit.as_str(), "--name", "twin", "--kind", "file", "--rewrites", "nothing"], "no input named 'nothing'"),
        (&["port-add", "--exit", exit.as_str(), "--name", "twin", "--kind", "file", "--rewrites-file", "nothing"], "no file to read named 'nothing'"),
        (&["port-add", "--step", step.as_str(), "--name", "twin", "--kind", "file", "--rewrites", "score"], "only a file output of a step's way out"),
        (&["port-update", input.as_str(), "--rewrites", "score"], "only a file output of a step's way out"),
        (&["port-update", fixed.as_str(), "--room-path", "out/fixed.abc"], "says no path of its own"),
    ];
    for (bad, why) in refused {
        let mut args = vec!["automation"];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{bad:?} is refused: {err}");
        assert!(err.contains(why), "{bad:?}: {err}");
    }
    assert_eq!(outputs_of("found"), ["fixed"], "a refused file leaves no port behind");

    let moved = cli.json(&["automation", "port-update", &fixed, "--rewrites-file", "spec", "--json"]);
    assert_eq!(moved["automation_port"]["rewrites"], serde_json::json!({ "file": file.parse::<i64>().unwrap() }), "{moved}");

    let missed = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "missed", "--json"]),
        "automation_exit",
    );
    let shared = cli.json(&[
        "automation", "port-add", "--exit", &missed, "--name", "fixed", "--kind", "file", "--rewrites-file", "spec",
        "--json",
    ]);
    assert_eq!(shared["automation_port"]["rewrites"], moved["automation_port"]["rewrites"], "another way out may: {shared}");

    let cleared = cli.json(&["automation", "port-update", &fixed, "--clear-rewrites", "--json"]);
    assert!(cleared["automation_port"]["rewrites"].is_null(), "{cleared}");
    let placed = cli.json(&["automation", "port-update", &fixed, "--room-path", "out/fixed.abc", "--json"]);
    assert_eq!(placed["automation_port"]["room_path"].as_str(), Some("out/fixed.abc"), "{placed}");

    let clashing: [&[&str]; 3] = [
        &["port-update", fixed.as_str(), "--rewrites", "score", "--clear-rewrites"],
        &["port-update", fixed.as_str(), "--rewrites", "score", "--rewrites-file", "spec"],
        &["port-add", "--exit", exit.as_str(), "--name", "twin", "--kind", "file", "--rewrites", "score", "--room-path", "a.md"],
    ];
    for bad in clashing {
        let mut args = vec!["automation"];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_eq!(code, 2, "clap refuses {bad:?}: {err}");
    }
}

/// **A file output says where its file is put back and what it is named with** through
/// `port-update --place-at` / `--ext`, and `--clear-place-at` / `--clear-ext` take them off. Core does the
/// checking: an input or a value output is refused them, as are an absolute path, a `..` and an extension
/// without its dot. action-show writes them on the port's line.
#[test]
fn a_file_output_says_where_its_file_goes() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");
    let exit = id_of(
        &cli.json(&["automation", "exit-add", "--step", &step, "--name", "found", "--json"]),
        "automation_exit",
    );
    let out = id_of(
        &cli.json(&["automation", "port-add", "--exit", &exit, "--name", "plan", "--kind", "file", "--json"]),
        "automation_port",
    );

    let placed = cli.json(&["automation", "port-update", &out, "--place-at", "docs/plan.md", "--ext", ".json", "--json"]);
    assert_eq!(placed["automation_port"]["place_at"].as_str(), Some("docs/plan.md"), "{placed}");
    assert_eq!(placed["automation_port"]["ext"].as_str(), Some(".json"), "{placed}");

    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains("→ docs/plan.md") && shown.contains(".json"), "{shown}");

    let cleared = cli.json(&["automation", "port-update", &out, "--clear-place-at", "--clear-ext", "--json"]);
    assert!(cleared["automation_port"]["place_at"].is_null(), "{cleared}");
    assert!(cleared["automation_port"]["ext"].is_null(), "{cleared}");

    let refused: [&[&str]; 4] =
        [&["--place-at", "/etc/plan.md"], &["--place-at", "../plan.md"], &["--place-at", "docs/"], &["--ext", "json"]];
    for bad in refused {
        let mut args = vec!["automation", "port-update", out.as_str()];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{bad:?} is refused: {err}");
    }

    let (err, code) = cli.run_err(&["automation", "port-update", &out, "--ext", ".json", "--clear-ext", "--json"]);
    assert_eq!(code, 2, "the two say opposite things: {err}");

    let value = id_of(
        &cli.json(&["automation", "port-add", "--exit", &exit, "--name", "note", "--kind", "value", "--json"]),
        "automation_port",
    );
    let input = id_of(
        &cli.json(&["automation", "port-add", "--step", &step, "--name", "in", "--kind", "file", "--json"]),
        "automation_port",
    );
    for port in [&value, &input] {
        let (err, code) = cli.run_err(&["automation", "port-update", port, "--place-at", "plan.md", "--json"]);
        assert_ne!(code, 0, "{err}");
        assert!(err.contains("not a file output"), "{err}");
    }

    cli.json(&["automation", "port-update", &out, "--ext", ".json", "--json"]);
    let (err, code) = cli.run_err(&["automation", "port-update", &out, "--kind", "value", "--json"]);
    assert_ne!(code, 0, "{err}");
    let moved = cli.json(&["automation", "port-update", &out, "--kind", "value", "--clear-ext", "--json"]);
    assert_eq!(moved["automation_port"]["kind"].as_str(), Some("value"), "{moved}");
}

/// **A step is handed files to read** through `step-file-add`, rewritten with `step-file-update` and let
/// go with `step-file-rm`. Core does the checking: a name the step already reads a file by, an absolute
/// path and a `..` are refused, and an id that names no file to read is not_found (`AMB-D-986`).
/// action-show writes them on the step, in the draft and, once saved, under --saved.
#[test]
fn a_step_is_handed_files_to_read() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");

    let added = cli.json(&[
        "automation", "step-file-add", "--step", &step, "--name", "spec", "--path", "docs/spec.md", "--json",
    ]);
    assert_eq!(added["automation_step_file"]["name"].as_str(), Some("spec"), "{added}");
    assert_eq!(added["automation_step_file"]["path"].as_str(), Some("docs/spec.md"), "{added}");
    assert_eq!(added["draft"]["id"].as_i64().map(|id| id.to_string()), Some(action.clone()), "{added}");
    let spec = id_of(&added, "automation_step_file");
    let notes = id_of(
        &cli.json(&[
            "automation", "step-file-add", "--step", &step, "--name", "notes", "--path", "notes.md", "--json",
        ]),
        "automation_step_file",
    );

    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains(&format!("reads  spec  docs/spec.md  [{spec}]")), "{shown}");
    assert!(shown.contains(&format!("reads  notes  notes.md  [{notes}]")), "{shown}");
    let view = cli.json(&["automation", "action-show", &action, "--json"]);
    let names: Vec<&str> =
        view["steps"][0]["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(names, ["spec", "notes"], "{view}");

    let updated = cli.json(&[
        "automation", "step-file-update", &spec, "--name", "plan", "--path", "docs/plan.md", "--json",
    ]);
    assert_eq!(updated["automation_step_file"]["name"].as_str(), Some("plan"), "{updated}");
    assert_eq!(updated["automation_step_file"]["path"].as_str(), Some("docs/plan.md"), "{updated}");

    let refused: [&[&str]; 6] = [
        &["step-file-add", "--step", step.as_str(), "--name", "notes", "--path", "other.md"],
        &["step-file-add", "--step", step.as_str(), "--name", "abs", "--path", "/etc/spec.md"],
        &["step-file-add", "--step", step.as_str(), "--name", "up", "--path", "../spec.md"],
        &["step-file-update", spec.as_str(), "--name", "notes"],
        &["step-file-add", "--step", step.as_str(), "--name", "extra", "--path", "extra.md", "--optional"],
        &["step-file-update", spec.as_str(), "--optional", "true"],
    ];
    for bad in refused {
        let mut args = vec!["automation"];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{bad:?} is refused: {err}");
    }

    for args in [
        ["automation", "step-file-update", "99999", "--name", "x", "--json"].as_slice(),
        ["automation", "step-file-rm", "99999", "--yes", "--json"].as_slice(),
    ] {
        let (err, code) = cli.run_err(args);
        assert_ne!(code, 0, "{err}");
        assert!(err.contains("not_found"), "{args:?}: {err}");
    }

    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);
    cli.json(&["automation", "action-save", &action, "--json"]);
    let (saved, _) = cli.run(&["automation", "action-show", &action, "--saved"]);
    assert!(saved.contains(&format!("reads  plan  docs/plan.md  [{spec}]")), "{saved}");

    let (err, code) = cli.run_err(&["automation", "step-file-rm", &notes, "--json"]);
    assert_ne!(code, 0, "it confirms first: {err}");
    let gone = cli.json(&["automation", "step-file-rm", &notes, "--yes", "--json"]);
    assert_eq!(gone["automation_step_file"]["deleted"].as_bool(), Some(true), "{gone}");
    let view = cli.json(&["automation", "action-show", &action, "--json"]);
    let names: Vec<&str> =
        view["steps"][0]["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(names, ["plan"], "{view}");
    let saved = cli.json(&["automation", "action-show", &action, "--saved", "--json"]);
    assert_eq!(saved["steps"][0]["files"].as_array().map(Vec::len), Some(2), "the saved version keeps both: {saved}");
}

/// **A clean room step is handed MCP servers** through `step-mcp-add`, rewritten with `step-mcp-update`
/// and let go with `step-mcp-rm`. Core does the checking: a step that is not a clean room, a name the
/// step already has a server under and the name `amenbo` are refused, and an id that names no server is
/// not_found. action-show writes them on the step, in the draft and, once saved, under --saved.
#[test]
fn a_clean_room_step_is_handed_mcp_servers() {
    let cli = Cli::new();
    let p = cli.a_project();
    let (action, step) = an_action(&cli, &p, "one", "do it");

    let (err, code) = cli.run_err(&[
        "automation", "step-mcp-add", "--step", &step, "--name", "lint", "--command", "lint-mcp", "--json",
    ]);
    assert_ne!(code, 0, "a step that is not a clean room is refused: {err}");
    cli.json(&["automation", "step-update", &step, "--clean-room", "true", "--json"]);

    let added = cli.json(&[
        "automation", "step-mcp-add", "--step", &step, "--name", "lint", "--command", "lint-mcp", "--arg", "--stdio",
        "--tool", "check", "--tool", "explain", "--json",
    ]);
    assert_eq!(added["automation_step_mcp"]["name"].as_str(), Some("lint"), "{added}");
    assert_eq!(added["automation_step_mcp"]["command"].as_str(), Some("lint-mcp"), "{added}");
    assert_eq!(added["automation_step_mcp"]["args"], serde_json::json!(["--stdio"]), "{added}");
    assert_eq!(added["automation_step_mcp"]["tools"], serde_json::json!(["check", "explain"]), "{added}");
    assert_eq!(added["draft"]["id"].as_i64().map(|id| id.to_string()), Some(action.clone()), "{added}");
    let lint = id_of(&added, "automation_step_mcp");
    let docs = id_of(
        &cli.json(&["automation", "step-mcp-add", "--step", &step, "--name", "docs", "--command", "docs-mcp", "--json"]),
        "automation_step_mcp",
    );

    let (shown, _) = cli.run(&["automation", "action-show", &action]);
    assert!(shown.contains(&format!("MCP    lint  lint-mcp --stdio  check, explain  [{lint}]")), "{shown}");
    assert!(shown.contains(&format!("MCP    docs  docs-mcp  every tool  [{docs}]")), "{shown}");
    let view = cli.json(&["automation", "action-show", &action, "--json"]);
    let names: Vec<&str> =
        view["steps"][0]["mcp"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names, ["lint", "docs"], "{view}");

    let updated = cli.json(&[
        "automation", "step-mcp-update", &lint, "--name", "check", "--arg", "--strict", "--clear-tools", "--json",
    ]);
    assert_eq!(updated["automation_step_mcp"]["name"].as_str(), Some("check"), "{updated}");
    assert_eq!(updated["automation_step_mcp"]["command"].as_str(), Some("lint-mcp"), "{updated}");
    assert_eq!(updated["automation_step_mcp"]["args"], serde_json::json!(["--strict"]), "args are written whole: {updated}");
    assert!(updated["automation_step_mcp"].get("tools").is_none(), "every tool again: {updated}");
    let cleared = cli.json(&["automation", "step-mcp-update", &lint, "--clear-args", "--tool", "check", "--json"]);
    assert!(cleared["automation_step_mcp"].get("args").is_none(), "{cleared}");
    assert_eq!(cleared["automation_step_mcp"]["tools"], serde_json::json!(["check"]), "{cleared}");

    let refused: [&[&str]; 3] = [
        &["step-mcp-add", "--step", step.as_str(), "--name", "docs", "--command", "other-mcp"],
        &["step-mcp-add", "--step", step.as_str(), "--name", "amenbo", "--command", "other-mcp"],
        &["step-mcp-update", lint.as_str(), "--name", "docs"],
    ];
    for bad in refused {
        let mut args = vec!["automation"];
        args.extend_from_slice(bad);
        args.push("--json");
        let (err, code) = cli.run_err(&args);
        assert_ne!(code, 0, "{bad:?} is refused: {err}");
    }

    for args in [
        ["automation", "step-mcp-update", "99999", "--name", "x", "--json"].as_slice(),
        ["automation", "step-mcp-rm", "99999", "--yes", "--json"].as_slice(),
    ] {
        let (err, code) = cli.run_err(args);
        assert_ne!(code, 0, "{err}");
        assert!(err.contains("not_found"), "{args:?}: {err}");
    }

    cli.json(&["automation", "edge-add", "--in-action", "--from", &format!("{step}:"), "--exit-to", "--json"]);
    cli.json(&["automation", "action-save", &action, "--json"]);
    let (saved, _) = cli.run(&["automation", "action-show", &action, "--saved"]);
    assert!(saved.contains(&format!("MCP    check  lint-mcp  check  [{lint}]")), "{saved}");

    let (err, code) = cli.run_err(&["automation", "step-mcp-rm", &docs, "--json"]);
    assert_ne!(code, 0, "it confirms first: {err}");
    let gone = cli.json(&["automation", "step-mcp-rm", &docs, "--yes", "--json"]);
    assert_eq!(gone["automation_step_mcp"]["deleted"].as_bool(), Some(true), "{gone}");
    let view = cli.json(&["automation", "action-show", &action, "--json"]);
    let names: Vec<&str> =
        view["steps"][0]["mcp"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names, ["check"], "{view}");
    let saved = cli.json(&["automation", "action-show", &action, "--saved", "--json"]);
    assert_eq!(saved["steps"][0]["mcp"].as_array().map(Vec::len), Some(2), "the saved version keeps both: {saved}");
}

/// **The triggers of a project are held and resumed by hand** (`AMB-D-1275`, `AMB-D-1277`):
/// `trigger-pause` holds the bound project's for an hour, for today or until resumed, and answers with
/// the hold; held again, it keeps when it began. `trigger-resume` takes it away, and answers null once
/// nothing holds them. An AI holds and resumes its own project's only: `--all-projects` is a person's,
/// and so is `--project`. How long is required, once.
#[test]
fn the_triggers_of_a_project_are_held_and_resumed() {
    let cli = Cli::new();
    cli.run(&["init", "--name", "tester"]);
    let pid = cli.bound_project();

    let hour = cli.json(&["automation", "trigger-pause", "--for", "1h", "--json"]);
    assert_eq!(hour["action"], "automation.trigger-pause", "{hour}");
    let hold = &hour["automation_trigger_hold"];
    assert_eq!(id_str(&hold["project_id"]), pid, "{hour}");
    assert!(hold["until"].is_string(), "an hour has an end: {hour}");
    assert_eq!(hold["held_by_kind"], "human", "{hour}");
    let (text, code) = cli.run(&["automation", "trigger-pause", "--for", "today"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(&format!("✓ The triggers of project {pid} are held until ")), "{text}");
    let today = cli.json(&["automation", "trigger-pause", "--for", "today", "--json"]);
    assert_eq!(today["automation_trigger_hold"]["held_at"], hold["held_at"], "a hold moved keeps when it began: {today}");

    // An AI holds its own project's, until it resumes them.
    let mine = cli.json(&["automation", "trigger-pause", "--until-resume", "--actor", "ai", "--json"]);
    assert_eq!(id_str(&mine["automation_trigger_hold"]["project_id"]), pid, "{mine}");
    assert!(mine["automation_trigger_hold"]["until"].is_null(), "{mine}");
    assert_eq!(mine["automation_trigger_hold"]["held_by_kind"], "ai", "{mine}");

    // How long is asked for, and once.
    for args in [
        &["automation", "trigger-pause"][..],
        &["automation", "trigger-pause", "--for", "1h", "--until-resume"][..],
        &["automation", "trigger-pause", "--for", "2h"][..],
    ] {
        let (err, code) = cli.run_err(args);
        assert_eq!(code, 2, "{args:?}: {err}");
    }

    // Every project's is a person's, and so is naming a project.
    for args in [
        &["automation", "trigger-pause", "--for", "1h", "--all-projects", "--actor", "ai", "--json"][..],
        &["automation", "trigger-resume", "--all-projects", "--actor", "ai", "--json"][..],
    ] {
        let (err, code) = cli.run_err(args);
        assert_ne!(code, 0, "{args:?}: {err}");
        assert!(err.contains("ai_guardrail"), "{args:?}: {err}");
    }
    let (err, code) =
        cli.run_err(&["--project", &pid, "automation", "trigger-pause", "--for", "1h", "--actor", "ai", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("out_of_reach"), "{err}");
    let (err, code) = cli.run_err(&["--project", &pid, "automation", "trigger-pause", "--for", "1h", "--all-projects", "--json"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("--all-projects and --project"), "{err}");

    // A person holds every project's, and names a project with --project.
    let all = cli.json(&["automation", "trigger-pause", "--for", "1h", "--all-projects", "--json"]);
    assert!(all["automation_trigger_hold"]["project_id"].is_null(), "{all}");
    let named = cli.json(&["--project", &pid, "automation", "trigger-pause", "--until-resume", "--json"]);
    assert_eq!(id_str(&named["automation_trigger_hold"]["project_id"]), pid, "{named}");

    // Resumed, the project's hold is taken away; asked again, nothing holds them.
    let resumed = cli.json(&["automation", "trigger-resume", "--actor", "ai", "--json"]);
    assert_eq!(resumed["action"], "automation.trigger-resume", "{resumed}");
    assert_eq!(id_str(&resumed["automation_trigger_hold"]["project_id"]), pid, "{resumed}");
    let again = cli.json(&["automation", "trigger-resume", "--actor", "ai", "--json"]);
    assert!(again["automation_trigger_hold"].is_null(), "{again}");
    let (text, code) = cli.run(&["automation", "trigger-resume"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(&format!("Nothing held the triggers of project {pid}")), "{text}");
    let every = cli.json(&["automation", "trigger-resume", "--all-projects", "--json"]);
    assert!(every["automation_trigger_hold"]["project_id"].is_null(), "{every}");
    assert!(every["automation_trigger_hold"].is_object(), "{every}");
}
