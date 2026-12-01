//! The **one audited gate** through which the process environment is read.
//!
//! `disallowed-methods` in `clippy.toml` **bans `std::env::var` and `std::env::var_os` across every
//! crate**, funnelling raw environment reads into this module. An environment variable propagates
//! across process boundaries on its own, so what a process inherits decides behaviour nobody at the
//! call site declared. Gathering every read into a single module keeps the list of process inputs we
//! depend on reviewable, and makes adding one a deliberate act rather than an incidental line.
//!
//! The facet is **not** among them (`AMB-D-408`): it is declared by `--actor` and nowhere else,
//! precisely because it must not be inherited.
//!
//! Note that this is a speed bump, not a sandbox: a read reached through a function pointer slips
//! past it. It holds only so long as `#[allow]` stays on the two functions below and no raw
//! environment read exists anywhere else.

use std::ffi::OsString;

/// The name of [`home`], for the surfaces that **set** it rather than read it — a test isolates the user
/// layer this way, and a name that is written in two places is a name that can drift.
pub const HOME_VAR: &str = "AMENBO_HOME";

/// `AMENBO_HOME` — the explicit root that isolates the whole user layer (secrets, config, store)
/// into one place, for tests and dogfooding.
pub fn home() -> Option<OsString> {
    var_os(HOME_VAR)
}

/// **The account's home directory** — not [`home`], which is Amenbo's own root.
///
/// The two sit together on purpose. `AMENBO_HOME` is a root a reader points at to isolate Amenbo's
/// files, and this is where the operating system says the person lives; a caller reaching for one
/// and getting the other is a bug that shows up as Amenbo reading somebody else's folder, so the
/// names are kept apart and the difference is written here rather than left to be inferred.
///
/// It is what a shell handed no directory starts in, which is what makes it the folder a terminal
/// opened with nothing named is actually standing in.
pub fn home_dir() -> Option<std::path::PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
}

/// The name of [`path`], for the surfaces that name it rather than read it.
pub const PATH_VAR: &str = "PATH";

/// `PATH` — the OS's own list of directories a bare command name is looked up in. Amenbo reads it for two
/// purposes. One is to ask whether it has a command of its own to name: a theme preview on Linux is the one
/// build nothing installs a CLI for, so the answer is whether the member put one here
/// ([`crate::config::Paths::command_to_run`]). The other is to do the lookup ourselves rather than leave it
/// to the spawn, which on macOS is the difference between running git and asking the user to install a
/// compiler ([`crate::sys::git`]).
pub fn path() -> Option<OsString> {
    var_os(PATH_VAR)
}

/// `SHELL` — the shell of whoever's session this process was started from. Amenbo reads it in three places.
/// On macOS it asks that shell where git is when [`PATH`](path) cannot say ([`crate::sys::git`]): a `.app`
/// launched from Finder carries only `/usr/bin:/bin:/usr/sbin:/sbin`, and the profile that puts a Homebrew
/// git in front is the shell's to read, not ours to guess at. For the same reason, on macOS it asks that
/// shell for its `PATH` to start a script step's program with ([`crate::sys::login_shell_path`]). In the
/// GUI it is the fallback when the account database cannot say what this user's login shell is, so a
/// terminal opened in the window still starts the shell they actually use (`app/src-tauri/launch.rs`).
///
/// There it is a fallback and not the answer, because what it describes is the session rather than the user:
/// a process several launches deep can be carrying one that was inherited from something else. Unset (a
/// process started by a scheduler, or by an installer) reads as `/bin/sh`, which is on every Unix and reads
/// the same `PATH`-setting profile a plain login would.
pub fn shell() -> Option<OsString> {
    var_os("SHELL")
}

/// The name of [`tmpdir`], for the one surface that **removes** it rather than reads it: the startup
/// repair that disowns a throwaway directory the OS has already taken away
/// ([`crate::tmpdir::forget_if_gone`]).
pub const TMPDIR_VAR: &str = "TMPDIR";

/// `TMPDIR` — where the OS says throwaway files go, on Unix. Amenbo reads it for one purpose: to see
/// whether the directory it names is still there, because an inherited one need not be. A process
/// started by the macOS `.pkg` installer's postinstall carries the installer's sandbox
/// (`/private/tmp/PKInstallSandbox.*/tmp`), and that sandbox is removed the moment the install
/// finishes — leaving the app, and every plugin it starts, pointed at a directory that is gone.
///
/// Windows has no `TMPDIR`: `std::env::temp_dir()` reads `TMP`/`TEMP` there, and nothing we ship hands
/// out a vanishing one. This getter answers `None` there, and the repair has nothing to do.
pub fn tmpdir() -> Option<OsString> {
    var_os(TMPDIR_VAR)
}

/// The name of [`mcp_dirs`], for the MCP server that sets it on every run it starts
/// (`crate::mcp`).
pub const MCP_DIRS_VAR: &str = "AMENBO_MCP_DIRS";

/// `AMENBO_MCP_DIRS` — the folders the MCP server this run was started by is serving, one per line
/// (`AMB-D-679`). Set by `amenbo mcp` on the children a tool call re-runs, unset everywhere else.
///
/// It is read by the one thing whose advice depends on the road the call arrived by: the `no_pointer`
/// refusal, whose way out is `init` / `bind` — and neither is served over MCP, so the caller reading
/// it cannot take the road it names. What it needs instead is the folders that *are* served, and the
/// person who can add one.
pub fn mcp_dirs() -> Option<String> {
    var(MCP_DIRS_VAR)
}

/// `AMENBO_SESSION` — the id of the talk window's terminal this process was started inside
/// ([`crate::session::SESSION_VAR`]). Set by the window on the terminal it opens, and inherited by
/// everything started in it, which is the only way a process several levels deep can say which pane it
/// belongs to. Unset everywhere else, and that is what tells the surface layer it is outside the window.
pub fn session() -> Option<String> {
    var(crate::session::SESSION_VAR)
}

/// `AMENBO_SESSION_DIR` — the throwaway directory the talk window reads this run's statements out of
/// ([`crate::session::DIR_VAR`]). Set beside [`session`], on the same terminals, and gone with the run.
pub fn session_dir() -> Option<OsString> {
    var_os(crate::session::DIR_VAR)
}

/// `AMENBO_PANE` — the id of the talk window's **pane** this process was started inside
/// ([`crate::session::PANE_VAR`]). Set by the window beside [`session`], and inherited the same way,
/// which is how an `amenbo` several processes deep can say which pane it was run from.
///
/// [`session`] is the terminal and this is the place it is drawn in; the difference, and why a row
/// about a pane is held against this one, is on `PANE_VAR`.
pub fn pane() -> Option<String> {
    var(crate::session::PANE_VAR)
}

/// `AMENBO_PANE_RESUME` — the way back into the conversation that pane is carrying on
/// ([`crate::session::PANE_RESUME_VAR`]). `None` where the window had none to give, which is a pane
/// there is nothing to come back to yet rather than a pane that is not one.
pub fn pane_resume() -> Option<String> {
    var(crate::session::PANE_RESUME_VAR)
}

/// `AMENBO_AUTOMATION_STEP` — the step execution this terminal was opened for
/// ([`crate::session::STEP_VAR`]). `None` is a terminal that is not a step of a run, which is every
/// terminal but the ones an automation opens.
///
/// A value that is not a number reads as `None`: what is set there is the window's own writing, so a
/// terminal carrying anything else is one this build did not open, and taking it for a row id would
/// aim a write at whatever that number happened to be.
pub fn automation_step() -> Option<i64> {
    var(crate::session::STEP_VAR)?.trim().parse().ok()
}

/// `AMENBO_RUN_STEP` — the step execution a script step's program, or a clean-room step's MCP server, was
/// started for ([`crate::session::RUN_STEP_VAR`]). `None` everywhere but in those and what they start. A value
/// that is not a number reads as `None`, for the reason [`automation_step`] gives.
pub fn run_step() -> Option<i64> {
    var(crate::session::RUN_STEP_VAR)?.trim().parse().ok()
}

/// `AMENBO_HW_ID` — override the machine UUID, to pose as a different machine during development.
pub fn hw_id() -> Option<OsString> {
    var_os("AMENBO_HW_ID")
}

/// `AMENBO_PERF` — the top-priority override of the perf instrumentation toggle: an EnvFilter string
/// in `RUST_LOG` form (`perf=debug`, `perf=warn`, …). When set, it overrides the config, channel and
/// build defaults. Empty, `off`, `0` and `false` mean explicitly off. The spans are **not compiled
/// out even in a release build**, so this env var can turn instrumentation on locally against a
/// production binary.
pub fn perf() -> Option<String> {
    var("AMENBO_PERF")
}

/// `NO_COLOR` — the cross-tool convention (no-color.org) for "do not emit ANSI escapes". It is the one
/// variable here Amenbo does not name itself, because that is the whole point of it: a person turns
/// colour off once, for every tool they run, rather than per tool.
///
/// **Presence alone is the signal, whatever the value** — that is what the convention says, so an empty
/// `NO_COLOR=` counts too. Hence `Option`, and no parsing: a caller asks `is_some()`.
pub fn no_color() -> Option<String> {
    var("NO_COLOR")
}

/// `TERM` — the OS's own name for what kind of terminal a program is running in, and hence which
/// escape sequences it may use. Amenbo reads it to see whether the launch it is passing on already
/// carries one, because a desktop launch carries none and a program that finds none assumes a
/// terminal that can do nothing (`app/src-tauri/launch.rs`).
pub fn term() -> Option<OsString> {
    var_os("TERM")
}

/// The locale this process was launched with, in the precedence the C library reads them in:
/// `LC_ALL` overrules `LANG`, so a session that set the first has answered whatever is asked of the
/// second. Amenbo reads it for the same reason as [`term`] — to leave a launch that already carries
/// an answer alone, and to name a UTF-8 one for a desktop launch that carries none.
///
/// The value is not parsed and not judged: presence is the whole of the question.
pub fn locale() -> Option<OsString> {
    var_os("LC_ALL").or_else(|| var_os("LANG"))
}

/// `AMENBO_UPDATE_CHECK` — the environment override for the update check (the update endpoint
/// query). `0` / `off` / `false` / `no` **disable** it, overriding `config.update_check`: a hard kill
/// switch for CI, for privacy, and for tests that must guarantee nothing ever leaves the machine.
/// Any other value, or none, leaves the decision to the config.
pub fn update_check_disabled() -> bool {
    var("AMENBO_UPDATE_CHECK")
        .map(|v| matches!(v.trim(), "0" | "off" | "false" | "no"))
        .unwrap_or(false)
}

/// `AMENBO_VIEWER_SEND` — the environment kill switch for the Viewer carrier (`AMB-D-884`). `0` / `off` /
/// `false` / `no` mean **no carrier process is started**, whatever the store's Viewer settings say
/// ([`crate::viewer::send::SelfCarrier`]); any other value, or none, leaves carrying as it is.
///
/// It exists for a store that is a copy. A clone of somebody's app-data brings their Viewer's settings
/// and their queue with it, so a carrier set off there sends to *their* Viewer, and keeps writing
/// `logs/viewer-send.log` into a folder that is about to be removed. The migration rehearsal
/// (`scripts/open-existing-store.sh`) runs the shipped CLI on its clone with it. Nothing is lost by it:
/// the writes still commit, and what moved stays queued in the store.
pub fn viewer_send_disabled() -> bool {
    var("AMENBO_VIEWER_SEND")
        .map(|v| matches!(v.trim(), "0" | "off" | "false" | "no"))
        .unwrap_or(false)
}

/// `AMENBO_UPDATE_JSON_URL` — override the manifest URL we query, pointing tests and development at
/// something other than the production endpoint.
///
/// **Read it through [`crate::update_check`], not here.** What this returns is only what the
/// environment says; whether the build may act on it is the update check's to decide, and a build the
/// release workflow stamped may not — a shipped binary that its environment can re-aim is one whose
/// self-update installs whatever that address answers.
pub fn update_json_url() -> Option<String> {
    var("AMENBO_UPDATE_JSON_URL")
}

/// `AMENBO_ALLOW_UNSTAMPED_MIGRATE` — the escape hatch out of the release-stamp gate
/// ([`crate::build_stamp`], `AMB-D-378`): it lets a locally built binary carry the production store
/// forward for **this one run**. It exists for the case the gate cannot help with — a released build
/// that cannot recover the store itself — and lives in the environment rather than in the binary
/// precisely so an accidental launch never has it.
///
/// Off / `0` / `false` / `no` / empty read as not set, so a value that says "no" is not a way in.
pub fn allow_unstamped_migrate() -> bool {
    var("AMENBO_ALLOW_UNSTAMPED_MIGRATE")
        .map(|v| !matches!(v.trim(), "" | "0" | "off" | "false" | "no"))
        .unwrap_or(false)
}

/// `AMENBO_DEV_STORE_DELAY_MS` — how long, in milliseconds, the GUI's store thread holds back before
/// each command it runs, so the screen can be watched staying free while the store is slow
/// (`app/src-tauri/src/store_worker.rs`). Only a development build acts on it; that is the caller's
/// to check. A value that is not a whole number reads as `None`.
pub fn dev_store_delay_ms() -> Option<u64> {
    var("AMENBO_DEV_STORE_DELAY_MS")?.trim().parse().ok()
}

/// `AMENBO_TEST_NETWORK_DIR` — a directory on a **genuine network volume**. Only the GUI's
/// `tests/store_watch.rs` passes it, and only when exercising "can we recognize a network FS from
/// its filesystem type?" against a real mount — mounting one takes manual work, so the test is
/// `#[ignore]`d by default. No product code path reads this value. It is a test-only entry point,
/// but it still keeps the promise of gathering every environment read into one place: adding a raw
/// read would defeat the purpose of this gate.
pub fn test_network_dir() -> Option<OsString> {
    var_os("AMENBO_TEST_NETWORK_DIR")
}

// --- The sole exit for a raw environment read; `allow` lives here and nowhere else. A new
// environment variable gets a typed getter above. ---

#[allow(clippy::disallowed_methods)]
fn var(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

#[allow(clippy::disallowed_methods)]
fn var_os(key: &str) -> Option<OsString> {
    std::env::var_os(key)
}
