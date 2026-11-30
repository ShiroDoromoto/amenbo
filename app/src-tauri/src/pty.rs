//! The pseudo-terminal a pane of the talk window is filled with.
//!
//! What runs in a pane draws full-screen: an agent's interface is a TUI that owns the rectangle and
//! repaints it, so there is no stream of lines to split into a transcript and no place to put a
//! chat box beneath one. A pane is therefore a real terminal rather than a rendering of one
//! (`AMB-D-747`), and this module is the host half of it — opening a PTY, carrying its bytes both
//! ways, telling it how large the pane on screen is, and closing it.
//!
//! **Bytes travel whole.** What comes off a PTY is a byte stream with escape sequences in it, and a
//! read ends wherever the kernel happened to fill the buffer — through the middle of a sequence, or
//! of a multi-byte character. Only the emulator drawing the pane can put those back together, so a
//! chunk is carried to the webview base64-encoded and handed over exactly as it arrived. Decoding
//! here would corrupt the split ones and buy nothing.
//!
//! Two things are read out of the stream on the way past, and neither changes what is carried. One
//! is the four bytes a terminal is asked its cursor position with, and only on Windows, where they
//! were not written by the program at all — see `CursorQuery` below. The other is which private
//! modes the program has put the terminal into, which outlive the bytes that set them — see
//! `Modes`.
//!
//! **The session's name goes in as an environment variable**, and the whole of its value is that it
//! is inherited: an agent that runs `amenbo` from inside the terminal is several processes deep by
//! then, and what names its session has to survive that distance rather than be guessed at from the
//! outside.
//!
//! **A pane is also handed somewhere to be spoken to.** Beside the session's name goes a throwaway
//! directory, and what the agent says about its session — whose turn it is, a name for the pane — is
//! left there as one file per statement (`AMB-D-749`). This module watches that directory and carries
//! each statement on to the pane, then takes the directory away with the terminal: nothing said about a
//! session outlives the session. A run that ends without closing its terminals — a quit, a crash — takes
//! nothing away, so [`crate::pty::sweep`] clears what an earlier run left as this one comes up.
//!
//! **What is started, and with what around it, is [`crate::launch`]'s.** Which shell each operating
//! system has to be asked for, and what a terminal owes the program in it, live there — this module
//! is only the terminal itself.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};

use base64::Engine as _;
use portable_pty::{native_pty_system, ChildKiller, MasterPty, PtySize};
use tauri::{Emitter, Manager};

use amenbo_core::harness::Handle;
use amenbo_core::ops::automation_clean_room_view::View;

use crate::dto::{
    PtyAdoptDto, PtyChunkDto, PtyClosedDto, PtyReplayDto, PtySessionDto, SessionMadeDto,
    SessionSaidDto,
};
use crate::error::CmdError;
use crate::launch;

/// The event each chunk of a terminal's output arrives on. The payload is a `PtyChunkDto`, and it
/// goes to the one window drawing that session rather than to every window open: the other one has
/// no pane for it, and would be woken thousands of times for something it cannot draw. Which window
/// that is is the session's own ([`Pane::target`]), because the pane moves — the board draws the
/// terminal while the app is one window, the talk window once it has been split out.
const OUTPUT_EVENT: &str = "pty://output";

/// The event a terminal's end arrives on, once, when the program in it exits. The payload is a
/// [`PtyClosedDto`] — the session's id, and what it exited with. Nothing follows it — the session is
/// gone from the registry by the time it is emitted, so a write or a resize aimed at it is refused
/// rather than silently dropped.
const CLOSED_EVENT: &str = "pty://closed";

/// The variable a session's id is carried in, into the terminal and everything started inside it.
/// It is what tells a process several levels deep in a pane which pane it is in — the one thing no
/// amount of watching from outside can establish, folder and clock having been measured and separated
/// nothing (`AMB-T-3549`).
///
/// The name is core's ([`amenbo_core::session::SESSION_VAR`]) rather than one of ours: the surface
/// layer's verbs read it back out of the environment to decide whether they are inside a pane at all
/// (`AMB-D-749`), so a name spelled twice is a name that can drift into a vocabulary that refuses
/// everywhere.
const SESSION_ENV: &str = amenbo_core::session::SESSION_VAR;

/// The variable naming the throwaway directory this pane's statements are left in, set beside
/// [`SESSION_ENV`] on every terminal opened. Core's name, for the reason [`SESSION_ENV`] gives.
///
/// **A pane with no directory is a pane the surface layer refuses in**, loudly, which is the right
/// failure: an agent told "ok" for a statement dropped where nothing is watching would believe it had
/// spoken while the person's screen never changed.
const DIR_ENV: &str = amenbo_core::session::DIR_VAR;

/// The variable naming the **pane** a terminal is drawn in, set beside [`SESSION_ENV`] on every
/// terminal opened in one. Core's name, for the reason [`SESSION_ENV`] gives.
///
/// The two are not the same answer: [`SESSION_ENV`] is this terminal and goes with it, and a pane
/// outlives every terminal opened there. What is written down against a pane — its name, its way
/// back, and the row saying which pane a task was made from — is held against this one
/// (`AMB-D-897`).
const PANE_ENV: &str = amenbo_core::session::PANE_VAR;

/// The variable naming the step execution a terminal was opened for, set beside [`PANE_ENV`] on the
/// terminals an automation opens and on no other. Core's name, for the reason [`SESSION_ENV`] gives.
const STEP_ENV: &str = amenbo_core::session::STEP_VAR;

/// The variable carrying the way back into the conversation this pane is on, set beside
/// [`PANE_ENV`] where there is one. Core's name, for the reason [`SESSION_ENV`] gives.
const PANE_RESUME_ENV: &str = amenbo_core::session::PANE_RESUME_VAR;

/// The event each statement an agent makes about its session arrives on. The payload is a
/// `SessionSaidDto`, and like the output it goes to the talk window alone.
const SAID_EVENT: &str = "session://said";

/// The event saying the opening instruction was left in the pane's input box unsent. The payload is
/// the session's id as a string, and it is emitted once, at the end of the hand-over.
///
/// **Only [`crate::handover::Handover::LeftForTheReader`] is reported.** `Sent` has nothing to say —
/// the sentence went in and the pane is as it should be — and `Gone` has nobody to say it to: the
/// terminal ended, so there is no input box holding anything, no AI running in the pane to be
/// missing its premise, and no keypress a person could make that would change either. What is left
/// is the one ending a reader can act on, and what they act with is one Enter.
const UNSENT_EVENT: &str = "pty://unsent";

/// How often the drop box is looked in. A statement is a person-scale event — an agent says a handful
/// in a session — so this is slow enough to cost nothing and quick enough that a pane's label does not
/// visibly lag what the agent just said.
const LISTEN_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// How much of a terminal's output is carried in one chunk. Large enough that a full repaint of a
/// TUI crosses in a handful of events rather than hundreds, small enough that the first line of a
/// slow command does not wait for a buffer to fill.
const CHUNK: usize = 8 * 1024;

/// How much of a terminal's output is kept for a pane that adopts the session later.
///
/// A terminal's scrollback lives in the emulator, and the emulator goes with the webview it was
/// drawn in. Without a tail kept here, a session that changed windows would come up blank and stay
/// blank until the program inside it next wrote something — at a shell sitting on its prompt, that
/// is never. Several screens of a wide terminal fit in this; past it the oldest bytes are dropped
/// rather than the buffer growing without bound under a program that never stops writing.
const RECENT: usize = 256 * 1024;

/// The tail of what a terminal has written, cut into the runs it was written at.
///
/// **The size is kept with the bytes because it cannot be worked out from them.** Where a line
/// ended was decided when it was written, and an emulator told a different width folds it somewhere
/// else — which for a program that draws by moving the cursor about leaves parts of old frames
/// standing (`AMB-T-4514`). Reading the whole tail at the size the terminal happens to be at now
/// fixes the newest of it and leaves everything written before the last change folded wrong
/// (`AMB-T-4516`); read run by run, each at its own size, all of it is folded where it was written.
///
/// The cap is on the tail rather than on a run, so a terminal resized a hundred times keeps the
/// same quarter of a megabyte a terminal never resized does.
struct Recent {
    /// The runs, oldest first. A run ends where the size changed.
    runs: VecDeque<Run>,
    /// Bytes across every run, so the cap is a count rather than a walk.
    len: usize,
    /// The size in force, which whatever is written next belongs to.
    at: Size,
    /// The private modes the program has put the terminal into ([`Modes`]). They are kept beside the
    /// runs rather than in them because they have to outlive the cap: the bytes that set a mode are
    /// written once, at the start, and are the first thing to fall away.
    modes: Modes,
}

/// As much of the tail as was written at one size.
struct Run {
    at: Size,
    bytes: VecDeque<u8>,
}

/// A terminal's size in characters — width, then height.
type Size = (u16, u16);

/// The byte every escape sequence begins with.
const ESC: u8 = 0x1b;

/// The private mode a program sets to say that a paste will arrive wrapped in `ESC [ 2 0 0 ~` and
/// `ESC [ 2 0 1 ~`, rather than as the keys it is made of.
const BRACKETED_PASTE: u16 = 2004;

/// How long a mode sequence is let run before it is given up on. `ESC [ ? 1000;1002;1003;1006 h` is
/// longer than a program sends and far shorter than a chunk, so an `ESC` in the middle of a file
/// being printed costs a handful of bytes rather than a buffer that grows with the file.
const MODE_MAX: usize = 32;

/// Which private modes the terminal has been put into, and what the latest value of each is.
///
/// A private mode is turned on with `ESC [ ? <n> h` and off with `ESC [ ? <n> l` (DECSET / DECRST),
/// and a program asks for the ones it wants as it starts and then never again. Claude Code asks for
/// bracketed paste (`?2004`) and focus reporting (`?1004`) in its first hundred bytes. Those bytes
/// fall out of the tail as soon as the session has written [`RECENT`], and a pane built after that —
/// the project being switched, the terminal opened in its own window — reads a tail with no mention
/// of them and comes up with bracketed paste off. A multi-line paste then arrives as `L1\rL2\r…`,
/// which sends every line but the last (`AMB-T-4566`).
///
/// So the modes are read out of the stream as it goes past and held whole, and [`Pane::adopt`] puts
/// them in front of the tail. What the tail itself carries is read again after them, which is why
/// holding only the latest value is enough: a mode set inside the tail lands last either way.
struct Modes {
    /// The latest value of each mode, by number. Ordered, so the same session hands over the same
    /// bytes every time it is adopted.
    latest: BTreeMap<u16, bool>,
    /// A sequence that ran off the end of a chunk, waiting for the rest of it. A read ends wherever
    /// the kernel filled the buffer, so the `ESC` and the `h` can arrive in different chunks.
    partial: Vec<u8>,
}

impl Modes {
    fn new() -> Self {
        Self {
            latest: BTreeMap::new(),
            partial: Vec::new(),
        }
    }

    /// Take in a chunk, keeping the latest value of every mode it sets or resets.
    fn take_in(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.partial.is_empty() {
                if b == ESC {
                    self.partial.push(b);
                }
                continue;
            }
            match self.partial.len() {
                // `ESC [` opens every CSI sequence, and only the private ones carry a `?`:
                // `ESC [ > …` and `ESC [ = …` are asking something else entirely.
                1 if b == b'[' => self.partial.push(b),
                2 if b == b'?' => self.partial.push(b),
                n if (3..MODE_MAX).contains(&n) && (b.is_ascii_digit() || b == b';') => {
                    self.partial.push(b)
                }
                n if n >= 3 && (b == b'h' || b == b'l') => {
                    self.settle(b == b'h');
                    self.partial.clear();
                }
                // Anything else was not a mode sequence — `ESC [ ? 2004 $ p` asks what a mode is
                // rather than setting it, and a stray `ESC` is just a byte in a file.
                _ => {
                    self.partial.clear();
                    // The byte that ended this one may be the start of the next.
                    if b == ESC {
                        self.partial.push(b);
                    }
                }
            }
        }
    }

    /// Keep the modes named in the sequence just read. One sequence may name several, `;` apart.
    fn settle(&mut self, on: bool) {
        for param in self.partial[3..].split(|&b| b == b';') {
            if let Some(mode) = std::str::from_utf8(param).ok().and_then(|p| p.parse().ok()) {
                self.latest.insert(mode, on);
            }
        }
    }

    /// Whether the program has said it takes a bracketed paste, and has not said otherwise since.
    ///
    /// **A program that has not said it does not get one.** The brackets are an escape sequence, and
    /// a program that has not asked for them reads the `ESC` that opens `ESC [ 2 0 0 ~` as its own
    /// key: Cursor Agent, which is holding a trust question and has declared nothing while it does,
    /// takes that as cancel and ends (`AMB-T-5123`). The other three providers measured declare it
    /// while their own trust question is up, and Cursor declares it three quarters of a second after
    /// the question is answered (`AMB-T-5079`).
    fn takes_paste(&self) -> bool {
        self.latest.get(&BRACKETED_PASTE).copied().unwrap_or(false)
    }

    /// The sequences that put a terminal back into these modes, for a pane to read before the tail.
    fn bytes(&self) -> Vec<u8> {
        self.latest
            .iter()
            .flat_map(|(mode, on)| {
                format!("\x1b[?{mode}{}", if *on { 'h' } else { 'l' }).into_bytes()
            })
            .collect()
    }
}

impl Recent {
    fn new(at: Size) -> Self {
        Self {
            runs: VecDeque::new(),
            len: 0,
            at,
            modes: Modes::new(),
        }
    }

    /// Take in a chunk at the size in force, dropping the oldest bytes once the tail is over the cap.
    fn push(&mut self, bytes: &[u8]) {
        self.modes.take_in(bytes);
        match self.runs.back_mut() {
            Some(run) if run.at == self.at => run.bytes.extend(bytes),
            _ => self.runs.push_back(Run {
                at: self.at,
                bytes: bytes.iter().copied().collect(),
            }),
        }
        self.len += bytes.len();
        let mut over = self.len.saturating_sub(RECENT);
        // The oldest run goes first and whole runs fall away with it, which is what keeps a run's
        // size attached to bytes that are still there to be read at it.
        while over > 0 {
            let Some(front) = self.runs.front_mut() else { break };
            let dropped = over.min(front.bytes.len());
            front.bytes.drain(..dropped);
            self.len -= dropped;
            over -= dropped;
            if front.bytes.is_empty() {
                self.runs.pop_front();
            }
        }
    }

    /// Every byte kept, in the order it was written — for a reader with no size to honour.
    fn bytes(&self) -> Vec<u8> {
        self.runs
            .iter()
            .flat_map(|run| run.bytes.iter().copied())
            .collect()
    }
}

/// The terminal being asked where its cursor is, and the answer.
///
/// ConPTY asks this of the terminal as it starts, and **holds the program it was given until an
/// answer comes back** — with none, a `cmd /c echo` never reaches its own first line and the pane
/// stays empty forever (`AMB-T-3565`). Nothing on Unix asks it, so nothing there answers.
///
/// The answer's content does not matter and one is not being reported: conhost is synchronising with
/// a terminal that has not drawn anything yet, and the top-left corner is where that terminal's
/// cursor is.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
const CURSOR_ANSWER: &[u8] = b"\x1b[1;1R";

/// The terminals this process has open, by session id. Managed state, one for the whole app: a
/// terminal outlives any single command that touches it, and outlives the window it is drawn in.
#[derive(Default)]
pub struct Terminals(Mutex<HashMap<String, Terminal>>);

impl Terminals {
    /// How many sessions have a program running right now.
    ///
    /// Asked by the way out of the app (`crate::quit`), where the only thing worth knowing is
    /// whether there is anything to lose — a count is that, and it can be had without copying the
    /// registry the way [`pty_sessions`] does. A terminal kept after its program ended
    /// ([`Terminal::ended`]) has nothing left to lose, so it is not counted.
    pub fn open(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).values().filter(|t| !t.ended()).count()
    }

    /// The way into this session's keystrokes, or `None` once the terminal is gone.
    ///
    /// Taken out under the lock and used after it is let go: a write that does not return — a
    /// program that stopped reading, a pipe that filled — is then this session's alone, and the
    /// registry every other pane reaches through stays free.
    fn keys(&self, session: &str) -> Option<mpsc::Sender<Vec<u8>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(session).map(|t| t.keys.clone())
    }

    /// Whether a person may write into this session: refused for one that is gone, and for one nobody
    /// writes into ([`Terminal::read_only`]).
    fn writable(&self, session: &str) -> Result<(), CmdError> {
        match self.0.lock().unwrap_or_else(PoisonError::into_inner).get(session) {
            None => Err(gone(session)),
            Some(terminal) if terminal.read_only => Err(read_only(session)),
            Some(_) => Ok(()),
        }
    }

    /// The pane drawing this session, or `None` for one that is gone.
    fn pane(&self, session: &str) -> Option<Arc<Pane>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(session).map(|t| Arc::clone(&t.pane))
    }

    /// Hand these bytes to the session's writing thread, and answer whether it took them: `false` for
    /// a terminal that is gone, and for one whose thread has stopped writing.
    fn send(&self, session: &str, bytes: Vec<u8>) -> bool {
        self.keys(session).is_some_and(|keys| keys.send(bytes).is_ok())
    }

    /// **Note that this session's program has ended**, and answer whether it ended by itself.
    ///
    /// Whether the registry still held it says who ended it: [`pty_close`] and [`end_steps_of`] take
    /// the entry out before they kill, so an entry still here is a program that ended on its own. One
    /// nobody writes into stays, marked ended, for a pane to read what it wrote ([`Terminal::ended`]);
    /// any other is taken out.
    fn program_ended(&self, session: &str) -> bool {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match open.get_mut(session) {
            Some(terminal) if terminal.read_only => {
                // The keystrokes thread ends as its sender is dropped, and lets go of the master
                // with it; nothing is written into this terminal either way (`AMB-D-931`).
                terminal.master = None;
                terminal.keys = mpsc::channel().0;
                terminal.running = false;
                true
            }
            Some(_) => {
                open.remove(session);
                true
            }
            None => false,
        }
    }

    /// **Let a person write into this piped terminal** ([`PipedTerminal::typed_into`]): what is written
    /// goes to `keys` from here on.
    fn typed_into(&self, session: &str, keys: mpsc::Sender<Vec<u8>>) {
        if let Some(terminal) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get_mut(session) {
            terminal.keys = keys;
            terminal.read_only = false;
        }
    }

    /// **Note that this piped terminal's program has ended** ([`PipedTerminal::ended`]): nobody writes
    /// into it from here on, and it is kept, ended, as one nobody wrote into is
    /// ([`Terminals::program_ended`]).
    fn piped_ended(&self, session: &str) {
        if let Some(terminal) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get_mut(session) {
            terminal.read_only = true;
        }
        self.program_ended(session);
    }

    /// Take the terminals of this run's steps out of the registry, and hand back the ones whose program
    /// is still running for the caller to end ([`end_steps_of`]). One whose program has ended already
    /// ([`Terminal::ended`]) is only taken out: this is what it was kept until.
    fn take_steps_of(&self, run: i64) -> Vec<Terminal> {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let of_run: Vec<String> =
            open.iter().filter(|(_, one)| one.run == Some(run)).map(|(id, _)| id.clone()).collect();
        of_run.iter().filter_map(|id| open.remove(id)).filter(|one| !one.ended()).collect()
    }

    /// The screen of each of this run's agent steps whose program is running, by the step it carries
    /// out ([`step_screens_of`]).
    fn step_screens_of(&self, run: i64) -> Vec<(i64, String)> {
        let open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        open.values()
            .filter(|one| one.run == Some(run) && !one.ended())
            .filter_map(|one| Some((one.run_step?, one.pane.screen())))
            .collect()
    }

    /// The runs with a step's program running, each once ([`runs_with_steps`]).
    fn runs_running_steps(&self) -> Vec<i64> {
        let open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut runs: Vec<i64> = open.values().filter(|one| !one.ended()).filter_map(|one| one.run).collect();
        runs.sort_unstable();
        runs.dedup();
        runs
    }
}

/// How much of what has scrolled off the top is kept. None of it: what this is here to be read for is
/// the screen a person is looking at, and a line that has scrolled away is not on it. A step's
/// terminal is the one that keeps some ([`STEP_SCROLLBACK`]).
const SCROLLBACK: usize = 0;

/// How much of what has scrolled off the top a **step's** terminal keeps, in rows — read only where
/// the step fails its run ([`Drawn::kept`]). An agent prints its answer above the box it waits in,
/// and what it draws in that box next — the list of commands a typed `/exit` opens — pushes the
/// answer off the top: kept to the screen alone, the error the step fell on went with it. A row
/// costs 32 bytes a cell, so a terminal 120 wide holds about 1.2 MB more, which is why only a step's
/// terminal keeps any. [`automation_script::TAIL_BYTES`](amenbo_core::ops::automation_script::TAIL_BYTES)
/// is what is kept of it in the end.
const STEP_SCROLLBACK: usize = 300;

/// The screen a terminal's output draws — the characters standing in its cells, as the program in the
/// pane means them to look.
///
/// **It is kept beside [`Recent`] rather than instead of it, because the two are read for different
/// things.** A pane adopting the session is handed the bytes to draw for itself, and a screen cannot
/// be turned back into those. What is read here is the other question: what is on the screen now.
///
/// **Why the bytes would not answer that.** A TUI draws by moving the cursor about and writing its
/// own escape sequences between the characters it lays down, so a run of text plainly in the input
/// box is not a run of anything in the bytes — which is what left the hand-over's search for the
/// words needing a weaker test beside it (`crate::handover`). It also writes over what it drew
/// before, and the tail keeps every version.
///
/// It costs about 155 KB a pane and takes about 28 µs per chunk to feed; what it saves is the
/// hand-over's half-second look, which searched a quarter of a megabyte and now searches a screen
/// (`AMB-T-5076`).
///
/// **The emulator can panic on what a program writes, and a panic here is caught and the screen
/// started again.** vt100 0.16.2 unwrapped its way off the grid when a wide character folded on a
/// screen one row high, and on some cursor moves at other sizes. Left to run, that panic ends the
/// thread draining the terminal — the pane hears nothing more and never hears it close — and
/// poisons the lock, so the next resize takes the app down with it. A screen started again at the
/// size it was at loses what it held, and the next frame the program draws fills it back in.
struct Drawn {
    parser: vt100::Parser,
    /// The size the screen is at, held here because a parser that panicked cannot be asked.
    at: Size,
    /// How many rows that scrolled off the top are kept ([`SCROLLBACK`], [`STEP_SCROLLBACK`]).
    scrollback: usize,
    /// **What had been written the last time the program wiped the screen** ([`WIPES`]) — the rows
    /// that had scrolled off, then the screen ([`Drawn::written`]) — or `None` where it never has:
    /// what [`Drawn::kept`] reads beside what is written now.
    wiped: Option<String>,
    /// Whether anything has been written since the last wipe. Two wipes written one after the
    /// other — Claude Code clears the screen and what scrolled off it together — are one: the
    /// second finds only what the first left, and what the first found is what was wiped.
    drawn_since_wipe: bool,
    /// **What had been written each time a person started to type into a step's terminal that had
    /// gone quiet**, folded into one ([`fold_in`]) — or `None` where nobody has. Read by
    /// [`Drawn::kept`] in front of the rest.
    ///
    /// **Why a wipe is not enough.** An agent opens the list of commands a typed `/` starts by moving
    /// the cursor back up and writing over the rows it drew last — the answer the step fell on among
    /// them — and those rows neither scroll off the top nor are on the screen a wipe finds. What the
    /// person was reading when they started to type is what the program had finished drawing, and the
    /// error is on it.
    seen: Option<String>,
    /// Whether anything has been written since [`Drawn::seen`] was last taken.
    drawn_since_seen: bool,
}

/// How long a terminal has to have written nothing for a key pressed in it to be taken as a person
/// starting to type at what it had finished drawing ([`Pane::typed`]), in milliseconds. Shorter than
/// a person takes to read an answer and start typing; longer than a person takes between two keys of
/// one word, so one `/exit` is read once.
const SETTLED_MS: i64 = 1_000;

/// How many rows [`Drawn::seen`] holds at most, the newest kept.
const SEEN_ROWS: usize = 2 * STEP_SCROLLBACK;

/// **`after` with what `before` held and `after` no longer does put back where it stood.** Both are
/// what a screen had written at two moments, one row per line ([`Drawn::written`]). The rows they
/// begin with alike are written once; the rows only `before` had left — the ones written over since
/// — come next, less any that `after` still shows below; then the rest of `after`. Rows `before` had
/// above the first row of `after` are what scrolled off past what is kept, and stay in front.
fn fold_in(before: &str, after: &str) -> String {
    let before: Vec<&str> = before.lines().collect();
    let after: Vec<&str> = after.lines().collect();
    let Some(first) = after.first() else {
        return before.join("\n");
    };
    let alike = |from: usize| before[from..].iter().zip(&after).take_while(|(a, b)| a == b).count();
    let (from, same) = (0..before.len())
        .filter(|&at| before[at] == *first)
        .map(|at| (at, alike(at)))
        .max_by_key(|&(at, same)| (same, std::cmp::Reverse(at)))
        .unwrap_or((before.len(), 0));
    let below: std::collections::HashSet<&str> = after[same..].iter().map(|row| row.trim()).collect();
    let gone = before[from + same..].iter().filter(|row| !row.trim().is_empty() && !below.contains(row.trim()));
    let rows: Vec<&str> = before[..from + same].iter().chain(gone).chain(&after[same..]).copied().collect();
    rows.join("\n")
}

/// **What a program writes to wipe the screen it drew**: clearing the screen or what has scrolled off
/// it, resetting the terminal, or leaving the alternate screen. An agent's TUI writes one of these as
/// it ends, and what is left on the screen after is only what it printed on the way out — Claude Code
/// leaves the two lines that say how to resume, and the error the step fell on is gone with the rest.
const WIPES: [&[u8]; 6] = [b"\x1b[2J", b"\x1b[3J", b"\x1bc", b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l"];

/// Where the first of [`WIPES`] in `bytes` begins, with its length.
fn first_wipe(bytes: &[u8]) -> Option<(usize, usize)> {
    if !bytes.contains(&0x1b) {
        return None;
    }
    WIPES
        .iter()
        .filter_map(|wipe| bytes.windows(wipe.len()).position(|at| at == *wipe).map(|at| (at, wipe.len())))
        .min()
}

impl Drawn {
    fn new(at: Size, scrollback: usize) -> Self {
        Self {
            parser: parser(at, scrollback),
            at,
            scrollback,
            wiped: None,
            drawn_since_wipe: false,
            seen: None,
            drawn_since_seen: false,
        }
    }

    /// Take in a chunk, the same bytes [`Recent::push`] is given. Where the chunk wipes the screen
    /// ([`WIPES`]), what had been written just before is kept first ([`Drawn::wiped`]) — unless the
    /// screen held nothing, or nothing was written since the wipe before: the second of two wipes
    /// written one after the other.
    fn push(&mut self, mut bytes: &[u8]) {
        while let Some((at, len)) = first_wipe(bytes) {
            self.process(&bytes[..at]);
            if self.drawn_since_wipe && !self.contents().trim().is_empty() {
                self.wiped = Some(self.written());
            }
            self.process(&bytes[at..at + len]);
            self.drawn_since_wipe = false;
            bytes = &bytes[at + len..];
        }
        self.process(bytes);
    }

    fn process(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.drawn_since_wipe = true;
        self.drawn_since_seen = true;
        if catch_unwind(AssertUnwindSafe(|| self.parser.process(bytes))).is_err() {
            self.parser = parser(self.at, self.scrollback);
        }
    }

    /// Say what size the terminal is now. The screen is that many cells, so unlike the tail there is
    /// nothing here that belongs to an older size: what was drawn at the last one is refolded.
    fn resized(&mut self, at: Size) {
        self.at = at;
        let (cols, rows) = held(at);
        let resize = || self.parser.screen_mut().set_size(rows, cols);
        if catch_unwind(AssertUnwindSafe(resize)).is_err() {
            self.parser = parser(at, self.scrollback);
        }
    }

    /// The screen as text, one row per line.
    fn contents(&self) -> String {
        self.parser.screen().contents()
    }

    /// **Everything still written**: the rows that scrolled off the top, oldest first, then the
    /// screen — one row per line, with the blank rows at the bottom left off. The emulator shows the
    /// rows that scrolled off a screenful at a time, so they are read by moving its view up through
    /// them and back to the screen.
    fn written(&mut self) -> String {
        let read = || {
            let screen = self.parser.screen_mut();
            let (rows, cols) = screen.size();
            let (rows, cols) = (usize::from(rows.get()), cols.get());
            let mut lines: Vec<String> = Vec::new();
            let mut up = screen.scrollback_len();
            while up > 0 {
                screen.set_scrollback(up);
                lines.extend(screen.rows(0, cols).take(up.min(rows)));
                up = up.saturating_sub(rows);
            }
            screen.set_scrollback(0);
            lines.extend(screen.rows(0, cols));
            let text = lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n");
            text.trim_end().to_owned()
        };
        match catch_unwind(AssertUnwindSafe(read)) {
            Ok(text) => text,
            Err(_) => {
                self.parser = parser(self.at, self.scrollback);
                String::new()
            }
        }
    }

    /// **A person has started to type at what the program had finished drawing**: what is written
    /// now is folded into [`Drawn::seen`]. Only a step's terminal keeps it — the one whose screen is
    /// read once its program has ended ([`STEP_SCROLLBACK`]) — and only where something was written
    /// since the last time.
    fn typed(&mut self) {
        if self.scrollback == 0 || !self.drawn_since_seen {
            return;
        }
        self.drawn_since_seen = false;
        let now = self.written();
        let folded = match &self.seen {
            Some(before) => fold_in(before, &now),
            None => now,
        };
        let rows: Vec<&str> = folded.lines().collect();
        self.seen = Some(rows[rows.len().saturating_sub(SEEN_ROWS)..].join("\n"));
    }

    /// **What the screen has shown lately, as a step that failed its run is kept by**
    /// (`crate::automation::keep_failed_screen`): what is written now ([`Drawn::written`]), with —
    /// where the program last wiped more than is written now — what it wiped in front of it.
    ///
    /// **A wipe that drew as much again is a redraw, and the screen before it is not read.** A TUI
    /// whose frame is taller than the terminal clears it and draws the whole frame afresh on every
    /// change, and the screen it cleared is only an older copy of what is on it now. A program that
    /// wipes its screen as it ends leaves less than it wiped, and what it wiped is what it last showed.
    ///
    /// **What a person was reading as they started to type goes in front of all of it**
    /// ([`Drawn::seen`]), folded in so the rows both hold are written once ([`fold_in`]).
    fn kept(&mut self) -> String {
        let now = self.written();
        let now = match &self.wiped {
            Some(before) if lines_written(before) > lines_written(&now) => {
                format!("{}\n{}", before.trim_end(), now)
            }
            _ => now,
        };
        match &self.seen {
            Some(seen) => fold_in(seen, &now),
            None => now,
        }
    }
}

/// How many rows of a screen have something written on them.
fn lines_written(screen: &str) -> usize {
    screen.lines().filter(|line| !line.trim().is_empty()).count()
}

/// An empty screen of that size.
fn parser(at: Size, scrollback: usize) -> vt100::Parser {
    let (cols, rows) = held(at);
    vt100::Parser::new(rows, cols, scrollback)
}

/// A size with no zero in it, width then height, as the emulator takes one. A terminal of no width
/// has no cells to draw in, but a pane measured before the window has laid out still says zero. The
/// size the pane is really at arrives on the next [`Pane::resized`], so one cell is enough to stand
/// in until then.
fn held(at: Size) -> (NonZeroU16, NonZeroU16) {
    let one = |n| NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN);
    (one(at.0), one(at.1))
}

/// Where a session's output is going, and what it has said lately.
///
/// Both are held apart from [`Terminal`] because the thread draining the terminal reaches for them
/// on every chunk, and the registry's lock is the one thing that thread must not take that often:
/// `pty_write` is a key press, and a key press waiting behind a `cat` of a large file is the pane
/// going numb under the user's hands.
struct Pane {
    /// The label of the window drawing this session. It moves when the pane does, and the chunks
    /// follow it — which is what lets a terminal change windows without being restarted.
    target: Mutex<String>,
    /// The tail of what the terminal has written, for whatever pane draws it next ([`Recent`],
    /// capped at [`RECENT`]).
    recent: Mutex<Recent>,
    /// The screen that same output draws ([`Drawn`]) — what the hand-over reads the words it pasted
    /// off. Its own lock, so the chunk-by-chunk feeding of it is not behind the one a pane adopting
    /// the session takes.
    drawn: Mutex<Drawn>,
    /// Whether the agent in this pane has read Amenbo's canon — whether it ran `amenbo agent` here
    /// (`AMB-D-805`).
    ///
    /// **This is the state, and the drop box is not.** The fact arrives as one statement passing
    /// through, and the file it arrived in is swept on age by whichever Amenbo comes up next
    /// ([`sweep`]) — so a pane that had gone a day without a word would read as never briefed, and be
    /// handed the sentence a second time. What the box carries is only ever read forwards; once it is
    /// read it is held here, where nothing else can take it away.
    ///
    /// **Nothing this process does raises it.** A newline sent because the screen looked right is a
    /// guess, and a guess is what this exists to stop standing in for the fact.
    briefed: AtomicBool,
    /// The opening sentence sitting in this pane's input box, unsent — kept for the one press that
    /// can send it (`AMB-D-805`).
    ///
    /// It is put here when the hand-over runs out of patience and taken when it goes, so it goes
    /// once however many times a person presses Enter. `None` is a pane with nothing owed: one whose
    /// sentence rode in on the command line, one the hand-over got through to, or one already sent.
    unsent: Mutex<Option<String>>,
    /// Whether the opening sentence is still being handed over — true from the moment that thread
    /// starts until it is done with the pane.
    ///
    /// **Two things must never be writing into one input box.** The rename waits this out rather
    /// than racing it: both of them paste into a screen that has stood still, so both could pick the
    /// same still screen, and what a person would then press Enter on is one line made of two
    /// (`AMB-D-872`).
    opening: AtomicBool,
    /// The name this pane's provider is still to be told, and whether a thread is carrying one
    /// ([`Renaming`]).
    renaming: Mutex<Renaming>,
    /// The last name the session in this pane gave itself, or `None` where it has not named itself.
    ///
    /// **Kept for the reason [`Pane::briefed`] is kept.** A statement goes past on its way to the
    /// window, and the window is listening only while the pane is on the screen — a pane on another
    /// project, or on another page of this one, has no listener at all, and `emit_to` answers `Ok`
    /// either way. The drop box is read forwards and never again, so a name said while nobody was
    /// drawing the pane was a name nobody could ever read (`AMB-T-5196`: three of nine live panes had
    /// lost theirs). Held here, it is there for whichever pane draws the session next.
    named: Mutex<Option<String>>,
    /// The records filed from this pane, in the order they were filed, each one once.
    ///
    /// Held for the reason `named` is, and held whole rather than counted: the band under the pane
    /// draws the number and the list behind it opens each record (`app/src/shell/PaneMade.tsx`). One
    /// record is one entry however many times it arrives, which is the footing a count of commands
    /// that ran stands on (`AMB-D-897`).
    made: Mutex<Vec<SessionMadeDto>>,
    /// When the terminal last wrote something the pane draws, in milliseconds since the epoch — `0`
    /// until it has written anything.
    ///
    /// **Measured, not said.** It moves on the bytes [`drain`] actually read, so whether a step has
    /// gone quiet stands on what the terminal did rather than on what the agent in it reports
    /// (`AMB-D-862`). A chunk that was nothing but a cursor-position query is not output — conhost
    /// asking, not the program writing — and does not move it. It is held here rather than written
    /// anywhere per chunk: a reader asks for it ([`pty_sessions`]) when it wants it.
    last_output: AtomicI64,
}

/// A pane's rename, as the thread carrying it and the name it is to carry next.
///
/// **The newest name wins and there is one thread.** A rename waits for the pane to stand still,
/// which can be the length of an agent's answer — long enough for a person to rename the pane again,
/// and two threads pasting into one box would put both names in it. So a second naming replaces what
/// the thread is to carry rather than starting one of its own, and the thread reads this again every
/// time it finishes one (`AMB-D-872`).
#[derive(Default)]
struct Renaming {
    /// The name not yet carried into the pane, or `None` when the provider has been told the latest
    /// one.
    owed: Option<String>,
    /// Whether a thread is on it. It stays true across the wait, which is what a second naming
    /// checks to know it has nothing to start.
    running: bool,
}

impl Pane {
    fn new(target: &str, at: Size) -> Self {
        Self::keeping(target, at, SCROLLBACK)
    }

    /// A step's pane, whose screen keeps what scrolls off its top ([`STEP_SCROLLBACK`]).
    fn of_step(target: &str, at: Size) -> Self {
        Self::keeping(target, at, STEP_SCROLLBACK)
    }

    fn keeping(target: &str, at: Size, scrollback: usize) -> Self {
        Self {
            target: Mutex::new(target.to_owned()),
            recent: Mutex::new(Recent::new(at)),
            drawn: Mutex::new(Drawn::new(at, scrollback)),
            briefed: AtomicBool::new(false),
            unsent: Mutex::new(None),
            opening: AtomicBool::new(false),
            renaming: Mutex::new(Renaming::default()),
            named: Mutex::new(None),
            made: Mutex::new(Vec::new()),
            last_output: AtomicI64::new(0),
        }
    }

    /// When the terminal last wrote something the pane draws ([`Pane::last_output`]), or `None` when
    /// it has written nothing yet.
    fn last_output(&self) -> Option<i64> {
        Some(self.last_output.load(Ordering::Relaxed)).filter(|&at| at != 0)
    }

    /// Take in one statement on its way to the window.
    ///
    /// **All three are kept, and the window is told as well.** What the window does with a statement
    /// is drawn on the screen and dies with it, and the screen is not always there to be drawn on:
    /// the pane may be on a page nobody is looking at. So each verb leaves behind the part of itself
    /// a pane coming up later would need — the canon was read, this is the pane's name, these are the
    /// records filed here — and [`Pane::adopt`] hands all of it over.
    fn take_in(&self, said: &amenbo_core::session::Said) {
        use amenbo_core::session::Statement;
        match &said.statement {
            Statement::Briefed => self.briefed.store(true, Ordering::Relaxed),
            Statement::Name(name) => {
                *self.named.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.clone());
            }
            Statement::Made { side, id } => {
                let one = SessionMadeDto { kind: side.word(), id: *id };
                let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
                if !made.iter().any(|held| held.kind == one.kind && held.id == one.id) {
                    made.push(one);
                }
            }
        }
    }

    /// Whether the agent in this pane has the canon.
    ///
    /// Ordering is relaxed because there is nothing beside it to be ordered against: one bit, written
    /// once by the thread watching the drop box and read by the hand-over — which is looking every
    /// half-second and owes nothing to being told on the exact pass it happened.
    fn briefed(&self) -> bool {
        self.briefed.load(Ordering::Relaxed)
    }

    /// The sentence has been left in this pane's input box for a person to send.
    fn leave(&self, instruction: String) {
        *self.unsent.lock().unwrap_or_else(PoisonError::into_inner) = Some(instruction);
    }

    /// Take the sentence that was left, if one still is. **Taken rather than read**, so the pane has
    /// nothing owed the moment it goes out and a second press finds nothing to send.
    fn take_unsent(&self) -> Option<String> {
        self.unsent.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// Whether the opening sentence is still on its way into this pane — either a thread is handing
    /// it over, or it is sitting in the input box waiting for a person's Enter.
    fn opening(&self) -> bool {
        self.opening.load(Ordering::Relaxed)
            || self.unsent.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// Say whether the opening sentence is in flight. Set before the thread starts and cleared when
    /// it is done, so the rename never sees a gap that is not one.
    fn handing_over(&self, yes: bool) {
        self.opening.store(yes, Ordering::Relaxed);
    }

    /// This pane's provider is to be told it is called `line`. Answers whether a thread has to be
    /// started — false where one is already carrying names into this pane and will pick this up.
    fn rename_to(&self, line: String) -> bool {
        let mut renaming = self.renaming.lock().unwrap_or_else(PoisonError::into_inner);
        renaming.owed = Some(line);
        if renaming.running {
            return false;
        }
        renaming.running = true;
        true
    }

    /// The next name to carry, or `None` — which also puts the thread down, under the one lock, so a
    /// naming arriving in that moment either replaces the name or starts a thread and never neither.
    fn next_rename(&self) -> Option<String> {
        let mut renaming = self.renaming.lock().unwrap_or_else(PoisonError::into_inner);
        let next = renaming.owed.take();
        if next.is_none() {
            renaming.running = false;
        }
        next
    }

    /// Whether a newer name is already waiting for this pane.
    ///
    /// **It is what puts the name being carried down.** Only the newest name matters — the row above
    /// the pane is already showing it, and the provider's list is a copy of what the row says
    /// (`AMB-D-872`) — so a carry that can take ten minutes must not spend them on a name that has
    /// been superseded and then type it in. [`next_rename`](Pane::next_rename) is what picks the
    /// newer one up.
    fn rename_owed(&self) -> bool {
        self.renaming.lock().unwrap_or_else(PoisonError::into_inner).owed.is_some()
    }

    /// No more names will be carried into this pane — the terminal went, or the pane never came free
    /// of its opening sentence.
    fn rename_over(&self) {
        let mut renaming = self.renaming.lock().unwrap_or_else(PoisonError::into_inner);
        renaming.owed = None;
        renaming.running = false;
    }

    /// The window the chunks are going to right now.
    fn target(&self) -> String {
        self.target.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Send what follows to this window instead.
    fn point_at(&self, label: &str) {
        *self.target.lock().unwrap_or_else(PoisonError::into_inner) = label.to_owned();
    }

    /// Add a chunk to the tail, dropping the oldest bytes once it is over the cap, and answer where
    /// it is to be drawn.
    ///
    /// Keeping and routing are one step because [`Pane::adopt`] is the other half of it. A pane
    /// arriving between the two would be handed the chunk in what it is given to draw *and* sent it
    /// as an event, and would draw it twice; taking the same two locks in the same order in both
    /// places is what leaves the chunk on exactly one side of the handover.
    ///
    /// It is also the moment the terminal is taken to have written something ([`Pane::last_output`]).
    fn keep(&self, bytes: &[u8]) -> String {
        self.last_output.store(since_epoch_ms(), Ordering::Relaxed);
        self.drawn.lock().unwrap_or_else(PoisonError::into_inner).push(bytes);
        self.recent.lock().unwrap_or_else(PoisonError::into_inner).push(bytes);
        self.target()
    }

    /// Say what size the terminal is now, so what it writes from here is kept apart from what it
    /// wrote before.
    ///
    /// Said only where the terminal took the size ([`pty_resize`]): a resize that failed left the
    /// program writing to the width it already had, and a run opened for a size nothing is being
    /// written at would hand the next pane a fold that never happened.
    fn resized(&self, at: Size) {
        self.drawn.lock().unwrap_or_else(PoisonError::into_inner).resized(at);
        self.recent.lock().unwrap_or_else(PoisonError::into_inner).at = at;
    }

    /// The pane as it stands, for a reader that is not a pane ([`crate::handover::Look`]).
    ///
    /// The hand-over ([`crate::handover`]) is that reader, and it asks three things of one moment:
    /// the screen, where it looks for the words it pasted; the tail, whose standing still is what
    /// says the program has finished drawing; and whether the program takes a bracketed paste at
    /// all. The first two come away as copies rather than as windows onto the buffers, so neither
    /// lock is held while they are searched.
    ///
    /// **The third is read off the modes and not off the tail.** A program declares bracketed paste
    /// once, as it starts, and those bytes are the first to fall out of the tail — a pane that looked
    /// there would find nothing and read a program that has been taking pastes for an hour as one
    /// that takes none ([`Modes`]).
    fn look(&self) -> crate::handover::Look {
        let recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        let (tail, takes_paste) = (recent.bytes(), recent.modes.takes_paste());
        drop(recent);
        crate::handover::Look {
            tail,
            takes_paste,
            drawn: self.drawn.lock().unwrap_or_else(PoisonError::into_inner).contents(),
        }
    }

    /// **A person pressed a key in this pane** ([`pty_write`]). Where the terminal had gone quiet
    /// first ([`SETTLED_MS`]), what it had drawn is what they were reading, and the screen holds on to
    /// it ([`Drawn::typed`]).
    fn typed(&self) {
        let quiet = self.last_output().is_some_and(|at| since_epoch_ms() - at >= SETTLED_MS);
        if quiet {
            self.drawn.lock().unwrap_or_else(PoisonError::into_inner).typed();
        }
    }

    /// **What the screen has shown lately**, one row per line ([`Drawn::kept`]) — what a step's
    /// terminal is kept by where its step failed its run (`crate::automation::keep_failed_screen`). It
    /// is the screen and not the tail because an agent draws by moving the cursor about: what it last
    /// showed is on the screen, and the tail holds every frame it drew on the way there. A step's
    /// terminal puts the rows that scrolled off the top ([`STEP_SCROLLBACK`]) in front of the screen,
    /// and where the program wiped the screen as it ended, what it wiped comes first. Where a person
    /// started typing at what it had finished drawing, what they were reading is kept with it, rows
    /// the program wrote over since included ([`Drawn::seen`]).
    fn screen(&self) -> String {
        self.drawn.lock().unwrap_or_else(PoisonError::into_inner).kept()
    }

    /// Send what follows to this window, and answer with the tail as it stood at that moment — in
    /// the runs it was written in, each carrying the size it belongs to ([`Recent`]) — with the
    /// modes the terminal is in ([`Modes`]) in front of all of it.
    ///
    /// **The modes come first because the tail is not enough on its own.** A program asks for
    /// bracketed paste once, as it starts, and a session that has written a quarter of a megabyte
    /// since has nothing left saying so; a pane that read only the tail would come up with it off
    /// (`AMB-T-4566`). They are handed over at the size the tail begins at: they belong to no size
    /// of their own, and a run carrying none would be read at whatever the pane happens to measure.
    ///
    /// After an overflow the tail begins wherever the cap fell, which can be part-way through an
    /// escape sequence — so a pane adopting a long-running session can open with a few characters
    /// of noise at the very top. The alternative is holding every byte a terminal ever wrote.
    ///
    /// **The screen is not the whole of what a pane is owed.** The name the session gave itself and
    /// the records filed from it went past while nobody may have been drawing the pane, and the drop
    /// box they came in is read forwards only — so they ride out here beside the bytes, which is the
    /// one moment a pane asks the session what it missed (`AMB-T-5196`).
    fn adopt(&self, label: &str) -> PtyAdoptDto {
        let recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        self.point_at(label);
        let encode = |bytes: Vec<u8>| base64::engine::general_purpose::STANDARD.encode(bytes);
        let modes = recent.modes.bytes();
        let mut replay = Vec::with_capacity(recent.runs.len() + 1);
        // A terminal that has written nothing has no modes either, so there is nothing to put in
        // front of and nothing to put there.
        if let Some(first) = recent.runs.front().filter(|_| !modes.is_empty()) {
            replay.push(PtyReplayDto {
                cols: first.at.0,
                rows: first.at.1,
                base64: encode(modes),
            });
        }
        replay.extend(recent.runs.iter().map(|run| PtyReplayDto {
            cols: run.at.0,
            rows: run.at.1,
            base64: encode(run.bytes.iter().copied().collect::<Vec<u8>>()),
        }));
        drop(recent);
        PtyAdoptDto {
            replay,
            name: self.named.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            made: self.made.lock().unwrap_or_else(PoisonError::into_inner).clone(),
        }
    }
}

/// One open pseudo-terminal — the three handles onto it that outlive the call that opened it.
///
/// The reader is not among them. It belongs to the thread that drains it and is never reached for
/// again, which is what lets that thread run without contending for the registry's lock on every
/// chunk it reads.
pub struct Terminal {
    /// The folder this terminal was opened in, as the filesystem spells it. It is kept because it is
    /// also the fence [`crate::fileproto`] reads a file inside — so what the person can see in the
    /// pane and what they can be shown the contents of are one answer, settled when the pane opened
    /// and not re-derived per request. A terminal opened without one can be read nothing at all.
    folder: Option<PathBuf>,
    /// The id the agent in it was started as — a catalog row or one of this device's registrations —
    /// or `None` for a plain prompt. Kept for the reason `folder` is: it was settled when the
    /// terminal started, and a pane that adopts this session has no other way to learn what is
    /// running in it ([`crate::dto::PtySessionDto`]).
    agent: Option<String>,
    /// The place of the arrangement this terminal was opened in, or `None` for one opened without
    /// any. A frame's id is its own across arrangements (`AMB-D-897`), so a face putting its panes
    /// back finds each session's place by it rather than guessing from the folder
    /// ([`crate::dto::PtySessionDto`]).
    frame: Option<String>,
    /// The master side, kept for one purpose: telling the terminal how large the pane is. Let go of
    /// once the program has ended ([`Terminal::ended`]), with the pty it holds. `None` from the start
    /// for a program that was not started on a pty, whose output is only drawn here ([`open_piped`]).
    master: Option<Box<dyn MasterPty + Send>>,
    /// The keystrokes side: what is sent here is written to the master, in order, by a thread that
    /// belongs to this session alone ([`write_keys`]). Writing to the master is what a key press is.
    keys: mpsc::Sender<Vec<u8>>,
    /// The way to end the program, kept apart from the child itself: the child belongs to the thread
    /// draining the terminal, which waits on it and must not be reached for from anywhere else.
    ///
    /// It exists because nothing else can end a terminal. A pane going away never does — that is a
    /// pane moving, and the session outlives it (`AMB-D-753`) — so without this the only way out is
    /// the program deciding to stop, which is exactly what a runaway does not do.
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// Which window is drawing this session, and what it has written lately. Shared with the thread
    /// draining it, and the one part of a terminal a pane may move.
    pane: Arc<Pane>,
    /// When the terminal was started (RFC3339 UTC). It stays in the registry and is never handed to a
    /// pane: the one thing it settles is the order [`pty_sessions`] answers in, and a pane is drawn
    /// and thrown away as the session moves windows, so it could not keep it anyway.
    started_at: String,
    /// The automation run this terminal carries a step of, or `None` for every other terminal. It is
    /// what the next step of the same run ends it by ([`open_step`]).
    run: Option<i64>,
    /// The step execution an agent's terminal carries out ([`open_step`]), or `None` for every other
    /// terminal, a script's among them. It is what the screen is kept on where the step failed its
    /// run ([`step_screens_of`]).
    run_step: Option<i64>,
    /// Whether nobody may write into it — a script step's terminal ([`open_script`]), or a clean-room
    /// step's ([`open_piped`]) that does not wait for a person. Its program was handed everything it is
    /// given before it started, so nothing typed, pasted or handed over goes in (`AMB-D-931`). A
    /// clean-room step's that does wait for one is written into until its program ends
    /// ([`PipedTerminal::typed_into`]).
    read_only: bool,
    /// Whether its program is still running. Cleared as it ends ([`Terminals::program_ended`]).
    running: bool,
}

impl Terminal {
    /// Whether its program has ended. Only a terminal nobody writes into is kept once it has: what it
    /// wrote is the whole of what a reader has to go on when its step failed, so it stays for a pane to
    /// take up ([`pty_attach`]) until the run's next step replaces it ([`end_steps_of`]), the pane is
    /// closed ([`pty_close`]) or the app ends. Any other terminal leaves the registry as its program
    /// ends.
    ///
    /// What is kept is the pane alone: the pty is let go of as the program ends
    /// ([`Terminals::program_ended`]), so a terminal kept for every run whose last step was a script
    /// does not hold a pty each.
    fn ended(&self) -> bool {
        !self.running
    }
}

/// A session id: sixteen bytes of the operating system's randomness, in hex.
///
/// Random rather than counted because it leaves this process. A counter starts again at one every
/// launch, so a write carrying `session=1` could have come from this run or from the one before it,
/// and the pairing it exists to make would be wrong exactly when the app was restarted.
fn new_session() -> String {
    random_hex(16)
}

/// That many bytes of OS randomness, written as lower-case hex — the shape both a session id and the
/// name of a pasted file want, and the only one that is safe to put in a path without asking what is
/// in it.
///
/// Reached from outside this module by the one other thing here that draws a word nobody else can
/// guess: the token the askpass door is opened with (`crate::folder_git_askpass`).
pub(crate) fn random_hex(bytes: usize) -> String {
    let mut drawn = vec![0u8; bytes];
    getrandom::fill(&mut drawn).expect("failed to draw OS randomness");
    drawn.iter().fold(String::with_capacity(bytes * 2), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Now, in milliseconds since the epoch — the floor a pane's own session is picked above
/// (`crate::agent_sessions`). A clock this cannot read is zero, which takes the newest session in
/// the folder rather than none.
fn since_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0))
}

/// How long a program started on a handle has to last before the handle is believed.
///
/// A provider handed a session id it cannot use says so and exits, which takes well under a second;
/// one that came up stays up for as long as somebody is talking to it. Five seconds sits past the
/// first and nowhere near the second.
const BELIEVED_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// Watch for the session this pane opened to appear in its provider's own list, and write the
/// handle down on the frame's row (`AMB-D-869`).
///
/// **On a thread, because the pane is not waiting for it.** What is being watched for is a provider
/// writing its first record, which is quick but is not instant, and a pane that waited would be a
/// window holding still while a terminal opened. Nothing on the screen depends on the answer: what
/// it buys is the way back into this pane the next time the app comes up.
fn read_back(
    app: tauri::AppHandle,
    command: &'static str,
    ask: amenbo_core::agent_sessions::Ask,
    frame: String,
    folder: String,
    since: i64,
) {
    std::thread::spawn(move || {
        let face = app.state::<crate::frames::TalkFace>();
        let taken = face.resume_hints();
        let found =
            crate::agent_sessions::appeared(command, &ask, std::path::Path::new(&folder), since, &taken);
        match found {
            Some(handle) => face.resumed_from(&frame, handle),
            // Nothing appeared before the wait ran out. The pane is running either way; what is lost
            // is the way back into it, and next run opens a fresh session there.
            None => log::warn!("no session appeared for frame {frame} in {folder}"),
        }
    });
}

/// Turn a failure of the terminal itself into the refusal the webview is given. There is nothing
/// for a reader to do about most of them, so what they say is what the operating system said —
/// whichever of the two shapes it arrives in, the pty layer's or the file descriptor's.
fn failed(e: impl std::fmt::Display) -> CmdError {
    let reason = e.to_string();
    CmdError::coded(
        "pty_failed",
        format!("The terminal could not be started: {reason}"),
        serde_json::json!({ "reason": reason }),
    )
}

/// How a webview's agent id is started ([`Started`]), or the refusal for an id nothing answers to.
///
/// The lookup is what keeps the pane's command line out of the webview's hands: an id that names
/// neither a catalog row nor one of this device's registrations is turned away here rather than
/// handed to a shell. It is refused under `crate::wake`'s code, because what it names is that rule
/// and not this door — the same id is turned away the same way where a folder's answer is written
/// down.
///
/// **The two kinds take the instruction by different routes, and deliberately so** (`AMB-D-794`):
///
/// | | what the shell is handed | what is owed afterwards |
/// |---|---|---|
/// | a catalog row | the program, with the instruction as its opening prompt | nothing |
/// | a registered row | the line as the reader wrote it | the instruction, handed over in two stages |
///
/// What the instruction is, either way, is [`amenbo_core::agents::pane_instruction`]: the sentence a
/// session in a folder gets, and after it what is said only to a pane.
///
/// A registered line is not taken apart and not rebuilt. Amenbo does not know where in
/// `claude --model opus` an opening instruction would go — before the flags, after them, behind a
/// flag of its own — so it does not guess: the line is started as it stands and the sentence follows
/// it into the pane (`AMB-D-793`).
fn started_as(
    agent: &str,
    pane_model: Option<&str>,
    handle: Option<Handle<'_>>,
    say: Option<&str>,
) -> Result<Started, CmdError> {
    let cmd = amenbo_core::config::Paths::command_name();
    let config = amenbo_core::config::Paths::resolve()
        .map(|paths| amenbo_core::config::Config::load(&paths.config_file))
        .unwrap_or_default();
    if let Some(launch) = amenbo_core::wake::started_as(agent) {
        // The pane's own model where it has one, and the agent's where it has not. Which of the two
        // is right is the caller's question and is answered before this is called (`AMB-T-4698`);
        // what is here is the fallback, so a pane that has never been put on anything still comes up
        // on what was last chosen for its provider (`AMB-D-865`).
        let model = pane_model
            .map(str::to_owned)
            .or_else(|| config.model_for(agent).map(|one| one.id.clone()));
        return Ok(opening_line(launch, model, handle, say));
    }
    if let Some(own) = config.custom_agent(agent) {
        return Ok(Started {
            line: own.line.clone(),
            hand_over: Some(amenbo_core::agents::pane_instruction(cmd)),
            model: None,
        });
    }
    Err(CmdError::coded(
        "wake_unknown_agent",
        "That is not an agent Amenbo knows how to start.",
        serde_json::json!({ "agent": agent }),
    ))
}

/// How one catalogued agent is started: the program, with the launch instruction handed to it as its
/// opening prompt (`AMB-T-3596`) — so a row out of the catalog is owed nothing afterwards.
///
/// **A pane coming back into a conversation is handed no prompt**, having been said its first
/// sentence the run before ([`amenbo_core::harness::opening`], `AMB-T-4663`): the line carries the
/// handle, and after that only what the provider would not bring back on its own. **The model is
/// one of the things it would**: of the rows that come back, Gemini is the only one told which
/// model, the rest coming back on the model the conversation was being had on — where a name put
/// here overrides what the person chose rather than agreeing with it
/// ([`amenbo_core::harness::Launch::model_on_the_way_back`], `AMB-T-4694`).
///
/// **Every terminal this window opens on a session of its own gets it, and it is never put to the
/// person first.** It is plumbing — the sentence that points an agent at `agent --json` — and a pane
/// that asked before sending it would be asking whether the person wants their AI to know where it
/// is working.
///
/// The instruction names the binary this build is ([`amenbo_core::config::Paths::command_name`]), so
/// a dev-channel window starts agents on the dev channel's own command rather than on the production
/// one the reader may not have installed.
///
/// **There is no card offering the reader a sentence to send instead.** Handing one over was how this
/// worked while the terminal was somebody else's — Amenbo wrote a request, the person carried it to a
/// terminal outside — and once the terminal is here there is nothing to carry: the sentence goes in as
/// the pane opens. What is left of the old shape would be a card asking a person who has just arrived
/// to decide what to ask for, which is the one thing they do not yet know.
///
/// **The model is the one settled before this is called, and no model at all where there is none**
/// ([`started_as`]): the pane's own where it is coming back into a conversation, and the agent's
/// where it is opening a fresh one (`AMB-T-4698`). A line naming none starts the provider on however
/// its own settings have it, which is what a person who has never been asked expects to happen — so
/// the flag is absent rather than passed empty (`amenbo_core::harness::opening`).
///
/// **Neither of the two is carried in from the face.** What model an agent comes up on is kept
/// against the agent (`AMB-D-865`) and what a pane is answering on is kept against the pane
/// (`crate::frames::TalkFace`), so every road that starts one — the press on the empty frame, the
/// offer a folder with several puts up, the row on a frame whose program has ended — reaches the
/// same answer without any of them having to hand it along.
///
/// **A row the reader registered gets none.** Its line is theirs as they wrote it and is never taken
/// apart (`AMB-D-794`), so there is nowhere in it a model flag could be put that would not be Amenbo
/// guessing at somebody else's command line.
fn opening_line(
    launch: &amenbo_core::harness::Launch,
    model: Option<String>,
    handle: Option<Handle<'_>>,
    say: Option<&str>,
) -> Started {
    let cmd = amenbo_core::config::Paths::command_name();
    let instruction;
    let say = match say {
        Some(say) => say,
        None => {
            instruction = amenbo_core::agents::pane_instruction(cmd);
            &instruction
        }
    };
    Started {
        line: launch::command_line(
            launch.command,
            &amenbo_core::harness::opening_saying(launch, say, model.as_deref(), handle),
        ),
        hand_over: None,
        model,
    }
}

/// How a pane is started, and whether anything is still owed to what is running in it.
///
/// The two are separate because the instruction has two routes and only one of them is finished by
/// the time the program starts. A catalogued row takes it as an argument, which is the whole of the
/// hand-over; a launch line Amenbo did not compose has nowhere to put one, so the line is started as
/// it stands and the sentence follows it into the pane (`AMB-D-793`, `AMB-D-794`).
struct Started {
    /// What the pane's shell is asked to run.
    line: String,
    /// The instruction still to be handed over once the pane draws, or `None` where the line already
    /// carries it.
    hand_over: Option<String>,
    /// The model this pane is being put on, for the row the frame keeps (`AMB-T-4698`).
    ///
    /// It is answered here rather than worked out again at the frame because here is where the two
    /// candidates were weighed. `None` twice over: a line naming no model, and a line the reader
    /// registered — which is never taken apart, so there is nowhere in it a model could be
    /// (`AMB-D-794`).
    model: Option<String>,
}

/// How long between one look at the pane and the next, while the instruction is being handed over.
///
/// Slow enough that a program repainting its interface is not raced on every frame, quick enough
/// that the sentence goes in about when the input box appears — a look this long is also what makes
/// the pane's stillness worth something, since the handover pastes only into a screen that has held
/// the same bytes across several of them. What is being waited for is person-scale: a program coming
/// up, and sometimes a person answering a question it asked first.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// How many looks the hand-over gets before the sentence is left for the reader. With [`SETTLE`]
/// between them this is a minute — long enough to cover a trust prompt somebody has to walk back to
/// the screen for, short enough that the thread behind it is not a thread for the session's life.
const TRIES: usize = 120;

/// Hand the instruction to whatever is running in this pane, on a thread of its own.
///
/// It is a thread because it is a conversation: the loop writes, then reads what the pane drew, and
/// both of those outlive the call that opened the terminal. What it may do is bounded by [`TRIES`] —
/// and by the terminal, which it asks about on every pass, so a pane closed in the middle of this
/// takes the thread with it.
fn hand_over(app: tauri::AppHandle, session: String, pane: Arc<Pane>, instruction: String) {
    // Said before the thread is spawned, so a rename arriving in the same breath finds the sentence
    // in flight rather than the gap before it started (`Pane::opening`).
    pane.handing_over(true);
    std::thread::spawn(move || {
        let open = |app: &tauri::AppHandle| {
            app.state::<Terminals>().0.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&session)
        };
        let ended = crate::handover::hand_over(
            &instruction,
            TRIES,
            // A pane being started: movement here is a program still drawing itself, so ten seconds
            // of it buys the paste, and a screen that moves right after one has answered it.
            crate::handover::Terms::Opening,
            || pane.briefed(),
            || open(&app).then(|| pane.look()),
            |bytes| app.state::<Terminals>().send(&session, bytes.to_vec()),
            || std::thread::sleep(SETTLE),
        );
        // Said once, at the end. Which of the three happened is the one thing a person reading a pane
        // that behaved oddly cannot work out from the screen, and the log is where all three are kept.
        log::debug!("opening instruction for session {session}: {ended:?}");
        // The one of the three the reader is told about, because it is the one they can finish. A
        // sentence left in the input box is not a failure — it is a finished state needing a keypress
        // — and a screen holding one is indistinguishable from a screen that was handed its sentence,
        // so the row above the pane says which it is (`app/src/talk/nameplate.ts`).
        if ended == crate::handover::Handover::LeftForTheReader {
            // Kept before it is said, so that the pane can answer for the sentence from the moment
            // anybody is told there is one to answer for (`pty_brief`).
            pane.leave(instruction);
            let _ = app.emit_to(pane.target().as_str(), UNSENT_EVENT, &session);
        }
        // Last, and after the sentence has been left: what this releases is the input box, and it is
        // not free while the sentence is still going into it.
        pane.handing_over(false);
    });
}

/// How many looks a rename gets before the name is given up on.
///
/// With [`SETTLE`] between them this is ten minutes, and it is longer than the opening sentence's
/// minute because what it is waiting out is longer: the sentence waits for a program to finish
/// starting, and this waits for an agent to finish answering. A rename nobody is watching for is
/// worth waiting on — and the pane says the name itself the whole time, which is the copy nothing
/// depends on (`AMB-D-872`).
const RENAME_TRIES: usize = 1200;

/// Tell the provider running in this pane what the pane is called, on a thread of its own.
///
/// **It waits, and what it waits for is an input box nobody else is using.** The opening sentence
/// has the box first — a rename pasted on top of one still going in would make a single line out of
/// two — and after that the wait is for the pane to stand still, which is an agent's answer ending.
/// Neither is hurried: what is being carried is a copy of a name the pane already shows.
///
/// **What it does not wait out is its own name going stale.** The wait can be ten minutes, which is
/// long enough for the person to name the pane again, and the provider is to end up called what the
/// row says — so a newer name puts the one in flight down where it stands
/// ([`crate::handover::Handover::Overtaken`]) and the loop picks the newer one up.
fn rename_pane(app: tauri::AppHandle, session: String, pane: Arc<Pane>) {
    std::thread::spawn(move || {
        let open = |app: &tauri::AppHandle| {
            app.state::<Terminals>().0.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&session)
        };
        while let Some(line) = pane.next_rename() {
            // The opening sentence first. A pane that never comes free of it is one this has nothing
            // safe to do to, so the name is given up rather than pasted onto somebody else's line.
            let mut waited = 0;
            while pane.opening() {
                if !open(&app) || waited >= RENAME_TRIES {
                    log::debug!("rename for session {session}: the opening sentence still has the box");
                    pane.rename_over();
                    return;
                }
                waited += 1;
                std::thread::sleep(SETTLE);
            }
            let ended = crate::handover::hand_over(
                &line,
                RENAME_TRIES,
                // A pane somebody is working in: movement here is an agent answering, and that ends
                // by itself, so nothing but stillness buys the paste and nothing but the words
                // coming back submits it.
                crate::handover::Terms::Rename,
                // The name being carried is put down the moment a newer one comes for this pane:
                // what the provider ends up called is to be what the row says, and a carry that
                // waits out a dialogue could otherwise spend ten minutes on a name nothing shows.
                || pane.rename_owed(),
                || open(&app).then(|| pane.look()),
                |bytes| app.state::<Terminals>().send(&session, bytes.to_vec()),
                || std::thread::sleep(SETTLE),
            );
            log::debug!("rename for session {session}: {ended:?}");
            if ended == crate::handover::Handover::Gone {
                pane.rename_over();
                return;
            }
        }
    });
}

/// The refusal for a session id that names no open terminal — closed while the pane still had it,
/// or never opened at all.
fn gone(session: &str) -> CmdError {
    CmdError::coded(
        "pty_gone",
        "That terminal is no longer open.",
        serde_json::json!({ "session": session }),
    )
}

/// Open a terminal, start the user's login shell in it, and answer with the session it is.
///
/// `cwd` is the folder the shell starts in; with none given it starts in the user's home. It is
/// resolved on the filesystem before anything is started, both because a folder that is not there is
/// worth saying so about rather than failing inside `spawn`, and because the resolved form is what
/// [`crate::fileproto`] measures a file against. `cols` and `rows` are the pane's size in characters,
/// which the emulator on the far side measures from the space it has.
///
/// What is started is the user's own shell, reached for the way [`crate::launch`] reaches for it on
/// this operating system. `agent` is the catalogued id of the AI to start inside that shell
/// ([`crate::wake`]); with none given the pane is a bare prompt. **The id is turned into a command
/// here**, out of the catalog — what the webview names is a row, never a command line — and the
/// launch instruction rides in on that command line as the agent's opening prompt
/// ([`opening_line`]).
///
/// `frame` is the place of the arrangement this terminal is being drawn in
/// (`app/src/talk/layout.ts`), and it is here because the way back into what is started is written
/// down against the place rather than against the process: a pane comes back in the next run, and
/// the session in it does not (`AMB-D-869`).
///
/// **A frame that already carries a handle for this provider is opened on it**, and one that does
/// not is opened on a handle issued here, where the provider takes one
/// ([`amenbo_core::harness::issue`]). Neither ever crosses to the window: both are read and written
/// on this side, so a pane's way back is not something a webview could put there.
///
/// **`fresh` opens a session of its own and writes nothing of it on the frame** (`AMB-T-5251`), which
/// is what lets a run's pane be reused after its step without the run coming back into a step that
/// is over. The step's own terminal is not opened here at all: the host starts it ([`open_step`]).
// Six of these are what a window holds about a pane, one answer each. Gathered into a shape they
// would be taken apart again on arrival.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn pty_open(
    app: tauri::AppHandle,
    window: tauri::Window,
    frame: Option<String>,
    cwd: Option<String>,
    agent: Option<String>,
    cols: u16,
    rows: u16,
    fresh: Option<bool>,
) -> Result<PtySessionDto, CmdError> {
    start(
        &app,
        window.label(),
        Opening {
            frame,
            cwd,
            agent,
            model: None,
            at: (cols, rows),
            say: None,
            fresh: fresh.unwrap_or(false),
            step: None,
        },
    )
}

/// What one terminal is started with, whoever asks for it — a pane ([`pty_open`]) or the host
/// opening a step of a run ([`open_step`]).
struct Opening {
    frame: Option<String>,
    cwd: Option<String>,
    agent: Option<String>,
    /// The model a step was placed on, where one was chosen for it (`AMB-D-960`). `None` for a pane,
    /// whose own model is read off its frame instead ([`model_to_open_on`]).
    model: Option<String>,
    at: Size,
    /// What the agent is handed as its opening prompt in place of the sentence that points it at
    /// `agent --json` — a step's own text already carries the way in among everything else it says.
    say: Option<String>,
    fresh: bool,
    /// The run and the step execution this terminal carries out, where it carries one out.
    step: Option<(i64, i64)>,
}

/// **The model a terminal is opened on, where it has one of its own**: the one its step was placed
/// on, and otherwise the one its pane was answering on. Neither leaves it to the agent's answer
/// ([`started_as`]).
///
/// The step's comes first because it is the only one a step has. Its terminal is always a fresh
/// session, so there is no model it was answering on — and left to the agent's answer, a step placed
/// on a cheaper model ran on whatever the agent was last chosen for, while its pane named the model
/// the step was placed on (`AMB-D-960`, `AMB-T-5763`).
fn model_to_open_on<'a>(placed: Option<&'a str>, was_on: Option<&'a str>) -> Option<&'a str> {
    placed.or(was_on)
}

/// Start a terminal and put it in the registry, its output going to the window labelled `target`
/// until a pane takes it up ([`pty_attach`]).
fn start(app: &tauri::AppHandle, target: &str, opening: Opening) -> Result<PtySessionDto, CmdError> {
    let Opening { frame, cwd, agent, model, at: (cols, rows), say, fresh, step } = opening;
    let run_step = step.map(|(_, run_step)| run_step);
    // A session of its own, every time, with nothing of it written on the frame — what an
    // automation's step is opened on (`AMB-T-5251`). One step is one session: the frame is reused so
    // the run keeps one place on the page, and reusing the place must not mean reusing the
    // conversation, which is what `pty_open` does for every other pane (`AMB-D-869`).
    //
    // It is one answer and it turns off three things at once — the handle a frame came back holding,
    // the handle this opening would write down, and the model that would go on the same row. Left on,
    // each of them would leave a step's conversation standing as the place's own: the next run would
    // come up inside a step that is over, and the reader's pane would have been put on the step's
    // model.
    let session = new_session();
    let started_at = amenbo_core::time::Timestamp::now().to_rfc3339_z();
    let opened_at = since_epoch_ms();
    // Read against a clock that only goes forwards, because what it is asked is how long the program
    // lasted — a wall clock moved between the two readings would answer with the move.
    let opened = std::time::Instant::now();
    let size = PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).map_err(failed)?;

    // Resolved first, so a pane opened on a relative or linked name runs where the reader meant —
    // then spelled the way everything outside this process reads a path. On Windows `canonicalize`
    // answers in the verbatim form (`\\?\C:\…`), which no shell takes: `CMD.EXE` says UNC paths
    // are not supported and falls back to the Windows directory, so the pane opens and works
    // somewhere the reader never chose (`AMB-D-703`, `AMB-T-4733`). It is the same spelling the
    // provider then writes its own session row under, which is what `read_back` below matches a
    // pane's way back on.
    let folder = cwd
        .map(|dir| std::fs::canonicalize(dir).map_err(failed))
        .transpose()?
        .map(|dir| crate::folder_fence::plain(&dir).into_owned());

    // The way back into what this frame was running. A frame that came back with a handle for this
    // provider is opened on it; one that has none is opened on a handle issued here and written
    // down, so the pane has a way back the next time the app comes up (`AMB-D-869`).
    let face = app.state::<crate::frames::TalkFace>();
    // And the way back a record put on this frame, for a pane opened again from a task or a decision
    // that was made in it (`AMB-D-897`). It is taken before this run's own answer is asked for, and
    // is asked for without a provider, because the row it came off names none
    // (`crate::frames::TalkFace::taken_from_a_record`).
    let from_a_record =
        frame.as_deref().filter(|_| !fresh).and_then(|frame| face.taken_from_a_record(frame));
    let back = frame
        .as_deref()
        .filter(|_| !fresh)
        .zip(agent.as_deref())
        .and_then(|(frame, agent)| face.comes_back_on(frame, agent))
        .or_else(|| from_a_record.clone());
    let launch = agent.as_deref().and_then(amenbo_core::wake::started_as);
    let issued = match back {
        Some(_) => None,
        None => launch.and_then(amenbo_core::harness::issue),
    };
    let handle = back
        .as_deref()
        .map(Handle::Back)
        .or_else(|| issued.as_deref().map(Handle::New));
    // A pane coming back into its conversation goes back on the model it was answering on, so a
    // choice made in another pane of the same provider does not decide for it; a pane opening a fresh
    // conversation has nothing of its own to go on and takes the agent's answer instead
    // (`AMB-T-4698`). Only one row reads a model on the way back at all — the rest bring the
    // conversation's own with it (`amenbo_core::harness::Launch::model_on_the_way_back`).
    let was_on = frame
        .as_deref()
        .filter(|_| back.is_some())
        .zip(agent.as_deref())
        .and_then(|(frame, agent)| face.model_on(frame, agent));
    let started = agent
        .as_deref()
        .map(|id| {
            let model = model_to_open_on(model.as_deref(), was_on.as_deref());
            started_as(id, model, handle, say.as_deref())
        })
        .transpose()?;
    // Written down before the program is started, so a quit that comes between the two still leaves
    // the pane a way back — the session is made under this handle whether or not anybody is watching.
    if let (Some(frame), Some(issued)) = (frame.as_deref().filter(|_| !fresh), issued.as_deref()) {
        face.resumed_from(frame, issued.to_string());
    }
    // A handle off a record goes down on the frame's own row too, so the place keeps its way back the
    // way every other pane does — and so that a program ending in moments has something to take back
    // (`crate::frames::TalkFace::gave_up` does nothing where nothing was written down).
    if let (Some(frame), Some(handle)) = (frame.as_deref(), from_a_record.as_deref()) {
        face.resumed_from(frame, handle.to_string());
    }
    // And the model that went on the line goes down on the same row, which is what the next run reads
    // back. A pane opened at a plain prompt, or on a line the reader registered, clears it: what was
    // written there names a model this place is no longer on.
    if let Some(frame) = frame.as_deref().filter(|_| !fresh) {
        face.opened_on(frame, started.as_ref().and_then(|s| s.model.clone()));
    }
    // Whether this pane was opened on a way back a record held — read while the value is still about
    // this opening, and carried into the ending below.
    let opened_again = from_a_record.is_some();
    // The frame to take the way back off again, should the program end in moments. Only where what
    // is written down is a handle the line carries: Gemini's row keeps the place the pane runs in
    // instead, and a place is not a claim that a conversation was ever had there (`AMB-D-869`,
    // `AMB-D-875`).
    let on_the_line = frame.clone().filter(|_| {
        launch.is_some_and(|launch| {
            launch.resume.as_ref().is_some_and(amenbo_core::harness::Resume::carries_a_handle)
        })
    });
    // Kept against the session, so a pane that adopts this terminal later can say what is running in
    // it. It is the id as it was asked for — a catalog row, or one of this device's registrations —
    // and which of the two it is stays the catalog's answer rather than being decided here.
    let agent_id = agent;
    let run = started.as_ref().map(|s| s.line.as_str());
    let mut cmd = launch::command(folder.clone(), run);
    cmd.env(SESSION_ENV, &session);
    // The way back this pane is being opened on, which is also what goes into the terminal below: the
    // handle it came back holding, or the one issued for the session about to start. A place-resumed
    // provider overwrites it with the home it runs in, just below.
    let mut way_back = back.clone().or_else(|| issued.clone());
    // A row that is resumed by a directory rather than by a name is pointed at one of its own, and
    // the path goes down on that frame's row (`AMB-D-869`, `AMB-D-875`, `crate::pane_home`). More
    // than one variable can come back: a file the provider replaces is named where the reader keeps
    // it instead of being shared into the home (`AMB-D-878`). Which rows these are is the catalog's
    // answer and not this one's: a way back that is taken down takes the home with it, so nothing is
    // made for a pane that could not come back to it (`AMB-T-4678`). Every other provider is given
    // nothing here — their way back is a session id on the launch line.
    if let Some(frame) = frame.as_deref() {
        if let Some((vars, home)) = crate::pane_home::for_pane(frame, agent_id.as_deref()) {
            for (var, path) in &vars {
                cmd.env(var, path);
            }
            let home = home.to_string_lossy().into_owned();
            if !fresh {
                face.resumed_from(frame, home.clone());
            }
            way_back = Some(home);
        }
    }
    // Which pane this terminal is drawn in, and how to get back into what it is talking to — the two
    // an `amenbo` run somewhere under here needs to say which session made a task (`AMB-D-897`).
    // They go in beside the session's own name and travel the same way: an agent is a grandchild at
    // best, and what it inherits is the only thing it can answer from.
    //
    // **Both are left out rather than set empty where there is nothing to say.** A terminal that is
    // not a pane of the face has no pane to name, and a pane whose provider settles its own session
    // afterwards has no way back to give until `read_back` has one — neither is an empty value, and
    // a variable set to one would read as an answer.
    if let Some(frame) = frame.as_deref() {
        cmd.env(PANE_ENV, frame);
    }
    if let Some(way_back) = way_back.as_deref() {
        cmd.env(PANE_RESUME_ENV, way_back);
    }
    // Which step of which run this terminal is carrying out, where it is carrying one out
    // (`AMB-T-5249`). The agent is told what to do and nothing about where it sits, so the answer to
    // "which step am I" has to arrive some other way than through the prompt — and the environment is
    // the one road that reaches an `amenbo` several processes deep (`STEP_ENV`).
    if let Some(run_step) = run_step {
        cmd.env(STEP_ENV, run_step.to_string());
    }
    // The drop box is made here rather than left for the first statement to make, so that a pane which
    // cannot be spoken to is one the surface layer refuses in from the start: with no directory named,
    // every verb fails loudly inside the terminal instead of writing where nothing is watching.
    let drop_box = std::env::temp_dir().join(format!("{DROP_BOX_PREFIX}{session}"));
    match std::fs::create_dir_all(&drop_box) {
        Ok(()) => {
            cmd.env(DIR_ENV, &drop_box);
        }
        Err(e) => log::warn!("no drop box for session {session}: {e}"),
    }

    let opened_in = folder.as_ref().map(|f| f.to_string_lossy().into_owned());
    let placed = frame.clone();
    let pane = spawn(
        app,
        target,
        pair,
        cmd,
        Spawn {
            session: session.clone(),
            at: (cols, rows),
            folder,
            agent: agent_id.clone(),
            frame: placed.clone(),
            started_at,
            run: step.map(|(run, _)| run),
            run_step,
            read_only: false,
        },
        move |app, itself, broke, pane, code| {
            // A program that ended by itself within moments of starting never got as far as a
            // session, so the handle written down for it is taken back before it can refuse the next
            // run too (`crate::frames::TalkFace::gave_up`).
            let gave_up = on_the_line.filter(|_| itself && opened.elapsed() < BELIEVED_AFTER);
            // And where the handle it gave up was the one a record held, the pane says so rather than
            // ending in silence: the person pressed to go back into that conversation, and what they
            // are owed is that it is no longer there (`AMB-D-897`, `crate::dto::PtyClosedDto`).
            let no_way_back = opened_again && gave_up.is_some();
            if let Some(frame) = gave_up {
                app.state::<crate::frames::TalkFace>().gave_up(&frame);
            }
            // A step's program that ended by itself, where the step has not reported, fails its run
            // now rather than leaving it at "running" until the next startup (`AMB-D-961`). One
            // Amenbo ended — the next step taking the place, or a person force-cancelling the run —
            // is not this. One ended over a panicking drain is: nobody chose to end it, and it will
            // not report now.
            if let Some(run_step) = run_step.filter(|_| itself || broke) {
                crate::automation::step_program_ended(run_step, &pane.screen(), code);
            }
            no_way_back
        },
    )?
    .pane;

    // The one provider that names its own handle: the pane is started, and which session it took is
    // read back out of the provider's own list once it has one (`crate::agent_sessions`).
    //
    // Only where a session is being made. A pane coming back into one already has its handle, and no
    // new row appears in that folder for the reading to find.
    if let (Some(frame), Some(folder), Some((command, ask))) = (
        frame.filter(|_| back.is_none() && !fresh),
        opened_in.clone(),
        launch.and_then(|launch| Some((launch.command, launch.resume.as_ref()?.ask?))),
    ) {
        read_back(app.clone(), command, ask, frame, folder, opened_at);
    }

    listen(app.clone(), session.clone(), Arc::clone(&pane), drop_box);
    // Once the terminal is in the registry, which is where the hand-over reaches for the keys. It
    // may well start before the drain thread has put anything in the tail it reads; a pane holding
    // nothing is one it waits on rather than writes into (see the handover module).
    if let Some(instruction) = started.and_then(|s| s.hand_over) {
        hand_over(app.clone(), session.clone(), Arc::clone(&pane), instruction);
    }

    Ok(PtySessionDto {
        session,
        folder: opened_in,
        agent: agent_id,
        frame: placed,
        run: step.map(|(run, _)| run),
        last_output: pane.last_output(),
    })
}

/// What [`spawn`] puts in the registry beside the program it starts.
struct Spawn {
    session: String,
    at: Size,
    folder: Option<PathBuf>,
    agent: Option<String>,
    frame: Option<String>,
    started_at: String,
    run: Option<i64>,
    run_step: Option<i64>,
    read_only: bool,
}

/// A terminal's program, shared between the thread draining the terminal and whoever else waits on it
/// ([`ScriptTerminal`]). Each asks with `try_wait` and lets go between asks ([`reap`]), so neither is
/// held behind the other's wait.
type SharedChild = Arc<Mutex<Box<dyn portable_pty::Child + Send + Sync>>>;

/// A program [`spawn`] started, as its caller is left holding it.
struct Spawned {
    pane: Arc<Pane>,
    pid: Option<u32>,
    child: SharedChild,
    /// Whether the terminal has been read to its end, so everything it wrote is in the pane's tail.
    drained: Arc<AtomicBool>,
}

/// **Start `cmd` on `pair` and put the terminal in the registry**, its output going to the window
/// labelled `target` until a pane takes it up ([`pty_attach`]) — the half of starting a terminal that
/// is the same whatever is started in it.
///
/// A thread drains it to its end and then waits for the program. Once it has ended, `ended` is asked
/// what the pane is owed — handed whether the program ended by itself, whether the drain broke, the
/// pane, read to its end, and what the program exited with where that could be asked — and the pane is
/// told the terminal closed.
fn spawn(
    app: &tauri::AppHandle,
    target: &str,
    pair: portable_pty::PtyPair,
    cmd: portable_pty::CommandBuilder,
    parts: Spawn,
    ended: impl FnOnce(&tauri::AppHandle, bool, bool, &Pane, Option<i32>) -> bool + Send + 'static,
) -> Result<Spawned, CmdError> {
    let Spawn { session, at, folder, agent, frame, started_at, run, run_step, read_only } = parts;
    let child = pair.slave.spawn_command(cmd).map_err(failed)?;
    let killer = child.clone_killer();
    let pid = child.process_id();
    // Let go of the slave now the child holds its own. While this process keeps it open the master
    // never reaches end-of-file, so the drain below would sit there for good after the program
    // exited and the pane would never be told it had closed.
    drop(pair.slave);

    let reader = pair.master.try_clone_reader().map_err(failed)?;
    let writer = pair.master.take_writer().map_err(failed)?;
    // The chunks go to whichever window asked for the terminal. Nothing here decides which that is:
    // the pane that called is the pane that draws, and if the user later moves it to the other
    // window, `pty_attach` moves this along with it.
    let pane = Arc::new(if run_step.is_some() { Pane::of_step(target, at) } else { Pane::new(target, at) });

    app.state::<Terminals>().0.lock().unwrap_or_else(PoisonError::into_inner).insert(
        session.clone(),
        Terminal {
            folder,
            agent,
            frame,
            master: Some(pair.master),
            keys: write_keys(session.clone(), writer),
            killer,
            pane: Arc::clone(&pane),
            started_at,
            run,
            run_step,
            read_only,
            running: true,
        },
    );

    let child: SharedChild = Arc::new(Mutex::new(child));
    let drained = Arc::new(AtomicBool::new(false));
    let spawned = Spawned {
        pane: Arc::clone(&pane),
        pid,
        child: Arc::clone(&child),
        drained: Arc::clone(&drained),
    };
    let id = session;
    let app = app.clone();
    std::thread::spawn(move || {
        // A drain that panics has left the program running and the pane open, so it is caught here
        // and ended the way `pty_close` ends one — entry out, then kill — or the wait below would
        // never return and nothing after it would run. Where `pty_close` already took the entry,
        // the program is ending at someone's hand and there is nothing left to do here.
        let mut broke = false;
        if catch_unwind(AssertUnwindSafe(|| drain(&app, &id, &pane, reader))).is_err() {
            log::error!("the drain for session {id} panicked; ending its program");
            let terminals = app.state::<Terminals>();
            let taken = terminals.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
            if let Some(mut terminal) = taken {
                let _ = terminal.killer.kill();
                broke = true;
            }
        }
        drained.store(true, Ordering::Release);
        // Reap the program before the pane is told, so nothing is left behind for the length of a
        // round trip to the webview. What it ended with goes on with the ending: for nearly every
        // program the screen is the whole of why it stopped, and the one exception is a provider
        // that stopped over a file Amenbo pointed somewhere else, whose own message then names a
        // home the reader will never see again (`crate::dto::PtyClosedDto`).
        let code = reap(&child).and_then(|it| i32::try_from(it.exit_code()).ok());
        // The panic above takes the entry out the way `pty_close` does, so it reads as not by itself.
        let itself = app.state::<Terminals>().program_ended(&id);
        let no_way_back = ended(&app, itself, broke, &pane, code);
        let ending = PtyClosedDto { session: id.clone(), code, no_way_back };
        let _ = app.emit_to(pane.target().as_str(), CLOSED_EVENT, ending);
    });
    Ok(spawned)
}

/// How long [`reap`] waits between asks.
const REAP_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// Wait for a terminal's program to end and answer what it ended with, or `None` where it cannot be
/// asked. It asks with `try_wait` and lets go of the program between asks, so a caller waiting on the
/// same program ([`ScriptTerminal::exited`]) is never held behind a wait that does not return.
fn reap(child: &Mutex<Box<dyn portable_pty::Child + Send + Sync>>) -> Option<portable_pty::ExitStatus> {
    loop {
        match child.lock().unwrap_or_else(PoisonError::into_inner).try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => std::thread::sleep(REAP_EVERY),
            Err(_) => return None,
        }
    }
}

/// Read one terminal to its end, sending each chunk on to the pane drawing it.
///
/// A read that fails is an end like any other here. The master reports the far side closing as
/// end-of-file already, so what is left is the fd itself failing — and there is no reading on from
/// that, only the same tidying up.
fn drain(app: &tauri::AppHandle, session: &str, pane: &Pane, mut reader: Box<dyn Read + Send>) {
    let mut buf = vec![0u8; CHUNK];
    let mut cursor = CursorQuery::new();
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let (bytes, asked, target) = keep_read(pane, &mut cursor, &buf[..n]);
        answer_cursor(app, session, asked);
        let Some(target) = target else {
            continue;
        };
        let chunk = PtyChunkDto {
            session: session.to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
        };
        if app.emit_to(target.as_str(), OUTPUT_EVENT, chunk).is_err() {
            return;
        }
    }
}

/// Take one read off the terminal: what is to be drawn, how many cursor queries were taken out of it,
/// and the window to send it to — `None` where nothing was left to draw.
///
/// A read that was only cursor queries is not kept, so it is not output either: it leaves
/// [`Pane::last_output`] where it was.
fn keep_read<'a>(
    pane: &Pane,
    cursor: &mut CursorQuery,
    read: &'a [u8],
) -> (Cow<'a, [u8]>, usize, Option<String>) {
    let (bytes, asked) = cursor.take(read);
    let target = (!bytes.is_empty()).then(|| pane.keep(&bytes));
    (bytes, asked, target)
}

/// Tell the terminal where its cursor is, as many times as it asked.
///
/// The keys live in the registry rather than with the thread reading, so this reaches for them
/// there. Contending for that lock costs nothing: on the operating system that asks, it asks once,
/// as the terminal starts.
fn answer_cursor(app: &tauri::AppHandle, session: &str, times: usize) {
    if times == 0 {
        return;
    }
    app.state::<Terminals>().send(session, CURSOR_ANSWER.repeat(times));
}

/// Start the thread that writes this session's keystrokes, and hand back the way into it.
///
/// **A write to a terminal can stop and not come back.** A program that stops reading leaves the
/// pipe into it full, and on Windows a pane whose output nobody drains stops taking input after a
/// few kilobytes. Written from under the registry's lock, that write held every pane still — and
/// written from the main thread, the whole window (`AMB-T-5972`). Here it holds this thread only.
///
/// The thread ends when the last way into it is dropped, which is the terminal leaving the registry,
/// or when a write fails. A write that fails, or panics, leaves the receiving end dropped, so what is
/// sent after it is refused rather than queued for nobody.
fn write_keys(session: String, mut writer: Box<dyn Write + Send>) -> mpsc::Sender<Vec<u8>> {
    let (keys, typed) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for bytes in typed {
            if let Err(e) = writer.write_all(&bytes).and_then(|()| writer.flush()) {
                log::warn!("session {session} stopped taking keystrokes: {e}");
                return;
            }
        }
    });
    keys
}

/// How long a drop box nobody has written to is left alone before it is swept. Long enough that it can
/// only be a directory from a run that is over: a pane speaks the moment a person starts using it, and
/// one that has been silent for a day has nothing in it worth keeping either way.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// What a drop box's name begins with, which is how it is told from everything else sharing the
/// temporary directory ([`OUR_PREFIXES`]).
const DROP_BOX_PREFIX: &str = "amenbo-session-";

/// What pasted images are kept under — a pane's ([`paste_box`]) and the run's own ([`page_box`])
/// alike. **A directory apart from the drop box**, because the drop box is watched and everything
/// put in it is read as a statement the agent made ([`listen`]) — an image left there would be read
/// as one and thrown away for not parsing.
const PASTE_BOX_PREFIX: &str = "amenbo-pasted-";

/// The names the sweep answers for: every directory this process leaves in the temporary directory
/// the whole machine shares, and nothing else.
const OUR_PREFIXES: [&str; 2] = [DROP_BOX_PREFIX, PASTE_BOX_PREFIX];

/// Where one pane's pasted images go. **Made on the first paste rather than with the terminal**: most
/// panes never take an image, and a directory made for every one of them is a directory the sweep
/// then has to come back for.
fn paste_box(session: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("{PASTE_BOX_PREFIX}{session}"))
}

/// What the run's own paste box is named between the prefix and its randomness. **`page-` is a name
/// no session can have**: a session id is sixteen bytes in hex ([`new_session`]), and hex has no `p`
/// and no `-` in it, so the run's box can never be mistaken for a pane's.
const PAGE_BOX_INFIX: &str = "page-";

/// Where an image pasted somewhere that is not a pane goes — the draft page's field, the file
/// panel's editor.
///
/// **One directory for the run rather than one per place**, because neither of those places is a
/// session: they are drawn once for the whole window and nothing closes them the way closing a pane
/// closes a terminal. So there is no moment to take a box of theirs away at, and a box per place
/// would only mean more of them left standing.
///
/// **It is left for the next launch's sweep**, which is what the app does with everything volatile
/// it cannot take away on the way out (`sweep`). A path pasted into a draft therefore reaches the
/// image for as long as it is worth reaching — the run it was pasted in, and a while after — and a
/// draft kept for longer than that keeps a path and not a picture. That is the whole of what this
/// door promises.
///
/// Drawn once and held, so every paste in one run lands in the same place.
fn page_box() -> &'static std::path::Path {
    static BOX: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    BOX.get_or_init(|| {
        std::env::temp_dir().join(format!("{PASTE_BOX_PREFIX}{PAGE_BOX_INFIX}{}", random_hex(8)))
    })
}

/// Write an image the webview was handed into the directory kept for whoever took the paste, and
/// answer with the path it landed at.
///
/// **The bytes are read in the webview and nothing here decodes them** (`AMB-D-854`). The engine has
/// already turned whatever the machine's clipboard was holding into a `File` whose type it names —
/// macOS's TIFF and Windows' DIB both arrive as PNG — so this door writes what it is given under the
/// name that type asks for.
///
/// **What it is for is that a place a person writes can only be pasted into as text.** A terminal
/// takes a line, and so does a draft and a file being edited, so an image has to become a path
/// before the paste can happen at all. What is written around the path is the pasting side's: a pane
/// quotes it because a name with a space in it is two words to a shell, and an editor does not
/// (`AMB-D-832`).
///
/// **A pane names its session and everywhere else names none.** With a session, the image goes to
/// that pane's box and a session naming no open terminal is refused rather than written for — one
/// made for a pane that is gone is one nothing will ever take away — and so is one naming a terminal
/// nobody writes into, whose path could not be pasted anywhere. Without, it goes to the run's
/// own box ([`page_box`]), which is what the draft page and the panel's editor paste into
/// (`AMB-T-4446`).
#[tauri::command]
pub fn pty_paste_image(
    terminals: tauri::State<'_, Terminals>,
    session: Option<String>,
    mime: String,
    bytes: Vec<u8>,
) -> Result<String, CmdError> {
    let dir = match &session {
        Some(session) => {
            terminals.writable(session)?;
            paste_box(session)
        }
        None => page_box().to_path_buf(),
    };
    let extension = extension_for(&mime)
        .ok_or_else(|| paste_refused(format!("{mime} is not an image type a file can be named for")))?;
    std::fs::create_dir_all(&dir).map_err(paste_refused)?;
    let path = dir.join(format!("pasted-{}.{extension}", random_hex(4)));
    std::fs::write(&path, bytes).map_err(paste_refused)?;
    Ok(path.to_string_lossy().into_owned())
}

/// The extension a file of this type is named with, or none where there is no naming it.
///
/// **A closed table rather than the subtype as it stands**, because the answer is composed into a
/// path and the type is a string the webview handed over. Two rows are not their subtype: `jpeg` is
/// written `.jpg` the way everything that makes one writes it, and `svg+xml` carries a `+` no file
/// name wants.
///
/// Anything the engine hangs off the type — `image/png;charset=…` — is cut before the reading. What
/// is being asked is which format it is, and a parameter never answers that.
fn extension_for(mime: &str) -> Option<&'static str> {
    let name = mime.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    Some(match name.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        _ => return None,
    })
}

/// The refusal for an image that could not be written down — a type no file can be named for, or the
/// filesystem saying no. The pane meets both the same way: the paste does not happen, and the reader
/// is told what stopped it.
fn paste_refused(reason: impl std::fmt::Display) -> CmdError {
    let reason = reason.to_string();
    CmdError::coded(
        "pty_paste_failed",
        format!("The pasted image could not be saved: {reason}"),
        serde_json::json!({ "reason": reason }),
    )
}

/// Clear the drop boxes an earlier run left behind. Call it once, off the launch path.
///
/// A terminal that closes takes its own away ([`listen`]), but a run that ends without closing them —
/// the app quit, the machine restarted — cannot: the thread that would do it goes with the process. So
/// the tidying is done from the other end, by whoever comes up next.
///
/// **A box is judged by when it was last written to, not by whose it is.** Several Amenbos share one
/// temporary directory — the shipped one, a development build, another checkout's — and none of them
/// can tell whether another's session is still running. Age settles it without asking: nothing but a
/// dead run's leavings is a day untouched. And being wrong is cheap, because a box is only ever read
/// forwards — a statement written after one is swept lands in a directory the writer makes again, and
/// the pane reading it is none the wiser.
pub fn sweep() {
    sweep_in(&std::env::temp_dir(), STALE_AFTER);
}

/// The sweep itself, over a named directory and against a named age — so it can be asked what it does
/// somewhere other than the one temporary directory the whole machine shares.
fn sweep_in(dir: &std::path::Path, older_than: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let ours = path
            .file_name()
            .is_some_and(|n| OUR_PREFIXES.iter().any(|p| n.to_string_lossy().starts_with(p)));
        if !ours {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .and_then(|at| at.elapsed().map_err(std::io::Error::other))
            .is_ok_and(|since| since > older_than);
        if stale {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Watch one pane's drop box, carrying each statement on to the pane as it appears, and take the
/// directory away when the terminal it belonged to is gone.
///
/// **Looked in rather than watched for.** A statement is a person-scale event — an agent says a handful
/// in a whole session — so a poll of a directory holding a handful of small files costs less than the
/// machinery that would tell us it changed, and it behaves the same on all three operating systems.
///
/// The registry is asked *before* each read and the loop ends *after* one, so the statements an agent
/// makes in its last breath are carried before the box is taken away.
fn listen(app: tauri::AppHandle, session: String, pane: Arc<Pane>, dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let mut last: Option<String> = None;
        loop {
            let open = app
                .state::<Terminals>()
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&session);
            // A drop box that cannot be read is silence, not an error: it is watched while it is being
            // written to, and the next look is 200ms away.
            for said in amenbo_core::session::said_after(&dir, last.as_deref()).unwrap_or_default() {
                last = Some(said.name.clone());
                // The pane keeps what is its own before the window is told: this thread is the only
                // reader of the box, so a statement passed on without being taken in here is one
                // nothing keeps (`AMB-D-805`).
                pane.take_in(&said);
                let dto = SessionSaidDto::of(&session, said);
                // To the window drawing the pane, which is where the output goes and for the same
                // reason: the terminal is drawn in whichever window is its home right now, and a
                // statement sent to a fixed one would reach nobody as soon as it moved (`AMB-D-753`).
                if app.emit_to(pane.target().as_str(), SAID_EVENT, dto).is_err() {
                    return;
                }
            }
            if !open {
                break;
            }
            std::thread::sleep(LISTEN_EVERY);
        }
        // Nothing said about a session outlives the session. The window keeps what it needs in memory
        // (`AMB-D-749`), and what is left here is a directory of files nobody will ever read again.
        let _ = std::fs::remove_dir_all(&dir);
        // And the images pasted into the pane, whose paths were pasted into a terminal that is now
        // gone. There may never have been one — a pane that took no image has no directory — and
        // taking away what was never there is the same nothing as taking away what was.
        let _ = std::fs::remove_dir_all(paste_box(&session));
    });
}

impl SessionSaidDto {
    /// One statement in the shape the webview reads it.
    ///
    /// The session is the pane's own rather than the one written in the file: a drop box belongs to one
    /// terminal, so which pane spoke is already known, and taking the file's word for it would let
    /// something that wandered into the directory name a pane it is not in.
    fn of(session: &str, said: amenbo_core::session::Said) -> Self {
        use amenbo_core::session::Statement;
        let verb = said.statement.verb();
        let (text, made) = match said.statement {
            Statement::Name(text) => (Some(text), None),
            // The fact is the whole of it, so there is no line to draw (`AMB-D-805`).
            Statement::Briefed => (None, None),
            // No line either: what the band under the pane draws is a count of these and what it
            // opens is the record, so the record is what travels (`AMB-D-897`).
            Statement::Made { side, id } => (None, Some(SessionMadeDto { kind: side.word(), id })),
        };
        SessionSaidDto { session: session.to_string(), verb, at: said.at, cwd: said.cwd, text, made }
    }
}

/// Takes the terminal's own cursor queries out of a terminal's output, so they can be answered here.
///
/// Answering is Windows' alone, and so is the taking out: on Unix a `ESC[6n` in the output came from
/// the program itself, which wants the real position and gets it from the emulator. On Windows it
/// came from conhost, which is talking to the terminal rather than through it — leaving it in the
/// stream would have the emulator answer as well, and the second answer would arrive at the shell as
/// something the user appears to have typed.
///
/// A read ends wherever the kernel filled the buffer, which can be part-way through the four bytes.
/// What could still become a query is held back until the next read rather than passed on, because
/// passing on half of one and answering the other half is how a query gets both answered and drawn.
struct CursorQuery {
    /// Whether this operating system's terminals are asked at all.
    asked: bool,
    /// The tail of the last chunk, when it was a prefix of a query and nothing more.
    held: Vec<u8>,
}

impl CursorQuery {
    fn new() -> Self {
        Self {
            asked: cfg!(windows),
            held: Vec::new(),
        }
    }

    /// Split a chunk into what the pane should draw and how many queries were taken out of it.
    fn take<'a>(&mut self, chunk: &'a [u8]) -> (Cow<'a, [u8]>, usize) {
        if !self.asked {
            return (Cow::Borrowed(chunk), 0);
        }
        let mut buf = std::mem::take(&mut self.held);
        buf.extend_from_slice(chunk);

        let mut out = Vec::with_capacity(buf.len());
        let mut asked = 0;
        let mut i = 0;
        while i < buf.len() {
            let rest = &buf[i..];
            if rest.starts_with(CURSOR_QUERY) {
                asked += 1;
                i += CURSOR_QUERY.len();
                continue;
            }
            if CURSOR_QUERY.starts_with(rest) {
                self.held.extend_from_slice(rest);
                break;
            }
            out.push(buf[i]);
            i += 1;
        }
        (Cow::Owned(out), asked)
    }
}

/// The sessions this process has open, oldest first — each with when it began.
///
/// A pane asks this on the way up, to find out whether the terminal it is there to draw is already
/// running — which it is every time the pane has moved rather than been made: split out into its own
/// window, folded back into the board, or rebuilt in place because the interface around it was
/// (`app/src/shell/WorkspaceFace.tsx`). The registry is the only thing that knows, because it is the
/// only part of a terminal that outlives the window: a webview that went away took its emulator with
/// it and could tell nothing to whatever draws next.
///
/// Each session carries the frame it was opened in, and the face puts it back in that place. Only a
/// session opened without a frame is put back by its folder, and two of those working in one folder
/// are told apart by nothing else — so **the order is part of the answer**: the oldest such session
/// goes in the oldest place, which is the pairing they were opened in. Left as the registry holds
/// them the order is a `HashMap`'s, a different one each run. `started_at` alone can tie — two panes
/// opened in the same second — so the session's own id settles it, arbitrarily but the same way every
/// time.
#[tauri::command]
pub fn pty_sessions(terminals: tauri::State<'_, Terminals>) -> Vec<PtySessionDto> {
    in_open_order(
        terminals
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(session, terminal)| {
                (
                    terminal.started_at.clone(),
                    PtySessionDto {
                        session: session.clone(),
                        folder: terminal.folder.as_ref().map(|f| f.to_string_lossy().into_owned()),
                        agent: terminal.agent.clone(),
                        frame: terminal.frame.clone(),
                        run: terminal.run,
                        last_output: terminal.pane.last_output(),
                    },
                )
            })
            .collect(),
    )
}

/// The sessions as [`pty_sessions`] answers with them: oldest first, ties settled by the session's
/// own id so the same set always comes back in the same order.
///
/// Each session comes in paired with when it started, which is the registry's to keep and not part
/// of the answer: the order is settled here, and a pane is handed it already in that order. The
/// timestamp is RFC 3339 with a fixed offset, so the text sorts the way the instants do.
fn in_open_order(mut open: Vec<(String, PtySessionDto)>) -> Vec<PtySessionDto> {
    open.sort_by(|(a_at, a), (b_at, b)| (a_at, &a.session).cmp(&(b_at, &b.session)));
    open.into_iter().map(|(_, one)| one).collect()
}

/// Draw an already-open terminal in the pane that is asking, and hand back what it has said lately —
/// one whose program has ended as well, where it was kept for this ([`Terminal::ended`]).
///
/// This is what a pane calls in place of [`pty_open`] when it is taking over a session that is
/// already running: the same terminal shown in the other window after the user split the app in two
/// or folded it back, and the same terminal after a language change rebuilt the interface around it.
/// Nothing about the terminal moves — the program inside it is never told that the window it is
/// drawn in changed, and never stops running for it.
///
/// What comes back is the tail in the runs it was written in ([`Recent`]), each carrying the size
/// it belongs to and its bytes base64-encoded — the way a chunk is, and for the same reason: these
/// are bytes rather than text. The pane reads them back run by run at the size on each, which is
/// what keeps a tail written across a resize folded where it was written. See [`Pane::adopt`] for
/// what the oldest of them can look like.
///
/// Beside the bytes come the name the session gave itself and the records filed from it, for the
/// same reason the bytes come: a pane that was not on the screen heard none of it as it happened.
#[tauri::command]
pub fn pty_attach(
    window: tauri::Window,
    terminals: tauri::State<'_, Terminals>,
    session: String,
) -> Result<PtyAdoptDto, CmdError> {
    let open = terminals.0.lock().unwrap_or_else(PoisonError::into_inner);
    let terminal = open.get(&session).ok_or_else(|| gone(&session))?;
    Ok(terminal.pane.adopt(window.label()))
}

/// Whether the terminal of this session is still in the registry: running, or ended and kept for its
/// pane to take up ([`Terminal::ended`]).
pub fn is_open(app: &tauri::AppHandle, session: &str) -> bool {
    app.state::<Terminals>().0.lock().unwrap_or_else(PoisonError::into_inner).contains_key(session)
}

/// How large a step's terminal is started, before any pane has measured it. The pane that takes it up
/// tells it the size it really has ([`pty_resize`]), and what was written before that is replayed at
/// this one ([`Recent`]).
const STEP_SIZE: Size = (120, 32);

/// **End the terminal of a run's step before**, where one is still standing — as a step's terminal is
/// started ([`open_step`], [`open_script`]), as a built-in is carried out in its place
/// (`crate::automation`), which takes the run's pane over from it just the same, and once the run is over
/// (`crate::automation_watch`).
///
/// It is taken out of the registry before it is killed, the way [`pty_close`] does, so its ending
/// reads as one Amenbo made and not as the program stopping by itself. One whose program has ended
/// already ([`Terminal::ended`]) is only taken out: this is what it was kept until.
pub fn end_steps_of(app: &tauri::AppHandle, run: i64) {
    for mut one in app.state::<Terminals>().take_steps_of(run) {
        if let Err(e) = one.killer.kill() {
            log::warn!("could not end the terminal of run {run}'s step before: {e}");
        }
    }
}

/// **The screen of each agent's step of the run `run` whose program is still running**, by the step
/// execution it carries out — read before the app ends the terminal of a run that is over
/// ([`end_steps_of`], `crate::automation_watch`), so the one whose step failed the run can be kept
/// (`crate::automation::keep_failed_screen`).
pub fn step_screens_of(app: &tauri::AppHandle, run: i64) -> Vec<(i64, String)> {
    app.state::<Terminals>().step_screens_of(run)
}

/// **The runs that have a step's program running right now**, each once — what the watch compares
/// with the runs still going, to end the terminals of the ones that are over
/// (`crate::automation_watch`).
///
/// A terminal whose program has ended is left out ([`Terminal::ended`]). There is nothing in it to
/// stop, and what it wrote is most worth reading exactly when its step failed the run — so the run
/// being over does not take it away; the run's next step, if it has one, or its pane being closed does.
pub fn runs_with_steps(app: &tauri::AppHandle) -> Vec<i64> {
    app.state::<Terminals>().runs_running_steps()
}

/// **Start the terminal a step of a run is carried out in** — on the host, whether or not any pane is
/// on the screen to draw it (`AMB-T-5394`).
///
/// A pane is drawn only where the reader is looking: the run's pane may be on another page or in
/// another project, and a step whose terminal waited for its pane to be drawn was a run standing at
/// "running" with nothing in it moving. So the terminal is started here, and the run's pane takes it
/// up whenever it is drawn ([`pty_attach`]), reading back what it said meanwhile.
///
/// **The terminal of the run's step before it is ended first** ([`end_steps_of`]). A step ends when its
/// agent reports, and the program may still be standing there; left running it would go on alongside
/// the step that replaces it.
///
/// The output goes to the window the workspace is drawn in until a pane takes the terminal up: the
/// talk window where it has been split out, and the board where it has not (`AMB-D-753`).
pub fn open_step(
    app: &tauri::AppHandle,
    run: i64,
    run_step: i64,
    folder: Option<String>,
    agent: String,
    model: Option<String>,
    say: String,
) -> Result<String, CmdError> {
    end_steps_of(app, run);
    let target = if app.get_webview_window(crate::windows::TALK).is_some() {
        crate::windows::TALK
    } else {
        crate::windows::BOARD
    };
    let opened = start(
        app,
        target,
        Opening {
            // The place the run is drawn in, spelled the way the workspace spells it
            // (`app/src/talk/layout.ts`'s `runFrameId`).
            frame: Some(format!("run-{run}")),
            cwd: folder,
            agent: Some(agent),
            model,
            at: STEP_SIZE,
            say: Some(say),
            fresh: true,
            step: Some((run, run_step)),
        },
    )?;
    Ok(opened.session)
}

/// **Start a script step's program on a terminal nobody writes into** (`AMB-D-1016`) — on the host, as
/// [`open_step`] starts an agent's. The terminal of the run's step before is the caller's to end first
/// ([`end_steps_of`]), since it is ended whether or not the program can be started.
///
/// **No shell is put in front of it.** The program is started by its path and handed its arguments each
/// as one, with the variables `prepared` names and none of a pane's own: it is no agent, so it has no
/// session to speak through, no pane to name and no step of its own to report (`STEP_ENV`). The run and
/// the step it was started for are among what `prepared` names, for a task it files to say where it was
/// filed (`amenbo_core::session::RUN_STEP_VAR`). Its output takes the road an agent's does — the run's
/// frame, the same size, the same window — and stdout and stderr arrive on it as one stream, in the
/// order they were written.
///
/// **Its ending is the caller's to write down** (`crate::automation`), so nothing is said here when it
/// ends by itself: `step_program_ended` is for an agent that never reported, and a script never does.
/// Its terminal stays once it has ended, for the run's pane to read what it wrote ([`Terminal::ended`]).
pub fn open_script(
    app: &tauri::AppHandle,
    run: i64,
    prepared: &amenbo_core::ops::automation_script::Prepared,
) -> Result<ScriptTerminal, CmdError> {
    let target = if app.get_webview_window(crate::windows::TALK).is_some() {
        crate::windows::TALK
    } else {
        crate::windows::BOARD
    };
    let (cols, rows) = STEP_SIZE;
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(failed)?;
    let mut cmd = launch::program(&prepared.program, &prepared.args);
    for var in &prepared.env_remove {
        cmd.env_remove(var);
    }
    for (var, value) in &prepared.env {
        cmd.env(var, value);
    }
    let session = new_session();
    let spawned = spawn(
        app,
        target,
        pair,
        cmd,
        Spawn {
            session: session.clone(),
            at: STEP_SIZE,
            folder: None,
            agent: None,
            frame: None,
            started_at: amenbo_core::time::Timestamp::now().to_rfc3339_z(),
            run: Some(run),
            run_step: None,
            read_only: true,
        },
        |_, _, _, _, _| false,
    )?;
    Ok(ScriptTerminal {
        session,
        pid: spawned.pid,
        child: spawned.child,
        pane: spawned.pane,
        drained: spawned.drained,
    })
}

/// **A terminal for a program that was not started on it** — a clean-room step's agent (`AMB-D-1226`),
/// which is handed its prompt on a pipe and so cannot be started on a pty
/// (`amenbo_core::ops::automation_clean_room::start`). What the program prints is drawn here as it is
/// read, put into lines a person reads in `language` ([`PipedTerminal::echo`]), on the road a script's
/// terminal takes ([`open_script`]): the run's frame, the same size, the same window, kept once it ends
/// for the run's pane to read. Nobody writes into it, unless its step waits for a person
/// ([`PipedTerminal::typed_into`]).
///
/// Ending it — the run's next step, the run being over, its pane being closed — does not kill anything
/// itself: it asks the caller to stop the program ([`PipedTerminal::stop_asked`]), which holds it.
pub fn open_piped(app: &tauri::AppHandle, run: i64, language: &str) -> PipedTerminal {
    let target = if app.get_webview_window(crate::windows::TALK).is_some() {
        crate::windows::TALK
    } else {
        crate::windows::BOARD
    };
    let session = new_session();
    let pane = Arc::new(Pane::new(target, STEP_SIZE));
    let stop = Arc::new(AtomicBool::new(false));
    app.state::<Terminals>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(session.clone(), piped(run, Arc::clone(&pane), Arc::clone(&stop)));
    let view = Arc::new(Mutex::new(View::new(language)));
    PipedTerminal { app: app.clone(), session, pane, stop, view }
}

/// The registry's entry for a terminal [`open_piped`] opens: nobody writes into it until a person is
/// let in ([`Terminals::typed_into`]), it has no pty, and ending it raises `stop`.
fn piped(run: i64, pane: Arc<Pane>, stop: Arc<AtomicBool>) -> Terminal {
    Terminal {
        folder: None,
        agent: None,
        frame: None,
        master: None,
        // Nothing is written into it: the sender's other end is gone, so a write is refused — until a
        // person is let in, which hands it a sender of its own (`Terminals::typed_into`).
        keys: mpsc::channel().0,
        killer: Box::new(AskToStop(stop)),
        pane,
        started_at: amenbo_core::time::Timestamp::now().to_rfc3339_z(),
        run: Some(run),
        run_step: None,
        read_only: true,
        running: true,
    }
}

/// **What a person writes into a clean-room step's terminal, read as the lines they send**
/// ([`PipedTerminal::typed_into`]) — kept from one write to the next, since a line is typed over many.
///
/// The pane writes what a terminal is given: the box under it pastes its text in the marks of a
/// bracketed paste and presses Enter after it (`app/src/talk/terminal.ts`), and a key pressed in the
/// terminal itself is its character. So a carriage return outside a paste sends the line, and a line
/// break inside one — a line feed, a carriage return, or the two together — is part of it. A backspace
/// takes back the last character, and every other control character and escape sequence — an arrow
/// key, say — is dropped: there is no line editor on the other side to read it. An empty line is not
/// sent.
///
/// **Ctrl-D outside a paste is the person ending the conversation**, as it ends what a terminal is
/// given: the line being written is sent, and nothing after it is read ([`Typed::ended`]). The pane's
/// press that ends the conversation writes it (`app/src/shell/TerminalPane.tsx`).
///
/// **Ctrl-C outside a paste is the person stopping the reply being written**, as it stops what runs in
/// a terminal ([`Typed::interrupted`]); the line being written is kept. The pane's press that stops
/// the reply writes it.
#[derive(Default)]
struct Typed {
    /// The line being written, as bytes — a character may be cut across two writes.
    line: Vec<u8>,
    /// Whether what is being read is inside a bracketed paste.
    pasting: bool,
    /// Whether the byte before was a carriage return inside a paste, so a line feed after it is the
    /// same line break.
    after_cr: bool,
    /// Where an escape sequence that started in an earlier write has got to.
    escape: Vec<u8>,
    /// Whether the person has ended the conversation (Ctrl-D): the agent's input is to be closed.
    ended: bool,
    /// Whether the person has asked, since this was last taken, for the reply being written to be
    /// stopped (Ctrl-C).
    interrupted: bool,
}

impl Typed {
    const PASTE_OPEN: &'static [u8] = b"\x1b[200~";
    const PASTE_CLOSE: &'static [u8] = b"\x1b[201~";

    /// Read `bytes`, and answer each line they sent, in order.
    fn sent(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut sent = Vec::new();
        for &b in bytes {
            if self.ended {
                break;
            }
            if b == 0x1b {
                // An escape that never finished — the Escape key, pressed alone — is dropped.
                self.escape.clear();
            }
            if !self.escape.is_empty() || b == 0x1b {
                self.escape.push(b);
                self.escaped();
                continue;
            }
            let after_cr = std::mem::replace(&mut self.after_cr, false);
            match b {
                b'\n' if self.pasting && after_cr => {}
                b'\r' | b'\n' if self.pasting => {
                    self.line.push(b'\n');
                    self.after_cr = b == b'\r';
                }
                b'\r' | 0x04 if !self.pasting => {
                    let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
                    if !line.trim().is_empty() {
                        sent.push(line);
                    }
                    self.ended = b == 0x04;
                }
                0x03 if !self.pasting => self.interrupted = true,
                0x7f | 0x08 if !self.pasting => {
                    let text = String::from_utf8_lossy(&self.line).into_owned();
                    let mut chars = text.chars();
                    chars.next_back();
                    self.line = chars.as_str().as_bytes().to_vec();
                }
                b'\t' => self.line.push(b),
                0..=0x1f | 0x7f => {}
                _ => self.line.push(b),
            }
        }
        sent
    }

    /// Settle the escape sequence read so far, once it is whole: a paste's marks open or close one,
    /// and any other sequence is dropped.
    fn escaped(&mut self) {
        let seq = &self.escape;
        let whole = match seq.len() {
            0 | 1 => false,
            // `ESC [` and `ESC O` lead a sequence ended by a final byte; any other is `ESC` and one byte.
            2 => !matches!(seq[1], b'[' | b'O'),
            _ => (0x40..=0x7e).contains(&seq[seq.len() - 1]),
        };
        if !whole {
            return;
        }
        if seq == Self::PASTE_OPEN {
            self.pasting = true;
        } else if seq == Self::PASTE_CLOSE {
            self.pasting = false;
        }
        self.escape.clear();
    }
}

/// The way a terminal opened by [`open_piped`] is ended: it raises the flag its caller stops the
/// program by, since the program is the caller's and not the terminal's.
#[derive(Debug, Clone)]
struct AskToStop(Arc<AtomicBool>);

impl ChildKiller for AskToStop {
    fn kill(&mut self) -> std::io::Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

/// A terminal opened by [`open_piped`] — what its caller draws the program's output in.
pub struct PipedTerminal {
    app: tauri::AppHandle,
    /// The session its terminal is, for the run's pane to take up.
    pub session: String,
    pane: Arc<Pane>,
    stop: Arc<AtomicBool>,
    /// What has been read of the program's output, for what it printed last to be drawn once it ends.
    view: Arc<Mutex<View>>,
}

/// Draw `bytes` in the terminal `session` shows in `pane`.
fn draw_piped(app: &tauri::AppHandle, session: &str, pane: &Pane, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let target = pane.keep(bytes);
    let chunk = PtyChunkDto {
        session: session.to_string(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    let _ = app.emit_to(target.as_str(), OUTPUT_EVENT, chunk);
}

impl PipedTerminal {
    /// **What draws a chunk of the program's output in the terminal**, as it is read: the agent's
    /// stream-json lines put into the lines a person reads — the sentence it is writing as it is
    /// written, each tool with what it was handed and how it came out, what it was refused and why, and
    /// what the turn cost ([`View`]). Each line drawn ends in a carriage return and a line feed, as a
    /// pty's line discipline would end it.
    pub fn echo(&self) -> impl FnMut(&[u8]) + Send + 'static {
        let (app, session, pane) = (self.app.clone(), self.session.clone(), Arc::clone(&self.pane));
        let view = Arc::clone(&self.view);
        move |read: &[u8]| {
            let bytes = view.lock().unwrap_or_else(PoisonError::into_inner).read(read);
            draw_piped(&app, &session, &pane, &bytes);
        }
    }

    /// Whether the terminal has been ended and the program is to be stopped.
    pub fn stop_asked(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// **Let the person write into the terminal, each line they send handed to the program as a
    /// message** (`AMB-D-1227`) — for a clean-room step that waits for a person, whose agent reads
    /// what it is told on `input`. What the pane writes is read as a terminal would read it
    /// ([`Typed`]), and each line sent goes to
    /// [`Input::say`](amenbo_core::ops::automation_clean_room::Input::say). The person ending the
    /// conversation ([`Typed::ended`]) closes the input, and the agent ends after the turn it is in —
    /// the run going on. The person stopping the reply ([`Typed::interrupted`]) asks the agent to stop
    /// the turn it is in ([`Input::interrupt`](amenbo_core::ops::automation_clean_room::Input::interrupt)),
    /// and it waits for the next line — neither the program nor the run is stopped (`AMB-D-1154`).
    /// Once the program ends, nobody writes into it again ([`PipedTerminal::ended`]).
    pub fn typed_into(&self, input: amenbo_core::ops::automation_clean_room::Input) {
        let (keys, typed) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut read = Typed::default();
            for bytes in typed {
                for line in read.sent(&bytes) {
                    if !input.say(&line) {
                        return;
                    }
                }
                if std::mem::take(&mut read.interrupted) && !input.interrupt() {
                    return;
                }
                if read.ended {
                    input.close();
                    return;
                }
            }
        });
        self.app.state::<Terminals>().typed_into(&self.session, keys);
    }

    /// **Take the terminal away** — for a program that could not be started, which has nothing to draw:
    /// why it could not be is kept on its step instead.
    pub fn discard(self) {
        self.app.state::<Terminals>().0.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.session);
    }

    /// **The program has ended**, with `code` where it exited by itself: the terminal is kept, ended,
    /// for the run's pane to read what it wrote, and the pane is told it closed. Nobody writes into it
    /// from here on, the person of a step that waited for one among them.
    pub fn ended(self, code: Option<i32>) {
        let rest = self.view.lock().unwrap_or_else(PoisonError::into_inner).finish();
        draw_piped(&self.app, &self.session, &self.pane, &rest);
        self.app.state::<Terminals>().piped_ended(&self.session);
        let ending = PtyClosedDto { session: self.session, code, no_way_back: false };
        let _ = self.app.emit_to(self.pane.target().as_str(), CLOSED_EVENT, ending);
    }
}

/// A script step's program, started on its terminal by [`open_script`] — what its caller waits on.
pub struct ScriptTerminal {
    /// The session its terminal is, for the run's pane to take up.
    pub session: String,
    /// The program's process id, which its group is taken by
    /// ([`amenbo_core::sys::ProcessGroup::adopt`]). `None` where the OS did not say.
    pub pid: Option<u32>,
    child: SharedChild,
    pane: Arc<Pane>,
    drained: Arc<AtomicBool>,
}

impl ScriptTerminal {
    /// What the program ended with, or `None` while it runs.
    pub fn exited(&self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self.child.lock().unwrap_or_else(PoisonError::into_inner).try_wait()?;
        Ok(status.as_ref().map(exit_status))
    }

    /// **The end of what it wrote**, escape sequences and all, once its terminal has been read to its
    /// end. A child the program left running may still hold the terminal open, so the terminal is
    /// waited for only until `deadline`, and what has been read by then is what is answered.
    pub fn output_until(&self, deadline: std::time::Instant) -> Vec<u8> {
        while !self.drained.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(REAP_EVERY);
        }
        self.pane.recent.lock().unwrap_or_else(PoisonError::into_inner).bytes()
    }
}

/// A terminal's program's ending, in the shape the rest of the process reads one in.
///
/// A program a signal ended is said by the signal's name, and is read back to its number by asking the
/// OS for each number's name in turn. One whose name the OS does not give back is read as exit code 1,
/// which is the code the terminal said beside the name.
#[cfg(unix)]
fn exit_status(status: &portable_pty::ExitStatus) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt as _;
    let Some(name) = status.signal() else {
        return std::process::ExitStatus::from_raw(i32::try_from(status.exit_code() & 0xff).unwrap_or(1) << 8);
    };
    let numbered = (1..64).find(|&signal| {
        // SAFETY: `strsignal` answers a string it owns, or null; it is read before the next call.
        let named = unsafe { libc::strsignal(signal) };
        // SAFETY: a non-null answer from `strsignal` is a NUL-terminated string.
        !named.is_null() && unsafe { std::ffi::CStr::from_ptr(named) }.to_string_lossy() == name
    });
    std::process::ExitStatus::from_raw(numbered.unwrap_or(1 << 8))
}

/// The Windows form of [`exit_status`]: the code is the whole of an ending there.
#[cfg(windows)]
fn exit_status(status: &portable_pty::ExitStatus) -> std::process::ExitStatus {
    use std::os::windows::process::ExitStatusExt as _;
    std::process::ExitStatus::from_raw(status.exit_code())
}

/// End the program in a terminal, and forget the session.
///
/// **It is the only way out.** A pane going away leaves the terminal running — that is a pane moving
/// between windows or pages, and the session is not the pane (`AMB-D-753`) — so short of this, a
/// terminal ends when the program in it decides to, which is the one thing a runaway will not do.
///
/// The registry entry is dropped here rather than left for the drain to clear, so a second close says
/// the terminal is gone instead of trying to kill it twice. The drain ends on its own once the program
/// does, and emits the close the pane listens for: what is on the screen stays as it is, which is what
/// a terminal ends with.
///
/// A terminal kept after its program ended ([`Terminal::ended`]) is only dropped: there is nothing
/// left to kill.
#[tauri::command]
pub fn pty_close(terminals: tauri::State<'_, Terminals>, session: String) -> Result<(), CmdError> {
    let mut terminal = terminals
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&session)
        .ok_or_else(|| gone(&session))?;
    if terminal.ended() {
        return Ok(());
    }
    terminal.killer.kill().map_err(failed)
}

/// Send what was typed into the pane to the terminal. `data` is the text the emulator produced for
/// the key press, escape sequences and all, and its bytes go through untouched. A terminal nobody
/// writes into ([`Terminal::read_only`]) refuses it.
#[tauri::command]
pub fn pty_write(
    terminals: tauri::State<'_, Terminals>,
    session: String,
    data: String,
) -> Result<(), CmdError> {
    terminals.writable(&session)?;
    let keys = terminals.keys(&session).ok_or_else(|| gone(&session))?;
    if let Some(pane) = terminals.pane(&session) {
        pane.typed();
    }
    keys.send(data.into_bytes()).map_err(|_| stopped())
}

/// The refusal for writing into a terminal nobody writes into — a script step's ([`open_script`]).
fn read_only(session: &str) -> CmdError {
    CmdError::coded(
        "pty_read_only",
        "Nothing can be written into this terminal.",
        serde_json::json!({ "session": session }),
    )
}

/// The refusal for a terminal that is still open but no longer takes keystrokes — its writing thread
/// met a write that failed ([`write_keys`]).
fn stopped() -> CmdError {
    failed("the terminal no longer takes keystrokes")
}

/// Send the opening sentence this pane is still owed, now that a person has pressed Enter in it.
///
/// **The press is what makes this safe.** Everything the hand-over withholds a newline for is one
/// question — is that an input box, or a program's own first question — and a person sending
/// something of their own into a box they can see settles it (`AMB-D-805`). So this is the one place
/// the sentence goes in with the newline that submits it ([`crate::handover::paste_owed`]).
///
/// **The newline follows the paste, not inside it.** Written together, a provider that reads a quick
/// return as part of what was pasted kept the sentence in its box unsent (Gemini CLI,
/// [`crate::handover::SUBMIT_AFTER`]). The wait is on a thread of its own: this command answers on
/// the main thread, and a pause there is the whole window standing still.
///
/// **It is asked on every eligible press and answers once.** Which press that is belongs to the pane
/// drawing the terminal, which is where a key is; whether anything is owed belongs here, where the
/// two things that settle it are:
///
/// - the pane has been briefed, and the sentence is not owed however it got there. The fact outranks
///   the screen and outranks this — an agent that ran `amenbo agent` has the canon, and a second copy
///   arriving in its input box would be Amenbo talking over the person's own first message;
/// - nothing is left to send, because the hand-over got through, the sentence rode in on the command
///   line, or an earlier press already sent it ([`Pane::take_unsent`]).
///
/// **A pane that has merely spoken is not one that has been briefed.** An agent saying anything at
/// all is not the answer — what is owed is a narrower question, and only the one verb settles it.
///
/// **Nothing comes back but whether the terminal was there.** Whether the sentence went used to be
/// answered here, for a row above the pane that said a sentence was sitting in an input box and had
/// to stop saying it once the sending happened. That row now carries the pane's name and nothing else
/// (`AMB-D-862`), so there is no notice left to take back and no reader for the answer. A press that
/// turned out to need nothing is not a failure either. Only a terminal that is not there at all is
/// refused, the same way a write to one is.
#[tauri::command]
pub fn pty_brief(
    app: tauri::AppHandle,
    terminals: tauri::State<'_, Terminals>,
    session: String,
) -> Result<(), CmdError> {
    let (keys, instruction) = {
        let open = terminals.0.lock().unwrap_or_else(PoisonError::into_inner);
        let terminal = open.get(&session).ok_or_else(|| gone(&session))?;
        if terminal.pane.briefed() {
            return Ok(());
        }
        let Some(instruction) = terminal.pane.take_unsent() else { return Ok(()) };
        (terminal.keys.clone(), instruction)
    };
    keys.send(crate::handover::paste_owed(&instruction)).map_err(|_| stopped())?;
    std::thread::spawn(move || {
        std::thread::sleep(crate::handover::SUBMIT_AFTER);
        // A terminal that ended in the meantime has nothing left to send into.
        app.state::<Terminals>().send(&session, crate::handover::SUBMIT.to_vec());
    });
    Ok(())
}

/// The line to type into a pane running `agent` to have it call itself `name`, or `None` where there
/// is nothing to type — no agent in the pane, one Amenbo has no launch row for, or one whose product
/// has no rename command of its own ([`amenbo_core::harness::Rename`]).
///
/// The name is cut to what the provider takes rather than sent to be refused: Copilot answers a name
/// over its bound with an error and keeps the name it had. Amenbo's own names are already shorter
/// than every bound in the table (`amenbo_core::frames::NAME_LIMIT`), so this is what keeps that true
/// when a row is added rather than what it costs today.
fn rename_line(agent: Option<&str>, name: &str) -> Option<String> {
    let rename = agent.and_then(amenbo_core::harness::find_launch)?.rename.as_ref()?;
    let name = match rename.limit {
        Some(limit) => name.chars().take(limit).collect::<String>(),
        None => name.to_owned(),
    };
    Some(format!("{} {name}", rename.command))
}

/// Tell the provider running in this pane that the pane is now called `name`.
///
/// **The card is the name and this is the copy.** Amenbo's own name for the frame is settled before
/// this is called and is not waiting on it (`crate::frames`); what this does is put the provider's
/// own rename command in the pane the way a person would type it, so the provider's list of sessions
/// says the same thing the row above the pane does (`AMB-D-872`).
///
/// **Nothing happens for a provider with no such command.** OpenCode and Gemini CLI have none, and a
/// line typed at them goes to the model as a sentence and is answered as one
/// ([`amenbo_core::harness::Rename`]) — so those, and a pane running no agent at all, are answered
/// with nothing done rather than with a refusal. Only a session id naming no terminal is refused.
///
/// **It answers before the name is anywhere.** What follows is a wait — for the opening sentence to
/// be out of the input box, and for the pane to stand still — and the caller has nothing to do with
/// it: the name it asked for is already on the frame, and this is the copy catching up.
#[tauri::command]
pub fn pty_rename(
    app: tauri::AppHandle,
    terminals: tauri::State<'_, Terminals>,
    session: String,
    name: String,
) -> Result<(), CmdError> {
    let (line, pane) = {
        let open = terminals.0.lock().unwrap_or_else(PoisonError::into_inner);
        let terminal = open.get(&session).ok_or_else(|| gone(&session))?;
        let Some(line) = rename_line(terminal.agent.as_deref(), &name) else { return Ok(()) };
        (line, Arc::clone(&terminal.pane))
    };
    if pane.rename_to(line) {
        rename_pane(app, session, pane);
    }
    Ok(())
}

/// Tell the terminal how large the pane is now, in characters.
///
/// This is what a program inside it reads when it asks the terminal its size, and what it is woken
/// by when that changes — so a TUI reflows to the new width because of this call, not because the
/// pane redrew.
#[tauri::command]
pub fn pty_resize(
    terminals: tauri::State<'_, Terminals>,
    session: String,
    cols: u16,
    rows: u16,
) -> Result<(), CmdError> {
    let open = terminals.0.lock().unwrap_or_else(PoisonError::into_inner);
    let terminal = open.get(&session).ok_or_else(|| gone(&session))?;
    // A terminal whose program has ended has nothing to reflow, and a run opened for a size nothing
    // will write at is a fold the next pane would be handed for nothing. A program that was not
    // started on a pty (`open_piped`) writes at no size at all.
    let Some(master) = &terminal.master else {
        return Ok(());
    };
    master
        .resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(failed)?;
    // Said only once the terminal took it. What follows is kept as a run of its own, and a run opened
    // for a size the program is not writing to would hand the next pane a fold that never happened.
    terminal.pane.resized((cols, rows));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    use portable_pty::CommandBuilder;

    /// The size a pane opens a terminal at, for a test that is not about the size.
    const OPENED_AT: Size = (80, 24);

    #[test]
    fn a_script_s_ending_reads_as_the_code_it_exited_with() {
        assert_eq!(exit_status(&portable_pty::ExitStatus::with_exit_code(0)).code(), Some(0));
        assert_eq!(exit_status(&portable_pty::ExitStatus::with_exit_code(3)).code(), Some(3));
        assert!(!exit_status(&portable_pty::ExitStatus::with_exit_code(3)).success());
    }

    #[cfg(unix)]
    #[test]
    fn a_script_a_signal_ended_reads_as_that_signal() {
        use std::os::unix::process::ExitStatusExt as _;
        // The name the terminal says it by is the OS's own, as `strsignal` gives it.
        // SAFETY: `strsignal` answers a NUL-terminated string it owns, read before the next call.
        let name = unsafe { std::ffi::CStr::from_ptr(libc::strsignal(libc::SIGKILL)) }
            .to_string_lossy()
            .into_owned();
        let status = exit_status(&portable_pty::ExitStatus::with_signal(&name));
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert_eq!(status.code(), None);
    }

    /// A step placed on a model starts its agent with that model named on the line, over the model the
    /// agent was last chosen for (`AMB-T-5763`).
    #[test]
    fn a_step_placed_on_a_model_is_started_on_it() {
        let started = started_as(
            "claude-code",
            model_to_open_on(Some("sonnet"), None),
            Some(Handle::New("0b9c1c1e-0000-4000-8000-000000000000")),
            Some("the step's own text"),
        )
        .expect("claude code is catalogued");
        // Each word of the line is quoted for the shell, so the quotes are taken off before reading it.
        let unquoted = started.line.replace(['\'', '"'], "");
        assert!(unquoted.contains("--model sonnet"), "{}", started.line);
        assert_eq!(started.model.as_deref(), Some("sonnet"));
        // Where the step was placed on none, a pane's own model is the one it goes back on.
        assert_eq!(model_to_open_on(None, Some("opus")), Some("opus"));
        assert_eq!(model_to_open_on(Some("sonnet"), Some("opus")), Some("sonnet"));
    }

    /// The line typed into a pane says the provider's own rename command, and only for a provider
    /// that has one.
    ///
    /// **The two with none are the test the money is on.** OpenCode and Gemini CLI read `/rename` as
    /// a sentence and answer it, which is a turn and tokens spent on Amenbo talking to itself
    /// (`AMB-T-4652`).
    #[test]
    fn only_a_provider_with_a_rename_command_is_typed_at() {
        assert_eq!(
            rename_line(Some("claude-code"), "the migration").as_deref(),
            Some("/rename the migration")
        );
        for id in ["opencode", "gemini-cli"] {
            assert_eq!(rename_line(Some(id), "the migration"), None, "{id}");
        }
        // A pane running no agent at all, and one running something Amenbo has no row for.
        assert_eq!(rename_line(None, "the migration"), None);
        assert_eq!(rename_line(Some("a-shell-somebody-registered"), "the migration"), None);
    }

    /// A name longer than the provider takes is cut to what it takes, in characters.
    ///
    /// Copilot is the only row with a bound, and it answers a name over it with an error and keeps
    /// the name it had — so a name that reached it whole would leave the provider showing the *old*
    /// name while Amenbo showed the new one.
    #[test]
    fn a_name_over_the_providers_bound_is_cut_to_it_on_a_character() {
        let long = "の".repeat(120);
        let line = rename_line(Some("github-copilot"), &long).expect("copilot renames");
        let name = line.strip_prefix("/rename ").expect("the command's own line");
        assert_eq!(name.chars().count(), 100, "cut to the bound the measurement found");
        assert_eq!(name, "の".repeat(100), "and cut on a character, not on a byte");
        // The rows with no bound are handed the name whole.
        let claude = rename_line(Some("claude-code"), &long).expect("claude code renames");
        assert_eq!(claude.strip_prefix("/rename ").map(str::chars).map(Iterator::count), Some(120));
    }

    /// One thread carries the names, and the newest name is the one it carries next.
    ///
    /// A rename waits for the pane to stand still, which can be as long as an agent's answer — long
    /// enough for a person to rename the pane again. Two threads pasting into one input box would
    /// put both names in it (`AMB-D-872`).
    #[test]
    fn a_second_naming_replaces_what_the_thread_carries_rather_than_starting_one() {
        let pane = Pane::new("main", OPENED_AT);

        assert!(pane.rename_to("/rename first".to_owned()), "nothing was carrying names yet");
        assert!(!pane.rename_to("/rename second".to_owned()), "a thread is already on it");
        assert!(!pane.rename_to("/rename third".to_owned()));

        assert_eq!(pane.next_rename().as_deref(), Some("/rename third"), "the newest name");
        assert_eq!(pane.next_rename(), None, "and nothing behind it");
        // The thread is down, so the naming after that starts one again.
        assert!(pane.rename_to("/rename fourth".to_owned()));
    }

    /// And the name being carried is put down the moment that newer one arrives.
    ///
    /// **Without this the wait outlives what it is waiting for.** A rename into a pane holding a
    /// question waits for the question to go — up to ten minutes — and a person who renames the pane
    /// again in that window would have the old name typed at the provider when it finally does
    /// (`AMB-D-872`, `crate::handover::Handover::Overtaken`).
    #[test]
    fn a_pane_says_when_a_newer_name_is_waiting_for_it() {
        let pane = Pane::new("main", OPENED_AT);
        assert!(!pane.rename_owed(), "nothing has been asked for");

        assert!(pane.rename_to("/rename first".to_owned()));
        assert!(pane.rename_owed(), "the name the thread is about to take");
        assert_eq!(pane.next_rename().as_deref(), Some("/rename first"));
        assert!(!pane.rename_owed(), "and nothing behind it while that one is carried");

        // The thread is still running — `next_rename` handed one out — so this queues rather than
        // starting a second, and it is what says the carry in flight is already behind.
        assert!(!pane.rename_to("/rename second".to_owned()));
        assert!(pane.rename_owed());
    }

    /// A pane still being handed its opening sentence is not one a rename may type into.
    ///
    /// Both of them paste into a screen that has stood still, so both could pick the same one — and
    /// what a person would then press Enter on is a single line made of two.
    #[test]
    fn the_opening_sentence_has_the_input_box_until_it_is_out_of_it() {
        let pane = Pane::new("main", OPENED_AT);
        assert!(!pane.opening(), "a pane nothing was handed");

        pane.handing_over(true);
        assert!(pane.opening(), "while the thread is on it");
        pane.handing_over(false);
        assert!(!pane.opening());

        // And the sentence left in the box holds it just as the thread did: it is sitting there
        // waiting for a person's Enter, and a rename pasted after it would go out behind it.
        pane.leave("Before you act on any request".to_owned());
        assert!(pane.opening(), "while the sentence is in the box");
        assert!(pane.take_unsent().is_some());
        assert!(!pane.opening(), "and it is free once the sentence has gone");
    }

    /// The bytes of every run a pane was handed, back in one piece — for the tests that are asking
    /// what was kept rather than how it was cut.
    fn run_bytes(replay: &[PtyReplayDto]) -> Vec<u8> {
        replay
            .iter()
            .flat_map(|run| {
                base64::engine::general_purpose::STANDARD
                    .decode(&run.base64)
                    .expect("a run this process encoded")
            })
            .collect()
    }

    /// The tail a pane adopting a session is given never outgrows its cap, however much the
    /// program in the terminal writes — a `yes` left running is the case, and a buffer that grew
    /// with it would be this process's memory going with it.
    #[test]
    fn what_is_kept_for_the_next_pane_stops_at_the_cap() {
        let pane = Pane::new("main", OPENED_AT);
        for _ in 0..8 {
            pane.keep(&vec![b'x'; RECENT / 2]);
        }
        assert_eq!(run_bytes(&pane.adopt("main").replay).len(), RECENT);
    }

    /// And what it keeps is the *end* of the output, not the start: what a pane has to draw is
    /// where the terminal is now, and the prompt it is sitting on is the last thing written.
    #[test]
    fn what_is_kept_is_the_end_of_the_output() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(&vec![b'o'; RECENT]);
        pane.keep(b"$ ");
        let kept = run_bytes(&pane.adopt("main").replay);
        assert_eq!(kept.len(), RECENT);
        assert_eq!(&kept[kept.len() - 2..], b"$ ");
    }

    /// The tail is handed over in the runs it was written in, each carrying the size it was written
    /// at. A pane reading the whole of it at one size would fold everything written before the last
    /// resize in the wrong places (`AMB-T-4516`).
    #[test]
    fn the_tail_is_cut_where_the_size_changed() {
        let pane = Pane::new("main", (110, 30));
        pane.keep(b"wide");
        pane.resized((26, 30));
        pane.keep(b"narrow");

        let replay = pane.adopt("main").replay;
        assert_eq!(
            replay
                .iter()
                .map(|run| (run.cols, run.rows, run_bytes(std::slice::from_ref(run))))
                .collect::<Vec<_>>(),
            vec![
                (110, 30, b"wide".to_vec()),
                (26, 30, b"narrow".to_vec()),
            ]
        );
    }

    /// A size the terminal is already at opens no run. Chunks arrive by the hundred and a resize is
    /// rare, so the common tail is one run and stays one.
    #[test]
    fn writing_on_at_the_same_size_stays_one_run() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"one");
        pane.resized(OPENED_AT);
        pane.keep(b"two");
        let replay = pane.adopt("main").replay;
        assert_eq!(replay.len(), 1);
        assert_eq!(run_bytes(&replay), b"onetwo".to_vec());
    }

    /// The cap falls on the tail rather than on a run: the oldest run goes first and whole runs fall
    /// away with it, so a terminal resized often keeps the same quarter of a megabyte as one never
    /// resized. What is left is still each at the size it was written at.
    #[test]
    fn the_cap_drops_the_oldest_runs_first() {
        let pane = Pane::new("main", (110, 30));
        pane.keep(&vec![b'o'; RECENT]);
        pane.resized((26, 30));
        pane.keep(&vec![b'n'; RECENT]);

        let replay = pane.adopt("main").replay;
        assert_eq!(replay.len(), 1, "the wide run is wholly out of the tail");
        assert_eq!((replay[0].cols, replay[0].rows), (26, 30));
        assert_eq!(run_bytes(&replay).len(), RECENT);
    }

    /// What the pane draws is the screen, not the bytes it was drawn with. A program that writes its
    /// own escape sequences between the characters it lays down has still drawn the characters, and
    /// that is what the hand-over looks for ([`crate::handover`]).
    #[test]
    fn the_screen_holds_what_was_drawn_rather_than_what_drew_it() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"> Before you \x1b[1mact\x1b[0m");

        let look = pane.look();
        assert_eq!(look.drawn, "> Before you act", "the colour is not on the screen");
        assert!(
            look.tail.windows(3).any(|w| w == b"\x1b[1"),
            "and the tail still carries every byte, which is what a pane adopting this replays"
        );
    }

    /// **A program that wipes its screen as it ends leaves what it wiped to be kept**: the error the
    /// step fell on comes first, then the lines it printed on the way out ([`Drawn::kept`]).
    #[test]
    fn a_screen_wiped_as_its_program_ends_is_kept_with_what_it_wiped() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"uploading v2.4.0\r\nError: upload failed (HTTP 503)\r\n> ");
        pane.keep(b"\x1b[2J\x1b[3J\x1b[HResume this session with:\r\nclaude --resume 1");

        let kept = pane.screen();
        let error = kept.find("Error: upload failed (HTTP 503)").expect("the error is kept");
        let resume = kept.find("Resume this session with:").expect("and what it printed after");
        assert!(error < resume, "{kept}");
        assert!(!pane.look().drawn.contains("Error"), "the screen itself is what it is now");
    }

    /// **What a step's program pushed off the top before it wiped the screen is kept too.** An agent
    /// that answered with the error and then opened a list of commands under it has pushed the
    /// error off the screen; the screen alone, as it stood at the wipe, no longer held it.
    #[test]
    fn a_step_keeps_what_scrolled_off_before_its_program_wiped_the_screen() {
        let pane = Pane::of_step("main", OPENED_AT);
        pane.keep(b"Error: upload failed (HTTP 503)\r\n");
        for n in 0..40 {
            pane.keep(format!("/command-{n}\r\n").as_bytes());
        }
        assert!(!pane.look().drawn.contains("Error"), "the error is off the screen");
        pane.keep(b"\x1b[2J\x1b[3J\x1b[HResume this session with:\r\nclaude --resume 1");

        let kept = pane.screen();
        let error = kept.find("Error: upload failed (HTTP 503)").expect("the error is kept");
        let first = kept.find("/command-0\n").expect("so is every row after it");
        let resume = kept.find("Resume this session with:").expect("and what it printed after");
        assert!(error < first && first < resume, "{kept}");
        assert!(kept.contains("/command-39"), "{kept}");
    }

    /// A step's program that ends without wiping its screen leaves what scrolled off it as well as
    /// the screen, in the order it wrote them.
    #[test]
    fn a_step_keeps_what_scrolled_off_a_screen_it_never_wiped() {
        let pane = Pane::of_step("main", OPENED_AT);
        pane.keep(b"Error: upload failed (HTTP 503)\r\n");
        for n in 0..40 {
            pane.keep(format!("line {n}\r\n").as_bytes());
        }

        let kept = pane.screen();
        assert!(kept.starts_with("Error: upload failed (HTTP 503)\nline 0\n"), "{kept}");
        assert!(kept.ends_with("line 39"), "{kept}");
        assert!(!pane.look().drawn.contains("Error"), "the screen itself is still only the screen");
    }

    /// **The rows an agent writes over as it opens its list of commands are kept**, where a person
    /// started typing `/exit` at the answer it had finished drawing. The list is drawn by moving the
    /// cursor back up over the answer, so the answer neither scrolls off nor is on the screen the
    /// wipe finds; it is what the person was reading as they typed ([`Drawn::typed`]).
    #[test]
    fn a_step_keeps_the_rows_written_over_after_a_person_started_to_type() {
        let pane = Pane::of_step("main", OPENED_AT);
        pane.keep(b"reply with: Error: upload failed (HTTP 503)\r\n");
        pane.keep(b"Error: upload failed (HTTP 503)\r\nCooked for 4s\r\n> ");
        pane.last_output.store(since_epoch_ms() - 5 * SETTLED_MS, Ordering::Relaxed);
        pane.typed();
        pane.keep(b"\x1b[2A\r\x1b[2K> /\r\n\x1b[2K/exit\r\n/context");
        pane.typed();
        assert!(!pane.look().drawn.contains("Cooked"), "the list wrote over the answer");
        pane.keep(b"\x1b[2J\x1b[3J\x1b[HResume this session with:\r\nclaude --resume 1");

        let kept = pane.screen();
        let asked = kept.find("reply with:").expect("what it was asked is kept");
        let error = kept.find("\nError: upload failed (HTTP 503)\nCooked for 4s").expect("so is the answer");
        let list = kept.find("/exit").expect("and the list written over it");
        let resume = kept.find("Resume this session with:").expect("and what it printed as it ended");
        assert!(asked < error && error < list && list < resume, "{kept}");
        assert_eq!(kept.matches("reply with:").count(), 1, "a row both moments hold is kept once: {kept}");
    }

    /// A key pressed while the terminal is still writing is not a person starting to read what it
    /// drew, and what was on the screen then is not held on to.
    #[test]
    fn a_key_pressed_while_the_terminal_writes_holds_nothing() {
        let pane = Pane::of_step("main", OPENED_AT);
        pane.keep(b"thinking 1s\r\n> ");
        pane.typed();
        pane.keep(b"\x1b[1A\r\x1b[2Kdone\r\n> ");

        assert!(!pane.screen().contains("thinking"), "{}", pane.screen());
    }

    /// Rows two moments both hold are written once, rows only the earlier one held stay where they
    /// stood, and rows that had scrolled away before the later one stay in front ([`fold_in`]).
    #[test]
    fn folding_in_keeps_each_row_once_and_in_its_place() {
        assert_eq!(fold_in("a\nb\nerror", "b\n> /\n/exit"), "a\nb\nerror\n> /\n/exit");
        assert_eq!(fold_in("a\nbox\nerror", "a\nbox\nlist"), "a\nbox\nerror\nlist");
        assert_eq!(fold_in("a\nb", ""), "a\nb");
    }

    /// Clearing what scrolled off and then the screen is one wipe: what is kept is everything written
    /// before the first, not the screen the second found.
    #[test]
    fn two_wipes_one_after_the_other_keep_what_the_first_found() {
        let pane = Pane::of_step("main", OPENED_AT);
        pane.keep(b"Error: upload failed (HTTP 503)\r\n");
        for n in 0..40 {
            pane.keep(format!("line {n}\r\n").as_bytes());
        }
        pane.keep(b"\x1b[3J\x1b[2J\x1b[Hbye");

        let kept = pane.screen();
        assert!(kept.starts_with("Error: upload failed (HTTP 503)\n"), "{kept}");
        assert!(kept.ends_with("bye"), "{kept}");
    }

    /// A program that clears its screen and draws as much again is redrawing, and the screen it
    /// cleared is an older copy of the one it drew: only the screen as it stands is kept.
    #[test]
    fn a_screen_cleared_and_drawn_again_is_kept_as_it_stands() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"frame one\r\nstatus");
        pane.keep(b"\x1b[2J\x1b[Hframe two\r\nstatus");

        let kept = pane.screen();
        assert!(kept.contains("frame two"));
        assert!(!kept.contains("frame one"), "{kept}");
    }

    /// A pane measured before the window has laid out. The emulator has no cell to draw in and
    /// takes no zero, so the size is held at one until the pane says what it really is.
    #[test]
    fn a_pane_opened_or_resized_at_no_size_still_draws() {
        let pane = Pane::new("main", (0, 0));
        pane.keep(b"x");
        pane.resized((0, 0));
        pane.keep(b"y");
        pane.resized(OPENED_AT);
        pane.keep(b"drawn");

        assert!(pane.look().drawn.contains("drawn"));
    }

    /// A wide character folding on a screen one row high panicked vt100 0.16.2. The screen is started
    /// again and the pane goes on taking output, resizing and being looked at, rather than leaving
    /// its lock poisoned for the next resize to fall over.
    #[test]
    fn a_wide_character_on_a_screen_one_row_high_does_not_end_the_pane() {
        let inputs: [(Size, Vec<u8>); 4] = [
            ((80, 1), format!("{}あ", "a".repeat(79)).into_bytes()),
            ((40, 1), "日本語".repeat(30).into_bytes()),
            ((2, 1), "aあ".as_bytes().to_vec()),
            ((0, 0), "あ".as_bytes().to_vec()),
        ];
        for (at, bytes) in inputs {
            let pane = Pane::new("main", at);
            pane.keep(&bytes);
            pane.keep(b"x");
            pane.resized(OPENED_AT);
            pane.keep(b"after");

            assert!(pane.look().drawn.contains("after"), "{at:?}");
        }

        let pane = Pane::new("main", OPENED_AT);
        pane.resized((2, 1));
        pane.keep("日本語".as_bytes());
        pane.resized(OPENED_AT);
        pane.keep(b"after");
        assert!(pane.look().drawn.contains("after"));
    }

    /// A terminal nobody has written in yet hands over nothing at all — there is no run to read and
    /// no size to read it at, and a pane opens on the size it measures for itself.
    #[test]
    fn a_terminal_that_has_written_nothing_hands_over_no_runs() {
        let pane = Pane::new("main", OPENED_AT);
        assert!(pane.adopt("main").replay.is_empty());
    }

    /// One statement, as the drop box hands it over.
    fn said(statement: amenbo_core::session::Statement) -> amenbo_core::session::Said {
        amenbo_core::session::Said {
            name: "0001".to_string(),
            session: "s".to_string(),
            at: "2026-09-20T00:00:00Z".to_string(),
            cwd: None,
            statement,
        }
    }

    /// What a session said about itself outlives the window hearing it. The pane on the screen is
    /// told as it happens, and there may be no pane on the screen — so a pane coming up later asks,
    /// and is told the same thing (`AMB-T-5196`).
    #[test]
    fn a_pane_that_was_never_drawn_still_hands_over_its_name_and_its_records() {
        use amenbo_core::session::{Side, Statement};
        let pane = Pane::new("main", OPENED_AT);
        pane.take_in(&said(Statement::Name("first".to_string())));
        pane.take_in(&said(Statement::Made { side: Side::Task, id: 5197 }));
        pane.take_in(&said(Statement::Name("second".to_string())));
        pane.take_in(&said(Statement::Made { side: Side::Decision, id: 42 }));

        let adopted = pane.adopt("main");
        assert_eq!(adopted.name.as_deref(), Some("second"), "the last name, not the first");
        assert_eq!(
            adopted.made.iter().map(|one| (one.kind, one.id)).collect::<Vec<_>>(),
            vec![("task", 5197), ("decision", 42)],
            "in the order they were filed"
        );
    }

    /// One record is one entry however many times it arrives. The band under the pane counts
    /// commands that ran, and a number that went up twice for one `task add` is one nothing can
    /// stand behind (`AMB-D-897`).
    #[test]
    fn a_record_that_arrives_twice_is_handed_over_once() {
        use amenbo_core::session::{Side, Statement};
        let pane = Pane::new("main", OPENED_AT);
        pane.take_in(&said(Statement::Made { side: Side::Task, id: 7 }));
        pane.take_in(&said(Statement::Made { side: Side::Task, id: 7 }));
        pane.take_in(&said(Statement::Made { side: Side::Decision, id: 7 }));

        let adopted = pane.adopt("main");
        assert_eq!(
            adopted.made.iter().map(|one| (one.kind, one.id)).collect::<Vec<_>>(),
            vec![("task", 7), ("decision", 7)],
            "the same number in the two spaces is two records"
        );
    }

    /// A session that has said nothing about itself hands over nothing about itself. The pane still
    /// has a name where a person gave it one, and that name is not this call's to touch.
    #[test]
    fn a_session_that_never_named_itself_hands_over_no_name() {
        let pane = Pane::new("main", OPENED_AT);
        pane.take_in(&said(amenbo_core::session::Statement::Briefed));
        let adopted = pane.adopt("main");
        assert_eq!(adopted.name, None);
        assert!(adopted.made.is_empty());
        assert!(pane.briefed(), "and the one verb that was said is still kept");
    }

    /// The modes the program asked for come back however long ago it asked. Bracketed paste is
    /// requested once, in the first hundred bytes; a pane built after the tail has turned over reads
    /// nothing about it and pastes line by line instead (`AMB-T-4566`).
    #[test]
    fn the_modes_outlive_the_bytes_that_set_them() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"\x1b[?2004h\x1b[?1004h");
        pane.keep(&vec![b'x'; RECENT]);

        let replay = pane.adopt("main").replay;
        let tail = run_bytes(&replay[1..]);
        assert!(!tail.windows(8).any(|w| w == b"\x1b[?2004"), "the tail has turned over");
        assert_eq!(
            run_bytes(std::slice::from_ref(&replay[0])),
            b"\x1b[?1004h\x1b[?2004h".to_vec(),
            "and the modes are read back before it, lowest number first"
        );
    }

    /// Whether the pane will take a bracketed paste, off the same modes and outliving the same bytes.
    /// A program that has said nothing is one that gets nothing: the `ESC` that opens the brackets
    /// arrives as a key, and Cursor Agent reads it as cancel and ends (`AMB-T-5123`).
    #[test]
    fn a_pane_takes_a_bracketed_paste_once_the_program_has_asked_for_one() {
        let pane = Pane::new("main", OPENED_AT);
        let asked = || pane.recent.lock().expect("recent").modes.takes_paste();
        assert!(!asked(), "a program that has written nothing has asked for nothing");

        pane.keep(b"\x1b[?1004h");
        assert!(!asked(), "and another mode is not this one");

        pane.keep(b"\x1b[?2004h");
        assert!(asked());
        pane.keep(&vec![b'x'; RECENT]);
        assert!(asked(), "still, with the bytes that said so long out of the tail");

        pane.keep(b"\x1b[?2004l");
        assert!(!asked(), "and a program that turned it off again meant it");
    }

    /// The modes are handed over at the size the tail begins at. A run carrying no size would be
    /// read at whatever the pane measured for itself, which is not what the rest of the tail says.
    #[test]
    fn the_modes_are_read_at_the_size_the_tail_begins_at() {
        let pane = Pane::new("main", (110, 30));
        pane.keep(b"\x1b[?2004h");
        pane.resized((26, 30));
        pane.keep(b"narrow");

        let replay = pane.adopt("main").replay;
        assert_eq!((replay[0].cols, replay[0].rows), (110, 30));
    }

    /// The latest value of a mode is the one that comes back: a program that turned bracketed paste
    /// off meant it, and a pane put back into the mode it wanted three screens ago would paste
    /// differently from the terminal it is replacing.
    #[test]
    fn the_latest_value_of_a_mode_is_the_one_kept() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"\x1b[?2004h");
        pane.keep(b"\x1b[?2004l");
        pane.keep(&vec![b'x'; RECENT]);

        let replay = pane.adopt("main").replay;
        assert_eq!(
            run_bytes(std::slice::from_ref(&replay[0])),
            b"\x1b[?2004l".to_vec()
        );
    }

    /// A sequence split across two chunks is still read. A read ends wherever the kernel filled the
    /// buffer, so the `ESC` and the `h` arriving together is luck rather than a rule.
    #[test]
    fn a_mode_sequence_split_across_chunks_is_still_read() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"\x1b[?20");
        pane.keep(b"04h");
        pane.keep(&vec![b'x'; RECENT]);

        assert_eq!(
            run_bytes(std::slice::from_ref(&pane.adopt("main").replay[0])),
            b"\x1b[?2004h".to_vec()
        );
    }

    /// One sequence may name several modes, `;` apart — mouse reporting is asked for that way — and
    /// what is not a mode sequence at all is left alone. `ESC [ ? 2004 $ p` asks what a mode is set
    /// to, and `ESC [ 4 h` is not a private mode.
    #[test]
    fn several_modes_in_one_sequence_are_read_and_the_rest_is_not() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"\x1b[?1000;1006h\x1b[?2004$p\x1b[4h");
        pane.keep(&vec![b'x'; RECENT]);

        assert_eq!(
            run_bytes(std::slice::from_ref(&pane.adopt("main").replay[0])),
            b"\x1b[?1000h\x1b[?1006h".to_vec()
        );
    }

    /// A terminal that has written bytes but no mode sequence hands over its runs and nothing else.
    #[test]
    fn a_terminal_in_no_modes_gets_nothing_in_front_of_its_tail() {
        let pane = Pane::new("main", OPENED_AT);
        pane.keep(b"plain");
        let replay = pane.adopt("main").replay;
        assert_eq!(replay.len(), 1);
        assert_eq!(run_bytes(&replay), b"plain".to_vec());
    }

    /// A terminal opened without a frame is put back in its place by folder, so two of them running
    /// in one folder are told apart only by the order they come back in. Oldest first is what pairs
    /// them with the places they were opened in; a `HashMap`'s order would trade their contents at
    /// some splits and not others.
    #[test]
    fn the_sessions_come_back_in_the_order_they_were_started() {
        let at = |session: &str, started_at: &str| {
            (
                started_at.to_owned(),
                PtySessionDto {
                    session: session.into(),
                    folder: Some("/work/repo".into()),
                    agent: None,
                    frame: None,
                    run: None,
                    last_output: None,
                },
            )
        };
        let order = |open: Vec<(String, PtySessionDto)>| {
            in_open_order(open).into_iter().map(|one| one.session).collect::<Vec<_>>()
        };

        let newest_first = vec![
            at("c", "2026-08-24T00:00:02Z"),
            at("b", "2026-08-24T00:00:01Z"),
            at("a", "2026-08-24T00:00:00Z"),
        ];
        assert_eq!(order(newest_first), ["a", "b", "c"]);

        // Two panes opened in the same second still come back the same way round every time.
        let tied = vec![
            at("y", "2026-08-24T00:00:00Z"),
            at("x", "2026-08-24T00:00:00Z"),
        ];
        assert_eq!(order(tied), ["x", "y"]);
    }

    /// The window a session's chunks go to is the pane's to move, which is the whole of how a
    /// terminal changes windows without being restarted.
    #[test]
    fn adopting_a_session_sends_what_follows_to_the_new_window() {
        let pane = Pane::new(crate::windows::BOARD, OPENED_AT);
        assert_eq!(pane.keep(b"before"), crate::windows::BOARD);
        assert_eq!(run_bytes(&pane.adopt(crate::windows::TALK).replay), b"before".to_vec());
        assert_eq!(pane.keep(b"after"), crate::windows::TALK);
    }

    /// A filter that answers, whichever operating system the test is running on. What Windows does
    /// is what is being asserted, and it has to be assertable from the machine the code is written
    /// on — the alternative is a rule that is only ever exercised where nobody can watch it.
    fn asking() -> CursorQuery {
        CursorQuery {
            asked: true,
            held: Vec::new(),
        }
    }

    /// The query is answered and does not reach the pane. Both halves matter: unanswered, the
    /// program in the terminal never starts; passed on, the emulator answers it too and the second
    /// answer lands in the shell as typing.
    #[test]
    fn the_terminals_own_question_is_answered_and_not_drawn() {
        let (bytes, asked) = asking().take(b"hi\x1b[6nthere");
        assert_eq!(asked, 1);
        assert_eq!(&*bytes, b"hithere");
    }

    /// The last-output time moves on what the pane draws and on nothing else. A read that was only
    /// conhost asking where the cursor is leaves it where it was, so a step whose terminal is asked
    /// but writes nothing still reads as quiet.
    #[test]
    fn only_drawn_output_moves_the_last_output_time() {
        let pane = Pane::new("main", OPENED_AT);
        let mut cursor = asking();
        assert_eq!(pane.last_output(), None);

        let (bytes, asked, target) = keep_read(&pane, &mut cursor, b"\x1b[6n");
        assert!(bytes.is_empty());
        assert_eq!(asked, 1);
        assert_eq!(target, None);
        assert_eq!(pane.last_output(), None);

        let before = since_epoch_ms();
        let (_, _, target) = keep_read(&pane, &mut cursor, b"hi");
        assert_eq!(target.as_deref(), Some("main"));
        let heard = pane.last_output().expect("drawn output moves it");
        assert!(heard >= before);

        keep_read(&pane, &mut cursor, b"\x1b[6n");
        assert_eq!(pane.last_output(), Some(heard));
    }

    /// A read ends wherever the kernel filled the buffer, and four bytes are as splittable as any
    /// others. Half a query held back and rejoined is one query; half passed on would be both
    /// unanswered and drawn on the screen as garbage.
    #[test]
    fn a_question_split_across_two_reads_is_still_one_question() {
        let mut cursor = asking();

        let (first, asked) = cursor.take(b"hi\x1b[");
        assert_eq!(asked, 0);
        assert_eq!(&*first, b"hi", "the start of a question was drawn");

        let (second, asked) = cursor.take(b"6nthere");
        assert_eq!(asked, 1);
        assert_eq!(&*second, b"there");
    }

    /// What was held back only looked like a question. It has to come out whole on the next read,
    /// in front of what followed it — an escape sequence that lost its escape is drawn as text.
    #[test]
    fn what_was_held_back_comes_out_whole_when_it_turns_out_to_be_something_else() {
        let mut cursor = asking();

        let (first, _) = cursor.take(b"\x1b[");
        assert!(first.is_empty());

        let (second, asked) = cursor.take(b"1;1H");
        assert_eq!(asked, 0);
        assert_eq!(&*second, b"\x1b[1;1H");
    }

    /// Where nothing asks, nothing is taken out. A program on Unix that asks where the cursor is
    /// wants the real position, which only the emulator drawing the pane knows — this must reach it.
    #[cfg(unix)]
    #[test]
    fn a_programs_own_question_reaches_the_pane_untouched() {
        let (bytes, asked) = CursorQuery::new().take(b"hi\x1b[6nthere");
        assert_eq!(asked, 0);
        assert_eq!(&*bytes, b"hi\x1b[6nthere");
    }

    /// Read a terminal to its end and hand back everything that came out of it, as bytes.
    #[cfg(unix)]
    fn read_to_end(mut reader: Box<dyn Read + Send>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        out
    }

    /// The whole point of naming the session through the environment: the process started in the
    /// terminal is not the one that will write to the store. An agent runs `amenbo`, which is a
    /// grandchild at best, so a name that reached only the shell would name nothing that writes.
    ///
    /// Two levels deep is what is asserted, because that is where inheritance would break if the
    /// terminal were started with a cleared environment — the shell would still have what was set
    /// on it directly, and only its own children would come up empty.
    ///
    /// **The pane travels the same road and is a second name, not the same one** (`AMB-D-897`). A
    /// row saying which session made a task is held against the pane, which outlives the terminals
    /// opened in it, so both have to arrive and they have to arrive apart.
    #[cfg(unix)]
    #[test]
    fn the_session_name_reaches_a_grandchild() {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open a pty");

        let mut cmd = CommandBuilder::new("/bin/sh");
        // No newline in the output: the line discipline turns one into a carriage return and a line
        // feed, and the brackets are what makes the assertion exact rather than a substring of some
        // longer word the shell might print.
        cmd.args(["-c", r#"/bin/sh -c 'printf "[%s][%s]" "$AMENBO_SESSION" "$AMENBO_PANE"'"#]);
        cmd.env(SESSION_ENV, "a-session");
        cmd.env(PANE_ENV, "a-pane");

        let mut child = pair.slave.spawn_command(cmd).expect("start the shell");
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().expect("read the pty");
        let out = String::from_utf8_lossy(&read_to_end(reader)).into_owned();
        let _ = child.wait();

        assert!(
            out.contains("[a-session][a-pane]"),
            "the grandchild did not inherit the session name and the pane it is drawn in: {out:?}"
        );
    }

    /// A terminal put in `open` as [`spawn`] puts one, its program a shell that waits — what a test
    /// of the registry stands on. The program is handed back for the test to end.
    #[cfg(unix)]
    fn standing(
        open: &Terminals,
        session: &str,
        run: Option<i64>,
        read_only: bool,
    ) -> Box<dyn portable_pty::Child + Send + Sync> {
        let pair = native_pty_system()
            .openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
            .expect("open a pty");
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "sleep 30"]);
        let child = pair.slave.spawn_command(cmd).expect("start the shell");
        drop(pair.slave);
        let writer = pair.master.take_writer().expect("write to the pty");
        open.0.lock().unwrap().insert(
            session.to_owned(),
            Terminal {
                folder: None,
                agent: None,
                frame: None,
                master: Some(pair.master),
                keys: write_keys(session.to_owned(), writer),
                killer: child.clone_killer(),
                pane: Arc::new(Pane::new(crate::windows::BOARD, OPENED_AT)),
                started_at: String::new(),
                run,
                // An agent's step is numbered after its run here, so a test can tell which it read.
                run_step: run.filter(|_| !read_only).map(|run| run * 10),
                read_only,
                running: true,
            },
        );
        child
    }

    /// **A clean-room step's terminal is ended as any step's is** — the run's next step, or the run
    /// being over, takes it out of the registry — and ending it asks its caller to stop the program,
    /// which is not the terminal's to kill (`open_piped`). Nothing is written into it.
    #[test]
    fn ending_a_piped_terminal_asks_its_caller_to_stop_the_program() {
        let open = Terminals::default();
        let stop = Arc::new(AtomicBool::new(false));
        let pane = Arc::new(Pane::new(crate::windows::BOARD, OPENED_AT));
        open.0.lock().unwrap().insert("piped".to_owned(), piped(7, pane, Arc::clone(&stop)));

        assert!(matches!(open.writable("piped"), Err(e) if e.code == "pty_read_only"));
        assert_eq!(open.runs_running_steps(), vec![7], "running while its program runs");
        for mut one in open.take_steps_of(7) {
            one.killer.kill().expect("asked");
        }

        assert!(stop.load(Ordering::Acquire), "its caller is asked to stop the program");
        assert!(open.0.lock().unwrap().is_empty());
    }

    /// **A piped terminal whose program has ended is kept**, ended, for the run's pane to read — as a
    /// script's is.
    #[test]
    fn a_piped_terminal_whose_program_ended_is_kept_ended() {
        let open = Terminals::default();
        let stop = Arc::new(AtomicBool::new(false));
        let pane = Arc::new(Pane::new(crate::windows::BOARD, OPENED_AT));
        open.0.lock().unwrap().insert("piped".to_owned(), piped(7, pane, Arc::clone(&stop)));

        assert!(open.program_ended("piped"), "ended by itself");

        assert!(open.runs_running_steps().is_empty());
        assert_eq!(open.open(), 0);
        assert!(open.0.lock().unwrap().contains_key("piped"), "kept for the pane to read");
        assert!(open.take_steps_of(7).is_empty(), "nothing left to stop");
        assert!(!stop.load(Ordering::Acquire));
    }

    /// **A clean-room step that waits for a person is written into while its program runs**
    /// (`PipedTerminal::typed_into`), and once it has ended nobody writes into it, and it is kept for
    /// the pane to read as one nobody wrote into is.
    #[test]
    fn a_piped_terminal_that_waits_for_a_person_is_written_into_until_its_program_ends() {
        let open = Terminals::default();
        let pane = Arc::new(Pane::new(crate::windows::BOARD, OPENED_AT));
        open.0.lock().unwrap().insert("piped".to_owned(), piped(7, pane, Arc::new(AtomicBool::new(false))));
        let (keys, typed) = mpsc::channel();

        open.typed_into("piped", keys);
        assert!(open.writable("piped").is_ok());
        assert!(open.send("piped", b"hi".to_vec()));
        assert_eq!(typed.recv().expect("written"), b"hi");

        open.piped_ended("piped");
        assert!(matches!(open.writable("piped"), Err(e) if e.code == "pty_read_only"));
        assert!(open.0.lock().unwrap().contains_key("piped"), "kept for the pane to read");
        assert_eq!(open.open(), 0);
    }

    /// **What the pane writes is read as the lines it sends**: the box's bracketed paste and the Enter
    /// after it send its text whole, line breaks and all; a line typed in the terminal is sent by its
    /// carriage return, a backspace taking back a character; arrow keys and other control characters
    /// are dropped; an empty line is not sent — across writes too.
    #[test]
    fn what_the_pane_writes_is_read_as_the_lines_it_sends() {
        let mut typed = Typed::default();
        assert_eq!(typed.sent(b"\x1b[200~first line\nsecond\r\nthird\x1b[201~"), Vec::<String>::new());
        assert_eq!(typed.sent(b"\r"), ["first line\nsecond\nthird"]);

        assert_eq!(typed.sent("こんにちわ\x7fは\x1b[A\x1b[1;5C\x01!\r".as_bytes()), ["こんにちは!"]);
        assert!(typed.sent(b"\r   \r").is_empty(), "nothing but spaces is not sent");
        assert_eq!(typed.sent(b"\x1b\x1b[200~a\x1b[201~\r"), ["a"], "an Escape pressed alone before a paste");

        let cut = "続き".as_bytes();
        assert!(typed.sent(b"\x1b[20").is_empty());
        assert!(typed.sent(b"0~").is_empty());
        assert!(typed.sent(&cut[..2]).is_empty());
        assert!(typed.sent(&cut[2..]).is_empty());
        assert!(typed.sent(b"\x1b[201~").is_empty());
        assert_eq!(typed.sent(b"\r"), ["続き"]);
        assert!(!typed.ended);
    }

    /// **Ctrl-D outside a paste ends the conversation**: the line being written goes first, and
    /// nothing after it is read. Inside a paste it is dropped as any control character is.
    #[test]
    fn ctrl_d_outside_a_paste_ends_the_conversation() {
        let mut typed = Typed::default();
        assert!(typed.sent(b"\x1b[200~a\x04b\x1b[201~").is_empty());
        assert!(!typed.ended, "not inside a paste");
        assert_eq!(typed.sent(b"\r"), ["ab"]);

        assert_eq!(typed.sent(b"last\x04after\r"), ["last"]);
        assert!(typed.ended);
        assert!(typed.sent(b"more\r").is_empty(), "nothing is read once it has ended");
    }

    /// **Ctrl-C outside a paste asks for the reply being written to be stopped**, and keeps the line
    /// being written; inside a paste it is dropped as any control character is.
    #[test]
    fn ctrl_c_outside_a_paste_stops_the_reply() {
        let mut typed = Typed::default();
        assert!(typed.sent(b"\x1b[200~a\x03b\x1b[201~").is_empty());
        assert!(!typed.interrupted, "not inside a paste");

        assert!(typed.sent(b"\x03").is_empty());
        assert!(std::mem::take(&mut typed.interrupted));
        assert_eq!(typed.sent(b"\r"), ["ab"], "the line being written is kept");
        assert!(!typed.interrupted && !typed.ended);
    }

    /// End each program a test started, and wait for it.
    #[cfg(unix)]
    fn ending(children: Vec<Box<dyn portable_pty::Child + Send + Sync>>) {
        for mut child in children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// A script step's terminal stays once its program has ended, so a pane drawn after it can still
    /// read what it wrote; the run's next step taking it away is what it is kept until.
    #[cfg(unix)]
    #[test]
    fn a_terminal_nobody_writes_into_is_kept_until_the_next_step_takes_it_away() {
        let open = Terminals::default();
        let script = standing(&open, "script", Some(7), true);
        assert_eq!(open.0.lock().unwrap()["script"].pane.keep(b"what failed"), crate::windows::BOARD);

        assert!(open.program_ended("script"), "it ended by itself");
        assert_eq!(open.open(), 0, "nothing is running, so there is nothing to lose on the way out");
        assert!(open.runs_running_steps().is_empty(), "the run being over has nothing in it to stop");
        assert!(matches!(open.writable("script"), Err(e) if e.code == "pty_read_only"));
        let adopted = open.0.lock().unwrap()["script"].pane.adopt(crate::windows::TALK);
        assert_eq!(run_bytes(&adopted.replay), b"what failed");

        assert!(open.take_steps_of(7).is_empty(), "there is no program left to end");
        assert!(open.0.lock().unwrap().is_empty(), "and the terminal is gone");
        ending(vec![script]);
    }

    /// Any other terminal leaves the registry as its program ends, and one taken out before then
    /// ended at somebody's hand rather than by itself.
    #[cfg(unix)]
    #[test]
    fn a_terminal_a_person_writes_into_is_gone_once_its_program_ends() {
        let open = Terminals::default();
        let agent = standing(&open, "agent", Some(7), false);

        assert!(open.program_ended("agent"), "it ended by itself");
        assert!(open.0.lock().unwrap().is_empty());
        assert!(!open.program_ended("agent"), "an entry already taken out was ended by somebody");
        ending(vec![agent]);
    }

    /// The next step ends the program of a step still running, and takes the terminals of only the
    /// run it belongs to.
    #[cfg(unix)]
    #[test]
    fn the_next_step_ends_only_what_is_running_in_its_own_run() {
        let open = Terminals::default();
        let children = vec![
            standing(&open, "ended", Some(7), true),
            standing(&open, "running", Some(7), true),
            standing(&open, "other run", Some(8), false),
        ];
        open.program_ended("ended");

        assert_eq!(open.runs_running_steps(), [7, 8]);
        let running = open.take_steps_of(7);
        assert_eq!(running.len(), 1, "only the one still running is handed back to be ended");
        let left: Vec<String> = open.0.lock().unwrap().keys().cloned().collect();
        assert_eq!(left, ["other run"]);
        ending(children);
    }

    /// The screen of an agent's step is read by the step it carries out, for the run asked about only;
    /// a script's terminal has its own tail and is not read, and nor is a program that has ended.
    #[cfg(unix)]
    #[test]
    fn the_screens_of_a_runs_agent_steps_are_read_by_step() {
        let open = Terminals::default();
        let children = vec![
            standing(&open, "agent", Some(7), false),
            standing(&open, "script", Some(7), true),
            standing(&open, "other run", Some(8), false),
        ];
        open.0.lock().unwrap()["agent"].pane.keep(b"uploading\r\nError: upload failed (HTTP 503)");

        let screens = open.step_screens_of(7);
        assert_eq!(screens.len(), 1, "only the agent's step of run 7: {screens:?}");
        assert_eq!(screens[0].0, 70);
        assert!(screens[0].1.contains("Error: upload failed (HTTP 503)"), "{}", screens[0].1);

        open.program_ended("agent");
        assert!(open.step_screens_of(7).is_empty(), "a program that ended is gone with its screen");
        ending(children);
    }

    /// The sweep takes what a dead run left and nothing else — both the directories a pane makes, and
    /// neither of them while it is in use. The temporary directory is shared with every other program
    /// on the machine, so what it passes over matters as much as what it removes.
    #[test]
    fn the_sweep_takes_what_a_pane_leaves_and_nothing_else() {
        let dir = amenbo_scratch::scratch("pty-sweep");
        let box_one = dir.join(format!("{DROP_BOX_PREFIX}aaaa"));
        let pasted = dir.join(format!("{PASTE_BOX_PREFIX}aaaa"));
        let not_ours = dir.join("some-other-programs-work");
        for made in [&box_one, &pasted, &not_ours] {
            std::fs::create_dir_all(made).expect("made");
        }
        std::fs::write(box_one.join("a-statement.json"), "{}").expect("written");
        std::fs::write(pasted.join("pasted-0a0b0c0d.png"), [0u8]).expect("written");

        // Nothing is old enough yet: a box in use is a box that stays.
        sweep_in(&dir, std::time::Duration::from_secs(24 * 60 * 60));
        assert!(box_one.is_dir(), "a box written to a moment ago is still in use");
        assert!(pasted.is_dir(), "and so is the directory its pasted images are in");

        sweep_in(&dir, std::time::Duration::ZERO);
        assert!(!box_one.exists(), "the drop box and the statements in it are gone");
        assert!(!pasted.exists(), "and the pasted images with it");
        assert!(not_ours.is_dir(), "and what was never ours was not touched");
    }

    /// A pasted image is named for the type the webview gave it. The name is composed into a path, so
    /// what is read is a closed table: a type with no row in it is refused rather than guessed at.
    #[test]
    fn a_pasted_image_is_named_for_its_type_and_nothing_else_is_named_at_all() {
        assert_eq!(extension_for("image/png"), Some("png"));
        // Not the subtype as it stands — a file of this type is written .jpg everywhere else too.
        assert_eq!(extension_for("image/jpeg"), Some("jpg"));
        // What the engine hangs off the type says nothing about which format it is.
        assert_eq!(extension_for("image/png;charset=binary"), Some("png"));
        assert_eq!(extension_for("IMAGE/PNG"), Some("png"));

        assert_eq!(extension_for("text/plain"), None);
        assert_eq!(extension_for("image/heic"), None);
        assert_eq!(extension_for(""), None);
    }

    /// The two directories a pane makes are told apart by name. Nothing else keeps them apart: the
    /// drop box is watched and reads everything in it as a statement, so an image put there would be
    /// read as one and thrown away for not parsing.
    #[test]
    fn the_pasted_images_are_not_in_the_drop_box() {
        let session = "aaaa";
        let pasted = paste_box(session);
        let drop_box = std::env::temp_dir().join(format!("{DROP_BOX_PREFIX}{session}"));
        assert_ne!(pasted, drop_box);
        assert!(!pasted.starts_with(&drop_box), "and neither is inside the other");
        assert!(!drop_box.starts_with(&pasted));
    }

    /// The box the draft page and the editor paste into is the run's, and it is one box: every paste
    /// made outside a pane lands in the same place for as long as the app is up.
    #[test]
    fn everywhere_that_is_not_a_pane_pastes_into_one_box() {
        assert_eq!(page_box(), page_box(), "asked twice in a run, it is the same directory");
    }

    /// It is a box the sweep answers for, and one no pane can be handed. A session is hex, and this
    /// is not — so a run's box and a pane's never collide however either is named.
    #[test]
    fn the_run_s_box_is_swept_and_is_no_pane_s() {
        let name = page_box().file_name().expect("a name").to_string_lossy().into_owned();
        assert!(
            OUR_PREFIXES.iter().any(|p| name.starts_with(p)),
            "the sweep would leave `{name}` behind"
        );
        assert!(name.starts_with(&format!("{PASTE_BOX_PREFIX}{PAGE_BOX_INFIX}")));
        // No session can be named into this box, because a session id is hex and this is not.
        assert!(!new_session().starts_with(PAGE_BOX_INFIX), "a session cannot be named `page-…`");
        assert_ne!(page_box(), paste_box(&new_session()), "so it is not any pane's");
    }

    /// The one statement a pane keeps for itself, taken off the same drop box the window reads.
    ///
    /// What a person is told and what the pane knows come out of one pass over the box, so this walks
    /// the real statements rather than the verb alone: everything an agent says about its work goes
    /// past without leaving a mark, and the fact that it ran `amenbo agent` leaves one.
    #[test]
    fn only_the_fact_that_the_agent_ran_leaves_the_pane_briefed() {
        use amenbo_core::session::{say, Statement, Surface};

        let dir = amenbo_scratch::scratch("pty-briefed");
        let surface = Surface { session: "a-session".into(), dir: dir.clone() };
        let pane = Pane::new("main", OPENED_AT);

        say(&surface, &Statement::Name("the top fix".into())).expect("said");
        for said in amenbo_core::session::said_after(&dir, None).expect("read") {
            pane.take_in(&said);
        }
        assert!(!pane.briefed(), "nothing an agent says about its work is the fact");

        say(&surface, &Statement::Briefed).expect("said");
        for said in amenbo_core::session::said_after(&dir, None).expect("read") {
            pane.take_in(&said);
        }
        assert!(pane.briefed(), "and the fact itself is");
    }

    /// What a pane is owed goes out once, whatever a person presses after.
    ///
    /// The guard is the taking rather than a second flag: a press that finds nothing to send is a
    /// press that does nothing, and there is no window in which two of them could each find the
    /// sentence still there.
    #[test]
    fn the_sentence_a_pane_was_left_holding_goes_out_once() {
        let pane = Pane::new("main", OPENED_AT);
        assert!(pane.take_unsent().is_none(), "a pane the hand-over got through to is owed nothing");

        pane.leave("Before you act on any request".into());
        assert_eq!(pane.take_unsent().as_deref(), Some("Before you act on any request"));
        assert!(pane.take_unsent().is_none(), "and the next press finds nothing left to send");
    }

    /// A session id has to be unique across restarts of the app, which is the case a counter gets
    /// wrong. Two draws being different does not prove randomness, but a fixed or a counted value
    /// would fail here, and those are what this is guarding against.
    #[test]
    fn every_session_gets_its_own_name() {
        let a = new_session();
        assert_eq!(a.len(), 32, "a session id is sixteen bytes in hex: {a:?}");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()), "not hex: {a:?}");
        assert_ne!(a, new_session());
    }
}
