//! **Run a script step's program once** (`AMB-D-1016`) — hand it its inputs, let it run, and take back
//! what it left, without deciding what any of it means.
//!
//! A run comes in three parts, so that whoever starts the program — [`run`] here with its output on pipes,
//! or the app on a PTY — goes through the same folder, the same waiting and the same reading back:
//!
//! - [`prepare`] — writes the folder and answers [`Prepared`]: the program, its arguments, and the
//!   variables to set on it and take off it. Nothing is started.
//! - [`wait`] — waits for the started program, given its [`crate::sys::ProcessGroup`] and a way to ask
//!   whether it has ended, and kills the group at its timeout or when its caller says it is to stop.
//! - [`Prepared::finish`] — reads back what the program left and removes the folder.
//!
//! Each run gets a folder of its own under the OS's temporary folder:
//!
//! - `input.json` — `{"version":1,"ins":{…}}`, one entry per input, its path handed in `AMENBO_INPUT`.
//!   At the step a run started by a trigger starts at, it also carries `start` — what the trigger handed
//!   on ([`Start`]): `{"title":…,"notes":…,"data":…,"files":[…]}`, each key left out where nothing was
//!   handed, `data` as the JSON value itself and `files` as the paths to them. Where nothing was handed,
//!   there is no `start`;
//! - `in/<n>/<name>` — a file input, written out so its entry in `ins` can be the path to it;
//! - `in/start/<name>` — a file the trigger handed on, written out so `start.files` can list the path to it;
//! - `out/output.json` — where the program writes, its path handed in `AMENBO_OUTPUT`. A file output is
//!   put beside it in `out/`.
//!
//! The program is started by its path with its arguments as they are written — no shell is in between,
//! so nothing in one is expanded or split. The two variables are set on that process alone, which its
//! children inherit, and it is started without [`crate::session::STEP_VAR`] so an Amenbo it calls is not
//! taken for a step it has no part in. A step's program is handed the run and the step execution it was
//! started for instead, in [`crate::session::RUN_VAR`] and [`crate::session::RUN_STEP_VAR`], so a task
//! an Amenbo it calls files is recorded as filed in that step; a program started for no step, a
//! trigger's, is started without both. On macOS it is handed the user's login-shell `PATH`
//! ([`crate::sys::login_shell_path`]) when that can be read: a `.app` started from Finder carries only
//! `/usr/bin:/bin:/usr/sbin:/sbin`, where neither `amenbo` nor a Homebrew tool is found, while an AI step's
//! terminal finds both. It is started in a group of its own, and one still running at its timeout, or when
//! its caller says it is to stop, is killed with every process it started.
//!
//! **Nothing is written to the store.** A program may run for hours ([`MAX_SCRIPT_TIMEOUT_MINUTES`]), so
//! this runs outside any transaction, and what came back is [`Ran`] for the caller to check against the
//! step's exits and ports and to record ([`crate::ops::automation_report::script_ran`]). Whatever
//! happened, the folder is gone once [`Prepared`] is: the files a program left are read by
//! [`Prepared::finish`] first.
//!
//! What it prints to stdout and to stderr goes down one pipe, in the order it was written, and the end of
//! it is kept with its escape sequences taken out ([`TAIL_BYTES`]).
//!
//! [`MAX_SCRIPT_TIMEOUT_MINUTES`]: crate::model::MAX_SCRIPT_TIMEOUT_MINUTES

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::model::StepScript;
use crate::sys::ProcessGroup;

/// The variable the path to `input.json` is handed in.
pub const INPUT_VAR: &str = "AMENBO_INPUT";

/// The variable the path to `output.json` is handed in.
pub const OUTPUT_VAR: &str = "AMENBO_OUTPUT";

/// How much of the end of what a program printed is kept, in bytes, once its escape sequences are out.
pub const TAIL_BYTES: usize = 64 * 1024;

/// The version of `input.json` written here.
const INPUT_VERSION: u64 = 1;

/// One input as it is handed to the program, under the name its port was declared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Given {
    /// Text, written into `input.json` as it is — a value, or the `AMB-T-<n>` of a task.
    Text(String),
    /// A file, written out under `name` and handed as the path to it.
    File { name: String, bytes: Vec<u8> },
}

/// **What the trigger that started the run handed on** (`AMB-D-1133`), as the step the run starts at
/// is handed it in `input.json`'s `start`. Each part is `None` (or empty) where none was handed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub title: Option<String>,
    pub notes: Option<String>,
    /// The data, as the JSON text the run keeps.
    pub data: Option<String>,
    /// The files, each by its name and its bytes.
    pub files: Vec<(String, Vec<u8>)>,
}

impl Start {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.notes.is_none() && self.data.is_none() && self.files.is_empty()
    }
}

/// What one run of a program came to.
#[derive(Debug)]
pub struct Ran {
    pub ended: Ended,
    /// The end of what it printed to stdout and stderr, in the order it was written, without its escape
    /// sequences — at most [`TAIL_BYTES`] of it.
    pub output_tail: String,
}

/// How a run ended.
#[derive(Debug)]
pub enum Ended {
    /// It was never started: its folder or `input.json` could not be written, or the program could not
    /// be launched. Why, in the OS's words.
    NotStarted(String),
    /// It was still running at its timeout, and was killed.
    TimedOut,
    /// Its caller said it was to stop while it was still running, and it was killed.
    Stopped,
    /// It ended other than with exit code 0.
    Failed(ExitStatus),
    /// It ended with exit code 0 and wrote no `output.json`.
    NoOutput,
    /// It ended with exit code 0, and `output.json` is not JSON. Why, in the parser's words.
    NotJson(String),
    /// It ended with exit code 0 and wrote `output.json`.
    Wrote {
        output: serde_json::Value,
        /// The files it left beside `output.json`, by name, in name order.
        files: Vec<(String, Vec<u8>)>,
    },
}

/// The version of the JSON a [`Ran`] is kept as ([`Ran::to_kept`]).
const KEPT_VERSION: u64 = 1;

impl Ran {
    /// **What this run came to, as JSON**, for keeping it outside the store when the store could not
    /// take it (`AMB-D-1237`, [`crate::run_log::keep_unrecorded`]). The bytes of the files a program
    /// left are not in it: they are listed by name, in order, and kept beside it.
    pub fn to_kept(&self) -> serde_json::Value {
        let ended = match &self.ended {
            Ended::NotStarted(why) => serde_json::json!({"kind": "not_started", "why": why}),
            Ended::TimedOut => serde_json::json!({"kind": "timed_out"}),
            Ended::Stopped => serde_json::json!({"kind": "stopped"}),
            Ended::Failed(status) => serde_json::json!({"kind": "failed", "raw": raw_of(*status)}),
            Ended::NoOutput => serde_json::json!({"kind": "no_output"}),
            Ended::NotJson(why) => serde_json::json!({"kind": "not_json", "why": why}),
            Ended::Wrote { output, files } => serde_json::json!({
                "kind": "wrote",
                "output": output,
                "files": files.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            }),
        };
        serde_json::json!({"version": KEPT_VERSION, "ended": ended, "output_tail": self.output_tail})
    }

    /// **A run read back from [`Ran::to_kept`]'s JSON**, given the bytes of the files it lists, in the
    /// order it lists them — or why it does not read.
    pub fn from_kept(kept: &serde_json::Value, bytes: Vec<Vec<u8>>) -> Result<Ran, String> {
        if kept.get("version").and_then(serde_json::Value::as_u64) != Some(KEPT_VERSION) {
            return Err(format!("\"version\" is not {KEPT_VERSION}"));
        }
        let ended = kept.get("ended").ok_or("no \"ended\"")?;
        let text = |key: &str| {
            ended.get(key).and_then(serde_json::Value::as_str).map(str::to_string).ok_or_else(|| format!("no \"{key}\""))
        };
        let ended = match ended.get("kind").and_then(serde_json::Value::as_str) {
            Some("not_started") => Ended::NotStarted(text("why")?),
            Some("timed_out") => Ended::TimedOut,
            Some("stopped") => Ended::Stopped,
            Some("failed") => {
                let raw = ended.get("raw").and_then(serde_json::Value::as_i64).ok_or("no \"raw\"")?;
                Ended::Failed(status_of(raw))
            }
            Some("no_output") => Ended::NoOutput,
            Some("not_json") => Ended::NotJson(text("why")?),
            Some("wrote") => {
                let output = ended.get("output").cloned().ok_or("no \"output\"")?;
                let names = ended.get("files").and_then(serde_json::Value::as_array).ok_or("no \"files\"")?;
                if names.len() != bytes.len() {
                    return Err(format!("it lists {} files and {} were kept", names.len(), bytes.len()));
                }
                let files = names
                    .iter()
                    .zip(bytes)
                    .map(|(name, bytes)| name.as_str().map(|name| (name.to_string(), bytes)).ok_or("a file name is not text"))
                    .collect::<Result<Vec<_>, _>>()?;
                Ended::Wrote { output, files }
            }
            other => return Err(format!("\"kind\" is not one this build knows: {other:?}")),
        };
        let output_tail = kept.get("output_tail").and_then(serde_json::Value::as_str).ok_or("no \"output_tail\"")?;
        Ok(Ran { ended, output_tail: output_tail.to_string() })
    }

    /// **How many files [`Ran::to_kept`]'s JSON lists** — how many [`Ran::from_kept`] is to be given the
    /// bytes of. 0 for a run that left none.
    pub fn kept_files(kept: &serde_json::Value) -> usize {
        kept.get("ended").and_then(|e| e.get("files")).and_then(serde_json::Value::as_array).map_or(0, Vec::len)
    }
}

/// An exit status as the number the OS gave it, to be made one again by [`status_of`].
#[cfg(unix)]
fn raw_of(status: ExitStatus) -> i64 {
    use std::os::unix::process::ExitStatusExt;
    i64::from(status.into_raw())
}

/// An exit status as the number the OS gave it, to be made one again by [`status_of`].
#[cfg(windows)]
fn raw_of(status: ExitStatus) -> i64 {
    // Windows hands the exit code as it is, an unsigned 32-bit number, and `code` answers it bit for bit.
    i64::from(status.code().unwrap_or_default() as u32)
}

#[cfg(unix)]
fn status_of(raw: i64) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    ExitStatus::from_raw(raw as i32)
}

#[cfg(windows)]
fn status_of(raw: i64) -> ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    ExitStatus::from_raw(raw as u32)
}

/// **How long to wait before each new try at recording a script step's result** while the store is
/// busy ([`retry_while_busy`], `AMB-D-1237`). Each try itself waits out the store's `busy_timeout` first.
pub const RECORD_WAITS: [Duration; 4] =
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8)];

/// **Do `attempt`, and again after each of `waits` while it fails as `busy` says** — what recording a
/// script step's result does when the store answers `store_busy` (`AMB-D-1237`). Answers the first
/// success, the first failure `busy` does not name, or the last failure once `waits` are used up.
///
/// Only that one write retries here: every other write leaves the waiting to the store's `busy_timeout`
/// (`AMB-D-154`), and a failure goes back to whoever asked for it. A script step's result has nobody to
/// go back to — its program has already ended — so it is tried again.
pub fn retry_while_busy<T, E>(
    waits: &[Duration],
    busy: impl Fn(&E) -> bool,
    mut attempt: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let mut waits = waits.iter();
    loop {
        match attempt() {
            Err(e) if busy(&e) => match waits.next() {
                Some(wait) => std::thread::sleep(*wait),
                None => return Err(e),
            },
            done => return done,
        }
    }
}

/// **Run `script` once** with its output on pipes, handing it `given`, and stop it at its timeout or as
/// soon as `stop` answers `true` — asked every [`STOP_EVERY`] while it runs.
pub fn run(script: &StepScript, given: &[(String, Given)], stop: impl FnMut() -> bool) -> Ran {
    match prepare(script, given, None, None) {
        Ok(prepared) => run_prepared(prepared, stop),
        Err(why) => not_started(why),
    }
}

/// How often a running program's caller is asked whether it is to stop.
pub const STOP_EVERY: Duration = Duration::from_secs(1);

fn not_started(why: String) -> Ran {
    Ran { ended: Ended::NotStarted(why), output_tail: String::new() }
}

/// **A run's folder, written and waiting for its program** — and what the program is to be started
/// with. The folder is removed when this is dropped.
#[derive(Debug)]
pub struct Prepared {
    dir: PathBuf,
    out: PathBuf,
    output: PathBuf,
    /// The program, started by this path as it is.
    pub program: String,
    /// Its arguments, each handed as one.
    pub args: Vec<String>,
    /// The variables to set on it.
    pub env: Vec<(&'static str, OsString)>,
    /// The variables to take off it.
    pub env_remove: Vec<&'static str>,
    /// How long it may run before it is killed.
    pub timeout: Duration,
}

/// **Write the folder for one run of `script`**, handing it `given`, and answer what to start the program
/// with — or why it cannot be, in the OS's words.
///
/// `start` is what the trigger that started the run handed on, for the step the run starts at, or `None`
/// for any other step and for a program started for no step.
///
/// `step` is the run and the step execution the program is started for, as `(run, run_step)`, or `None`
/// for a program started for no step.
pub fn prepare(
    script: &StepScript,
    given: &[(String, Given)],
    start: Option<&Start>,
    step: Option<(i64, i64)>,
) -> Result<Prepared, String> {
    let dir = folder().map_err(|e| e.to_string())?;
    let minutes = u64::try_from(script.timeout_minutes).unwrap_or(0);
    let mut prepared = Prepared {
        out: dir.join("out"),
        output: dir.join("out").join("output.json"),
        dir,
        program: script.program.clone(),
        args: script.args.clone(),
        env: Vec::new(),
        env_remove: vec![crate::session::STEP_VAR],
        timeout: Duration::from_secs(minutes * 60),
    };
    let input = write_input(&prepared.dir, given, start).map_err(|e| e.to_string())?;
    std::fs::create_dir(&prepared.out).map_err(|e| e.to_string())?;
    prepared.env.push((INPUT_VAR, input.into_os_string()));
    prepared.env.push((OUTPUT_VAR, prepared.output.clone().into_os_string()));
    match step {
        Some((run, run_step)) => {
            prepared.env.push((crate::session::RUN_VAR, run.to_string().into()));
            prepared.env.push((crate::session::RUN_STEP_VAR, run_step.to_string().into()));
        }
        None => prepared.env_remove.extend([crate::session::RUN_VAR, crate::session::RUN_STEP_VAR]),
    }
    if let Some(path) = crate::sys::login_shell_path() {
        prepared.env.push((crate::env::PATH_VAR, path.to_os_string()));
    }
    Ok(prepared)
}

impl Prepared {
    /// **Read back what the program left**, given how [`wait`] ended, and remove the folder.
    pub fn finish(self, waited: Result<ExitStatus, Ended>) -> Ended {
        match waited {
            Err(cut) => cut,
            Ok(status) if !status.success() => Ended::Failed(status),
            Ok(_) => read_output(&self.out, &self.output),
        }
    }

    /// The program as a [`std::process::Command`], its stdin closed.
    fn command(&self) -> std::process::Command {
        let mut command = crate::sys::command(&self.program);
        command.args(&self.args).stdin(Stdio::null());
        for var in &self.env_remove {
            command.env_remove(var);
        }
        for (var, value) in &self.env {
            command.env(var, value);
        }
        command
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A folder no other run has, under the OS's temporary folder.
fn folder() -> std::io::Result<PathBuf> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).expect("failed to draw OS randomness");
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("amenbo-script-{name}"));
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// **Wait for a started program** until `exited` answers its status, killing `group` once `timeout` has
/// passed or as soon as `stop` answers `true` — asked every [`STOP_EVERY`]. A program that was killed is
/// waited for until `exited` answers, and how it was cut short comes back in place of its status.
pub fn wait(
    group: &ProcessGroup,
    timeout: Duration,
    exited: impl FnMut() -> std::io::Result<Option<ExitStatus>>,
    stop: impl FnMut() -> bool,
) -> Result<ExitStatus, Ended> {
    wait_until(group, Some(Instant::now() + timeout), exited, stop)
}

/// [`wait`], with the moment the group is killed at given as `deadline` — or `None` for a program
/// with no time limit, which is killed only when `stop` says so (a clean-room step's agent,
/// [`super::automation_clean_room`]).
pub fn wait_until(
    group: &ProcessGroup,
    deadline: Option<Instant>,
    mut exited: impl FnMut() -> std::io::Result<Option<ExitStatus>>,
    mut stop: impl FnMut() -> bool,
) -> Result<ExitStatus, Ended> {
    let mut asked = Instant::now();
    let cut = loop {
        match exited() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if deadline.is_none_or(|deadline| Instant::now() < deadline) => {
                if asked.elapsed() >= STOP_EVERY {
                    asked = Instant::now();
                    if stop() {
                        break Ended::Stopped;
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            _ => break Ended::TimedOut,
        }
    };
    group.kill();
    while let Ok(None) = exited() {
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(cut)
}

/// Start `prepared` with its stdout and stderr down one pipe, wait for it, and read back what it left.
fn run_prepared(prepared: Prepared, stop: impl FnMut() -> bool) -> Ran {
    let (printed, into) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(e) => return not_started(e.to_string()),
    };
    let into_err = match into.try_clone() {
        Ok(into_err) => into_err,
        Err(e) => return not_started(e.to_string()),
    };
    let mut command = prepared.command();
    command.stdout(into).stderr(into_err);
    let started = ProcessGroup::start(&mut command);
    // The command holds this side's copies of the pipe's write end; were they kept, the pipe would
    // never end.
    drop(command);
    let (mut child, group) = match started {
        Ok(started) => started,
        Err(e) => return not_started(e.to_string()),
    };
    let tail = Tail::drain(printed);
    let deadline = Instant::now() + prepared.timeout;
    let waited = wait(&group, prepared.timeout, || child.try_wait(), stop);
    // A child the program left running may still hold the pipe open, so the reader is waited for only
    // until the deadline, and what it has read by then is what is kept. One that was stopped went with
    // its group, and the pipe closed with it.
    let output_tail = tail.until(deadline);
    Ran { ended: prepared.finish(waited), output_tail }
}

/// Write `input.json`, and each file input beside it, and answer the path to `input.json`.
fn write_input(dir: &Path, given: &[(String, Given)], start: Option<&Start>) -> std::io::Result<PathBuf> {
    let mut ins = serde_json::Map::new();
    for (n, (name, given)) in given.iter().enumerate() {
        let value = match given {
            Given::Text(text) => text.clone(),
            Given::File { name: file, bytes } => write_file(&dir.join("in").join(n.to_string()), file, bytes)?,
        };
        ins.insert(name.clone(), serde_json::Value::String(value));
    }
    let mut input = serde_json::json!({ "version": INPUT_VERSION, "ins": ins });
    if let Some(start) = start.filter(|s| !s.is_empty()) {
        input["start"] = start_json(dir, start)?;
    }
    let path = dir.join("input.json");
    std::fs::write(&path, serde_json::to_vec(&input).expect("a JSON value serializes"))?;
    Ok(path)
}

/// Write one file out under `at`, named by the last part of `name`, and answer the path to it.
fn write_file(at: &Path, name: &str, bytes: &[u8]) -> std::io::Result<String> {
    std::fs::create_dir_all(at)?;
    let file = Path::new(name).file_name().map(PathBuf::from).unwrap_or_else(|| "file".into());
    let path = at.join(file);
    std::fs::write(&path, bytes)?;
    Ok(path.to_string_lossy().into_owned())
}

/// **`input.json`'s `start`**, its files written out under `in/start/`. The data goes in as the JSON
/// value it is, so the program does not parse it twice; data that is not JSON goes in as its text.
fn start_json(dir: &Path, start: &Start) -> std::io::Result<serde_json::Value> {
    let mut out = serde_json::Map::new();
    if let Some(title) = &start.title {
        out.insert("title".into(), serde_json::Value::String(title.clone()));
    }
    if let Some(notes) = &start.notes {
        out.insert("notes".into(), serde_json::Value::String(notes.clone()));
    }
    if let Some(data) = &start.data {
        let value = serde_json::from_str(data).unwrap_or_else(|_| serde_json::Value::String(data.clone()));
        out.insert("data".into(), value);
    }
    if !start.files.is_empty() {
        let at = dir.join("in").join("start");
        let mut paths = Vec::new();
        for (name, bytes) in &start.files {
            paths.push(serde_json::Value::String(write_file(&at, name, bytes)?));
        }
        out.insert("files".into(), serde_json::Value::Array(paths));
    }
    Ok(serde_json::Value::Object(out))
}

/// Read `output.json` and the files left beside it.
fn read_output(out: &Path, output: &Path) -> Ended {
    let bytes = match std::fs::read(output) {
        Ok(bytes) => bytes,
        Err(_) => return Ended::NoOutput,
    };
    let output = match serde_json::from_slice(&bytes) {
        Ok(output) => output,
        Err(e) => return Ended::NotJson(e.to_string()),
    };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(out).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "output.json" || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(entry.path()) {
            files.push((name, bytes));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ended::Wrote { output, files }
}

/// The end of what a program prints, read on a thread of its own so a program that prints more than a
/// pipe holds is not stuck waiting for a reader. Its escape sequences are taken out as it is read, so
/// what is kept is [`TAIL_BYTES`] of text.
pub(crate) struct Tail {
    kept: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Tail {
    pub(crate) fn drain(pipe: impl Read + Send + 'static) -> Tail {
        Tail::echoing(pipe, |_| {})
    }

    /// [`Tail::drain`], handing each chunk read to `echo` as it was read, escape sequences and all,
    /// before its end is kept — for a program whose output is also drawn somewhere as it comes.
    pub(crate) fn echoing(
        mut pipe: impl Read + Send + 'static,
        mut echo: impl FnMut(&[u8]) + Send + 'static,
    ) -> Tail {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&kept);
        let reader = std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            let mut escape = Escape::None;
            while let Ok(n @ 1..) = pipe.read(&mut chunk) {
                echo(&chunk[..n]);
                let mut kept = into.lock().unwrap_or_else(|e| e.into_inner());
                kept.extend(chunk[..n].iter().copied().filter(|b| escape.text(*b)));
                let over = kept.len().saturating_sub(TAIL_BYTES);
                kept.drain(..over);
            }
        });
        Tail { kept, reader }
    }

    /// What was read, once the stream has ended or `deadline` has passed. A character cut in two at the
    /// front is dropped.
    pub(crate) fn until(self, deadline: Instant) -> String {
        while !self.reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        whole_from_the_front(&self.kept.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// **The end of what a program printed, as it is kept** — `printed` with its escape sequences taken out,
/// its last [`TAIL_BYTES`] at most, and a character cut in two at the front dropped.
pub fn tail_of(printed: &[u8]) -> String {
    let mut escape = Escape::None;
    let text: Vec<u8> = printed.iter().copied().filter(|b| escape.text(*b)).collect();
    whole_from_the_front(&text[text.len().saturating_sub(TAIL_BYTES)..])
}

/// `kept` as text, a character cut in two at its front dropped.
pub(crate) fn whole_from_the_front(kept: &[u8]) -> String {
    let start = kept.iter().position(|b| (*b as i8) >= -0x40).unwrap_or(kept.len());
    String::from_utf8_lossy(&kept[start..]).into_owned()
}

/// Where the bytes read so far stand in an escape sequence — kept from one read to the next, since a
/// sequence may be cut across two.
#[derive(Clone, Copy)]
enum Escape {
    /// In text.
    None,
    /// Just after `ESC`.
    Esc,
    /// After `ESC` and an intermediate byte, as in `ESC ( B`, until the final byte.
    Intermediate,
    /// In a control sequence, `ESC [`, until its final byte.
    Csi,
    /// In a string — `ESC ]`, `ESC P`, `ESC X`, `ESC ^` or `ESC _` — until `BEL` or `ESC \`.
    String,
    /// Just after an `ESC` in a string.
    StringEsc,
}

impl Escape {
    /// Take in `b`, and answer whether it is text to keep.
    fn text(&mut self, b: u8) -> bool {
        const ESC: u8 = 0x1b;
        let (next, keep) = match (*self, b) {
            (Escape::None, ESC) => (Escape::Esc, false),
            (Escape::None, _) => (Escape::None, true),
            (Escape::Esc, b'[') => (Escape::Csi, false),
            (Escape::Esc, b']' | b'P' | b'X' | b'^' | b'_') => (Escape::String, false),
            (Escape::Esc | Escape::Intermediate, 0x20..=0x2f) => (Escape::Intermediate, false),
            (Escape::Esc | Escape::Intermediate, _) => (Escape::None, false),
            (Escape::Csi, 0x40..=0x7e) => (Escape::None, false),
            (Escape::Csi, _) => (Escape::Csi, false),
            (Escape::String, 0x07) => (Escape::None, false),
            (Escape::String, ESC) => (Escape::StringEsc, false),
            (Escape::String, _) => (Escape::String, false),
            (Escape::StringEsc, b'\\') => (Escape::None, false),
            (Escape::StringEsc, _) => (Escape::String, false),
        };
        *self = next;
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(program: &str, args: &[&str]) -> StepScript {
        StepScript {
            program: program.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
            timeout_minutes: crate::model::DEFAULT_SCRIPT_TIMEOUT_MINUTES,
        }
    }

    #[test]
    fn a_program_that_is_not_there_is_not_started() {
        let dir = amenbo_scratch::scratch("script-not-there");
        let missing = dir.join("no-such-program");
        let ran = run(&script(&missing.to_string_lossy(), &[]), &[], || false);
        assert!(matches!(ran.ended, Ended::NotStarted(_)), "{:?}", ran.ended);
    }

    #[test]
    fn the_end_of_a_stream_is_kept_whole_characters_only() {
        let text = "あ".repeat(TAIL_BYTES);
        let tail = Tail::drain(std::io::Cursor::new(text.into_bytes()));
        let kept = tail.until(Instant::now() + Duration::from_secs(5));
        assert!(kept.len() <= TAIL_BYTES);
        assert!(kept.chars().all(|c| c == 'あ'), "{kept}");
    }

    fn kept(printed: &str) -> String {
        Tail::drain(std::io::Cursor::new(printed.as_bytes().to_vec())).until(Instant::now() + Duration::from_secs(5))
    }

    #[test]
    fn escape_sequences_are_taken_out() {
        let printed = "\x1b[1;31mred\x1b[0m \x1b]0;title\x07a\x1b]8;;https://example.com\x1b\\b\x1b(B c\x1b=\n";
        assert_eq!(kept(printed), "red ab c\n");
    }

    #[test]
    fn a_sequence_cut_across_two_reads_is_taken_out() {
        let printed = format!("{}\x1b[31mb", "a".repeat(8190));
        assert_eq!(kept(&printed), format!("{}b", "a".repeat(8190)));
    }

    #[test]
    fn what_is_kept_is_counted_once_the_sequences_are_out() {
        let printed = "\x1b[1mx\x1b[0m".repeat(TAIL_BYTES / 2);
        assert_eq!(kept(&printed), "x".repeat(TAIL_BYTES / 2));
    }

    #[test]
    fn what_a_terminal_printed_is_kept_the_same_way() {
        let printed = format!("{}\x1b[1;31mあ\x1b[0m", "x".repeat(TAIL_BYTES));
        let kept = tail_of(printed.as_bytes());
        assert_eq!(kept, format!("{}あ", "x".repeat(TAIL_BYTES - "あ".len())));
    }

    fn input_written(start: Option<&Start>) -> (PathBuf, serde_json::Value) {
        let dir = amenbo_scratch::scratch("script-start");
        let path = write_input(&dir, &[("n".to_string(), Given::Text("1".to_string()))], start).expect("written");
        let input = serde_json::from_slice(&std::fs::read(path).expect("read")).expect("JSON");
        (dir, input)
    }

    /// What the trigger handed on reaches the program under `start`, its data as JSON and its files
    /// written out under `in/start/`, beside the inputs as they always were.
    #[test]
    fn what_the_trigger_handed_on_is_written_under_start() {
        let start = Start {
            title: Some("issue #123".to_string()),
            notes: Some("直す".to_string()),
            data: Some(r#"{"issue":123}"#.to_string()),
            files: vec![("log.txt".to_string(), b"the log".to_vec())],
        };
        let (dir, input) = input_written(Some(&start));
        assert_eq!(input["version"], 1);
        assert_eq!(input["ins"]["n"], "1");
        assert_eq!(input["start"]["title"], "issue #123");
        assert_eq!(input["start"]["notes"], "直す");
        assert_eq!(input["start"]["data"]["issue"], 123);
        let file = input["start"]["files"][0].as_str().expect("a path");
        assert_eq!(PathBuf::from(file), dir.join("in").join("start").join("log.txt"));
        assert_eq!(std::fs::read(file).expect("written out"), b"the log");
    }

    /// Only what was handed is written, and a program handed nothing reads no `start` at all.
    #[test]
    fn nothing_handed_writes_no_start() {
        let (_, input) = input_written(Some(&Start { title: Some("t".to_string()), ..Start::default() }));
        assert_eq!(input["start"], serde_json::json!({ "title": "t" }));
        let (_, input) = input_written(Some(&Start::default()));
        assert!(input.get("start").is_none(), "{input}");
        let (_, input) = input_written(None);
        assert!(input.get("start").is_none(), "{input}");
    }

    #[cfg(unix)]
    mod unix {
        use super::*;

        fn sh(body: &str) -> StepScript {
            script("/bin/sh", &["-c", body])
        }

        /// The folder `input.json` was in, from its path as the program printed it.
        fn folder_of(printed: &str) -> PathBuf {
            PathBuf::from(printed.trim()).parent().expect("a folder").to_path_buf()
        }

        #[test]
        fn the_program_reads_its_inputs_and_what_it_wrote_comes_back() {
            let body = r#"echo "$AMENBO_INPUT"
                cat "$AMENBO_INPUT"
                f=$(sed 's/.*"report":"\([^"]*\)".*/\1/' "$AMENBO_INPUT")
                cp "$f" "$(dirname "$AMENBO_OUTPUT")/copy.txt"
                echo '{"version":1,"exit":"done","outs":{"copy":"copy.txt"},"report":"ok"}' > "$AMENBO_OUTPUT""#;
            let given = [
                ("title".to_string(), Given::Text("hello".to_string())),
                ("report".to_string(), Given::File { name: "a.txt".to_string(), bytes: b"read me".to_vec() }),
            ];
            let ran = run(&sh(body), &given, || false);
            let Ended::Wrote { output, files } = &ran.ended else { panic!("{:?} / {}", ran.ended, ran.output_tail) };
            assert_eq!(output["exit"], "done");
            let (path, input) = ran.output_tail.split_once('\n').expect("the path, then input.json");
            let input: serde_json::Value = serde_json::from_str(input).expect("input.json is JSON");
            assert_eq!(input["version"], 1);
            assert_eq!(input["ins"]["title"], "hello");
            assert!(input["ins"]["report"].as_str().is_some_and(|path| path.ends_with("a.txt")), "{input}");
            assert_eq!(files, &[("copy.txt".to_string(), b"read me".to_vec())]);
            assert!(!folder_of(path).exists(), "the folder is removed");
        }

        #[test]
        fn arguments_reach_the_program_without_a_shell() {
            let ran = run(&script("/bin/echo", &["$HOME", "a b"]), &[], || false);
            assert_eq!(ran.output_tail, "$HOME a b\n");
            assert!(matches!(ran.ended, Ended::NoOutput), "{:?}", ran.ended);
        }

        #[test]
        fn a_program_that_ends_other_than_with_zero_failed() {
            let ran = run(&sh("echo said >&2; echo '{}' > \"$AMENBO_OUTPUT\"; exit 4"), &[], || false);
            let Ended::Failed(status) = ran.ended else { panic!("{:?}", ran.ended) };
            assert_eq!(status.code(), Some(4));
            assert_eq!(ran.output_tail, "said\n");
        }

        #[test]
        fn stdout_and_stderr_are_kept_in_the_order_they_were_written() {
            let ran = run(&sh("echo one; echo two >&2; echo three; echo four >&2"), &[], || false);
            assert_eq!(ran.output_tail, "one\ntwo\nthree\nfour\n");
        }

        #[test]
        fn what_a_program_colors_is_kept_as_text() {
            let ran = run(&sh(r"printf '\033[32mok\033[0m\n'; printf '\033[31mfailed\033[0m\n' >&2"), &[], || false);
            assert_eq!(ran.output_tail, "ok\nfailed\n");
        }

        #[test]
        fn output_that_is_not_json_is_told_apart() {
            let ran = run(&sh("echo 'not json' > \"$AMENBO_OUTPUT\""), &[], || false);
            assert!(matches!(ran.ended, Ended::NotJson(_)), "{:?}", ran.ended);
        }

        /// A step's program is handed the run and the step execution it was started for, and a program
        /// started for no step is handed neither.
        #[test]
        fn a_steps_program_is_handed_its_run_and_its_step() {
            let body = sh(r#"echo "${AMENBO_RUN-none} ${AMENBO_RUN_STEP-none} ${AMENBO_AUTOMATION_STEP-none}""#);
            let prepared = prepare(&body, &[], None, Some((7, 42))).expect("the folder is written");
            assert_eq!(run_prepared(prepared, || false).output_tail, "7 42 none\n");
            let prepared = prepare(&body, &[], None, None).expect("the folder is written");
            assert_eq!(run_prepared(prepared, || false).output_tail, "none none none\n");
        }

        /// [`run`] with a timeout of `timeout` in place of the script's.
        fn run_for(script: &StepScript, timeout: Duration, stop: impl FnMut() -> bool) -> Ran {
            let mut prepared = prepare(script, &[], None, None).expect("the folder is written");
            prepared.timeout = timeout;
            run_prepared(prepared, stop)
        }

        /// A program that prints where its `input.json` is, starts a child that would outlive it, prints
        /// the child's pid, and waits.
        const WITH_A_CHILD: &str = "echo \"$AMENBO_INPUT\"; sleep 30 & echo $!; wait";

        /// The folder and the child's pid, from what [`WITH_A_CHILD`] printed.
        fn printed(stdout: &str) -> (PathBuf, libc::pid_t) {
            let mut lines = stdout.lines();
            let folder = folder_of(lines.next().expect("the input path"));
            let pid = lines.next().expect("the child's pid").trim().parse().expect("a pid");
            (folder, pid)
        }

        /// Is the process `pid` gone — given a few seconds, since a killed orphan is collected by the OS.
        fn gone(pid: libc::pid_t) -> bool {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                // SAFETY: signal 0 only asks whether the process is there.
                if unsafe { libc::kill(pid, 0) } != 0 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        }

        #[test]
        fn a_program_still_running_at_its_timeout_is_killed_with_its_children_and_its_folder_removed() {
            let started = Instant::now();
            let ran = run_for(&sh(WITH_A_CHILD), Duration::from_millis(500), || false);
            assert!(matches!(ran.ended, Ended::TimedOut), "{:?}", ran.ended);
            assert!(started.elapsed() < Duration::from_secs(10));
            let (folder, child) = printed(&ran.output_tail);
            assert!(gone(child), "the child went with the program");
            assert!(!folder.exists(), "the folder is removed");
        }

        #[test]
        fn a_program_its_caller_stops_is_killed_with_its_children_and_its_folder_removed() {
            let started = Instant::now();
            let ran = run_for(&sh(WITH_A_CHILD), Duration::from_secs(60), || true);
            assert!(matches!(ran.ended, Ended::Stopped), "{:?}", ran.ended);
            assert!(started.elapsed() < Duration::from_secs(10));
            let (folder, child) = printed(&ran.output_tail);
            assert!(gone(child), "the child went with the program");
            assert!(!folder.exists(), "the folder is removed");
        }

        #[test]
        fn only_the_end_of_what_it_printed_is_kept() {
            let ran = run(&sh("i=0; while [ $i -lt 10000 ]; do echo line $i; i=$((i+1)); done"), &[], || false);
            assert!(ran.output_tail.len() <= TAIL_BYTES);
            assert!(!ran.output_tail.contains("line 0\n"), "the front was cut");
            assert!(ran.output_tail.ends_with("line 9999\n"), "{}", ran.output_tail);
        }
    }
}
