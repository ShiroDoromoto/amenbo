//! **What an automation reads for each of its runs stays the same, however many runs go at once**
//! (`AMB-D-1282`). Runs go side by side (`AMB-D-1145`), and the watch, the steps they open, the next run
//! a launch is given and the launch's pane all go over every one of them, again and again. So the work
//! each of them costs is measured here with 1, 10 and 30 runs in the store, by what no machine's speed
//! moves: the statements SQLite is handed, the definitions assembled, and the plan of each statement.
//!
//! **The store grows with the runs**, as one that has been used grows: each automation keeps as many
//! saved versions as there are runs, and the axis its runs are split by holds as many values. A read
//! that went over every version kept, or over every way out of a split, would cost a run more the more
//! runs there are, and the counts below would part.
//!
//! An automation holds at most [`PER_LAUNCH`] of the runs, so 30 of them stand in six automations, each
//! with its own launch (`AMB-D-1122`). A run's own work — the watch's look at it, the step it opens, its
//! card — is the same for each run, so it is compared run for run across 1, 10 and 30. What a launch
//! reads to be given its next run is shared by the runs in it: with 10 and 30 runs every launch holds
//! as many, so the two are compared run for run; the one run alone in its launch pays all of that by
//! itself, so 10 runs may cost each less than it does, never more.
//!
//! **Nor does a launch's pane cost more statements for more roles, or for more tasks waiting for them.** It
//! is read again and again while it is on the screen, so it is measured with 2, 8 and 16 roles, and with
//! 1, 10 and 120 tasks to take in each.
//!
//! **Nor does finished work cost a run anything.** A project keeps its closed tasks and their comments, so
//! what a launch and a step read is measured beside none of them and beside [`FINISHED`], each with the
//! record of the step that worked it, by the steps SQLite's virtual machine takes: one statement that
//! reads a whole table is still one statement.
//!
//! Statements the store issues on its own as a write commits — the change feed, trimmed every few
//! hundred rows written, and the pragmas that hand pages back — are not the automation's, and are not
//! counted.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::trace::{TraceEvent, TraceEventCodes};

use crate::model::{
    ActorKind, Automation, AutomationPictureOwner, DimensionAppliesTo, DimensionCardinality, DimensionRole,
    RunDefKey,
};
use crate::ops::automation::{self, EdgeTarget, NewAutomation, NewRole};
use crate::ops::automation_builtin_split::UNSORTED;
use crate::ops::automation_builtin_take::TAKEN;
use crate::ops::automation_run::{self, nothing_asked, Launcher, Waiting};
use crate::ops::automation_step::Opened;
use crate::ops::dimension::{self, NewDimension};
use crate::ops::test_support::{
    give_to, launch_saved, mk_closed_after, mk_placed, mk_project, mk_task_in, open, room_for, start_at,
};
use crate::query::{ListParams, LISTED_IN_ROLES};
use crate::reach::Reach;
use crate::store_engine::{read, StoreEngine, WriteTx};
use crate::time::Timestamp;

/// The most runs one automation holds here — one fewer than a role may hold (`AMB-D-1122`), so a seat
/// is left free for the launch to be given one more run.
const PER_LAUNCH: usize = 5;

/// How many closed tasks, each with a comment and the record of the step that worked it, the store holds
/// where finished work is measured.
const FINISHED: usize = 20_000;

/// **What SQLite was handed**, as the connection's trace reports it.
#[derive(Default)]
struct Tally {
    /// The statements run — a trigger's own statements are part of the one that fired it.
    statements: usize,
    /// The rows read of the saved versions of automations — one for the newest, however many are kept.
    versions_read: usize,
    /// Each statement run, as it was written, with one run of it with its values in — for its plan.
    seen: BTreeMap<String, String>,
}

/// Whether a statement is one the store issues on its own as a write commits, rather than the
/// automation's.
fn the_stores_own(sql: &str) -> bool {
    let sql = sql.trim_start();
    sql.starts_with("PRAGMA")
        || ["change_feed", "feed_reader", "store_meta"].iter().any(|table| sql.contains(table))
}

/// Whether a statement reads the table of saved versions of automations.
fn reads_versions(sql: &str) -> bool {
    sql.contains("FROM automation_version ") || sql.ends_with("FROM automation_version")
}

/// What one part of the work cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    statements: usize,
    versions_read: usize,
    /// Definitions assembled, with a transaction open or not.
    assembled: u64,
}

/// **Runs standing in a store on disk**, every one of them waiting for its agent's step to be opened.
/// On disk, so what is assembled is kept as it is for the app ([`automation_run::run_defs`]).
struct Scene {
    engine: StoreEngine,
    tally: Arc<Mutex<Tally>>,
    project: i64,
    /// Each automation, with the role its runs sit in and its launch.
    launches: Vec<(Automation, i64, i64)>,
    runs: Vec<i64>,
}

impl Scene {
    fn new(runs: usize) -> Scene {
        let dir = amenbo_scratch::scratch("automation-scaling");
        let mut engine = StoreEngine::open(&dir.join("store.db")).expect("a store on disk");
        // Taking a task and opening steps queue activity lines, which a store without a ledger refuses.
        engine.keep_activity_in(dir.join("activity.jsonl"));
        let tally = traced(&mut engine);
        let project = write(&engine, |tx| mk_project(tx, "amenbo"));
        let mut scene = Scene { engine, tally, project, launches: Vec::new(), runs: Vec::new() };
        let mut left = runs;
        while left > 0 {
            let here = left.min(PER_LAUNCH);
            left -= here;
            scene.launch(here, runs);
        }
        scene
    }

    /// **One automation with `here` runs going in one launch**, each stood before its agent's step, the
    /// automation saved `versions` times and split by an axis of `versions` values.
    fn launch(&mut self, here: usize, versions: usize) {
        let n = self.launches.len();
        let (automation, role) = write(&self.engine, |tx| picture(tx, self.project, n, here, versions));
        let claude = ["claude".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&claude),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        let first = write(&self.engine, |tx| launch_saved(tx, automation.id, &by).expect("launch"));
        let launch = first.launch_id.expect("a launch");
        self.before_its_work(first.id);
        for _ in 1..here {
            let next = write(&self.engine, |tx| {
                automation_run::top_up(tx, launch, &watch()).expect("top up").expect("a run in the free seat")
            });
            self.before_its_work(next.id);
        }
        self.launches.push((automation, role, launch));
    }

    /// Open the take and the split of run `run`, which the built-ins carry out on the spot, leaving it
    /// waiting for its agent's step.
    fn before_its_work(&mut self, run: i64) {
        for built_in in ["take", "split"] {
            let at = waiting_for(self.engine.conn(), run);
            let opened = on_run(&self.engine, run, |tx| open(tx, run, at, Some(&[])).expect("open"));
            assert!(matches!(opened, Opened::Carried { .. }), "the {built_in} is carried out, not {opened:?}");
        }
        self.runs.push(run);
    }

    /// What `work` cost.
    fn cost(&self, work: impl FnOnce(&Scene)) -> Cost {
        let before = self.counted();
        work(self);
        let after = self.counted();
        Cost {
            statements: after.statements - before.statements,
            versions_read: after.versions_read - before.versions_read,
            assembled: after.assembled - before.assembled,
        }
    }

    fn counted(&self) -> Cost {
        let tally = self.tally.lock().expect("the tally");
        Cost { statements: tally.statements, versions_read: tally.versions_read, assembled: automation_run::assemblies() }
    }

    /// **The statements seen so far that scan a table**, each with its plan. SQLite's own tables
    /// (`sqlite_sequence`, a row for each table) are not the store's, and a row inserted by its values
    /// alone is left out: what its plan scans is the children a deferred foreign key would look over for
    /// a violation the new row settles, which SQLite skips while none is outstanding ([`inserts_values`]).
    fn scans(&self) -> Vec<String> {
        let seen: Vec<String> = self.tally.lock().expect("the tally").seen.values().cloned().collect();
        let conn = self.engine.conn();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT GLOB 'sqlite_*'")
            .expect("prepare")
            .query_map([], |r| r.get(0))
            .expect("the tables")
            .collect::<rusqlite::Result<_>>()
            .expect("the tables");
        let mut scans = Vec::new();
        for sql in seen.into_iter().filter(|sql| !inserts_values(sql)) {
            let plan: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap_or_else(|e| panic!("{e}: {sql}"))
                .query_map([], |r| r.get::<_, String>(3))
                .expect("the plan")
                .collect::<rusqlite::Result<_>>()
                .expect("the plan");
            let scanned = plan.iter().filter_map(|line| line.trim_start().strip_prefix("SCAN ")).any(|what| {
                let name = what.split_whitespace().next().unwrap_or_default();
                tables.iter().any(|table| table == name) || aliased(&sql, name, &tables)
            });
            if scanned {
                scans.push(format!("{sql}\n  {}", plan.join("\n  ")));
            }
        }
        scans
    }
}

/// Whether `sql` inserts a row by its values alone, reading no table for them — as a record's row is
/// first written holding its id ([`StoreEngine::set_field`]).
fn inserts_values(sql: &str) -> bool {
    sql.trim_start().starts_with("INSERT") && !sql.contains("SELECT")
}

/// Whether `name` is what `sql` calls one of `tables` by (`FROM automation_action a`).
fn aliased(sql: &str, name: &str, tables: &[String]) -> bool {
    let words: Vec<&str> = sql.split_whitespace().collect();
    words.windows(2).any(|w| w[1] == name && tables.iter().any(|t| t == w[0]))
        || words.windows(3).any(|w| w[2] == name && w[1].eq_ignore_ascii_case("AS") && tables.iter().any(|t| t == w[0]))
}

/// Count what the engine's connection is handed from here on ([`Tally`]).
fn traced(engine: &mut StoreEngine) -> Arc<Mutex<Tally>> {
    let tally = Arc::new(Mutex::new(Tally::default()));
    let kept = tally.clone();
    engine
        .conn_mut()
        .trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_ROW,
            Some(move |event: TraceEvent<'_>| {
                let mut tally = kept.lock().expect("the tally");
                match event {
                    TraceEvent::Stmt(stmt, sql) => {
                        // A trigger's statements are announced as a comment naming it.
                        if sql.starts_with("--") || the_stores_own(sql) {
                            return;
                        }
                        tally.statements += 1;
                        tally
                            .seen
                            .entry(sql.to_string())
                            .or_insert_with(|| stmt.expanded_sql().unwrap_or_else(|| sql.to_string()));
                    }
                    TraceEvent::Row(stmt) if reads_versions(&stmt.sql()) => {
                        tally.versions_read += 1;
                    }
                    _ => {}
                }
            }),
        )
        .expect("trace");
    tally
}

/// One write transaction, committed.
fn write<T>(engine: &StoreEngine, f: impl FnOnce(&WriteTx<'_>) -> T) -> T {
    let tx = engine.write().expect("write transaction");
    let out = f(&tx);
    tx.commit().expect("commit");
    out
}

/// **One write on run `run`**, as the store writes one ([`automation_run::take_defs`]): what it reads of
/// the run's definitions is taken before the transaction opens.
fn on_run<T>(engine: &StoreEngine, run: i64, f: impl FnOnce(&WriteTx<'_>) -> T) -> T {
    let taken = automation_run::take_defs(engine.conn(), run).expect("take the definitions");
    taken.hand_in(|| write(engine, f))
}

/// The step run `run` waits to have opened.
fn waiting_for(conn: &rusqlite::Connection, run: i64) -> RunDefKey {
    let Waiting::Step(def) = automation_run::next_def(conn, run).expect("next") else {
        panic!("run {run} waits for a step");
    };
    def.key()
}

/// Who the watch starts a run as ([`automation_run::top_up`]).
fn watch() -> Launcher<'static> {
    Launcher { default_agent: None, startable: None, models: nothing_asked(), workspace_open: None, by: None }
}

/// **An automation whose role takes a task, splits it by an axis and hands it to an agent**, with room
/// for `runs` runs and a task waiting for each, saved `versions` times over and split by an axis of
/// `versions` values. A task holds no value, so it leaves the split by [`UNSORTED`]. A second role,
/// with no task of its own, starts at another take: a launch's search for tasks goes over every role
/// with a free seat. Answered with the role the runs sit in.
fn picture(tx: &WriteTx<'_>, project: i64, n: usize, runs: usize, versions: usize) -> (Automation, i64) {
    let on = AutomationPictureOwner::Automation;
    let automation = automation::add(
        tx,
        project,
        NewAutomation {
            name: format!("走らせる{n}"),
            failures_to: Some(crate::model::FailuresTo::Human),
            ..Default::default()
        },
    )
    .expect("automation");
    let axis = dimension::add(
        tx,
        project,
        NewDimension {
            name: format!("分け方{n}"),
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
    for value in 0..versions {
        dimension::value_add(tx, axis, &format!("値{value}"), None).expect("value");
    }
    let take = crate::ops::automation_builtin::action(tx, "take_task").expect("the built-in that takes a task");
    let taken = automation::placement_add(tx, automation.id, take.id).expect("place the take");
    let split = crate::ops::automation_builtin_split::action(tx, axis).expect("the split");
    let split = automation::placement_add(tx, automation.id, split.id).expect("place the split");
    // Saved, so the version stands on what nobody writes on any more and what is assembled of it is kept.
    let work = automation::action_from_prompt(tx, Some(project), automation::NewStep::new("work", "work on it"), &[], &[])
        .expect("the agent's action");
    automation::action_save(tx, work.id).expect("save the action");
    let step = work.entry_step_id.expect("an entry step");
    let work = automation::placement_add(tx, automation.id, work.id).expect("place it");
    automation::placement_step_set(tx, work.id, step, "claude", None).expect("who carries it out");
    automation::edge_add(tx, on, taken.id, Some(TAKEN), EdgeTarget::Go(split.id), None).expect("take → split");
    automation::edge_add(tx, on, split.id, Some(UNSORTED), EdgeTarget::Go(work.id), None).expect("split → work");
    mk_closed_after(tx, &automation, work.id, None);
    let role = start_at(tx, automation.id, taken.id);

    let other = automation::placement_add(tx, automation.id, take.id).expect("place the other take");
    automation::edge_add(tx, on, other.id, Some(TAKEN), EdgeTarget::Go(split.id), None).expect("take → split");
    let new = NewRole { name: "ほか".into(), entry_placement_id: Some(other.id), ..NewRole::default() };
    let other_role = automation::role_add(tx, automation.id, new).expect("the other role");
    // A seat more than there are runs, so the launch has room for one more; the other role keeps its one.
    let headcount = u32::try_from(runs + 1).expect("a headcount") + other_role.headcount;
    room_for(tx, automation.id, headcount);
    for _ in 0..versions {
        automation::version_add(tx, automation.id).expect("save");
    }

    for t in 0..runs {
        let task = mk_task_in(tx, &format!("やること{n}-{t}"), Some(project));
        crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
        give_to(tx, task, role);
    }
    let automation = read::automation(tx.conn(), automation.id).expect("read").expect("automation");
    (automation, role)
}

/// Give each launch of `scene` one task more, for its free seat.
fn one_more_task(scene: &Scene) {
    for (automation, role, _) in &scene.launches {
        write(&scene.engine, |tx| {
            let task = mk_task_in(tx, "もう一つ", Some(automation.project_id));
            crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
            give_to(tx, task, *role);
        });
    }
}

/// What each part of the work cost in one store.
#[derive(Debug)]
struct Costs {
    runs: usize,
    launches: usize,
    /// The watch's look at each run while a step stands, twice over with nothing written between.
    looks: [Cost; 2],
    /// Opening each run's agent's step, as the watch opens one.
    opened: Cost,
    /// Reading once what each step under way is.
    standing: Cost,
    /// The run's card on the launch's pane.
    cards: Cost,
    /// Asking which launches may be given one more run.
    due: Cost,
    /// Giving each of them one.
    topped_up: Cost,
    /// The searches for tasks while asking, and while giving.
    searched: [usize; 2],
    scans: Vec<String>,
}

/// **Walk the runs of a store of `runs` through what the app does with them**, and say what each part
/// cost ([`Costs`]).
fn costs(runs: usize) -> Costs {
    let scene = Scene::new(runs);
    // What the scene was built with is not what is measured: the plans are of what follows.
    scene.tally.lock().expect("the tally").seen.clear();

    let opened = scene.cost(|scene| {
        for &run in &scene.runs {
            let at = waiting_for(scene.engine.conn(), run);
            let claude = ["claude".to_string()];
            let opened = on_run(&scene.engine, run, |tx| open(tx, run, at, Some(&claude)).expect("open"));
            assert!(matches!(opened, Opened::Ready(_)), "the agent's step is opened, not {opened:?}");
        }
    });

    let look = |scene: &Scene| {
        let now = Timestamp::now();
        for &run in &scene.runs {
            let conn = scene.engine.conn();
            assert!(crate::ops::automation_builtin::under_way(conn, run).expect("under way").is_some());
            assert_eq!(crate::ops::automation_builtin::due(conn, run, now).expect("due"), None);
            assert!(matches!(automation_run::next_def(conn, run).expect("next"), Waiting::Nothing));
        }
    };
    let looks = [scene.cost(look), scene.cost(look)];

    let standing = scene.cost(|scene| {
        for &run in &scene.runs {
            let conn = scene.engine.conn();
            let step = crate::ops::automation_builtin::under_way(conn, run).expect("under way").expect("a step");
            let standing = crate::ops::automation_builtin::standing(conn, &step).expect("standing");
            assert!(!standing.script && standing.held_until.is_none(), "an agent's step");
        }
    });
    // Read apart from the reading of the step it is on, which the look above counts.
    let cards = scene.cost(|scene| {
        for &run in &scene.runs {
            card(scene.engine.conn(), run);
        }
    });

    one_more_task(&scene);
    let launches: Vec<i64> = scene.launches.iter().map(|(_, _, launch)| *launch).collect();
    LISTED_IN_ROLES.with(|n| n.set(0));
    let due = scene.cost(|scene| {
        let due = automation_run::top_ups_due(scene.engine.conn(), &launches).expect("ask");
        assert_eq!(due.len(), scene.launches.len(), "every launch has a free seat and a task for it");
    });
    let asked = LISTED_IN_ROLES.with(std::cell::Cell::get);
    LISTED_IN_ROLES.with(|n| n.set(0));
    let topped_up = scene.cost(|scene| {
        for &launch in &launches {
            write(&scene.engine, |tx| {
                automation_run::top_up(tx, launch, &watch()).expect("top up").expect("a run in the free seat")
            });
        }
    });
    let given = LISTED_IN_ROLES.with(std::cell::Cell::get);

    let scans = scene.scans();
    Costs {
        runs,
        launches: launches.len(),
        looks,
        opened,
        standing,
        cards,
        due,
        topped_up,
        searched: [asked, given],
        scans,
    }
}

/// **What the launch's pane reads of one run** for its card — the reads of core the app's `run_cards`
/// makes, in its order.
fn card(conn: &rusqlite::Connection, run_id: i64) {
    let run = read::automation_run(conn, run_id).expect("read").expect("the run");
    let steps = read::automation_run_steps_of(conn, run.id).expect("steps");
    let last = steps.last().expect("a step");
    let def = automation_run::def_of(conn, last).expect("def").expect("the step it runs");
    assert!(!automation_run::waits_for_person(&run, Some(last), Some(&def)));
    let placement = read::automation_placement(conn, last.placement_id.expect("placed"))
        .expect("read")
        .expect("the placement");
    read::automation_action(conn, placement.action_id).expect("read").expect("the action");
    read::automation_run_task_last(conn, run.id).expect("read").expect("the task it is on");
    read::project(conn, run.project_id).expect("read").expect("the project");
    read::automation(conn, run.automation_id).expect("read").expect("the automation");
    assert!(!automation_run::is_waiting(conn, run.id).expect("waiting"));
    automation_run::waits_for_room(conn, run.id).expect("room");
}

/// Whether `a` and `b` cost the same for each of their runs.
fn same_per_run(a: (Cost, usize), b: (Cost, usize)) -> bool {
    let ((a, of_a), (b, of_b)) = (a, b);
    a.statements * of_b == b.statements * of_a
        && a.versions_read * of_b == b.versions_read * of_a
        && a.assembled * of_b as u64 == b.assembled * of_a as u64
}

/// Whether `more`, of more runs, costs each of them no more than `fewer` does.
fn no_more_per_run(fewer: (Cost, usize), more: (Cost, usize)) -> bool {
    let ((a, of_a), (b, of_b)) = (fewer, more);
    b.statements * of_a <= a.statements * of_b
        && b.versions_read * of_a <= a.versions_read * of_b
        && b.assembled * of_a as u64 <= a.assembled * of_b as u64
}

/// **A run costs the same, however many runs there are** (`AMB-D-1282`): the watch's look at it, the
/// opening of its step, what its step is and its card are the same work for 1, 10 or 30 runs; a launch
/// costs each of its runs no more to be given the next; a look that follows no write assembles no
/// definition; and nothing scans a table.
#[test]
fn a_run_costs_the_same_however_many_runs_there_are() {
    let all = [costs(1), costs(10), costs(30)];

    for one in &all {
        let runs = one.runs;
        for (n, look) in one.looks.iter().enumerate() {
            assert_eq!(look.assembled, 0, "{runs} runs, look {n}: nothing was written, so nothing is assembled");
        }
        assert_eq!(one.looks[0], one.looks[1], "{runs} runs: two looks with nothing written between are alike");
        for (what, cost) in [("opening a step", one.opened), ("a card", one.cards), ("what a step is", one.standing)] {
            assert_eq!(cost.assembled, 0, "{runs} runs, {what}: what the watch read is kept, and read again");
        }
        assert_eq!(one.searched, [one.launches; 2], "{runs} runs: one search for tasks a launch, whatever its roles");
        assert!(one.scans.is_empty(), "{runs} runs: these scan a table:\n{}", one.scans.join("\n"));
    }

    for pair in all.windows(2) {
        let (fewer, more) = (&pair[0], &pair[1]);
        let at = |c: &Costs, cost: Cost| (cost, c.runs);
        let between = format!("{} runs and {}", fewer.runs, more.runs);
        for (what, a, b) in [
            ("the watch's look", fewer.looks[0], more.looks[0]),
            ("opening a step", fewer.opened, more.opened),
            ("what a step is", fewer.standing, more.standing),
            ("a card", fewer.cards, more.cards),
        ] {
            assert!(same_per_run(at(fewer, a), at(more, b)), "{what} costs a run alike with {between}: {a:?} {b:?}");
        }
        for (what, a, b) in [("asking for a run", fewer.due, more.due), ("starting it", fewer.topped_up, more.topped_up)] {
            // Every launch holds as many runs with 10 as with 30; the one run alone in its launch with 1.
            let alike = fewer.runs >= PER_LAUNCH;
            let holds = if alike { same_per_run(at(fewer, a), at(more, b)) } else { no_more_per_run(at(fewer, a), at(more, b)) };
            assert!(holds, "{what} costs a run no more with {between}: {a:?} {b:?}");
        }
    }
}

/// **What the pane of a launch of `roles` roles costs to read**, each role starting its round at the same
/// take, with `tasks` tasks to take and as many held back, each behind a task of its own. One run is under
/// way however many roles there are, so what is read of a run is in every count alike.
fn pane_cost(roles: usize, tasks: usize) -> Cost {
    let scene = Scene::new(0);
    let on = AutomationPictureOwner::Automation;
    let launch = write(&scene.engine, |tx| {
        let automation = automation::add(
            tx,
            scene.project,
            NewAutomation {
                name: "役割を並べる".into(),
                failures_to: Some(crate::model::FailuresTo::Human),
                ..Default::default()
            },
        )
        .expect("automation");
        let born = read::automation_roles_of(tx.conn(), automation.id).expect("roles").remove(0);
        let take = crate::ops::automation_builtin::action(tx, "take_task").expect("the built-in that takes a task");
        let (_, work) = mk_placed(tx, &automation, "work", "work on it", "claude");
        mk_closed_after(tx, &automation, work.id, None);
        for r in 0..roles {
            let taken = automation::placement_add(tx, automation.id, take.id).expect("place the take");
            automation::edge_add(tx, on, taken.id, Some(TAKEN), EdgeTarget::Go(work.id), None).expect("take → work");
            let new =
                NewRole { name: format!("役割{r}"), entry_placement_id: Some(taken.id), ..NewRole::default() };
            let role = automation::role_add(tx, automation.id, new).expect("a role").id;
            let filed = |title: String| {
                let task = mk_task_in(tx, &title, Some(scene.project));
                crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("for the AI");
                give_to(tx, task, role);
                task
            };
            for t in 0..tasks {
                filed(format!("着手できる{r}-{t}"));
                let held = filed(format!("待っている{r}-{t}"));
                let first = mk_task_in(tx, &format!("先にやる{r}-{t}"), Some(scene.project));
                crate::ops::dependency::add(tx, held, first, None).expect("depend");
            }
        }
        automation::role_delete(tx, born.id).expect("the role it was born with");
        let claude = ["claude".to_string()];
        let by = Launcher {
            default_agent: None,
            startable: Some(&claude),
            models: nothing_asked(),
            workspace_open: Some(true),
            by: Some(ActorKind::Ai),
        };
        launch_saved(tx, automation.id, &by).expect("launch").launch_id.expect("a launch")
    });
    scene.cost(|scene| {
        let state = automation_run::launch_state(scene.engine.conn(), launch).expect("the launch's pane");
        assert_eq!(state.roles.len(), roles);
        for role in &state.roles {
            assert_eq!(role.waiting, tasks, "{}: its tasks to take, and no other role's", role.name);
            assert_eq!(role.first_waiting.len(), tasks.min(automation_run::WAITING_NAMED));
        }
    })
}

/// **A launch's pane costs the same statements, however many roles it draws and however many tasks wait for
/// them** (`AMB-D-1282`): the roles that look for tasks alike are read together, and so are the tasks.
#[test]
fn a_launchs_pane_costs_no_more_for_more_roles_or_more_tasks() {
    let of_roles = [2, 8, 16].map(|roles| pane_cost(roles, 2));
    assert!(of_roles[0].statements > 0, "the statements are counted");
    assert_eq!(of_roles, [of_roles[0]; 3], "2, 8 and 16 roles");
    let of_tasks = [1, 10, 120].map(|tasks| pane_cost(2, tasks));
    assert_eq!(of_tasks, [of_tasks[0]; 3], "1, 10 and 120 tasks to take in each role, and as many held back");
}

/// Write `n` closed tasks of `role` into the project, each with a comment. Straight into the tables: they
/// are what a used store holds, not what is measured.
fn finish_tasks(engine: &StoreEngine, project: i64, role: i64, n: usize) {
    engine
        .conn()
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= {n})
             INSERT INTO task (title, status, project_id, role_id)
             SELECT 'closed', 'done', {project}, {role} FROM n WHERE i <= {n};
             INSERT INTO task_comment (task_id, text) SELECT id, 'a comment' FROM task WHERE status = 'done';"
        ))
        .expect("the finished tasks");
    let held: i64 = engine
        .conn()
        .query_row("SELECT COUNT(*) FROM task_comment", [], |r| r.get(0))
        .expect("count the comments");
    assert_eq!(held, i64::try_from(n).expect("a count"), "a comment for each finished task");
}

/// Write what worked the tasks of [`finish_tasks`]: one run that is over, like run `like`, with a round
/// and a step for each, the step handed a value by the one before it and handing one on, and each task and
/// its comment naming the step. The run is there beside no finished task too, so what differs is its steps
/// alone; and it is in no launch, as a launch's pane goes over every round of the launch's own runs.
fn finish_steps(engine: &StoreEngine, like: i64) {
    let conn = engine.conn();
    conn.execute(
        "INSERT INTO automation_run
             (automation_id, project_id, role_id, automation_version, status, started_at, ended_at, created_at, updated_at)
         SELECT automation_id, project_id, role_id, automation_version, 'completed', started_at, started_at,
                created_at, updated_at
         FROM automation_run WHERE id = ?1",
        [like],
    )
    .expect("the finished run");
    let run = conn.last_insert_rowid();
    // Each insert goes in the order of the tasks, so the n-th step is the n-th task's.
    conn.execute_batch(&format!(
        "INSERT INTO automation_run_task (run_id, seq, task_id, role_id)
         SELECT {run}, ROW_NUMBER() OVER (ORDER BY id), id, role_id FROM task WHERE status = 'done' ORDER BY id;
         INSERT INTO automation_run_step (run_id, run_task_id, seq, status, report)
         SELECT {run}, id, seq, 'done', 'a report' FROM automation_run_task WHERE run_id = {run} ORDER BY id;
         INSERT INTO automation_run_value (run_step_id, direction, port_id, kind, value)
         SELECT id, 'out', 1, 'value', 'a note' FROM automation_run_step WHERE run_id = {run};
         INSERT INTO automation_run_value (run_step_id, direction, port_id, kind, value, from_run_step_id)
         SELECT s.id, 'in', 1, 'value', 'a note', b.id
         FROM automation_run_step s JOIN automation_run_step b ON b.id = s.id - 1
         WHERE s.run_id = {run} AND b.run_id = {run};
         UPDATE task SET made_in_run_step_id = id - (SELECT MIN(id) FROM task WHERE status = 'done')
             + (SELECT MIN(id) FROM automation_run_step WHERE run_id = {run})
         WHERE status = 'done';
         UPDATE task_comment SET automation_run_step_id =
             (SELECT t.made_in_run_step_id FROM task t WHERE t.id = task_comment.task_id);"
    ))
    .expect("the finished steps");
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).expect("count");
    let finished = count("SELECT COUNT(*) FROM task WHERE status = 'done'");
    let steps = count(&format!("SELECT COUNT(*) FROM automation_run_step WHERE run_id = {run}"));
    let named = count("SELECT COUNT(DISTINCT automation_run_step_id) FROM task_comment");
    assert_eq!((steps, named), (finished, finished), "a step for each finished task, named by its comment");
}

/// **Walk run `run` on until it waits to take a task**, reporting each agent's step as done.
fn on_to_its_take(engine: &StoreEngine, run: i64) {
    let claude = ["claude".to_string()];
    loop {
        let Waiting::Step(def) = automation_run::next_def(engine.conn(), run).expect("next") else {
            panic!("run {run} waits for a step");
        };
        if def.builtin.as_deref() == Some("take_task") {
            return;
        }
        match on_run(engine, run, |tx| open(tx, run, def.key(), Some(&claude)).expect("open")) {
            Opened::Ready(opening) => report(engine, run, opening.run_step.id),
            Opened::Carried { .. } => {}
            other => panic!("the step is opened or carried out, not {other:?}"),
        }
    }
}

/// Report the agent's step `step` of run `run` as done.
fn report(engine: &StoreEngine, run: i64, step: i64) {
    on_run(engine, run, |tx| {
        crate::ops::automation_report::done(tx, step, None, "done").expect("report");
    });
}

/// **The virtual machine steps each part of one run's work takes** beside `finished` closed tasks and the
/// steps that worked them, in a store without the index `without`: what the launch reads for its pane and
/// to be given a run, with a task to take and with none; opening the run's step; its second and third
/// rounds taking their task; and letting the run's steps go. The launch's other role never has a task to
/// take. The writes are counted before they commit, so the change feed is not in them.
fn vm_steps_beside(finished: usize, without: Option<&str>) -> Vec<(&'static str, u64)> {
    let mut scene = Scene::new(1);
    let (_, role, launch) = scene.launches[0];
    let run = scene.runs[0];
    // A round's steps go from the store only once the run log holds them.
    let logs = amenbo_scratch::scratch("automation-scaling-runs");
    scene
        .engine
        .keep_run_logs_in(crate::run_log::Place { runs: logs.join("runs"), blobs: logs.join("blobs") });
    finish_tasks(&scene.engine, scene.project, role, finished);
    finish_steps(&scene.engine, run);
    if let Some(index) = without {
        scene.engine.conn().execute_batch(&format!("DROP INDEX {index}")).expect("drop the index");
    }

    let taken = Arc::new(AtomicU64::new(0));
    let count = taken.clone();
    let each = move || {
        count.fetch_add(1, Ordering::Relaxed);
        false
    };
    scene.engine.conn_mut().progress_handler(1, Some(each)).expect("count the steps");
    let steps = |work: &mut dyn FnMut()| {
        let before = taken.load(Ordering::Relaxed);
        work();
        taken.load(Ordering::Relaxed) - before
    };
    let mut parts = Vec::new();

    let engine = &scene.engine;
    let pane = |tasks: usize| {
        steps(&mut || {
            let state = automation_run::launch_state(engine.conn(), launch).expect("the launch's pane");
            let waiting: usize = state.roles.iter().map(|role| role.waiting).sum();
            assert_eq!(waiting, tasks, "the tasks to take, in every role");
        })
    };
    let due = |launches: usize| {
        steps(&mut || {
            let due = automation_run::top_ups_due(engine.conn(), &[launch]).expect("ask");
            assert_eq!(due.len(), launches, "the launch has a free seat, and is due a run where a task waits");
        })
    };
    let topped_up = |given: bool| {
        write(engine, |tx| {
            steps(&mut || {
                let run = automation_run::top_up(tx, launch, &watch()).expect("top up");
                assert_eq!(run.is_some(), given, "a run is started where a task waits");
            })
        })
    };
    parts.push(("launch_state, no task to take", pane(0)));
    parts.push(("top_ups_due, no task to take", due(0)));
    parts.push(("top_up, no task to take", topped_up(false)));
    one_more_task(&scene);
    parts.push(("launch_state", pane(1)));
    parts.push(("top_ups_due", due(1)));
    parts.push(("top_up", topped_up(true)));

    let at = waiting_for(engine.conn(), run);
    let claude = ["claude".to_string()];
    let mut working = None;
    let opened = on_run(engine, run, |tx| {
        steps(&mut || match open(tx, run, at, Some(&claude)).expect("open") {
            Opened::Ready(opening) => working = Some(opening.run_step.id),
            other => panic!("the agent's step is opened, not {other:?}"),
        })
    });
    parts.push(("opening a step", opened));
    report(engine, run, working.expect("the agent's step"));

    // Both runs under way are as many as may go at once, so the run looks for another role's work before
    // it takes its next task.
    write(engine, |tx| automation_run::launch_limit_set(tx, launch, Some(2)).expect("the run limit"));
    let yields = || {
        let this = read::automation_run(engine.conn(), run).expect("read").expect("the run");
        automation_run::yields_at_run_limit(engine.conn(), &this).expect("ask")
    };
    let held = || -> Vec<i64> {
        read::automation_run_steps_of(engine.conn(), run).expect("steps").iter().map(|step| step.id).collect()
    };
    let first_round = held();
    for (what, lets_go) in [("the second round's take", false), ("the third round's take", true)] {
        on_to_its_take(engine, run);
        one_more_task(&scene);
        if lets_go {
            let asked = steps(&mut || assert!(!yields(), "no other role has a task to take"));
            parts.push(("yields_at_run_limit", asked));
        }
        let at = waiting_for(engine.conn(), run);
        let took = on_run(engine, run, |tx| {
            steps(&mut || {
                let opened = open(tx, run, at, Some(&[])).expect("open");
                assert!(matches!(opened, Opened::Carried { .. }), "the take is carried out, not {opened:?}");
            })
        });
        parts.push((what, took));
        let left = held();
        let gone = first_round.iter().all(|step| !left.contains(step));
        assert_eq!(gone, lets_go, "{what}: the first round's steps go as the third begins");
    }

    let going = held();
    let let_go = write(engine, |tx| {
        steps(&mut || {
            crate::ops::automation_step::let_steps_go(tx, &going, Timestamp::now()).expect("let the steps go");
        })
    });
    parts.push(("letting steps go", let_go));

    // The other role's tasks were looked for all along: with one there, the run would give its seat back.
    write(engine, |tx| {
        let (automation, ..) = &scene.launches[0];
        let roles = read::automation_roles_of(tx.conn(), automation.id).expect("roles");
        let other = roles.iter().find(|other| other.id != role).expect("the other role");
        let task = mk_task_in(tx, "ほかの役割のもの", Some(scene.project));
        crate::ops::task::set_assignee(tx, task, Some(ActorKind::Ai), ActorKind::Ai).expect("give it to the AI");
        give_to(tx, task, other.id);
    });
    assert!(yields(), "the other role has a task to take");
    parts
}

/// **The parts of a run's work that take more steps `beside` finished work than `alone`**, past the tenth
/// left for what is the same work done on other rows — each with the two counts.
fn grown(alone: &[(&'static str, u64)], beside: &[(&'static str, u64)]) -> Vec<String> {
    assert_eq!(alone.len(), beside.len(), "the same parts are counted");
    let mut grown = Vec::new();
    for ((what, alone), (_, beside)) in alone.iter().zip(beside) {
        assert!(*alone > 0, "{what}: the steps are counted");
        if beside.abs_diff(*alone) > alone / 10 {
            grown.push(format!("{what}: {alone} steps beside no finished task, {beside} beside {FINISHED}"));
        }
    }
    grown
}

/// **Without any one of the indexes that keep finished work out of a run's, the test below fails.** Three
/// find what names a step: each is dropped in turn, and the parts that let steps go grow. The search for a
/// role's tasks names its own index, so without that one it is refused rather than slow.
#[test]
fn a_run_costs_more_beside_finished_tasks_without_one_of_the_indexes() {
    let alone = vm_steps_beside(0, None);
    for index in ["task_by_made_in_run_step", "task_comment_by_run_step", "automation_run_value_by_from_step"] {
        let grown = grown(&alone, &vm_steps_beside(FINISHED, Some(index)));
        for what in ["the third round's take", "letting steps go"] {
            assert!(grown.iter().any(|part| part.starts_with(what)), "without {index}, {what} grows: {grown:?}");
        }
    }

    let scene = Scene::new(1);
    let launch = scene.launches[0].2;
    let conn = scene.engine.conn();
    automation_run::top_ups_due(conn, &[launch]).expect("ask");
    conn.execute_batch("DROP INDEX task_by_project_status_role").expect("drop the index");
    assert!(automation_run::top_ups_due(conn, &[launch]).is_err(), "the search names an index that is gone");
}

/// **Closed tasks, their comments and the steps that worked them add nothing to what a run costs**
/// (`AMB-D-1282`): every part of its work ([`vm_steps_beside`]) takes about as many steps of the virtual
/// machine beside [`FINISHED`] of them as beside none.
#[test]
fn finished_tasks_add_nothing_to_what_a_run_costs() {
    let grown = grown(&vm_steps_beside(0, None), &vm_steps_beside(FINISHED, None));
    assert!(grown.is_empty(), "{}", grown.join("\n"));
}

/// **The search for the tasks a role may take is sought by project, status and role**, as the launch's
/// pane ([`crate::query::first_by_role`], [`crate::query::cards_with_role`]) and the look for its next run
/// ([`crate::query::ids_in_roles`]) make it, and however many roles and statuses it names: SQLite, left to
/// choose, goes over the whole project from the second on.
#[test]
fn the_search_for_a_roles_tasks_is_sought_by_its_index() {
    let scene = Scene::new(1);
    let launch = scene.launches[0].2;
    one_more_task(&scene);
    scene.tally.lock().expect("the tally").seen.clear();
    let conn = scene.engine.conn();
    automation_run::launch_state(conn, launch).expect("the launch's pane");
    automation_run::top_ups_due(conn, &[launch]).expect("ask");
    let many: Vec<i64> = (1..=60).collect();
    let params = ListParams {
        filter_expr: Some("status:todo,in_progress".into()),
        sort: "created".into(),
        ..Default::default()
    };
    crate::query::list_in_roles(conn, Reach::binding(scene.project), params, &many).expect("search");

    let seen: Vec<String> = scene.tally.lock().expect("the tally").seen.values().cloned().collect();
    let searches: Vec<String> = seen.into_iter().filter(|sql| sql.contains("t.role_id IN (")).collect();
    assert!(!searches.is_empty(), "the tasks are searched for by role");
    for sql in searches {
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("prepare")
            .query_map([], |r| r.get::<_, String>(3))
            .expect("the plan")
            .collect::<rusqlite::Result<_>>()
            .expect("the plan");
        let by = "task_by_project_status_role (project_id=? AND status=? AND role_id=?)";
        assert!(plan.iter().any(|line| line.contains(by)), "{sql}\n  {}", plan.join("\n  "));
    }
}

/// The statements seen since the last call that count tasks: the total of a list, and what an empty one
/// says of the tasks held back.
fn counts_of_tasks(scene: &Scene) -> Vec<String> {
    let seen = std::mem::take(&mut scene.tally.lock().expect("the tally").seen);
    seen.into_keys().filter(|sql| sql.starts_with("SELECT COUNT(*)") && sql.contains(" FROM task t")).collect()
}

/// **Looking for a launch's next run counts no tasks** (`AMB-D-1282`): neither asking which launches are
/// due one nor giving it reads how many tasks there are, nor, where there is none to take, how many are
/// held back. The launch's pane says how many wait, so it does count them.
#[test]
fn looking_for_the_next_run_counts_no_tasks() {
    let scene = Scene::new(1);
    let launch = scene.launches[0].2;
    let conn = scene.engine.conn();
    let none = Vec::<String>::new();

    automation_run::launch_state(conn, launch).expect("the launch's pane");
    assert!(!counts_of_tasks(&scene).is_empty(), "the pane counts the tasks, and the count is seen");

    assert!(automation_run::top_ups_due(conn, &[launch]).expect("ask").is_empty(), "no task to take");
    assert_eq!(counts_of_tasks(&scene), none, "asking with no task to take");
    let run = write(&scene.engine, |tx| automation_run::top_up(tx, launch, &watch()).expect("top up"));
    assert!(run.is_none(), "no task to take");
    assert_eq!(counts_of_tasks(&scene), none, "giving with no task to take");

    one_more_task(&scene);
    counts_of_tasks(&scene);
    assert_eq!(automation_run::top_ups_due(conn, &[launch]).expect("ask").len(), 1, "a task to take");
    assert_eq!(counts_of_tasks(&scene), none, "asking with a task to take");
    let run = write(&scene.engine, |tx| automation_run::top_up(tx, launch, &watch()).expect("top up"));
    assert!(run.is_some(), "a run in the free seat");
    assert_eq!(counts_of_tasks(&scene), none, "giving with a task to take");
}
