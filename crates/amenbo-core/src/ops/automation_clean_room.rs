//! **Start a clean-room step's agent and wait for it to end** (`AMB-D-1226`) — once, in its room, on
//! the line its provider's row spells ([`crate::harness::Launch::clean_room`]), with what it is told
//! written to its standard input.
//!
//! It comes in two parts, so the app can tell the step's card it is under way between them. The room is
//! not made here: its path is chosen as the step is opened and kept on the execution
//! ([`crate::model::AutomationRunStep::room`]), the caller makes it ([`crate::tmpdir::make_room`]) and
//! puts the step's files down in it, and it is removed once the step is closed.
//!
//! - [`start`] — starts the agent in the room and hands it its prompt.
//! - [`Started::wait`] — waits for it to end, and stops it with every process it started as soon as its
//!   caller says so ([`super::automation_script::wait_until`]).
//!
//! **There is no time limit.** A clean-room step runs until it ends, or until the run it belongs to stops
//! being under way.
//!
//! **What it came to is not read here.** [`Waited`] says how it ended and keeps the end of what it
//! printed; what it wrote in the room is the caller's to read, before the room is taken away.
//!
//! **Nothing is written to the store.** An agent may run for hours, so this runs outside any
//! transaction.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::harness::Launch;
use crate::ops::automation_script::{wait_until, Ended, Tail};
use crate::sys::ProcessGroup;

/// How long what the agent printed is read for once it has ended — a child it left running may still
/// hold the pipe open.
const DRAIN_AFTER_END: Duration = Duration::from_secs(5);

/// **What a clean-room step's agent is started as**: the provider's program, resolved against the
/// user's `PATH`, and the arguments that follow it ([`crate::harness::clean_room_line`]). `None` where
/// the provider has no clean-room line — which the launch check refuses before a run starts
/// ([`super::automation_run::Unmet::CleanRoomUnsupported`]).
pub fn line(launch: &Launch, model: Option<&str>) -> Option<(String, Vec<String>)> {
    let args = crate::harness::clean_room_line(launch, model)?;
    Some((launch.command.to_string(), args))
}

/// **A clean-room step's agent, started and running.**
pub struct Started {
    child: Child,
    group: ProcessGroup,
    tail: Tail,
}

/// **What waiting for a clean-room step's agent came to.**
#[derive(Debug)]
pub struct Waited {
    /// What it exited with — or, where its caller said it was to stop, [`Ended::Stopped`].
    pub ended: Result<ExitStatus, Ended>,
    /// The end of what it printed to stdout and stderr, in the order it was written, without its escape
    /// sequences ([`super::automation_script::TAIL_BYTES`]).
    pub output_tail: String,
}

/// **Start `program` with `args` in `room`**, and write `prompt` to its standard input and close it.
///
/// It is started in a group of its own, so stopping it stops every process it started. It is started
/// without the variables that tie a process to a run ([`crate::session::STEP_VAR`],
/// [`crate::session::RUN_VAR`], [`crate::session::RUN_STEP_VAR`]): what it hands back is the files it
/// writes in the room, and an Amenbo it reached would have nothing of this step to answer. On macOS it is
/// handed the user's login-shell `PATH` where that can be read, as a script step's program is
/// ([`crate::sys::login_shell_path`]).
///
/// The prompt is written on a thread of its own, so an agent that prints before it reads is not stuck
/// waiting for a reader. Why it could not be started comes back in the OS's words.
///
/// What it prints is handed to `echo` as it is read, stdout and stderr as one stream in the order they
/// were written — for the app to draw it in the run's pane while it runs.
pub fn start(
    program: &str,
    args: &[String],
    room: &Path,
    prompt: &str,
    echo: impl FnMut(&[u8]) + Send + 'static,
) -> Result<Started, String> {
    let (printed, into) = std::io::pipe().map_err(|e| e.to_string())?;
    let into_err = into.try_clone().map_err(|e| e.to_string())?;
    let mut command = crate::sys::command(program);
    command.args(args).current_dir(room).stdin(Stdio::piped()).stdout(into).stderr(into_err);
    for var in [crate::session::STEP_VAR, crate::session::RUN_VAR, crate::session::RUN_STEP_VAR] {
        command.env_remove(var);
    }
    if let Some(path) = crate::sys::login_shell_path() {
        command.env(crate::env::PATH_VAR, OsString::from(path));
    }
    let started = ProcessGroup::start(&mut command);
    // The command holds this side's copies of the pipe's write end; were they kept, the pipe would
    // never end.
    drop(command);
    let (mut child, group) = started.map_err(|e| e.to_string())?;
    let tail = Tail::echoing(printed, echo);
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = prompt.as_bytes().to_vec();
        // Dropped once written, which closes it: the agent reads its prompt to the end of input.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&prompt);
        });
    }
    Ok(Started { child, group, tail })
}

impl Started {
    /// **Wait for the agent to end**, stopping it with every process it started as soon as `stop`
    /// answers `true` — asked every [`super::automation_script::STOP_EVERY`].
    pub fn wait(mut self, stop: impl FnMut() -> bool) -> Waited {
        let ended = wait_until(&self.group, None, || self.child.try_wait(), stop);
        let output_tail = self.tail.until(Instant::now() + DRAIN_AFTER_END);
        Waited { ended, output_tail }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A room made where a step's would be ([`crate::tmpdir::room_path`]).
    fn make_room() -> PathBuf {
        let room = crate::tmpdir::room_path().expect("a place for a room");
        crate::tmpdir::make_room(&room).expect("a room");
        room
    }

    /// **A stand-in for the provider's program** (`AMB-D-1169`): it writes down the arguments it was
    /// started with, the folder it was started in and everything it read on its standard input, prints
    /// two stream-json lines and exits with `code`. The real one is never started by a test.
    #[cfg(unix)]
    fn stand_in(dir: &Path, code: i32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        let script = format!(
            "#!/bin/sh\n\
             log=\"{log}\"\n\
             for arg in \"$@\"; do printf '%s\\n' \"$arg\" >> \"$log/args\"; done\n\
             pwd -P > \"$log/cwd\"\n\
             cat > \"$log/stdin\"\n\
             printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\"}}'\n\
             printf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\"}}'\n\
             exit {code}\n",
            log = dir.display(),
        );
        std::fs::write(&path, script).expect("write the stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    /// **The agent is started in its room on its row's line, reads its prompt to the end of its input,
    /// and is waited for until it ends**, with what it printed kept and its exit code answered.
    #[cfg(unix)]
    #[test]
    fn the_agent_is_started_in_its_room_on_its_line_and_handed_its_prompt_on_standard_input() {
        let dir = amenbo_scratch::scratch("clean-room-start");
        let program = stand_in(&dir, 0);
        let room = make_room();
        let claude = crate::harness::find_launch("claude-code").expect("the row");
        let (command, args) = line(claude, Some("opus")).expect("a line");
        assert_eq!(command, "claude");
        let prompt = "部屋の中のファイルを読む。\n\n---\nWays out: 完了.";

        let echoed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = std::sync::Arc::clone(&echoed);
        let echo = move |chunk: &[u8]| into.lock().expect("echoed").extend_from_slice(chunk);

        let started = start(program.to_str().expect("utf-8"), &args, &room, prompt, echo).expect("started");
        let waited = started.wait(|| false);

        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        let handed: Vec<String> =
            std::fs::read_to_string(dir.join("args")).expect("args").lines().map(str::to_string).collect();
        assert_eq!(handed, args, "every argument as one, in order, and nothing else");
        assert_eq!(handed[handed.len() - 2..], ["--model".to_string(), "opus".to_string()]);
        assert_eq!(std::fs::read_to_string(dir.join("stdin")).expect("stdin"), prompt, "the prompt, then the end");
        let cwd = std::fs::read_to_string(dir.join("cwd")).expect("cwd");
        assert_eq!(Path::new(cwd.trim()), room.canonicalize().expect("room"), "started in the room");
        assert!(waited.output_tail.contains(r#"{"type":"result","subtype":"success"}"#), "{}", waited.output_tail);
        let echoed = String::from_utf8(echoed.lock().expect("echoed").clone()).expect("utf-8");
        assert_eq!(
            echoed,
            "{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"result\",\"subtype\":\"success\"}\n",
            "everything it printed is handed on as it is read, for the pane to draw"
        );
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An agent that exits other than with 0 is answered as it exited — what that means is the caller's.
    #[cfg(unix)]
    #[test]
    fn an_agent_that_fails_is_answered_with_its_exit_code() {
        let dir = amenbo_scratch::scratch("clean-room-fails");
        let program = stand_in(&dir, 3);
        let room = make_room();

        let waited = start(program.to_str().expect("utf-8"), &[], &room, "", |_| {}).expect("started").wait(|| false);

        assert_eq!(waited.ended.as_ref().ok().and_then(ExitStatus::code), Some(3));
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **There is no time limit**: an agent runs until it ends, and is stopped, with every process it
    /// started, only when its caller says so.
    #[cfg(unix)]
    #[test]
    fn an_agent_runs_until_its_caller_says_to_stop() {
        let room = make_room();
        let started = start("/bin/sh", &["-c".to_string(), "sleep 600".to_string()], &room, "", |_| {}).expect("started");
        let since = Instant::now();
        let mut asked = 0;

        let waited = started.wait(|| {
            asked += 1;
            asked > 1
        });

        assert!(matches!(waited.ended, Err(Ended::Stopped)), "{:?}", waited.ended);
        assert!(since.elapsed() < Duration::from_secs(60), "stopped, not waited out");
        crate::tmpdir::clear_room(&room);
    }

    /// A program that is not there is said so, and nothing is left running.
    #[test]
    fn a_program_that_is_not_there_is_not_started() {
        let room = make_room();
        assert!(start("/nonexistent/amenbo-clean-room-agent", &[], &room, "", |_| {}).is_err());
        crate::tmpdir::clear_room(&room);
    }
}
