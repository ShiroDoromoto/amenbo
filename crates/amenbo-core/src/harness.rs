//! The AI harnesses that can be wired to run `amenbo agent` when a session starts, and the text each one
//! is wired with (`AMB-D-440`). **Read-only**: nothing here writes to a user's provider settings. Amenbo
//! asks, detects, and hands over the text — the wiring stays in the user's hands.
//!
//! **What is handed over is a request, not a file.** [`request`] is addressed to the AI the reader
//! already works with, and the [`configuration`] rides inside it: which file it goes in, and that
//! whatever is already there is kept, are sentences in the request rather than something the reader has
//! to work out. A whole settings document was the wrong thing to hand over — it reads as a file to
//! replace, and the reader most in need of this feature is exactly the one whose file is not empty.
//!
//! **What a probe can claim, and what it cannot.** [`probe`] answers whether a folder's settings for a
//! harness *say* to run the launch command when a session starts. Whether the hook then fires, and
//! whether its output reaches the model, is outside Amenbo: some providers load project-level settings
//! only under a trust prompt, some do not use a session-start hook's stdout for injection at all, and
//! versions have regressed on both. So the vocabulary here is **wired / unwired** — never "enabled", and
//! never a guarantee.
//!
//! **The catalog is a table, not a code path.** Every harness is one [`Harness`] row in [`HARNESSES`]:
//! where its settings live, how its session-start event is spelled, and the configuration it takes.
//! Listing one more settings-only provider is one more row — that a new entry costs no new branch is the
//! condition the shape is holding to (`AMB-D-440`), which is also why a provider needing plugin code or
//! an IDE setting does not belong here at all.
//!
//! **What the configuration injects is the launch instruction, not the spec.** Each template carries
//! [`crate::agents::launch_instruction`] — the same one line the managed block holds — and never the
//! output of `agent --json`, which is 40 KB an agent holding the instruction fetches for itself. The
//! block stays where it is: a wired folder is not a reason to strip it, and the hook adds reach over the
//! block, not content.
//!
//! **There are two tables, because there are two questions** (`AMB-D-791`). Being wired and being started
//! ask different things of a provider, and a row answering for both could hold neither on its own:
//!
//! | | [`HARNESSES`] — wired | [`LAUNCHES`] — started |
//! |---|---|---|
//! | what it does | a hook in the folder's own settings runs `amenbo agent` when a session starts | Amenbo opens a pane and starts the agent in it, saying the same thing as its first argument |
//! | what a row holds | [`event`](Harness::event), [`places`](Harness::places), [`home`](Harness::home), [`paste_into`](Harness::paste_into), [`template`](Harness::template), [`json_layers`](Harness::json_layers) | [`command`](Launch::command), [`prompt_flag`](Launch::prompt_flag), [`model_flag`](Launch::model_flag), [`models`](Launch::models), [`switch`](Launch::switch), [`rename`](Launch::rename), [`resume`](Launch::resume), [`clean_room`](Launch::clean_room) |
//!
//! One product can stand in both, and Claude Code does — that repetition is what this costs. What it buys
//! is a row for a provider that can only be started: with no session-start hook to write, the price of a
//! seat at one table used to be a template for a wiring it does not have.
//!
//! **The same instruction travels both ways.** A pane Amenbo opens itself starts the agent with
//! [`opening`] — the instruction handed over as an argument, read before the program has drawn anything,
//! rather than printed by a hook the folder may never have been wired for. Which flag the argument goes
//! behind is the one thing the providers spell differently, so it is a column ([`Launch::prompt_flag`])
//! and not a branch, like everything else in these tables. The flag a model is named behind
//! ([`Launch::model_flag`]) is the second such column, and the model itself is not a column at all:
//! Amenbo keeps no list of model names (`AMB-D-865`).
//!
//! **A pane that is already running is moved by typing at it, and that is a third column**
//! ([`Launch::switch`]). There is no flag to pass a program that started minutes ago: the only way in
//! is the provider's own slash command, put in the input box the way a person would type it. What the
//! six differ on is not just its spelling but whether the model's name may go on that line at all —
//! two of them send an unrecognised line to the model as a prompt, which costs the reader money
//! (`AMB-T-4581`).

use std::path::{Path, PathBuf};

use serde::Serialize;

/// One AI harness Amenbo knows how to be wired into — the wiring catalog's row (`AMB-D-440`).
///
/// The fields split in two: [`places`](Harness::places) and [`event`](Harness::event) are what a probe
/// reads, and [`paste_into`](Harness::paste_into) with [`template`](Harness::template) are what a
/// [`request`] is built from. Nothing here is a schema — the config shapes have nothing in common (JSON
/// depth, event casing, which key holds the command), which is why the whole of each one is carried as
/// text.
///
/// **What starts the provider is not here.** That is the other table's ([`Launch`]), and the two are
/// joined by [`id`](Harness::id) where a product stands in both.
pub struct Harness {
    /// The stable token a face names this harness by (`claude-code`), lowercase and hyphenated. It is a
    /// key, not a rendering: a user reads [`label`](Harness::label).
    pub id: &'static str,
    /// The product's own name for itself, as it appears in its documentation.
    pub label: &'static str,
    /// How this provider spells its session-start event. Matched **case-insensitively**, because that is
    /// the one thing the providers differ on that a probe would otherwise have to know per row
    /// (`SessionStart` here, `sessionStart` there).
    pub event: &'static str,
    /// Where this provider's settings live, relative to the folder. A path that is a **directory** on
    /// disk is read as every `*.json` directly inside it — the shape a provider that takes any filename
    /// under a hooks directory needs, with no second vocabulary for the ones that name a single file.
    pub places: &'static [&'static str],
    /// The directory whose presence in a folder says **this provider is used here** — the trace a notice
    /// names a provider by (`AMB-D-440`). It is carried per row rather than derived from
    /// [`places`](Harness::places), because the directory a place sits in is not always the provider's:
    /// `.github` belongs to GitHub and is in nearly every repository, while `.github/hooks` is the one
    /// that says this provider's hooks are kept here. Every place is inside it.
    pub home: &'static str,
    /// The file [`configuration`] is written for, and the one a [`request`] names. One of
    /// [`places`](Harness::places): a configuration landing where a probe does not look would read as
    /// unwired forever.
    pub paste_into: &'static str,
    /// The configuration, with `{instruction}` standing in for the launch instruction.
    pub template: &'static str,
    /// How many JSON strings the `{instruction}` placeholder sits inside — 1 where the command is
    /// `echo '<instruction>'`, 2 where the command echoes a JSON document that carries it. The
    /// instruction is escaped that many times before it is substituted, so a provider that needs the
    /// text one layer deeper is a number, not a branch.
    pub json_layers: u8,
}

/// Every harness Amenbo can be wired into, in the order a face offers them — the wiring catalog
/// (`AMB-D-440`). The five whose session-start hook Amenbo knows how to write; what a pane starts is
/// [`LAUNCHES`].
pub static HARNESSES: &[Harness] = &[
    Harness {
        id: "claude-code",
        label: "Claude Code",
        event: "SessionStart",
        // `settings.local.json` is the same folder's settings kept out of the repository, and a user who
        // wired it there has wired it: leaving it out would ask them again forever.
        places: &[".claude/settings.json", ".claude/settings.local.json"],
        home: ".claude",
        paste_into: ".claude/settings.json",
        // Plain stdout is what this one adds to the session, so the command is the instruction itself.
        template: r#"{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "echo '{instruction}'"
          }
        ]
      }
    ]
  }
}"#,
        json_layers: 1,
    },
    Harness {
        id: "github-copilot",
        label: "GitHub Copilot CLI",
        event: "sessionStart",
        places: &[".github/hooks"],
        home: ".github/hooks",
        paste_into: ".github/hooks/amenbo.json",
        template: r#"{
  "version": 1,
  "hooks": {
    "sessionStart": [
      {
        "type": "command",
        "bash": "echo '{\"additionalContext\": \"{instruction}\"}'"
      }
    ]
  }
}"#,
        json_layers: 2,
    },
    Harness {
        id: "cursor",
        label: "Cursor",
        event: "sessionStart",
        places: &[".cursor/hooks.json"],
        home: ".cursor",
        paste_into: ".cursor/hooks.json",
        template: r#"{
  "version": 1,
  "hooks": {
    "sessionStart": [
      {
        "command": "echo '{\"additional_context\": \"{instruction}\"}'"
      }
    ]
  }
}"#,
        json_layers: 2,
    },
    Harness {
        id: "codex-cli",
        label: "Codex CLI",
        event: "SessionStart",
        // Two files, one wiring: this provider reads hooks from its own file or from inline tables in the
        // folder's `config.toml`, and either is where a user may have written it.
        places: &[".codex/hooks.json", ".codex/config.toml"],
        home: ".codex",
        paste_into: ".codex/hooks.json",
        template: r#"{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "echo '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"{instruction}\"}}'"
          }
        ]
      }
    ]
  }
}"#,
        json_layers: 2,
    },
    Harness {
        id: "gemini-cli",
        label: "Gemini CLI",
        event: "SessionStart",
        places: &[".gemini/settings.json"],
        home: ".gemini",
        paste_into: ".gemini/settings.json",
        template: r#"{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "echo '{\"hookSpecificOutput\":{\"additionalContext\":\"{instruction}\"}}'"
          }
        ]
      }
    ]
  }
}"#,
        json_layers: 2,
    },
];

/// The harness with this [`id`](Harness::id), or `None` when nothing lists it.
pub fn find(id: &str) -> Option<&'static Harness> {
    HARNESSES.iter().find(|harness| harness.id == id)
}

/// One AI Amenbo knows how to **start** — the launch catalog's row (`AMB-D-791`).
///
/// A row here holds what opening a pane needs and nothing else: the program to run, and the flag its
/// opening prompt goes behind. Being able to write the provider's session-start hook is not asked of it,
/// which is the whole reason this table is its own — a provider with no hook to write is still one a
/// person opens a terminal on.
pub struct Launch {
    /// The stable token a face names this provider by (`claude-code`), lowercase and hyphenated. Where a
    /// product stands in both tables it is the same token as [`Harness::id`], which is what joins them.
    pub id: &'static str,
    /// The product's own name for itself, as it appears in its documentation.
    pub label: &'static str,
    /// What this provider is started as in a terminal — the program name, resolved against the user's
    /// own `PATH` rather than a path of Amenbo's ([`crate::wake`]).
    pub command: &'static str,
    /// The flag this provider takes an opening prompt behind, or `None` where the prompt is simply its
    /// first argument — the one spelling these differ on ([`opening`]).
    ///
    /// What is named here is always the **interactive** one. Several of them also take a prompt behind
    /// `-p`, which runs it and exits: a pane started that way holds a program that is already gone by
    /// the time the person looks at it.
    pub prompt_flag: Option<&'static str>,
    /// The flag this provider takes a model name behind ([`opening`]). All six spell one and they do
    /// not agree on which — `--model` here, `-m` there — so it is a column and not a branch, the same
    /// as [`prompt_flag`](Launch::prompt_flag).
    ///
    /// **What goes behind it is the provider's own name for a model, and Amenbo holds no list of
    /// those** (`AMB-D-865`). Nothing here checks the name: a model the provider does not know, or one
    /// the account cannot reach, is refused by the provider in its own words on the pane's screen —
    /// which is the only place that answer exists.
    pub model_flag: &'static str,
    /// How this provider is asked what models it can be started on, or `None` where it cannot be
    /// asked at all ([`crate::agent_models`], `AMB-D-865`).
    ///
    /// It is a column here rather than a table of its own for the reason the prompt flag is one: the
    /// question is per provider, and the answer is a property of the row that says how to start it.
    /// What is **not** here is any model name — Amenbo holds none, and this says only how to go and
    /// ask.
    pub models: Option<crate::agent_models::Ask>,
    /// How a pane already running this provider is asked to change model ([`Switch`], `AMB-D-865`).
    ///
    /// A column for the same reason the flags are: every one of the six has a way, they spell it
    /// differently, and what a row of the table cannot become is a branch in the code.
    pub switch: Switch,
    /// How a pane already running this provider is asked to change its own session name, or `None`
    /// where the provider has no such command ([`Rename`], `AMB-D-872`).
    ///
    /// A column for the same reason [`switch`](Launch::switch) is one: four of the six have a way,
    /// and the two that do not are rows rather than an exception written into the code that types it.
    pub rename: Option<Rename>,
    /// How a pane running this provider comes back into the session it was running, or `None`
    /// where it has no way back at all ([`Resume`], `AMB-D-869`).
    ///
    /// A column for the same reason [`rename`](Launch::rename) is one: five of the six come back,
    /// four of them behind a handle and Codex by a subcommand (`AMB-T-4665`), and the one that does
    /// not is a row rather than an exception — Gemini carries nothing that survives its own restart
    /// (`AMB-T-4659`).
    pub resume: Option<Resume>,
    /// Whether a line coming back into a conversation names the model, or leaves that to the
    /// provider (`AMB-T-4694`).
    ///
    /// **The six part on what resuming does to the model, which is why this is a column and not one
    /// rule.** Claude Code, OpenCode and Cursor come back on the model the pane was having the
    /// conversation on, and a name put on that line overrides it — on the first two the override is
    /// written into the session's own record, so a later line carrying no model comes back on the
    /// overriding one and not on what the person chose. Copilot is off it for a second reason: a
    /// model name the account cannot reach is exit 1 with no session opened, and what Amenbo holds
    /// is one name per provider rather than one per account. Gemini restores nothing and falls to
    /// its own settings' default, so a silent line comes back on a model the pane never used. Codex
    /// does the same, and says so in the pane itself — "recorded with X but is resuming with Y".
    ///
    /// **It says nothing about a line that starts a session.** Every row names the model there
    /// (`AMB-D-865`): that model is being chosen, not restored.
    pub model_on_the_way_back: bool,
    /// How this provider is started for a step run in a clean room, or `None` where Amenbo does not
    /// know how to start it in one ([`CleanRoom`], `AMB-D-1226`).
    ///
    /// A column for the reason the flags are: the line is per provider, and a provider Amenbo cannot
    /// start that way is a row saying so rather than a branch in the code that starts it. A step run in
    /// a clean room on a provider whose row says `None` is refused before the run starts
    /// ([`crate::ops::automation_run::Unmet::CleanRoomUnsupported`]).
    pub clean_room: Option<CleanRoom>,
    /// How this provider is handed the MCP servers a clean-room step declares, or `None` where Amenbo
    /// has no way to hand it one ([`McpFlags`], [`mcp_args`]).
    ///
    /// A column for the reason the flags above are one (`AMB-D-791`): what differs between providers is
    /// how the flags are spelled, and what a row cannot become is a branch in the code that starts it.
    pub mcp: Option<McpFlags>,
    /// Whether this row has been watched starting the provider on a real machine (`AMB-T-3819`).
    ///
    /// Every row is written from the product's own documentation, and that is not the same as having
    /// seen a pane open on it and take the instruction. The mark is carried rather than the row left
    /// out: an unconfirmed row is still the best answer Amenbo has for somebody who works with that
    /// tool, and what it must not do is read as tried when nobody has tried it.
    pub confirmed: bool,
}

/// **How a provider is started for a step run in a clean room** (`AMB-D-1226`) — once, in the room's
/// folder, with its prompt written to its standard input, and left to run until it ends.
///
/// **What the line is chosen for is keeping out what the step was not handed** (`AMB-D-1225`): the
/// person's own settings and tools, a session kept past the run, a question nobody is there to answer.
/// It is not a promise of safety, and nothing here is one.
///
/// **No timeout and no output schema.** A step in a clean room runs until it ends, and what it hands
/// back is the files it writes in the room, not a document the provider checks.
pub struct CleanRoom {
    /// The arguments that follow the program, in the order they are written. The model goes after
    /// them, behind [`Launch::model_flag`] ([`clean_room_line`]), and the prompt goes in on standard
    /// input, never on the line.
    pub args: &'static [&'static str],
    /// The arguments that follow [`CleanRoom::args`] on a step that may wait for a person
    /// (`AMB-D-1227`): what makes the provider read its standard input as one message a line and keep
    /// the session going until that input is closed, so what the person types in the pane is handed on
    /// as it is sent ([`crate::ops::automation_clean_room::Talk::Turns`]).
    pub interactive_args: &'static [&'static str],
    /// **How what the agent printed is read for the kind of failure it fell over on** (`AMB-D-1234`) —
    /// the provider's own signs turned into Amenbo's words ([`failure_in`]).
    pub failures: Failures,
}

/// **The signs a provider prints when it refuses an agent**, each turned into Amenbo's word for the
/// kind ([`FailureKind`](crate::ops::automation_failure::FailureKind)), and where the time the refusal
/// lifts stands — read off the lines of JSON a clean-room agent prints ([`failure_in`]).
///
/// A column and not a branch (`AMB-D-791`, `AMB-D-1234`): what each provider prints differs, and what
/// it means is Amenbo's one list of words.
pub struct Failures {
    /// Each sign, the ones written first winning where one line carries two.
    pub signs: &'static [FailureSign],
    /// Where in a line that carries a sign the time it lifts stands, as Unix seconds — each tried in
    /// order. A time not there, or not a whole number of seconds, is no time.
    pub until: &'static [&'static [&'static str]],
}

/// One sign a provider prints when it refuses an agent: a string at `at` in a line of its JSON being
/// `is`, exactly.
pub struct FailureSign {
    /// The keys leading to the string, from the top of the line.
    pub at: &'static [&'static str],
    pub is: &'static str,
    pub kind: crate::ops::automation_failure::FailureKind,
}

/// **The kind of failure `tail` — the end of what a clean-room agent of `launch` printed — says it fell
/// over on, and when that lifts**, read with the row's [`Failures`]; `None` where no line in it carries
/// a sign, or the row has no clean-room line.
///
/// The kind is the last line carrying a sign's. The time is read off the lines carrying a sign, the
/// last one first, and is `None` where none of them holds one. A line that is not a whole JSON object —
/// the first one of a tail cut short among them — is passed over.
pub fn failure_in(
    launch: &Launch,
    tail: &str,
) -> Option<(crate::ops::automation_failure::FailureKind, Option<crate::time::Timestamp>)> {
    let failures = &launch.clean_room.as_ref()?.failures;
    let mut signed = tail.lines().rev().filter_map(|line| {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        let sign = failures
            .signs
            .iter()
            .find(|sign| json_at(&value, sign.at).and_then(serde_json::Value::as_str) == Some(sign.is))?;
        Some((sign.kind, value))
    });
    let (kind, last) = signed.next()?;
    let until_in = |value: &serde_json::Value| {
        failures.until.iter().find_map(|keys| {
            let secs = json_at(value, keys)?.as_i64()?;
            chrono::DateTime::from_timestamp(secs, 0).map(crate::time::Timestamp)
        })
    };
    let until = until_in(&last).or_else(|| signed.find_map(|(_, value)| until_in(&value)));
    Some((kind, until))
}

/// What stands at `keys` in `value`, from its top.
fn json_at<'a>(value: &'a serde_json::Value, keys: &[&str]) -> Option<&'a serde_json::Value> {
    keys.iter().try_fold(value, |v, key| v.get(key))
}

/// **What `launch` is started with for a step run in a clean room** — the row's
/// [`clean_room`](Launch::clean_room) line, its [`interactive_args`](CleanRoom::interactive_args)
/// after it on a step that may wait for a person, and the model behind
/// [`model_flag`](Launch::model_flag) last — or `None` where the row has no such line.
///
/// `model` is read as [`opening_saying`] reads it: `None`, or a name that is blank or only spaces,
/// leaves the flag off and the provider's own setting deciding (`AMB-D-865`).
pub fn clean_room_line(launch: &Launch, model: Option<&str>, interactive: bool) -> Option<Vec<String>> {
    let room = launch.clean_room.as_ref()?;
    let turns = if interactive { room.interactive_args } else { &[] };
    let mut args: Vec<String> = room.args.iter().chain(turns).map(|arg| (*arg).to_string()).collect();
    if let Some(model) = model.map(str::trim).filter(|name| !name.is_empty()) {
        args.push(launch.model_flag.to_string());
        args.push(model.to_string());
    }
    Some(args)
}

/// **How a provider is handed MCP servers** for a step run in a clean room (`AMB-D-1225`): the flag a
/// file of servers goes behind, and the flag the tools the agent is let use go behind.
///
/// Each flag takes the one argument after it. On Claude Code both may take more than one, so whoever
/// writes the rest of the line puts a flag after them, never a bare argument.
pub struct McpFlags {
    /// The flag the path of a `{"mcpServers": …}` file goes behind ([`mcp_config`]).
    pub config: &'static str,
    /// The flag the tools the agent is let use go behind, as one argument, comma-separated
    /// ([`mcp_allowed_tools`]).
    pub allowed_tools: &'static str,
}

/// **Where a clean-room step stands**, as its MCP servers are told it: the working folder of the step,
/// where it has one, the run, and the step execution.
///
/// The agent is started without these ([`crate::ops::automation_clean_room::start`]), and an MCP server
/// takes its environment from the agent, so they are written into each server's `env` instead. Only the
/// server's process reads them; they never reach the agent's context (`AMB-D-1225`).
#[derive(Clone, Copy, Debug)]
pub struct McpEnv<'a> {
    /// The step's working folder — [`crate::session::FOLDER_VAR`]. `None` is a step with none, and the
    /// variable is left out rather than set empty.
    pub folder: Option<&'a str>,
    /// The run — [`crate::session::RUN_VAR`].
    pub run: i64,
    /// The step execution — [`crate::session::RUN_STEP_VAR`].
    pub run_step: i64,
}

impl McpEnv<'_> {
    /// The `env` each server is handed. [`crate::session::STEP_VAR`] is never in it: it is what makes an
    /// `amenbo` speak for a step, and a server is not the step (`AMB-D-1016`).
    fn vars(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut vars = serde_json::Map::new();
        if let Some(folder) = self.folder {
            vars.insert(crate::session::FOLDER_VAR.into(), folder.into());
        }
        vars.insert(crate::session::RUN_VAR.into(), self.run.to_string().into());
        vars.insert(crate::session::RUN_STEP_VAR.into(), self.run_step.to_string().into());
        vars
    }
}

/// **The file a provider reads its MCP servers from**, for the servers a clean-room step is handed —
/// `{"mcpServers": {"<name>": {"type": "stdio", "command": …, "args": […], "env": {…}}}}`, the `env`
/// being where the step stands ([`McpEnv`]).
///
/// Only the servers declared on the step are written here, and nothing else: no server of the person's
/// own settings and not Amenbo's own (`AMB-D-1225`). The file is for the provider and not for the agent:
/// whoever writes it puts it outside the room the agent works in.
pub fn mcp_config(servers: &[crate::model::RunDefMcp], env: &McpEnv<'_>) -> String {
    let vars = env.vars();
    let mut by_name = serde_json::Map::new();
    for server in servers {
        by_name.insert(
            server.name.clone(),
            serde_json::json!({ "type": "stdio", "command": server.command, "args": server.args, "env": vars }),
        );
    }
    serde_json::json!({ "mcpServers": by_name }).to_string()
}

/// **The tools the agent is let use**, as the provider names them: `mcp__<server>__<tool>` for each tool
/// a server lists, and `mcp__<server>` — every tool it has — for a server that lists none.
pub fn mcp_allowed_tools(servers: &[crate::model::RunDefMcp]) -> Vec<String> {
    let mut out = Vec::new();
    for server in servers {
        if server.tools.is_empty() {
            out.push(format!("mcp__{}", server.name));
        }
        for tool in &server.tools {
            out.push(format!("mcp__{}__{tool}", server.name));
        }
    }
    out
}

/// **What `launch` is started with to hand it `servers`**, the file [`mcp_config`] wrote standing at
/// `config`: the config flag and the file, then the allowed-tools flag and the tools, comma-separated.
///
/// **A step handed no server is started with neither flag**, and its agent is handed no MCP server at
/// all: what keeps out every server it might otherwise read is the clean room's own line, not this. `None`
/// is a provider with no [`Launch::mcp`] asked to take a server, which has no line to give.
pub fn mcp_args(launch: &Launch, servers: &[crate::model::RunDefMcp], config: &Path) -> Option<Vec<String>> {
    if servers.is_empty() {
        return Some(Vec::new());
    }
    let flags = launch.mcp.as_ref()?;
    Some(vec![
        flags.config.to_string(),
        config.to_string_lossy().into_owned(),
        flags.allowed_tools.to_string(),
        mcp_allowed_tools(servers).join(","),
    ])
}

/// What a running pane is asked to change model with — the provider's own slash command, typed into
/// it the way a person would type it (`AMB-D-865`).
///
/// **There is no other road.** A model named on the launch line is settled for a program that has not
/// started yet; a pane a person has been working in for an hour started long ago, and nothing outside
/// it can reach the model it is answering on. What Amenbo can do is put the provider's own command in
/// the box and let the provider do the rest, which is the pane passing this through the way it passes
/// everything else through (`AMB-D-747`).
pub struct Switch {
    /// What is typed — `/model` for five of the six, `/models` for OpenCode.
    pub command: &'static str,
    /// Whether the model's name may go on that line ([`Carries`]).
    pub carries: Carries,
    /// Where this machine keeps the change once it is made, past the session — or `None` where the
    /// provider changes only the session in front of the reader.
    ///
    /// **It is here to be said before the press, not after** (`AMB-T-4581`). Three of these rewrite a
    /// file the person edits by hand, and a fourth keeps it in a database of its own; a control that
    /// moved somebody's default without saying so would be Amenbo writing a provider's settings by
    /// the back door, which `AMB-D-440` refuses at the front.
    ///
    /// **It is one value and holds on every operating system.** A pane given a copy of this file
    /// rather than the file is a pane whose writes would stop at the copy, and what keeps that from
    /// making this column false there is the copy being carried back into the reader's own file
    /// (`app/src-tauri/src/pane_settled.rs`) — not a second value here.
    pub keeps: Option<&'static str>,
}

/// Whether a provider's model command takes the name on its line — the one thing the six differ on
/// that costs money to get wrong (`AMB-T-4581`).
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Carries {
    /// The name goes on the line and the return settles it: `/model sonnet`, and the change is done.
    Named,
    /// The line is the command alone. A name behind it is **sent to the model as a prompt** — Codex
    /// and OpenCode were both watched billing for one — so what the press does is open the provider's
    /// own picker, and the choosing is the person's.
    Picker,
    /// The command alone opens the picker, and the name is then put in the picker's own search box
    /// rather than on the command's line. Nothing is submitted behind it: what the box narrows to is
    /// for the reader to confirm, the way every other paste into a pane is (`AMB-D-793`).
    Filter,
}

/// The command's line for a running pane, and what follows it — [`switching`]'s answer.
#[derive(PartialEq, Eq, Debug)]
pub struct Switching {
    /// What goes in the input box and is submitted, as a person typing it would.
    pub line: String,
    /// What is pasted after that line has gone, submitting nothing — the picker's search text, or
    /// `None` where there is no second half.
    pub then: Option<String>,
    /// Whether the line settles the model on its own. False is the provider's picker standing open
    /// with the choosing still to do, which is a thing a face has to say rather than claim the model
    /// has moved.
    pub settles: bool,
}

/// What to put into a pane running `launch` to move it to `model` (`AMB-D-865`).
///
/// **The name is left off the line wherever the provider would read it as a prompt.** That is the
/// whole of the branch, and it is why this is written once here rather than composed by whoever is
/// drawing the control: Codex and OpenCode were both measured sending `/model <name>` to the model
/// and being billed for the answer (`AMB-T-4581`).
///
/// A name that is blank or only spaces is no name at all, the same reading [`opening`] gives one: it
/// arrives from a text box, and `/model ` with nothing behind it is a line the reader did not mean.
pub fn switching(launch: &Launch, model: Option<&str>) -> Switching {
    let name = model.map(str::trim).filter(|one| !one.is_empty());
    match (launch.switch.carries, name) {
        (Carries::Named, Some(name)) => Switching {
            line: format!("{} {name}", launch.switch.command),
            then: None,
            settles: true,
        },
        (Carries::Filter, Some(name)) => Switching {
            line: launch.switch.command.to_string(),
            then: Some(name.to_string()),
            settles: false,
        },
        _ => Switching {
            line: launch.switch.command.to_string(),
            then: None,
            settles: false,
        },
    }
}

/// What a running pane is asked to change its own session name with — the provider's own slash
/// command, typed into it the way a person would type it (`AMB-D-872`).
///
/// **Amenbo's card is the name; this is the copy.** A provider that titles its own sessions takes the
/// title from what it was told, and every pane Amenbo opens is told the same opening instruction — so
/// that provider's own list of sessions comes back reading the same title down the column. Typing the
/// card in as a rename is what parts them there.
///
/// Unlike [`Switch`] there is no branch on where the name goes: all four were watched taking it on
/// the command's own line (`AMB-T-4652`), so nothing here answers [`Carries`].
pub struct Rename {
    /// What is typed — `/rename` for all four of the ones that have it.
    pub command: &'static str,
    /// How long a name this provider takes, in characters, or `None` where none was found.
    ///
    /// It is measured rather than documented: Copilot refuses at 101 and says so, and the other
    /// three took 127 characters without a word (`AMB-T-4652`). Amenbo's own names are cut to
    /// [`crate::frames::NAME_LIMIT`] before they get here, which is under every bound in the table —
    /// the column is what keeps that true when a row is added.
    pub limit: Option<usize>,
    /// Whether the pane's terminal title (OSC 0) moves with the name, or only the provider's own
    /// list of sessions does.
    ///
    /// Codex is the row this is false on: it renames the thread and leaves the title on the folder's
    /// name (`AMB-T-4652`). It is said here because the two faces of one rename are what a reader
    /// compares, and a face that promised both would be wrong on that pane.
    pub titles: bool,
}

/// How a pane comes back into the session it was running — the resume catalog's column
/// (`AMB-D-869`).
///
/// **All six have a way back, and no two of them spell it alike** (`AMB-T-4630`). What parts them
/// is not the spelling but who decides which session: three take a handle Amenbo hands them as the
/// session starts, one of those three takes an unknown one and creates it, one names its own and
/// has to be asked afterwards, and two are told nothing at all and come back to whatever the home
/// they were pointed at last held. So the column carries the halves separately —
/// [`back`](Resume::back) is the way in, [`issue`](Resume::issue) is who decides.
///
/// **`None` here is a row that cannot come back, and no row is on it.** Codex stood there while
/// what it came back into was not known to be recorded where Amenbo points it, and came off again
/// once that was measured (`AMB-T-4666`, `AMB-T-4678`, `AMB-T-4679`). The shape is kept because a
/// provider can lose its way back the same way, and what stands here is what a reader is told
/// before they close the window (`AMB-T-4676`).
pub struct Resume {
    /// How the line is put back into the session it was running ([`Back`]).
    pub back: Back,
    /// How a handle Amenbo decided is put on the line as the session **starts**, or `None` where
    /// nothing is put there — the provider names its own and it has to be read back afterwards
    /// ([`ask`](Resume::ask)), or it is not a handle the line carries at all ([`Back::Words`]).
    pub issue: Option<Issue>,
    /// How this provider is asked which sessions it has, for the row that names its own — or `None`
    /// where the answer is not something to go and ask for.
    pub ask: Option<crate::agent_sessions::Ask>,
}

/// What a line says to come back into a session with (`AMB-D-869`).
///
/// **The two are not the same move.** A handle names one session out of all of them, so it goes
/// beside everything else the line carries; a subcommand is what the program is being asked to do,
/// so it comes first and nothing may go in front of it.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Back {
    /// The flag a handle goes behind — `--resume` for three of them, `-s` for OpenCode.
    Behind(&'static str),
    /// Words at the head of the line, with no handle anywhere on it — a subcommand on one row and a
    /// flag with a word behind it on another, which is why what is kept here is words rather than
    /// either. Gemini's `--resume latest` means "the newest session recorded in the home this pane
    /// was started in", so what picks the session is the environment and not the line
    /// (`app/src-tauri/src/pane_home.rs`, `AMB-D-875`). Codex's `resume --last` means the same
    /// thing (`AMB-D-869`, `AMB-T-4665`).
    Words(&'static [&'static str]),
}

impl Resume {
    /// Whether a handle written down for this row is one the line carries — a session id the
    /// provider is asked for by name.
    ///
    /// It is the question a caller holding a written-down handle asks before believing it names a
    /// session: what is kept for a [`Words`](Back::Words) row is the place the pane runs in, and a
    /// place is not a claim that a conversation was ever had there.
    pub fn carries_a_handle(&self) -> bool {
        matches!(self.back, Back::Behind(_))
    }

    /// Whether what comes back for this row is the place the pane runs in rather than anything on
    /// its line — the question a caller asks before going to the trouble of making that place.
    ///
    /// It is the exact other side of [`carries_a_handle`](Resume::carries_a_handle), and it is
    /// asked of the catalog rather than of the provider's name: a row whose way back is taken down
    /// stops being given a home by the same sentence that stops it being asked to come back
    /// (`app/src-tauri/src/pane_home.rs`, `AMB-T-4678`).
    pub fn comes_back_by_a_place(&self) -> bool {
        matches!(self.back, Back::Words(_))
    }
}

/// Who decides the handle a session starts under (`AMB-T-4630`).
///
/// It is an enum rather than a second flag column because the two spellings mean different things
/// to the provider: one is being told the id of a session it is about to create, and the other is
/// being asked to come back into a session that does not exist yet.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Issue {
    /// A flag of the provider's own for it — `--session-id <uuid>`, which the two that have one
    /// take beside the opening prompt.
    Flag(&'static str),
    /// The same flag as coming back. Cursor was watched creating a session under a handle it had
    /// never seen, so the way in and the way it starts are one line (`AMB-T-4630`).
    Back,
}

/// The handle a pane is opened on — one Amenbo has just decided, or the one the pane came back
/// with (`AMB-D-869`).
///
/// The two are separate because the flag they go behind can be, and the caller is the only one that
/// knows which it is holding: a handle read off a pane's row is a session that exists, and one
/// [`issue`] has just minted is a name for a session about to be made.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Handle<'a> {
    /// A handle Amenbo decided, for a session the provider is about to create under it.
    New(&'a str),
    /// The handle a pane came back with, for the session it was running.
    Back(&'a str),
}

/// A handle for a session about to start on `launch`, where Amenbo is the one that decides it.
///
/// `None` for the three rows it is not Amenbo's to decide: OpenCode names its own and is asked
/// afterwards ([`Resume::ask`]), and Codex and Gemini are told nothing on their lines and come back
/// by the home they run in ([`Back::Words`], `AMB-D-869`, `AMB-D-875`).
///
/// **A version 4 UUID, because that is the shape the providers were watched taking** — Claude Code
/// refuses `--session-id` anything else, and the other two were only ever handed one
/// (`AMB-T-4630`). The randomness is the operating system's, the same source a pane's own session
/// id is drawn from: a handle is written down and read back a run later, so a counter would name
/// one session this run and a different one the next.
pub fn issue(launch: &Launch) -> Option<String> {
    launch.resume.as_ref()?.issue.map(|_| uuid_v4())
}

/// Sixteen bytes of the operating system's randomness, spelled as a version 4 UUID.
///
/// Reached from beside the catalog as well: a pane's id is the same shape, drawn from the same
/// source, and the step that stopped counting them draws its replacements here
/// (`crate::store_engine::migrate`, `AMB-D-897`).
pub(crate) fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("failed to draw OS randomness");
    // The two fields a version 4 UUID is read by: the version in the high nibble of byte 6, and the
    // variant in the top bits of byte 8. A provider that parses the text checks both.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// Every AI Amenbo knows how to start, in the order a face offers them — the launch catalog
/// (`AMB-D-791`). Wider than [`HARNESSES`]: a provider earns a row here by being startable, whether or
/// not its session-start hook is one Amenbo can write.
pub static LAUNCHES: &[Launch] = &[
    Launch {
        id: "claude-code",
        label: "Claude Code",
        command: "claude",
        // The prompt is this one's first argument; `-p` is the form that prints and exits.
        prompt_flag: None,
        // Aliases (`opus`, `haiku`) and full names are both taken here.
        model_flag: "--model",
        // No list door at all: `claude models` is read as a prompt and answered by the model itself
        // (`AMB-T-4581`). What names the aliases is the help text, so the help text is what is read.
        models: Some(crate::agent_models::Ask {
            args: &["--help"],
            reading: crate::agent_models::Reading::HelpAliases,
        }),
        // `/model sonnet` settles it in one line, and settles it as the reader's own default: the
        // session-only form is a key pressed inside the picker and there is no line that spells it
        // (`AMB-T-4581`).
        switch: Switch {
            command: "/model",
            carries: Carries::Named,
            keeps: Some("~/.claude/settings.json"),
        },
        // Watched renaming the thread and the title both, and taking the name on the line
        // (`AMB-T-4652`).
        rename: Some(Rename { command: "/rename", limit: None, titles: true }),
        // Takes the id of the session it is about to make, and refuses anything that is not a
        // UUID. Coming back on one it has no record of is an error and exit 1 (`AMB-T-4630`).
        resume: Some(Resume {
            back: Back::Behind("--resume"),
            issue: Some(Issue::Flag("--session-id")),
            ask: None,
        }),
        // Comes back on the model its own record last named, and a name on this line overrides it
        // and is written into that record — so the override outlives the line that made it, and the
        // model the person chose is not come back to by leaving it off later (`AMB-T-4694`).
        model_on_the_way_back: false,
        // `-p` runs once and exits, and takes its prompt on standard input when none is on the line.
        // Its stream-json output is refused under `-p` without `--verbose`, and
        // `--include-partial-messages` prints the sentence it writes and a tool's arguments as they are
        // made, for the pane to draw (`crate::ops::automation_clean_room_view`). `--restricted` takes off the
        // tools that run commands and the user's, project's and local settings, and keeps the file tools
        // inside the working folder; `--strict-mcp-config` starts no MCP server but those named in a
        // `--mcp-config` on the same line (`mcp_args`), and none at all without one; `--tools` names
        // the file tools the room is worked with. Nobody is there to answer a permission prompt, so
        // none is asked (`AMB-T-17880`, `AMB-T-17892`). On a step that may wait for a person,
        // `--input-format stream-json` takes the prompt and each later message as a `user` line on
        // standard input, alongside the stream-json output, and the session lasts until that input is
        // closed (`AMB-T-17904`).
        clean_room: Some(CleanRoom {
            args: &[
                "-p",
                "--verbose",
                "--output-format",
                "stream-json",
                "--include-partial-messages",
                "--restricted",
                "--strict-mcp-config",
                "--tools",
                "Read,Write,Edit,Glob,Grep",
                "--permission-mode",
                "acceptEdits",
                "--permission-prompts",
                "none",
                "--no-session-persistence",
            ],
            interactive_args: &["--input-format", "stream-json"],
            // A usage limit is said twice over: the message it ends on carries `api_error`, and the
            // `rate_limit_event` line before it a `rate_limit_info` whose `status` is `rejected` — the
            // top-level one, not a window's in `unifiedWindows`. `allowed_warning` is not a refusal.
            // Neither `error: "rate_limit"` nor the sentence it is told in is read: the one is said of
            // other refusals too, and the other changes with the version. `resetsAt` is Unix seconds.
            failures: Failures {
                signs: &[
                    FailureSign {
                        at: &["api_error"],
                        is: "usage_limit_reached",
                        kind: crate::ops::automation_failure::FailureKind::Limit,
                    },
                    FailureSign {
                        at: &["rate_limit_info", "status"],
                        is: "rejected",
                        kind: crate::ops::automation_failure::FailureKind::Limit,
                    },
                ],
                until: &[&["rate_limit_info", "resetsAt"], &["api_error_params", "rate_limit_info", "resetsAt"]],
            },
        }),
        // `--strict-mcp-config` on a clean room's line keeps out every server not in this file.
        mcp: Some(McpFlags { config: "--mcp-config", allowed_tools: "--allowedTools" }),
        confirmed: true,
    },
    Launch {
        id: "codex-cli",
        label: "Codex CLI",
        command: "codex",
        prompt_flag: None,
        model_flag: "-m",
        // Answers without a key — the same list with `CODEX_HOME` empty — and its `slug` is the
        // spelling `-m` takes (`AMB-T-4576`).
        models: Some(crate::agent_models::Ask {
            args: &["debug", "models"],
            reading: crate::agent_models::Reading::CodexCatalog,
        }),
        // A name behind `/model` here is sent to the model as a prompt: the measurement reached the
        // API and came back with a usage limit (`AMB-T-4581`). The picker it opens is two steps —
        // model, then reasoning — and both of them are the reader's.
        switch: Switch {
            command: "/model",
            carries: Carries::Picker,
            keeps: Some("~/.codex/config.toml"),
        },
        // The one row the rename is half-seen on: the thread takes the name, the terminal title
        // stays on the folder it was started in (`AMB-T-4652`).
        rename: Some(Rename { command: "/rename", limit: None, titles: false }),
        // The one row that comes back by a subcommand. Which session it is stays the home the
        // pane was started in — a variable and a directory to keep (`AMB-T-4640`,
        // `app/src-tauri/src/pane_home.rs`) — so the line has only to say "the last one", and there
        // is no handle on it to be wrong (`AMB-T-4665`). Nothing is issued and nothing is asked for
        // the same reason: the place decides, and Amenbo already made the place.
        //
        // **Taken down once and put back** (`AMB-T-4678`, `AMB-T-4679`). What took it down was a
        // TUI session watched leaving nothing behind in a home of this shape, which would have left
        // `resume --last` opening a fresh conversation without a word about it — the worst of the
        // three things a pane can do (`AMB-T-4666`). Measured again with the home as this build
        // makes it, the session is recorded and `resume --last` comes back into it; what the first
        // measurement had was a home with no `config.toml` in it, where the TUI takes no typed line
        // at all, so there was never a conversation to record.
        resume: Some(Resume { back: Back::Words(&["resume", "--last"]), issue: None, ask: None }),
        // Falls to `config.toml`'s default on the way back and says so itself — "recorded with X but
        // is resuming with Y" (`AMB-T-4694`).
        model_on_the_way_back: true,
        clean_room: None,
        mcp: None,
        confirmed: true,
    },
    Launch {
        id: "github-copilot",
        label: "GitHub Copilot CLI",
        command: "copilot",
        // `-p` runs a prompt and exits here, so the interactive one is spelled separately.
        prompt_flag: Some("-i"),
        model_flag: "--model",
        // The one provider with nowhere to ask: no list command, and its ACP session offers a mode
        // and a permission and no model at all (`AMB-T-4581`). What `copilot help config` prints is
        // a paragraph of documentation, which is a table Amenbo would be copying rather than asking
        // for — and the measured one was wrong for this account in all 26 rows (`AMB-T-4576`).
        models: None,
        // The one provider whose switch is session-only by design: its own picker says so, and the
        // default is moved by a different command (`/config model`) that Amenbo does not send.
        switch: Switch { command: "/model", carries: Carries::Named, keeps: None },
        // The only one that answers with a bound: 101 characters is refused in its own words
        // (`AMB-T-4652`), counted in characters rather than bytes.
        rename: Some(Rename { command: "/rename", limit: Some(100), titles: true }),
        // Takes the id it is about to make, the same as Claude Code. Coming back on one it does not
        // know is the one row that neither stops nor carries on quietly: it says so in the pane and
        // then stands there as a new session (`AMB-T-4630`).
        resume: Some(Resume {
            back: Back::Behind("--resume"),
            issue: Some(Issue::Flag("--session-id")),
            ask: None,
        }),
        // The row that is off for the account rather than for the conversation: a model name this
        // account cannot reach is exit 1 with no session opened, and what Amenbo holds is one name
        // per provider. Whether it restores its own could not be measured — the account that was
        // asked can reach only `auto` (`AMB-T-4694`).
        model_on_the_way_back: false,
        clean_room: None,
        mcp: None,
        confirmed: true,
    },
    Launch {
        id: "gemini-cli",
        label: "Gemini CLI",
        command: "gemini",
        // A bare query is interactive by default, but the default is a setting: the flag that says
        // "run this and stay" is not.
        prompt_flag: Some("-i"),
        model_flag: "-m",
        // Asked over ACP, which is this one's only list door (`AMB-T-4581`). The pane itself is
        // still a terminal running the ordinary TUI — what `AMB-D-747` refused is filling a pane
        // with ACP, and this is a second process started to ask one question and killed.
        models: Some(crate::agent_models::Ask {
            args: &["--acp"],
            reading: crate::agent_models::Reading::AcpSession,
        }),
        // An argument here is dropped without a word, so the line would look like it worked and
        // change nothing. What opens is a two-step picker, and remembering the answer past this
        // session is a toggle inside it that starts off.
        switch: Switch { command: "/model", carries: Carries::Picker, keeps: None },
        // No such command at all — typed in, it goes to the model as a sentence and is answered as
        // one (`AMB-T-4652`), which is why this is `None` rather than a row with a spelling.
        rename: None,
        // **The row that comes back by a place** (`AMB-D-875`). No handle can go on this line at
        // all: this provider runs as a supervisor over its own work process and re-spawns it on the
        // *same* argv whenever it asks to restart — the trust prompt being answered, the auth type
        // changing, a setting being written — and the second start exits on the session the first
        // one already made (`Session ID "…" already exists`, `AMB-T-4659`), taking the pane with
        // it. Reading a handle back afterwards is no road either: `--list-sessions` names sessions
        // by index and summary within one working folder, so two panes on one repository cannot be
        // told apart in it (`AMB-T-4664`).
        //
        // So which session it is stays the home the pane was started in — a variable and a
        // directory to keep (`app/src-tauri/src/pane_home.rs`) — and the line has only to ask for
        // the latest one, with no handle on it to be wrong. Nothing is issued and nothing is asked
        // for the same reason: the place decides, and Amenbo already made the place. A home with no
        // conversation in it answers plainly with a new one (`AMB-T-4677`).
        resume: Some(Resume { back: Back::Words(&["--resume", "latest"]), issue: None, ask: None }),
        // Restores nothing: a line that says no model comes back on this machine's default, which is
        // not what the pane was running. So this line names one, and the name it is handed is the
        // pane's own rather than the provider's (`AMB-T-4694`, `AMB-T-4698` —
        // `crate::frames::SavedPane::model`).
        model_on_the_way_back: true,
        clean_room: None,
        mcp: None,
        confirmed: true,
    },
    Launch {
        id: "opencode",
        label: "OpenCode",
        command: "opencode",
        // The base command's own flag. `opencode run` takes a prompt too and is the non-interactive
        // form, so a pane started that way would hold a program that has already printed and gone.
        prompt_flag: Some("--prompt"),
        // A name here is `provider/model`, not a model on its own. The flag is the base command's, like
        // the prompt's above it — `opencode run` spells it the same, and that is the form to stay off.
        model_flag: "-m",
        // Answers without a key, and the list is whatever this machine's providers come to — add a
        // key and the same command answers with more (`AMB-T-4576`).
        models: Some(crate::agent_models::Ask {
            args: &["models"],
            reading: crate::agent_models::Reading::QualifiedLines,
        }),
        // Spelled with the plural, and a name on its line is billed the way Codex's is. What the
        // picker offers instead is a search box that takes the name as text, which is why this is
        // the one row whose second half goes anywhere (`AMB-T-4581`).
        switch: Switch {
            command: "/models",
            carries: Carries::Filter,
            keeps: Some("~/.local/share/opencode/opencode.db"),
        },
        // The second one with no rename: the command is not offered, and the title it shows comes
        // from whatever it was first said (`AMB-T-4652`).
        rename: None,
        // The one row that names its own handle: there is no flag to be told one, so the pane is
        // started and the id is read back out of the provider's own list afterwards
        // (`AMB-T-4630`).
        resume: Some(Resume {
            back: Back::Behind("-s"),
            issue: None,
            ask: Some(crate::agent_sessions::Ask {
                args: &["session", "list", "--format", "json"],
                reading: crate::agent_sessions::Reading::JsonSessions,
            }),
        }),
        // Comes back on the model its own database last recorded, and an override on this line is
        // written into that database — the same shape as Claude Code's (`AMB-T-4694`).
        model_on_the_way_back: false,
        clean_room: None,
        mcp: None,
        confirmed: true,
    },
    Launch {
        id: "cursor",
        label: "Cursor",
        command: "cursor-agent",
        // Not `agent`, the shorter name this was also given: it is a general enough word that a script
        // of the reader's own could answer to it, and starting that would open a pane on somebody
        // else's program.
        prompt_flag: None,
        model_flag: "--model",
        // The one that needs the reader signed in: unauthenticated it exits 1 and names the ways to
        // sign in, which reaches a face as no models rather than as a message (`AMB-T-4576`).
        models: Some(crate::agent_models::Ask {
            args: &["--list-models"],
            reading: crate::agent_models::Reading::IdThenLabel,
        }),
        // Takes the name as a filter on its line and settles on the return, which is the same one
        // press as the two above it.
        switch: Switch {
            command: "/model",
            carries: Carries::Named,
            keeps: Some("~/.cursor/cli-config.json"),
        },
        // Takes the name on the line and moves both faces, saying nothing on the screen about it
        // (`AMB-T-4652`).
        rename: Some(Rename { command: "/rename", limit: None, titles: true }),
        // One flag both ways: a handle it has never seen is created under that handle, so the line
        // that starts a session and the line that comes back into one are the same
        // (`AMB-T-4630`). **A handle it cannot find is a new session and no word about it** — the
        // one row that fails silently, and `AMB-D-869` leaves it there rather than covering for it.
        resume: Some(Resume { back: Back::Behind("--resume"), issue: Some(Issue::Back), ask: None }),
        // Comes back on the session's own model, reading its settings file for a new session and not
        // for a resumed one. A name on this line overrides it (`AMB-T-4694`).
        model_on_the_way_back: false,
        clean_room: None,
        mcp: None,
        confirmed: true,
    },
];

/// The launch row with this [`id`](Launch::id), or `None` when nothing lists it.
pub fn find_launch(id: &str) -> Option<&'static Launch> {
    LAUNCHES.iter().find(|launch| launch.id == id)
}


/// The configuration for one harness, with the launch instruction in place. `cmd` is the launch command
/// name ([`crate::config::Paths::command_name`]), so a dev-channel build describes wiring for the binary
/// the user is actually running.
///
/// This is the payload, not the hand-over: what a face gives a reader is [`request`], which carries this
/// inside it. It is public because the two are separately true — a caller standing in for the AI that
/// does the merge needs the settings alone, and reading them out of the request's prose would make that
/// caller the judge of prose it does not own.
pub fn configuration(harness: &Harness, cmd: &str) -> String {
    let instruction = json_escaped(&crate::agents::launch_instruction(cmd), harness.json_layers);
    harness.template.replace("{instruction}", &instruction)
}

/// What `launch` is started with so that the launch instruction is the first thing said to it: the
/// arguments that follow the program ([`Launch::command`]), in the order they are written — and,
/// where the line comes back into a conversation that has already had one, the arguments without it
/// (`handle` below).
///
/// **An argument rather than something typed at the program**, because it is the certain route: the
/// agent is handed this before it starts, so nothing about what it draws first can eat it, and it is
/// done in one move. A terminal cannot know when the agent in it is ready to be typed at, and there is
/// no signal that says so — a program turns bracketed paste on within a tenth of a second of starting,
/// long before it has drawn an input box (`AMB-T-3819`).
///
/// **That is a reason to prefer this route, and no longer a reason there is only one.** Typing at the
/// program was refused here on two grounds — that readiness cannot be known, and that a trust prompt
/// standing in front would eat what was typed — and both were grounds against typing *blind*. Amenbo
/// holds the reading side of the terminal as well, so the sentence can be pasted, watched for on the
/// screen, and submitted only once it is there; neither ground survives that (`AMB-D-793`, walked in
/// `app/src-tauri/src/handover.rs`). It stays the second route rather than the first: it is a loop with
/// a patience and a way of running out of one, and this is an argument.
///
/// `cmd` is the launch command name ([`crate::config::Paths::command_name`]), so a dev-channel build
/// tells the agent to run the binary the person is actually running — the same text, and the same
/// reason, as [`configuration`].
///
/// **Nothing here is quoted or escaped.** What comes back is an argument list, and the shell it will be
/// written into belongs to the caller (`app/src-tauri/src/launch.rs`): a quoting rule chosen in core
/// would be one written for a shell core cannot see.
///
/// What is said is [`crate::agents::pane_instruction`] rather than the launch instruction alone: this
/// route opens panes and nothing else, and a pane is where the talk vocabulary can be used.
///
/// **`model` is the provider's own name for a model, or `None` for however the provider is already
/// set up.** Nothing is named where nobody chose one: an unchosen model leaves the flag off the line
/// entirely, so the CLI's own setting — which is where the answer lived before Amenbo asked — keeps
/// deciding (`AMB-D-865`). A name that is blank or only spaces is read as no choice for the same
/// reason: it reaches here from a text field, and passing it on would open the pane on
/// `--model ''`, which every one of these providers refuses.
///
/// It goes in front of the prompt, which is where all six were watched taking it (`AMB-T-4576`), and
/// in front of [`prompt_flag`](Launch::prompt_flag) because that flag takes the argument straight
/// after it.
///
/// **A line that comes back names it only where the provider would not restore it**
/// ([`model_on_the_way_back`](Launch::model_on_the_way_back), `AMB-T-4694`). Three of the rows come
/// back on the model the pane was having the conversation on, and a name put on that line is not
/// agreement with them — it overrides what the person had chosen in that pane, and on two of the
/// three it overrides it in the session's own record, where leaving the flag off next run does not
/// undo it.
///
/// **`handle` is the session this pane is opened on, and `None` is a pane opened on none**
/// ([`Handle`], `AMB-D-869`). It rides on the same line as the opening prompt rather than in a
/// second move: every row that takes a handle takes the two together.
///
/// **A line that comes back into a conversation says nothing** ([`Handle::Back`], `AMB-T-4663`).
/// The instruction is a first thing to say, and a conversation being resumed has already been said
/// one: said again it arrives as a turn the person never took, and the agent spends it looking up
/// what it was told the run before. The flag goes with it — [`prompt_flag`](Launch::prompt_flag)
/// exists to take a prompt, and with no prompt behind it it would take whatever came next.
///
/// **A handle Amenbo has just decided is not that**, even on the row that starts a session under
/// the flag it comes back on ([`Issue::Back`]): the session is being made here, so it is told where
/// it is working. Nor is the row that has no way back at all ([`Resume`] `None`): nothing on that
/// line resumes anything, so every line it has is a session starting.
///
/// **The row that comes back by a subcommand is silent on the way back like the rest**
/// ([`Back::Words`]). Two reasons meet on it: the conversation it lands in has been told already,
/// and `codex resume` reads a bare argument as the session to open — so a sentence put there would
/// not be a prompt at all, it would be a session name nothing answers to (`AMB-T-4665`).
///
/// **What a provider does with a handle it cannot find is still the provider's**: Cursor opens a new
/// session and says nothing about it, and that session now starts unsaid as well. `AMB-D-869` left
/// that row where it stands rather than covering for it, and this changes only what it is said.
pub fn opening(
    launch: &Launch,
    cmd: &str,
    model: Option<&str>,
    handle: Option<Handle<'_>>,
) -> Vec<String> {
    opening_saying(launch, &crate::agents::pane_instruction(cmd), model, handle)
}

/// The same line, with **something other than the launch instruction** as the opening prompt — what an
/// automation's step is started on (`AMB-T-5251`).
///
/// A step is not a pane somebody opened and will go on talking in: it is one prompt, carried out once,
/// and the terminal is taken down when it reports. So the sentence that points an agent at
/// `agent --json` is not what it is owed — it is owed the step's own text, which already carries
/// everything the step is about ([`crate::ops::automation_step`]), the way in among it.
///
/// Everything else is [`opening`]'s: the same flag, in the same place on the line, and the same
/// silence where a conversation is being carried on rather than started. **A step never carries one
/// on** — a run opens a session per step and comes back into none — so in practice `handle` is
/// [`Handle::New`] or nothing, and the arm that would drop the prompt is not reached.
pub fn opening_saying(
    launch: &Launch,
    say: &str,
    model: Option<&str>,
    handle: Option<Handle<'_>>,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let way_back = resuming(launch, handle);
    let carrying_on = way_back.is_some() && matches!(handle, Some(Handle::Back(_)));
    // A subcommand is what the program is being asked to do, so it goes at the head and the model
    // and the prompt follow it — `codex resume --last -m <model>`, never the other way about.
    if let Some(Put::Head(words)) = way_back {
        args.extend(words.iter().map(|word| (*word).to_string()));
    }
    // A conversation carried on keeps the model it was being had on, except on the rows where the
    // provider would not bring that model back (`AMB-T-4694`).
    let naming_a_model = model.filter(|_| !carrying_on || launch.model_on_the_way_back);
    if let Some(model) = naming_a_model.map(str::trim).filter(|name| !name.is_empty()) {
        args.push(launch.model_flag.to_string());
        args.push(model.to_string());
    }
    if let Some(Put::Beside(flag, id)) = way_back {
        args.push(flag.to_string());
        args.push(id.to_string());
    }
    if !carrying_on {
        args.extend(launch.prompt_flag.map(str::to_string));
        args.push(say.to_string());
    }
    args
}

/// Where this row's way back goes on the line — the answer [`resuming`] gives.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum Put<'a> {
    /// A subcommand at the head of the line ([`Back::Words`]), with nothing in front of it.
    Head(&'static [&'static str]),
    /// A handle behind a flag ([`Back::Behind`]), beside everything else the line carries.
    Beside(&'static str, &'a str),
}

/// What this row's launch line says to come back into a session, and where it goes — or nothing
/// where this line resumes nothing.
///
/// Four ways to have nothing, and they are different things: the pane is being opened on no session
/// at all, the row has no way back ([`Launch::resume`]), the row names its own handle and the one it
/// will name is not known yet ([`Resume::ask`]), or the row comes back by a subcommand and so has no
/// handle to start a session under. None of them is a flag with an empty value, which is what every
/// provider would refuse.
fn resuming<'a>(launch: &Launch, handle: Option<Handle<'a>>) -> Option<Put<'a>> {
    let resume = launch.resume.as_ref()?;
    match (handle?, resume.back) {
        // What names the session for a subcommand row is not on the line, so the handle written down
        // for it is not read here — it is the place the pane runs in, which the caller has already
        // pointed it at (`app/src-tauri/src/pane_home.rs`).
        (Handle::Back(_), Back::Words(words)) => Some(Put::Head(words)),
        (Handle::Back(id), Back::Behind(flag)) => Some(Put::Beside(flag, id)),
        // A handle Amenbo decided, for a session about to be made under it. A subcommand row issues
        // none — there is nowhere on its line for one — so its `issue` is `None` and this falls out.
        (Handle::New(id), Back::Behind(back)) => match resume.issue? {
            Issue::Flag(flag) => Some(Put::Beside(flag, id)),
            Issue::Back => Some(Put::Beside(back, id)),
        },
        (Handle::New(_), Back::Words(_)) => None,
    }
}

/// What a face hands the reader for one harness: a request addressed to the AI they work with, carrying
/// the [`configuration`] (`AMB-D-440`).
///
/// **The reader's AI is the hand that edits the file**, which is what the wording has to make true.
/// Amenbo still writes nothing — the request travels through the reader, who decides whether to give it
/// to anyone — but the work it asks for is an edit to an existing file, so it says so: which file, that
/// what is already in there stays, and that nothing else is to change. Handing over a whole settings
/// document instead left that judgment with the reader, who then had to merge by hand exactly when their
/// file was not empty.
///
/// English, like the launch instruction and the managed block: the recipient is a model, and one text is
/// one text to keep in step with the wording those two carry.
pub fn request(harness: &Harness, cmd: &str) -> String {
    format!(
        "Please start this folder's AI on Amenbo, by wiring {label}'s session-start hook.\n\
         \n\
         Merge the configuration below into `{paste_into}` in this folder. Keep everything that file \
         already holds — add to its hooks rather than replacing them — and create it if it is not \
         there. Change nothing else, and tell me what you changed.\n\
         \n\
         ```json\n\
         {configuration}\n\
         ```\n\
         \n\
         Once it is in place, every session in this folder opens by running `{cmd} agent --json`.",
        label = harness.label,
        paste_into = harness.paste_into,
        configuration = configuration(harness, cmd),
    )
}

/// `text` as the body of a JSON string, `layers` deep. Nothing in the instruction needs escaping today —
/// which is exactly why this is here: the escape is what keeps that from being a property of the
/// sentence, so rewording it can never quietly emit a configuration that will not parse.
fn json_escaped(text: &str, layers: u8) -> String {
    let mut out = text.to_string();
    for _ in 0..layers {
        // serde_json writes the surrounding quotes; the body is what goes inside the template's own.
        let quoted = serde_json::to_string(&out).unwrap_or_else(|_| format!("\"{out}\""));
        out = quoted[1..quoted.len() - 1].to_string();
    }
    out
}

/// What a folder says about one harness: wired, and where it says so (`AMB-D-440`). `wired_at` is the
/// file the wiring was read from — a user told "unwired" while a file of theirs says otherwise needs to
/// know which file Amenbo looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Wiring {
    /// The harness this answers for ([`Harness::id`]).
    pub id: &'static str,
    /// The harness's own name, so a face can render this row without a second lookup.
    pub label: &'static str,
    /// Where the wiring was found, relative to the probed folder — `None` when there is none.
    pub wired_at: Option<PathBuf>,
    /// Whether the folder shows a trace of this provider being used here — its [`home`](Harness::home)
    /// directory exists. It is what lets a notice name the provider this user actually has instead of
    /// reciting the catalog, and it is independent of the wiring: a traced provider is usually the
    /// unwired one worth mentioning, and an untraced one is not evidence of anything either way.
    pub traced: bool,
}

impl Wiring {
    /// Whether this folder is wired for the harness.
    pub fn wired(&self) -> bool {
        self.wired_at.is_some()
    }
}

/// Every harness's answer for `dir`, in [`HARNESSES`] order. `cmd` is the launch command name, so the
/// dev channel is not read as the production binary's wiring and the other way round.
///
/// The judgment is deliberately shallow: a settings file counts as wired when it names both the launch
/// command's `agent` call and the provider's session-start event. Neither on its own is the wiring — a
/// folder can call `agent` from some other hook, and a session-start hook can be doing something else
/// entirely — and parsing five schemas to say more would still not answer the question anybody actually
/// has, which is whether the hook fires. See the module docs.
pub fn probe(dir: &Path, cmd: &str) -> Vec<Wiring> {
    HARNESSES
        .iter()
        .map(|harness| Wiring {
            id: harness.id,
            label: harness.label,
            wired_at: wired_at(dir, harness, cmd),
            traced: dir.join(harness.home).is_dir(),
        })
        .collect()
}

/// The files a folder leaves standing instructions for an AI in, whichever one opens it — the second
/// sign that an AI is worked with here (`AMB-D-680`).
///
/// They are kept out of the catalog on purpose. A [`Harness`] row's [`home`](Harness::home) says *which*
/// provider a folder uses, because that is what the request it is handed is written for, and `AGENTS.md`
/// is shared by several vendors: folding it in would leave a notice unable to say whose text to offer.
/// Here the question is only whether anybody is working with an AI in this folder, and for that the file
/// answers without naming anyone.
const INSTRUCTIONS: &[&str] = &["CLAUDE.md", "AGENTS.md"];

/// Whether this folder shows any sign of an AI being worked with in it (`AMB-D-680`): a provider's own
/// directory ([`Wiring::traced`], read off `found` rather than the disk a second time), or standing
/// instructions of the reader's own ([`instructed`]).
///
/// Either is enough — a folder holding `.claude` and nothing written down is worked in, and so is one
/// holding the reverse — so this is the two read together and never a list of who.
///
/// It exists for one judgment: a folder reached over MCP, showing none of this, is one nothing opens a
/// shell in, and a session-start hook there would never fire (`AMB-D-680`). Nothing else asks it, and
/// the answer is deliberately generous — a report withheld is a setup the reader never learns is
/// unfinished, so a sign that is only half a sign still counts.
pub fn ai_in_use(dir: &Path, found: &[Wiring]) -> bool {
    found.iter().any(|one| one.traced) || INSTRUCTIONS.iter().any(|name| instructed(&dir.join(name)))
}

/// Whether an instruction file holds a word the **reader** put there.
///
/// Its being on disk says nothing on its own: binding a folder writes Amenbo's own managed block into
/// both of these files ([`crate::agents::upsert_into_dir`]), and every folder this is asked about is
/// bound — so a rule reading their presence would never once fire. What counts is content outside that
/// block, or a file Amenbo never wrote into at all.
fn instructed(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    match crate::agents::strip_managed(&text) {
        // Nothing of Amenbo's in it, so the whole file is the reader's.
        None => !text.trim().is_empty(),
        Some(theirs) => !theirs.trim().is_empty(),
    }
}

/// The first of a harness's [`places`](Harness::places) whose text carries the wiring, as a path relative
/// to `dir`.
fn wired_at(dir: &Path, harness: &Harness, cmd: &str) -> Option<PathBuf> {
    let call = format!("{cmd} agent");
    harness.places.iter().find_map(|place| {
        settings_files(dir, place).into_iter().find(|relative| {
            std::fs::read_to_string(dir.join(relative))
                .is_ok_and(|text| text.contains(&call) && contains_ignoring_case(&text, harness.event))
        })
    })
}

/// The settings files one `place` stands for, relative to `dir`: the path itself, or — when it is a
/// directory — every `*.json` directly inside it, name-sorted so a probe's answer does not depend on the
/// filesystem's order.
fn settings_files(dir: &Path, place: &str) -> Vec<PathBuf> {
    let path = dir.join(place);
    if !path.is_dir() {
        return vec![PathBuf::from(place)];
    }
    let Ok(entries) = std::fs::read_dir(&path) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| Path::new(name).extension().is_some_and(|ext| ext == "json"))
        .map(|name| Path::new(place).join(name))
        .collect();
    found.sort();
    found
}

/// Whether `text` holds `needle`, ignoring case. Only the event token goes through here, and it is ASCII
/// in every provider's vocabulary.
fn contains_ignoring_case(text: &str, needle: &str) -> bool {
    text.to_ascii_lowercase().contains(&needle.to_ascii_lowercase())
}

/// A project's answer to being asked whether Amenbo may have its folder start an AI on `amenbo agent`
/// (`AMB-D-440`) — the row of `harness_consent`, read and written through [`crate::overview`].
///
/// There is no `Unanswered` variant: never having answered is the *absence* of a row (`Option::None`),
/// which is what keeps "asked and refused" apart from "never asked" — the first must never be asked
/// again, the second must. The same shape as the lint's [`crate::hooks::HookConsent`], and for the same
/// reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Consent {
    /// Whether the offer was accepted. A `false` is "don't ask again", and forbids nothing: the text
    /// stays there for the asking.
    pub allowed: bool,
    /// Whether the standing yes has already been put again after its wiring went missing. It is the
    /// memory that makes "once more" once: without it a yes with nothing wired asks at every startup
    /// forever, since answering it changes nothing on disk.
    pub asked_again: bool,
}

impl Consent {
    /// The answer to the question as first put.
    pub fn answered(allowed: bool) -> Consent {
        Consent { allowed, asked_again: false }
    }

    /// The answer to [`ConsentAction::AskAgain`] — the one re-ask, recorded as spent whichever way it
    /// went, so it is not put a third time.
    pub fn answered_again(allowed: bool) -> Consent {
        Consent { allowed, asked_again: true }
    }
}

/// The two facts [`reconcile`] weighs, plus what the surface asking is able to do.
pub struct ConsentContext {
    /// The answer on record for this project, `None` when it has never been asked.
    pub consent: Option<Consent>,
    /// Whether **any** harness is wired in this folder ([`probe`]). One bit, because the question is
    /// about the feature: a second provider appearing later is not a second question.
    pub wired: bool,
    /// Whether this surface can put a question to a person. False for `--json`, an AI and a script,
    /// where a prompt would hang on a terminal nobody is watching.
    pub can_ask: bool,
}

/// What to do about the consent, once the record and the folder have been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAction {
    /// Put the question, and record the answer with [`Consent::answered`].
    Ask,
    /// Nothing was ever answered here, but a harness is already wired: the user's own hand is the
    /// answer, so record [`Consent::answered(true)`](Consent::answered) without asking anyone anything.
    AdoptWired,
    /// A standing yes with nothing wired — deleted, or a clone that never carried the settings. Put the
    /// question one more time and record the answer with [`Consent::answered_again`].
    AskAgain,
    /// Say nothing about the consent. It does **not** mean the folder is wired: an unwired provider is
    /// still reported, which is a separate duty from this question.
    Nothing,
}

/// Read the answer and the folder against each other and say what to do — the drift table (`AMB-D-440`),
/// which the tests below walk row by row.
///
/// The rungs, in order:
///
/// 1. **A refusal** is silent from there on, whatever the folder holds.
/// 2. **Never asked, and already wired**: somebody wired this by hand, and that is the answer. Recording
///    it rather than asking is what stops Amenbo putting a question whose answer is on disk in front of
///    it.
/// 3. **Never asked, nothing wired**: the one question — and only where it can be answered.
/// 4. **A standing yes with nothing wired**: asked once more, and only once. The wiring can go for
///    reasons that are not a change of mind (a fresh clone, a settings file a team rewrote), so it is
///    worth one question — and no more than one, because the answer cannot fix it.
///
/// **Once ever, not once per absence.** The re-ask is spent when it is answered and never comes back:
/// this question's failure mode is nagging about a file Amenbo will not write, and the user who wants it
/// again can ask for the text whenever they like.
///
/// A machine caller is never asked (`can_ask`), and nothing is recorded when it is not — the unanswered
/// state carries intact to the next surface that can ask, and what the machine gets instead is the
/// unwired harnesses in its output.
pub fn reconcile(ctx: &ConsentContext) -> ConsentAction {
    match ctx.consent {
        Some(Consent { allowed: false, .. }) => ConsentAction::Nothing,
        None if ctx.wired => ConsentAction::AdoptWired,
        None if ctx.can_ask => ConsentAction::Ask,
        None => ConsentAction::Nothing,
        Some(Consent { asked_again, .. }) if !ctx.wired && !asked_again && ctx.can_ask => {
            ConsentAction::AskAgain
        }
        Some(_) => ConsentAction::Nothing,
    }
}

/// What a folder still has to say about its session-start wiring (`AMB-D-440`) — the standing signal,
/// where [`reconcile`] is a question asked once.
///
/// It is a warning and never a refusal: nothing here is a reason to fail a command, and a folder whose AI
/// is not wired works exactly as it always did — it just reads the instruction only if it reads the
/// managed block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// The providers this folder shows a trace of that are not wired — the ones to name, in catalog
    /// order. Empty where the folder traces none, which is its own state rather than a shorter list:
    /// there the reader is the one who knows which harness they are, and the catalog is what they pick
    /// from ([`HARNESSES`]).
    ///
    /// A face built for a person shows only what this list can point at: a standing warning about a tool
    /// the folder shows no sign of is one they cannot act on, and it arrives on every command. A face read
    /// by the harness itself has the catalog too — it knows which one it is (`AMB-D-440`).
    pub unwired: Vec<Wiring>,
    /// Whether anything at all is wired here. A folder with one provider wired and another traced and
    /// unwired still has something to say, but it is not the same thing as a folder where nothing starts
    /// its AI on Amenbo at all.
    pub any_wired: bool,
}

/// What to report about `found`, or `None` when there is nothing to report.
///
/// Two things silence it, and neither is "the question was answered":
///
/// - **A refusal** (`allowed: false`). The report exists to finish a setup, and a reader who said no has
///   no setup pending. The text stays there for the asking.
/// - **A folder that is wired, with no traced provider left out.** Something here starts the AI on
///   Amenbo, which is the whole of what this was about.
///
/// A standing yes does **not** silence it: consent is not wiring, and Amenbo writes no settings file, so
/// the only thing that ends this report is the configuration actually landing in the file.
pub fn setup_notice(found: &[Wiring], consent: Option<Consent>) -> Option<Notice> {
    if consent.is_some_and(|answer| !answer.allowed) {
        return None;
    }
    let any_wired = found.iter().any(Wiring::wired);
    let unwired: Vec<Wiring> =
        found.iter().filter(|one| one.traced && !one.wired()).cloned().collect();
    (!unwired.is_empty() || !any_wired).then_some(Notice { unwired, any_wired })
}

/// Whether the setup this folder's session-start wiring is part of is still unfinished **for a reader that
/// names its own harness** (`AMB-D-440`) — the machine face's silence, where [`setup_notice`] is a person's.
///
/// The same folder answers the two differently, because the two are told which provider by different
/// things. A person is told by the folder, so one provider wired with nothing else traced leaves them
/// nothing to act on and [`setup_notice`] goes quiet. The reader here is the harness itself: a provider
/// that left no trace is not absent from this folder, it is the one parsing this. So what ends the report
/// is the whole catalog being wired, and not any row of it — until then some row is unwired, and the
/// reader may be that row.
///
/// The case this is the difference on: a folder wired for Claude Code, read by Codex CLI. Nothing is
/// traced unwired, so a person is told nothing and rightly; the report the harness reads must still stand,
/// or the one AI that could hand a human the text never learns it is unwired.
///
/// A refusal ends it either way, and for [`setup_notice`]'s reason: a reader who said no has no setup
/// pending.
pub fn setup_incomplete(found: &[Wiring], consent: Option<Consent>) -> bool {
    if consent.is_some_and(|answer| !answer.allowed) {
        return false;
    }
    !found.iter().all(Wiring::wired)
}

/// The harnesses to put in front of a reader who has asked for the text, in catalog order: the ones the
/// folder points at, or — where it points at none — the catalog (`AMB-D-440`).
///
/// **A reader who says yes must be handed something.** [`Notice::unwired`] is what Amenbo can *name*, and
/// a folder that traces no provider names none: the offer there is not a shorter list but the whole
/// catalog, out of which the reader picks the tool they know they use. Anything else takes a yes and gives
/// nothing back, which is the state a folder nobody has run an AI in yet is always in.
///
/// **What is offered stays inside the catalog**, even when nothing is traced. Amenbo can only see wiring
/// it knows the shape of ([`probe`]), so a text written for some provider outside it would land somewhere
/// no probe reads — and the report, which only the wiring ends, would go on saying this folder is unwired
/// for ever.
///
/// Whether a face uses this at all is the face's own call: a line printed on every command has to be one
/// the reader can act on, so the CLI's person-facing warning stays with what it can name. A surface that
/// asks once, and can let the reader choose, is where the catalog belongs.
pub fn offered(notice: &Notice) -> Vec<&'static Harness> {
    if notice.unwired.is_empty() {
        return HARNESSES.iter().collect();
    }
    notice.unwired.iter().filter_map(|one| find(one.id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with one settings file in it.
    fn folder(tag: &str, place: &str, contents: &str) -> PathBuf {
        let dir = amenbo_scratch::scratch(&format!("harness-{tag}"));
        let file = dir.join(place);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, contents).unwrap();
        dir
    }

    fn wiring<'a>(found: &'a [Wiring], id: &str) -> &'a Wiring {
        found.iter().find(|w| w.id == id).expect("every harness answers")
    }

    /// The catalog's own shape: what a new row has to hold for the table to stay a table.
    #[test]
    fn every_row_is_addressable_configurable_and_probed_where_it_lands() {
        for harness in HARNESSES {
            assert_eq!(find(harness.id).map(|h| h.id), Some(harness.id), "{} is not findable", harness.id);
            assert!(
                harness.template.contains("{instruction}"),
                "{} has nowhere to put the instruction",
                harness.id
            );
            assert!((1..=2).contains(&harness.json_layers), "{} nests the instruction oddly", harness.id);
            // Landing where the probe does not read would leave the user wired and told otherwise. A
            // directory place answers for the file the request names inside it.
            assert!(
                harness.places.iter().any(|place| harness.paste_into.starts_with(place)),
                "{} lands somewhere it is not probed",
                harness.id
            );
            // The trace has to be this provider's own directory, which is what makes its presence say
            // anything: a home some other place sits outside of is a home holding the wrong thing.
            assert!(
                harness.places.iter().all(|place| place.starts_with(harness.home)),
                "{} keeps settings outside the home it is traced by",
                harness.id
            );
        }
        let ids: std::collections::BTreeSet<_> = HARNESSES.iter().map(|h| h.id).collect();
        assert_eq!(ids.len(), HARNESSES.len(), "two rows answer to one id");
    }

    /// The launch catalog's own shape: every row is addressable and names the program it starts. The
    /// mark on an unconfirmed row is part of that shape — a row written from a product's documentation
    /// and never watched opening a pane is worth saying so about, and flipping the mark without running
    /// the tool is exactly the quiet change this catches (`AMB-T-3838`).
    #[test]
    fn every_launch_row_is_addressable_and_says_whether_anyone_has_run_it() {
        for launch in LAUNCHES {
            assert_eq!(
                find_launch(launch.id).map(|one| one.id),
                Some(launch.id),
                "{} is not findable",
                launch.id
            );
            assert!(!launch.command.is_empty(), "{} names no program", launch.id);
        }
        let ids: std::collections::BTreeSet<_> = LAUNCHES.iter().map(|one| one.id).collect();
        assert_eq!(ids.len(), LAUNCHES.len(), "two rows answer to one id");
        assert_eq!(
            LAUNCHES.iter().filter(|one| !one.confirmed).map(|one| one.id).collect::<Vec<_>>(),
            Vec::<&str>::new(),
            "the rows nobody has watched start",
        );
        for launch in LAUNCHES {
            assert!(
                launch.model_flag.starts_with('-'),
                "{}: {} is not a flag",
                launch.id,
                launch.model_flag
            );
        }
        // The tables part in one direction only. A provider whose hook Amenbo writes is one it tells a
        // folder to run `amenbo agent` in — and a pane unable to open on that provider would leave the
        // wiring pointing at an agent this machine has no way to start.
        for harness in HARNESSES {
            assert!(find_launch(harness.id).is_some(), "{} is wired and not startable", harness.id);
        }
    }

    /// The opening prompt, row by row: the instruction is what is said, it is said last, and a row that
    /// spells a flag puts that in front of it. This is the shape a new row has to hold to as much as the
    /// template is — a row that opened on nothing would start an agent that was never told where it is
    /// working, and nothing on the screen would look wrong.
    ///
    /// It is one argument and not two. A prompt flag takes the prompt after it, so a second argument
    /// would be a second prompt — which is why the pane's two sentences travel as one string.
    #[test]
    fn every_row_opens_by_saying_the_launch_instruction() {
        let said = crate::agents::pane_instruction("amenbo");
        assert!(said.starts_with(&crate::agents::launch_instruction("amenbo")), "{said}");
        for launch in LAUNCHES {
            let args = opening(launch, "amenbo", None, None);
            assert_eq!(
                args.last().map(String::as_str),
                Some(said.as_str()),
                "{} says something else first",
                launch.id
            );
            match launch.prompt_flag {
                None => assert_eq!(args.len(), 1, "{} passes an argument it never declared", launch.id),
                Some(flag) => {
                    assert!(flag.starts_with('-'), "{}: {flag} is not a flag", launch.id);
                    assert_eq!(args, vec![flag.to_string(), said.clone()], "{}", launch.id);
                }
            }
        }
    }

    /// A chosen model rides in front of the prompt, and no choice leaves the line as it was.
    ///
    /// The second half is the one worth a test: `--model ''` is not "however the CLI is set up", it is
    /// a model name every one of these providers refuses, and the name arrives here from a text field
    /// (`AMB-D-865`). Nothing downstream would look wrong — the pane opens, on a program that has
    /// already given up.
    #[test]
    fn a_chosen_model_is_named_in_front_of_the_prompt_and_an_unchosen_one_is_not() {
        let said = crate::agents::pane_instruction("amenbo");
        for launch in LAUNCHES {
            let mut want = vec![launch.model_flag.to_string(), "a-model".to_string()];
            want.extend(launch.prompt_flag.map(str::to_string));
            want.push(said.clone());
            assert_eq!(opening(launch, "amenbo", Some("a-model"), None), want, "{}", launch.id);

            let bare = opening(launch, "amenbo", None, None);
            for empty in [Some(""), Some("   ")] {
                assert_eq!(opening(launch, "amenbo", empty, None), bare, "{}: {empty:?}", launch.id);
            }
            assert!(!bare.contains(&launch.model_flag.to_string()), "{}", launch.id);
        }
    }

    /// **Claude Code is the one provider started in a clean room, and its line keeps out what the step
    /// was not handed** (`AMB-D-1226`): it runs once and exits, writes stream-json — the sentence it
    /// writes as it is written, for the pane to draw — takes no settings,
    /// MCP server, command-running tool or session past the run, asks nobody anything, and carries no
    /// prompt and no output schema on the line. The model goes after it, and a blank one is left off.
    #[test]
    fn only_claude_code_is_started_in_a_clean_room_on_a_line_that_keeps_out_what_it_was_not_handed() {
        let startable: Vec<&str> = LAUNCHES.iter().filter(|l| l.clean_room.is_some()).map(|l| l.id).collect();
        assert_eq!(startable, ["claude-code"]);
        for launch in LAUNCHES.iter().filter(|l| l.clean_room.is_none()) {
            for interactive in [false, true] {
                assert_eq!(clean_room_line(launch, Some("a-model"), interactive), None, "{}", launch.id);
            }
        }

        let claude = find_launch("claude-code").expect("the row");
        let line = clean_room_line(claude, None, false).expect("a line");
        let pairs = [
            ("--output-format", "stream-json"),
            ("--tools", "Read,Write,Edit,Glob,Grep"),
            ("--permission-mode", "acceptEdits"),
            ("--permission-prompts", "none"),
        ];
        for (flag, value) in pairs {
            let at = line.iter().position(|arg| arg == flag).unwrap_or_else(|| panic!("{flag} in {line:?}"));
            assert_eq!(line.get(at + 1).map(String::as_str), Some(value), "{flag}");
        }
        for flag in [
            "-p",
            "--verbose",
            "--include-partial-messages",
            "--restricted",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(line.iter().any(|arg| arg == flag), "{flag} in {line:?}");
        }
        for flag in ["--json-schema", "--mcp-config", "--model", "--resume", "--session-id", "--input-format"] {
            assert!(!line.iter().any(|arg| arg == flag), "{flag} is not on {line:?}");
        }

        let named = clean_room_line(claude, Some(" opus "), false).expect("a line");
        assert_eq!(named[..line.len()], line[..]);
        assert_eq!(named[line.len()..], ["--model".to_string(), "opus".to_string()]);
        for blank in [Some(""), Some("   ")] {
            assert_eq!(clean_room_line(claude, blank, false).as_ref(), Some(&line), "{blank:?}");
        }
    }

    /// **A clean-room step that may wait for a person is started on the same line, reading stream-json
    /// on its standard input** (`AMB-D-1227`): the line of a step that does not is kept whole in front,
    /// `--input-format stream-json` follows it, and the model comes last.
    #[test]
    fn an_interactive_clean_room_step_reads_stream_json_on_its_standard_input() {
        let claude = find_launch("claude-code").expect("the row");
        let once = clean_room_line(claude, None, false).expect("a line");
        let turns = clean_room_line(claude, Some("opus"), true).expect("a line");
        assert_eq!(turns[..once.len()], once[..], "nothing the room keeps out is let in");
        assert_eq!(
            turns[once.len()..],
            ["--input-format", "stream-json", "--model", "opus"].map(str::to_string),
        );
    }

    /// **A usage limit is read off what a Claude Code agent printed, with the time it lifts**
    /// (`AMB-D-1234`) — on `api_error` being `usage_limit_reached`, or the top-level `status` of a
    /// `rate_limit_info` being `rejected`. A warning, a window's own `rejected`, `error: "rate_limit"`
    /// and the sentence it is told in are not one. A `resetsAt` that is not there or not a number leaves
    /// the time out. The lines are stand-ins, in stream-json's snake case (`AMB-D-1169`).
    #[test]
    fn a_usage_limit_is_read_off_what_a_claude_code_agent_printed() {
        use crate::ops::automation_failure::FailureKind;
        let claude = find_launch("claude-code").expect("the row");
        let event = |info: &str| format!(r#"{{"type":"rate_limit_event","rate_limit_info":{info}}}"#);
        let limited = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"You've hit your limit"}]},"api_error":"usage_limit_reached","api_error_params":{"rate_limit_info":{"status":"rejected","resetsAt":1793903400}},"error":"rate_limit"}"#;
        let result = r#"{"type":"result","is_error":true,"result":"You've hit your limit"}"#;
        let at = "2026-11-05T18:30:00Z";
        let cases: Vec<(&str, String, Option<Option<&str>>)> = vec![
            ("api_error, the time beside it", format!("{limited}\n{result}\n"), Some(Some(at))),
            (
                "api_error with no time beside it, the rejected event before it",
                format!(
                    "{}\n{}\n{result}\n",
                    event(r#"{"status":"rejected","resetsAt":1795906800}"#),
                    r#"{"type":"assistant","api_error":"usage_limit_reached"}"#
                ),
                Some(Some("2026-11-28T23:00:00Z")),
            ),
            ("a rejected event", format!("{}\n{result}\n", event(r#"{"status":"rejected","resetsAt":1793903400}"#)), Some(Some(at))),
            ("rejected, no resetsAt", event(r#"{"status":"rejected"}"#), Some(None)),
            ("rejected, resetsAt not a number", event(r#"{"status":"rejected","resetsAt":"soon"}"#), Some(None)),
            ("a warning", event(r#"{"status":"allowed_warning","resetsAt":1793903400}"#), None),
            ("allowed", event(r#"{"status":"allowed","resetsAt":1793903400}"#), None),
            (
                "a window rejected, the top-level status allowed",
                event(r#"{"status":"allowed","unifiedWindows":{"five_hour":{"status":"rejected","resetsAt":1793903400}}}"#),
                None,
            ),
            ("error rate_limit alone", r#"{"type":"assistant","error":"rate_limit"}"#.to_string(), None),
            ("the sentence alone", format!("{result}\n"), None),
            ("the camelCase of the session record", r#"{"type":"assistant","apiError":"usage_limit_reached"}"#.to_string(), None),
            ("nothing that is JSON", "Error: something\n".to_string(), None),
            ("a line cut short before the sign", format!("{}\n{limited}\n", &limited[20..]), Some(Some(at))),
        ];
        for (case, tail, expected) in cases {
            let read = failure_in(claude, &tail);
            assert_eq!(read.map(|(k, _)| k), expected.map(|_| FailureKind::Limit), "{case}");
            assert_eq!(read.and_then(|(_, t)| t).map(|t| t.to_rfc3339_z()).as_deref(), expected.flatten(), "{case}");
        }

        for launch in LAUNCHES.iter().filter(|l| l.clean_room.is_none()) {
            assert_eq!(failure_in(launch, limited), None, "{} has no clean-room line to read", launch.id);
        }
    }

    /// A step of an automation is started on the step's own text, and everything else about the line
    /// is the same.
    ///
    /// **The flag is the point.** A step's text is prose — headings, a prompt somebody wrote, the
    /// story of the run so far — and the one thing the six providers spell differently is where a
    /// first thing to say goes on the line. A step typed into the terminal after it opened would be
    /// racing the program coming up (`AMB-T-5251`).
    #[test]
    fn a_step_is_started_on_its_own_text_and_not_on_the_launch_instruction() {
        let said = crate::agents::pane_instruction("amenbo");
        let step = "take one, and report with `amenbo automation step-done`";
        for launch in LAUNCHES {
            let ordinary = opening(launch, "amenbo", None, None);
            let mine = opening_saying(launch, step, None, None);
            assert_eq!(
                mine,
                ordinary
                    .iter()
                    .map(|word| if word == &said { step.to_string() } else { word.clone() })
                    .collect::<Vec<_>>(),
                "{}: the step stands exactly where the instruction did",
                launch.id
            );
            assert!(!mine.contains(&said), "{}", launch.id);
        }
    }

    /// Every row that comes back behind a handle spells the way in as a flag, every row that comes
    /// back by a subcommand spells it as words, and the row that names its own handle is the only
    /// one with something to ask.
    ///
    /// The pairing is what makes the column readable without a branch: a row Amenbo decides the
    /// handle for has nothing to ask, a row it does not has no way to be told one, and a row with no
    /// handle on its line has neither.
    #[test]
    fn every_row_spells_its_way_back_the_way_its_column_says() {
        for launch in LAUNCHES {
            let Some(resume) = launch.resume.as_ref() else { continue };
            match resume.back {
                Back::Behind(flag) => {
                    assert!(flag.starts_with('-'), "{}: {flag} is not a flag", launch.id);
                    assert_eq!(
                        resume.issue.is_none(),
                        resume.ask.is_some(),
                        "{}: who decides the handle and what is asked disagree",
                        launch.id
                    );
                }
                // What is asked for here is said in full at the head of the line — a subcommand on
                // one row and a flag with a word behind it on another — and there is no handle on
                // that line for Amenbo to decide or to go and ask about, the place being what
                // decides which session it is.
                Back::Words(words) => {
                    assert!(!words.is_empty(), "{}: comes back on no words at all", launch.id);
                    assert!(words.iter().all(|word| !word.is_empty()), "{}: an empty word", launch.id);
                    assert!(resume.issue.is_none(), "{} issues a handle it cannot carry", launch.id);
                    assert!(resume.ask.is_none(), "{} asks about a handle it has none of", launch.id);
                }
            }
            if let Some(Issue::Flag(flag)) = resume.issue {
                assert!(flag.starts_with('-'), "{}: {flag} is not a flag", launch.id);
            }
        }
        // The two rows that come back by a place, and the words each of them says. Neither is
        // handed anything: a handle on Gemini's line kills the start it makes of itself
        // (`AMB-T-4659`), and Codex's line has nowhere to put one — the home decides which session
        // it is (`AMB-D-869`, `AMB-D-875`).
        let by_a_place: [(&str, &'static [&'static str]); 2] =
            [("gemini-cli", &["--resume", "latest"]), ("codex-cli", &["resume", "--last"])];
        for (id, words) in by_a_place {
            let resume = find_launch(id).unwrap().resume.as_ref().expect("comes back");
            assert_eq!(resume.back, Back::Words(words), "{id}");
            assert!(resume.comes_back_by_a_place() && !resume.carries_a_handle(), "{id}");
        }
    }

    /// A handle rides on the same line the pane is opened with, in front of whatever follows it,
    /// and a pane opened on no session puts none there.
    ///
    /// The empty case is the one worth a test: a flag with nothing behind it would be read as the
    /// prompt flag taking the instruction's place, so the pane would come up on a provider that was
    /// never told where it is working.
    #[test]
    fn a_handle_rides_in_front_of_the_prompt_and_no_session_puts_none_there() {
        for launch in LAUNCHES {
            let bare = opening(launch, "amenbo", None, None);
            assert!(!bare.iter().any(|arg| arg == "a-handle"), "{}", launch.id);

            let Some(resume) = launch.resume.as_ref() else {
                // A row with no way back is opened the same way whatever it is handed.
                assert_eq!(opening(launch, "amenbo", None, Some(Handle::Back("a-handle"))), bare);
                continue;
            };
            let back = opening(launch, "amenbo", None, Some(Handle::Back("a-handle")));
            match resume.back {
                Back::Behind(flag) => {
                    assert_eq!(back, vec![flag.to_string(), "a-handle".to_string()], "{}", launch.id);
                }
                // The subcommand row is handed a handle and puts none of it on the line: what it
                // carries is the words, at the head, and nothing else at all.
                Back::Words(words) => {
                    assert_eq!(back, words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>());
                    assert!(!back.iter().any(|arg| arg == "a-handle"), "{}", launch.id);
                }
            }

            // And a handle Amenbo has just decided goes behind whichever flag this row starts a
            // session under — its own, or the same one it comes back on.
            let started = opening(launch, "amenbo", None, Some(Handle::New("a-handle")));
            match (resume.issue, resume.back) {
                (Some(Issue::Flag(flag)), _) => assert_eq!(started[0], flag, "{}", launch.id),
                (Some(Issue::Back), Back::Behind(flag)) => {
                    assert_eq!(started[0], flag, "{}", launch.id);
                }
                (Some(Issue::Back), Back::Words(_)) => {
                    unreachable!("{}: a subcommand row has no handle to issue", launch.id)
                }
                // The rows that decide no handle are started with nothing on the line: OpenCode's is
                // read back afterwards (`crate::agent_sessions`), and the subcommand row is starting
                // a session rather than coming back to one.
                (None, _) => assert_eq!(started, bare, "{}", launch.id),
            }
        }
    }

    /// A line that comes back into a conversation says nothing, and a line that starts a session
    /// says where it is working.
    ///
    /// The instruction is a first thing to say. Handed to a conversation already running it is a
    /// turn the person never took, and the agent answers it — reading `agent --json` and naming the
    /// pane again, every time the app comes up (`AMB-T-4663`). The prompt flag goes with it: left
    /// on a line with no prompt behind it, it would take the handle or the model name as one.
    #[test]
    fn a_line_coming_back_says_nothing_and_one_starting_a_session_says_where_it_is_working() {
        let said = crate::agents::pane_instruction("amenbo");
        for launch in LAUNCHES {
            let back = opening(launch, "amenbo", Some("a-model"), Some(Handle::Back("a-handle")));
            let started = opening(launch, "amenbo", Some("a-model"), Some(Handle::New("a-handle")));
            assert_eq!(started.last().map(String::as_str), Some(said.as_str()), "{}", launch.id);
            // A line starting a session names the model on every row (`AMB-D-865`); a line coming
            // back names it only where the provider would not restore it (`AMB-T-4694`).
            assert!(started.iter().any(|arg| arg == launch.model_flag), "{}", launch.id);
            assert!(started.iter().any(|arg| arg == "a-model"), "{}", launch.id);

            let Some(resume) = launch.resume.as_ref() else {
                // A row with no way back resumes nothing on its line, so every line it has is a
                // session starting. None of the six is on that branch now (`AMB-T-4679`); it stands
                // for the row that loses its way back, the way Codex did (`AMB-T-4678`).
                assert_eq!(back, started, "{}", launch.id);
                continue;
            };
            assert_eq!(
                back.iter().any(|arg| arg == "a-model"),
                launch.model_on_the_way_back,
                "{} disagrees with its own column about naming a model on the way back",
                launch.id
            );
            assert!(!back.contains(&said), "{} says it again on the way back", launch.id);
            if let Some(flag) = launch.prompt_flag {
                assert!(
                    !back.iter().any(|arg| arg == flag),
                    "{} keeps a prompt flag with no prompt",
                    launch.id
                );
            }
            // What a row that names no model on the way back is left with is the way back itself —
            // the handle or the words, and nothing else on the line at all.
            let named: &[String] = if launch.model_on_the_way_back {
                &[launch.model_flag.to_string(), "a-model".to_string()]
            } else {
                &[]
            };
            match resume.back {
                Back::Behind(flag) => {
                    // The model is named first, and the handle follows it.
                    let mut want = named.to_vec();
                    want.extend([flag.to_string(), "a-handle".to_string()]);
                    assert_eq!(back, want, "{}", launch.id);
                }
                // The subcommand comes first and the model follows it: `codex resume --last -m …`,
                // because what goes in front of a subcommand is not read as one.
                Back::Words(words) => {
                    let mut want: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
                    want.extend_from_slice(named);
                    assert_eq!(back, want, "{}", launch.id);
                }
            }
        }
    }

    /// Codex's line, both ways round, spelled out.
    ///
    /// The generic tests read the column and would pass on a row that said the wrong words. This one
    /// is the line itself, because it is what a person's conversation hangs on: a pane opening for
    /// the first time is a session starting and is told where it is working, and a pane coming back
    /// asks for the last session in the home it was pointed at and says nothing else at all
    /// (`AMB-T-4665`, `AMB-T-4679`).
    #[test]
    fn a_codex_pane_starts_plainly_and_comes_back_by_asking_for_the_last_session() {
        let codex = find_launch("codex-cli").expect("the catalog lists it");
        let said = crate::agents::pane_instruction("amenbo");

        let first = opening(codex, "amenbo", Some("a-model"), None);
        assert_eq!(first, ["-m", "a-model", said.as_str()]);

        // The home is what the handle is, and none of it reaches the line.
        let back = opening(codex, "amenbo", Some("a-model"), Some(Handle::Back("/homes/7")));
        assert_eq!(back, ["resume", "--last", "-m", "a-model"]);

        // And with no model chosen, the line is the subcommand and nothing else.
        assert_eq!(
            opening(codex, "amenbo", None, Some(Handle::Back("/homes/7"))),
            ["resume", "--last"]
        );
    }

    /// Gemini's line, both ways round, spelled out.
    ///
    /// The generic tests read the column and would pass on a row that said the wrong words. This one
    /// is the line itself, because it is what a person's conversation hangs on: a pane opening for
    /// the first time is a session starting and is told where it is working, and a pane coming back
    /// asks for the latest session in the home it was pointed at and says nothing else at all
    /// (`AMB-D-875`).
    #[test]
    fn a_gemini_pane_starts_plainly_and_comes_back_by_asking_for_the_latest_session() {
        let gemini = find_launch("gemini-cli").expect("the catalog lists it");
        let said = crate::agents::pane_instruction("amenbo");

        let first = opening(gemini, "amenbo", Some("a-model"), None);
        assert_eq!(first, ["-m", "a-model", "-i", said.as_str()]);

        // The home is what the handle is, and none of it reaches the line.
        let back = opening(gemini, "amenbo", Some("a-model"), Some(Handle::Back("/homes/7")));
        assert_eq!(back, ["--resume", "latest", "-m", "a-model"]);

        // And with no model chosen, the line is the way back and nothing else.
        assert_eq!(
            opening(gemini, "amenbo", None, Some(Handle::Back("/homes/7"))),
            ["--resume", "latest"]
        );
    }

    /// Claude Code's line, both ways round, spelled out — the row that comes back saying no model.
    ///
    /// It is the line itself rather than the column because what the column stands on is not a
    /// spelling: `--model` on the way back was measured writing the name into the session's own
    /// record, so a pane the person had moved to haiku came back on whatever Amenbo last put on the
    /// line, and taking the flag off a later run did not bring it back (`AMB-T-4694`). The pane
    /// coming back on the right model is a thing nothing on the screen would show going wrong.
    #[test]
    fn a_line_coming_back_leaves_the_model_to_the_provider_that_recorded_it() {
        let claude = find_launch("claude-code").expect("the catalog lists it");
        let said = crate::agents::pane_instruction("amenbo");

        // A session starting is told the model, because that is where the choice is made.
        let first = opening(claude, "amenbo", Some("a-model"), None);
        assert_eq!(first, ["--model", "a-model", said.as_str()]);
        let new = opening(claude, "amenbo", Some("a-model"), Some(Handle::New("a-handle")));
        assert_eq!(new, ["--model", "a-model", "--session-id", "a-handle", said.as_str()]);

        // A session carried on is told the handle and nothing else — not the model, and not the
        // instruction it was said the run before (`AMB-T-4663`).
        let back = opening(claude, "amenbo", Some("a-model"), Some(Handle::Back("a-handle")));
        assert_eq!(back, ["--resume", "a-handle"]);
    }

    /// A handle is minted for every row Amenbo decides one for, and for no other — and it is a
    /// version 4 UUID, which is the shape the providers were watched taking.
    #[test]
    fn a_handle_is_minted_only_where_amenbo_is_the_one_that_decides_it() {
        for launch in LAUNCHES {
            let decides = launch.resume.as_ref().is_some_and(|resume| resume.issue.is_some());
            let Some(handle) = issue(launch) else {
                assert!(!decides, "{} decides a handle and was given none", launch.id);
                continue;
            };
            assert!(decides, "{} minted a handle it does not decide", launch.id);
            assert_eq!(handle.len(), 36, "{}: {handle}", launch.id);
            let parts: Vec<&str> = handle.split('-').collect();
            assert_eq!(parts.iter().map(|one| one.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
            assert!(handle.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "{handle}");
            assert!(parts[2].starts_with('4'), "{handle} is not version 4");
            assert!(matches!(&parts[3][0..1], "8" | "9" | "a" | "b"), "{handle} has no variant");
            // Two panes are two sessions: a handle that repeated would put both on one conversation.
            assert_ne!(issue(launch), Some(handle), "{} minted the same handle twice", launch.id);
        }
    }

    /// Every row says how a running pane is moved, and says it as a slash command.
    ///
    /// The shape is worth holding to because the alternative reads as working: a row that spelled its
    /// command without the slash would put a plain word in an agent's input box, which is a prompt.
    #[test]
    fn every_launch_row_says_how_a_running_pane_is_moved() {
        for launch in LAUNCHES {
            assert!(
                launch.switch.command.starts_with('/'),
                "{}: {} is not a command a provider's input box takes",
                launch.id,
                launch.switch.command
            );
            if let Some(keeps) = launch.switch.keeps {
                assert!(keeps.starts_with('~'), "{}: {keeps} is not a place in the reader's home", launch.id);
            }
        }
    }

    /// The name goes on the line only where the provider takes it there.
    ///
    /// **This is the test the money is on.** Codex and OpenCode read `/model <name>` as a prompt and
    /// were both billed for the answer (`AMB-T-4581`), so a row moved to `Named` by somebody tidying
    /// the table has to fail here rather than on a reader's account.
    #[test]
    fn a_name_reaches_the_line_only_where_the_provider_takes_one() {
        for launch in LAUNCHES {
            let with = switching(launch, Some("a-model"));
            match launch.switch.carries {
                Carries::Named => assert_eq!(
                    with,
                    Switching {
                        line: format!("{} a-model", launch.switch.command),
                        then: None,
                        settles: true,
                    },
                    "{}",
                    launch.id
                ),
                Carries::Picker => assert_eq!(
                    with,
                    Switching {
                        line: launch.switch.command.to_string(),
                        then: None,
                        settles: false,
                    },
                    "{}",
                    launch.id
                ),
                Carries::Filter => assert_eq!(
                    with,
                    Switching {
                        line: launch.switch.command.to_string(),
                        then: Some("a-model".to_string()),
                        settles: false,
                    },
                    "{}",
                    launch.id
                ),
            }
            // Nothing chosen, and a box somebody typed spaces into, are the same thing: the command
            // alone, which opens the provider's own picker and settles nothing.
            let bare = switching(launch, None);
            assert_eq!(bare.line, launch.switch.command, "{}", launch.id);
            assert_eq!(bare.then, None, "{}", launch.id);
            assert!(!bare.settles, "{}", launch.id);
            for empty in [Some(""), Some("   ")] {
                assert_eq!(switching(launch, empty), bare, "{}: {empty:?}", launch.id);
            }
        }
    }

    /// The two the measurement caught billing for a prompt, named on their own.
    ///
    /// The test above holds whatever the table says; this one holds what the table says, so that
    /// moving Codex or OpenCode to `Named` fails here as well as reading wrong.
    #[test]
    fn the_two_that_bill_for_a_named_line_never_get_one() {
        for id in ["codex-cli", "opencode"] {
            let launch = find_launch(id).unwrap();
            assert!(
                !switching(launch, Some("a-model")).line.contains("a-model"),
                "{id} puts the name where the provider reads it as a prompt",
            );
        }
    }

    /// A row that offers a rename offers a command a pane takes, and a bound Amenbo's own names clear.
    ///
    /// The bound is the half worth holding. Amenbo cuts a name to [`crate::frames::NAME_LIMIT`] and
    /// hands it over without measuring it again, so a row added with a shorter bound than that would
    /// be refused on a reader's pane rather than here (`AMB-T-4652`).
    #[test]
    fn a_rename_that_is_offered_takes_a_slash_and_a_name_cut_to_the_label_s_length() {
        for launch in LAUNCHES {
            let Some(rename) = &launch.rename else { continue };
            assert!(
                rename.command.starts_with('/'),
                "{}: {} is not a command a provider's input box takes",
                launch.id,
                rename.command
            );
            if let Some(limit) = rename.limit {
                assert!(
                    limit >= crate::frames::NAME_LIMIT,
                    "{}: a name of {} characters is handed over unmeasured and this row cuts at {limit}",
                    launch.id,
                    crate::frames::NAME_LIMIT
                );
            }
        }
    }

    /// The four that were watched renaming, and the two that have no such command, named on their own.
    ///
    /// The one above holds whatever the table says; this one holds what the table says, so that
    /// giving OpenCode or Gemini a spelling nobody measured fails here rather than sending a sentence
    /// to a model (`AMB-T-4652`).
    #[test]
    fn only_the_providers_measured_taking_a_rename_are_ever_typed_at() {
        for id in ["claude-code", "codex-cli", "github-copilot", "cursor"] {
            let rename = find_launch(id).unwrap().rename.as_ref().expect(id);
            assert_eq!(rename.command, "/rename", "{id}");
        }
        for id in ["opencode", "gemini-cli"] {
            assert!(find_launch(id).unwrap().rename.is_none(), "{id} has no rename to type");
        }
        // The measured differences, each on the row it was measured on: Copilot is the only bound,
        // and Codex the only one whose terminal title stays where it was.
        assert_eq!(find_launch("github-copilot").unwrap().rename.as_ref().unwrap().limit, Some(100));
        assert!(!find_launch("codex-cli").unwrap().rename.as_ref().unwrap().titles);
        for id in ["claude-code", "codex-cli", "cursor"] {
            assert_eq!(find_launch(id).unwrap().rename.as_ref().unwrap().limit, None, "{id}");
        }
        for id in ["claude-code", "github-copilot", "cursor"] {
            assert!(find_launch(id).unwrap().rename.as_ref().unwrap().titles, "{id}");
        }
    }

    /// The opening prompt points the agent at the binary the user is running, for the reason the
    /// configuration does: a dev-channel window telling an agent to run `amenbo` names a command the
    /// reader may not have.
    #[test]
    fn the_opening_prompt_names_the_running_command() {
        let said = opening(find_launch("claude-code").unwrap(), "amenbo-dev", None, None).pop().unwrap();
        assert!(said.contains("amenbo-dev agent --json"), "{said}");
        assert!(!said.contains("`amenbo agent"), "{said}");
        // Both canons the pane names, and the second one for the same reason as the first.
        assert!(said.contains("amenbo-dev talk --json"), "{said}");
        assert!(!said.contains("`amenbo talk"), "{said}");
    }

    /// The two signs that an AI is worked with in a folder, each enough on its own (`AMB-D-680`) — and a
    /// folder holding neither, which is the one a session-start hook would never fire in.
    #[test]
    fn a_folder_is_in_use_where_it_traces_a_provider_or_instructs_an_ai() {
        let dir = folder("in-use", "notes.txt", "nothing here is addressed to an AI");
        assert!(!ai_in_use(&dir, &probe(&dir, "amenbo")), "a folder with only a reader's own files");

        // What binding wrote, and nothing else. It is on disk in every folder this is ever asked about,
        // so counting it would leave the rule unable to fire at all.
        let block = crate::agents::upsert_managed(None, &crate::agents::managed_block_body("English", "amenbo"));
        std::fs::write(dir.join("AGENTS.md"), &block).unwrap();
        assert!(!ai_in_use(&dir, &probe(&dir, "amenbo")), "Amenbo's own block is not a sign of anyone");

        // A word of the reader's beside it is. `AGENTS.md` is the case the catalog cannot carry —
        // several vendors read it — and the case this has to answer.
        std::fs::write(dir.join("AGENTS.md"), format!("# how to work here\n\n{block}")).unwrap();
        assert!(ai_in_use(&dir, &probe(&dir, "amenbo")), "instructions are a sign, whoever reads them");

        // And the trace on its own, once they are gone.
        std::fs::remove_file(dir.join("AGENTS.md")).unwrap();
        assert!(!ai_in_use(&dir, &probe(&dir, "amenbo")), "back to nothing");
        std::fs::create_dir_all(dir.join(find("codex-cli").unwrap().home)).unwrap();
        assert!(ai_in_use(&dir, &probe(&dir, "amenbo")), "a provider's own directory is the other");
    }

    /// The first string in `value` that runs a command, whatever key its provider hangs it on.
    fn echoed_command(value: &serde_json::Value) -> Option<String> {
        match value {
            serde_json::Value::String(text) => text.starts_with("echo ").then(|| text.clone()),
            serde_json::Value::Array(items) => items.iter().find_map(echoed_command),
            serde_json::Value::Object(fields) => fields.values().find_map(echoed_command),
            _ => None,
        }
    }

    /// The whole configuration, all the way down: the file parses, the command it holds runs a
    /// single-quoted `echo`, and what that echo prints is the instruction — as text where the provider
    /// takes text, and as a JSON document carrying it where the provider takes one. This is the one test
    /// that would catch a template escaped one layer too few, which parses as a file and prints nonsense.
    #[test]
    fn every_configuration_is_json_whose_echo_prints_the_instruction() {
        let instruction = crate::agents::launch_instruction("amenbo");
        for harness in HARNESSES {
            let text = configuration(harness, "amenbo");
            assert!(!text.contains("{instruction}"), "{} left the placeholder in", harness.id);
            let parsed: serde_json::Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}\n{text}", harness.id));

            let command = echoed_command(&parsed).unwrap_or_else(|| panic!("{} echoes nothing", harness.id));
            let printed = command
                .strip_prefix("echo '")
                .and_then(|rest| rest.strip_suffix('\''))
                .unwrap_or_else(|| panic!("{}: not a single-quoted echo: {command}", harness.id));
            assert!(!printed.contains('\''), "{}: the echo would end early", harness.id);

            if harness.json_layers == 1 {
                assert_eq!(printed, instruction, "{}", harness.id);
                continue;
            }
            let payload: serde_json::Value = serde_json::from_str(printed)
                .unwrap_or_else(|e| panic!("{} prints no document: {e}\n{printed}", harness.id));
            assert!(
                payload.to_string().contains(&instruction),
                "{} prints a document without the instruction: {payload}",
                harness.id
            );
        }
    }

    /// The configuration calls the binary the user is running, not the product's name.
    #[test]
    fn the_configuration_names_the_running_command() {
        let text = configuration(find("claude-code").unwrap(), "amenbo-dev");
        assert!(text.contains("amenbo-dev agent --json"), "{text}");
    }

    /// What is handed over is a request an AI can carry out, and the two things it must not leave the
    /// reader to work out are the file and the merge: a request that reads as a whole settings document
    /// is exactly what this replaced, and it fails the reader whose file is not empty.
    #[test]
    fn every_request_carries_its_configuration_and_asks_for_a_merge_into_a_named_file() {
        for harness in HARNESSES {
            let text = request(harness, "amenbo");
            assert!(
                text.contains(&configuration(harness, "amenbo")),
                "{} hands over no configuration: {text}",
                harness.id
            );
            assert!(text.contains(harness.paste_into), "{} names no file: {text}", harness.id);
            assert!(text.contains(harness.label), "{} names no tool: {text}", harness.id);
            // The one sentence the old shape could not say. It is asserted on the words a reader would
            // look for, because a request that carries the settings and not this is the failure being
            // guarded against, not a wording preference.
            assert!(text.contains("Merge"), "{} does not ask for a merge: {text}", harness.id);
            assert!(
                text.contains("Keep everything that file already holds"),
                "{} does not say the existing settings stay: {text}",
                harness.id
            );
            // A request is prose and not a settings file, which is the whole change: pasted into one it
            // would not parse, and nothing here should read as though it could be.
            assert!(
                serde_json::from_str::<serde_json::Value>(&text).is_err(),
                "{} hands over something that reads as a settings file",
                harness.id
            );
        }
    }

    /// Both halves are the wiring: the call, and the event it is wired to.
    #[test]
    fn a_call_and_a_session_start_event_in_one_file_is_the_wiring() {
        let dir = folder(
            "wired",
            ".claude/settings.json",
            &configuration(find("claude-code").unwrap(), "amenbo"),
        );
        let found = probe(&dir, "amenbo");
        assert_eq!(
            wiring(&found, "claude-code").wired_at,
            Some(PathBuf::from(".claude/settings.json"))
        );
        // The other four are not wired by Claude Code's file.
        assert!(found.iter().filter(|w| w.wired()).count() == 1, "{found:?}");
    }

    #[test]
    fn half_the_wiring_is_not_the_wiring() {
        // The event, with something else wired to it.
        let dir = folder("event-only", ".claude/settings.json", r#"{"hooks":{"SessionStart":[]}}"#);
        assert!(!wiring(&probe(&dir, "amenbo"), "claude-code").wired());

        // The call, from a hook that is not session start.
        let dir = folder("call-only", ".claude/settings.json", r#"{"hooks":{"PreToolUse":["amenbo agent"]}}"#);
        assert!(!wiring(&probe(&dir, "amenbo"), "claude-code").wired());
    }

    /// A folder nobody has wired answers for every harness, and answers no.
    #[test]
    fn an_untouched_folder_is_unwired_everywhere() {
        let dir = amenbo_scratch::scratch("harness-bare");
        let found = probe(&dir, "amenbo");
        assert_eq!(found.len(), HARNESSES.len());
        assert!(found.iter().all(|w| !w.wired()), "{found:?}");
    }

    /// A dev-channel wiring is not the production binary's, and the other way round.
    #[test]
    fn the_launch_command_has_to_match() {
        let dir =
            folder("channel", ".claude/settings.json", &configuration(find("claude-code").unwrap(), "amenbo-dev"));
        assert!(wiring(&probe(&dir, "amenbo-dev"), "claude-code").wired());
        assert!(!wiring(&probe(&dir, "amenbo"), "claude-code").wired());
    }

    /// A hooks directory answers for whatever the user named the file in it.
    #[test]
    fn a_directory_place_reads_every_json_the_user_put_there() {
        let dir = folder(
            "copilot",
            ".github/hooks/whatever-they-called-it.json",
            &configuration(find("github-copilot").unwrap(), "amenbo"),
        );
        assert_eq!(
            wiring(&probe(&dir, "amenbo"), "github-copilot").wired_at,
            Some(PathBuf::from(".github/hooks/whatever-they-called-it.json"))
        );
    }

    /// A provider reading its wiring from either of two files is wired by either.
    #[test]
    fn a_second_place_is_read_when_the_first_holds_nothing() {
        let toml = "[[hooks.SessionStart]]\nmatcher = \"*\"\n\n[[hooks.SessionStart.hooks]]\ntype = \"command\"\ncommand = 'echo amenbo agent'\n";
        let dir = folder("codex", ".codex/config.toml", toml);
        assert_eq!(
            wiring(&probe(&dir, "amenbo"), "codex-cli").wired_at,
            Some(PathBuf::from(".codex/config.toml"))
        );
    }

    /// The drift table, walked row by row (`AMB-D-440`). The record decides whether to ask; the folder
    /// is read every time; neither stands in for the other.
    #[test]
    fn the_record_and_the_folder_meet_row_by_row() {
        let ask = |consent, wired| reconcile(&ConsentContext { consent, wired, can_ask: true });

        // Never asked, nothing wired: the one question.
        assert_eq!(ask(None, false), ConsentAction::Ask);
        // Never asked, but wired by hand: the disk is the answer, so take it and stay quiet.
        assert_eq!(ask(None, true), ConsentAction::AdoptWired);
        // A yes that is wired has nothing left to say.
        assert_eq!(ask(Some(Consent::answered(true)), true), ConsentAction::Nothing);
        // A yes whose wiring went missing: once more.
        assert_eq!(ask(Some(Consent::answered(true)), false), ConsentAction::AskAgain);
        // And once is once.
        assert_eq!(ask(Some(Consent::answered_again(true)), false), ConsentAction::Nothing);
        // A refusal is silent either way, and a spent re-ask does not revive it.
        for consent in [Consent::answered(false), Consent::answered_again(false)] {
            for wired in [true, false] {
                assert_eq!(ask(Some(consent), wired), ConsentAction::Nothing, "{consent:?} {wired}");
            }
        }
    }

    /// A surface that cannot put a question asks none — and records nothing, so the unanswered state
    /// reaches the next surface that can. Adopting a wiring already on disk is not asking, so it still
    /// happens.
    #[test]
    fn a_machine_caller_is_never_asked() {
        let machine = |consent, wired| reconcile(&ConsentContext { consent, wired, can_ask: false });

        assert_eq!(machine(None, false), ConsentAction::Nothing);
        assert_eq!(machine(Some(Consent::answered(true)), false), ConsentAction::Nothing);
        assert_eq!(machine(None, true), ConsentAction::AdoptWired);
    }

    /// The event token is matched however the provider spells it.
    #[test]
    fn the_event_is_matched_whatever_its_casing() {
        let dir = folder("casing", ".cursor/hooks.json", r#"{"hooks":{"SESSIONSTART":[{"command":"amenbo agent --json"}]}}"#);
        assert!(wiring(&probe(&dir, "amenbo"), "cursor").wired());
    }

    /// A trace is the provider's **own** directory. `.github` is in nearly every repository and says
    /// nothing about whether this provider is used here, which is why the row carries `.github/hooks`
    /// instead — get this wrong and every repository on earth is told to wire a tool it does not have.
    #[test]
    fn a_trace_is_the_providers_own_directory_and_not_a_shared_one() {
        let dir = amenbo_scratch::scratch("harness-trace");
        std::fs::create_dir_all(dir.join(".github/workflows")).unwrap();
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        let found = probe(&dir, "amenbo");

        assert!(wiring(&found, "claude-code").traced, "a folder with .claude uses Claude Code");
        assert!(!wiring(&found, "github-copilot").traced, "a .github is not this provider's hooks");
        assert!(!wiring(&found, "cursor").traced);
        // Traced is not wired: the settings file is not even there.
        assert!(!wiring(&found, "claude-code").wired());
    }

    /// What the standing report says, state by state. It is the wiring that ends it, never the answer:
    /// Amenbo writes no settings file, so a yes leaves the setup exactly as unfinished as it found it.
    #[test]
    fn the_report_ends_when_the_wiring_lands_or_the_reader_says_no() {
        let bare = |id: &'static str, traced| Wiring { id, label: id, wired_at: None, traced };
        let wired = |id: &'static str| Wiring {
            id,
            label: id,
            wired_at: Some(PathBuf::from("somewhere")),
            traced: true,
        };

        // Nothing traced and nothing wired: still worth saying, since the reader knows their own harness
        // even where the folder shows none.
        let quiet_folder = [bare("claude-code", false), bare("cursor", false)];
        let notice = setup_notice(&quiet_folder, None).expect("a folder wired to nothing has something to say");
        assert!(notice.unwired.is_empty(), "there is nothing to name: {notice:?}");
        assert!(!notice.any_wired);

        // A traced provider that is not wired is named.
        let traced = [bare("claude-code", true), bare("cursor", false)];
        let notice = setup_notice(&traced, None).expect("a traced provider unwired is the case for saying so");
        assert_eq!(notice.unwired.iter().map(|w| w.id).collect::<Vec<_>>(), ["claude-code"]);

        // Wired, with nothing else traced: nothing left to finish.
        assert_eq!(setup_notice(&[wired("claude-code"), bare("cursor", false)], None), None);

        // Wired, and another provider traced and unwired: that one is still named.
        let mixed = [wired("claude-code"), bare("cursor", true)];
        let notice = setup_notice(&mixed, Some(Consent::answered(true))).expect("the other one is unwired");
        assert_eq!(notice.unwired.iter().map(|w| w.id).collect::<Vec<_>>(), ["cursor"]);
        assert!(notice.any_wired, "one wired provider is not none");

        // A standing yes does not end it — only the wiring landing does.
        assert!(setup_notice(&traced, Some(Consent::answered(true))).is_some());
        assert!(setup_notice(&quiet_folder, Some(Consent::answered_again(true))).is_some());

        // A refusal ends it, whatever the folder holds.
        for consent in [Consent::answered(false), Consent::answered_again(false)] {
            assert_eq!(setup_notice(&traced, Some(consent)), None, "{consent:?}");
            assert_eq!(setup_notice(&quiet_folder, Some(consent)), None, "{consent:?}");
        }
    }

    /// What the machine face's report answers to, against the person's. The case it exists for is the
    /// folder wired for one tool and read by another: a person has nothing left to act on there, and the
    /// harness reading it is unwired and learns it nowhere else.
    #[test]
    fn the_machine_face_stands_until_the_whole_catalog_is_wired() {
        let bare = |id: &'static str, traced| Wiring { id, label: id, wired_at: None, traced };
        let wired = |id: &'static str| Wiring {
            id,
            label: id,
            wired_at: Some(PathBuf::from("somewhere")),
            traced: true,
        };

        // One wired, nothing else traced: the person's face is done, this one is not.
        let one_of_two = [wired("claude-code"), bare("codex-cli", false)];
        assert_eq!(setup_notice(&one_of_two, Some(Consent::answered(true))), None);
        assert!(setup_incomplete(&one_of_two, Some(Consent::answered(true))));

        // Every row wired: no reader of this can be the unwired one, so there is nothing left to say.
        assert!(!setup_incomplete(&[wired("claude-code"), wired("codex-cli")], Some(Consent::answered(true))));

        // A refusal ends it here too, whatever the folder holds.
        for consent in [Consent::answered(false), Consent::answered_again(false)] {
            assert!(!setup_incomplete(&one_of_two, Some(consent)), "{consent:?}");
        }
        // An unanswered question does not: consent is not wiring.
        assert!(setup_incomplete(&one_of_two, None));
    }

    /// What a reader who asked for the text is handed. The case this exists for is the folder that traces
    /// nothing — a new one, where nobody has run an AI yet — which named no provider and so, on a surface
    /// that showed only named ones, handed over nothing at all.
    #[test]
    fn a_folder_that_names_no_provider_is_offered_the_catalog() {
        let bare = |id: &'static str, traced| Wiring { id, label: id, wired_at: None, traced };

        let quiet_folder = [bare("claude-code", false), bare("cursor", false)];
        let notice = setup_notice(&quiet_folder, None).unwrap();
        assert_eq!(
            offered(&notice).iter().map(|h| h.id).collect::<Vec<_>>(),
            HARNESSES.iter().map(|h| h.id).collect::<Vec<_>>(),
            "a folder pointing at nothing is offered everything, in catalog order",
        );

        // Where the folder does point somewhere, that is the offer: the reader is not asked to pick out of
        // five when Amenbo can already see which one they use.
        let traced = [bare("claude-code", true), bare("cursor", false)];
        let notice = setup_notice(&traced, None).unwrap();
        assert_eq!(offered(&notice).iter().map(|h| h.id).collect::<Vec<_>>(), ["claude-code"]);

        // Everything offered is a row of the catalog — Amenbo only sees wiring it knows the shape of, so a
        // text for anything else would land where no probe reads and the report would never end.
        for harness in offered(&notice) {
            assert!(find(harness.id).is_some(), "{} is offered and not listed", harness.id);
        }
    }

    fn server(id: i64, name: &str, command: &str, args: &[&str], tools: &[&str]) -> crate::model::RunDefMcp {
        crate::model::RunDefMcp {
            id,
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|a| (*a).to_string()).collect(),
            tools: tools.iter().map(|t| (*t).to_string()).collect(),
        }
    }

    /// **The servers a step declares are the only ones in the file, and the tools it lists are the only
    /// ones let through** — a server that lists none lets every tool of its own through.
    #[test]
    fn the_mcp_file_and_the_tools_let_through_are_what_the_step_declares() {
        let servers = [server(1, "lint", "lint-mcp", &["--stdio"], &["check", "fix"]), server(2, "words", "/opt/words", &[], &[])];
        let env = McpEnv { folder: Some("/work/alice"), run: 7, run_step: 42 };
        let config: serde_json::Value = serde_json::from_str(&mcp_config(&servers, &env)).expect("JSON");
        let vars = serde_json::json!({ "AMENBO_STEP_FOLDER": "/work/alice", "AMENBO_RUN": "7", "AMENBO_RUN_STEP": "42" });
        assert_eq!(
            config,
            serde_json::json!({ "mcpServers": {
                "lint": { "type": "stdio", "command": "lint-mcp", "args": ["--stdio"], "env": vars },
                "words": { "type": "stdio", "command": "/opt/words", "args": [], "env": vars },
            } })
        );
        assert_eq!(mcp_allowed_tools(&servers), ["mcp__lint__check", "mcp__lint__fix", "mcp__words"]);
        assert_eq!(mcp_config(&[], &env), r#"{"mcpServers":{}}"#);
    }

    /// **A step with no working folder hands its servers no folder variable**, not an empty one; and no
    /// server is ever handed the variable that makes an `amenbo` speak for the step.
    #[test]
    fn a_server_is_told_the_run_and_the_folder_only_where_there_is_one() {
        let servers = [server(1, "lint", "lint-mcp", &[], &[])];
        let env = McpEnv { folder: None, run: 3, run_step: 9 };
        let config: serde_json::Value = serde_json::from_str(&mcp_config(&servers, &env)).expect("JSON");
        assert_eq!(config["mcpServers"]["lint"]["env"], serde_json::json!({ "AMENBO_RUN": "3", "AMENBO_RUN_STEP": "9" }));
        assert!(config["mcpServers"]["lint"]["env"].get(crate::session::STEP_VAR).is_none());
    }

    /// **A step handed no server is started with neither flag**, on every row, and a row with no way to
    /// hand one has no line to give a step that is.
    #[test]
    fn a_step_handed_no_mcp_server_is_started_with_neither_flag() {
        let config = Path::new("/tmp/mcp.json");
        for launch in LAUNCHES {
            assert_eq!(mcp_args(launch, &[], config), Some(Vec::new()), "{}", launch.id);
        }
        let servers = [server(1, "lint", "lint-mcp", &[], &[])];
        for launch in LAUNCHES.iter().filter(|l| l.mcp.is_none()) {
            assert_eq!(mcp_args(launch, &servers, config), None, "{}", launch.id);
        }
        let claude = find_launch("claude-code").expect("claude-code");
        assert_eq!(
            mcp_args(claude, &servers, config).expect("Claude Code takes servers"),
            ["--mcp-config", "/tmp/mcp.json", "--allowedTools", "mcp__lint"]
        );
    }

    /// **What a stand-in for Claude Code is started with is the declaration** (`AMB-D-1169`): the program
    /// records the arguments it was given and the file behind `--mcp-config`, and both are matched with
    /// what the step declares. A step handed none passes it nothing, so it reads no file.
    #[cfg(unix)]
    #[test]
    fn a_stand_in_for_claude_code_is_handed_the_declared_mcp_servers() {
        use std::os::unix::fs::PermissionsExt;
        let dir = amenbo_scratch::scratch("harness-mcp-stand-in");
        let fake = dir.join("claude");
        std::fs::write(
            &fake,
            "#!/bin/sh\n\
             out=\"$(dirname \"$0\")\"\n\
             : > \"$out/args.txt\"\n\
             for a in \"$@\"; do printf '%s\\n' \"$a\" >> \"$out/args.txt\"; done\n\
             while [ $# -gt 0 ]; do\n\
               if [ \"$1\" = --mcp-config ]; then cat \"$2\" > \"$out/config.json\"; fi\n\
               shift\n\
             done\n",
        )
        .expect("write the stand-in");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("executable");
        let claude = find_launch("claude-code").expect("claude-code");
        let run = |args: &[String]| {
            let status = std::process::Command::new(&fake).args(args).status().expect("start the stand-in");
            assert!(status.success());
            let recorded = std::fs::read_to_string(dir.join("args.txt")).expect("what it was given");
            recorded.lines().map(str::to_string).collect::<Vec<_>>()
        };

        let servers = [server(1, "lint", "lint-mcp", &["--stdio", "a b"], &["check"]), server(2, "words", "words-mcp", &[], &[])];
        let config = dir.join("outside-the-room").join("mcp.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let env = McpEnv { folder: Some("/work/alice"), run: 1, run_step: 2 };
        std::fs::write(&config, mcp_config(&servers, &env)).expect("write the file");
        let args = mcp_args(claude, &servers, &config).expect("Claude Code takes servers");
        assert_eq!(run(&args), args, "every argument reaches it whole");
        let read: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).expect("the file it read")).unwrap();
        let names: Vec<&String> = read["mcpServers"].as_object().expect("servers").keys().collect();
        assert_eq!(names, ["lint", "words"], "the declared servers, and no other");
        assert_eq!(read["mcpServers"]["lint"]["args"], serde_json::json!(["--stdio", "a b"]));
        assert_eq!(args[3], "mcp__lint__check,mcp__words");

        std::fs::remove_file(dir.join("config.json")).unwrap();
        let none = mcp_args(claude, &[], &config).expect("no servers");
        assert!(run(&none).is_empty(), "neither flag");
        assert!(!dir.join("config.json").exists(), "no file is read");
        std::fs::remove_dir_all(&dir).ok();
    }
}
