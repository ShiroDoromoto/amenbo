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
//! **A step that may wait for a person keeps its agent's standard input open** (`AMB-D-1227`,
//! [`Talk::Turns`]): what the person sends from the pane goes in as the next message ([`Input::say`]),
//! and the input is closed once the agent has finished a turn with its way-out file written, or the
//! person ends it ([`Input::close`]). The person can also stop the reply the agent is writing without
//! ending it ([`Input::interrupt`]): the turn ends, and the agent waits for what they send next. A step
//! that does not is handed its prompt and its input closed ([`Talk::Once`]), so nothing reaches its
//! agent once it has started.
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
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::harness::Launch;
use crate::ops::automation_script::{wait_until, Ended, Tail};
use crate::sys::ProcessGroup;

/// How long what the agent printed is read for once it has ended — a child it left running may still
/// hold the pipe open.
const DRAIN_AFTER_END: Duration = Duration::from_secs(5);

/// **What a clean-room step's agent is started as**: the provider's program, resolved against the
/// user's `PATH`, and the arguments that follow it ([`crate::harness::clean_room_line`]) — on a step
/// that may wait for a person (`interactive`), the ones that keep its standard input open after them —
/// and last, where the step is handed MCP servers, the file of them beside the room at `room`
/// ([`crate::tmpdir::room_mcp_config`], written by [`write_mcp_config`]) and the tools they let through
/// ([`crate::harness::mcp_args`]). `None` where the provider has no clean-room line — which the launch
/// check refuses before a run starts ([`super::automation_run::Unmet::CleanRoomUnsupported`]) — or is
/// handed servers it has no way to take.
pub fn line(
    launch: &Launch,
    model: Option<&str>,
    interactive: bool,
    servers: &[crate::model::RunDefMcp],
    room: &Path,
) -> Option<(String, Vec<String>)> {
    let mut args = crate::harness::clean_room_line(launch, model, interactive)?;
    args.extend(crate::harness::mcp_args(launch, servers, &crate::tmpdir::room_mcp_config(room))?);
    Some((launch.command.to_string(), args))
}

/// **Write the file of MCP servers a clean-room step's agent is handed** ([`crate::harness::mcp_config`])
/// beside its room at `room` ([`crate::tmpdir::room_mcp_config`]), where [`line()`] points the provider
/// at it, each server told where the step stands (`env`). A step handed no server has no file. On Unix
/// only its owner may read it. It is removed with the room ([`crate::tmpdir::clear_room`]).
pub fn write_mcp_config(
    servers: &[crate::model::RunDefMcp],
    env: &crate::harness::McpEnv<'_>,
    room: &Path,
) -> std::io::Result<()> {
    if servers.is_empty() {
        return Ok(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(crate::tmpdir::room_mcp_config(room))?;
    file.write_all(crate::harness::mcp_config(servers, env).as_bytes())
}

/// **How a clean-room step's agent is handed what it is told.**
#[derive(Clone, Copy, Debug)]
pub enum Talk<'a> {
    /// A step that does not wait for a person: its prompt is written to standard input as it is, and
    /// the input closed.
    Once,
    /// **A step that may wait for a person** (`AMB-D-1227`), started on the line that reads stream-json
    /// ([`crate::harness::CleanRoom::interactive_args`]): its prompt goes in as the first `user` line
    /// ([`user_line`]) and the input is kept open for what the person sends ([`Input::say`]). Each time
    /// the agent prints a `result` line — the end of a turn — the input is closed where `exit_file`, the
    /// name of its way-out file in the room ([`super::automation_step::RoomNames::exit`]), is there by
    /// then, and left open for the person where it is not.
    Turns { exit_file: &'a str },
}

/// **One message to the agent, as a line of stream-json on its standard input**: a `user` message
/// carrying `text` whole, a line feed after it.
pub fn user_line(text: &str) -> String {
    let line = serde_json::json!({"type": "user", "message": {"role": "user", "content": text}});
    format!("{line}\n")
}

/// **A request to stop the reply the agent is writing, as a line of stream-json on its standard input**:
/// a `control_request` whose `request` is `interrupt`, under `request_id`, a line feed after it. The
/// agent answers it with a `control_response`, and ends the turn it is in with a `result` line that says
/// it was cut short (`terminal_reason: aborted_streaming`); its session goes on.
pub fn interrupt_line(request_id: &str) -> String {
    let line = serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {"subtype": "interrupt"},
    });
    format!("{line}\n")
}

/// **The way into a clean-room agent's standard input**, kept open while it waits for a person
/// ([`Talk::Turns`]). A clone is the same way in: whoever closes it closes it for all of them.
///
/// What is handed to it is written by a thread of its own, in the order it was handed, so a caller is
/// never held by an agent that is not reading. Closing it lets that thread write what it was already
/// handed and then close the input.
#[derive(Clone)]
pub struct Input(Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>);

impl Input {
    fn open(mut stdin: ChildStdin) -> Input {
        let (into, lines) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for line in lines {
                if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        Input(Arc::new(Mutex::new(Some(into))))
    }

    /// **Hand the agent `text` as the next message** ([`user_line`]), and answer whether it was taken:
    /// `false` once the input is closed.
    pub fn say(&self, text: &str) -> bool {
        let open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.as_ref().is_some_and(|into| into.send(user_line(text).into_bytes()).is_ok())
    }

    /// **Stop the reply the agent is writing** ([`interrupt_line`]), and answer whether the request was
    /// taken: `false` once the input is closed. The input stays open: the turn ends, and the agent waits
    /// for the next message — unless its way-out file is there by then, which closes it as any turn's
    /// end does ([`Talk::Turns`]).
    pub fn interrupt(&self) -> bool {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        let id = format!("amenbo-interrupt-{}", ASKED.fetch_add(1, Ordering::Relaxed) + 1);
        let open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.as_ref().is_some_and(|into| into.send(interrupt_line(&id).into_bytes()).is_ok())
    }

    /// **Close the agent's standard input** once what it was already handed is written. The agent ends
    /// its session on it, after the turn it is in. Closing it again does nothing.
    pub fn close(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

/// **A clean-room step's agent, started and running.**
pub struct Started {
    child: Child,
    group: ProcessGroup,
    tail: Tail,
    input: Option<Input>,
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

/// **Start `program` with `args` in `room`**, and hand it `prompt` on its standard input as `talk`
/// says: written and the input closed ([`Talk::Once`]), or as its first message with the input kept
/// open ([`Talk::Turns`]).
///
/// It is started in a group of its own, so stopping it stops every process it started. It is started
/// without the variables that tie a process to a run ([`crate::session::STEP_VAR`],
/// [`crate::session::RUN_VAR`], [`crate::session::RUN_STEP_VAR`]): what it hands back is the files it
/// writes in the room, and an Amenbo it reached would have nothing of this step to answer. The MCP
/// servers it is handed are told the run and the step in their `env` instead ([`write_mcp_config`]),
/// which reaches their processes and not the agent's context. On macOS it is
/// handed the user's login-shell `PATH` where that can be read, as a script step's program is
/// ([`crate::sys::login_shell_path`]).
///
/// The prompt is written on a thread of its own, so an agent that prints before it reads is not stuck
/// waiting for a reader. Why it could not be started comes back in the OS's words.
///
/// What it prints is handed to `echo` as it is read, stdout and stderr as one stream in the order they
/// were written — for the app to draw it in the run's pane while it runs
/// ([`super::automation_clean_room_view::View`]).
pub fn start(
    program: &str,
    args: &[String],
    room: &Path,
    prompt: &str,
    talk: Talk<'_>,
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
    let stdin = child.stdin.take();
    match talk {
        Talk::Once => {
            let tail = Tail::echoing(printed, echo);
            if let Some(mut stdin) = stdin {
                let prompt = prompt.as_bytes().to_vec();
                // Dropped once written, which closes it: the agent reads its prompt to the end of input.
                std::thread::spawn(move || {
                    let _ = stdin.write_all(&prompt);
                });
            }
            Ok(Started { child, group, tail, input: None })
        }
        Talk::Turns { exit_file } => {
            let input = stdin.map(Input::open);
            if let Some(input) = &input {
                input.say(prompt);
            }
            let watched = input.clone().map(|input| (input, room.join(exit_file)));
            let tail = Tail::echoing(printed, turns_ended(watched, echo));
            Ok(Started { child, group, tail, input })
        }
    }
}

/// **`echo`, watching for the end of each of the agent's turns** ([`Talk::Turns`]): at each `result`
/// line it prints, `input` is closed where the way-out file at `exit_at` is there, and left open for
/// the person where it is not.
fn turns_ended(
    watched: Option<(Input, std::path::PathBuf)>,
    mut echo: impl FnMut(&[u8]) + Send + 'static,
) -> impl FnMut(&[u8]) + Send + 'static {
    let mut line = Vec::new();
    move |chunk: &[u8]| {
        echo(chunk);
        let Some((input, exit_at)) = &watched else { return };
        for &b in chunk {
            if b != b'\n' {
                line.push(b);
                continue;
            }
            if is_result(&line) && exit_at.exists() {
                input.close();
            }
            line.clear();
        }
    }
}

/// Whether `line` is a `{"type":"result",…}` line — the end of a turn.
fn is_result(line: &[u8]) -> bool {
    const RESULT: &[u8] = b"\"result\"";
    if !line.windows(RESULT.len()).any(|w| w == RESULT) {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(line)
        .is_ok_and(|value| value.get("type").and_then(serde_json::Value::as_str) == Some("result"))
}

impl Started {
    /// **The way into the agent's standard input**, on a step that may wait for a person
    /// ([`Talk::Turns`]) — for what the person sends from the pane, and for ending it. `None` on one
    /// that does not, whose input is closed already.
    pub fn input(&self) -> Option<Input> {
        self.input.clone()
    }

    /// **Wait for the agent to end**, stopping it with every process it started as soon as `stop`
    /// answers `true` — asked every [`super::automation_script::STOP_EVERY`].
    pub fn wait(mut self, stop: impl FnMut() -> bool) -> Waited {
        let ended = wait_until(&self.group, None, || self.child.try_wait(), stop);
        // Nothing reads it any more; whoever still holds a way in is refused from here on.
        if let Some(input) = &self.input {
            input.close();
        }
        let output_tail = self.tail.until(Instant::now() + DRAIN_AFTER_END);
        Waited { ended, output_tail }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// **A step handed MCP servers is started pointed at the file of them beside its room, and the
    /// tools they let through, last on its line**; a step handed none on the line as it was, with no
    /// file written.
    #[test]
    fn a_step_handed_mcp_servers_is_pointed_at_the_file_beside_its_room() {
        let claude = crate::harness::find_launch("claude-code").expect("claude-code");
        let room = crate::tmpdir::room_path().expect("a place for a room");
        let config = crate::tmpdir::room_mcp_config(&room);
        let servers = [crate::model::RunDefMcp {
            id: 1,
            name: "lint".into(),
            command: "lint-mcp".into(),
            args: vec!["--stdio".into()],
            tools: vec!["check".into()],
        }];

        let (_, bare) = line(claude, None, true, &[], &room).expect("a line");
        assert_eq!(Some(bare.clone()), crate::harness::clean_room_line(claude, None, true), "unchanged");
        let env = crate::harness::McpEnv { folder: Some("/work/alice"), run: 7, run_step: 42 };
        write_mcp_config(&[], &env, &room).expect("nothing to write");
        assert!(!config.exists(), "no file for no server");

        let (program, args) = line(claude, None, true, &servers, &room).expect("a line");
        assert_eq!(program, claude.command);
        let config_text = config.to_string_lossy().into_owned();
        assert_eq!(&args[..bare.len()], &bare[..]);
        assert_eq!(&args[bare.len()..], ["--mcp-config", config_text.as_str(), "--allowedTools", "mcp__lint__check"]);

        crate::tmpdir::make_room(&room).expect("a room");
        write_mcp_config(&servers, &env, &room).expect("written");
        let read: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(read["mcpServers"]["lint"]["command"], "lint-mcp");
        assert_eq!(read["mcpServers"]["lint"]["env"][crate::session::RUN_STEP_VAR], "42");
        assert!(std::fs::read_dir(&room).unwrap().next().is_none(), "nothing in the room");
        crate::tmpdir::clear_room(&room);
        assert!(!config.exists(), "the file went with the room");
    }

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
        let (command, args) = line(claude, Some("opus"), false, &[], &room).expect("a line");
        assert_eq!(command, "claude");
        let prompt = "部屋の中のファイルを読む。\n\n---\nWays out: 完了.";

        let echoed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let into = std::sync::Arc::clone(&echoed);
        let echo = move |chunk: &[u8]| into.lock().expect("echoed").extend_from_slice(chunk);

        let started = start(program.to_str().expect("utf-8"), &args, &room, prompt, Talk::Once, echo).expect("started");
        let waited = started.wait(|| false);

        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        let handed: Vec<String> =
            std::fs::read_to_string(dir.join("args")).expect("args").lines().map(str::to_string).collect();
        assert_eq!(handed, args, "every argument as one, in order, and nothing else");
        assert_eq!(handed[handed.len() - 2..], ["--model".to_string(), "opus".to_string()]);
        assert!(handed.iter().any(|arg| arg == "--include-partial-messages"), "streamed as it is written: {handed:?}");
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

        let waited =
            start(program.to_str().expect("utf-8"), &[], &room, "", Talk::Once, |_| {}).expect("started").wait(|| false);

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
        let started =
            start("/bin/sh", &["-c".to_string(), "sleep 600".to_string()], &room, "", Talk::Once, |_| {}).expect("started");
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
        assert!(start("/nonexistent/amenbo-clean-room-agent", &[], &room, "", Talk::Once, |_| {}).is_err());
        crate::tmpdir::clear_room(&room);
    }

    /// **A stand-in for a provider that reads stream-json on its standard input** (`AMB-D-1169`): it
    /// writes down the arguments it was started with and each line it reads, and answers each with a
    /// `result` line — writing the done way out's name to `exit_file` in the room first where the line
    /// says `WAY-OUT`.
    /// Once its input is closed it leaves a mark saying so and exits with 0, as Claude Code does.
    #[cfg(unix)]
    fn turns_stand_in(dir: &Path, exit_file: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        let script = format!(
            "#!/bin/sh\n\
             log=\"{log}\"\n\
             for arg in \"$@\"; do printf '%s\\n' \"$arg\" >> \"$log/args\"; done\n\
             printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\"}}'\n\
             while IFS= read -r line; do\n\
               printf '%s\\n' \"$line\" >> \"$log/stdin\"\n\
               case \"$line\" in *WAY-OUT*) printf '完了' > \"{exit_file}\";; esac\n\
               printf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"turn\"}}'\n\
             done\n\
             : > \"$log/closed\"\n\
             exit 0\n",
            log = dir.display(),
        );
        std::fs::write(&path, script).expect("write the stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    /// Whether `what` comes true within a minute, asked every 20 ms.
    #[cfg(unix)]
    fn comes_true(what: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        what()
    }

    /// The lines the stand-in read on its standard input, each with its line feed.
    #[cfg(unix)]
    fn read_in(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("stdin")).unwrap_or_default()
    }

    /// A stop that says stop a minute from now — so a test whose agent never ends fails rather than
    /// hangs.
    #[cfg(unix)]
    fn in_a_minute() -> impl FnMut() -> bool {
        let deadline = Instant::now() + Duration::from_secs(60);
        move || Instant::now() >= deadline
    }

    /// **A message is one stream-json `user` line**, whatever line breaks and quotes its text holds.
    #[test]
    fn a_message_is_one_user_line_of_stream_json() {
        let text = "部屋を読む。\n\n\"引用\" と \\ も。";
        let line = user_line(text);
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'), "{line:?}");
        let value: serde_json::Value = serde_json::from_str(&line).expect("json");
        assert_eq!(value, serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}));
    }

    /// Only a line whose `type` is `result` ends a turn — not one that merely says `"result"`.
    #[test]
    fn only_a_result_line_ends_a_turn() {
        assert!(is_result(br#"{"type":"result","subtype":"success","result":"done"}"#));
        assert!(is_result(br#"{"subtype":"success", "type": "result"}"#));
        assert!(!is_result(br#"{"type":"assistant","message":{"content":"the \"result\" is"}}"#));
        assert!(!is_result(br#"{"type":"result""#));
        assert!(!is_result(b"result"));
    }

    /// **An interactive step's agent is started reading stream-json, handed its prompt as the first
    /// `user` line, and its input is closed at the end of the turn it wrote its way out in** — so it
    /// ends with 0 without anybody having to end it.
    #[cfg(unix)]
    #[test]
    fn an_interactive_agent_s_input_is_closed_once_a_turn_ends_with_its_way_out_written() {
        let dir = amenbo_scratch::scratch("clean-room-turns-out");
        let program = turns_stand_in(&dir, "x9y8z7.txt");
        let room = make_room();
        let claude = crate::harness::find_launch("claude-code").expect("the row");
        let (_, args) = line(claude, None, true, &[], &room).expect("a line");
        let prompt = "部屋を読む。\n\nWAY-OUT を書く。";

        let started = start(
            program.to_str().expect("utf-8"),
            &args,
            &room,
            prompt,
            Talk::Turns { exit_file: "x9y8z7.txt" },
            |_| {},
        )
        .expect("started");
        let waited = started.wait(in_a_minute());

        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        let handed: Vec<String> =
            std::fs::read_to_string(dir.join("args")).expect("args").lines().map(str::to_string).collect();
        assert_eq!(handed, args);
        let at = handed.iter().position(|arg| arg == "--input-format").expect("--input-format");
        assert_eq!(handed[at + 1], "stream-json");
        assert_eq!(read_in(&dir), user_line(prompt), "the prompt as one user line, and nothing else");
        assert!(dir.join("closed").exists(), "its input was closed, and it ended on that");
        assert_eq!(std::fs::read_to_string(room.join("x9y8z7.txt")).expect("way out"), "完了");
        assert!(waited.output_tail.contains(r#""type":"result""#), "{}", waited.output_tail);
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A turn that ends with no way-out file written leaves the input open for the person**: what
    /// they send goes in as the next `user` line, and the turn that writes the way out closes it.
    #[cfg(unix)]
    #[test]
    fn an_interactive_agent_waits_for_the_person_while_its_way_out_is_not_written() {
        let dir = amenbo_scratch::scratch("clean-room-turns-wait");
        let program = turns_stand_in(&dir, "x9y8z7.txt");
        let room = make_room();
        let first = "部屋を読む。";
        let second = "では WAY-OUT を書いて。";

        let started = start(
            program.to_str().expect("utf-8"),
            &[],
            &room,
            first,
            Talk::Turns { exit_file: "x9y8z7.txt" },
            |_| {},
        )
        .expect("started");
        let input = started.input().expect("a way in");
        let waiting = std::thread::spawn(move || started.wait(in_a_minute()));

        assert!(comes_true(|| read_in(&dir) == user_line(first)), "{:?}", read_in(&dir));
        // Its first turn has ended without a way out; it is left waiting, not closed.
        std::thread::sleep(Duration::from_millis(500));
        assert!(!dir.join("closed").exists(), "the input is still open");
        assert!(!waiting.is_finished(), "the agent waits for the person");

        assert!(input.say(second));
        let waited = waiting.join().expect("waited");

        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        assert_eq!(read_in(&dir), format!("{}{}", user_line(first), user_line(second)));
        assert!(dir.join("closed").exists());
        assert!(!input.say("遅すぎた"), "nothing is taken once the input is closed");
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **The person ending it closes the agent's input**, and it ends with 0 with no way-out file —
    /// which is the done way out (`crate::ops::automation_report::exit_named`).
    #[cfg(unix)]
    #[test]
    fn an_interactive_agent_ends_when_the_person_closes_its_input() {
        let dir = amenbo_scratch::scratch("clean-room-turns-closed");
        let program = turns_stand_in(&dir, "x9y8z7.txt");
        let room = make_room();

        let started = start(
            program.to_str().expect("utf-8"),
            &[],
            &room,
            "部屋を読む。",
            Talk::Turns { exit_file: "x9y8z7.txt" },
            |_| {},
        )
        .expect("started");
        let input = started.input().expect("a way in");
        assert!(comes_true(|| !read_in(&dir).is_empty()));

        input.close();
        let waited = started.wait(in_a_minute());

        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        assert!(dir.join("closed").exists());
        assert!(!room.join("x9y8z7.txt").exists());
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **The person stopping the reply is one `control_request` line asking for `interrupt`**, after
    /// what was handed before it; the input stays open, and the agent waits for the next message.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_is_one_control_request_line_and_leaves_the_input_open() {
        let dir = amenbo_scratch::scratch("clean-room-turns-interrupt");
        let program = turns_stand_in(&dir, "x9y8z7.txt");
        let room = make_room();
        let first = "随筆を書く。";

        let started = start(
            program.to_str().expect("utf-8"),
            &[],
            &room,
            first,
            Talk::Turns { exit_file: "x9y8z7.txt" },
            |_| {},
        )
        .expect("started");
        let input = started.input().expect("a way in");
        let waiting = std::thread::spawn(move || started.wait(in_a_minute()));
        assert!(comes_true(|| read_in(&dir) == user_line(first)), "{:?}", read_in(&dir));

        assert!(input.interrupt());
        assert!(comes_true(|| read_in(&dir).lines().count() == 2), "{:?}", read_in(&dir));
        let read = read_in(&dir);
        let asked: serde_json::Value = serde_json::from_str(read.lines().nth(1).expect("a second line")).expect("json");
        assert_eq!(asked["type"], "control_request");
        assert_eq!(asked["request"], serde_json::json!({"subtype": "interrupt"}));
        let id = asked["request_id"].as_str().expect("a request id");
        assert_eq!(read.lines().nth(1).map(|l| format!("{l}\n")), Some(interrupt_line(id)));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!dir.join("closed").exists(), "the input is still open");
        assert!(!waiting.is_finished(), "the agent waits for the person");

        assert!(input.say("WAY-OUT を書いて。"));
        let waited = waiting.join().expect("waited");
        assert!(waited.ended.as_ref().is_ok_and(ExitStatus::success), "{:?}", waited.ended);
        assert!(!input.interrupt(), "nothing is taken once the input is closed");
        crate::tmpdir::clear_room(&room);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A step that does not wait for a person has no way into its agent's input: it was closed with the
    /// prompt written.
    #[cfg(unix)]
    #[test]
    fn a_step_that_does_not_wait_for_a_person_has_no_way_in() {
        let room = make_room();
        let started = start("/bin/sh", &["-c".to_string(), "cat > /dev/null".to_string()], &room, "p", Talk::Once, |_| {})
            .expect("started");
        assert!(started.input().is_none());
        assert!(started.wait(in_a_minute()).ended.as_ref().is_ok_and(ExitStatus::success));
        crate::tmpdir::clear_room(&room);
    }
}
