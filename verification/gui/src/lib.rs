//! amenbo-verify-gui — the mac GUI harness for pre-distribution verification.
//!
//! The same scenario the CLI driver black-box-drives, this harness reads as a **screen
//! checklist**. It bakes in no command line and no pixel: each step becomes a plain-language
//! instruction of what to do or confirm on screen, and every step is shot into an evidence
//! directory by the screen tool (`scripts/screen.swift`), which is named the app's pid — and, where
//! a road says so, the title of the window within it — and hands back a file: the id it shot by
//! never leaves the tool. A window is named by a road only when the app draws more than one, and
//! then it has to be: the tool refuses to pick between two windows, because a shot of the wrong one
//! is evidence of a screen nobody stood at and reads on the manifest exactly like the right one.
//! The pid it is named
//! is the harness's own: the app under test is started here, against a throwaway store
//! ([`launch`], [`scratch`]), and goes down with the run. The world that store holds when the app
//! opens it is the scenario's `given`, stood up beforehand with the CLI the bundle ships
//! ([`amenbo_verify_cli::stand_world`]) — never the screen's own moves, which are the road.
//!
//! An assert step is judged from that shot by asking the same tool to read it (macOS **Vision**
//! behind it): the harness derives the text the step expects on screen and matches it against the
//! reading, passing when it is present (or absent, for a `present: false` assert). What a screen
//! draws **cut** — a name in a space narrower than itself — is read off the window's accessibility
//! tree instead, where the whole name stands, by asking the same tool to list what is on that
//! window ([`reads_the_tree`]). What no screen draws at all is put to the store, through the
//! CLI the bundle ships — a short, closed table ([`reads_the_store`]). Both keep the shot: the
//! reading moves, the evidence does not. One action is put to the store too: the press that starts
//! a run is judged by whether the automation has one more run after it than before
//! ([`starts_a_run`]). An assert none of them can settle — a structured field value — is left as a
//! `Review`: its shot is kept for an AI/human eye, the run is not failed by it. tesseract stays the
//! Linux container path (`scripts/docker/gui-e2e.sh`); each driver maps the one scenario source to
//! its own world.
//!
//! The screen tool is the input primitive too, called by whoever drives the screen between steps:
//! its `find` / `click-named` / `right-click-named` / `dblclick-named` / `point-named` / `click` /
//! `right-click` / `dblclick` / `point` / `drag` / `type` / `key` / `scroll` carry out the action
//! steps the checklist names. The two that point rather than press are what a face drawing something
//! for a resting pointer is read through: they arrive and stop, and the shot after them is of a
//! screen the step is holding open.
//!
//! Two steps are nobody's to carry out at the screen. `store run-again` ends this run of the app and
//! brings another up on the same store ([`launch::Gui::run_again`]), which is how a road reads what
//! Amenbo keeps of a run against what goes out with one. It is the harness's because the app is —
//! the store it is pointed at and the pid it is shot by are both the run's own. `workspace
//! take-away` takes an agent back off the machine the premise stood up
//! ([`amenbo_verify_cli::take_away`]), and it is the harness's because that machine is: the
//! directory of stand-ins is the run's, and nobody at the screen can name it.
//!
//! The pure part — turning a step into an instruction and an expectation, and walking a scenario
//! into per-step evidence with a verdict — is separated from the side effects (running the tool,
//! starting the app again) so the walk is testable with injected capture, reading, step-boundary
//! wait and restart.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use amenbo_scenario::{Args, BoundKind, Domain, Driver, Scenario, Step};

/// The name of the way out every step and every action is born with — core's `DONE_EXIT`, spelled
/// here because this crate reads the product from outside.
const DONE_EXIT: &str = "完了";

/// Starting the app under test and holding it — the pid every shot is aimed at comes from here.
pub mod launch;
/// The line the run stands on: only a bundle the release workflow produced is launched.
pub mod shipped;

/// Write `body` at `path` as a program these tests will run, leaving no descriptor on it here.
///
/// A file written in this process and exec'd a moment later is the classic ETXTBSY race: these
/// tests run beside each other, and a process forked while this one's file was still open for
/// writing carries that descriptor until it execs — which is what makes Linux refuse to exec the
/// file it points at. The refusal lands on whichever test was unlucky, has nothing to do with the
/// change under review, and goes away on a re-run: a red nobody reads, holding up a merge.
///
/// So the writing is handed to a child. The only descriptor on the file lives in a process nothing
/// here can fork from, and by the time the path is exec'd that process is gone — there is no
/// descriptor left to inherit, whatever else the harness is doing at the time. (The CLI driver's
/// MCP stand-in dodges the same race from the other side, by writing no file at all.)
#[cfg(all(test, unix))]
pub(crate) fn stand_in_program(path: &Path, body: &str) {
    use std::io::Write;
    use std::process::Stdio;

    let mut writer = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"cat > "$0" && chmod 755 "$0""#)
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("a shell to write the stand-in with");
    let mut input = writer.stdin.take().expect("its input");
    input.write_all(body.as_bytes()).expect("the stand-in's body is written");
    drop(input);
    assert!(writer.wait().expect("the writer finishes").success(), "the stand-in is runnable");
}

/// The throwaway store that app is launched against — the CLI driver's own, not a second one. What
/// isolates a run is the same two things whichever driver is asking (`AMENBO_HOME` at a directory
/// the run made, and a working directory carrying no pointer to a real project), and the premise is
/// stood up in this store by the shipped CLI, so a store of this harness's own would be a second
/// implementation of one rule with two drivers walking into it.
pub use amenbo_verify_cli::scratch;

// ---------------------------------------------------------------------------
// The screen tool (the side effects: front, shoot, read)
// ---------------------------------------------------------------------------

/// What the tool read off one shot. `text` is the reading folded to its words — the correction the
/// reader behind the tool needs, applied by the tool — and `raw` is what that reader handed back
/// before it. A verdict is taken on `text`; `raw` is what a person reads when one comes out red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub text: String,
    pub raw: String,
}

/// The code `screen find` refuses with when it had nothing to list: the box the road named is not
/// drawn, or it is drawn and nothing named stands inside it (`scripts/screen.swift`). Every other
/// refusal comes back 1, which is how [`a_refusal_as_a_reading`] tells an answer from a failure.
const NOTHING_TO_LIST: i32 = 3;

/// A refusal from the tool: what it said, and the code it said it with — `None` where a signal ended
/// it, which no code stands for.
struct Refused {
    code: Option<i32>,
    said: String,
}

/// Run one of the tool's subcommands and hand back its stdout, keeping the code a refusal came with
/// for the one caller that reads it ([`tool`] is this for everybody else). A window named by the step
/// is passed on as the tool's own qualifier on the aim — one more thing said about *where*, never an
/// argument of the subcommand.
fn run(screen: &Path, cmd: &str, args: &[&OsStr], window: Option<&str>) -> Result<Vec<u8>, Refused> {
    let mut command = Command::new("swift");
    command.arg(screen).arg(cmd).args(args);
    if let Some(window) = window {
        command.arg("--window").arg(window);
    }
    let out = command.output().map_err(|e| Refused {
        code: None,
        said: format!("could not run `swift {} {cmd}`: {e}", screen.display()),
    })?;
    if !out.status.success() {
        return Err(Refused {
            code: out.status.code(),
            said: format!(
                "`screen {cmd}` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        });
    }
    Ok(out.stdout)
}

/// Run one of the tool's subcommands, for a caller to whom every refusal is a failure.
fn tool(screen: &Path, cmd: &str, args: &[&OsStr], window: Option<&str>) -> Result<Vec<u8>, String> {
    run(screen, cmd, args, window).map_err(|refused| refused.said)
}

/// What a refusal from `screen find` is to a reading.
///
/// **A listing with nothing on it is an answer and not a failure.** The interface draws each of these
/// boxes only while it has something to hold — the list of what is staged is a line saying nothing is
/// staged yet, and a folder that is no repository draws no list of changes at all — so a box that is
/// not there is a box the name being asked after is not on, which is what a `present: false` step
/// asked. The tool refuses because a person driving a screen wants to be told there is no such box;
/// read here, that refusal is the reading.
///
/// What the tool said is kept as the raw half, since that is the evidence the step is filed with, and
/// the half held to the match is empty: no name was listed, and the words of a refusal are not names
/// on a screen. A step that said the name *should* be there still reds, on the same listing.
fn a_refusal_as_a_reading(refused: Refused) -> Result<Reading, String> {
    match refused.code {
        Some(NOTHING_TO_LIST) => Ok(Reading { text: String::new(), raw: refused.said }),
        _ => Err(refused.said),
    }
}

/// Bring the app under test to the front, so the window the tool goes looking for counts as
/// on-screen (one behind another Space does not). The app and not one of its windows: what being
/// frontmost decides is whether any of them can be shot at all.
pub fn front(pid: i64, screen: &Path) -> Result<(), String> {
    tool(screen, "front", &[OsStr::new(&pid.to_string())], None).map(|_| ())
}

/// Shoot the window `window` names into `path` — or the app's one window, when a road named none.
/// The harness names the app by pid and the window by its title, and receives a file: the id the
/// shot was taken by is the tool's and stays there.
///
/// A road that names no window against an app drawing two is refused by the tool rather than
/// answered with whichever was in front. That refusal is the point of naming: a shot of the wrong
/// window is evidence of a screen nobody was standing at, and it reads on the manifest exactly like
/// evidence of the right one.
pub fn shoot(pid: i64, window: Option<&str>, path: &Path, screen: &Path) -> Result<(), String> {
    tool(screen, "shot", &[OsStr::new(&pid.to_string()), path.as_os_str()], window).map(|_| ())
}

/// Read the words off a shot. An error is an execution failure, not a miss: a shot the reader found
/// no text in comes back as an empty [`Reading`], which is the honest answer for an assert that
/// expected words there.
pub fn read_shot(image: &Path, screen: &Path) -> Result<Reading, String> {
    let out = tool(screen, "read", &[image.as_os_str()], None)?;
    let v: serde_json::Value = serde_json::from_slice(&out)
        .map_err(|e| format!("could not read `screen read {}` as JSON: {e}", image.display()))?;
    let field = |k: &str| {
        v.get(k)
            .and_then(|s| s.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("`screen read {}` answered without `{k}`", image.display()))
    };
    Ok(Reading { text: field("text")?, raw: field("raw")? })
}

/// Read the names off the window's own accessibility tree, for the asserts a shot cannot be read for
/// ([`reads_the_tree`]). It is the window the step was shot at, read a second way: the tool lists
/// every named element under it, and the lines that listing makes are the reading.
///
/// The lines are not parsed. What an assert on that table asks is whether a name is on the window at
/// all — the same search [`read_shot`]'s answer is put to — so the listing goes through the same fold
/// and the same match, and a name the tool broke across its columns is still found in it.
///
/// `within` is the part of the window to list, where the step named a section of the interface
/// ([`marks_the_section`]). **It is the whole of what makes an absence readable**: a road saying a
/// name is not on one list is saying it about that list, and the same name is often on another one
/// a few hundred pixels away — the rail's own list of what changed, or git's reply in the pane
/// behind the panel. Listed whole, the window answers "it is here somewhere" and reds a screen that
/// is right. What narrows it is a CSS class rather than the heading over the list,
/// because the heading is the interface's own language and this harness is held to none.
///
/// The fold is taken here rather than in the tool, which is the one place this differs from a shot's
/// reading: `screen find` prints a listing for whoever is driving the screen, and folding it there
/// would take that listing away from them.
///
/// A listing with nothing on it comes back as an empty reading rather than as an error, the way a
/// shot the reader found no text in does ([`a_refusal_as_a_reading`]).
pub fn read_tree(
    pid: i64,
    window: Option<&str>,
    within: Option<&str>,
    screen: &Path,
) -> Result<Reading, String> {
    let pid = pid.to_string();
    let mut args: Vec<&OsStr> = vec![OsStr::new(&pid)];
    if let Some(marker) = within {
        args.push(OsStr::new("--within"));
        args.push(OsStr::new(marker));
    }
    let out = match run(screen, "find", &args, window) {
        Ok(out) => out,
        Err(refused) => return a_refusal_as_a_reading(refused),
    };
    let raw = String::from_utf8_lossy(&out).into_owned();
    Ok(Reading { text: fold(&raw), raw })
}

/// Read the names off the app's own menu bar, for the asserts that ask what it carries
/// ([`reads_the_menu`]).
///
/// **It is the app and not a window.** A menu bar stands above every window an app draws, so there
/// is nothing for a `window:` to name here — and a menu nobody has pulled down draws its items
/// nowhere at all, which is why they cannot be read off the shot the step is photographed by.
///
/// Folded and matched exactly the way a tree's listing is, and for the same reason: what an assert
/// on that table asks is whether a word is on the bar, not which column the tool printed it in.
pub fn read_menu(pid: i64, screen: &Path) -> Result<Reading, String> {
    let out = tool(screen, "menu", &[OsStr::new(&pid.to_string())], None)?;
    let raw = String::from_utf8_lossy(&out).into_owned();
    Ok(Reading { text: fold(&raw), raw })
}

/// The dashes Unicode files under letters. A long vowel mark is what Vision most often returns for an
/// em dash on a Japanese screen, and it is alphanumeric where every other dash is punctuation — so it
/// would survive the fold on the read side while the dash it stands for is dropped on the expected
/// one, and the two halves of the same title would stop matching. Dropped on both sides, a title that
/// really carries one still matches itself.
const DASHES_FILED_AS_LETTERS: [char; 2] = ['\u{30FC}', '\u{FF70}'];

/// Fold an expectation to the part of it a reading can be held to: the words, not the glyphs. Vision
/// reads the words on a card reliably and the punctuation between them however it likes — an em dash
/// comes back as a hyphen, a space, a long vowel mark, or nothing — so a verbatim comparison fails on
/// a title no human would call misread. Case goes the same way, and a line break where the card
/// wrapped folds to the single space the title was written with. Alphanumerics are what survives,
/// Japanese included: the screen under test is in Japanese and is judged by this same rule.
///
/// This side of the match is the expectation's, which is this harness's own text. The reading's side
/// is folded by the same rule in the tool that read it, where a reader's habits belong
/// (`scripts/screen.swift`) — the two meet already folded.
fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.chars() {
        if c.is_alphanumeric() && !DASHES_FILED_AS_LETTERS.contains(&c) {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.extend(c.to_lowercase());
        } else {
            pending_space = true;
        }
    }
    out
}

/// Glyph pairs a screen draws alike and a reader has to guess between: the digit `1` against the
/// letter `l`, and the digit `0` against the letter `o`. Vision guesses them wrong on the one face
/// that writes short ASCII words in a monospace font — the key beside a category's name — where
/// `channel` comes back as `channe1` off a shot the key is plainly legible on.
///
/// Each pair is folded onto one of its two members, on the reading and on the expectation both, so
/// the two meet whichever way the guess went. What it costs is the ability to tell `route1` from
/// `routel`: two keys a character apart in this pair are not distinguishable from a photograph, so
/// declaring them the same is the honest answer rather than a widened tolerance. Everything else on
/// the shot keeps its glyph — a lowercase `i` is left out on purpose, since the monospace face this
/// serves draws it with a dot and folding it onto `l` would give away discrimination against a
/// misreading this face does not produce.
const CONFUSED_GLYPHS: [(char, char); 2] = [('1', 'l'), ('0', 'o')];

/// Fold the confusable glyphs onto their representative, so a reading and an expectation that differ
/// only by which member of a pair was guessed meet as the same word.
fn unconfuse(s: &str) -> String {
    s.chars()
        .map(|c| CONFUSED_GLYPHS.iter().find(|(from, _)| *from == c).map_or(c, |(_, to)| *to))
        .collect()
}

/// How short an expectation has to be before a slipped character is no longer forgiven.
///
/// One edit inside eight characters is at most an eighth of what was asked for, and a card's title or
/// an author's label is far longer than that. Under it, one edit is most of the word: `core` and
/// `gore` are a value apart, and a tolerance that cannot tell them apart is one that reads a wrong
/// screen as the right one. The line is on the **expectation**, which is this harness's own text, so
/// which side of it a step falls on is knowable from the scenario rather than from what came back.
const SLIP_FLOOR: usize = 8;

/// Whether a reading holds an expectation, and whether holding it took forgiving a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    found: bool,
    /// True only where the words did **not** meet verbatim and one edit brought them together. A
    /// green earned this way is worth saying out loud, so it rides to the manifest rather than being
    /// folded into `found`.
    slipped: bool,
}

/// Match a folded expectation against a folded reading, forgiving the glyphs a screen draws alike
/// ([`CONFUSED_GLYPHS`]) and, on top of that, **one** misread character.
///
/// Vision reads the words on a screen well and the glyphs inside them not always: `day's` came back
/// as `dav's` on a title that was otherwise perfect, and the fold keeps alphanumerics, so `days` and
/// `davs` stay two different words and a verbatim search finds nothing. What is wanted is the
/// reader's own tolerance — a person reading that shot sees the title — held to a budget small enough
/// that a *different* title cannot be read as this one.
///
/// The budget is one character, over the whole expectation, however long it is. Two misreads in one
/// title is not what this is for: that shot goes red, and a person reads it. And it is characters
/// rather than words on purpose — the screen under test is also read in Japanese, where the fold
/// leaves a title with no spaces in it at all, so a tolerance counted in words would be no tolerance
/// there.
///
/// The confusable fold sits outside that budget and outside the floor, because it is not a
/// forgiveness of the reader: `1` and `l` are one drawing, so a key spelt with either is the same key
/// on any shot. That is what carries the short expectations the budget cannot reach — a category's
/// key is a word of five or six characters, well under [`SLIP_FLOOR`].
///
/// **Which way the looseness leans is worth knowing.** On a `present: true` step it can only turn a
/// red green, and on a `present: false` step only a green red — the same tolerance that finds a
/// misread title also finds it when a step says it should be gone. So the risk it carries is a step
/// that fails, never a step that passes on a screen nobody stood up.
fn held(reading: &str, expected: &str) -> Held {
    if expected.is_empty() || reading.contains(expected) {
        return Held { found: true, slipped: false };
    }
    // The confusable pairs go first and are not spent out of the budget below: a glyph the screen
    // draws the same for two characters is not a character the reader got wrong, it is one the shot
    // never told apart. Folding them is what lets a key too short for the budget be read at all.
    let reading = unconfuse(reading);
    let expected = unconfuse(expected);
    if reading.contains(&expected) {
        return Held { found: true, slipped: true };
    }
    let needle: Vec<char> = expected.chars().collect();
    if needle.len() < SLIP_FLOOR {
        return Held { found: false, slipped: false };
    }
    let haystack: Vec<char> = reading.chars().collect();
    Held { found: within_one_edit(&haystack, &needle), slipped: true }
}

/// Whether `needle` stands anywhere inside `haystack` once one character is allowed to be wrong,
/// missing, or extra. It is the ordinary edit distance with a free start and a free end — every place
/// the needle could begin is begun at, and the answer is the cheapest way any of them ends — which is
/// what "somewhere in this reading" means when the reading is a whole screen and the needle is a
/// title on it.
fn within_one_edit(haystack: &[char], needle: &[char]) -> bool {
    // One row of the distance table: `prev[j]` is the cost of the best alignment of the needle's
    // first `j` characters ending at the haystack position just walked past. The first row is zero
    // across, which is the free start; deleting from the needle is what the column costs.
    let mut prev: Vec<usize> = (0..=needle.len()).collect();
    prev[0] = 0;
    let mut best = prev[needle.len()];
    for &h in haystack {
        let mut cur = vec![0usize; needle.len() + 1];
        for (j, &n) in needle.iter().enumerate() {
            let substitute = prev[j] + usize::from(h != n);
            let insert = cur[j] + 1;
            let delete = prev[j + 1] + 1;
            cur[j + 1] = substitute.min(insert).min(delete);
        }
        best = best.min(cur[needle.len()]);
        if best <= 1 {
            return true;
        }
        prev = cur;
    }
    best <= 1
}

/// A folded string with the spaces taken out — the letters in order, and nothing said about where
/// one word ends and the next begins.
///
/// Where a word ends is not something a shot records. The reader cuts a row into regions wherever it
/// likes and the fold puts a space at every seam, so a pane that broke `before` across two rows
/// hands back `be fore`; and inside one region it drops a space that was there, so `the run` comes
/// back as `therun`. Both were on one reading of one terminal pane, measured off the reader itself.
///
/// Neither is a word misread — every letter is right, and in order — so neither should be spent out
/// of the one-character budget in [`held`], which is there for the letters a reader actually gets
/// wrong. Taken out on the reading and the expectation both, the two meet on the letters.
fn spaces_out(s: &str) -> String {
    s.chars().filter(|c| *c != ' ').collect()
}

/// Whether a reading holds an expectation — as the reader spaced it, and again with the spaces of
/// both taken out ([`spaces_out`]).
///
/// **The best of the two wins, and a green that needed nothing forgiven beats one that did.** That
/// is the point of the second reading rather than a detail of the order. [`held`] would meet a
/// wrapped word anyway by spending its one character on the space the fold left at the seam — and
/// then the *other* thing the reader did to the same line has nothing left to be forgiven with. A
/// pane is narrow and its words are small, so a wrap and a lost space on one shot is an everyday
/// shot, and a road's own text is what is being looked for on it.
///
/// What it costs is telling `the rapist` from `therapist`: two readings a space apart are not told
/// apart from a photograph of this screen, so declaring them the same is the honest answer rather
/// than a widened tolerance. The looseness leans the way the rest of this does — it can only turn a
/// `present: true` step green and a `present: false` step red, never pass a screen nobody stood up.
fn held_whatever_the_spacing(reading: &str, expected: &str) -> Held {
    let spaced = held(reading, expected);
    if spaced.found && !spaced.slipped {
        return spaced;
    }
    let unspaced = held(&spaces_out(reading), &spaces_out(expected));
    if unspaced.found && !unspaced.slipped {
        return unspaced;
    }
    if spaced.found {
        spaced
    } else {
        unspaced
    }
}

// ---------------------------------------------------------------------------
// Turning a step into a screen instruction and an expectation (the pure part)
// ---------------------------------------------------------------------------

/// What an assert step expects on screen: a `text` that must be `present` (or, when `present` is
/// false, absent). The harness judges it by reading the step's shot back with OCR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expectation {
    pub text: String,
    pub present: bool,
}

/// What the operator is told beside an expectation, where standing the screen up is not enough on
/// its own.
///
/// **A shot is read for the words that are in it.** A card the window cuts at its bottom edge is
/// drawn — the listing holds it, the filter found it, a person scrolling would see it — and the
/// half of its title below the edge is in no photograph of that window, so the step goes red on a
/// screen that is right. It happened on a board whose first card was pushed down by the standing
/// invitation to wire an AI, and the title came back cut mid-word.
///
/// Said on every step that will be read off its shot rather than once at the top of the run: a
/// caution given at the start is one nobody is holding by the seventeenth step, which is where this
/// one was needed. Nothing is said where the reading is the window's own listing — a name the window
/// cuts is whole on that listing, which is why those asserts read it instead.
pub fn bring_it_into_the_window(from_the_tree: bool, expectation: &Expectation) -> Option<&'static str> {
    (!from_the_tree && expectation.present).then_some(
        "bring what is to be read fully into the window first — a line the window cuts off is a line \
         no shot of it can be read for",
    )
}

/// Renders each step into a plain-language screen instruction and, for an assert OCR can judge, an
/// [`Expectation`]. It remembers the human label a binding stands for so a later step that refers
/// back by `target:` reads — and is judged — by name, not by id.
struct Instructor {
    labels: HashMap<String, String>,
    /// Which kind each binding stands for. An instruction has to name the page the operator is to
    /// open, and "the task" is the wrong page for a decision — one axis is set from either.
    kinds: HashMap<String, BoundKind>,
    /// The bindings whose task has **ended** — done or rejected — as of the step being rendered.
    /// The app draws such a title with a line through it wherever it draws it (`card--closed`,
    /// `row__title--closed`), and that line is what takes the title out of OCR's reach, so this is
    /// the whole of what says a step is an eye's to close rather than a reading's.
    ///
    /// It is a state that moves, not a flag that is set once: a world may take a task into a terminal
    /// state and back out again, and the steps on either side of that are judged differently.
    ended: HashSet<String>,
}

impl Instructor {
    fn new() -> Instructor {
        Instructor { labels: HashMap::new(), kinds: HashMap::new(), ended: HashSet::new() }
    }

    /// Learn what the world a road starts from left standing, without rendering a word of it. The
    /// premise is the driver's to stand up and none of it is an instruction — but what it made is
    /// what a road then points at, and an operator has to be told to open "Greenhouse" rather than
    /// to open a binding they cannot see.
    ///
    /// It renders nothing on purpose, which is also what keeps it from failing: the premise takes
    /// ops that never reach the screen, and this harness maps the screen's.
    fn learn(&mut self, steps: &[Step]) {
        for step in steps {
            if let Step::Action { domain, op, with, bind, .. } = step {
                if let Some(name) = bind {
                    if let Some(label) = label(with) {
                        self.labels.insert(name.clone(), label.to_string());
                    }
                    if let Some(kind) = BoundKind::of_domain(*domain) {
                        self.kinds.insert(name.clone(), kind);
                    }
                }
                self.note_end(*domain, op, with);
                self.relabel(*domain, op, with);
            }
        }
    }

    /// Follow a task into and out of its terminal states, which is what decides whether the title a
    /// later step names is drawn with a line through it.
    ///
    /// The four ops here are every one the registry has for moving a task across that line. A premise
    /// takes `status` and none of the other three, and a screen road ends a task with `done` alone —
    /// its `status` moves a task along without ending it. It is walked on the road as well as in the
    /// world — the rule is that an action noted is an action walked, so mapping another of them later
    /// needs nothing remembered here.
    ///
    fn note_end(&mut self, domain: Domain, op: &str, with: &Args) {
        if domain != Domain::Task {
            return;
        }
        let Some(target) = with.get("target").and_then(|v| v.as_str()) else { return };
        let ended = match op {
            "done" | "reject" => true,
            "reopen" => false,
            // The one op that moves either way, so the state is read off the value rather than off
            // the op: `blocked` and `in_progress` are as much a way back out as `reopen` is.
            "status" => {
                matches!(with.get("status").and_then(|v| v.as_str()), Some("done") | Some("rejected"))
            }
            _ => return,
        };
        if ended {
            self.ended.insert(target.to_string());
        } else {
            self.ended.remove(target);
        }
    }

    /// Whether the title this step names is on screen with a line through it.
    fn struck_through(&self, with: &Args) -> bool {
        with.get("target").and_then(|v| v.as_str()).is_some_and(|name| self.ended.contains(name))
    }

    /// The sentence a step whose title is struck through carries, and nothing at all for the rest.
    /// A `Review` says on the run's roll-up that an eye is owed, but not why one is — and "read this
    /// yourself" without the reason reads as the harness having given up.
    fn struck_note(&self, with: &Args) -> &'static str {
        if self.struck_through(with) {
            " This task has ended, so its title is drawn with a line through it. Vision reads the \
             glyphs under that line as other letters, and no folding of the two sides puts them back \
             together — so this one is closed by an eye on the shot rather than by the reading."
        } else {
            ""
        }
    }

    /// The human label a step's `target:` points at — the title the bound action created, or a
    /// `<name>` placeholder if it never bound one (the loader has already proven it resolves).
    fn target_label(&self, with: &Args) -> String {
        match with.get("target").and_then(|v| v.as_str()) {
            Some(name) => self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>")),
            None => "<the target>".to_string(),
        }
    }

    /// The same reading, of the binding under any other key — the second thing a step names.
    fn key_label(&self, with: &Args, key: &str) -> String {
        match with.get(key).and_then(|v| v.as_str()) {
            Some(name) => self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>")),
            None => format!("<the {key}>"),
        }
    }

    /// Move a binding's label onto the name a step just wrote on it.
    ///
    /// A road that renames something has changed what it is called on screen, and every later
    /// instruction naming it by its binding has to move with it — or the operator is sent looking
    /// for a row under the name it stopped carrying. It is the bookkeeping `bind` does, on the step
    /// that writes rather than the step that makes.
    ///
    /// **Only the writes that rename their own target.** A step whose `name` belongs to something it
    /// is adding (`step-add`, which names the step and targets the action) is naming a new
    /// thing, so the pair is read off the op rather than off the keys.
    fn relabel(&mut self, domain: Domain, op: &str, with: &Args) {
        if !matches!((domain, op), (Domain::Automation, "update" | "action-update")) {
            return;
        }
        let (Some(target), Some(name)) =
            (with.get("target").and_then(|v| v.as_str()), arg_str(with, "name"))
        else {
            return;
        };
        if self.labels.contains_key(target) {
            self.labels.insert(target.to_string(), name.to_string());
        }
    }

    /// What to call the thing a step's `target:` points at — "task" or "decision". They are opened on
    /// different pages, so an instruction that named the wrong one would send the operator to a screen
    /// the step cannot be walked on. Unbound, it falls back to "task", which is what every road that
    /// existed before a decision could be classified was already saying.
    fn target_noun(&self, with: &Args) -> &'static str {
        with.get("target")
            .and_then(|v| v.as_str())
            .and_then(|name| self.kinds.get(name))
            .map(|k| k.noun())
            .unwrap_or("task")
    }

    /// What a step has the operator put into a box: the `words` it wrote, or — where it wrote
    /// `number_of` instead — a number, said by the record that carries it rather than by the number
    /// itself. The store issues that number and these lines are rendered from the YAML alone, so the
    /// operator is sent to read it off the screen; `spelled` is the shape it goes in as.
    fn typed(&self, with: &Args) -> Result<String, String> {
        let Some(name) = with.get("number_of").and_then(|v| v.as_str()) else {
            return Ok(format!("\"{}\"", req(with, "words")?));
        };
        let label = self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>"));
        let noun = self.kinds.get(name).map(|k| k.noun()).unwrap_or("task");
        Ok(match arg_str(with, "spelled") {
            Some("hash") => format!("the number of the {noun} \"{label}\" with a `#` in front of it"),
            _ => format!("the number of the {noun} \"{label}\" and nothing else"),
        })
    }

    /// What a step's `mentions` adds to the end of a text it writes: the number of a record, said by
    /// the record rather than by the number, which is what the operator reads off the screen. The store
    /// issues that number and these lines are rendered before any world stands up, so there is nothing
    /// else to name it by. Left out, nothing is added.
    fn mentioning(&self, with: &Args) -> String {
        let Some(name) = with.get("mentions").and_then(|v| v.as_str()) else { return String::new() };
        let label = self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>"));
        let noun = self.kinds.get(name).map(|k| k.noun()).unwrap_or("task");
        format!(", followed by the number of the {noun} \"{label}\"")
    }

    /// One step → one instruction. Fails closed on a registry op this harness has not mapped yet
    /// — the same contract the CLI driver keeps, so a new op surfaces loudly here too rather than
    /// walking past with a blank instruction. An action also records the label later steps read by.
    ///
    /// A window the road named is written into the sentence rather than kept beside it, so it
    /// reaches everywhere the sentence does — what `--print` shows while a road is being written,
    /// what the operator is handed mid-run, and what the manifest keeps afterwards — and so an
    /// operator is told which screen to stand at *before* being told what to do there.
    fn render(&mut self, step: &Step) -> Result<String, String> {
        let sentence = self.sentence(step)?;
        Ok(match step.window() {
            Some(window) => format!("In the window called \"{window}\": {sentence}"),
            None => sentence,
        })
    }

    /// The step itself, said without reference to which window it is said of.
    fn sentence(&mut self, step: &Step) -> Result<String, String> {
        match step {
            Step::Action { domain, op, with, bind, .. } => {
                let mut text = self.action(*domain, op, with)?;
                // A step that says the screen will turn it away. The code `refused:` names is what a
                // driver reading an exit status compares against, and there is no exit status here — so
                // what it does on this road is tell the operator that being refused is the step going
                // right, rather than their own hand going wrong. Which guard did the refusing is left to
                // the assert after it: what a screen offers is a sentence, not a code.
                if with.contains_key("refused") {
                    text.push_str(
                        " Expect it to be turned away rather than to go through — the refusal is what this step walks.",
                    );
                }
                if let Some(name) = bind {
                    if let Some(label) = label(with) {
                        self.labels.insert(name.clone(), label.to_string());
                    }
                    if let Some(kind) = BoundKind::of_domain(*domain) {
                        self.kinds.insert(name.clone(), kind);
                    }
                }
                self.note_end(*domain, op, with);
                self.relabel(*domain, op, with);
                Ok(text)
            }
            Step::Assert { domain, op, with, .. } => self.assert(*domain, op, with),
        }
    }

    /// The text an assert step expects on screen, when OCR can judge it. `listed` expects the
    /// bound title present (or absent); a `field` value is not something OCR reads off a card
    /// reliably, so it returns `None` and the step is left for a visual `Review`.
    ///
    /// `narrowed` is judged the same way and on the same text, since the card is what the reading is
    /// about either way. What did the narrowing is still standing on that very shot — the words in the
    /// box, or the values chosen on the axes — so the expectation is the whole title rather than any
    /// word of it: a card that went carries none of its title, and neither the half of a query nor the
    /// name of a value can read as the card that left.
    ///
    /// Both of them stop being OCR's the moment the task has **ended**. A done or rejected title is
    /// drawn with a line through it, and Vision reads the glyphs under that line as other letters —
    /// `SCENARIO — work is over` came back as `SCENARIOwotk is eveF` — so the two sides never meet
    /// however they are folded. What is worth saying is that the `present: false` half is the more
    /// dangerous one: a reading that cannot find a title it is looking at passes an absence step, so
    /// such a line reads green while proving nothing. Both halves go to a `Review`, which is the same
    /// answer this harness gives every assert OCR cannot judge — bar the few it reads off the store
    /// instead ([`reads_the_store`]), which are settled before an expectation is ever asked for.
    ///
    /// `found` is judged on the same text again — every hit row leads with the ref and the title of the
    /// record it belongs to, whichever face the words were written on. What that settles is that the
    /// record is among the hits, which is the half a screen can be read for. The face itself is a word of
    /// the interface, and the row carrying it is drawn under a title that is on the shot either way, so
    /// the face named in a step is for the eye and the instruction says it out loud. The other side of
    /// that: a `present: false` step here has to be one where the whole *record* leaves the answer, since
    /// a hit on any of its faces puts its title back on the shot.
    ///
    /// `opened` is the step after that press, and it is judged on the phrase it names instead of on the
    /// record's title, for the reason `found` cannot be: the title is on the hit row the press was made
    /// from, so a shot where nothing opened at all would carry it — and so would one where the wrong
    /// record did.
    ///
    /// `first-loop` too: what it expects is the command the handed-over request tells the reader's
    /// AI to run, which is the same words in any language the app is in. Its sibling `first-loop-order`
    /// names an order instead, and an order is not something a reading settles — which words are on a
    /// shot is all OCR answers — so that one is left for a `Review`.
    ///
    /// `none-linked` is read the same way, and for the same reason twice over: the warning's own words
    /// are the interface's, and the command it is judged on is what the two notices that would
    /// otherwise be standing there both hand over — so a reading that comes back without it says both
    /// that the loop is not up and that the wiring text is not either.
    ///
    /// `ways-in` is the one assert judged the other way round: what it names is a command, and a
    /// command is the same words in any language, so the reading has to come back without it. Its
    /// sibling `open-existing` names a project, and a reading answers which words are on a shot and
    /// never which part of the window they came from — the same name is in the list of projects
    /// down the side of every screen, so a reading of it would pass wherever the run was pointed.
    /// That one is a `Review`, closed by an eye on the shot.
    ///
    /// The three `ai-launch` readings are judged on what is not the interface's own words either. The
    /// hand-over is judged on the file the text goes into, which is the one thing on the road that
    /// appears nowhere else on that board, so a shot taken where the report is not standing reads as the
    /// miss it is — and the same word read the other way (`present: false`) is what says the report
    /// went. `ai-launch-request` is the same word read on the project's own settings, where it is again
    /// the only thing that says which tool's text is up; what makes it a road of its own is where it is
    /// read, on a folder wired and nothing being reported. `ai-launch-folder` is judged on the folder's
    /// own name, which the reader gave it and the interface has no word of its own for; the board the
    /// report stands on names no folder anywhere else, so finding one on that shot is finding it in the
    /// list.
    ///
    /// `mcp-app` is judged on the folder its entry names, and only where the step names one: a path is
    /// the reader's own and the fold draws no other, so a row that lost it reads as the miss it is. The
    /// row read without one is a `Review`, and so is `mcp-road` beside it — "set up", "not set up" and
    /// the label on a button are all words of the interface, and which of them is standing is not
    /// something the presence of text can settle.
    ///
    /// `mcp-in-app` is a `Review` further out than either. What settles it is on another program's
    /// screen, and every reading here is taken off a shot of the build under test — so there is no
    /// wording of the expectation that would be read against the right window. The instruction asks the
    /// attending AI for that shot instead, and an eye closes the step from it.
    ///
    /// `workspace opened-in-browser` is a `Review` out at that same distance, and for the same reason:
    /// what settles it is the machine's own browser, standing at an address, on a window nothing in this
    /// workspace shoots. Its instruction asks the attending AI for that shot too.
    ///
    /// `ai-launch-answer` is the third of them and a `Review`: all three of its answers — the yes, the
    /// no, and the never asked — are drawn as words of the interface, and which of them is standing is
    /// not something the presence of text can settle.
    ///
    /// `ai-launch-consent-clear-shut` is a `Review` beside it, and for a reason of its own: what it is
    /// about is a button refusing the hand, which puts no words on a shot either way. The one thing that
    /// tells it from a button that can be pressed is how it is drawn, and paint is not something a reading
    /// gives back.
    ///
    /// `ai-launch-waiting` is a `Review` for the reason `open-existing` is: the folder it names is
    /// listed a second time on that same screen, among the ones bound to the project, so a reading of
    /// the name would pass over a build that dropped the inventory and kept the binding.
    ///
    /// `found` is a `Review` on the one reading of it that is about order — a step carrying `first`,
    /// which asks that the record a number names leads the answer rather than sitting anywhere in it.
    /// A reading answers which words are on a shot and never which line they were on, so passing such a
    /// step on its presence would read green off a build that had stopped putting the pin on top. Every
    /// other `found` keeps its expectation.
    ///
    /// `narrowing-shut` is a `Review`, and doubly so. What it is about is a box refusing the hand, which
    /// leaves no text on a shot either way — and what tells a box shut from a box merely empty is the
    /// words standing in it in place of an example, which are the interface's own and would hold this
    /// gate to whichever language the run was set up in.
    ///
    /// `filters-folded` is a `Review` on both of the things it reads. That the values are gone is an
    /// absence, and a reading answers which words are on a shot and never which are missing from the
    /// right part of it; the count beside them is a bare number, and a board draws bare numbers all over
    /// itself — one on every column head — so a reading of it would pass wherever the run was pointed.
    ///
    /// `view-warns` is a `Review`. What it names is a bare number, and the sidebar draws bare numbers
    /// down its whole length — one beside every project — so a reading of it would pass wherever the
    /// run was pointed. What tells this one from those is the colour it is drawn in, and a reading
    /// gives back characters with nothing on them. The zero side is worse still: it is an absence, and
    /// a reading answers which words are on a shot, never which are missing from the right part of it.
    ///
    /// `nudge` is a `Review`, and the sentence it names is why: an offer is put in the interface's own
    /// words, so a reading of it would hold this gate to the one language the run happened to be set up
    /// in. What the step names is written down all the same — it is what the eye closing the shot is
    /// looking for. The road has a second reader besides that one: an offer that never came up is an
    /// offer nobody can decline, so the step after it cannot be carried out at all.
    ///
    /// `tick banner` is a `Review` for the reason `nudge` is: the band puts its offer in the
    /// interface's own words, so a reading of them would hold this gate to the one language the run
    /// was set up in — and its `present: false` half is an absence, which a reading answers nothing
    /// about. It keeps `nudge`'s second reader too: a band that never came up is a band nobody can
    /// answer, so the step after it cannot be carried out at all.
    ///
    /// `tick setting` is a `Review` for the reason `ai-launch-answer` is: the two positions the row
    /// can stand in are drawn as words of the interface, and which of them is standing is not
    /// something the presence of text can settle.
    ///
    /// `workspace dot` is a `Review`, and one that is not about words at all. What it reads is a mark
    /// with no text on it, and what tells its three faces apart is a glow, a colour and a blink. The
    /// blink is the one that settles it: at either end of its turn it rests where a still lamp holds,
    /// so a picture of the two can be the same picture. The eye that closes it is therefore watching
    /// the screen rather than the shot, and the instruction says so and says for how long. The shot is
    /// still kept, for the half of the row a picture does carry — which pane the mark belongs to.
    ///
    /// `task view-selected` is a `Review` for the reason `files row-mark` below is: the selection is a
    /// colour behind a row, and every row of the sidebar says its words whichever one is selected.
    ///
    /// `files row-mark` is a `Review`, and the plainest one here: what it reads is a colour, and a
    /// reading answers with words. The row wearing one says the same letters as the row beside it that
    /// wears none, so no folding of the two sides can tell them apart. The instruction therefore names
    /// the state git is in rather than the colour it is drawn in — which colour that is belongs to the
    /// theme, and an eye at the screen can see that two rows differ without being told what to expect.
    ///
    /// `files save-shut` is a `Review` for the reason `ai-launch-consent-clear-shut` is: what it is
    /// about is a control refusing the hand, which puts no words on a shot either way. The word on it
    /// is the same word a control that would take the press carries — the file still holds something
    /// typed and not kept — so the only thing that tells the two apart is how it is drawn, and paint
    /// is not something a reading gives back.
    ///
    /// `files handed-over` is a `Review` on all three of its doors, and further out than most: what
    /// settles it is not on Amenbo's window at all. A file handed to the machine leaves through an
    /// application that came forward, or an operating system's own chooser drawn by the system, and
    /// the run shoots the window under test. The eye that closes it is the operator's at the moment
    /// they pressed the item, which is why each of the three lines asks them to say what they saw.
    ///
    /// `workspace tidied-in-box` is a `Review`, and the fold is the whole of why. What it reads is
    /// where a line begins and where it ends — a box that kept the indentation it was copied with and
    /// one that dropped it hold the same letters in the same order, and the fold drops everything
    /// that is not a letter or a digit, so both come back as one reading. Its instruction therefore
    /// walks the eye along the two edges the copy is judged on, and names the pane above as what to
    /// hold them against: those rows are still drawn as they were printed, the tidying being the
    /// clipboard's alone.
    ///
    /// `workspace frames` is a `Review` for a reason close to the dot's: what it reads is a count of
    /// boxes, and a box on this face is a box whether it holds a terminal or a question. Nothing on
    /// it is the road's own words — the panes have not been typed into yet, and the empty ones this
    /// step exists to rule out would carry the interface's — so there is nothing for a reading to
    /// look for, and its absence would settle nothing either way. Its neighbour `asking-folder` is
    /// a `Review` beside it, and the two are worth having side by side all the same: one says what
    /// is standing, and the other says how many.
    ///
    /// `workspace asking-folder` is a `Review` on both of its states, and where it is read is why.
    /// The question comes up only where a project binds more than one folder — and binding more
    /// than one is exactly what puts a heading naming each of them on the column of folders down
    /// the side. So the folder the step names is on the shot whether the question is standing or
    /// gone: the absent half fails on every build, the box being nowhere and the word still on the
    /// column, and the standing half would pass on a build that had stopped offering that folder
    /// at all. The eye that closes both has the box to look at instead of the word. Splitting the
    /// face out into its own window changes none of it — the column is drawn there too.
    ///
    /// `workspace side` and `workspace side-width` are `Review`s, and for the reason `frames` is: what
    /// they read is a region of the screen rather than anything written in one. Every word a column
    /// carries is drawn elsewhere on the same face — a pane's name is on the row above the pane as
    /// well as on the list, and the file panel's two halves are named on the top row whether the
    /// panel is up or not — so a reading finds those words on the shot either way and settles
    /// nothing. `side-width` is further out still: what it asks is where an edge stands compared with
    /// the shot before it, which is two pictures rather than one.
    ///
    /// `workspace side-span` is a `Review` beside them, and it is the one that comes back to a single
    /// picture: what it asks is how the column and the panes divide the width between them, which is
    /// on the shot and on no other. It reads no words for the reason its neighbours read none, and
    /// its answers are coarse for the reason it has an eye at all — a person at the screen can say
    /// which of two regions is the wider, and cannot say by how many pixels.
    ///
    /// `workspace side-cover` is a `Review` for the reason `side-span` is, and its answers are coarse
    /// for a plainer reason still: what it asks is whether any of the panes is showing beside the
    /// column, which is a thing an eye either sees or does not. It is the reading the wide width is
    /// told apart by — its neighbour divides the width, and the wide width the column ships with
    /// divides it about the way a dragged one does on the window the application opens.
    ///
    /// `workspace pane-size` is a `Review` beside them, and for the same reason once more: what it
    /// reads is how much of a region of the screen another region is taking, and the pane carries the
    /// road's own lines whatever share it comes out with. A reading would find those words on the
    /// shot at every size and settle nothing, so the picture goes to an eye — which is all one is
    /// needed for, a box half the width and a box the whole of it being as far apart as pictures get.
    ///
    /// `task sidebar-drawn` is a `Review` for `side-span`'s reason, one face over: what it reads is
    /// how much of the screen a column is taking and what is left drawn in it, which is a region and
    /// not a word. The words it is about are on the shot at both widths in any case — a project's
    /// name is over the board the moment it is opened, and a smart view's is on the listing its row
    /// opens — so a reading would find them folded and unfolded alike and settle nothing.
    ///
    /// `dimension key` is read, and it is the cleanest reading on these roads. A key is neither a word
    /// of the interface nor a title drawn twice over — it is what a reader types for somewhere outside
    /// Amenbo — so it stands on the shot in the one field it was typed into, and nowhere else.
    ///
    /// `dimension listed` is read for nearly that reason: what its control on a pane is labelled with is
    /// the category's own name, which a reader gave it. The shot is the record's pane and nothing else,
    /// so the name is on it only where the control is — which is what makes the `present: false` half
    /// worth reading rather than an absence nobody can answer for.
    ///
    /// `decision field` is a `Review` for the reason the task's own is: what a pane says of a state is
    /// a word of the interface's, so an eye closes it.
    ///
    /// `task offers` is a `Review` on both of its states, and the only one here where no word exists to
    /// pass on. What it asks about is a control, and a control that was taken away leaves nothing
    /// behind to look for — while the word its absence would be read by (the status it was set to) is
    /// standing on every other card on the board.
    ///
    /// `files offers` is a `Review` for the same reason one face over, and the row it is read on is what
    /// makes the absent half worth walking: a commit's own list of paths has nothing to throw away, so
    /// the item is not drawn there, and the words its absence would be read by are on the menu every
    /// row of the tree opens.
    ///
    /// `project icon` is a `Review` further out than any of those, and on both of its states: what it
    /// reads is a picture. A reading answers which words are on a shot, and neither the image a project
    /// was given nor the colour it falls back to puts one there. `workspace tab-icon` is the same
    /// reading on the other surface that draws either, and a `Review` for the same reason — the one
    /// letter a tab falls back to is a letter of the project's name, which the tab beside it is
    /// spelling out in full.
    ///
    /// `store avatar` is the same reading one face further in, and a `Review` for the same reason: a
    /// registered image and the pattern drawn in its place are both pictures, and a slot holding either
    /// puts no word on a shot.
    ///
    /// `files ask-hidden` is a `Review`, and the reading is why: what it is about is a box drawing
    /// dots in place of the characters, and dots are not words. Worse than silent — the characters
    /// it would have drawn are the road's own answer, so a reading looking for them would pass the
    /// build that drew them and say nothing at all about the build that did not. The instruction
    /// therefore names both faces of the box, so an eye is comparing rather than hunting.
    ///
    /// `files ask-keep` is a `Review` beside it, on both of its states. The offer is put in the
    /// interface's own language, which is the machine's rather than the build's — the reason `nudge`
    /// and `tick banner` are `Review`s — and the half worth saying so of is `present: false`: what a
    /// reading would be looking for there is absent by being untranslated as well as by being
    /// missing, so it would pass on a build that had lost the offer altogether.
    ///
    /// **And one that no op names — an expectation the fold leaves nothing of.** [`fold`] keeps
    /// letters and digits and drops everything else, so an expectation written out of punctuation
    /// alone — a quote, a bracket, an arrow — reaches the match as the empty string, which every
    /// reading holds. Its `present: true` half would then pass on any screen at all and its
    /// `present: false` half could never pass on one: a road reading a path for the quote a pane
    /// puts round it and a box does not (`'/`) went red on a screen that was right, and no shot
    /// could have made it green. The mark is drawn and an eye reads it, so the step is a `Review`
    /// rather than a reading nobody can trust.
    fn expectation(&self, step: &Step) -> Option<Expectation> {
        let named = self.expectation_as_written(step)?;
        if fold(&named.text).is_empty() {
            return None;
        }
        Some(named)
    }

    /// The expectation an op names, before the question of whether a reading can answer it.
    fn expectation_as_written(&self, step: &Step) -> Option<Expectation> {
        let Step::Assert { domain, op, with, .. } = step else { return None };
        match (*domain, op.as_str()) {
            // The two that read a task's own title off a card or a row, where a title that has ended
            // is drawn through. Nothing derived from it can be matched, in either direction: a reading
            // of a struck title misses the words that are there, and the same miss on a `present:
            // false` step is a pass nobody earned. A hit row is not one of these — a search draws its
            // titles plain, ended or not — so `found` keeps its expectation.
            (Domain::Task, "listed") | (Domain::Task, "narrowed") | (Domain::Task, "view-lists")
                if self.struck_through(with) =>
            {
                None
            }
            // Where a hit stands in the answer is not something a reading gives back — it answers
            // which words are on the shot, and every one of them is on it whichever line it took. A
            // step asking for the top is left for an eye rather than passed on its presence, which
            // would read green off a build that had stopped pinning anything.
            (Domain::Task, "found") | (Domain::Decision, "found")
                if first(with) =>
            {
                None
            }
            (Domain::Task, "listed")
            | (Domain::Task, "narrowed")
            | (Domain::Task, "view-lists")
            | (Domain::Task, "found")
            | (Domain::Decision, "narrowed")
            | (Domain::Decision, "found") => {
                Some(Expectation { text: self.target_label(with), present: present(with) })
            }
            (Domain::Task, "opened") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The pane's name off the row a record keeps it on. It is the road's own word, so a reading
            // finds it there and nowhere in the interface around it — which is also what lets the
            // absent half be read: a record made on the board draws no such row, so the name is on none
            // of the face.
            (Domain::Decision, "made-in") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The word the menu bar is asked for, matched against the bar's own listing rather than
            // against the shot (`reads_the_menu`).
            (Domain::Store, "menu-reads") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The category's own name, which is what its control on the pane is labelled with. The
            // reader gave that name, so it is not a word of the interface's — and on the `present:
            // false` side its absence from the pane is the whole of the claim.
            //
            // Except where the step names a value: what is being asked then is what the control offers,
            // and the answers are inside a list a reader opens. A shot of the pane holds the field and
            // not the list, so the word would be missing on the `present: true` side as often as it is
            // there — an eye closes that one.
            (Domain::Dimension, "listed") if arg_str(with, "value").is_none() => {
                Some(Expectation { text: arg_str(with, "dimension")?.to_string(), present: present(with) })
            }
            // The value, not the card's title: what is being asked is whether the classification is
            // drawn, and a title is on the board either way. Which card carries it is the driver's to
            // see — the instruction names it — so the reading answers the half a reading can.
            (Domain::Task, "carded") => {
                Some(Expectation { text: arg_str(with, "value")?.to_string(), present: present(with) })
            }
            (Domain::Folder, "first-loop") => {
                Some(Expectation { text: arg_str(with, "hands_over")?.to_string(), present: true })
            }
            (Domain::Folder, "ways-in") | (Domain::Folder, "none-linked") => {
                Some(Expectation { text: arg_str(with, "absent")?.to_string(), present: false })
            }
            // The store the folder belongs to, read off the row that lists it. It is the one word on
            // that row a reader can act on — where the terminal names it in a refusal, the screen has
            // no refusal to name it in — and it is a store's name rather than a word of the
            // interface's, so a reading finds it on this row alone whatever language the screen is in.
            (Domain::Folder, "claimed") => {
                Some(Expectation { text: arg_str(with, "store")?.to_string(), present: true })
            }
            (Domain::Repo, "ai-launch-notice") | (Domain::Repo, "ai-launch-request") => {
                Some(Expectation { text: arg_str(with, "paste_into")?.to_string(), present: present(with) })
            }
            (Domain::Repo, "ai-launch-folder") => {
                Some(Expectation { text: arg_str(with, "dir")?.to_string(), present: true })
            }
            // The folder an app's entry names, where the step names one. It is the reader's own path and
            // the fold draws no other, so a row that had lost it reads as the miss it is — while the
            // words on either side of it ("set up", "not set up") are the interface's own and settle
            // nothing.
            (Domain::Repo, "mcp-app") => {
                Some(Expectation { text: arg_str(with, "dir")?.to_string(), present: true })
            }
            // The key held in a field, judged by reading it. What is being looked for is a word nobody
            // else on that screen carries — not a name, not a label, but the key a reader typed for use
            // outside Amenbo — so a reading that finds it found it where it was typed. A refusal is read
            // the same way, on the key that was there before: the field is put back rather than left
            // holding a key nothing was saved under, so what says the guard bit is the old key standing.
            (Domain::Dimension, "key") => {
                Some(Expectation { text: arg_str(with, "equals")?.to_string(), present: true })
            }
            // The line a road typed into a terminal, followed from one window to the other. It is the
            // reader's own words and no part of the interface, so a reading finds it on the pane
            // drawing that session and on no other screen — which is what lets the absent half be
            // read as well: with the ledger up, the pane is hidden, and words that are hidden are
            // words that are not on the shot.
            (Domain::Workspace, "pane")
            | (Domain::Workspace, "label")
            // The whole of that row, in the panel it drops under itself. It is the row's own words
            // again, so a reading finds them there and nowhere in the interface around them.
            | (Domain::Workspace, "label-in-full")
            // What is standing in the input line is on the same screen as what a program printed:
            // one shot, one reading, and the sentence is where the difference between them lives.
            | (Domain::Workspace, "in-the-box")
            // And the box under it, which is on that same screen and that same shot. What parts the
            // two is the sentence the operator is given, for the reason the input line is parted
            // from the output above it.
            | (Domain::Workspace, "still-to-send") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The store the way in named as the folder's owner, read where the reader it turned away
            // is standing. It is a store's name and not a word of the interface's, so a reading finds
            // it in the answer and nowhere else on this face, whatever language the screen is set to.
            (Domain::Workspace, "turned-away") => {
                Some(Expectation { text: arg_str(with, "store")?.to_string(), present: true })
            }
            // A row on the file face, and the words an opened file draws. Both are read off the shot
            // as the road wrote them: a file's name is a name the road gave it, and what is inside is
            // what the road put there.
            // The provider named in the question the way out raises. It is a product's own name and
            // not a word of the interface's — the same letters whatever language the machine is set
            // to — and the sentence is the one place on that screen it stands, so both halves are a
            // reading: named, it is on the shot; not named, it is nowhere on it.
            (Domain::Store, "quit-names") => {
                Some(Expectation { text: arg_str(with, "agent")?.to_string(), present: present(with) })
            }
            // The line the operator put in the file, read back off the preview. It is neither the
            // interface's words nor the record's, so a reading finds it where the bytes were drawn and
            // nowhere else on that pane.
            (Domain::Attachment, "preview") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            (Domain::Files, "listed") => {
                Some(Expectation { text: arg_str(with, "name")?.to_string(), present: present(with) })
            }
            // A hit in the folder-wide search's list. The words a road gave are what is looked for
            // where it gave them, and the file's name otherwise: a heading drawn for a file nothing
            // was found in is the failure worth catching, and the name is what says it is there.
            (Domain::Files, "found") => Some(Expectation {
                text: match with.get("shows").and_then(|v| v.as_str()) {
                    Some(words) => words.to_string(),
                    None => arg_str(with, "name")?.to_string(),
                },
                present: present(with),
            }),
            // The encoding the row names. It is drawn as words and read as words, and the fold takes
            // the punctuation with it — `Shift_JIS` and `UTF-8` come back as their letters and digits
            // either way, which is the whole of what is being compared.
            (Domain::Files, "read-as") => {
                Some(Expectation { text: arg_str(with, "encoding")?.to_string(), present: present(with) })
            }
            // A line of git's own text, read off the shot the way an opened file's words are.
            (Domain::Files, "patch") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The branch's name and git's own words: both are text a road wrote or git wrote, and
            // neither is a word of the interface's, so both are read off the shot.
            (Domain::Files, "on-branch") => {
                Some(Expectation { text: arg_str(with, "name")?.to_string(), present: present(with) })
            }
            (Domain::Files, "git-said") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // The question git stopped to ask, on both of the halves a reading can answer for. What
            // `ask-asked` names is git's own sentence and what `ask-doing` names is the call inside
            // this side's frame — neither is a word of the interface's, so both are the same letters
            // whatever the machine's language is, which is what lets a reading judge them.
            (Domain::Files, "ask-doing") | (Domain::Files, "ask-asked") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // And the line git wrote on a stash, which is git's own sentence for the same reason.
            (Domain::Files, "stashed") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // A form named takes this away from the reading: both forms carry the same words, and
            // what separates them is punctuation the fold throws away and a size no reading reports.
            (Domain::Files, "reading") if picture(with) => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            (Domain::Files, "reading") if with.contains_key("as") => None,
            (Domain::Files, "reading") => {
                Some(Expectation { text: arg_str(with, "shows")?.to_string(), present: present(with) })
            }
            // ---- automation on screen ----------------------------------------------------------
            // A definition's own name and a library action's, off the row each is listed on. Both
            // are names the road gave, so a reading finds them on that list and nowhere in the
            // interface around it — which is what lets the absent half be read as well.
            //
            // A library action's row asked for its note is read on the note instead: those are the
            // road's own words as well, written only on that row, and a reading that found the name
            // alone would pass a row that had lost the line under it. A row asked for no line at all
            // is a missing thing no reading can place, so it is an eye's.
            (Domain::Automation, "action-listed") if arg_str(with, "note") == Some("") => None,
            (Domain::Automation, "action-listed") if with.contains_key("note") && present(with) => {
                Some(Expectation { text: arg_str(with, "note")?.to_string(), present: true })
            }
            // The automation the refusal names is a name the road gave it, so a reading finds it.
            (Domain::Automation, "scope-refusal-names") => {
                let name = arg_str(with, "names")?;
                Some(Expectation {
                    text: self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>")),
                    present: true,
                })
            }
            // The row names the automation, which is the road's word; the project beside it is the
            // road's word too, but a reading finds either on a shot of any row, so the name is enough.
            (Domain::Automation, "every-listed") => {
                Some(Expectation { text: self.target_label(with), present: true })
            }
            (Domain::Automation, "listed") | (Domain::Automation, "action-listed") => {
                Some(Expectation { text: self.target_label(with), present: present(with) })
            }
            // A box, where the road is asking about the box and not about the mark on it. The mark is
            // colour — an outline round the whole — and a reading answers which words are on a shot,
            // so a step naming it would pass on a build that had lost the mark and kept the name. That
            // is an eye's.
            (Domain::Automation, "pictured") if with.contains_key("unfed") => None,
            // A built-in's words are Amenbo's, drawn in the machine's language, and a road names one
            // by its key (`BUILTIN_WORDS`) — so a road has no word of its own on its screen or on its
            // box for a reading to find, and both are an eye's.
            (Domain::Automation, "builtin-read") => None,
            (Domain::Automation, "pictured") if with.contains_key("builtin") => None,
            (Domain::Automation, "pictured") => {
                Some(Expectation { text: arg_str(with, "name")?.to_string(), present: present(with) })
            }
            // The way out's name, written along the line that leaves by it. It is the name the road
            // gave that way out, so the picture is where it stands. A road that names no way out means
            // the one every box is born with, and where a line ends is the interface's own wording —
            // an eye closes both of those. So is a line that is not there: the way out's name may still be
            // written on the box it leaves, and a reading would find it and call the line drawn.
            (Domain::Automation, "line-pictured") if !present(with) => None,
            // A built-in's way out is Amenbo's word, drawn in the machine's language, as its box is.
            (Domain::Automation, "line-pictured") if with.contains_key("from_builtin") => None,
            (Domain::Automation, "line-pictured") => {
                Some(Expectation { text: arg_str(with, "exit")?.to_string(), present: true })
            }
            // What one row of the panel reads, where the road named a value. It is the road's own
            // word — a name it gave, a prompt it wrote — so a reading finds it in that row.
            (Domain::Automation, "panel-shows") => {
                Some(Expectation { text: arg_str(with, "value")?.to_string(), present: present(with) })
            }
            // One cell of the table of who carries each step out. An agent or a model the road named
            // is written in it, so a reading finds it there.
            (Domain::Automation, "carrier-shows") => {
                Some(Expectation { text: arg_str(with, "value")?.to_string(), present: present(with) })
            }
            // What the build screen lists under its head as being in the way. The reason itself is the interface's
            // sentence, but what it names is the road's: the input, the setting, the agent. So the
            // reading is taken on that name, and a road that named no `at` leaves the whole line to
            // an eye.
            (Domain::Automation, "launch") => {
                Some(Expectation { text: arg_str(with, "at")?.to_string(), present: present(with) })
            }
            // The test run's pane: the prompt is the road's own words and is written in the pane alone
            // — the panel beside the picture is closed while it stands — so the reading is taken on it,
            // and on the step's name where there is no prompt. A built-in has neither.
            (Domain::Automation, "test-pane") => match (arg_str(with, "prompt"), arg_str(with, "name")) {
                (Some(text), _) | (None, Some(text)) => Some(Expectation { text: text.to_string(), present: true }),
                (None, None) => None,
            },
            // The automation's name is the road's, and a row is where the tab would draw it.
            (Domain::Automation, "rows-name") => Some(Expectation { text: self.target_label(with), present: present(with) }),
            _ => None,
        }
    }

    fn action(&self, domain: Domain, op: &str, with: &Args) -> Result<String, String> {
        Ok(match (domain, op) {
            // Classifying at creation is a flag, and this face has no form field for it: the board's
            // new-card control takes a title. A road that means to walk it belongs on the terminal's
            // side, so this fails closed rather than quietly instructing a reader to file the task and
            // classify it afterwards — which is a different road, and one `classify-work-along-an-axis`
            // already walks.
            (Domain::Task, "create") if with.contains_key("dimension") => {
                return Err(
                    "the board's create takes a title alone — classifying at creation is the terminal's road"
                        .to_string(),
                )
            }
            // The board's one way to add a card is the "＋" on the todo column's head, which composes
            // the task in the right pane. A board with no task on it draws the first loop in place of
            // its columns, so there is no head to press there: a road that files its task from the
            // screen stands a task up in its world first.
            (Domain::Task, "create") => format!(
                "On the board, press the \"＋\" on the head of the todo column, and in the pane that opens on the right, create a task titled \"{}\".",
                req(with, "title")?
            ),
            // The same task, typed at a shell inside a pane — the twin of the decision's, and written
            // out for the same reason: what the band under the pane counts, and what the record keeps
            // of where it came from, are written only where the line ran with the pane's own variables
            // around it.
            (Domain::Task, "create-in-pane") => format!(
                "In {}, type `amenbo task add --title \"{}\" --actor ai` and run it. Leave what is already on the pane where it is — do not clear it — and confirm the line comes back saying the task was filed.",
                named_pane(with),
                req(with, "title")?
            ),
            // The one premise a reader settles where it is reported: the row that says the creation is
            // still open is the row carrying the button that ends it, so the move is opening the task
            // and pressing it rather than going anywhere else for it.
            // A creation this face will not let end is held rather than refused: the button is shut and
            // the axes still to answer are named beside it, so a line telling a reader to press it would
            // have them hunting for a press that was never on offer.
            (Domain::Task, "finish-creating") if with.contains_key("refused") => format!(
                "Open the task \"{}\" and find the button that finishes creating it shut, with the categories still to answer named beside it.",
                self.target_label(with)
            ),
            (Domain::Task, "finish-creating") => format!(
                "Open the task \"{}\" and press the button that finishes creating it.",
                self.target_label(with)
            ),
            // Finishing a task is a pick on its status pulldown that does not go through on its own: the
            // screen asks for the report first, in a dialog of its own, and only its confirm closes the
            // task. The report is written there rather than as a remark afterwards — it lands on the
            // timeline in the same write as the close, and a closed task takes no remark at all. The
            // board's drop onto the done column opens the same dialog; the pulldown is the one walked
            // here because it is on the pane the timeline is read off next.
            (Domain::Task, "done") => format!(
                "Open the task \"{}\", choose done on its status pulldown, write \"{}\" in the box the dialog asks for what was done, and press the button that marks the task done.",
                self.target_label(with),
                req(with, "report")?
            ),
            // Every other move along the status is the same pulldown with no question after it. The two
            // that end a task are not: the screen asks for their text first, and a status step carries
            // none — so they are refused here, and `done` is the op that walks that dialog.
            (Domain::Task, "status") => {
                let label = match req(with, "status")? {
                    "todo" => "to do",
                    "in_progress" => "in progress",
                    "blocked" => "blocked",
                    "done" | "rejected" => {
                        return Err("ending a task on this face asks for its text first — `done` is the op that walks that dialog".to_string())
                    }
                    other => return Err(format!("`status: {other}` is not a status a task's pulldown offers")),
                };
                format!("Open the task \"{}\" and choose {label} on its status pulldown.", self.target_label(with))
            }
            (Domain::Task, "assign") => format!(
                "Open the task \"{}\" and set its assignee to \"{}\".",
                self.target_label(with),
                req(with, "assignee")?
            ),
            // Watched rather than read once: the value comes on its own, some seconds after the move
            // in front of it, and going on before it has would read the task a moment too early.
            (Domain::Task, "wait-field") => format!(
                "Keep the task \"{}\" in sight until it shows {} = {}, for up to {} seconds. Go on as soon as it does; if it has not by then, go on anyway — the step after this one reads it.",
                self.target_label(with),
                req(with, "field")?,
                show(with.get("equals").ok_or("action `wait-field` needs `equals`")?),
                count(with, "seconds")?
            ),
            (Domain::Task, "comment") => format!(
                "Open the task \"{}\" and add the comment \"{}\"{}.",
                self.target_label(with),
                req(with, "text")?,
                self.mentioning(with)
            ),
            // The op names whichever of a task's own fields the step is setting, so the instruction names
            // those and no others: a line that recited the whole form would have the operator wondering
            // what to put in the fields the road never mentioned.
            (Domain::Task, "update") => {
                // The number a `mentions` asks for lands in the two fields that carry text, and the
                // loader has already held the step to naming one of them.
                let mentioned = self.mentioning(with);
                let set: Vec<String> = ["title", "notes", "due", "start", "priority"]
                    .iter()
                    .filter_map(|k| {
                        arg_str(with, k).map(|v| match *k {
                            "title" | "notes" => format!("its {k} to \"{v}\"{mentioned}"),
                            _ => format!("its {k} to \"{v}\""),
                        })
                    })
                    .collect();
                if set.is_empty() {
                    return Err("action `update` names no field to set".to_string());
                }
                format!("Open the task \"{}\" and set {}.", self.target_label(with), set.join(", "))
            }
            // The other half of writing a day: taking it back off. It is a move of its own on this face
            // and not an empty value handed to the same form — an emptied picker draws a day of its own,
            // so the screen keeps a button beside each day for the taking-off, and that button is what a
            // reader who wants the day gone has to find. The field is named by the CLI's own word for it,
            // the pair the two roads share, and the two days are the whole of what this face can take
            // back: a step naming anything else is turned away here rather than sending an operator to
            // look for a button the screen never draws.
            (Domain::Task, "clear") => {
                let day = match req(with, "field")? {
                    "due" => "due date",
                    "start" => "start date",
                    other => {
                        return Err(format!(
                            "action `clear` names `{other}`, and the screen offers no way to take that back"
                        ))
                    }
                };
                format!(
                    "Open the task \"{}\" and press the button beside its {day} that takes the day off.",
                    self.target_label(with)
                )
            }
            // Hanging a file on a record. Where it goes is the whole of the instruction, because the
            // screen keeps two ways in and they are not the same place: a record's own attachments have
            // a section of their own on its pane, and a remark's fold into the button under it.
            (Domain::Task, "attach") => format!(
                "Open the task \"{}\" and attach a file named \"{}\" to it, from the attachments section on its pane.{}",
                self.target_label(with),
                file_named(with)?,
                written_in(with)
            ),
            // The form's own selects, answered before the record goes in. It is one move rather than
            // two: what is chosen is written with the decision, so the line sends a reader to the form
            // and not to the pane afterwards.
            (Domain::Decision, "create") if with.contains_key("dimension") => format!(
                "Begin recording a decision titled \"{}\", choose \"{}\" for the category \"{}\" in the same form, and record it.",
                req(with, "title")?,
                req(with, "value")?,
                req(with, "dimension")?
            ),
            // The form the demand bites at, where a project will not have a decision left blank on an
            // axis. The task side's twin is the button that ends a creation: both are controls the
            // screen holds shut, so what the reader is sent to find is a shut control and the axes
            // named beside it — not a refusal to press for.
            (Domain::Decision, "create") if with.contains_key("refused") => format!(
                "Begin recording a decision titled \"{}\" and find the button that records it shut, with the categories still to answer named beside it.",
                req(with, "title")?
            ),
            (Domain::Decision, "create") => {
                format!("Create a decision titled \"{}\".", req(with, "title")?)
            }
            // The same record, typed at a shell inside a pane. It is written out rather than folded into
            // the create above because what it proves is where it was typed: the variables that say
            // which pane this is are on the terminals the window opens and nowhere else, so a form
            // filled in on the board and a line run in a pane leave two different records.
            //
            // The pane is not cleared first, unlike `workspace run`'s. The words a road typed into it
            // are how every step below names it, and a create that wiped them would take the road's own
            // way of pointing at a pane off the screen.
            (Domain::Decision, "create-in-pane") => format!(
                "In {}, type `amenbo decision add --title \"{}\" --actor ai` and run it. Leave what is already on the pane where it is — do not clear it — and confirm the line comes back saying the decision was recorded.",
                named_pane(with),
                req(with, "title")?
            ),
            // Ending a decision's writing, from its own pane. Unlike the creation the task pane holds
            // shut, this button is live and the refusal comes back from the press — so the line sends a
            // reader to press it, and what the road reads is the sentence that comes back and the
            // decision left where it was. A line that had them hunting for a shut button would describe
            // a screen that is not there. The button is named by what it does, because its wording is
            // the interface's own and is drawn in whatever language the run is in.
            (Domain::Decision, "finish-writing") if with.contains_key("refused") => format!(
                "Open the decision \"{}\", press the button that ends its writing, and confirm. The pane refuses the confirmation and names the categories still to answer, in the box the confirmation was made in.",
                self.target_label(with)
            ),
            (Domain::Decision, "finish-writing") => format!(
                "Open the decision \"{}\", press the button that ends its writing, and confirm.",
                self.target_label(with)
            ),
            // The other way out of the writing, on the same pane and behind the same confirmation. The
            // reason is written where the confirmation asks for it rather than being a field of the
            // record: what is typed there lands on the decision's timeline, so a road that means to
            // read it back later has to put it in through this box.
            (Domain::Decision, "reject") => match arg_str(with, "reason") {
                Some(reason) => format!(
                    "Open the decision \"{}\", press the button that turns it down, write \"{reason}\" where the confirmation asks why, and confirm.",
                    self.target_label(with)
                ),
                None => format!(
                    "Open the decision \"{}\", press the button that turns it down, and confirm.",
                    self.target_label(with)
                ),
            },
            // The same move on the other side. It is written out rather than shared with the task's,
            // because the pane it is made in is the decision's own and the road has to say which screen
            // the operator is standing on.
            (Domain::Decision, "comment") => format!(
                "Open the decision \"{}\" and add the comment \"{}\".",
                self.target_label(with),
                req(with, "text")?
            ),
            // The same bytes hung one level down, and the reason the two moves are written apart: a
            // remark carries no section, so its way in is the button standing under it. The remark is
            // named by what it says, which is what an operator has to read it off the timeline by —
            // nothing else on screen tells one remark from another.
            (Domain::Comment, "attach") => format!(
                "Find the comment \"{}\" and attach a file named \"{}\" to it, with the button for that under the remark itself.{}",
                self.target_label(with),
                file_named(with)?,
                written_in(with)
            ),
            // The words go into the box, and what they do to the board is the shot after this one. It is
            // written as a move rather than folded into the assert for the reason the other moves here
            // are: the screen it arrives at is the whole of the road, so it is photographed rather than
            // taken on trust.
            (Domain::Task, "narrow") => format!(
                "On the board, type {} into the search box over the columns.",
                self.typed(with)?
            ),
            // The same box on the decisions tab. It is written out rather than shared with the board's,
            // for the reason that tab's other moves are: the box sits over the decisions and not over the
            // columns, and a line that did not say which of the two an operator is standing at could be
            // walked on either.
            (Domain::Decision, "narrow") => format!(
                "On the decisions tab, type {} into the search box over the rows.",
                self.typed(with)?
            ),
            // The other narrowing on that board, opened and folded from the one control it has. The line
            // names that control by what it does rather than by its wording, the way every button here is
            // named: it is the only thing above the board that speaks about narrowing, and while the
            // values are folded away it is also the only thing that says any narrowing is on.
            (Domain::Task, "open-filters") => {
                "On the board, open the values to narrow by, from the control above the columns that says how many axes are narrowing."
                    .to_string()
            }
            (Domain::Task, "close-filters") => {
                "Fold the values away again from that same control, so the tasks have back the room they were taking."
                    .to_string()
            }
            // One press on one axis. The pair is named as the CLI writes it and not as the chips read,
            // because the chips read in whichever language the app was started in — the grammar is the
            // one name the screen and the terminal share, and an operator standing in front of the axis
            // can see which value it names. What is already chosen there is said out loud: each value is
            // a switch, so a press that cleared its neighbours would be a different move.
            (Domain::Task, "choose-filter") => format!(
                "In the values now open, press the one the CLI writes as `{}`, and leave whatever is already chosen on that axis chosen.",
                filter_pair(req(with, "axis")?, req(with, "value")?)
            ),
            // The same three moves on the decisions tab. They are written out rather than shared with the
            // board's, for the reason the decision's own comment is (above): the control sits over the
            // decisions and not over the columns, and a road that did not say which of the two tabs the
            // operator is standing on could be walked on either. What the lines ask for is the same act —
            // the panel is one panel — so the wording is kept parallel and only the screen differs.
            (Domain::Decision, "open-filters") => {
                "On the decisions tab, open the values to narrow by, from the control beside the search box that says how many axes are narrowing."
                    .to_string()
            }
            (Domain::Decision, "close-filters") => {
                "Fold the values away again from that same control, so the decisions have back the room they were taking."
                    .to_string()
            }
            (Domain::Decision, "choose-filter") => format!(
                "In the values now open, press the one the CLI writes as `{}`, and leave whatever is already chosen on that axis chosen.",
                decision_filter_pair(req(with, "axis")?, req(with, "value")?)
            ),
            // Onto the face that searches across the records, and through the hit standing on it. The
            // asking is part of the move rather than a step of its own: a hit cannot be pressed before
            // it is drawn, and what the shot after this catches is where the press landed.
            (Domain::Task, "open-hit") => format!(
                "Take the face that searches across every record, search it for {}, and press the ref on the hit for \"{}\".",
                self.typed(with)?,
                self.target_label(with)
            ),
            // Onto a smart view. The row is named by what it stands for and not by its label: the
            // sidebar is drawn in whichever language the app was started in, so a line written on the
            // wording would send the operator looking for a word this run never puts on screen.
            (Domain::Task, "open-view") => {
                format!("In the sidebar, press {}.", view_row(req(with, "view")?)?)
            }
            // The column at one of its two widths. The control is said by what it is drawn as
            // rather than by a word, because it carries none: its label is on it for a reader who
            // hovers and for a screen reader, and the sidebar is drawn in whichever language the app
            // was started in.
            //
            // The press is left off where the column is already standing where the step wants it.
            // Which width a run came up at is the device's business — it is kept between launches —
            // so a line that pressed unconditionally would fold the column on the run that had it
            // folded already.
            // The window's way back and way forward. They are said by what they are drawn as rather
            // than by a word, because they carry none — their labels are for a reader who hovers — and
            // by where they are, since the pair stands over both faces and nothing else there points
            // across.
            (Domain::Task, "back") =>
                "At the top-left of the window, press the arrow pointing left — the way back along where the window has been. The window goes back to the place it was at before the last move."
                    .to_string(),
            (Domain::Task, "forward") =>
                "At the top-left of the window, press the arrow pointing right, beside the one pointing left — the way forward again along where the window has been. The window goes to the place it was at before the last press of the way back."
                    .to_string(),
            (Domain::Task, "sidebar") => format!(
                "Have the column down the left of the ledger standing {}. What moves it is at the column's own foot — under the rows, outside what scrolls — a control in a frame of its own, drawn as an arrow run into the window's edge. Press it where the column is at the other width, and leave it where it is already at this one: the same press is what moves it back.",
                sidebar_width(with)?.wanted,
            ),
            // The moves that carry the screen from one shot to the next. They read as what to do and
            // not as what to confirm, because that is what they are — the shot they leave behind is
            // the screen after the move, which is how a road across screens is proven walked rather
            // than assumed.
            (Domain::Folder, "open-existing-card") => {
                "Open the card that links this folder to a project this device already holds."
                    .to_string()
            }
            (Domain::Folder, "choose-project") => format!(
                "In that card, choose \"{}\" among the projects this device holds.",
                req(with, "project")?
            ),
            // The first loop's one press. It is named by what it does rather than by what is written
            // on it, the way every other control on these roads is, and the folder it opens in is
            // deliberately not said: the card names that folder above the press, so an operator told
            // which one to expect could not tell a card that named the wrong one from a card that
            // named the right one.
            //
            // What follows the press is said, because it is the press landing: the workspace comes
            // up by itself and a pane is already open there. An operator left to find the workspace
            // for themselves would walk a road that passed whether or not the press did anything at
            // all.
            //
            // **Where the workspace comes up is not the same in both shapes**, so neither is named:
            // one window switches to it, and two brings the window it was split out into forward
            // (`app/src-tauri/src/windows.rs`). A line that named the face alone would read as a
            // failure on the road walked in two windows, where the press does land and the board is
            // not where it lands.
            (Domain::Folder, "start-terminal") => {
                "In the first loop, press the one move it offers — the one that starts a terminal in the folder the card names above it. The workspace comes up on its own — the face here where the app is one window, and the window it was split out into where it is two — with a pane already open in it and nothing asked."
                    .to_string()
            }
            // Two ops the CLI drives as one command apiece, and the screen as one form apiece. They
            // are the domain's own ops and not moves invented for the screen: what a road on screen
            // needs of its own is a card to open, never a project to raise.
            (Domain::Project, "create") => format!(
                "Take the way in that raises a project, name it \"{}\", choose a folder for it, and create it.",
                req(with, "name")?
            ),
            // Moving onto the face a project keeps for itself. It is written as a step rather than left
            // to a note in front of the road, for the reason every other move here is: the screen it
            // arrives at is shot, so a road that reads a row on this face has the arrival on it as
            // evidence rather than as something taken on trust.
            (Domain::Project, "open-settings") => format!(
                "Open the settings the project \"{}\" keeps for itself.",
                req(with, "project")?
            ),
            // Giving that face the image the project shows for itself, and taking it away again. Both
            // lines end at the button the form is written with, because that is where the store hears
            // about either: the picker and the button beside it change what is drawn and nothing else,
            // so a step that stopped at the choosing would leave the road reading a screen that had
            // moved on from a store that had not.
            //
            // The file is named, and where it is lying is not: these lines are rendered from the YAML
            // alone, and the folder a premise wrote into is made per run. The run says that path on its
            // way in, which is what an operator hunts the picker with.
            (Domain::Project, "set-icon") => format!(
                "On the settings the project \"{}\" keeps for itself, press the button that chooses an image for it, pick the file \"{}\" the run laid down, and save the form.",
                self.target_label(with),
                req(with, "file")?
            ),
            (Domain::Project, "clear-icon") => format!(
                "On the settings the project \"{}\" keeps for itself, press the button that takes its image away, and save the form.",
                self.target_label(with)
            ),
            // Back onto the board, and it says "again" because that is what is under test: what a screen
            // draws on arrival is not what it was holding before the road walked away from it.
            (Domain::Decision, "open-face") => {
                "Press the control that opens this project's decision records, beside the views its tasks are read on."
                    .to_string()
            }
            // The way back into the session that wrote the record. The row is pressed on the record's own
            // page, and the press leaves the ledger behind — so the step says only what was pressed, and
            // where it landed is the reading after it.
            (Domain::Decision, "press-made-in") => format!(
                "Open the decision \"{}\" and press the row under the heading that says which session made it — the one drawn with a keyboard beside a name.",
                self.target_label(with)
            ),
            (Domain::Project, "open") => format!(
                "Open the project \"{}\" again, from the list of projects.",
                req(with, "project")?
            ),
            // The two moves the classification side of this face has, and the manager is opened inside the
            // first of them: it is reached from the row above the board, which holds nothing beside the
            // way to add a category, so a step that sent a reader anywhere else would be describing a
            // screen that is not there.
            //
            // Neither line names the box by its label. What is drawn on it is each reader's own language,
            // and what the road means is the answer the box carries — so it is named by what it does, the
            // way every other control on these roads is.
            (Domain::Dimension, "required") => {
                let dimension = req(with, "dimension")?;
                match with.get("required").and_then(|v| v.as_bool()).unwrap_or(true) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn on the box that makes the category demand an answer.",
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn off the box that makes the category demand an answer.",
                    ),
                }
            }
            // How many values one record may answer the category with, on the box beside the one above.
            // Turning it off is the direction the store can refuse — a record still answering with
            // several is not quietly emptied out — so a road walking that way is walking toward a
            // refusal rather than toward a screen that changed.
            (Domain::Dimension, "cardinality") => {
                let dimension = req(with, "dimension")?;
                match with.get("multi").and_then(|v| v.as_bool()).unwrap_or(true) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn on the box that lets one task or decision answer it with several values.",
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn off the box that lets one task or decision answer it with several values.",
                    ),
                }
            }
            // Which side of the store the category classifies, set in that same manager. It is a pick
            // and not a box, unlike the two flags beside it: there are three answers, and the one every
            // category starts on is the wide one — so the line names the answer by what it leaves the
            // category classifying rather than by the word drawn on the control.
            (Domain::Dimension, "applies-to") => {
                let dimension = req(with, "dimension")?;
                let tail = match req(with, "side")? {
                    "task" => "to tasks alone",
                    "decision" => "to decisions alone",
                    "both" => "to both tasks and decisions",
                    other => return Err(format!("action `applies-to` does not know the side `{other}`")),
                };
                format!(
                    "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and set the control that says what it classifies {tail}.",
                )
            }
            // The value taken out of that same manager. A required category asks where the tasks
            // classified as it are to go before it lets one go, so the line says that too where a road
            // names somewhere — and it is named as an answer the screen asks for, not as a second move
            // the reader has to think of.
            (Domain::Dimension, "value-rm") => {
                let dimension = req(with, "dimension")?;
                let value = req(with, "value")?;
                match arg_str(with, "to") {
                    Some(to) => format!(
                        "Above the board, open the way into managing the project's categories, take the way that removes the value \"{value}\" from \"{dimension}\", answer that the tasks classified as it move to \"{to}\", and confirm.",
                    ),
                    None => format!(
                        "Above the board, open the way into managing the project's categories, take the way that removes the value \"{value}\" from \"{dimension}\", and confirm.",
                    ),
                }
            }
            // The key a category or one of its values answers to, renamed where a reader renames it. The
            // field sits beside the name in the same manager the box above is in, so the line walks in
            // the same way — and it says the key is typed rather than chosen, since what a reader is
            // being asked for is a word and not a pick.
            //
            // This face has no other door onto a key: a category raised on screen takes the one its id
            // gives it, and there is no field to name another in. So the road here is renaming, and a
            // step that named a key at a row's birth would be describing a screen that is not there.
            (Domain::Dimension, "rekey") => {
                let dimension = req(with, "dimension")?;
                let slug = req(with, "slug")?;
                match arg_str(with, "value") {
                    Some(value) => format!(
                        "Above the board, open the way into managing the project's categories, find the value \"{value}\" under \"{dimension}\", and type \"{slug}\" into the field beside its name that holds its key.",
                    ),
                    None => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and type \"{slug}\" into the field beside its name that holds its key.",
                    ),
                }
            }
            // Whether the axis retires its values by closing them instead of deleting them. The box sits
            // beside the one that names the time axis because the two are the same field — an axis holds
            // one role — and it is named by what it does rather than by its label, the way every other
            // control on these roads is.
            (Domain::Dimension, "closable") => {
                let dimension = req(with, "dimension")?;
                match with.get("closable").and_then(|v| v.as_bool()).unwrap_or(true) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn on the box that lets its values be closed instead of deleted.",
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn off the box that lets its values be closed instead of deleted.",
                    ),
                }
            }
            // Whether the axis's values carry an order a person chose — a box on the axis's row in the
            // same manager, beside the role boxes.
            (Domain::Dimension, "ordered") => {
                let dimension = req(with, "dimension")?;
                match with.get("ordered").and_then(|v| v.as_bool()).unwrap_or(true) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn on the box that gives its values an order.",
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn off the box that gives its values an order.",
                    ),
                }
            }
            // Whether a task on the axis waits for every value ordered before its own to close. The
            // switch sits on the axis's row; raising it asks first, saying how many tasks stop being
            // ready, and the line has the reader read that count before confirming. On an axis it does
            // not fit the switch is held down with the reason beside it, so there is no refusal to
            // meet on this road.
            (Domain::Dimension, "sequential") => {
                let dimension = req(with, "dimension")?;
                match with.get("sequential").and_then(|v| v.as_bool()).unwrap_or(true) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", turn on the switch that makes a task wait along its order, read how many tasks the question says stop being ready, and confirm.",
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories, find the row for \"{dimension}\", and turn off the switch that makes a task wait along its order.",
                    ),
                }
            }
            // Retiring one of that axis's values, and bringing it back. It is one button on the value's
            // own row rather than two side by side — it flips once it has been pressed — so the two
            // lines send a reader to the same place and name the direction. The button stands only under
            // an axis carrying the role, which is what the step before either of these puts there, and
            // it is shut on the last value a required axis still offers, which is the road's other half.
            (Domain::Dimension, "value-close") => format!(
                "Above the board, open the way into managing the project's categories, find the value \"{}\" under \"{}\", and press the button on its row that closes it. The row leaves the list as it closes — the panel folds the closed values away behind a button saying how many it holds — which is the closing landing, not the value going anywhere.",
                req(with, "value")?,
                req(with, "dimension")?
            ),
            (Domain::Dimension, "value-reopen") => format!(
                "Above the board, open the way into managing the project's categories, find \"{1}\", press the button under its values that says how many closed ones it holds, and on the row for \"{0}\" that comes out press the button that opens it again. This panel is the only face that draws a closed value at all, so it is the only one the way back is on — folded, but one press from a reader who came looking.",
                req(with, "value")?,
                req(with, "dimension")?
            ),
            // Following a task's wait to where it is cleared. The field is named by what it says, since
            // the pane has several fields of premises and this one is the only one whose entries open
            // another screen.
            (Domain::Task, "open-waiting-value") => format!(
                "Open the task \"{}\", and in the field of its pane headed with the values it waits for, press \"{} ({})\".",
                self.target_label(with),
                req(with, "value")?,
                req(with, "dimension")?
            ),
            // The window one value covers, written where a reader writes it: a pair of date controls on
            // the value's own row in that same manager, drawn only under an axis carrying the time-axis
            // role. An end nobody has written yet is a button saying so rather than an empty date field
            // — the webview draws an empty one with today faint inside it, which reads as a period
            // ending today — so the line says to press that side open before the date goes in. The end a
            // step leaves out is left standing: writing one end is what an open period is written as.
            (Domain::Dimension, "period") => {
                let dimension = req(with, "dimension")?;
                let value = req(with, "value")?;
                let tail = match (arg_str(with, "start"), arg_str(with, "end")) {
                    (Some(start), Some(end)) => {
                        format!("set the day it starts to {start} and the day it ends to {end}")
                    }
                    (Some(start), None) => {
                        format!("set the day it starts to {start}, leaving the other end as it is")
                    }
                    (None, Some(end)) => {
                        format!("set the day it ends to {end}, leaving the other end as it is")
                    }
                    (None, None) => {
                        return Err("action `period` names neither `start` nor `end`".to_string())
                    }
                };
                format!(
                    "Above the board, open the way into managing the project's categories, find the value \"{value}\" under \"{dimension}\", and in the pair of date controls on its row {tail}. An end carrying no date yet is a button saying so, which turns into a date field once pressed.",
                )
            }
            // Filing a task or a decision under one of the axis's values, from its own pane. The screen
            // keeps one control per axis there, so the axis is named as well as the value: a line naming
            // the value alone would leave a reader hunting the pane for which control carries it.
            (Domain::Dimension, "set") => format!(
                "Open the {} \"{}\" and, in the control its pane keeps for the category \"{}\", choose \"{}\".",
                self.target_noun(with),
                self.target_label(with),
                req(with, "dimension")?,
                req(with, "value")?
            ),
            // `dir` is a name and not a path here as it is everywhere else: which folder is linked is
            // the run's to decide, and what the scenario writes down is what to call the one it picked.
            (Domain::Folder, "bind") => format!(
                "In the folder picker that opens, choose a folder for this project — the road calls it \"{}\" — and open it.",
                req(with, "dir")?
            ),
            // The answer given to an offer nobody asked for. It names the button by what it does and
            // not by its wording: the two sit side by side in the same modal, and pressing the other
            // one is exactly the mistake this road exists to catch, so a line a reader could satisfy
            // either way would be no line at all.
            //
            // The refusal is the only answer the driver takes, and the reason is what an acceptance
            // leaves behind: a login registration with the OS, outside the throwaway store and
            // outside anything the run can hand back. That half is walked on real machines.
            (Domain::Store, "nudge-answer") => match req(with, "answer")? {
                "no" => "In the offer standing on screen, press the button that declines it — the one that changes no setting."
                    .to_string(),
                other => {
                    return Err(format!("action `nudge-answer` does not know the answer `{other}`"))
                }
            },
            // The band saying where the plugins went, put away. It carries one control and asks
            // nothing, so the line says which control rather than which answer — and it says what the
            // press is for, because the putting away is the thing under test: the window is marked
            // told by this press, and a band that went away over a write the store refused would be
            // the failure a road here exists to catch.
            (Domain::Store, "handover-away") =>
                "In the band saying the plugins are part of Amenbo now, press the control that puts it away — the one at its right-hand end, which is the only thing on it to press. The band goes once the store has taken the record of it; one that stays up with a line of its own underneath has not been recorded, and that is what the step after this reads."
                    .to_string(),
            // The language the interface is read in, changed where a reader changes it. The step names
            // the code the store keeps rather than the word standing in the list, which is each
            // language's own name for itself — a table the harness would then hold a second copy of,
            // and be wrong about the day one of the nineteen is renamed.
            //
            // Coming back is part of the step and not a note beside it: the setting is on a screen of
            // its own, and the assert after this one is about a listing somewhere else.
            (Domain::Store, "set-language") => format!(
                "In Amenbo's own settings, set the language the interface is read in to the one whose code is \"{}\", then return to the screen the road was on.",
                req(with, "language")?
            ),
            // The view a project raised without one of its own comes up in, changed where a reader
            // changes it — the same screen the language above sits on. The step names the word the
            // store keeps rather than the one standing in the pull-down, for the reason the language
            // step does: the four are drawn in the reader's own language, and a table of those here
            // would go wrong the day one of them is reworded.
            //
            // Returning is part of the step for the same reason too: what this setting decides is on
            // another screen entirely, and the road walks there next.
            (Domain::Store, "set-default-view") => format!(
                "In Amenbo's own settings, set the view a newly created project opens in to the one stored as \"{}\", then return to the screen the road was on.",
                req(with, "view")?
            ),
            // The run of the app ending and another coming up. The only step nobody at the screen
            // carries out: the run owns the app it shoots, so ending this one and starting the next
            // on the same store is the harness's, done in the walk itself, and it is already over by
            // the time the step is handed over. What the operator is asked for is what they alone
            // can say — that the window in front of them is a new one, drawn by an app that came up
            // on its own, rather than the one they had been working in all along.
            (Domain::Store, "run-again") =>
                "Nothing to press: the run has ended Amenbo and started it again on the same store, and the window on the screen is the one the new run drew. Confirm the app you were working in has gone and this one came up in its place — it opens where a fresh launch opens, with nothing of the last run's doing carried out again in front of you — and bring it forward if anything else is standing over it."
                    .to_string(),
            // An agent taken back off the machine. The harness's too, and for the same reason: the
            // program lies in the run's own directory, which nobody at the screen can name. It is
            // already gone when the step is handed over, and nothing on the screen moves for it —
            // Amenbo is still holding the answer it was last given, and finding out is the next
            // step's.
            (Domain::Workspace, "take-away") => format!(
                "Nothing to press: the run has taken `{}` off this machine, and the screen has not changed for it — Amenbo goes on believing it can start that agent until something asks the machine again. Confirm the screen is standing where the step before this one left it.",
                req(with, "command")?
            ),
            // The way out of the app pressed, and nothing answered yet. It is the gesture alone: what
            // comes of it is the app's own business, and which of the two it turns out to be is what
            // the road is reading.
            //
            // The two doors are said apart rather than left to whoever is standing there. An operator
            // told to "quit Amenbo" presses whichever is nearer, and the two arrive by different
            // roads — one through a menu item this app wrote, one through the run loop — so half the
            // gate would go unwalked and the manifest would not say which half.
            //
            // Where a question comes up, nothing is pressed on it here. Reading that it is standing
            // is the whole of this step, and `answer-quit` is the next one — which is what lets a road
            // put a reading between the press and the answer.
            (Domain::Store, "quit") => {
                let door = match arg_str(with, "how").unwrap_or("menu") {
                    "menu" => "Ask Amenbo to end from its own menu — the item ⌘Q reaches, and not the machine's own way of forcing an application to stop.",
                    "last-window" => "Press the close at the corner of Amenbo's window. It is the only window the app has up, so what this asks for is the app itself and not one window of several.",
                    other => {
                        return Err(format!(
                            "action `quit` does not know the way out `{other}` — it is menu or last-window"
                        ))
                    }
                };
                if flag(with, "asks")? {
                    format!(
                        "{door} Amenbo does not end: a question comes up on its board instead, because something is still running in a pane. Read it and press nothing — the answer is the next step. Bring the board forward if anything is standing over it."
                    )
                } else {
                    format!(
                        "{door} Nothing is asked and Amenbo ends, there being no terminal open to lose. Confirm both halves — that nothing came up in the way, and that the app you were working in has gone. The run then brings another up on the same store, so the window on the screen after that is a new one."
                    )
                }
            }
            // The answer given to that question, and the step the app actually goes out on.
            //
            // `answer` is which way, and it is left out for `leave` — the answer the question was
            // raised on the way to. Each is said here by what it does rather than by what it reads:
            // the words are the interface's own and the run's language is whatever the machine is set
            // to.
            //
            // **What the question says is that a terminal is going, and nothing about what any of
            // them was doing.** So there is nothing here to read against a road's own
            // words — the reading is on the ledger, one step later, where a reservation left standing
            // is a fact and not a screen's guess.
            //
            // Everything but `cancel` ends the app, and the line says so along with what the run does
            // next: the operator watches the app they were working in go, and the harness brings
            // another up on the same store, because a shot is aimed at a pid and an app that has gone
            // has none.
            (Domain::Store, "answer-quit") => {
                let back = " The run then brings Amenbo up again on the same store, so the window on the screen after that is a new one.";
                let question = "The question standing on the board says every terminal open in Amenbo is about to end. Read it, and confirm it names no task and offers nothing to choose between beyond going and staying.";
                match arg_str(with, "answer").unwrap_or("leave") {
                    "leave" => format!(
                        "{question} Answer it yes. Nothing on the ledger is moved: Amenbo ends with every terminal that was open in it, and every reservation one of them made is still held.{back}"
                    ),
                    "cancel" => format!(
                        "{question} Answer it no. Nothing happens at all: the question goes, Amenbo is still running, and every pane is where it was."
                    ),
                    other => {
                        return Err(format!(
                            "action `answer-quit` does not know the answer `{other}` — it is leave or cancel"
                        ))
                    }
                }
            }
            // The screen the two faces are made on, opened. It is a step of its own rather than a
            // clause on the ones below because the road walks it twice, and the second walk is what
            // the road is for: a slot redrawn under the operator's eye says the screen heard, and only
            // coming back to it says the store did.
            (Domain::Store, "open-settings") => "Open Amenbo's own settings.".to_string(),
            // A skin, on the screen it is chosen from. Four of the five moves are here; taking one
            // off the device is the fifth and has no screen at all — the window offers taking a
            // skin *off*, which is putting none on, and nothing on it removes a file. An op with
            // no line is refused by name, which is the answer a road asking for that one deserves.
            //
            // The file is named and where it is lying is not, the way every other step that points
            // at a file does it: these lines are rendered from the YAML alone, and the folder the
            // run writes into is made per run. The run says that path on its way in.
            // No file is named here, because on this face the road does not read what came out: the
            // window's own save dialog decides the name, and the step is that a document was
            // written at all.
            (Domain::Store, "skin-template") => "In the appearance part of Amenbo's own settings, press the button that writes out a skin to start from, and save it into the folder the run laid down, under whatever name is offered."
                .to_string(),
            // Reading a file over without taking it in. The window does both on one panel — what is
            // pressed to choose a file draws the judgement, and taking it in is a second press — so
            // this line stops at the judgement and says so.
            (Domain::Store, "skin-validate") => format!(
                "In the appearance part of Amenbo's own settings, choose the file \"{}\" the run laid down to be read over. Read the judgement that comes up beside it and press nothing else: this step is the reading, not the taking in.",
                req(with, "path")?
            ),
            (Domain::Store, "skin-add") => format!(
                "With the judgement of \"{}\" on the screen, press what takes it in.",
                req(with, "path")?
            ),
            // Handing a held skin back out. The file is named here where the starting point's is
            // not: what comes out is taken in again further down the road, so the operator and the
            // step after them have to mean the same file. Where it is lying is still not said —
            // these lines are rendered from the YAML alone, and the run says that path on its way
            // in.
            (Domain::Store, "skin-write-out") => format!(
                "In the appearance part of Amenbo's own settings, with the skin called \"{}\" the one that is on, press what hands it over, and save it into the folder the run laid down as \"{}\".",
                req(with, "name")?,
                req(with, "path")?
            ),
            // Putting one on, or taking off whatever is on. The word `none` is not a skin's name and
            // cannot be one, so the two are told apart by it rather than by a second op.
            (Domain::Store, "skin-use") => match req(with, "name")? {
                "none" => "In the appearance part of Amenbo's own settings, take off whatever skin is on, so the colours the build ships with are what is drawn.".to_string(),
                name => format!(
                    "In the appearance part of Amenbo's own settings, choose the skin called \"{name}\" from the list, and press what makes the one being tried on the one that is worn."
                ),
            },
            // Giving a face its image, and taking it away again. Neither line ends at a button the way
            // a project's icon does: this row writes the store as the picker closes, so a step that
            // waited for a save would be waiting for a press the screen has none of.
            //
            // The file is named and where it is lying is not, for the reason the project's own icon
            // step gives: these lines are rendered from the YAML alone, and the folder a premise wrote
            // into is made per run. The run says that path on its way in.
            (Domain::Store, "set-avatar") => format!(
                "In the row of avatars in Amenbo's own settings, on the slot for the {} face, press the button that chooses an image and pick the file \"{}\" the run laid down.",
                facet_face(with)?,
                req(with, "file")?
            ),
            (Domain::Store, "clear-avatar") => format!(
                "In the row of avatars in Amenbo's own settings, on the slot for the {} face, press the button that puts back the pattern Amenbo draws for a face with no image of its own.",
                facet_face(with)?
            ),
            // The one answer the report takes, and the only button on it that writes anything. Closing the
            // report is not among them: it records nothing and is spent the moment the project is opened
            // again, which is a road that ends where it started rather than one this scenario walks.
            (Domain::Repo, "ai-launch-consent") => match req(with, "answer")? {
                "no" => "On the report about this project's folders, press the button that declines having their AI started on Amenbo.".to_string(),
                other => {
                    return Err(format!("action `ai-launch-consent` does not know the answer `{other}`"))
                }
            },
            // The button beside it that answers nothing. The instruction names it by what it does rather
            // than by its label, since the label is a word of the interface and the two buttons sit side
            // by side — pressing the wrong one is the mistake this road is written to catch, so the line
            // must not be one a reader can satisfy either way.
            (Domain::Repo, "ai-launch-close") => {
                "On the report about this project's folders, press the button that only takes it off the screen — the one that answers nothing."
                    .to_string()
            }
            // Which of the tools on offer the text is for. Only a folder that points at none is offered
            // more than one, so this is where that road parts from the traced one — and picking a tool
            // the folder shows no trace of is what proves the catalog is standing behind the picker,
            // since the text that follows is that tool's and no other's.
            (Domain::Repo, "ai-launch-pick") => format!(
                "On the report about this project's folders, choose \"{}\" among the tools it offers text for.",
                req(with, "tool")?
            ),
            (Domain::Repo, "ai-launch-copy") => format!(
                "On the report about this project's folders, press the button that takes the text for \"{}\".",
                req(with, "tool")?
            ),
            // Dropping the answer, from the project's own face. It names no answer, since it does not put
            // one: what it leaves behind is the project as it was before it was ever asked, and which
            // answer was there is said by the assert in front of it.
            (Domain::Repo, "ai-launch-consent-clear") => {
                "In this project's own settings, press the button that clears its answer about starting its AI on Amenbo."
                    .to_string()
            }
            // The same two moves on the settings screen. They name that screen rather than a report,
            // because where they are walked there is none: the folder is wired, so nothing is being
            // reported and the operator sent to a report would find no such thing. What they are for is
            // the reader who wired one tool and moved to another, and the pick is the half that proves
            // the catalog is standing behind it — a tool the folder shows no trace of is reachable only
            // if every one Amenbo knows is on offer.
            (Domain::Repo, "ai-launch-request-pick") => format!(
                "In this project's own settings, choose \"{}\" among the tools it offers the text for.",
                req(with, "tool")?
            ),
            (Domain::Repo, "ai-launch-request-copy") => format!(
                "In this project's own settings, press the button that takes the text for \"{}\".",
                req(with, "tool")?
            ),
            // The fold that holds the other way in. It is named by what is behind it rather than by its
            // label, the label being a word of the interface — and the line says the apps come up with
            // it, since a fold that opened onto nothing is the state every assert after this reads
            // against.
            (Domain::Repo, "mcp-open") => {
                "Open the screen where an AI is connected — the one that lists the apps Amenbo knows, \
                 each row folded to its name, whether it is set up, and the folders it reaches. Open it \
                 again where the road has already been on it: what a row says has to be read now, not \
                 remembered from before the road left, and it comes back with every row folded."
                    .to_string()
            }
            // Ticking a row and taking its road. The row is said to be open, the rows standing folded
            // and the ticks being what is under one — said as a state rather than as a press, because
            // the step before it may have opened that row already and a second press on the head would
            // fold it shut. Every project that is to be ticked is named, and the rest are said to be
            // left clear, because what goes out is the whole selection and not the difference — an
            // operator who added to what was already ticked would be walking the move this screen
            // exists to have taken away.
            (Domain::Repo, "mcp-choose") => format!(
                "With the row for \"{}\" open, tick exactly these projects on it and leave every other \
                 one clear:{}. Then take the one road that row offers — press its button, and where it \
                 asks where to put a file, put it somewhere you can find again.",
                req(with, "app")?,
                names(with, "projects")?
            ),
            // The three answers the tick's band takes, each button named by what pressing it leaves
            // behind rather than by its wording: the labels are words of the
            // interface, and the three sit side by side on the one band — which of them was pressed
            // is exactly what the assert after this has to be able to trust.
            //
            // All three are walked, where the login nudge takes only the refusal: a yes there
            // registers this machine's login with no way back on the road, while a yes here is
            // taken back by moving the settings row to off before the run ends.
            // ---- notifications: the device's shelf, and what a project sends through it ----
            // The shelf is in Amenbo's own settings and the selection in the project's, which is the
            // decision this road exists to walk: a reader who could not find the second half would
            // have a connection written and nothing sending through it.
            (Domain::Notify, "raise") => format!(
                "In Amenbo's own settings, under the notification targets, add a target of the kind `{}` and name it `{}`.",
                req(with, "kind")?,
                req(with, "name")?
            ),
            // The credential is typed into a box that is masked and cannot be read back, so the step
            // says to type it rather than to check it afterwards — what a later step reads is that one
            // is held, never which.
            (Domain::Notify, "connect") => {
                let mut said = vec!["Open that notification target's own form and fill its connection in".to_string()];
                for (key, what) in [
                    ("smtp_host", "the server"),
                    ("smtp_user", "the account"),
                    ("mail_from", "the address to send from"),
                    ("secret", "the credential (the masked box)"),
                ] {
                    if let Some(value) = with.get(key).and_then(|v| v.as_str()) {
                        said.push(format!("{what} as `{value}`"));
                    }
                }
                format!("{}. Then save.", said.join(", "))
            }
            (Domain::Notify, "mark-default") => "On that notification target's form, press the button that makes it the default — where a newly created project starts out pointing.".to_string(),
            (Domain::Notify, "remove") => "On that notification target's form, press the button that removes it, and confirm. The line in front of the press says how many projects lose it.".to_string(),
            (Domain::Notify, "report") => match req_bool(with, "on")? {
                true => "In this project's settings, switch its notifications on.".to_string(),
                false => "In this project's settings, switch its notifications off — leaving the targets and the events it had chosen exactly where they are.".to_string(),
            },
            (Domain::Notify, "carry") => match req_bool(with, "on")? {
                true => "In this project's settings, select that notification target, so this project sends through it.".to_string(),
                false => "In this project's settings, unselect that notification target. It stays on the device's shelf.".to_string(),
            },
            (Domain::Notify, "address") => format!(
                "In this project's settings, address its mail to `{}`.",
                req(with, "to")?
            ),
            (Domain::Notify, "choose") => match req_bool(with, "on")? {
                true => format!("In this project's settings, tick `{}` among the events it reports.", req(with, "event")?),
                false => format!("In this project's settings, untick `{}` among the events it reports.", req(with, "event")?),
            },
            // ---- the Viewer ----
            // The switch, which this face is the only one that has. The terminal's `viewer` group
            // opens with setup, the pairing and the carrying and has no word for it, so a road that
            // throws it is a screen road by necessity rather than by choice.
            (Domain::Viewer, "carry") => match req_bool(with, "on")? {
                true => "In Amenbo's own settings, under Viewer, set the sync switch to on.".to_string(),
                false => "In Amenbo's own settings, under Viewer, set the sync switch to off. What is already queued is kept, which the line under it says.".to_string(),
            },
            // Opening the form that builds the server. **Nothing past this is walked**: what is
            // behind it is a Cloudflare account somebody owns, so the road stops at the form.
            (Domain::Viewer, "stand-up") => "In Amenbo's own settings, under Viewer, press the button that creates the server on Cloudflare.".to_string(),
            (Domain::Tick, "banner-answer") => match req(with, "answer")? {
                "start" => "In the band offering to watch due dates, press the button that starts the hourly check — the one that answers yes and registers the timer."
                    .to_string(),
                "never" => "In the band offering to watch due dates, press the button that declines it for good — the one whose answer is a no that only the settings row takes back."
                    .to_string(),
                "later" => "In the band offering to watch due dates, press the button that only puts the question off — the one that answers nothing and leaves it to come back tomorrow."
                    .to_string(),
                other => {
                    return Err(format!("action `banner-answer` does not know the answer `{other}`"))
                }
            },
            // The settings row moved. The move and what it writes are one instruction, the way a
            // form's save is: a row read in its new position with nothing written behind it would be
            // evidence of an answer the store never received. The row has two positions, so the one
            // to leave it in is named by what it does rather than by the word drawn on it.
            (Domain::Tick, "set") => match req(with, "position")? {
                "on" => "In Amenbo's own settings, move the hourly check's row to the position that turns the check on — the answer becomes a yes and the timer is registered."
                    .to_string(),
                "off" => "In Amenbo's own settings, move the hourly check's row to the position that turns the check off — the answer becomes a no and the registration is taken away."
                    .to_string(),
                other => {
                    return Err(format!("action `set` does not know the position `{other}`"))
                }
            },
            // ── the workspace ─────────────────────────────────────────────────────────────
            // Which face the one window is showing. The segments are named by what each shows rather
            // than by the word drawn on them, since those words are the interface's own and the run's
            // language is whatever the machine is set to.
            (Domain::Workspace, "show-face") => match req(with, "face")? {
                "tasks" => "In the pair of segments at the top of the window, press the one that shows the ledger — the tasks, the projects and the board."
                    .to_string(),
                "workspace" => "In the pair of segments at the top of the window, press the one that shows the workspace — the folders, the project tabs, the panes and the columns beside them."
                    .to_string(),
                other => {
                    return Err(format!("action `show-face` does not know the face `{other}`"))
                }
            },
            // The way in, and the one control a face with no folder yet has on it. The step says what
            // choosing does rather than what the button reads, for the reason `show-face`'s does: the
            // words are the interface's own and the run's language is whatever the machine is set to.
            // What is worth confirming while walking it is that nothing else is asked — no name, no
            // submit — since the whole of this road is one press and a folder.
            (Domain::Workspace, "open-folder") => format!(
                "On the workspace, press the one control it offers — the way in in the middle — and in the picker that opens choose a folder the road calls \"{}\". The folder is bound to the project the face is on, and on a machine with no project it raises the one it belongs to. Either way the face moves on by itself as soon as the picker closes — a pane opens on the agent this folder starts with, or the face offers the ones it found, or it says it found none, or it says the folder belongs to another store — and nothing is named and nothing is submitted.",
                req(with, "dir")?
            ),
            // Getting to a plain shell, which is what a road that speaks in a pane speaks to. It is
            // written for the three shapes the face can be in rather than for one press, because
            // which of them is on screen is the run's machine's business and not the road's — an
            // operator told only "choose the plain shell" would be hunting for a control that is not
            // on theirs.
            //
            // **Which shape applies is said, and not left to whichever control is easiest to find.**
            // A page with one pane on it draws an empty frame beside it, and that frame carries the
            // same list of what to open with — so an operator reading the shapes as a menu takes the
            // frame, and the road walks on with two panes where it asked for one. That is not a step
            // that fails: it fails several steps later, where the page is full and there is no empty
            // frame left for the step that wanted one (walked on v22.3.0,
            // `stack-the-two-panes-so-each-keeps-the-whole-width` step 06). So the pane already
            // standing is named as the one this opens in, and the empty frame is said to be for a
            // face with no pane on it at all.
            //
            // **The agent already running is ended by a press and not by a line typed at it.** The
            // first line a person sends into a pane nobody has named is what names it, and a naming
            // by typing never replaces one (`amenbo_core::frames`) — so a step that ended the agent
            // by typing `exit` would leave every pane it walked through called `exit`, and the words
            // a road types afterwards to name the pane its own way would land on a frame that
            // already has a name. Control-D is the end of input rather than a line, and a press held
            // with a modifier is not part of a line at all (`app/src/talk/frames.ts`), so the naming
            // is still the road's to make. It is the same reason `run` clears by pressing.
            (Domain::Workspace, "open-shell") =>
                "Open a plain shell in the pane — the terminal with no agent started in it — and in the pane already standing on the page, never in a new one: a page with a pane on it draws an empty frame beside it carrying this same list, and opening a shell there would leave the road with two panes where it asked for one. Where that pane is already running an agent, end it first by holding control and pressing D, which is the end of input and not a line sent into the pane — do not type a command to end it, the words on a pane being how every step below says which pane it means and never this step's to add to. The row under a pane whose program has ended is where what to open with is chosen, and the plain shell is on the list. Only where no pane is standing at all is the frame the way in: the same list is on the frame itself, above the press that opens it, so choose the plain shell there and then press to open. Where the face is offering several agents, or saying it found none it can start, the plain shell is a button on what it is showing. Every way round, a prompt comes up in the pane, and the page carries no pane this step was not asked for."
                    .to_string(),
            // Writing a command of the reader's own down on the frame. Two fields and a
            // press, and the reading that matters is taken before the press: what is registered runs
            // in a terminal exactly as it stands, so the frame has to say so while there is still
            // something to change.
            (Domain::Workspace, "register-start") => format!(
                "On the workspace, find the empty frame — the box on the page that is not a terminal — and under the row of things a pane can be opened with, press the control that registers a command of your own. Fill the two fields it opens: the name \"{}\", and the command line `{}` written exactly as it stands here, spaces and quotes and all. Before saving, confirm the frame shows that same line back as what will run in the terminal. Then save.",
                req(with, "name")?,
                req(with, "line")?,
            ),
            // Opening a pane on one. It is the same two moves the plain shell is opened by — choose,
            // then press — and it is written as its own step because what is being proved is that a
            // row nobody catalogued is pressable at all.
            (Domain::Workspace, "open-registered") => format!(
                "On the empty frame, choose \"{}\" from the row of things a pane can be opened with — it stands among them after the ones Amenbo lists and before the plain shell — and press to open. A pane comes up and the command runs in it.",
                req(with, "name")?
            ),
            // Choosing an agent on the row and stopping there. What it is for is the row under it:
            // the model row is asked of one agent, so it is not drawn until one is on.
            //
            // The agent is named by where it stands and never by what it is called, which is the
            // rule every reading of this row is written to (`opens-with`). What the operator is told
            // to expect afterwards is the row appearing — a frame that drew no model row here is the
            // fault this step catches on its own.
            // Named rather than counted along, which a road may do once it has stood the machine up:
            // the row then holds the catalog's own commands, so the name is one the operator will
            // find on it. Said as the row draws it, which is the provider's own name.
            (Domain::Workspace, "pick-start") if arg_str(with, "agent").is_some() => {
                if with.contains_key("at") {
                    return Err(
                        "action `pick-start` was given both `agent` and `at` — they are two ways of saying which thing on the row, and a step that said both would leave the choosing to whoever read it"
                            .to_string(),
                    );
                }
                format!(
                    "On the workspace, look at the empty frame — the box on the page that is not a terminal — and at the row of things a pane can be opened with. Choose **{}** on that row by its name, and press nothing else. Do not press what opens the pane. Confirm a second row comes up under the one you chose on, asking which model that agent starts on, and that under it the frame writes out the line the press would run.",
                    req(with, "agent")?
                )
            }
            (Domain::Workspace, "pick-start") => match arg_str(with, "at").unwrap_or("first") {
                "first" =>
                    "On the workspace, look at the empty frame — the box on the page that is not a terminal — and at the row of things a pane can be opened with. Choose the **first** thing on that row, and press nothing else: the row is drawn in Amenbo's own order — the agents it lists, then any command registered on this machine, then the plain shell — so the first of them is one of the agents whatever this machine has on it. Do not press what opens the pane. Confirm a second row comes up under the one you chose on, asking which model that agent starts on, and that under it the frame writes out the line the press would run."
                        .to_string(),
                // The second of them, which a road asks for when the fault it is about lives on some
                // providers and not on others. It is still a position and still not a name.
                "second" =>
                    "On the workspace, look at the empty frame — the box on the page that is not a terminal — and at the row of things a pane can be opened with. Choose the **second** thing on that row, and press nothing else: the row is drawn in Amenbo's own order, so the second of them is the second of the agents Amenbo lists that this machine has. Do not press what opens the pane. Confirm a second row comes up under the one you chose on, asking which model that agent starts on, and that under it the frame writes out the line the press would run."
                        .to_string(),
                other => {
                    return Err(format!(
                        "action `pick-start` does not know the position `{other}` — the row is chosen at its `first` or its `second`, and never by naming an agent"
                    ))
                }
            },
            // Naming the model. Two shapes and one of them is the road's: on a stood-up machine the
            // agents are stand-ins that say what they are and stop, so no list comes back for any of
            // them and the row is the one a provider with no list draws — a box to write a name in.
            // A row of names to press here is a machine answering for a tool the run did not put
            // there, and the step says so rather than leaving the operator to pick something.
            (Domain::Workspace, "pick-model") => match req(with, "name")? {
                "none" => "On the model row under the agent you chose, press the first thing on it — the one that says the agent starts on whatever its own settings already say. It is a choice like any other and not a way of not answering: what it does is take a model back off. Press nothing that opens the pane."
                    .to_string(),
                // Which shape the row took, and every one of them says what it must not be looking
                // at: the three are told apart by what is drawn, so a step that found the wrong one
                // has learnt something about the answer that came back and must say so rather than
                // making the choice some other way.
                name => match arg_str(with, "how").unwrap_or("write") {
                    "write" => format!(
                        "On the model row under the agent you chose, write `{name}` into the box the row offers for a model name — the whole of it, exactly as it stands here. That box is the row's shape where the agent's own command answered with no list of models, which is what every agent on a machine stood up without one answers: if the row instead offers a set of names to press and no box to write in, this step has failed, because something on this machine answered for a tool the run did not put there. Press nothing that opens the pane."
                    ),
                    "press" => format!(
                        "On the model row under the agent you chose, press `{name}` — one of the names on that row, which is what the agent's own command answered with when it was asked. The whole answer is drawn here, so the name is on the row and there is no box above it to narrow the row with: a box to write a model name in and no names to press means the answer never came, and this step has failed. Press nothing that opens the pane."
                    ),
                    "narrow" => format!(
                        "The model row under the agent you chose is longer than it draws — it stops at the length of the row and says how many more there are — so above it is a box for narrowing it down. Type `{find}` into that box. The row comes down to the names carrying those characters; press `{name}` on what is left. If there is no box above the row, this step has failed: the answer that came back was short enough to draw whole, and the narrowing is what a long one is reached by. Press nothing that opens the pane.",
                        find = req(with, "find")?,
                    ),
                    other => {
                        return Err(format!(
                            "action `pick-model` does not know the shape `{other}` — the row is a box to write in (`write`), a set of names to press (`press`), or a long set reached through a box that narrows it (`narrow`)"
                        ))
                    }
                },
            },
            // The press that opens the pane on both rows' answers. What it says about the pane is
            // only that it came up: what is *in* it is the next step's, and that is the whole point
            // of parting them — the press is Amenbo acting on what it drew, and the reading is a
            // program saying what it was started with.
            (Domain::Workspace, "open-next") =>
                "On the pane whose program has stopped, find the row the frame draws under it — the list of what a pane can be started with, already set to what was running there, with the press beside it — and press that, leaving the list exactly as it came up. A terminal comes up in that same pane, on what the list was showing."
                    .to_string(),
            (Domain::Workspace, "open-again") =>
                "On the workspace, find the frame standing with nothing running in it — the box the press put back, which carries one control in the middle of it and no row of things to open with above — and press that control. Choose nothing: there is nothing to choose, the frame having been given the pane and the way back into it and neither the folder nor the provider. A terminal comes up there, in the folder the project is bound to and on whatever this machine last opened a pane with."
                    .to_string(),
            (Domain::Workspace, "open-start") =>
                "On the empty frame, press what opens a pane — the press under the rows, the one the frame has been saying would run that line. Choose nothing first: what is on the row of agents and what is named on the model row under it are what the steps before this one set, and pressing anything else now would open the pane on a different answer. A pane comes up in the frame's place, with the program running in it."
                    .to_string(),
            // The project's own answer, given where it is given: the settings screen's Agent field. It is
            // saved with the rest of the screen, so the press is part of the move.
            (Domain::Workspace, "project-agent") => format!(
                "Open this project's settings, choose **{}** in its Agent field by its name, and press Save. Confirm the screen says it saved.",
                req(with, "agent")?
            ),
            // ── Moving a pane that is already running ─────────────────────────────────────────────
            // Opening the candidates. The row is under the box a pane is written in — the last line
            // of the pane's own column — and it says the model the pane was last moved to, or simply
            // that there is a model to choose.
            (Domain::Workspace, "open-models") => format!(
                "Press the row under {pane} that names its model — the quiet line below the box a line is written in, at the very bottom of that pane's column. Candidates come up over the pane. Press none of them yet. A pane with no such row is a pane running something Amenbo cannot name — the plain shell, or a command registered on this machine — and this step has failed if the pane the road opened is one of those.",
                pane = named_pane(with),
            ),
            // Pressing one. The three shapes are `pick-model`'s, and each says what it must not be
            // looking at for the same reason that one does.
            (Domain::Workspace, "switch-model") => {
                let name = req(with, "name")?;
                let pane = named_pane(with);
                match arg_str(with, "how").unwrap_or("press") {
                    "press" => format!(
                        "Among the candidates open over {pane}, press `{name}` — one of the names the agent's own command answered with. The whole answer is drawn here, so the name is on the row and there is no box above it to narrow the row with: a box to write a model name in and no names to press means the answer never came, and this step has failed."
                    ),
                    "write" => format!(
                        "Among the candidates open over {pane}, write `{name}` into the box offered for a model name — the whole of it, exactly as it stands here — and press what sends it. That box is the shape this row takes where the agent's own command answered with no list of models: if names are offered to press instead, this step has failed, because something answered for a tool the run did not put there."
                    ),
                    "narrow" => format!(
                        "The candidates open over {pane} are more than the row draws, so above them is a box for narrowing the list down. Type `{find}` into that box, then press `{name}` on what is left. If there is no box above them, this step has failed: the answer that came back was short enough to draw whole.",
                        find = req(with, "find")?,
                    ),
                    other => {
                        return Err(format!(
                            "action `switch-model` does not know the shape `{other}` — the candidates are a set of names to press (`press`), a box to write one in (`write`), or a long set reached through a box that narrows it (`narrow`)"
                        ))
                    }
                }
            }

            // A line typed into the pane and sent. It is typed rather than pasted because what is
            // under test is a terminal: keys are what a terminal is driven by, and a line that
            // arrived some other way would be evidence of a path nobody walks.
            //
            // *Which* pane has to be said. A face can have several panes on it, and beside them it can
            // be asking about work nothing is doing any more — a reader who clicked the wrong box
            // would type this line nowhere at all.
            //
            // Where the road named it, it is named by its own line, which is the only thing on a page
            // of panes that is the road's own. Where it did not, the pane is the one the step before
            // opened — the box on the page with a prompt and nothing else on it. That is said by what
            // is on it rather than by what it was opened for: on a page with a second pane already
            // carrying the road's lines, "the pane the folder was opened in" names the wrong box.
            (Domain::Workspace, "type-line") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\" — the one the road typed that line into, and not any of the others"),
                    None => "the pane the steps before opened — the box on the page with a terminal in it, not the empty frame beside it".to_string(),
                };
                format!(
                    "Click into {pane} — then type \"{}\" and press return. Whatever is running there will not know the command, a shell or an agent alike — what the line is for is being on the screen, where it is how every step after it says which pane it means.",
                    req(with, "text")?
                )
            }
            // A word typed through the machine's input method and left unsettled. The operator is
            // told twice not to accept it, because accepting it is the one thing that would walk past
            // what the steps after this one are for: a word on the screen and in no field.
            (Domain::Workspace, "write-a-word") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into {pane}, onto the terminal's own input line rather than the box under it. Switch this machine's keyboard to an input method that converts — the Japanese one on this Mac — and write \"{}\" with it, as the reading: those characters stand on the input line with a mark drawn under them. Stop there. Do not press space to pick a word out of it, and do not press return.",
                    req(with, "text")?
                )
            }
            // The press that sends it. The two forms differ by one press and that difference is the
            // reading: a word still under its mark needs a return to accept it before the return that
            // sends, and a word the keyboard was taken away from has already been settled — so the
            // second form asks for one press and says what a second one would mean.
            //
            // **The leaving is in this line rather than in one of its own.** A shot taken between the
            // two would be of the same screen either way, the mark being drawn over characters that
            // are kept and over characters that are gone alike.
            (Domain::Workspace, "send-a-word") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                if flagged(with, "away") {
                    return Ok(format!(
                        "At {pane}, with the word still standing under its mark, take the keyboard out of Amenbo and bring it straight back: hold command and press tab to another application on this Mac, then command-tab back. Press nothing else on the way and click nothing on the way back. Then press return once, and only once. The word was settled as the keyboard left — the mark under it is gone — so that one press sends the line to the program running there. A press that is swallowed instead, or a line that goes without the word in it, is what the step after this one reads."
                    ));
                }
                format!(
                    "At {pane}, with the word standing under its mark, press return twice. The first press accepts the word as it is written and the mark under it goes away; the second gives the line to the program running there. The shell will not know the command, which is what leaves the word on the screen for the step after this one to read."
                )
            }
            // The box standing open under a pane. The operator is asked to look first and press only
            // where it is missing: the control swaps the two over, so an instruction to press it
            // whatever is on the screen would fold the box away on a pane that came up open.
            //
            // The control is found by the band it stands on and not by the mark on it: that mark is
            // a keyboard while the box is folded away, and so is the one the box's own row draws
            // once it is open — an operator sent looking for a keyboard would have two of them to
            // choose between.
            //
            // Where the box ends up is said as well, because the steps after it are read against it:
            // the box is there, and it has the keyboard.
            (Domain::Workspace, "open-box") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane the step before opened".to_string(),
                };
                format!(
                    "Under {pane}, below the terminal, stands a thin band of Amenbo's own — it is under every running pane, and where a model is named it is named on that band. Look between the terminal and that band for Amenbo's own box: a row you could write in, with a mark at its left and a press at its right. Where it is already there, press nothing — this step is done. Where it is not, press the control at the band's left-hand end, once, and the box opens there. Either way the keyboard ends up in the box: what you type now is written there rather than given to the program. Press nothing else."
                )
            }
            // A line written into the box under the pane and left standing. The box is named by
            // where it is rather than by the words in it: it is empty at the moment the operator
            // looks for it, so the only thing that finds it is the row it stands on.
            //
            // **It is emptied before anything is typed.** What a send leaves in the box is another
            // road's question, and a step that typed onto the end of what was there would send two
            // lines run together the day that answer changes.
            (Domain::Workspace, "write-to-pane") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Under {pane}, and under the terminal itself, is a box of Amenbo's own with a mark at its left and a press at its right. Click into that box. If anything is standing in it, select all of it and delete it first. Then type \"{}\" there, and press nothing else — not return, not the press beside the box.",
                    req(with, "text")?
                )
            }
            // A picture put into that box. Both presses are said, because the box takes a different
            // one on Linux from the pane above it — and what to look for is said too: a quoted path
            // standing where a picture was copied is the whole of what this step is walked for.
            //
            // The operator is told to leave what is already written alone, because where the caret
            // is decides what the reading after this step finds.
            //
            // **The terminal's own line is named here, and it is named here because no assert can
            // name it.** The failure nearest this press is the picture going to the pane above
            // instead, and the two lines are one screen and one shot: a reading of the path's absence
            // on the terminal's line would be red on the build that put it in the box. So the two
            // lines are parted by an eye, at the moment the path arrives and both are in front of it.
            (Domain::Workspace, "paste-image-into-box") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into the box under {pane} — Amenbo's own, below the terminal — and put the caret at the very end of whatever is written there, without deleting any of it. On macOS and Windows, press the key this machine pastes with; on Linux, hold Ctrl and press V. A quoted path goes in at the caret, the picture itself does not, and the terminal's own input line — the row above the box, where you would type at the shell — takes none of it. Nothing is sent: press nothing else."
                )
            }
            // Words put into that box, which is where a copy made in the pane above is read back. The
            // box is emptied first, so what stands in it afterwards is the paste and nothing else —
            // and nothing is sent, the reading being of what a person has not handed over yet.
            (Domain::Workspace, "paste-into-box") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into the box under {pane} — Amenbo's own, below the terminal. If anything is standing in it, select all of it and delete it first. Then press the key this machine pastes with, once. What the last copy loaded goes in there — leave it, and press nothing else: not return, not the press beside the box."
                )
            }
            // The two presses that send it. They are one step with a word for which press, because
            // what they do is the same thing and where they are is not: one is made in the box and
            // the other beside it, and a road that only ever walked the first would leave a control
            // on the screen nobody had ever pressed.
            (Domain::Workspace, "send-written") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                let press = match arg_str(with, "by").unwrap_or("key") {
                    "key" => "with the keyboard still in that box, hold the key this machine sends with — command on this Mac — and press return. Return on its own is a new line and not a send, so do not press it alone",
                    "button" => "press the control at the right-hand end of that box, the one that came alive when something was written in it",
                    other => {
                        return Err(format!(
                            "action `send-written` does not know the press `{other}` — it is key or button, and the key is return held with this machine's own modifier rather than return alone"
                        ))
                    }
                };
                format!(
                    "At the box under {pane}, {press}. What was written goes into the terminal above as one line, and the program running there is given it."
                )
            }
            // A press the empty box hands on. The operator is told the box has to be empty, because
            // that is the whole of what decides where the press goes — not what the program is
            // drawing, which nothing here can ask about.
            //
            // The up arrow is the one of the five that takes the keyboard with it, so the line says
            // so: walking a menu the program drew is no use to a person who then cannot choose from
            // it, and an operator left expecting the box to keep the keyboard would read the next
            // step against the wrong one.
            (Domain::Workspace, "press-through") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                let key = req(with, "key")?;
                let press = match key {
                    "up" => "press the up arrow",
                    "down" => "press the down arrow",
                    "tab" => "press tab",
                    "escape" => "press escape",
                    "ctrl-c" => "hold control and press C",
                    other => {
                        return Err(format!(
                            "action `press-through` does not know the press `{other}` — it is up, down, tab, escape or ctrl-c"
                        ))
                    }
                };
                // The two that go through whatever is written, and the three that are the empty
                // box's alone. A road asking for one of the three over a box it has not emptied is
                // asking for a press the box answers itself, so it is refused here rather than
                // handed to an operator as an instruction that contradicts the rule under test.
                if flagged(with, "holding") {
                    if !matches!(key, "escape" | "ctrl-c") {
                        return Err(format!(
                            "action `press-through` was asked for `{key}` over a box it is holding something in — that press is the box's own there, and only escape and ctrl-c go through whatever is written"
                        ));
                    }
                    return Ok(format!(
                        "At the box under {pane}, leaving what is written in it exactly where it is — do not empty it and do not add to it — {press}. The press is not the box's, and it is not the box's whether or not anything is written there: it goes to the program running in the terminal above."
                    ));
                }
                // What the up arrow leaves behind it. The other four are pressed and the keyboard
                // stays in the box; this one is the road out, and the step after it is read on a
                // terminal that now has the typing.
                let after = match key {
                    "up" => " The keyboard goes with it, which the other presses do not do: the up arrow is the road out of the box, so what you type after this lands in the terminal and not in the box you pressed it from.",
                    _ => "",
                };
                format!(
                    "Click into the box under {pane} and make sure nothing at all is written in it — where something is, select it and delete it. Then {press}. The press is not the box's: it goes to the program running in the terminal above, and what answers it is that program.{after}"
                )
            }
            // The one press that leaves a box with something written in it. The operator is told twice
            // where the caret has to be, because that is the whole of what parts this press from the
            // box's own: the same key one line lower walks up through what is written and never
            // leaves. An empty box takes the same road, and is asked for by `press-through` instead —
            // there is nothing to put a caret on the first line of.
            (Domain::Workspace, "press-out") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "At the box under {pane}, with what you wrote still standing in it, put the cursor on the first line of it — click at the very start of what is written, in front of the first letter. Then press the up arrow. The keyboard leaves the box for the terminal above, and the press goes there too: the program running in it is the one that answers. Do not type anything else."
                )
            }
            // A file let go over a pane. It comes from outside for the reason the file face's drop does:
            // a drop reads the disk the operator is sitting at, and nothing the run laid down is
            // anywhere a hand can reach from there. What it lands as is not said here — where it goes
            // is Amenbo's own answer, and the step that reads the input line is where that is settled.
            (Domain::Workspace, "drop-in") => {
                // Which pane it is let go over. A page with one has nothing to say here; a page with
                // two is being told where the drop goes, because where it goes is what the steps
                // after it read.
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                match with.get("beside").and_then(|v| v.as_str()) {
                    None => format!(
                        "From outside Amenbo — a file manager, the desktop, anywhere on this machine — drag a file named \"{}\" over {pane}, and let it go there.",
                        req(with, "brings")?
                    ),
                    // One hand and one movement, said twice over, because a pair let go one after the
                    // other is two drops and proves something else entirely.
                    Some(beside) => format!(
                        "From outside Amenbo — a file manager, the desktop, anywhere on this machine — select a file named \"{}\" and a file named \"{beside}\" together, drag the pair over {pane} in one movement, and let them both go there.",
                        req(with, "brings")?
                    ),
                }
            }
            // What the last copy left, put into a pane's line. The pane is named the way the drop
            // above names one, and the line ends where the drop's does: nothing is sent, because what
            // a hand-over owes is a line the person still has to send themselves.
            (Domain::Workspace, "paste") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into {pane}, then press the key this machine pastes with. What the last copy put on the clipboard appears in that pane's input line — leave it there, and press nothing else."
                )
            }
            // The same line reached with a picture on the clipboard, which is a different press on one
            // of the three machines. Both are said, because the operator is on one machine and the
            // road is walked on all of them — and the reading afterwards is the same either way.
            (Domain::Workspace, "paste-image") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into {pane}. On macOS and Windows, press the key this machine pastes with; on Linux, hold Ctrl and Shift and press V. A quoted path appears in that pane's input line, and the picture itself does not — leave the line there, and press nothing else."
                )
            }
            // Several lines pasted in one press. The clipboard is filled outside Amenbo, for the reason
            // a drop is: nothing the run laid down is anywhere a hand can reach from the machine the
            // operator is sitting at. What is said about the result is both halves — the lines
            // standing together, and none of them having gone — because the failure this step exists
            // for is the first one going while the last one stands, which looks like a paste that
            // worked to anybody reading only the box.
            (Domain::Workspace, "paste-lines") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Outside Amenbo — a text editor, a note, anywhere on this machine that holds two lines — put these two on the clipboard, the second under the first: \"{}\" and \"{}\". Then click into {pane} and press the key this machine pastes with, once. Both lines land in that pane's input line together and neither is sent — press nothing else, and do not press return.",
                    req(with, "above")?,
                    req(with, "below")?
                )
            }
            // A selection made by hand in what the pane printed. Where it starts and where it ends are
            // both said in full, because the whole of the question the press after it answers is what
            // lies outside the words: a drag that began at the first letter would have dropped the
            // indentation before Amenbo was ever asked to.
            (Domain::Workspace, "select-in-pane") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "In {pane}, press at the very start of the row showing \"{}\" — at the left edge of the row, in front of the spaces it begins with — hold, drag down to the row showing \"{}\" and past the last character on it, and let go. Leave the selection standing and press nothing else.",
                    req(with, "from")?,
                    req(with, "to")?
                )
            }
            // The press that loads it. What the operator is told to look at is the screen, which has
            // to be exactly as it was: the tidying is the clipboard's and a build that had tidied the
            // drawing would show it here and nowhere else.
            (Domain::Workspace, "copy-selection") => {
                let pane = match arg_str(with, "onto") {
                    Some(onto) => format!("the pane showing \"{onto}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "With that selection still standing in {pane}, press the key this machine copies with. Nothing on the screen moves: the rows stay drawn exactly as they were printed, spaces and all, and the selection stays where it is."
                )
            }
            // A command run for its output, which is what the steps after it read. The clearing is
            // said first because it is what makes "the ref" a place on the screen rather than one of
            // several, and the waiting is said last because a press on a half-drawn line is a press
            // on nothing.
            //
            // **The clearing is a key press and not a command typed at the prompt.** The first line a
            // person sends into a pane nobody has named is what names it, and a naming by typing
            // never replaces one (`amenbo_core::frames`) — so a road that cleared by typing `clear`
            // would leave the pane called `clear` for good, and the line a later step types to give
            // it the road's own name would land on a frame that already has one.
            // Control-L clears the screen in every shell a pane comes up in, and is read as a
            // command to the shell rather than sent as a line, so the naming is still the road's to
            // make.
            (Domain::Workspace, "run") => {
                let standing_in = match with.contains_key("target") {
                    true => format!(
                        ", putting the ref of the task \"{}\" — the `AMB-T-…` it is drawn by, which the pane had on it a step ago — where the command says `<ref>`",
                        self.target_label(with)
                    ),
                    false => String::new(),
                };
                format!(
                    "Click into the pane and clear what is on it — hold control and press L, which clears the screen without sending a line — so nothing an earlier step left is still on the screen. Do not type a command to clear it: the words on a pane are how every step says which pane it means, and adding to them is never this step's to do. Then type `{}` and press return{standing_in}, and wait until it has finished and the prompt is back.",
                    req(with, "command")?
                )
            }
            // Pressing one of those refs. The folded half asks for the width to be moved rather than
            // for a particular width: where the fold lands is the run machine's business — its font,
            // its screen, how wide the window will go — so what the road can ask for is the state,
            // and the operator is the one who can see when it has arrived.
            (Domain::Workspace, "press-ref") => match flagged(with, "folded") {
                false => format!(
                    "In the pane, press the ref of the task \"{}\" where the output drew it — the `AMB-T-…` characters themselves, which the pane offers as a link.",
                    self.target_label(with)
                ),
                true => format!(
                    "Drag the window's side edge in or out until the ref of the task \"{}\" is broken across two rows — part of it at the end of one row, the rest at the start of the next — and press it there. The fold is the whole of this step: pressed while it sits whole on one row, it proves what the step above already did.",
                    self.target_label(with)
                ),
            },
            // Pressing an address, which the pane finds the same two ways it finds a ref. Where the
            // step names no `shows`, what is drawn is the address and the operator presses that; where
            // it names one, the address travels beside the words rather than in them and the words are
            // what is on the screen to press. The line says the address out loud in both, because what
            // the step after this reads is the browser standing at that one and not at a near miss.
            // The band's count pressed, and one of the refs behind it. The count is named by what it
            // is rather than by the words on it: what it reads is the interface's own, in the run's
            // language, so an operator sent to press a phrase would be sent to press a translation.
            (Domain::Workspace, "open-made") => format!(
                "Under {}, on the band below the terminal, press what says how much this session has filed — the count of tasks and decisions, beside the controls for the box and the model. A list of what it filed opens at the press.",
                named_pane(with)
            ),
            (Domain::Workspace, "press-made") => format!(
                "In the list the count opened, press the row for the {} \"{}\" — the rows carry refs rather than titles, so read the number off the record and press the row carrying it.",
                self.target_noun(with),
                self.target_label(with)
            ),
            (Domain::Workspace, "press-url") => match arg_str(with, "shows") {
                None => format!(
                    "In the pane, press the address {} where the output drew it — the characters themselves, which the pane offers as a link.",
                    req(with, "url")?
                ),
                Some(shows) => format!(
                    "In the pane, press the words \"{shows}\" — drawn as a link by the program that wrote them, with the address {} behind them rather than in them.",
                    req(with, "url")?
                ),
            },
            // Something set running in the pane and left there, which is what parts it from `run`
            // above: that step ends when the prompt is back, and this one is walked away from with
            // the output still arriving.
            //
            // Something set running in the pane and left there. The command is written out in full
            // for the reason `say`'s is — the whole of what the step is for is that something goes
            // on coming out, and an operator improvising that would be improvising the step. It is
            // written twice because the two shells a pane comes up in count their pings with
            // different words and the rest of the line is the same in both. What it ends with is the
            // road's own line: a step that waited for the interface to say it had finished would be
            // waiting on words drawn in whatever language the run's machine is set to.
            (Domain::Workspace, "keep-printing") => {
                let text = req(with, "text")?;
                format!(
                    "In the pane that has a terminal running in it, run: ping -c {KEEP_PRINTING_SECONDS} 127.0.0.1; echo \"{text}\" — where that pane's shell is PowerShell, the count is written -n {KEEP_PRINTING_SECONDS} and the rest of the line is the same. A line arrives about once a second for the {KEEP_PRINTING_SECONDS} seconds that takes, which is a terminal putting something out with nobody typing at it. Leave the pane alone once it is going: what every step after this reads is a pane nobody is working in, and the step looking for \"{text}\" is the road waiting for the printing to stop."
                )
            }
            // A session pushed past the tail its pane keeps. The line is written out in full for the
            // reason `keep-printing`'s is — the amount is the whole of what the step is for, and an
            // operator improvising it would be improvising the step.
            //
            // **It ends in `&`, and that is the point of it.** A command run in front of the reader
            // hands the shell back its prompt, and a shell draws one by asking for its modes again —
            // which puts back the very bytes the printing is here to bury. Left running behind the
            // prompt already on the screen, nothing after it is the shell's.
            (Domain::Workspace, "print-past-what-is-kept") => {
                let text = req(with, "text")?;
                format!(
                    "In the pane that has a terminal running in it, run: ( yes 'SCENARIO filler line' | head -n {PAST_WHAT_IS_KEPT_LINES}; printf '{text}\\n' ) & — the `&` at the end is part of the line, and it is what leaves the printing to a job behind the prompt rather than running it at one. Lines pour past for a few seconds. Wait until \"{text}\" is on the screen and the pouring has stopped, and leave the pane alone: what it has written by then is more than a pane keeps, which is the whole of what this step is for."
                )
            }
            // The two moves between one window and two. Named by what each does rather than by the
            // words on them, and each said with where it is: the way out is on the face, the way back
            // is in the window it made, and a road that pressed the wrong one would be in the wrong
            // window for every step after it.
            (Domain::Workspace, "split-out") =>
                "On the workspace, press the control that opens it in a separate window. A second window appears, offset from this one."
                    .to_string(),
            (Domain::Workspace, "fold-back") =>
                "Press the control that puts the workspace back into one window. This window closes and the workspace returns to the other one."
                    .to_string(),
            // The surface layer, said from inside the pane it is about. The command is written out in
            // full rather than described, because it is the one instruction on these roads that is
            // literally what an agent types — and because the layer refuses to be said anywhere else,
            // so an operator improvising it from a description would be turned away.
            //
            // The layer's one verb is the one accepted here. An unknown word is refused
            // loudly — a road that asked for one would hand the operator a line the CLI turns away,
            // and a step nobody can carry out is worse than one that was never written.
            (Domain::Workspace, "say") => {
                let text = req(with, "text")?;
                let verb = req(with, "verb")?;
                let (command, what) = match verb {
                    "name" => ("name", "the agent naming the pane it is running in"),
                    other => return Err(format!("action `say` does not know the verb `{other}`")),
                };
                // Which pane, where a road says so. A page with one has nothing to name; a page with
                // two sessions on it has to be told which of them speaks.
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!("In {pane}, run: amenbo talk {command} \"{text}\" — this is {what}.")
            }
            // The same layer, said with nobody watching. The wait is the harness's number rather than
            // the road's: how long it takes to walk one step is this side's business, and a road that
            // spelled it would be saying how fast the operator reads. It is generous on purpose — the
            // command landing while the pane is **still** on the screen is the one way this reads
            // green for the wrong reason, and a minute is longer than the step in front of it takes.
            (Domain::Workspace, "run-when-away") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click into {pane} and type `sleep 60; {}`, then press return and go straight on to the next step. **Do not wait for it.** What it does is meant to happen with this pane off the screen, and the step after this one is what takes it off. Do not clear the pane either: the words on it are how the steps below say which pane they mean.",
                    req(with, "command")?
                )
            }
            // Ending the terminal in a pane, which is done from inside it. **The one control the pane
            // has takes the place away and is not this**, so there is nothing on the row to press
            // here: what ends a program is the program being told to end. The pane is left standing
            // with its last output on it, which is the half these roads go on to read.
            //
            // Told by a press, for the reason `open-shell` ends an agent by one: a typed `exit`
            // would be the first line into a pane that has no name, and would take the name for
            // good. Control-D says the same thing to a shell and says it off the line.
            (Domain::Workspace, "end-pane") =>
                "In the pane that has a terminal running in it, hold control and press D — the end of input, which ends the program. Do not type a command to end it: the words on a pane are how every step says which pane it means, and adding to them is never this step's to do. The pane stays where it is with what it printed still on it, and nothing is running in it any more."
                    .to_string(),
            // Naming the place, which is three presses and not one: the row's menu, the item in it,
            // and the key that takes the word. All three are said, and the last of them is said
            // hardest — the box is left as easily as it is opened, and every way of leaving it keeps
            // nothing. An operator who typed the name and then clicked somewhere to see what had
            // happened would have walked the step that undoes this one.
            //
            // The item is named by where it sits and what it does rather than by the word on it, for
            // the reason every control on these roads is: the word is the interface's, and the run's
            // language is whatever the machine is set to.
            //
            // What is in the box already is said too. It opens on the name as it stands, selected, so
            // typing replaces it — and an operator who cleared it first would be doing the one thing
            // that ends in no name at all.
            (Domain::Workspace, "name-pane") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "On the row above {pane}, press the control that opens what else the row can do, and choose the item that names the pane — the one set apart, below the two that hand the terminal something. A box takes the label's place with the name as it stands in it, already selected. Type \"{}\" straight over it and press Enter. The row carries that name afterwards. Press nothing else and click nowhere else in between: leaving the box, by any means, is the way this is taken back rather than kept.",
                    req(with, "name")?
                )
            }
            // Holding the pointer on the row so the row says the whole of itself. It is a step of its
            // own because the panel is up only while the pointer is there: the reading after it is
            // made from a shot of a screen this step is holding open, and an operator who moved on
            // before it was taken would have it read a row with nothing under it.
            //
            // **Nothing is pressed**, and it is said twice, because the row has presses on it — the
            // control that opens what else it can do, the one that ends the pane — and a press is
            // what a hand on a pointing device does without being asked.
            (Domain::Workspace, "hold-label") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Put the pointer on the row above {pane} — on the words, away from the two controls at its right end — and leave it there without pressing anything. A panel comes up under the row. Keep the pointer where it is: the panel is drawn only while it is there, and the next step reads what is on it."
                )
            }
            // Getting rid of the place. The pane is named by the words the road typed into it, since
            // that is the only thing on a page of panes that is the road's own — and being sure which
            // one is pressed is the whole point on the one move nothing takes back.
            //
            // The question is half the step, so the operator is told to read it before answering: what
            // is being defended is that it stands there at all. What the answer costs is said with it,
            // because an operator who did not know would have no way to tell an app that lost a pane
            // from one doing exactly as it said.
            //
            // **One question, whatever the session was doing.** The three-way that named a pane's
            // reservations is gone: what tied a pane to a task was a key the world could rewrite
            // behind the pane, so the plain confirmation is the whole of what stands here.
            (Domain::Workspace, "remove-pane") => format!(
                "On the pane showing \"{}\", press the cross at the end of its own row — the control beside what is said about that pane, and not the one on any other. A question comes up before anything happens: read it, then answer it yes. The terminal in that pane ends, the pane goes, and the page closes up behind it.",
                req(with, "shows")?
            ),
            // Moving the whole face to another project. The row is named by the project's own name,
            // and the step says where the press leaves the screen rather than what the press looks
            // like: the rail carries two lists, the projects and then the panes of the one being
            // shown, and an operator who took a pane's row would be going to a pane instead of to a
            // project, which is a different move with a different screen after it.
            //
            // What it says is the state arrived at rather than the change, and deliberately: which
            // project the face came up on is the run's business, so a road may well press the one
            // already shown, and a line promising the screen would change would read as a failure on
            // the one press that is allowed to do nothing.
            //
            // How the tabs are drawn is said as well as where the press is, because they carry two
            // widths: named, and compact — the project's colour with the first character of its name
            // and no more. A road that named a tab without saying that would be
            // naming something the screen may not have on it. Which width the tabs were left at is
            // not a road's to choose, so the step asks for the one it can be walked on rather than
            // reading anything about it.
            (Domain::Workspace, "go-project") => format!(
                "In the column of tabs at the edge of the face, press the tab for the project \"{}\". Where the tabs are drawn as colours alone, bring their names back first with the control under them. The face is that project's from here on: its panes are the ones drawn, on its own first page, and no other project's pane is on the screen.",
                req(with, "project")?
            ),
            // Opening a pane where there is not one yet. **A pane is opened from the empty frame**,
            // by the press on it that opens one — the row above that press is what it opens *with*,
            // and a road that said nothing about the row would be walked with whatever was on it. So
            // the step says to leave it alone: what this is about is the pane appearing, and which
            // agent it runs is another road's (`open-shell`). That is the whole of it — the two ways in differ only in what happens
            // before the press. From the face there is nothing before it: the empty frame is already
            // on the page. From the strip there is one press first, which opens nothing — it goes to
            // where a pane would land, and the empty frame is what is waiting there.
            //
            // The strip is what a full page has instead of an empty frame, so a road only reaches it
            // where the page it stands on is full: on a page with room the way in is the frame, and
            // there is no second control to press.
            //
            // Neither names a page: where a pane lands is the project's arithmetic and not the road's,
            // and a step that named one would be a road asserting it from the wrong end.
            //
            // The asking half is where the ways in stop differing: a project bound to several folders
            // answers the press on the empty frame with the same question either way, and nothing
            // opens until it is answered. So what comes before is said per way in and the press on
            // the empty frame is said once.
            (Domain::Workspace, "open-pane") => {
                let press = match req(with, "from")? {
                    "face" => "On the workspace, find the empty frame — the one box on the page that is not a terminal, at the first gap in it — and press what opens a terminal in it, leaving the row above that press as it came up.",
                    "strip" => "On the workspace, which is full, press the thin strip standing beside the panes at the edge of the page — the one control there that is not a pane. Nothing opens: the screen goes to the page a pane would land on, which is the page with room in it, brought into being where every one of them is full. On the empty frame waiting there, press what opens a terminal in it, leaving the row above that press as it came up.",
                    other => {
                        return Err(format!(
                            "action `open-pane` does not know the way in `{other}` — it is face or strip"
                        ))
                    }
                };
                // The one time the row is not left as it came up. Before anybody on this machine has
                // opened a pane there is nothing on it, and the press says so rather than opening on
                // a guess — so the step has to say what to do about a control that will not answer.
                // Which one is chosen is still another road's, hence "any of them".
                let first_run = "If nothing on that row is on and the press will not answer — the first run on a machine, before anybody has opened a pane — choose any of them first, and the press comes alive; that is the only time this step chooses.";
                let lands = match flagged(with, "asks") {
                    true => "Nothing opens: this project is bound to more than one folder, so what comes up where the pane would have been is the question of which of them it works in.",
                    false => "A pane opens there, in the folder the project is bound to, and nothing is asked.",
                };
                format!("{press} {first_run} {lands}")
            }
            // Answering that question. The row is found by the folder's name at the end of the path
            // it draws, since what the face writes on it is where the folder is and the road knows
            // only what it calls it.
            //
            // The list itself is the goal, so the operator is told what may be on it: a pane belongs
            // to a project and the folders it can work in are that project's, which is the one thing
            // the rail promises. A question offering a way to anywhere else is this road's failure
            // even where the press that follows lands correctly.
            (Domain::Workspace, "pick-folder") => format!(
                "In the question standing where the pane will be, press the folder the road calls \"{}\" — the row whose path ends in that name. Confirm as you press that what it offers is this project's folders and nothing besides: no picker, and no way out to a folder the project is not bound to. The pane opens in the one pressed.",
                req(with, "dir")?
            ),
            // Walking away from the question about where a pane runs. The press is named by what it
            // is *not* — not one of the folders, and not the way in again — because what is under
            // test is the leaving and not the place it was left from. The count already in force is
            // offered as the one control that is on the face whatever else is: a project with
            // nothing open has no panes to press and no second project to cross to, the page digits
            // are not drawn at all where there is only one page, and an operator told only "press
            // somewhere else" on a screen holding one question would be hunting for somewhere to
            // press. Pressing the count that is on asks for the split the face is already at, so
            // nothing about the page moves with it.
            (Domain::Workspace, "leave-question") =>
                "Without answering it, leave the question about which folder the pane works in: press somewhere else on the face — at the top, the pane count that is already in force is on every screen this question can come up on, and pressing the one already on leaves the page as it is. Answer nothing and press none of the folders it offers."
                    .to_string(),
            // How many panes a page draws. The control is named by what it holds rather than by
            // where it sits, and the number is pressed as it is written: every count is drawn at
            // once, so there is nothing to open first. What the step does not say is what
            // becomes of the panes — the frames are one list re-cut by the new count, so a pane can
            // land on another page, and which of that is right is the assert after it.
            //
            // Where the *screen* ends up is said, and it is a different kind of thing: an operator
            // who was not told may read a page they did not ask for as the app having lost their
            // place, and go looking for a pane that is exactly where it should be. The screen stays
            // with the pane being worked in, which is the last one opened or typed at.
            // The way to putting the panes in order. The control carries no words — it is drawn as
            // the two boxes trading places — so the step says the shape and where it stands, the way
            // the row of page digits beside it is said. It is drawn from a second page up, which is
            // why the roads that reach it open panes onto one first.
            (Domain::Workspace, "reorder-panes") =>
                "At the top of the workspace, just before the row of page digits, press the small control drawn as two boxes with arrows between them. A panel opens over the face, drawing every pane of this project as a card, laid out page by page in the shape the pages themselves are drawn in. Nothing on the face behind it moves."
                    .to_string(),
            // Carrying one pane past another, on the page itself. It is a press and a move rather
            // than the machine's own drag, so the step says to hold it down while moving — a press
            // that travels no distance is a press and reorders nothing.
            //
            // **Where it is held is said first and plainest.** The row above a pane is the handle and
            // the pane below it is a running terminal, so an operator who began the drag on the
            // terminal would be selecting text and would read a page that did not reorder as a build
            // that had lost the gesture.
            //
            // **What does not happen while the pointer moves is said as plainly as what does.** The
            // panel of cards reorders under the hand; this does not, and an operator expecting it to
            // would let go early on a page that was about to do exactly what they asked.
            (Domain::Workspace, "drag-pane") => {
                let side = match req(with, "side")? {
                    "before" => "the half of it nearest the front of the order — the left half of a pane that has its neighbours beside it, the top half of one taking the whole width — so that the carried pane takes that one's place and pushes it along",
                    "after" => "the half of it furthest from the front of the order — the right half of a pane that has its neighbours beside it, the bottom half of one taking the whole width — so that the carried pane lands just past it",
                    other => {
                        return Err(format!(
                            "action `drag-pane` does not know the side `{other}` — it is before or after"
                        ))
                    }
                };
                format!(
                    "On the page, press and hold the row above the pane showing \"{}\" — the strip over the terminal, not the terminal under it and none of the controls on that strip — and without letting go move the pointer onto the pane showing \"{}\", over {}. Nothing on the page moves while you hold it: what appears is a mark down the half you are over, saying where the pane would land. Let go there, and the panes are laid out again in the new order.",
                    req(with, "pane")?,
                    req(with, "onto")?,
                    side
                )
            }
            // The corner pulled to a size — one of the two ways to one, the list on the pane's own row
            // being the other (`pick-pane-size`). Three things have to be on it: where the grip is, since the rest of the
            // pane belongs to what is running in it; that the pane does not change under the hand —
            // an operator who let go the moment the pointer reached the width they wanted would be
            // letting go at whatever the outline had snapped to, which is the one thing this step
            // names; and what becomes of the panes behind it, since they are laid down again and one
            // of them may go onto the next page, and an operator who was not told would go looking
            // for a pane that is exactly where it should be.
            //
            // **Which pane is said either way.** A road that named one has it named here; one that
            // did not is pulling the pane it is working in, and that is the last one opened or typed
            // at — on a page holding two, an operator left to choose would size the wrong one.
            (Domain::Workspace, "stretch-pane") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane you are working in (the last one you opened or typed at)"
                        .to_string(),
                };
                format!(
                    "On the page, press and hold the small grip at the bottom right corner of {pane}, and without letting go pull it until the outline drawn over the page is {}. The pane itself does not change while you pull: what moves is that outline, and it does not follow the pointer smoothly — it snaps to one of the six sizes, so pull until the one you want is drawn rather than to a width. Let go there, and the pane comes out at it, and that pane alone. The panes after it in the order are laid down again, so one of them may end up on the next page.",
                    size(with)?.phrase()
                )
            }
            // The list on the pane's own row. The mark is the size the pane takes now, drawn on the
            // page's grid, and the list opens as the pointer comes onto it; each size in it is drawn
            // the same way with its name under it, so the step names the size by what it takes.
            (Domain::Workspace, "pick-pane-size") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane you are working in (the last one you opened or typed at)"
                        .to_string(),
                };
                format!(
                    "On the row above {pane}, beside its menu, bring the pointer onto the small mark that draws how much of the page the pane takes. In the row of six sizes that opens, press the one that is {}. The pane comes out at it, and that pane alone; the panes after it in the order are laid down again, so one of them may end up on the next page.",
                    size(with)?.phrase()
                )
            }
            // Carrying one card onto another. It is a press and a move rather than the machine's own
            // drag, so the step says to hold the card down while moving it — a press that travels no
            // distance is a press and reorders nothing.
            //
            // The half of the card is what decides where it lands, and which half that is depends on
            // how the cards are laid out — side by side on most pages, one above the other where the
            // page is drawn that way — so the step says the half by the order it puts the card in
            // rather than by left and right.
            (Domain::Workspace, "carry-pane") => {
                let side = match req(with, "side")? {
                    "before" => "the half of it nearest the front of the order — the left half where the cards sit side by side, the top half where they sit one above the other — so that the carried card takes that one's place and pushes it along",
                    "after" => "the half of it furthest from the front of the order — the right half where the cards sit side by side, the bottom half where they sit one above the other — so that the carried card lands just past it",
                    other => {
                        return Err(format!(
                            "action `carry-pane` does not know the side `{other}` — it is before or after"
                        ))
                    }
                };
                format!(
                    "In the panel of cards, press and hold the card called {}, and without letting go move the pointer onto the card called {}, over {}. The cards reorder under the pointer as you move, so what you are looking at while you hold it is the order you are about to ask for. Let go there. Nothing outside the panel has moved: the panes on the face behind it are where they were.",
                    req(with, "pane")?,
                    req(with, "onto")?,
                    side
                )
            }
            // The press that makes it the real order. It is named by what it says rather than by
            // where it sits, being one of two buttons on a panel with nothing else to press.
            (Domain::Workspace, "keep-order") =>
                "In the panel of cards, press the button that takes the order you have made — the one drawn as the panel's own action, at the foot of it beside the way out. The panel closes and the panes are drawn in that order. The page you were on stays the page you are on, and the pane you were working in is still the one you are working in, wherever in the order it has ended up."
                    .to_string(),
            // And leaving without it. Three ways out, and each said by the gesture rather than by a
            // word on screen: the words are the interface's own and the run's language is whatever
            // the machine is set to.
            (Domain::Workspace, "drop-order") => {
                let leave = match req(with, "how")? {
                    "button" => "press the other of the two buttons at the foot of the panel — the plain one beside the action",
                    "escape" => "press Escape",
                    "backdrop" => "press the dimmed face behind the panel, outside the panel itself",
                    other => {
                        return Err(format!(
                            "action `drop-order` does not know the way out `{other}` — it is button, escape or backdrop"
                        ))
                    }
                };
                format!(
                    "Leave the panel of cards without taking the order: {leave}. The panel closes and the panes are in the order they were in before it was opened, however much was carried about inside it."
                )
            }
            // Paging. The digits are the pages, so the step names the one it presses and says the
            // pages slide along: a pane that was on the page being left is scrolled off the screen
            // after this, which is the state half these roads are about.
            (Domain::Workspace, "go-page") => format!(
                "At the top of the workspace, in the row of page digits, press {}. The pages slide along until that page is the one on the screen, and the page that was there has gone off to one side.",
                count(with, "page")?
            ),
            // Putting a column away, and asking for it again. Each is said with *where* its control
            // is, because the two are not in the same place: the rail is folded from the row above
            // the panes and the file face from a cross on its own panel, while both are asked for
            // again from that same row. An operator told only "close it" would go looking for one
            // control on a face that has two.
            //
            // The controls are named by what they do rather than by what they read, for the reason
            // `show-face`'s are: the words are the interface's own and the run's language is
            // whatever the machine is set to.
            (Domain::Workspace, "hide-side") => match side(with)? {
                Side::Tabs => return Err(TABS_NEVER_CLOSED.to_string()),
                Side::Rail => "At the top of the workspace, press the control that folds the folders away — the small one just after the way out to a separate window. The column goes, and the panes take the width it was using. The tabs of the projects stay where they are: they are at the edge of the face and have no way to close them.".to_string(),
                Side::Files => "On the panel beside the panes — whichever of its two halves is up — press the cross at the end of its own top row. The panel goes, and the panes take the width it was using.".to_string(),
            },
            (Domain::Workspace, "show-side") => match side(with)? {
                Side::Tabs => return Err(TABS_NEVER_CLOSED.to_string()),
                Side::Rail => "At the top of the workspace, press that same control again. The folders come back where they were.".to_string(),
                // One control, and it is a switch rather than a way in: the same press opens the
                // panel and puts it away. So the step is written as the state to end in — a road
                // that pressed regardless would close the panel on every run that came up with it
                // standing, which is what a machine comes up with until somebody says otherwise.
                Side::Files => "At the top of the workspace, make sure the panel beside the panes is standing. What opens it is at the far end of the top row — the one control there for that panel, naming the page written on and the files together — so press it where the panel is away, and leave it where the panel is already up: that same press is what puts it away. It comes up on whichever of its two halves it was left on, and which half that is belongs to the panel's own row of tabs rather than to this press.".to_string(),
            },
            // The one gesture on these roads, and the one step aimed at something the screen does
            // not name: the edge is a line rather than a button, so nothing reaches it the way a
            // button is reached and what the operator is told is where the edge is. The screen tool
            // drags between two points, but working those points out of the screen is an operator's.
            (Domain::Workspace, "drag-side") => {
                let which = side(with)?;
                // Said by what it does to the column rather than by left and right: which way is
                // wider depends on which edge of the face the column is on, and an operator handed a
                // direction would drag the wrong way on one of the two.
                let toward = match req(with, "toward")? {
                    "wider" => "so the column grows by something like a finger's width, and the panes give up that much",
                    "narrower" => "back to about where the edge started, so the panes take that width again",
                    // A place and not a distance, so the operator is told where to stop rather than
                    // how far to go: what a later step reads is this width, and it is asked for in
                    // the words that step will use.
                    "broad" => "well out across the face, as far as the edge will go — it stops of its own accord before the panes are squeezed away, and letting go anywhere near that stop is far enough",
                    // The same gesture on the wide width, which stops somewhere else: it runs on
                    // over the panes until it meets the folders, so the sentence that fits the narrow
                    // width's stop would have the operator let go while the work is still in view.
                    // It is the folders and not the edge of the face: the tabs stand further out
                    // still, and neither they nor the folders are ever covered.
                    "cover" => "on out over the panes, as far as the edge will go — it stops when it reaches the column of folders on the other side of them, by which point none of the panes is left showing, and letting go anywhere near that stop is far enough",
                    other => return Err(format!("action `drag-side` does not know the direction `{other}`")),
                };
                format!(
                    "Put the pointer on the line {} — the cursor turns into the one that says a thing can be dragged sideways — and drag it {}. The column follows the pointer while you hold it and stays where you let go.",
                    which.edge(),
                    toward
                )
            }
            // A press on a pane and nothing else. What it is for is elsewhere — the column on the
            // other side of the panes, or the box under this one — so the line says plainly that
            // nothing is typed: an operator who pressed the input line and carried on would be
            // reading a face two steps had moved.
            //
            // **The box under the pane is named as somewhere not to press.** A press there would put
            // the keyboard in it by being a press into a text box, which is the browser's doing and
            // not the face's, and the road reading where the keyboard went would go green on a build
            // that never moved it.
            (Domain::Workspace, "press-pane") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Click once on {pane} — on the terminal itself, not on the row above it and not in the box below it — and type nothing. Nothing is sent: the press is a reader going to that pane, and what it is for is what happens elsewhere on the screen."
                )
            }
            // A file put in the folder from outside Amenbo, while the app is up. It is written as an
            // instruction and not left to the premise because *when* it happens is the whole of what
            // is under test: what the face draws has to move without anybody touching the app, so the
            // operator is told plainly to leave it alone.
            (Domain::Repo, "write-file") => format!(
                "Outside Amenbo — in a file manager or another terminal — make the file \"{}\" inside the folder the road calls \"{}\", with \"{}\" in it, making any folder on the way that is not there. Do not touch Amenbo while you do.",
                req(with, "path")?,
                req(with, "dir")?,
                req(with, "content")?
            ),
            // Somebody else recording something and sending it, which is the only way what the folder
            // is behind by ever becomes a number. It is an instruction and not a premise for the
            // reason `write-file` is one: *when* it happens is the whole of the question, so the
            // operator is told to do it away from Amenbo and leave the window alone while they do.
            (Domain::Repo, "git-remote-move") => format!(
                "Outside Amenbo — in another terminal — take your own checkout of the repository the folder the road calls \"{}\" sends to, put the file \"{}\" in it with \"{}\" inside, record that, and send it. Do not touch Amenbo while you do.",
                req(with, "dir")?,
                req(with, "path")?,
                req(with, "content")?
            ),
            // The same, for a file whose bytes a road cannot hold in a line of YAML. What the operator
            // is asked for is a copy over the top: the name stays, so nothing about the panel's own
            // list changes, and the only thing that could reach the screen is what is inside the file.
            //
            // Where the fixture lies is said as the road says it, and where to find it is on stderr
            // with the rest of the world the run stood up: the run places the folders, and this YAML
            // never sees a path.
            (Domain::Repo, "copy-fixture") => format!(
                "Outside Amenbo — in a file manager or another terminal — copy this run's fixture \"{}\" over the file \"{}\" inside the folder the road calls \"{}\", keeping the name it has. Do not touch Amenbo while you do.",
                req(with, "from")?,
                req(with, "path")?,
                req(with, "dir")?
            ),
            // The picture a road asks for by size rather than by name. A premise draws it before the
            // app is up, and this is what an operator would be told if a road ever put it mid-walk:
            // the size is the point, so the size is what is said, and how they get a file that big
            // is theirs.
            (Domain::Repo, "write-picture") => format!(
                "Outside Amenbo — in a file manager or another terminal — put a picture file called \"{}\" of at least {} megabytes inside the folder the road calls \"{}\". What it depicts does not matter; how large it is does. Do not touch Amenbo while you do.",
                req(with, "path")?,
                count(with, "megabytes")?,
                req(with, "dir")?
            ),
            // The two halves of the clipboard that happen outside Amenbo. They are the operator's own
            // file manager, named as loosely as the rest of the outside is: what matters is that the
            // clipboard was used by something that is not this window, not which application it was.
            (Domain::Repo, "copy-outside") => match with.get("dir").and_then(|v| v.as_str()) {
                Some(dir) => format!(
                    "Outside Amenbo — in a file manager — copy the file \"{}\" inside the folder the road calls \"{dir}\" the way that machine copies a file, so it is on the clipboard.",
                    req(with, "path")?
                ),
                // No folder named is the run's own, which is where the line on stderr says to look:
                // it is outside every folder the road binds, which is the point of a file kept there.
                None => format!(
                    "Outside Amenbo — in a file manager — copy the file \"{}\" from the folder this run works in, the way that machine copies a file, so it is on the clipboard. The run said where that folder is before the first step.",
                    req(with, "path")?
                ),
            },
            // The picture road's own copy. What is named is the file and the folder as the road calls
            // them, and the how is said in full: opened and copied from inside whatever shows
            // pictures on this machine, so the clipboard holds the image rather than the file.
            (Domain::Repo, "copy-image-outside") => match with.get("dir").and_then(|v| v.as_str()) {
                Some(dir) => format!(
                    "Outside Amenbo, open the file \"{}\" inside the folder the road calls \"{dir}\" in whatever this machine shows pictures in, and copy the picture from inside that — select all, then press the key this machine copies with. The clipboard is now holding the image itself and not the file.",
                    req(with, "path")?
                ),
                // No folder named is the run's own, the way `copy-outside` reads one.
                None => format!(
                    "Outside Amenbo, open the file \"{}\" from the folder this run works in — the run said where that folder is before the first step — in whatever this machine shows pictures in, and copy the picture from inside that: select all, then press the key this machine copies with. The clipboard is now holding the image itself and not the file.",
                    req(with, "path")?
                ),
            },
            (Domain::Repo, "paste-outside") => format!(
                "Outside Amenbo — in a file manager — open \"{}\" inside the folder the road calls \"{}\" and paste there, the way that machine pastes a file.",
                req(with, "path")?,
                req(with, "dir")?
            ),
            // A bound folder taken away from under the app, the same way and for the same reason: a
            // folder is moved by whoever moves folders, and what Amenbo holds only becomes wrong
            // afterwards. The screen road wants the move to land *while the app is watching*, which
            // is what a premise could not do — the section it is about is drawn before it happens.
            //
            // Where it goes is named the way it is named everywhere else on these roads: by what the
            // road calls it, since the run places the folders and the YAML never sees a path.
            (Domain::Folder, "move") => format!(
                "Outside Amenbo — in a file manager or another terminal — take the folder the road calls \"{}\" away from where it stands, moving it beside itself under the name \"{}\". Do not touch Amenbo while you do.",
                req(with, "dir")?,
                req(with, "to")?
            ),
            // ── the file face ─────────────────────────────────────────────────────────────────
            // The tree, which is the whole of the column beside the panes — the column on the far
            // side of them draws the file it opens and nothing else. Its sections are named by what
            // each is about rather than by their headings, for the reason the segments are: the
            // headings are the interface's own words and the run's language is whatever the machine
            // is set to.
            // Which of the project's folders the panel is about. The list is under the project's
            // name and the button on it carries the folder being drawn, so the operator is sent to
            // the control by where it stands rather than by the word on it — the word is a folder's
            // name and changes with the press.
            //
            // The row is named by the folder's short name, which is what the list draws beside the
            // dot. The dot is not read here: it says whether git has anything to report about that
            // folder, which is a question the rows of the half beside the tree answer in full.
            (Domain::Files, "root-pick") => format!(
                "Under the project's name at the top of the panel beside the panes, press the control naming the folder being drawn: a short list of the project's folders comes up under it. Press the row \"{}\". The list goes, and the panel is drawn from that folder.",
                req(with, "name")?
            ),
            // Which half of that panel is up. Said as the half to end in, so the step is true
            // wherever it is walked from — the tabs are a switch, and a run that came up on the half
            // being asked for would be moved off it by a step that simply pressed.
            //
            // The tabs are named by what each half holds rather than by their words, for the reason
            // every other control on this face is: the words are the interface's own and the run's
            // language is whatever the machine is set to.
            (Domain::Files, "show-half") => match half(with)? {
                Half::Files => "On the panel beside the panes, have the folder's own names up: the row of tabs under the project's name says which of its two halves is showing, and the first of the two is the folder's. Press it where the other half is up, and leave it alone where it is already the one showing.".to_string(),
                Half::Git => "On the panel beside the panes, have what git says up: the row of tabs under the project's name says which of its two halves is showing, and the second of the two is git's. Press it where the other half is up, and leave it alone where it is already the one showing.".to_string(),
            },
            // The branch line's list, opened and pressed in one move. It closes itself on the next
            // press outside it, so an operator left holding it open would be holding a thing that
            // goes the moment they do anything else.
            //
            // The control is named by where it stands rather than by a word: what it carries is a
            // mark and not a label, and the name beside it is the branch's, which changes.
            (Domain::Files, "branch-go") => format!(
                "At the top of the half of the panel that is git's, press the control at the end of the line naming the branch: a list of the repository's branches comes up. Press the row \"{}\". The list goes.",
                req(with, "name")?
            ),
            // The row at the foot of that list, which turns into a box where the row was. Typing and
            // the move are one movement on this face: the name is made where the reader is standing
            // and moves them onto it, so there is nothing in between for a step of its own.
            (Domain::Files, "branch-new") => format!(
                "At the top of the half of the panel that is git's, press the control at the end of the line naming the branch to bring the list of branches up. At the foot of that list, below the branches, press the row that offers to make a new one: it turns into a box where the row was. Type \"{}\" into it and press Enter. The list goes.",
                req(with, "name")?
            ),
            // The same list `branch-go` opens, on its second face. Every row on that face says what
            // it does, so the operator is told to find the way through rather than a row to press
            // twice.
            (Domain::Files, "branch-merge") => format!(
                "At the top of the half of the panel that is git's, press the control at the end of the line naming the branch to bring the list of branches up. At the foot of it, press the row that offers to bring a branch in: the rows are replaced by the same names, each now saying it brings that one in. Press the one for \"{}\". The list goes.",
                req(with, "name")?
            ),
            // The declaration that a path is settled, which stands where the count stood.
            (Domain::Files, "settle") => format!(
                "In the list of conflicts, on the row \"{}\", press the way it offers to declare it settled — it stands at the end of the row, where the count of what is left stood. The row leaves the list.",
                req(with, "name")?
            ),
            // The press that ends the merge. The message is git's, written when the merge began, so
            // there is no box here and the control says what it does rather than naming a commit.
            (Domain::Files, "merge-continue") =>
                "Under the lists in the half of the panel that is git's, press the control that carries the merge through — it stands where the one that records what is staged stands when no merge is underway. The band saying a merge is underway goes."
                    .to_string(),
            // The way out, which asks first. The question is put in the band itself, so the operator
            // is told to look there rather than for a window over it.
            (Domain::Files, "merge-abort") => match req(with, "answer")? {
                "yes" => "In the band saying a merge is underway, press the control that stops the merge. The band asks whether to, saying what is lost — press the answer that goes through with stopping it. The band goes, and what the merge wrote is taken back out of the folder.".to_string(),
                "no" => "In the band saying a merge is underway, press the control that stops the merge. The band asks whether to, saying what is lost — press the answer that keeps the merge. The question goes and the band stays, with the merge still underway.".to_string(),
                other => return Err(format!("`answer` does not know `{other}` — it is yes or no")),
            },
            // The list of what is put aside, opened from the last of the buttons under the branch
            // line. Three ops rather than one because the list is three things at once: a row that
            // puts the changes aside, the stashes themselves, and a list somebody may only want to
            // read.
            //
            // The button is named by where it stands, the way every control on this face is.
            (Domain::Files, "stash") => "In the half of the panel that is git's, press the last of the row of buttons under the line naming the branch — the row the ones that reach the remote stand in: a list comes up. At the top of it, press the row that offers to put the changes aside. The list goes.".to_string(),
            // The same list opened and left standing, which is how what is in it gets read. It goes
            // on the next press anywhere outside it, and that press still lands where it was made,
            // so nothing has to be done to put the list away.
            (Domain::Files, "stash-list") => "In the half of the panel that is git's, press the last of the row of buttons under the line naming the branch — the row the ones that reach the remote stand in: a list comes up. Leave it standing.".to_string(),
            // And one of its rows pressed. The row is named by git's own line on the stash, because
            // the name beside it says where the stash sits rather than which one it is.
            (Domain::Files, "stash-restore") => format!(
                "In the half of the panel that is git's, press the last of the row of buttons under the line naming the branch — the row the ones that reach the remote stand in — to bring the list of what is put aside up. Press the row whose line carries \"{}\". The list goes.",
                req(with, "shows")?
            ),
            // A row moved between the two lists by its own box. The box is named by where it stands
            // rather than by what it is called, the way every control on this face is — and the row
            // is named by the words it draws, which is the file's own name.
            //
            // Which list the press is in is the whole of the difference, so each says it: a name can
            // stand in both at once, and an operator told only "tick the box" would have two to
            // choose between.
            // **The box is about the set, where the row it is on is in one.** A reader who gathered
            // rows and then ticked one of them has not begun again, so every row picked out moves
            // together; a row nobody gathered moves alone. The line says both, because a road that
            // picked rows before this step and a road that did not are walking the same instruction.
            (Domain::Files, "stage") => format!(
                "In the half of the panel that is git's, find \"{}\" in the list of what has changed and tick the box at the start of its row. It leaves that list and stands in the list of what is staged — and where rows have been picked out and this is one of them, every row picked out goes with it.",
                req(with, "name")?
            ),
            (Domain::Files, "unstage") => format!(
                "In the half of the panel that is git's, find \"{}\" in the list of what is staged and untick the box at the start of its row. It leaves that list and stands in the list of what has changed — and where rows have been picked out and this is one of them, every row picked out goes with it.",
                req(with, "name")?
            ),
            // The box on the line a list is named on, which takes the list rather than the rows a
            // reader gathered. It is drawn only where the list has rows, so the line says the list
            // by its name and leaves the operator to find the box beside it.
            (Domain::Files, "stage-all") =>
                "In the half of the panel that is git's, on the line the list of what has changed is named on, tick the box before that name. Every row the list draws is staged in one go, whatever was picked out, and the list goes empty."
                    .to_string(),
            (Domain::Files, "unstage-all") =>
                "In the half of the panel that is git's, on the line the list of what is staged is named on, untick the box before that name. Every row the list draws is taken back out in one go, whatever was picked out, and the list goes empty."
                    .to_string(),
            // The message and the press together. The control is down until something is typed and
            // something is staged, so an operator who met it greyed has been sent to it a step early
            // — the line says both, so that reads as the road's fault and not as the build's.
            (Domain::Files, "commit") => format!(
                "In the half of the panel that is git's, type \"{}\" into the box under the lists — it stands at the foot of the half, where it is drawn whether or not the lists above it are scrolled — then press the control beside it that records what is staged. The box empties and the list of what is staged goes empty with it.",
                req(with, "message")?
            ),
            // The one press on this half that opens the other column.
            (Domain::Files, "history") =>
                "In the half of the panel that is git's, press the control that opens what has been recorded here — it is the one carrying a mark pointing across the panes. The column on the far side of the panes opens on a list of what was recorded, newest first."
                    .to_string(),
            // One layer deeper, and the row is named by the words it draws. Which layer that is
            // depends on where the reader is standing, so the line says the row rather than the
            // layer: on the list it is a commit's own words, and a layer in it is a file's name.
            (Domain::Files, "history-open") => format!(
                "In the column across the panes, press the row \"{}\". What the column draws is replaced by what is inside that row.",
                req(with, "name")?
            ),
            (Domain::Files, "history-back") =>
                "At the top of the column across the panes, press the way back — it is drawn as where it goes rather than as a word. The column comes back to the layer above the one it was on."
                    .to_string(),
            // The three presses that reach the shared repository, in the row under the branch's
            // name. Each says what it leaves changed, because that is what the step after it reads:
            // reading the other side moves neither number but the one measuring what is not here,
            // bringing it in empties that one, and sending empties the other.
            //
            // Each says how it ends as well, and that is what `stops` moves. The window makes the
            // call itself and the row is out of reach while it is under way — an operator who read
            // the numbers on the way past would be reading the ones that stood there before the
            // press — so the ordinary line is to wait for the row. Where the other side stops to ask
            // who is sending, waiting for it is waiting for something that is not coming: what
            // arrives instead is a question over the window, and the step after this one is about it.
            (Domain::Files, "fetch") => format!(
                "In the half of the panel that is git's, press the first of the three controls in the row under the branch's name — the one that reads the shared repository without bringing anything in. {}",
                ends(with)
            ),
            (Domain::Files, "pull") => format!(
                "In the half of the panel that is git's, press the second of the three controls in the row under the branch's name — the one that brings in what the shared repository has. {}",
                ends(with)
            ),
            (Domain::Files, "push") => format!(
                "In the half of the panel that is git's, press the third of the three controls in the row under the branch's name — the one that sends what is recorded here, and the only one of the three drawn as the one to press. {}",
                ends(with)
            ),
            // The question git stopped to ask, and the three hands that answer it. The dialog is
            // named by what it is waiting on rather than by any word on it: the line at its top is
            // the interface's own, and what the operator can always find it by is that the window is
            // holding still behind it.
            (Domain::Files, "ask-say") => format!(
                "In the box on the question the window has put up, type \"{}\". Type nothing else and press nothing yet.",
                req(with, "said")?
            ),
            (Domain::Files, "ask-go") =>
                "On the question the window has put up, press the control that sends the answer — it is the one drawn as the one to press. What it does next is git's: either another question comes up in its place, or the call carries on."
                    .to_string(),
            (Domain::Files, "ask-cancel") =>
                "On the question the window has put up, press the control that leaves it unanswered — the one beside the control that sends. The question goes and nobody answered it, which is not the same as answering with an empty box: what comes back is git saying so."
                    .to_string(),
            (Domain::Files, "tree") => match flag(with, "open")? {
                // One folder, whichever the window is on: a project bound to several draws the one
                // a reader picked and no other, so a row is read in that folder's tree or it is not
                // on the screen at all.
                //
                // **The state, not the press.** The tree is drawn unfolded, so on most roads there
                // is nothing here for an operator to do — and a step that told them to unfold what
                // is already unfolded would have them fold it. Saying where the screen has to stand
                // leaves the road true wherever it is walked from, a tree a step above folded
                // included.
                true => "Have the folders standing beside the panes: the column is drawn there, under the project's name, and where it has been put away the control on the row above the panes brings it back. The column holds two lists and the pair of tabs under the project's name says which is up — have the folder one up, which is the one it opens on. The section that draws the folder itself is then to be standing unfolded. It is drawn that way, so the unfolding is usually nothing to do; unfold it where it is folded.".to_string(),
                false => "Fold that section back up.".to_string(),
            },
            // A folder opened a level, or shut again. Opening is what a road asks for nearly every
            // time, so it is what the step means when it says nothing.
            (Domain::Files, "enter") if !unfolds(with) => format!(
                "In the folder's section, fold the folder \"{}\" shut. What was under it goes off the screen; the folder's own row stays.",
                req(with, "name")?
            ),
            (Domain::Files, "enter") => format!(
                "In the folder's section, open the folder \"{}\" one level.",
                req(with, "name")?
            ),
            // Twice, because one press picks the row out and does no more: the file lies over the
            // tree while it is being read, so a row opened on the way past is the row that hides
            // what a reader was reaching for next.
            // **What a second press opens is what the section holds.** A row of the folder's own
            // names is a file, and the column draws it; a row of git's two lists is a path that has
            // changed, and what the column draws there is the patch — the rows picked out, one
            // under another, as git wrote them (`git-panel-spec`, 2-2 and 2-4).
            (Domain::Files, "open") => match with.get("section").and_then(|v| v.as_str()) {
                Some("changes") | Some("staged") => format!(
                    "In {}, press \"{}\" twice. The column across the panes opens on what the picked rows are holding, drawn as git wrote it, each patch under the name of the path it is about.",
                    section(with)?,
                    req(with, "name")?
                ),
                _ => format!(
                    "In {}, press \"{}\" twice. The column is replaced by what is in that file.",
                    section(with)?,
                    req(with, "name")?
                ),
            },
            // The one control with two ends and one press, so the step names the end. What it is
            // called on screen is the form it is *not* in — a switch says where it goes — which is
            // why the instruction describes the offer rather than quoting the word on it.
            (Domain::Files, "show-as") => match form(with, "form")? {
                "source" => "On the row the open file is named on, have it drawn as the text it is rather than as what that text says: press the control offering to edit it, if it is not already showing the text. The hashes and the brackets are then on the screen as characters."
                    .to_string(),
                _ => "On the row the open file is named on, have it drawn as what its text says rather than as the text itself: press the control offering to read it, if it is not already drawn that way. The hashes and the brackets are then gone, and what they marked is drawn."
                    .to_string(),
            },
            // The control is named by what it says rather than by where it is: it draws the encoding
            // and the newline with a dot between them, and those words are the file's rather than the
            // interface's — so an operator can find it on a screen in any language.
            (Domain::Files, "reopen-with") => format!(
                "On the row the open file is named on, press what says how it was read — an encoding and a newline with a dot between them — and choose \"{}\" from the list that comes up. The file is read again from its bytes as that.",
                req(with, "encoding")?
            ),
            (Domain::Files, "back") =>
                "In the row above the file, press the way it offers to close it. Its tab goes with it, and where it was the only one open the column says nothing is."
                    .to_string(),
            // One tab pressed. The row is drawn at both of the column's widths, so this is the same
            // press wherever the column is standing — and the scroll is said because a tab far
            // enough along the row is off the end of it, which is a reader hunting for something the
            // face has not lost.
            (Domain::Files, "tab") => match arg_str(with, "name") {
                Some(name) => format!(
                    "In the row of tabs above the file, press the one named \"{name}\", scrolling the row sideways if it is not on the screen. What it names comes up in the column."
                ),
                None => "In the row of tabs above the file, press the first one — the draft page's, which is the one tab with no cross on it. The page comes up in the column."
                    .to_string(),
            },
            // One tab closed by the cross on it, and what the reader says to the question that press
            // raises. The three arms are three states and not one instruction with a note: a tab
            // holding something asks, and a tab with nothing to lose does not, so an operator told to
            // expect a question on a file that has none would stop and report the face.
            (Domain::Files, "close-tab") => {
                let name = req(with, "name")?;
                match arg_str(with, "answer") {
                    Some("yes") => format!(
                        "In the row of tabs above the file, press the cross on the tab named \"{name}\". It is holding something that is not on the disk, so the machine asks whether to close it and lose that: answer yes. The tab goes."
                    ),
                    Some("no") => format!(
                        "In the row of tabs above the file, press the cross on the tab named \"{name}\". It is holding something that is not on the disk, so the machine asks whether to close it and lose that: answer no. The tab stays where it was, still holding what was typed."
                    ),
                    Some(other) => {
                        return Err(format!("action `close-tab` does not know the answer `{other}`"))
                    }
                    None => format!(
                        "In the row of tabs above the file, press the cross on the tab named \"{name}\". Nothing is asked — there is nothing on that tab the disk does not already have — and the tab goes."
                    ),
                }
            }
            // The other door onto the same tab, and the only one onto a tab off the end of the row.
            // What comes up brings its tab into view, which is said because it is the half that makes
            // the press worth walking: a face that marked a tab nobody can see would be answering a
            // reader who still cannot tell which file is up.
            (Domain::Files, "more-tabs") => format!(
                "At the end of the row of tabs, past the last of them, press the control that lists what is open — and choose \"{}\" from the list that comes up. What it names comes up in the column, and the row scrolls until its tab is on the screen.",
                req(with, "name")?
            ),
            // The keys. What each one reaches is decided by where the reader is standing, so every
            // line here says where that has to be — and says the click is only for when it is not,
            // because a road that opened or pressed a row a step ago has left the keyboard where
            // the key wants it already, and an operator told to click every time would be walking
            // a road no reader walks.
            //
            // They stand at three different heights. The key that leaves is the panel's and takes
            // one layer per press; F2 and a letter are the row the keyboard is on and do nothing at
            // all unless it is on one; the bin and the copy are what the reader has picked out,
            // which is the row they are standing on and every other row picked out with it.
            //
            // **The last two are why no line here tells anybody to click first.** A click without a
            // key held puts the selection back to one row, so a step that opened with one would
            // undo the picking the steps before it did — and the road would go green over a face
            // that had never acted on more than a row.
            //
            // The vocabulary is closed here rather than in the registry — a key the face has no
            // answer for is a road nobody can walk, and it fails on the way in rather than on a
            // screen.
            // ── looking for words ─────────────────────────────────────────────────────────────
            // Each of these folds a key and a box into one act, because that is one thing a reader
            // does. The key is named all the same: what these roads prove is that it reaches the
            // page, which is not true of every key a machine has.
            (Domain::Files, "find") => format!(
                "With the file's own text clicked so the keyboard is standing in it, press the key this machine finds with — ⌘F on a Mac, Ctrl+F elsewhere. A row comes up over the file, holding a box and a handful of small controls. Type `{what}` into that box. Nothing is pressed after it: what the row does with what is typed is the step after this one.",
                what = req(with, "what")?,
            ),
            (Domain::Files, "find-next") =>
                "In the row over the file, press the arrow that goes to the next match — the one pointing down, beside the box. What the editor is standing on moves to a match, and the file scrolls to it if it has to."
                    .to_string(),
            (Domain::Files, "replace") => {
                let text = req(with, "with")?;
                match with.get("all").and_then(|v| v.as_bool()) {
                    Some(true) => format!(
                        "In the row over the file, press the control that shows the second box — the small one at the near end of the row, pointing the way it would open — and type `{text}` into the box that appears. Then press the control beside it that does all of them at once. Every match in the file is written over; nothing is saved yet."
                    ),
                    Some(false) => format!(
                        "In the row over the file, press the control that shows the second box — the small one at the near end of the row — and type `{text}` into the box that appears. Then press the control beside it that does one. The match the editor is standing on is written over and the standing place moves to the next; nothing is saved yet."
                    ),
                    _ => return Err(
                        "action `replace` needs `all` as a yes or a no — one match or every one of them".to_string()
                    ),
                }
            },
            (Domain::Files, "filter") => format!(
                "With a row of the folder's section clicked so the keyboard is standing on the tree, press the key this machine finds with — ⌘F on a Mac, Ctrl+F elsewhere. A box appears above the tree. Type `{what}` into it. The tree comes down to the names holding those characters, wherever in the folder they are, with the folders on the way to each of them drawn open above it.",
                what = req(with, "what")?,
            ),
            (Domain::Files, "search") => {
                let what = req(with, "what")?;
                // The box the ignored half is asked for by, said as the state to end in rather than
                // as a press. The screen stands once it is opened, so a road looking through the
                // same folder twice comes back to a box that is already ticked or already not — and
                // a line that said "tick it" would untick it on the second of the two.
                let also = match with.get("ignored").and_then(|v| v.as_bool()) {
                    Some(true) => " Under that box stands one saying the files the repository ignores are searched too, and it has to end up ticked: tick it if a press before this one has not already, and the folder is looked through again with them in it.",
                    _ => " Under that box stands one saying the files the repository ignores are searched too, and it has to end up unticked: untick it if a press before this one left it ticked.",
                };
                // How the query itself is read, which is the row of small controls beside the box.
                // Said as the state to end in for `ignored`'s reason, and named here because what a
                // group in a replacement means is decided by it and nothing else.
                let how = match with.get("regex").and_then(|v| v.as_bool()) {
                    Some(true) => " Beside the box stands a row of small controls for how the query is read, and the one marked `.*` — the query is a pattern — has to end up pressed in: press it if a search before this one has not already.",
                    _ => " Beside the box stands a row of small controls for how the query is read, and the one marked `.*` — the query is a pattern — has to end up out: press it back out if a search before this one left it in.",
                };
                format!(
                    "Press the key this machine looks through a whole folder with — ⌘⇧F on a Mac, Ctrl+Shift+F elsewhere. It can be pressed from anywhere on this face. The column across the panes opens on a screen of its own, with the keyboard already in its box. Empty that box of anything a search before this one left in it, and type `{what}` into it.{how}{also} Then wait for the list under it to stand still."
                )
            },
            (Domain::Files, "search-open") => format!(
                "In the list of what was found, under the heading `{name}`, press the line numbered {line}. That file opens in the column, with what is standing in it on that line.",
                name = req(with, "name")?,
                line = numbered(with, "line")?,
            ),
            (Domain::Files, "search-drop") => {
                let name = req(with, "name")?;
                match with.get("line") {
                    Some(_) => format!(
                        "In the list of what was found, under the heading `{name}`, press the small control at the far end of the line numbered {line} — the one that takes that line out of the list. The line goes and the rest of the list stays where it was.",
                        line = numbered(with, "line")?,
                    ),
                    None => format!(
                        "In the list of what was found, press the small control at the far end of the heading `{name}` — the one that takes that whole file out of the list. Every line under it goes with it."
                    ),
                }
            },
            (Domain::Files, "search-replace") => format!(
                "On the screen that looks through the whole folder, press the control beside the box that shows the second box, and type `{text}` into it. Then press the control at the end of that row that makes the replacement, and press nothing after it. Whether a question stands in front of the writing is decided by how many files are left in the list, and the step after this one either answers it or carries on past it.",
                text = req(with, "with")?,
            ),
            (Domain::Files, "press") => match req(with, "key")? {
                "escape" => "With the keyboard standing on the column the file is drawn in — which is where opening it has left it — press the key this machine leaves things with. It is one layer per press: the wide width goes first, and the column itself once it is standing narrow. Click the file's own text first only if something outside that column has been clicked since, because the terminal beside it hears the same key as meaning something of its own."
                    .to_string(),
                // The key that renames. It is the second door onto the box the menu opens — the
                // typing is `rename` either way — and which row it opens the box on is decided by
                // where the keyboard is standing, so the line says how a row comes to be stood on
                // rather than naming one: telling an operator to click the row would move the
                // keyboard off whatever the step before had walked it to.
                "f2" => "With the keyboard standing on a row of the folder's section — the click that opens a folder leaves it there, and so does a letter typed on the tree — press F2. A box takes that row's place, holding the name the row has. Type nothing into it here — the row it opened on is what this step is for, and what goes into the box is the step after it."
                    .to_string(),
                // A letter, which walks the tree rather than doing anything to a row. Any single
                // character is the vocabulary, because the face answers every one of them the same
                // way; the space is the one it hands back, so it is out.
                other if other.chars().count() == 1 && other != " " => format!(
                    "With the keyboard standing on a row of the folder's section — the click that opens a folder leaves it there — press \"{other}\". The keyboard moves down to the next row whose name begins with that letter, wrapping past the last row round to the first. Nothing is opened and no name changes: what moves is which row the keyboard is standing on."
                ),
                // The bin, reached from the tree rather than from the row above an opened file:
                // that one is the file on the screen and leaves what is picked out alone, and this
                // one is what the reader picked. The question is left standing for `answer`, the
                // way the other bin leaves it.
                // The far end of a list, reached by the key rather than by the scrollbar. **It is the
                // press a windowed list is hardest on**: the row it walks to is not in the document
                // at all on a list of any length, so the half that puts it there and stands the
                // keyboard on it has to run before anything can be focused
                // (`app/src/files/GitPanel.tsx`, the effect on `named`). A build that skipped it
                // leaves a reader who pressed End with the keyboard where it was, on a list they
                // cannot reach the end of by hand.
                "end" => "With the keyboard standing on a row of one of the lists in the half of the panel that is git's — the click that picked one out leaves it there — press the key this machine goes to the end of a list with (End, or fn and the right arrow together). The list scrolls to its foot and the keyboard is standing on the very last row of it, which is now the row picked out."
                    .to_string(),
                // The box pressed from the keyboard, in the half that is git's. It is the row's own
                // box and not the list's, so what it takes is the set where the row is in one — the
                // same press the pointer makes, reached without leaving the keyboard. The tree has
                // no answer for it, which is why the line says where to be standing.
                " " => "With the keyboard standing on a row of one of the lists in the half of the panel that is git's — the click that picked one out leaves it there, and so do the arrows — press the space bar. The box at the start of that row is pressed: the row is staged where it stands among the changes and taken back out where it stands among what is staged, and every row picked out with it goes the same way."
                    .to_string(),
                "delete" => "With the keyboard standing on a row of the folder's section — the click that picked one out leaves it there — press the key this machine deletes with. Everything picked out goes to the bin together. If the panel asks first, leave the question standing and answer nothing; leave the box about not asking again unticked."
                    .to_string(),
                // And the copy. It is not `files copy` with the click left out: that one stands the
                // keyboard on a named row, which is a copy of one row, and this is a copy of what
                // was picked.
                "copy" => "With the keyboard standing on a row of the folder's section — the click that picked one out leaves it there — press the key this machine copies with. Everything picked out goes on the clipboard in one copy, and nothing on the screen changes to say so."
                    .to_string(),
                other => {
                    return Err(format!("action `press` does not know the key `{other}`"))
                }
            },
            // The typing, put where it cannot land on top of what is already there: a road that reads the
            // file afterwards reads it for both, and an operator who typed over the middle of it would
            // leave one of the two readings answering for nothing.
            (Domain::Files, "edit") => format!(
                "Click into the text of the file, put the caret at the very end of it, press Enter and type \"{}\" on the new line.",
                req(with, "types")?
            ),
            // The same typing with the way out on the end of it, said as one movement because that is
            // what it has to be. The page writes what is on it after a moment's quiet, so an operator
            // who stops to read what they typed walks a road that was already green before this one
            // was written — and the sentence saying so is in the instruction, since nothing else can
            // tell the two apart afterwards: what the store holds is the same either way.
            (Domain::Files, "edit-and-leave") => {
                let door = match req(with, "how")? {
                    "menu" => "ask Amenbo to end from its own menu — the item ⌘Q reaches, and not the machine's own way of forcing an application to stop. Nothing is asked and the app ends, there being no terminal open to lose, and the run then brings another up on the same store",
                    "split-window" => "press the close at the corner of this window — the one the workspace was split out into, not the board behind it. That window goes and the app stays, the board still standing",
                    other => {
                        return Err(format!(
                            "action `edit-and-leave` does not know the way out `{other}` — it is menu or split-window"
                        ))
                    }
                };
                format!(
                    "Click into the draft page, put the caret at the end of what is on it, press Enter and type \"{}\" on the new line — and then, without pausing, {door}. **The two are one movement.** Do not stop to read back what you typed: the page keeps what is on it by itself after a moment's quiet, and a pause long enough to read is a pause long enough for that to have happened — which leaves this step proving what another road already proves.",
                    req(with, "types")?
                )
            }
            // The same box filled from the clipboard. Where the caret goes is said the way the typing
            // says it, and for the same reason: what is already in the file is half of what the road
            // reads afterwards. What arrives is not named, because a road cannot name it — that is the
            // whole of why this is a step rather than a longer `edit`.
            (Domain::Files, "paste-into-editor") =>
                "Click into the text of the file, put the caret at the very end of it, press Enter, then press the key this machine pastes with. What the last copy put on the clipboard goes in on the new line."
                    .to_string(),
            // The same box filled from a picture. One press on all three machines, unlike the pane's
            // — and what to look for is said, because a path standing where a picture was copied is
            // the whole of what this step is walked for.
            (Domain::Files, "paste-image") =>
                "Click into the text that is open, put the caret at the very end of it, press Enter, then press the key this machine pastes with. A path goes in on the new line, and the picture itself does not."
                    .to_string(),
            // And the keeping. The control is named by what it does rather than quoted, the same as
            // every other item on this face — and the line says where it is, since a reader who has just
            // been typing is looking at the text and not at the row above it.
            (Domain::Files, "save") =>
                "In the row above the text — beside the file's name — press the way the panel offers to keep what was typed."
                    .to_string(),
            // And the offer that comes with the line about the file having moved. It is named by what
            // it does — take the disk, drop the typing — because the words on it are the interface's
            // own, and it is said where it is, since it stands with that line rather than in the row
            // the saving is in.
            //
            // **The question it raises is walked with it.** The press throws away the only copy
            // there is of what was typed, so the panel asks before it does — and a road that stopped
            // at a dialog it never mentioned reads as the press having done nothing.
            (Domain::Files, "read-again") =>
                "Beside the line saying somebody wrote to this file after it was opened, press the offer to read it again. The machine asks whether to throw away what was typed: answer yes. What is on the disk now replaces what is in the editor."
                    .to_string(),
            // The screen the two texts are put side by side on. Where it is pressed from is said the
            // way the offer beside it is: it stands with the line about the file having moved, rather
            // than in the row the saving is in.
            (Domain::Files, "see-difference") =>
                "Beside the line saying somebody wrote to this file after it was opened, press the offer to see what differs. The disk's text and the text in the editor come up side by side, over everything else."
                    .to_string(),
            // The answer that keeps the reader's text. **Where they press it is not said**, because
            // the same control stands in both places a reader can be standing: beside that line, and
            // on the screen the two texts are on. Naming one would send an operator who had opened
            // the comparison back out of it to press the other.
            (Domain::Files, "keep-mine") =>
                "Press the offer to write what is in the editor over the file — wherever you are standing, beside the line about the file having moved or on the screen putting the two texts side by side. What was typed goes to the disk, and the line about the file having moved goes with it."
                    .to_string(),
            // The file face's own settings row moved. The move and what it writes are one instruction,
            // the way the tick's is: a row read in its new position with nothing written behind it
            // would be evidence of an answer nothing kept.
            (Domain::Files, "set") => match req(with, "position")? {
                "asks" => format!(
                    "In Amenbo's own settings, under the section about files, move the row for the question before {} to the position that has the panel ask.",
                    question(with)?.0
                ),
                "quiet" => format!(
                    "In Amenbo's own settings, under the section about files, move the row for the question before {} to the position that has the panel not ask.",
                    question(with)?.0
                ),
                other => {
                    return Err(format!("action `set` does not know the position `{other}`"))
                }
            },
            // The bin. The press and nothing after it: where a road put the row in `asks`, the panel
            // puts its question here and the step leaves it standing, because deciding it is
            // `answer`'s. The line says to leave the checkbox alone whatever happens — ticking it
            // would turn the question off on this machine for every run walked here afterwards.
            (Domain::Files, "trash") =>
                "In the row above the file — at its right-hand end, past the file's name — press the bin. If the panel asks whether to move the file to the bin, leave the question standing and answer nothing; leave the box about not asking again unticked."
                    .to_string(),
            // The item that throws a change away, on whichever menu is standing — a row's right-click
            // put one up, or the file being read did (`menu-on-file`). The press and nothing after
            // it, the way the bin's is: in `asks` the panel puts its question here and the step
            // leaves it standing, because deciding it is `answer`'s.
            (Domain::Files, "restore") =>
                "On the menu that is standing, press the item that throws away what git has not been told about that file — and about every row picked out with it, where the menu was opened on one of a set. If the panel asks whether to throw the change away, leave the question standing and answer nothing; leave the box about not asking again unticked."
                    .to_string(),
            // And answering one of those questions. The answers are named by what each does rather
            // than by the words on the buttons, which are the interface's own.
            (Domain::Files, "answer") => {
                let (about, goes, keeps) = question(with)?;
                match req(with, "answer")? {
                    "yes" => format!("In the question the panel put about {about}, press the answer that goes ahead: it {goes}. Leave the box about not asking again unticked."),
                    "no" => format!("In the question the panel put about {about}, press the answer that {keeps}. Leave the box about not asking again unticked."),
                    other => {
                        return Err(format!("action `answer` does not know the answer `{other}`"))
                    }
                }
            },
            // And taking it back. The key is the machine's own, and the line says where to be standing:
            // the terminal beside this column hears the same key as meaning something of its own.
            // The copy, on the row named. The line says to stand on the row first, because the key
            // reaches nothing where nothing is standing.
            // Picking rows out, one press at a time. The key is named by what it does and not by its
            // glyph, the way every key on this face is: which one adds a row is the machine's answer,
            // and an operator on a Mac and one on Windows press different keys to say the same thing.
            //
            // What was picked before is said to stay, because that is the whole of what separates this
            // press from an ordinary one — and an operator who saw the earlier row go plain would be
            // looking at the bug this step exists to catch.
            //
            // **Both halves are said, because the press has two.** On a row already picked out the
            // same key takes it back out, which is how a reader corrects a slip — and a line that
            // promised only the adding would read as a failure to an operator walking the other half.
            (Domain::Files, "pick") => format!(
                "In {}, hold down the key this machine adds to a selection with and click the row \"{}\". If it was not picked out it joins whatever was, which stays as it is; if it was, that press takes it back out and leaves the rest.",
                section(with)?,
                req(with, "name")?
            ),
            // And a run of them in one press. Where the run starts is not named: it is wherever the
            // last press without Shift landed, which the road put there a step ago and the operator can
            // see on the screen. Which way it runs is not said either — a reader reaches back up a tree
            // as often as down it, and a line that said "down" would send them looking the wrong way.
            (Domain::Files, "pick-to") => format!(
                "In {}, hold down Shift and click the row \"{}\". Every row between it and the one picked out last comes in with them, whichever way round the two stand.",
                section(with)?,
                req(with, "name")?
            ),
            (Domain::Files, "copy") => format!(
                "In {}, click once on the row \"{}\" so the keyboard is standing on it, then press the key this machine copies with.",
                section(with)?,
                req(with, "name")?
            ),
            // The paste. Where it lands is the row the keyboard is on — the folder that row is, or the
            // folder holding it where the row is a file — which is the rule a drop lands by. The line
            // says to stand on the row first, because the key reaches nothing where nothing is
            // standing.
            (Domain::Files, "paste") => format!(
                "In {}, click once on the row \"{}\" so the keyboard is standing on it, then press the key this machine pastes with.",
                section(with)?,
                req(with, "name")?
            ),
            // The tree and nowhere else. The bin belongs to the section the rows are in, and the
            // column beside it leaves the key to whoever is writing there — the draft page and the
            // editor undo words with it. So the line says where to stand before it says what to
            // press, the way copy and paste do.
            (Domain::Files, "undo") =>
                "In the folder's own section, click once on an empty part of it so the keyboard is standing there, then press the key this machine undoes with."
                    .to_string(),
            // A file brought in from outside and let go over a folder's row. The instruction names where it
            // is dragged from as loosely as it can — anywhere on the machine that is not this folder —
            // because what would go wrong is dragging a row out of the panel and back into it, which is a
            // move of its own and not this one.
            (Domain::Files, "drop-in") => format!(
                "From outside Amenbo — a file manager, the desktop, anywhere on this machine that is not this folder — drag a {} named \"{}\"{} over the row \"{}\" in {}, and let it go there.",
                made(with)?,
                req(with, "brings")?,
                holding(with),
                req(with, "name")?,
                section(with)?
            ),
            // The menu over a folder, which is where a name is made. The heading is named by nothing, so the
            // line says which of the two the operator is pointing at rather than leaving them to read it off
            // an arg that is not there.
            (Domain::Files, "menu-on-folder") => match with.get("name").and_then(|v| v.as_str()) {
                Some(name) => format!(
                    "Come back to Amenbo if something else is in front of it. Then in {}, right-click the folder's row \"{name}\": a short menu of what can be done in that folder comes up where the pointer is.",
                    section(with)?
                ),
                None => format!(
                    "Come back to Amenbo if something else is in front of it. Then right-click the heading over {} — the folder's own row, at the top of the tree: the same short menu comes up where the pointer is.",
                    section(with)?
                ),
            },
            // The item pressed and the name typed, which is one move. The refusal is described here rather
            // than at the reading, because what the operator does next depends on the box still being open.
            (Domain::Files, "name") => format!(
                "In that menu, press the item that makes a new {}. A box takes the place of a row: type \"{}\" into it and press Enter. If the machine will not take that name it says so under the box, and the box stays open — leave it as it is.",
                made(with)?,
                req(with, "name")?
            ),
            // The same box over a name already on the row, which is why the line says the old one goes: a
            // box that opened holding the old name would otherwise be read as one to add to.
            //
            // **What the box selects is not the whole name.** It opens with the part before the last
            // dot picked out, so that renaming `archive.tar.gz` is a matter of typing — and an
            // operator who typed a whole name over that selection would leave the extension standing
            // twice. So the line asks for the selection to be widened before anything is typed.
            (Domain::Files, "rename") => match with.get("by").and_then(|v| v.as_str()) {
                // The box the key opened. The menu is not named, because there is none: `press`
                // with `f2` left the box standing on the row the keyboard was on, and this is the
                // typing that half of the move stops short of.
                Some("key") => format!(
                    "The box standing where the row was is holding the name that is there, with the part before the last dot selected. Select the whole of it, type \"{}\" so the box holds that and nothing else, and press Enter.",
                    req(with, "name")?
                ),
                Some("menu") | None => format!(
                    "In that menu, press the item that changes the name. The box opens holding the name that is there, with the part before the last dot selected. Select the whole of it, type \"{}\" so the box holds that and nothing else, and press Enter.",
                    req(with, "name")?
                ),
                Some(other) => {
                    return Err(format!("`by` does not know `{other}` — it is menu or key"))
                }
            },
            // Handing the file to the machine. On a row the menu is a right-click, and it is drawn on files alone
            // — a folder's row opens a level — so the step names a row the way every other one here does, and says
            // where the menu comes up, since nothing else on this face does.
            (Domain::Files, "menu") => format!(
                "Come back to Amenbo if a hand-over left something else in front of it. Then in {}, right-click the row \"{}\": a short menu of what can be done with that file comes up where the pointer is.",
                section(with)?,
                req(with, "name")?
            ),
            // The same menu from the other side. What a refused file offers is a way on rather than a way back,
            // and the pointer is nowhere near a row by then.
            (Domain::Files, "menu-on-file") =>
                "Under what the column says about the file, press the way on it offers — the one about opening the file in another application. The same short menu of what can be done with the file comes up where the pointer is."
                    .to_string(),
            // One item pressed. The item is described rather than quoted: its words are the
            // interface's, and the run's language is whatever the machine is set to.
            (Domain::Files, "hand-over") => match door(with)? {
                "usual" => "In that menu, press the item that opens the file with the application this machine already opens that kind of file with."
                    .to_string(),
                "pick" => "In that menu, press the item that opens the file with an application you pick."
                    .to_string(),
                // `door` has already turned away anything that is not one of the three.
                _ => "In that menu, press the item that shows the file in the file manager.".to_string(),
            },
            // The item that goes the other way — into Amenbo rather than out of it. It is described
            // by where the path goes, the same as the three above, and the line says what is to be
            // left alone: the path arrives where a person types, and sending it is theirs.
            //
            // **The row may be a folder as much as a file**, and the item says which it is in the
            // interface's own words — so it is described here by what it does rather than named, the
            // way every other item on this menu is.
            (Domain::Files, "hand-to-pane") =>
                "In that menu, press the item that pastes the row's path into the pane being worked in. The menu goes, and the path the row is at appears in the pane's input line — leave it there, and press nothing else."
                    .to_string(),
            // The item that copies. Nothing on the screen answers it, so the line says that too: an
            // operator watching for something to happen would otherwise read a working press as a
            // failed one and stop the run on the step before the one that reads it.
            (Domain::Files, "copy-path") =>
                "In that menu, press the item that copies the row's path. The menu goes and nothing else on the screen changes — what the press left is on this machine's clipboard, and the step that pastes it is where it is read."
                    .to_string(),
            // The same hand-over made by hand. No menu is opened: the row itself is taken hold of and
            // carried, which is what the step says twice over — the press, and the pointer being over
            // the pane before the hand lets go. Where it is let go is the whole of what this proves,
            // so the pane is named and the surface it draws is read on the way past.
            (Domain::Files, "carry-to-pane") => format!(
                "In {}, press and hold on the row \"{}\" and drag it — without letting go — onto the pane showing \"{}\": that pane says it would take it. Let go there. The path the row is at appears in that pane's input line — leave it there, and press nothing else.",
                section(with)?,
                req(with, "name")?,
                req(with, "onto")?
            ),
            // And the same hold, let go over a folder of this panel instead. It is the one landing
            // where the file itself moves, so the line says which folder lights up before the hand
            // opens — a carry let go a row too high or too low is a different act with the same
            // gesture, and nothing afterwards would tell the two apart.
            //
            // **The key is named by what the reader's own machine spells it as**, not by one key:
            // the copy is Option here and Control on the other two, and that is the platform's
            // convention rather than Amenbo's to level (`app/src/files/handDrag.ts`).
            (Domain::Files, "carry-to-folder") => format!(
                "In {}, press and hold on the row \"{}\" and drag it — without letting go — onto the folder \"{}\": that folder, and no row above or below it, is the one the panel marks. Let go there{}.",
                section(with)?,
                req(with, "name")?,
                req(with, "into")?,
                match with.get("how").and_then(|v| v.as_str()) {
                    // Held as the hand opens rather than as it takes hold: what the keys asked for is
                    // read at the moment the row is let go (`app/src/files/handDrag.ts`), and a step
                    // that said "hold it and drag" would have an operator let go of it on the way.
                    Some("copy") => ", holding the key this machine copies a dragged file with as you do — Option on macOS, Control on Windows and Linux",
                    Some(other) => return Err(format!("`how` does not know `{other}` — it is copy")),
                    None => "",
                }
            ),
            // The same gesture inside git's half, where what a landing changes is what git has been
            // told rather than where a file sits. The line names the list it lands on rather than a
            // row in it: anywhere inside that list is the same answer, and the panel marks the whole
            // of it while the row is over it.
            (Domain::Files, "carry-to-list") => format!(
                "In {}, press and hold on the row \"{}\" and drag it — without letting go — onto {}: the whole of that list is marked while the row is over it. Let go there. Where rows have been picked out and this is one of them, every row picked out goes with it.",
                section(with)?,
                req(with, "name")?,
                landing(with)?
            ),
            // ---- automation on screen ----------------------------------------------------------
            // Standing on the automations screen. It is one place with four tabs, and a road says
            // which it is standing on rather than naming four screens. It is reached from the
            // project's header, which opens it with that project picked.
            (Domain::Automation, "screen") => format!(
                "In the header of the project on the ledger, press the automations button — the automations screen opens with that project picked in the pulldown over its tabs — and stand on {}.",
                automation_tab(req(with, "tab")?)?
            ),
            // **Making one from the list.** The press takes a name and nothing else, and lands on the
            // build screen of what it made — so the step that makes one is also the step that opens
            // it, and the road reads the build screen next rather than pressing a row. Notes are not
            // asked for here: the panel "Edit" opens on the build screen, from the "⋯" at the far end of
            // its head, is where they are written.
            (Domain::Automation, "create") => {
                if with.contains_key("notes") {
                    return Err(
                        "the screen makes an automation from a name alone — its notes are written afterwards, with `update`"
                            .to_string(),
                    );
                }
                format!(
                    "On the automations tab, press the button that makes a new automation, write \"{}\" as its name and press the button that creates it. Confirm the build screen for it opens in place of the list.",
                    req(with, "name")?
                )
            }
            // A definition opens into the build screen, which replaces the list rather than standing
            // beside it — what is being looked at is one automation's whole picture.
            (Domain::Automation, "open") => format!(
                "On the automations tab, press the row for \"{}\" — the build screen for it opens in place of the list.",
                self.target_label(with)
            ),
            // An action opens into its own build screen, the way a definition does — what is being
            // looked at is the picture of the steps inside it.
            (Domain::Automation, "action-open") => format!(
                "On the actions tab, press the row for \"{}\" — the build screen for it opens in place of the list.",
                self.target_label(with)
            ),
            // **Making an action from the library's own list.** It takes a name and a reach and no
            // prompt — the prompt is a step's, and there is no step until the build screen the press
            // lands on puts one in. The reach switch beside the name starts with neither picked, so the
            // operator picks one either way: this project's where the road names none.
            (Domain::Automation, "action-make") => format!(
                "On the actions tab, press the button that makes an action, write \"{}\" as its name, {}, and press the button that makes it and opens it. Confirm the action build screen for it opens in place of the list.",
                req(with, "name")?,
                match arg_str(with, "reach") {
                    None | Some("project") => "in the switch beside it pick this project's library".to_string(),
                    Some("device") => "in the switch beside it pick the global library".to_string(),
                    Some(other) => return Err(format!("`reach` does not know `{other}` — it is device / project")),
                }
            ),
            // Moving an action to the other library, from the "actions" tab, whatever the pulldown has
            // picked: a project's own is sent to the global library; a global one is sent
            // into a project, which is asked for under the row. Either is picked from the row's "⋯" menu
            // and then confirmed by a second press under the row.
            (Domain::Automation, "action-scope") => match req(with, "reach")? {
                "device" => format!(
                    "In the header of the project on the ledger, press the automations button, stand on the actions tab, and on the row for \"{}\" open its \"⋯\" menu, pick the item that moves it to the global library, and press the button under the row that moves it there.",
                    self.target_label(with)
                ),
                "project" => format!(
                    "In the sidebar, press the smart view for automations — it opens with every project picked in the pulldown over its tabs — and stand on the actions tab. On the row for \"{}\" open its \"⋯\" menu, pick the item that moves it to a project, pick {} in the list that opens under the row, and press the button that moves it.",
                    self.target_label(with),
                    match with.get("project").and_then(|v| v.as_str()) {
                        Some(name) => format!(
                            "\"{}\"",
                            self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>"))
                        ),
                        None => "the project on the ledger".to_string(),
                    }
                ),
                other => return Err(format!("`reach` does not know `{other}` — it is device / project")),
            },
            // What the action is called and what it is for, written in the panel the edit button on
            // the action's own row opens beside the picture. There is no Save there: each box writes
            // as the caret leaves it, the way the automation's own do.
            (Domain::Automation, "action-update") => {
                let mut said: Vec<String> = Vec::new();
                if let Some(name) = arg_str(with, "name") {
                    said.push(format!("set the name to \"{name}\""));
                }
                if let Some(note) = arg_str(with, "note") {
                    said.push(format!("set the notes to \"{note}\""));
                }
                if said.is_empty() {
                    return Err(
                        "`action-update` writes a name or a note — a step naming neither would write nothing"
                            .to_string(),
                    );
                }
                format!(
                    "On the action build screen for \"{}\", press the edit button on the row for the action itself, and in the panel it opens, {}. Move off the box afterwards, so what you wrote is taken.",
                    self.target_label(with),
                    listed(&said)
                )
            }
            // The rewrite that reaches every automation placing this action, which is what the library
            // is for. The prompt is one step's, so it is written on the panel the picture opens, and
            // it is written as the caret leaves the box — there is no Save on that screen.
            (Domain::Automation, "action-rewrite") => format!(
                "On the action build screen, press the step \"{}\" in the picture, rewrite its prompt so it reads \"{}\", and move the caret out of the box.",
                req(with, "step")?,
                req(with, "prompt")?
            ),
            // The three fields the definition itself holds, written in the panel "Edit" in the "⋯" on the
            // head of the build screen opens. There is no Save there: a box of text writes as the caret
            // leaves it, the way the placement panel's do, and the tick writes on the press — which is the
            // difference the last clause of the instruction turns on.
            (Domain::Automation, "update") => {
                if with.contains_key("failure_dim") {
                    return Err(
                        "the screen road's `update` does not write `failure_dim` — a road writes it \
                         from the terminal"
                            .to_string(),
                    );
                }
                let mut said: Vec<String> = Vec::new();
                if let Some(name) = arg_str(with, "name") {
                    said.push(format!("set the name to \"{name}\""));
                }
                if let Some(notes) = arg_str(with, "notes") {
                    said.push(format!("set the notes to \"{notes}\""));
                }
                match with.get("archived").and_then(|v| v.as_bool()) {
                    Some(true) => said.push("turn on the switch that archives it".to_string()),
                    Some(false) => said.push("turn off the switch that archives it".to_string()),
                    None => {}
                }
                if said.is_empty() {
                    return Err(
                        "`update` writes a name, notes or whether it is archived — a step naming \
                         none of the three asks for nothing"
                            .to_string(),
                    );
                }
                format!(
                    "In the build screen, press the \"⋯\" button at the far end of its head and choose Edit, and in the panel it opens beside the picture, {}.{}",
                    listed(&said),
                    // Only the boxes of text wait for the caret to leave them. The archived mark is
                    // a tick, and it writes on the press — an instruction telling an operator to
                    // move off it would have them looking for an effect that already happened.
                    match arg_str(with, "name").is_some() || arg_str(with, "notes").is_some() {
                        true => " Move off the box afterwards, so what you wrote is taken.",
                        false => "",
                    }
                )
            }
            // **The one press on this screen that cannot be taken back**, so the machine's own
            // question stands between it and the write. The road names both halves: a step that
            // stopped at the press would file a shot of a question nobody answered.
            (Domain::Automation, "remove") => "In the build screen, press the \"⋯\" button at the far end of its head and choose Edit, press the button in the panel that deletes this automation, and answer the question the machine asks with the answer that goes ahead.".to_string(),
            // Pressing a box is what puts what it holds in the panel beside the picture. On an
            // automation's picture the box is named by the action standing on it; inside an action,
            // by the step.
            // A built-in's box is named by its key, and pressed by what it is (`BUILTIN_WORDS`).
            (Domain::Automation, "pick-box") => format!(
                "In the build screen's picture, press {}.{}",
                box_named(with, "name", "builtin")?,
                builtin_note(with, "builtin")
            ),
            // The `+` on a line. The box goes in **in front of** that line, so the road names the box
            // the line leaves and the way out it leaves by — the pair a line hangs on.
            //
            // It is the automation picture's `+`, which opens the library in the panel beside the
            // picture: an action off the shelf (`action`) is picked and placed there, and one made on
            // the spot (`name`) is made from the panel's own press. That press asks a name and a
            // library and nothing else, places the empty action on the line, and opens its build
            // screen over the automation's, still being made — and the step ends there, since only a
            // press the road names closes it (`action-finish-creating`, `action-abandon`). The `+`
            // inside an action opens the step dialog straight away, and no road walks it yet.
            //
            // A way out nothing has been decided for has no line and so no `+`: it is drawn dashed,
            // ending in a press of its own (`undecided`), which opens the same library.
            (Domain::Automation, "insert-box") => {
                let plus = match flagged(with, "undecided") {
                    true => format!(
                        "In the build screen's picture, find the dashed line leaving {} by {}, which says nothing about where it goes, and press the button at its end that places the next action — its words are written in the interface's language.{}",
                        box_named(with, "after", "after_builtin")?,
                        way_out_of(with, "after_builtin")?,
                        builtin_note(with, "after_builtin")
                    ),
                    false => format!(
                        "In the build screen's picture, press the `+` on the line leaving {} by {}.{}",
                        box_named(with, "after", "after_builtin")?,
                        way_out_of(with, "after_builtin")?,
                        builtin_note(with, "after_builtin")
                    ),
                };
                if with.contains_key("prompt") || with.contains_key("exits") || with.contains_key("inputs") {
                    return Err(
                        "an action made on a line is asked a name and a library and nothing else — its steps, \
                         prompts, ways out and inputs are built on its own screen"
                            .to_string(),
                    );
                }
                match (arg_str(with, "name"), with.get("action"), arg_str(with, "builtin")) {
                    // The name is searched for first: a reader reaching for a new action looks for
                    // it on the shelf, and the press that makes one is named after what was typed
                    // once nothing is found.
                    (Some(name), None, None) => format!(
                        "{plus} In the panel that opens beside the picture, write \"{name}\" in the search box, and confirm no library action is listed for it. Press the button under the list that makes a new one named \"{name}\". In the dialog, confirm the name reads \"{name}\", set where it is kept to {}, and press the button that makes it and opens the action. Confirm the action build screen for \"{name}\" opens over the automation's, and leave it open.",
                        match arg_str(with, "reach") {
                            None | Some("project") => "this project's library",
                            Some("device") => "the global library",
                            Some(other) => return Err(format!("`reach` does not know `{other}` — it is device / project")),
                        }
                    ),
                    (None, Some(_), None) => format!(
                        "{plus} In the panel that opens beside the picture, press the library action \"{}\", then press the button under it that places it.",
                        self.labels
                            .get(with.get("action").and_then(|v| v.as_str()).unwrap_or(""))
                            .cloned()
                            .unwrap_or_else(|| "<the action>".to_string())
                    ),
                    // The built-in that takes a task stands only where a role that starts with a task
                    // starts, and is put there by the role's own button (`start-role`):
                    // the panel offers it on no line, so no road can place it from there.
                    (None, None, Some("take_task")) => return Err(
                        "the built-in that takes a task is offered on no line — it stands only where a role starts, \
                         and is put there by `start-role`"
                            .to_string(),
                    ),
                    // A built-in comes last in that panel, under a head of its own, and opens under
                    // the row with what it does before the button that places it. It is named by its
                    // key, and found by what it is (`BUILTIN_WORDS`). Every one placed this way reads
                    // that head without the built-in that takes a task, which the panel never offers.
                    (None, None, Some(builtin)) => format!(
                        "{plus} In the panel that opens beside the picture, under the head for the built-ins, confirm no row is listed for {} — it is placed only by a role's own start button. Press the row for {} — its name is written in the interface's language. Confirm what it does opens under the row, then press the button under it that places it.",
                        builtin_words("take_task")?.called,
                        builtin_words(builtin)?.called
                    ),
                    _ => return Err(
                        "a box put in on a line is made here (`name`), picked off the library (`action`) or picked off the built-ins (`builtin`) — exactly one of the three"
                            .to_string(),
                    ),
                }
            }
            // What a way out hands on, declared in a row that opens inside that way out's card.
            (Domain::Automation, "add-output") => format!(
                "In the panel open beside the picture, on the card for {}, press the \"＋\" beside its mark. In the row that opens inside that card, {}. Pick {} as what it carries{}, then press the button that adds it.",
                way_out(with),
                // **The name the box starts on is the one thing this row does for a reader.** A
                // way out that hands one thing on is named for what it hands on nine times out of
                // ten, so the box starts on the way out's own name — and a road naming that same
                // name is walking exactly that, which it can only do by being told to read the box
                // rather than to fill it.
                match (arg_str(with, "exit"), arg_str(with, "name")) {
                    (Some(exit), Some(name)) if exit == name => format!(
                        "confirm the name box already reads \"{name}\" — the way out's own name, it having handed nothing on yet"
                    ),
                    (_, name) => format!("write the name \"{}\"", name.unwrap_or("")),
                },
                port_kind(req(with, "kind")?)?,
                match flagged(with, "required") {
                    true => "",
                    false => ", turn off the toggle saying it is required",
                }
            ),
            // The press above an action's picture, which adds a step on its own rather than on a
            // line. It is named by what it does and not by its words: it reads one way while the
            // action holds no step and another once it does, and the dialog it opens is the same.
            (Domain::Automation, "add-step") => {
                // The dialog asks a name and a prompt and nothing else: a step is made with its one
                // way out, and what else it declares is written on the panel afterwards (`declare`).
                if with.contains_key("exits") || with.contains_key("inputs") {
                    return Err(
                        "the dialog that adds a step asks a name and a prompt alone — declare ways out and inputs on the panel afterwards (`declare`)"
                            .to_string(),
                    );
                }
                format!(
                    "On the action build screen, press the button under the picture that adds a step on its own. In the dialog, write the name \"{}\" and write \"{}\" as its prompt, then press the button that adds it.",
                    req(with, "name")?,
                    req(with, "prompt")?,
                )
            }
            // What leaving by one way out leads to, picked off the pulldown on that way out's row.
            // Picking the first line of it takes what was said away, which is the road's `to` and
            // `ends` both left out — a state of its own, and not a way out that ends anything.
            (Domain::Automation, "set-next") => format!(
                "In the panel showing what the pressed box holds, on the line for {}, open the pulldown of what happens next and {}{}.",
                way_out_of(with, "builtin")?,
                match (arg_str(with, "to"), arg_str(with, "ends")) {
                    (Some(to), None) => format!("choose the line that opens \"{to}\""),
                    (None, Some("done")) => "choose the line saying the run ends".to_string(),
                    (None, Some("halt")) => "choose the line saying the run stops and calls a person".to_string(),
                    // Inside an action, a step may end the action by one of its outputs — the way out
                    // of the action it returns to, named in `exit_to` (left out, the done one).
                    (None, Some("exit")) => format!("choose the line that ends with the output {}", action_output(with)),
                    (None, Some(other)) => return Err(format!("`ends` does not know `{other}` — it is done / halt / exit")),
                    (None, None) => "choose the line saying nothing is said yet".to_string(),
                    (Some(_), Some(_)) => return Err(
                        "a way out goes on to a box (`to`) or ends the run (`ends`), never both"
                            .to_string(),
                    ),
                },
                // The limit is drawn only beside a way out that goes on to a step, so it is written
                // after the pick and never on a pick that ends something.
                match (with.get("max_times"), arg_str(with, "to")) {
                    (None, _) => String::new(),
                    (Some(_), None) => return Err(
                        "`max_times` is the limit on a way out that goes on to a box — name the box in `to`"
                            .to_string(),
                    ),
                    (Some(v), Some(_)) if v.is_null() => ", then empty the box beside it that caps how many times it is taken, and move off it".to_string(),
                    (Some(v), Some(_)) => match v.as_u64() {
                        Some(n) if n > 0 => format!(", then write {n} in the box beside it that caps how many times it is taken, and move off it"),
                        _ => return Err("`max_times` is a count of one or more, or `~` to empty it".to_string()),
                    },
                }
            ),
            // **The one press on the action's step panel that cannot be taken back**, so the machine's
            // own question stands between it and the write, the way it does for deleting an automation.
            (Domain::Automation, "remove-step") => "In the panel showing what the pressed step holds, press the button that deletes this step, and answer the question the machine asks with the answer that goes ahead.".to_string(),
            // A role that starts nowhere — every automation is born with one — is given its start by the
            // press beside the picture, which puts the built-in that takes a task on and makes it the
            // role's start. It is the only start a role has, so the press names it and offers nothing
            // else, and it is drawn only while the role has none. Every later box goes in on a line.
            (Domain::Automation, "start-role") => format!(
                "On the automation build screen, whose picked role has no start yet, press the button beside the picture that starts this role with {} — its words, and the built-in's name in them, are written in the interface's language. Confirm that built-in's box is drawn in the picture and the button is gone.",
                builtin_words("take_task")?.called
            ),
            // **The one press on the placement's panel that cannot be taken back**, which is why the
            // road answers the machine's question and does not stop at the press.
            (Domain::Automation, "remove-placement") => "In the panel showing what the pressed placement holds, press the button that takes this placement off, and answer the question the machine asks with the answer that goes ahead.".to_string(),
            // The press under the action's name on the pressed placement's panel. What it lands on is
            // the action's own: a library action's build screen, or a built-in's read-only one.
            // The pair at the foot of an action still being made, opened over its automation. Both
            // land on the automation's picture; the first saves the action for the first time, and the
            // second asks first, since it takes the action and the placement it stands on away and
            // there is no undoing it.
            (Domain::Automation, "action-finish-creating") => "On the action build screen standing over the automation, press the button at its foot that saves the action and goes back, which finishes creating it. Confirm the screen over it closes, and the automation's build screen is what is left.".to_string(),
            (Domain::Automation, "action-abandon") => "On the action build screen standing over the automation, press the button at its foot that stops making the action. Confirm the question the machine asks names the action and says the placement it stands on is taken away with it, and answer it with the answer that goes ahead. Confirm the screen over it closes, and the automation's build screen is what is left.".to_string(),
            (Domain::Automation, "open-placed") => "In the panel showing what the pressed placement holds, press the button that opens the action's build screen — the screen for the action standing on it opens over the automation's build screen, which stays behind it.".to_string(),
            // A built-in's row on the actions tab, listed after the library's with a chip of its own.
            // Nothing on it builds or moves, so the press opens it to be read.
            (Domain::Automation, "builtin-open") => format!(
                "On the actions tab, press the row for {}, which is marked as built-in — its name is written in the interface's language. The screen reading it opens in place of the list.",
                builtin_words(req(with, "builtin")?)?.called
            ),
            // One row of the panel, written. Every control there writes on the spot, and a box of
            // text writes as the caret leaves it — so the instruction says to leave the box.
            (Domain::Automation, "panel-set") => match step_mark(with, "on")? {
                // A box writes the moment it is pressed, so there is nothing to leave.
                Some(on) => format!(
                    "In the panel showing what the pressed box holds, {} {}.",
                    if on { "tick" } else { "clear" },
                    step_box(req(with, "field")?)?
                ),
                None => format!(
                    "In the panel showing what the pressed box holds, set {} to \"{}\", then move off the control so what you wrote is taken.",
                    step_words(req(with, "field")?)?,
                    req(with, "value")?
                ),
            },
            // A task filter is answered on rows, never as an expression: the row is the part and what
            // is pressed on it is the value.
            (Domain::Automation, "answer-filter") => format!(
                "In the panel showing what the pressed box holds, under the setting \"{}\", press \"{}\" on the \"{}\" row.",
                req(with, "setting")?,
                req(with, "value")?,
                req(with, "row")?
            ),
            // The order sits in a sentence under the filter's rows, as a pulldown of three. The line
            // names the words the pulldown shows rather than the key, which is what the operator reads.
            (Domain::Automation, "answer-sort") => format!(
                "In the panel showing what the pressed box holds, under the setting \"{}\", open the pulldown in the sentence that ends \"and take the one on top\" and choose \"{}\".",
                req(with, "setting")?,
                match req(with, "value")? {
                    "priority" => "by priority, highest first",
                    "due" => "by due date, soonest first",
                    "created" => "oldest first",
                    other => return Err(format!("`value` does not know `{other}` — the pulldown offers priority / due / created")),
                }
            ),
            // A `choice` is answered off the pulldown under it, which holds what was written out
            // under the row and nothing else. So the line names the words rather than a place in the
            // list: a road that said "the first one" would pass on a build offering anything at all.
            // A built-in's setting and its choices are the store's words (`builtin` names whose), and are
            // pointed at by what they are, in whatever language the panel draws them (`BUILTIN_WORDS`).
            (Domain::Automation, "answer-choice") => match arg_str(with, "builtin") {
                None => format!(
                    "In the panel showing what the pressed box holds, under the setting \"{}\", open the pulldown of what it offers and choose \"{}\".",
                    req(with, "setting")?,
                    req(with, "value")?
                ),
                Some(key) => {
                    let builtin = builtin_words(key)?;
                    format!(
                        "In the panel showing what the pressed box holds, under {} of {}, open the pulldown of what it offers and choose {} — each written in the interface's language.",
                        builtin.word(req(with, "setting")?)?,
                        builtin.called,
                        builtin.word(req(with, "value")?)?
                    )
                }
            },
            // A `text` is typed into the box under it, and written when the box is left — so the
            // line says to leave it, or the answer stays a draft nothing reads.
            (Domain::Automation, "answer-text") => match arg_str(with, "builtin") {
                None => format!(
                    "In the panel showing what the pressed box holds, under the setting \"{}\", type \"{}\" into its box, then click outside the box so it is written.",
                    req(with, "setting")?,
                    req(with, "value")?
                ),
                Some(key) => {
                    let builtin = builtin_words(key)?;
                    format!(
                        "In the panel showing what the pressed box holds, under {} of {}, type \"{}\" into its box, then click outside the box so it is written.",
                        builtin.word(req(with, "setting")?)?,
                        builtin.called,
                        req(with, "value")?
                    )
                }
            },
            // A `folder` is answered from the machine's picker, opened by the control beside the
            // setting — the pulldown under it offers only the project's own folders, and the folder
            // this step names is not one of them. The control is named by what it opens rather than
            // by its words, which are the interface's and in the run's language. The folder is found
            // by its name at the end of the path, as `pick-folder` finds one: a road knows what it
            // calls a folder and not where the run put it.
            (Domain::Automation, "answer-folder") => format!(
                "In the panel showing what the pressed box holds, under the setting \"{}\", press the control beside it that opens the machine's folder picker, and in the picker choose the folder the road calls \"{}\" — one the project is not bound to. Confirm the setting now names the folder whose path ends in that name.",
                req(with, "setting")?,
                req(with, "dir")?
            ),
            // **Declaring on the panel.** What is declared is an action's or a step's, so the panel
            // is one on the action build screen: the action's input or output, opened with
            // `open-part`, or a pressed step. A spot on an automation declares nothing (it reads what
            // its action declares), so a road declares after going to the action's own screen.
            //
            // The three families are one shape on the screen — a heading whose add opens a row to
            // write a name in, a kind to choose where the family has one, and a press — so the line
            // names the list it is under and what one of them is called, and the rest is the same
            // sentence three times over. What changes one already there is behind the "⋯" at the end
            // of its row, so the other two lines open that first.
            (Domain::Automation, "declare") => {
                let (list, one) = declared_family(req(with, "what")?)?;
                format!(
                    "In the panel open beside the picture, press the add on the heading of {list}, write \"{}\" in the row it opens to declare a new {one}{}, and press the button that adds it.",
                    req(with, "name")?,
                    match arg_str(with, "kind") {
                        Some(kind) => format!(", set what it carries to {}", declared_kind(req(with, "what")?, kind)?),
                        None => String::new(),
                    }
                )
            }
            // The row of one already there. A road names whichever part of it is moving; the parts it
            // leaves out are the ones it is not about, and a line that walked all four every time
            // would have the operator touching controls the road never asked for.
            (Domain::Automation, "redeclare") => {
                let (list, one) = declared_family(req(with, "what")?)?;
                let mut moves: Vec<String> = Vec::new();
                if let Some(to) = arg_str(with, "to") {
                    moves.push(format!("write \"{to}\" in its name box and move off it"));
                }
                if let Some(kind) = arg_str(with, "kind") {
                    moves.push(format!(
                        "set what it carries to {}",
                        declared_kind(req(with, "what")?, kind)?
                    ));
                }
                if let Some(required) = step_mark(with, "required")? {
                    moves.push(match required {
                        true => "tick the box saying the step is refused without it".to_string(),
                        false => "clear the box saying the step is refused without it".to_string(),
                    });
                }
                if let Some(choices) = declared_choices(with)?.as_slice().split_first() {
                    let (first, rest) = choices;
                    let mut all = vec![first.clone()];
                    all.extend_from_slice(rest);
                    moves.push(format!(
                        "write {} into the box under it that takes its choices, one to a line",
                        listed(&all)
                    ));
                }
                if moves.is_empty() {
                    return Err(
                        "`redeclare` changes something — name the new name, what it carries, whether the step is refused without it, or its choices"
                            .to_string(),
                    );
                }
                format!(
                    "In the panel open beside the picture, under {list}, press the \"⋯\" at the end of the {one} \"{}\" to open what changes it, then {}.",
                    req(with, "name")?,
                    listed(&moves)
                )
            }
            (Domain::Automation, "undeclare") => {
                let (list, one) = declared_family(req(with, "what")?)?;
                format!(
                    "In the panel open beside the picture, under {list}, press the \"⋯\" at the end of the {one} \"{}\", then press the button that takes it away.",
                    req(with, "name")?
                )
            }
            // A wire is picked from what fits rather than drawn between two points. Inside an action,
            // an input may be fed from what the action itself takes in (`from_action: true`), which
            // is listed first and named by the action rather than by a step.
            (Domain::Automation, "pick-wire") => match step_mark(with, "from_action")? {
                Some(true) => format!(
                    "In the panel showing what the pressed box holds, under the inputs, set \"{}\" to what the action itself takes in as \"{}\".",
                    req(with, "input")?,
                    req(with, "from")?
                ),
                _ => format!(
                    "In the panel showing what the pressed box holds, under the inputs, set \"{}\" to what comes from \"{}\".",
                    req(with, "input")?,
                    req(with, "from")?
                ),
            },
            // The action's own places, each opened in the panel beside the picture the way a step is.
            (Domain::Automation, "open-part") => format!(
                "On the action build screen, press {} — the panel beside the picture opens on it.",
                match req(with, "part")? {
                    "action" => "the edit button on the row for the action itself",
                    "input" => "the input frame over the picture",
                    "output" => "the output frame under the picture",
                    other => return Err(format!("`part` does not know `{other}` — it is action / input / output")),
                }
            ),
            // What fills one output of the action: picked, like a wire into a step, from what fits —
            // the outputs of the steps that end the action by that way out.
            (Domain::Automation, "fill-output") => format!(
                "In the panel showing the action's output, under {}, set the output \"{}\" to what comes from \"{}\".",
                match arg_str(with, "exit") {
                    None => format!("the way out \"{DONE_EXIT}\""),
                    Some("*") => "its error way out".to_string(),
                    Some(name) => format!("the way out \"{name}\""),
                },
                req(with, "output")?,
                req(with, "from")?
            ),
            // **Saving it as its next version**, pressed on the same head. The head then says the
            // version it saved, and the press is not offered again until something else is written.
            (Domain::Automation, "save") => "On the build screen's head, press the button that saves it. Confirm the head then says which version was saved, and the button cannot be pressed again.".to_string(),
            // **The press that makes a run**, the build screen's. It only opens the run and hands it
            // nothing: work reaches a run as a task filed under one of its roles, so no dialog asks for
            // anything to hand over, and a road naming something to hand over is refused rather than
            // said. A closed workspace is refused at the same press.
            //
            // **Changes not saved make the press ask first**: save and start, or start without saving.
            // A run goes on the version saved last, as `automation start` in the terminal does, so the
            // step answers the second, and a road that means its changes in the run saves them first.
            //
            // **A start that waits** (`waits: true`) is the same press on an automation that waits for a
            // task to take, with none there: the launch opens and no run does, and the screen goes to
            // the launch's pane all the same (`app/src/components/StartAutomation.tsx`).
            (Domain::Automation, "start") => {
                hands_nothing_at_start(with)?;
                match with.get("waits").and_then(|v| v.as_bool()) {
                    Some(true) => "On the build screen's head, press the button that starts a run. If it asks about changes not saved, press the button that starts without saving. There is no task for it to take yet, so no run starts: expect the workspace to come up on a pane standing for the launch rather than nothing happening.".to_string(),
                    _ => "On the build screen's head, press the button that starts a run. If it asks about changes not saved, press the button that starts without saving.".to_string(),
                }
            }
            // **A test run**, pressed on the same head. It asks in a dialog of its own, which says no
            // agent is started and nothing is kept, and asks for no file. What comes back opens beside
            // the picture.
            (Domain::Automation, "test-run") => format!(
                "On the build screen's head, press the button that walks it as a test run. Confirm the dialog that opens says no agent is started and nothing is kept, and asks for no file. {} Confirm a pane opens beside the picture, its head saying no agent is running.",
                test_handing(with)
            ),
            // Moving along the walk, by the pane's own buttons.
            (Domain::Automation, "test-move") => format!(
                "In the test run's pane, press {}.",
                match req(with, "press")? {
                    "next" => "the button going to the next step",
                    "prev" => "the button going back to the step before",
                    other => return Err(format!("`press` does not know `{other}` — it is next / prev")),
                }
            ),
            // Pressing a reason under the head. What it does is the picture's own press: the box it
            // names is picked out and its panel opens, so the step says so and a road reads the panel
            // next the way it would after `pick-box`.
            //
            // A reason whose gap is inside an action opens that action instead, since the box's panel
            // cannot mend it. Its line says so before it is pressed, in the interface's words, and the
            // press lands on the action's build screen standing over the automation's — on the step it
            // names (`opens` the action it sits in), or on nothing for a gap in the action as a whole —
            // one with no step, one still being created, one with a required output of a way out
            // nothing inside hands anything to, or one handing on the task. That last may be
            // named by a step inside, so `opens` names the action there too; left out, the action is
            // the box it names.
            (Domain::Automation, "press-reason") => {
                let reason = req(with, "reason")?;
                let named = req(with, "box")?;
                let press = format!(
                    "On the build screen's head, find the reason listed under it that is {}, naming \"{named}\".",
                    launch_reason(reason)?
                );
                let fix = "Confirm its line says it opens the action to fix it — its words are written in the interface's language — then press it.";
                match (reason, arg_str(with, "opens")) {
                    ("action_empty" | "action_draft" | "unfilled_exit_output", None) | ("hands_on_task_taken", _) => format!(
                        "{press} {fix} Confirm the action build screen for \"{}\" opens over the automation's, with no step picked out on its picture.",
                        arg_str(with, "opens").unwrap_or(named)
                    ),
                    ("open_exit" | "unwired_input" | "task_left_open_at_end", Some(action)) => format!(
                        "{press} {fix} Confirm the action build screen for \"{action}\" opens over the automation's, with the step \"{named}\" picked out on its picture and its panel open beside it."
                    ),
                    (_, Some(_)) => {
                        return Err(format!(
                            "`opens` is the action a step's gap is inside — `{reason}` names no step inside one; it is open_exit, unwired_input, task_left_open_at_end or hands_on_task_taken"
                        ))
                    }
                    (_, None) => format!(
                        "{press} Press it. Confirm the box \"{named}\" is picked out on the picture and its panel opens beside it."
                    ),
                }
            }
            // Going back from the action standing over its automation, by the button on its head
            // named after the automation.
            (Domain::Automation, "action-back") => "On the action build screen standing over the automation's, press the button going back to the automation, named after it. Confirm the automation's build screen is in front again.".to_string(),
            // Taking away the pane a run is drawn in, which is its launch's. It is always
            // asked about, and a launch not ended yet stops with it: the question says so, and its yes
            // is the stop's.
            (Domain::Automation, "close-run-pane") => {
                "In the workspace, press the control that takes away the pane this run is drawn in. Confirm a question comes up before the pane goes — where the launch is still going, it says the run stops with the pane — and answer it to take the pane away."
                    .to_string()
            }
            // The header's own link (`app/src/shell/LaunchHead.tsx`), whichever seat is in front: no
            // row of any one run is drawn under it.
            (Domain::Automation, "see-history") => {
                "In the workspace, on the header of the pane this run is drawn in, press \"See the history\". Confirm the ledger comes forward on the automations' history tab."
                    .to_string()
            }
            // **What a step of a run types.** The command is written out because it is the whole of
            // the step: which step is being answered comes off the environment the window opened that
            // terminal with, so the same words typed in any other pane are refused.
            // It carries `--actor ai` as the step's own text does: the verb uses the facet, and nothing
            // hands the stand-in one. The `done-…` ops below type it for the same reason.
            //
            // The output is typed as its id, which the step's text lists beside its name — so the id
            // is left as a gap, the store issuing the number, so a road can name the output but never
            // the characters the command takes.
            (Domain::Automation, "out-in-pane") => format!(
                "In the pane this run is drawn in, {TO_ITS_TERMINAL}, type `amenbo automation step-out \"<id>={}\" --actor ai` and run it, putting where the command says `<id>` the id the step's text lists in front of the output \"{}\". Confirm the line comes back saying it was handed on.",
                req(with, "value")?,
                req(with, "name")?
            ),
            // A way out the step does not declare is turned away before anything is written. What the
            // line says is spelled out because it is what the agent finishes again from: the ways out
            // the step does declare, as they are typed, the error one among them — and the step still
            // running, which the pane is read for afterwards.
            // The way out is typed as an id here, since what is refused is an id the step does not
            // carry — a road names one no row can have.
            (Domain::Automation, "done-in-pane") if with.contains_key("refused") => format!(
                "In the pane this run is drawn in, {TO_ITS_TERMINAL}, type `amenbo automation step-done --report \"{}\" --exit {} --actor ai` and run it. Confirm the line that comes back says the step does not declare that way out, that nothing was recorded and the step is still running, and that it lists the ways out the step does declare as they are typed — each as `--exit` and its id, the error one among them.",
                req(with, "report")?,
                req(with, "exit")?
            ),
            // A report is owed whichever way out is taken, and the way out left unsaid is the done one
            // — which is the shape of the command and not a default this writes in. A way out is
            // typed by its id, which the store issues, so the road names the way out
            // and the step's own text in the pane is where its id is read — the gap `out-in-pane`
            // leaves for an output's id, for the same reason.
            (Domain::Automation, "done-in-pane") => {
                let report = req(with, "report")?;
                match arg_str(with, "exit") {
                    Some(exit) => format!(
                        "In the pane this run is drawn in, {TO_ITS_TERMINAL}, type `amenbo automation step-done --report \"{report}\" --exit <id> --actor ai` and run it, putting the id the step's text in that pane lists for the way out \"{exit}\" where the command says `<id>`. Confirm the line comes back saying the step is done."
                    ),
                    None => format!(
                        "In the pane this run is drawn in, {TO_ITS_TERMINAL}, type `amenbo automation step-done --report \"{report}\" --actor ai` and run it, and confirm the line comes back saying the step is done."
                    ),
                }
            }
            // The report made without the run's pane. The step's number is not on any screen — the
            // window hands it to the step's terminal and nowhere else — so it is read off the run's
            // own account, and the run's number off its row, the one place it is drawn outside the
            // run's pane. A start stands that pane up in its project, so the road goes to another
            // project before this, and the pane is not on screen while the report is made.
            //
            // It leaves by the done way out alone: any other is typed by its id, and the step's
            // own text — the one place the ids are listed — is in the pane this road keeps off screen.
            //
            // Both lines carry `--actor human`: the shell that is up may sit in another project than
            // the run's, and the AI's facet reaches only the project its folder is tied to.
            (Domain::Automation, "done-outside-pane") => {
                if arg_str(with, "exit").is_some() {
                    return Err(
                        "`done-outside-pane` leaves by the done way out alone — another is typed by its id, and the step's text that lists the ids is in the pane this op keeps off screen"
                            .to_string(),
                    );
                }
                format!(
                    "Without going back to the pane this run is drawn in, read the run's number off its row on the running tab of the automations the sidebar opens. Then, in the plain shell of the pane that is up in the workspace, type `amenbo automation run-show <run> --json --actor human`, putting that number where the command says `<run>`, and take the `id` under `step` in the last entry of `steps` — the step still running. Type `AMENBO_AUTOMATION_STEP=<step> amenbo automation step-done --report \"{}\" --actor human` with that id where the command says `<step>`, run it, and confirm the line comes back saying the step is done.",
                    req(with, "report")?
                )
            }
            // The mark the press sets, typed. The run's number is read where `done-outside-pane` reads
            // it, and the line that comes back is what says it took. It carries `--actor ai`: the verb
            // uses the facet, and the one who types it here is the AI walking the scenario.
            (Domain::Automation, "acknowledge-in-shell") => {
                "Read the run's number off its row on the running tab of the automations the sidebar opens. Then, in the plain shell of the pane that is up in the workspace, type `amenbo automation acknowledge <run> --actor ai`, putting that number where the command says `<run>`, run it, and confirm the line comes back saying the run has been seen."
                    .to_string()
            }
            // The program ending itself, in the run's own pane. The stand-in carries out the line it
            // is given, so `exit` ends it the way an agent that gives up ends: by its own doing.
            (Domain::Automation, "quit-in-pane") => format!(
                "In the pane this run is drawn in, {TO_ITS_TERMINAL}, type `exit` and run it. Confirm the program in that pane has ended and takes no more lines."
            ),
            (Domain::Automation, "press-run") => {
                let press = req(with, "press")?;
                match arg_str(with, "on").unwrap_or("row") {
                    "row" => format!("On the running tab, on the row for this run, {}.", run_press(press)?),
                    // The pane is its launch's, so what is pressed there is the launch's header, or the
                    // seat and the way back that turn its body.
                    "pane" => format!("In the workspace, in the pane this run is drawn in, {}.", launch_press(press)?),
                    other => return Err(format!("`on` does not know `{other}` — it is row / pane")),
                }
            }
            // One role of the launch, changed from the menu its desk's "⋯" opens
            // (`app/src/shell/RunPicture.tsx`, `DeskMenu`). The stepper only moves the box; the launch takes
            // the number only on "Apply" beside it. The menu stays open under the presses, so it
            // is closed by hand after it; the item that stops or resumes the role closes it.
            (Domain::Automation, "launch-headcount-set") => {
                if with.contains_key("refused") {
                    return Err("the menu's stepper stops its presses at 1 and 10 and refuses a typed 0 or 11 in its box, so the screen sends no refusal to walk — a headcount turned away is the terminal's".to_string());
                }
                let n = count(with, "headcount")?;
                if !(1..=10).contains(&n) {
                    return Err(format!("`headcount: {n}` is past the stepper, which stops its presses at 1 and 10 and refuses a typed one past them"));
                }
                format!(
                    "{}. In the menu, under \"Headcount for this run\", press \"More\" or \"Fewer\" until the number between them reads {n}, then press \"Apply\" beside it and wait until it reads \"Apply\" again rather than \"Applying…\" and no line \"… once applied\" stands under it. Confirm \"Default: …\" beside it has not changed, then press Esc to close the menu.",
                    desk_menu(req(with, "role")?)
                )
            }
            (Domain::Automation, "launch-headcount-reset") => format!(
                "{}. In the menu, press \"Back to the default headcount\", the button under the stepper. Confirm the stepper now reads the number \"Default: …\" says and the button is gone, then press Esc to close the menu.",
                desk_menu(req(with, "role")?)
            ),
            // While the launch is paused as a whole, the item is shut and says why, rather than being
            // pressed and turned away. The whole pause is shown on the launch's header and its seats,
            // not on the desk, so no tag is asked of the desk here.
            (Domain::Automation, op @ ("launch-role-hold" | "launch-role-release")) if with.contains_key("refused") => format!(
                "{}. In the menu, find the item \"{}\" shut, saying \"Not available while the whole run is paused.\" under it. Press Esc to close the menu without pressing anything.",
                desk_menu(req(with, "role")?),
                if op == "launch-role-hold" { "Stop after the task" } else { "Resume" }
            ),
            (Domain::Automation, "launch-role-hold") => format!(
                "{}. In the menu, press \"Stop after the task\", the item saying tasks in progress run to the end and no new task is taken. Confirm the menu closes.",
                desk_menu(req(with, "role")?)
            ),
            (Domain::Automation, "launch-role-release") => format!(
                "{}. In the menu, press \"Resume\", the item saying the stopped seats start taking tasks waiting to be started again. Confirm the menu closes.",
                desk_menu(req(with, "role")?)
            ),
            // The press beside a row of the list the sidebar opens — beside it, not inside it, so it
            // starts the run rather than opening the automation. The start then takes the workspace to
            // the run's project, where its pane stands.
            (Domain::Automation, "start-from-list") => {
                hands_nothing_at_start(with)?;
                format!(
                    "On the automations tab the sidebar opened, press the button beside the row for \"{}\" that starts it.",
                    self.target_label(with)
                )
            }
            // The row itself opens the automation here, in its own project, whichever the pulldown has
            // picked — the screen does not move to the project.
            (Domain::Automation, "every-open") => format!(
                "On the automations tab the sidebar opened, press the row for \"{}\", which names the project \"{}\". Confirm the build screen for it opens on this screen in place of the list, with the automations smart view still the one selected in the sidebar.",
                self.target_label(with),
                self.key_label(with, "project")
            ),
            // The pulldown over the tabs. A project is named by the road's binding; no project is the
            // pulldown's first line, which is the interface's own wording and so is said by what it does.
            (Domain::Automation, "narrow") => match with.contains_key("project") {
                true => format!(
                    "On the automations screen, in the pulldown over its tabs, choose the project \"{}\". The list under the tabs narrows to that project's.",
                    self.key_label(with, "project")
                ),
                false => "On the automations screen, in the pulldown over its tabs, choose its first line — the one that takes in every project. The list under the tabs is every project's again."
                    .to_string(),
            },
            // A band of the runs going on the open build screen's definition. Its press is the running
            // tab's row's own, so it goes where that row goes: the pane the run is drawn in.
            (Domain::Automation, "held-go") => {
                "On the build screen, in the band over the picture that says this run is using it, press the button that opens its pane. Confirm the workspace comes forward on the pane the run is drawn in.".to_string()
            }
            _ => return Err(unmapped(domain, op)),
        })
    }

    fn assert(&self, domain: Domain, op: &str, with: &Args) -> Result<String, String> {
        Ok(match (domain, op) {
            // The line that stands between a reader and their own file being written over. It is a
            // sentence the panel draws rather than a question it asks — the press is the same one
            // — so what is read here is that it is there at all.
            (Domain::Store, "skin-replaces") => match present(with) {
                true => "With the judgement of the file on the screen, confirm it says taking this one in puts it in place of the skin already held under that name, and that it names the version of each.".to_string(),
                false => "With the judgement of the file on the screen, confirm it says nothing about replacing anything: no skin is held under this one's name.".to_string(),
            },
            // What a skin's materials come to on screen. Each of the three is a picture, so each is
            // an eye's — and each is written as a comparison with what this build draws rather than
            // as a description of the material, since the line is rendered from the YAML alone and
            // the YAML does not hold the file.
            //
            // A background is laid per place, and a skin carries only the places it wrote. So the
            // step names them under `on` and the line is built from that — a line naming all four
            // would send an operator hunting a picture the fixture never packed.
            (Domain::Store, "skin-material") => match (req(with, "material")?, present(with)) {
                ("background", there) => {
                    let (places, several) = surfaces(with)?;
                    match there {
                        true => format!(
                            "Confirm {places} {} drawn over a picture of the skin's own rather than over flat colour.",
                            if several { "are" } else { "is" }
                        ),
                        false => format!(
                            "Confirm {places} {} drawn in flat colour, with no picture standing behind {}.",
                            if several { "are" } else { "is" },
                            if several { "them" } else { "it" }
                        ),
                    }
                }
                ("icons", there) => {
                    let mark = match with.get("name").and_then(|v| v.as_str()) {
                        Some(name) => format!("the mark Amenbo draws as \"{name}\""),
                        None => "the marks Amenbo draws".to_string(),
                    };
                    match there {
                        true => format!("Confirm {mark} is the skin's own drawing rather than the one this build ships."),
                        false => format!("Confirm {mark} is the one this build ships, with no drawing of a skin's standing in its place."),
                    }
                }
                ("font", true) => "Confirm the text on screen is set in the face the skin carries rather than in the one this build draws with.".to_string(),
                ("font", false) => "Confirm the text on screen is set in the face this build draws with, and in no face a skin brought.".to_string(),
                (other, _) => return Err(format!(
                    "`skin-material` looks at `background`, `icons` or `font`; `{other}` is none of the three a skin carries"
                )),
            },
            // What a facet's slot draws. Both sides are a picture and neither is an absence: with an
            // image registered the slot holds it, and with none it holds the pattern Amenbo draws from
            // the face's own name. So the line names what an eye should find rather than asking for one
            // of them to be missing — a slot nobody can describe is a step nobody can close.
            (Domain::Store, "avatar") => match present(with) {
                true => format!(
                    "Confirm the slot for the {} face, in the row of avatars in Amenbo's own settings, draws the image registered for it.",
                    facet_face(with)?
                ),
                false => format!(
                    "Confirm the slot for the {} face, in the row of avatars in Amenbo's own settings, draws no image of its own: what stands in it is the pattern Amenbo draws for a face that has none.",
                    facet_face(with)?
                ),
            },
            // The one assert on this road nobody is asked to look at. How many images the store kept
            // is drawn on no screen, so the step is closed by reading the store after the shot
            // (`reads_the_store`) — and the line still says what is being asked, so an operator
            // reading the checklist knows why a step they do nothing for is standing in it.
            (Domain::Store, "blobs") => {
                let n = count(with, "count")?;
                format!(
                    "Nothing to do at the screen — this step is closed by reading the store, which is asked to be holding {n} blob {}.",
                    if n == 1 { "file" } else { "files" }
                )
            }
            // A nudge came up by itself, or has gone. Nothing is pressed here and nothing is opened —
            // what is under test is that the offer arrives unasked, on a device that has been used
            // enough for it, so the line is the screen as the app left it.
            // What the question standing there says about the panes it is about to take. Read on the
            // screen the step above left up, which is why nothing was pressed there.
            (Domain::Store, "quit-names") => match present(with) {
                true => format!(
                    "Read the question that is up and confirm it names **{}** — the provider whose panes will not be in their conversation again after this. The rest of the sentence is the interface's own; what is being read is that this name is in it.",
                    req(with, "agent")?
                ),
                false => format!(
                    "Read the question that is up and confirm **{}** is nowhere in it. Every pane it is about comes back into its conversation at the next start, so there is no provider for the sentence to single out.",
                    req(with, "agent")?
                ),
            },
            (Domain::Store, "nudge") => match present(with) {
                true => format!(
                    "Confirm the offer that came up by itself asks \"{}\" — nothing was pressed to bring it up.",
                    req(with, "shows")?
                ),
                false => format!(
                    "Confirm the offer is off the screen: \"{}\" is nowhere on it.",
                    req(with, "shows")?
                ),
            },
            // The band saying where the plugins went. It came up by itself on a device the handover
            // ran on, and there is only one of it, so nothing names it but its place across the app.
            //
            // The plugin names are the one thing on it the line may quote: those are the plugins' own
            // names and read the same in every language, where the sentences around them are the
            // interface's own and belong to whatever the machine is set to.
            (Domain::Store, "handover") => {
                let naming = match with.get("names").and_then(|v| v.as_str()) {
                    Some(names) => format!(" — and that it names the plugins this device had: \"{names}\""),
                    None => String::new(),
                };
                match present(with) {
                    true => format!(
                        "Confirm the band saying the plugins are part of Amenbo now is standing across the app — it came up by itself, with nothing pressed to bring it up{naming}."
                    ),
                    false => {
                        "Confirm no band about the plugins is anywhere on the screen.".to_string()
                    }
                }
            }
            // The bar above the app. Nothing is pulled down for it: the reading is taken off the
            // app's own menu tree, which carries the items of a menu nobody has opened, and the shot
            // beside it is the screen the operator was standing at.
            //
            // **The word is the interface's own, which is the whole of what is being read.** A road
            // reaches this only after it has said which language the interface is in, so the word is
            // one the road is entitled to name — and the line says the menu it hangs under, since the
            // same word under another heading would answer a question nobody asked.
            (Domain::Store, "menu-reads") => {
                let under = match with.get("menu").and_then(|v| v.as_str()) {
                    Some(menu) => format!(" — it hangs under \"{menu}\""),
                    None => String::new(),
                };
                match present(with) {
                    true => format!(
                        "Confirm the app's menu bar carries \"{}\"{under}.",
                        req(with, "shows")?
                    ),
                    false => format!(
                        "Confirm \"{}\" is nowhere on the app's menu bar{under}.",
                        req(with, "shows")?
                    ),
                }
            }
            (Domain::Task, "listed") => format!(
                "Confirm the task \"{}\" is {} the listing filtered by `{}`.{}",
                self.target_label(with),
                if present(with) { "present in" } else { "absent from" },
                req(with, "filter")?,
                self.struck_note(with)
            ),
            (Domain::Task, "narrowed") => format!(
                "Confirm the card \"{}\" is {} the board the narrowing left.{}",
                self.target_label(with),
                if present(with) { "still on" } else { "gone from" },
                self.struck_note(with)
            ),
            // Read on the board with nothing opened, which is the whole claim: the classification is
            // legible where the work is. The axis is named as well as the value, since what is under
            // test on the absent side is the axis being left off — a card that simply carries no value
            // on it would satisfy the words and not the question.
            (Domain::Task, "carded") => match present(with) {
                true => format!(
                    "Confirm the card \"{}\" carries \"{}\" on it — its value on the axis `{}` — with nothing opened.",
                    self.target_label(with),
                    req(with, "value")?,
                    req(with, "dimension")?
                ),
                false => format!(
                    "Confirm the card \"{}\" carries nothing from the axis `{}`: \"{}\" is nowhere on the board.",
                    self.target_label(with),
                    req(with, "dimension")?,
                    req(with, "value")?
                ),
            },
            // The fold, read for both of the things it does. Neither half is a reading's to close, so the
            // line says out loud what an eye on the shot is looking for.
            (Domain::Task, "filters-folded") => format!(
                "Confirm the values are off the screen — the tasks have their room back — and that the control they folded into says {} axes are narrowing.",
                with.get("axes")
                    .map(show)
                    .ok_or_else(|| "arg `axes` must say how many axes are narrowing".to_string())?
            ),
            (Domain::Decision, "filters-folded") => format!(
                "Confirm the values are off the screen — the decisions have their room back — and that the control they folded into says {} axes are narrowing.",
                with.get("axes")
                    .map(show)
                    .ok_or_else(|| "arg `axes` must say how many axes are narrowing".to_string())?
            ),
            // The row the narrowing left, on the decisions tab. It names no narrowing of its own for the
            // reason the board's twin does not: the move in front of it is what did the narrowing, and
            // saying it twice is what would let the two disagree.
            (Domain::Decision, "narrowed") => format!(
                "On the list the narrowing left, confirm the decision \"{}\" is {} the rows.",
                self.target_label(with),
                if present(with) { "among" } else { "not among" }
            ),
            // Which record the press opened. Both halves name the phrase rather than the record's title:
            // whatever row led here is carrying the title too — a hit, or the question the workspace
            // puts — so a line read on it would pass over a press that opened nothing, and over one that
            // opened the wrong record just as quietly.
            (Domain::Task, "opened") => match present(with) {
                true => format!(
                    "Confirm the record \"{}\" is the one standing open in the pane, showing \"{}\" — words the row that led here does not carry.",
                    self.target_label(with),
                    req(with, "shows")?
                ),
                false => format!(
                    "Confirm the record standing open is not \"{}\": \"{}\", which only that record's own face carries, is nowhere on the screen.",
                    self.target_label(with),
                    req(with, "shows")?
                ),
            },
            // The asking is inside the confirming, the way `listed`'s filter is: the cross-cutting search
            // answers one question per question put to it, so there is no standing screen for a separate
            // move to arrive at — the words, the narrowing and the reading are one thing a reader does.
            (Domain::Task, "found") | (Domain::Decision, "found") => {
                let side = match domain {
                    Domain::Task => "task",
                    _ => "decision",
                };
                let mut line = format!("Ask the cross-cutting search for {}", self.typed(with)?);
                if let Some(kind) = arg_str(with, "kind") {
                    line.push_str(&format!(", narrowed to {kind}"));
                }
                // The other knob, said separately because it is the other axis: the screen carries one
                // for which record and one for which of its faces, and either can be set without giving
                // up the other. A step naming both is asking for the pairing.
                if let Some(face) = arg_str(with, "only_face") {
                    line.push_str(&format!(", narrowed to what is written on a {face}"));
                }
                if let Some(filter) = arg_str(with, "filter") {
                    line.push_str(&format!(", narrowed by `{filter}`"));
                }
                // The scope, and the one narrowing on this screen that is chosen rather than written.
                // It is said as a pull-down because that is the move: a step that read like the box
                // beside it would have the operator typing a project into the grammar the project is
                // deliberately kept out of.
                if let Some(project) = with.get("project").and_then(|v| v.as_str()) {
                    let name = self.labels.get(project).cloned().unwrap_or_else(|| format!("<{project}>"));
                    line.push_str(&format!(", scoped to the project \"{name}\" in the pull-down"));
                }
                line.push_str(&format!(
                    ", and confirm the {side} \"{}\" is {} the hits",
                    self.target_label(with),
                    if present(with) { "among" } else { "not among" }
                ));
                if let Some(face) = arg_str(with, "face") {
                    line.push_str(&format!(", on its {face}"));
                }
                // Where in the answer it stands. The eye's, for the reason every other ordering here is:
                // a reading says which words are on the shot and never which line they were on.
                if first(with) {
                    line.push_str(", and that its row is the first of the answer, ahead of whatever the words matched");
                }
                // What the row says about the record it points at, which the eye closing the shot reads
                // off the same line as the ref.
                if let Some(standing) = arg_str(with, "standing") {
                    line.push_str(&format!(", and that the row says it stands at {standing}"));
                }
                // Which of the four places the row calls it. The words are the interface's own, so this
                // is the eye's to close and never the reading's: a match on them would hold the gate to
                // whichever language the run happened to be set up in.
                if let Some(landed) = arg_str(with, "landed_on") {
                    line.push_str(&format!(", and that the row calls the place {}", place(landed)?));
                }
                // Where the words landed inside the excerpt. The eye's for a reason of its own: what is
                // under test is paint, and a reading gives back characters with nothing on them.
                if let Some(marked) = arg_str(with, "marked") {
                    line.push_str(&format!(", with \"{marked}\" marked inside its excerpt"));
                }
                line.push('.');
                line
            }
            // The same box, asked whether it can be used at all. The line stands the screen up itself, as
            // `found` does: what puts the box in this state is a side left unchosen, so a step that only
            // said "confirm" would be read against whichever side the step before it had picked. What it
            // names in the box is the words standing in place of an example, since a box shut and a box
            // merely empty look alike until those are read.
            (Domain::Task, "narrowing-shut") => {
                "On the cross-cutting search, leave the side unchosen — the chips back on the arm that \
                 narrows nothing — and confirm the box that narrows by a side's own grammar is standing \
                 there and cannot be typed into, holding in place of an example the words that say to \
                 choose a side first."
                    .to_string()
            }
            // The absence, said as an absence. A field written as `null` is read on this face by there
            // being nothing in its place, so the line asks for that rather than for the word — an
            // operator sent looking for "null" on the pane would find it nowhere and have nothing to
            // answer with. What a build gets wrong here is the second half: a field that empties into a
            // value of its own reads as a day somebody set.
            (Domain::Task, "field") if matches!(with.get("equals"), Some(v) if v.is_null()) => {
                format!(
                    "Confirm the task \"{}\" shows no {} — the pane says it has none, and draws nothing of its own in its place.",
                    self.target_label(with),
                    req(with, "field")?
                )
            }
            // A value opened again after the reserve is not a field the pane lists under that name: it is
            // told on the card, by the bell that says the premises moved, and on the detail pane, in the
            // field for what changed since the reserve — each value with its category in brackets after it.
            // So the line sends a reader to both, and names the half of the pair the step reads.
            (Domain::Task, "field") if reopened_value_part(req(with, "field")?).is_some() => {
                let equals = show(with.get("equals").ok_or("assert `field` needs `equals`")?);
                let named = match reopened_value_part(req(with, "field")?) {
                    Some("axis") => format!("a value opened again whose category, in the brackets after it, is {equals}"),
                    _ => format!("{equals} as a value opened again"),
                };
                format!(
                    "Confirm the card \"{0}\" carries the bell saying its premises moved since it was taken, then open the task \"{0}\" and confirm the field for what changed since it was reserved names {named}.",
                    self.target_label(with)
                )
            }
            (Domain::Task, "field") => format!(
                "Confirm the task \"{}\" shows {} = {}.",
                self.target_label(with),
                req(with, "field")?,
                show(with.get("equals").ok_or("assert `field` needs `equals`")?)
            ),
            // What a task's face offers to press. Both halves name the control by what it does, since
            // the labels are the interface's own words: the operator is looking for a control, not for
            // a phrase, which is why nothing of this is passed to a reading.
            (Domain::Task, "offers") => {
                let (there, gone) = task_control(req(with, "control")?)?;
                format!(
                    "{}, and confirm {}.",
                    task_face(req(with, "where")?, &self.target_label(with))?,
                    if present(with) { there } else { gone }
                )
            }
            // A task's own timeline, on the face the task opens in. The line is looked for by the
            // words a road wrote rather than whole: what stands around them on the row is the
            // interface's — who said it, when — and is drawn in whatever language the run is in, so a
            // step holding the whole line would be held to that language too.
            //
            // It is the screen's assert and not the store's: the words are drawn, and a build asked
            // for its own records instead would be checked against itself.
            (Domain::Task, "commented") => match present(with) {
                true => format!(
                    "Open the task \"{}\" and confirm its timeline carries a line saying \"{}\".",
                    self.target_label(with),
                    req(with, "text")?
                ),
                false => format!(
                    "Open the task \"{}\" and confirm nothing on its timeline says \"{}\".",
                    self.target_label(with),
                    req(with, "text")?
                ),
            },
            // The task's entries on the one view that runs everything that has happened. The stream is
            // not scoped to a task on this side — the view is the whole history, across projects — so
            // what is read is a row naming that task, on the narrowing the road asked for.
            //
            // The narrowing is said by what it leaves rather than by the word on the chip, for
            // `view_row`'s reason: the labels are the interface's own.
            (Domain::Task, "activity") => format!(
                "On the smart view that runs everything that has happened{}, confirm it carries {} for the task \"{}\"{}.",
                match arg_str(with, "kind") {
                    Some(kind) => format!(", narrowed by {}", activity_kind(kind)?),
                    None => String::new(),
                },
                if present(with) { "a row" } else { "no row" },
                self.target_label(with),
                match arg_str(with, "text") {
                    Some(text) => format!(" saying \"{text}\""),
                    None => String::new(),
                }
            ),
            // The same reading on the record the other side of the store keeps. A `Review` like the
            // task's own, and for the same reason once more: what a decision's pane says of its state is
            // a word of the interface's, so an eye closes it. It is also the one thing a road can say
            // about a proposal after asking about it: that asking did not settle it.
            (Domain::Decision, "field") => format!(
                "Confirm the decision \"{}\" shows {} = {}.",
                self.target_label(with),
                req(with, "field")?,
                show(with.get("equals").ok_or("assert `field` needs `equals`")?)
            ),
            // What that pane offers to press, which is decided by whether the writing is finished. The
            // control is named by what it does rather than by its label, for `task_control`'s reason:
            // the words on it are the interface's own and are drawn in whatever language the run is in,
            // and what the operator is sent to find is a button.
            (Domain::Decision, "offers") => {
                let (there, gone) = decision_control(req(with, "control")?)?;
                format!(
                    "Open the decision \"{}\" on its own pane, and confirm {}.",
                    self.target_label(with),
                    if present(with) { there } else { gone }
                )
            }
            // The decision's row on the one view that runs everything that has happened. The view is
            // named inside the confirming, the way `found` names the search it asks: there is no
            // standing screen a separate move could arrive at, and what the row says is the whole of
            // what this reads. The event is said in words rather than by its key, because the row is
            // drawn in whatever language the run is in and an operator matching a key would be matching
            // something the screen never puts up.
            (Domain::Decision, "activity") => format!(
                "On the smart view that runs everything that has happened, confirm it carries {} saying the decision \"{}\" {}.",
                if present(with) { "a row" } else { "no row" },
                self.target_label(with),
                decision_event(req(with, "event")?)?
            ),
            // Which session the record says it was made in. Both halves read the pane's **name** rather
            // than the heading over it: the heading is a word of the interface's and is drawn in
            // whatever language the run is in, while the name is the road's own and is on that row and
            // nowhere else on the face.
            (Domain::Decision, "made-in") => match present(with) {
                true => format!(
                    "Open the decision \"{}\" and confirm the row saying which session made it carries \"{}\".",
                    self.target_label(with),
                    req(with, "shows")?
                ),
                false => format!(
                    "Open the decision \"{}\" and confirm no session is named: \"{}\" is nowhere on its face, and neither is a row offering a way back into one.",
                    self.target_label(with),
                    req(with, "shows")?
                ),
            },
            // Whether a side is offered the category at all, read where the offer actually stands: the
            // control a record's own pane keeps per category. The manager lists a narrowed category
            // like any other — being defined is not being offered — so the manager is the one screen
            // this cannot be read on, and the road names the record whose pane is opened instead.
            (Domain::Dimension, "listed") => {
                let dimension = req(with, "dimension")?;
                let noun = self.target_noun(with);
                let label = self.target_label(with);
                // A `value` narrows the reading from the control to what is inside it: whether the
                // record can be newly filed under that value. The answers are in a list that has to be
                // opened, except the one the record already carries — that one is drawn as the field's
                // answer, which is the half of the claim a closed value is about.
                match (arg_str(with, "value"), present(with)) {
                    (Some(value), true) => format!(
                        "Open the {noun} \"{label}\", open the control its pane keeps for the category \"{dimension}\", and confirm \"{value}\" is among the answers it offers. A value the record already carries stands there as the field's own answer, whether or not it is one the record could newly be filed under."
                    ),
                    (Some(value), false) => format!(
                        "Open the {noun} \"{label}\", open the control its pane keeps for the category \"{dimension}\", and confirm \"{value}\" is not among the answers it offers. The value is still on the category — the classification panel draws it — it is simply not one this record can be newly filed under."
                    ),
                    (None, true) => format!(
                        "Open the {noun} \"{label}\" and confirm its pane keeps a control for the category \"{dimension}\"."
                    ),
                    (None, false) => format!(
                        "Open the {noun} \"{label}\" and confirm its pane keeps no control for the category \"{dimension}\" — the category is still in the manager, it is simply not offered here."
                    ),
                }
            }
            // Whether a value is closed, read on the one face that draws a closed value at all. The
            // panel says it three ways over — the value is behind the fold rather than among what the
            // category offers, its row is drawn struck through, and the button on it offers the way
            // back rather than the way out — and none of the three is a word on a shot: the fold's
            // count is a number, the marking is a style and the button's label is the interface's own,
            // so an eye closes this one.
            (Domain::Dimension, "closed") => {
                let dimension = req(with, "dimension")?;
                let value = req(with, "value")?;
                match closed_equals(with) {
                    true => format!(
                        "Above the board, open the way into managing the project's categories and confirm the value \"{value}\" under \"{dimension}\" is not among the values \"{dimension}\" lists, a button under them counting it instead; press that button and confirm the row it brings out is drawn as retired — struck through, with the button on its row now offering to open it again rather than to close it."
                    ),
                    false => format!(
                        "Above the board, open the way into managing the project's categories and confirm the value \"{value}\" under \"{dimension}\" stands among the values it lists, drawn like the category's others — not struck through, with the button on its row offering to close it."
                    ),
                }
            }
            // Where that press lands. An eye closes it: the axis is marked by a frame round its row, and
            // the panel standing open at all is the half a shot would show either way.
            (Domain::Dimension, "focused") => format!(
                "Confirm the panel managing the project's categories is open, scrolled so the category \"{}\" is in view, with its row marked by a frame the other categories do not carry.",
                req(with, "dimension")?
            ),
            // The same reading, one level up: a field a project keeps for itself, read off the face it
            // keeps it on. It is a `Review` like the task's own — what stands on that face is a
            // pull-down, and which of four is standing in it is a thing an eye settles and OCR does not.
            // What that same face draws for the project itself. Both sides are a picture and neither is
            // an absence: with an image registered the square holds it, and with none it holds the
            // project's colour with the first letter of its name on it. So the line names what an eye
            // should find rather than asking for one of them to be missing — a square nobody can
            // describe is a step nobody can close.
            (Domain::Project, "icon") => match present(with) {
                true => format!(
                    "Confirm the settings the project \"{}\" keeps for itself draw the image registered for it, in the square beside the button that chooses one.",
                    self.target_label(with)
                ),
                false => format!(
                    "Confirm the settings the project \"{}\" keeps for itself draw no image for it: the square beside the button that chooses one holds the project's colour with the first letter of its name on it.",
                    self.target_label(with)
                ),
            },
            (Domain::Project, "field") => format!(
                "Confirm the project \"{}\" shows {} = {}.",
                self.target_label(with),
                req(with, "field")?,
                show(with.get("equals").ok_or("assert `field` needs `equals`")?)
            ),
            // The warning a smart view's row carries, read with nothing opened — which is the claim:
            // the reader is told before they go looking. The colour is named beside the step because
            // the colour is what an eye actually finds on the shot, and unlike a label it says the
            // same thing in every language.
            (Domain::Task, "view-warns") => {
                let view = view_row(req(with, "view")?)?;
                let step = warn_step(req(with, "step")?)?;
                match count(with, "count")? {
                    0 => format!(
                        "With nothing opened, confirm the sidebar row for {view} carries no badge on {step}: nothing stands on that step, so nothing is drawn for it."
                    ),
                    n => format!(
                        "With nothing opened, confirm the sidebar row for {view} carries the badge {n} on {step}."
                    ),
                }
            }
            // Which width the column is standing at. The marks are named as well as the words,
            // because the reading is that folding took the one and not the other: a column that had
            // dropped its marks with its names would be a column of empty rows, and an eye told only
            // to look for the absence of words would pass it.
            (Domain::Task, "sidebar-drawn") => format!(
                "Confirm the column down the left of the ledger is standing {}",
                sidebar_width(with)?.drawn,
            ),
            // And what the press landed on. The view is named again rather than left to the step
            // before it: a shot of the wrong listing and a shot of the right one both hold rows, and
            // the line has to say which listing the eye is standing in front of.
            // Which row the sidebar has selected. The selection is drawn as a colour behind the row,
            // so this is an eye's: a reading gives back the words, and every row's words are on the
            // shot whichever is selected.
            (Domain::Task, "view-selected") => format!(
                "In the sidebar, confirm {} is the row selected, and no project's row is.",
                view_row(req(with, "view")?)?
            ),
            (Domain::Task, "view-lists") => format!(
                "Confirm the task \"{}\" is {} the rows of the listing opened from {}.{}",
                self.target_label(with),
                if present(with) { "among" } else { "nowhere among" },
                view_row(req(with, "view")?)?,
                self.struck_note(with)
            ),
            (Domain::Folder, "none-linked") => format!(
                "Confirm this project's board warns that it has no folder linked, with the one move that ends it — linking a folder — offered in the warning, and the board's own cards still standing under it: \"{}\" is nowhere on the screen.",
                req(with, "absent")?
            ),
            (Domain::Folder, "first-loop") => format!(
                "Confirm the first loop is offered here: one move opens the workspace already inside the linked folder, and under it the loop says the tasks will appear on the board. Then open the way out to your own terminal, folded beside that move, and confirm the request it hands over names \"{}\".",
                req(with, "hands_over")?
            ),
            (Domain::Folder, "first-loop-order") => format!(
                "Confirm the screen is arranged in this order: {}.",
                req(with, "order")?
            ),
            (Domain::Folder, "ways-in") => format!(
                "Confirm the screen offers two ways in — raise a project, and open one this device already holds — and that each is carried out here: \"{}\" is nowhere on the screen.",
                req(with, "absent")?
            ),
            (Domain::Folder, "open-existing") => format!(
                "Confirm the open card asks which project to link the folder to — with \"{}\", one of the projects on this device, chosen in it.",
                req(with, "project")?
            ),
            // What the terminal road meets as a refusal, the screen meets as a row. There is no
            // command to turn away here — the interface holds the store open the whole time — so the
            // line the two roads share is the folder being named as another store's, and the row
            // saying it is what stands in for the refusal. The half worth spelling out is the badge:
            // a row that went on calling itself ready to be worked in would be saying the opposite of
            // what happens to anyone who walks in there.
            (Domain::Folder, "claimed") => format!(
                "Confirm the linked-folder list carries the folder the road calls \"{}\" as another store's — it names \"{}\" as the store the folder belongs to, and does not call the folder ready for an AI to work in.",
                req(with, "dir")?,
                req(with, "store")?
            ),
            (Domain::Repo, "ai-launch-notice") => match present(with) {
                true => format!(
                    "Confirm the project's board carries the report about starting its folders' AI on Amenbo, with nothing asked and nothing over it: \"{}\" is named, with \"{}\" as the file its text goes into.",
                    req(with, "tool")?,
                    req(with, "paste_into")?
                ),
                false => format!(
                    "Confirm this project's board is standing with no such report on it: nothing here names \"{}\", and \"{}\" is nowhere on the screen.",
                    req(with, "tool")?,
                    req(with, "paste_into")?
                ),
            },
            // The text on the project's own settings, standing there with nothing being reported. The
            // file is the reading for the reason it is on the report: it is that tool's own and appears
            // nowhere else on the screen, so a picker that changed its label and not the text reads as
            // the miss it is. The line says the board is quiet, because that is the state under test —
            // a way to the text that only opens while something is being reported is the one this road
            // was written against.
            (Domain::Repo, "ai-launch-request") => format!(
                "Confirm this project's own settings hand over the text for \"{}\", with \"{}\" as the file it goes into — standing there while nothing on this project's board is reporting anything to wire.",
                req(with, "tool")?,
                req(with, "paste_into")?
            ),
            // The record, read on the project's own face. Each state is read together with what the way
            // back out of it is doing, since that is the half a reader acts on: an answer is there to be
            // taken back, and where there is none the button that would take it back must be shut.
            (Domain::Repo, "ai-launch-answer") => match req(with, "answer")? {
                "yes" => "Confirm this project's own settings say it answered yes to having its AI started on Amenbo, with the way to clear that answer open.".to_string(),
                "no" => "Confirm this project's own settings say it answered no to having its AI started on Amenbo, with the way to clear that answer open — a refusal takes the report away for good, so this is the only way back.".to_string(),
                "unanswered" => "Confirm this project's own settings say it has not been answered for — neither a yes nor a no — and that there is nothing left to clear.".to_string(),
                other => {
                    return Err(format!("assert `ai-launch-answer` does not know the answer `{other}`"))
                }
            },
            // The way back out, read while there is no answer to take back. The line names how the button
            // is drawn rather than what it does when pressed: a press that goes nowhere is what the state
            // row beside it already says, and the fault this stands against is a button that is shut and
            // says nothing of it — so what the eye is sent to look for is the fade and the pointer the
            // pressable ones on the same screen are wearing, held up against them.
            (Domain::Repo, "ai-launch-consent-clear-shut") => {
                "Confirm the button that clears this project's answer is drawn as one that cannot be \
                 pressed: faded beside the buttons on this screen that can be, and answering the pointer \
                 with neither a hand cursor nor a colour of its own. That it does nothing when pressed is \
                 not the reading — a button shut and drawn like a live one is the state this closes."
                    .to_string()
            }
            // One app's row in the fold. The two halves are said in one line because a reader reads them
            // in one glance — the app is set up, and for this folder — and the folder is where the eye
            // is sent: it is the reader's own path, and the screen has no other reason to draw one.
            (Domain::Repo, "mcp-app") => match (set(with), with.get("dir")) {
                (true, Some(_)) => format!(
                    "Confirm the row for \"{}\" reads as already set up, naming \"{}\" as the folder its entry reaches.{}",
                    req(with, "app")?,
                    req(with, "dir")?,
                    ticked(with)?
                ),
                (true, None) => format!(
                    "Confirm the row for \"{}\" reads as already set up.{}",
                    req(with, "app")?,
                    ticked(with)?
                ),
                // Nothing is named after it: what a row not set up says about a folder is nothing, and a
                // line naming one would send the eye looking for a path that is right to be missing.
                (false, _) => format!(
                    "Confirm the row for \"{}\" reads as not set up, with no folder named beside it.",
                    req(with, "app")?
                ),
            },
            // Which road that row offers. The road is under the fold, so the line asks for the row
            // open — an operator reading a folded one would close this on an absence the screen is
            // right to have. It names the road by what it does rather than by the words on the button,
            // so an eye closing it is held to the two being different offers and not to one build's
            // wording of them.
            (Domain::Repo, "mcp-road") => match req(with, "road")? {
                "file" => format!(
                    "With the row for \"{}\" open, confirm it offers a file to be written and opened — Amenbo's own, not this app's settings — and offers no request to hand an AI.",
                    req(with, "app")?
                ),
                "request" => format!(
                    "With the row for \"{}\" open, confirm it offers a request to hand this app's own AI, which makes the edit — and offers no file to be written.",
                    req(with, "app")?
                ),
                other => return Err(format!("assert `mcp-road` does not know the road `{other}`")),
            },
            // That road with nothing ticked to send down it. The line names how the button is drawn
            // rather than what a press does, the way the other shut way out is read: a press that goes
            // nowhere is not the reading, and a button shut while drawn like a live one is the state
            // this closes. It says which button by what it does, since which one a row carries is the
            // catalog's word.
            (Domain::Repo, "mcp-road-shut") => {
                let which = match req(with, "road")? {
                    "file" => "writes the file",
                    "request" => "takes the request",
                    other => {
                        return Err(format!("assert `mcp-road-shut` does not know the road `{other}`"))
                    }
                };
                format!(
                    "With the row for \"{}\" open and no project ticked on it, confirm the button that \
                     {which} is drawn as one that cannot be pressed: faded beside the buttons on this \
                     screen that can be, and answering the pointer with neither a hand cursor nor a \
                     colour of its own. What is ticked is what goes over, so an empty row has nothing \
                     to hand anybody — and a live button here hands one on.",
                    req(with, "app")?
                )
            }
            // The file taken the rest of the way: into the app it was written for, and read there. The
            // line carries what the operator has to have in place before the step can be walked at all,
            // because none of it is Amenbo's to stand up — an app that has not been updated, or has
            // nobody signed in, draws no servers whatever the file says, and the step would read as a
            // format Amenbo got wrong.
            //
            // It also asks for the shot, which no other step has to: every other one is closed by the
            // run's own shot of the build under test, and the window that settles this one belongs to
            // another program.
            (Domain::Repo, "mcp-in-app") => format!(
                "Take the file this road just offered into \"{}\"'s own settings — merging it with what \
                 is already there — and start that app again. Answer nothing it does not ask you to: \
                 the folders arrive with the file, and a build that made you fill them in is the miss \
                 this step is watching for. With it updated and signed in beforehand, confirm Amenbo \
                 stands among the servers it lists and the tool \"{}\" is under it. Shoot that app's \
                 window yourself and keep the picture with this run: the shot taken here is of Amenbo, \
                 which is not where the answer is.",
                req(with, "app")?,
                req(with, "tool")?
            ),
            // Which folders that one text is still waiting on. The line says "under" on purpose: what is
            // under test is a list standing beneath a single request, so a screen carrying the request
            // once per folder is the miss it catches — and a road naming several folders writes a step
            // apiece, each one read on the same standing screen.
            (Domain::Repo, "ai-launch-folder") => format!(
                "Confirm the folder \"{}\" is listed under \"{}\"'s text, among the folders that text is still waiting on — with the text itself standing once above the list.",
                req(with, "dir")?,
                req(with, "tool")?
            ),
            // The same folder where it is listed whichever notice the board is carrying. What the eye is
            // shown is the inventory itself: the list is on the project's own settings, and the folder is
            // in it under its own heading rather than among the ones bound to the project.
            (Domain::Repo, "ai-launch-waiting") => format!(
                "Confirm this project's own settings list the folder \"{}\" among the ones still starting their AI without Amenbo — in that list, not the one of folders bound to the project, and standing there whatever notice the board was carrying.",
                req(with, "dir")?
            ),
            // The tick's band, standing or gone. Nothing is pressed here and nothing is opened —
            // the band comes up on its own while its three conditions hold, so the line is the
            // screen as the app left it, and the absent half is read after one of them has gone.
            // What the shelf says about one target. The credential is never drawn, so what is read is
            // the line that says whether one is held — which is what decides whether it can send.
            (Domain::Notify, "shelved") => match req_bool(with, "credential")? {
                true => "In Amenbo's own settings, confirm that notification target is on the shelf and its line says a credential is saved.".to_string(),
                false => "In Amenbo's own settings, confirm that notification target is on the shelf and its line says no credential is saved yet.".to_string(),
            },
            // What this project does with the shelf, read on the project's own settings — the second
            // half of the split, and the one a reader goes to when asking where notifications go.
            (Domain::Notify, "reports") => {
                let mut said = vec![format!(
                    "In this project's settings, confirm its notifications are switched {}",
                    if req_bool(with, "on")? { "on" } else { "off" }
                )];
                if with.contains_key("target") {
                    said.push("the target above is among the ones selected".to_string());
                }
                if let Some(event) = with.get("event").and_then(|v| v.as_str()) {
                    said.push(format!("`{event}` is ticked among the events it reports"));
                }
                format!("{}.", said.join(", and that "))
            }
            // The press that asks without sending. What it may claim differs by kind, and the
            // sentence it answers with is the one to read — a webhook's says the shape was read and
            // that a test message is what answers the rest.
            (Domain::Notify, "usable") => match req_bool(with, "yes")? {
                true => "On that notification target's form, press the button that checks the connection, and confirm the line it answers with says the settings are usable.".to_string(),
                false => "On that notification target's form, press the button that checks the connection, and confirm the line it answers with names what is wrong rather than saying it is usable.".to_string(),
            },
            // ---- the Viewer ----
            // Whether a server stands, which every other road here turns on. The screen says it in
            // the state line rather than by refusing, and what it offers changes with it: the
            // presses that need a server are not drawn where there is none.
            (Domain::Viewer, "served") => match req_bool(with, "yes")? {
                true => "In Amenbo's own settings, under Viewer, confirm the state line says a server stands on this device, and that the presses that need one — showing a pairing code, taking the read code away — are drawn.".to_string(),
                false => "In Amenbo's own settings, under Viewer, confirm the state line says there is no server on this device yet, and that nothing needing one — showing a pairing code, taking the read code away — is drawn at all.".to_string(),
            },
            // Where the phone's half is got, drawn as a code per kind of phone. It needs no server,
            // so it is here on the device most likely to be asking: the one nobody has set up.
            (Domain::Viewer, "app-offered") => "In Amenbo's own settings, under Viewer, confirm a code is drawn for each kind of phone the app is got for, each one named by that phone underneath it.".to_string(),
            // The switch read back off the screen it was thrown on.
            (Domain::Viewer, "carrying") => match req_bool(with, "on")? {
                true => "In Amenbo's own settings, under Viewer, confirm the sync switch reads on.".to_string(),
                false => "In Amenbo's own settings, under Viewer, confirm the sync switch reads off.".to_string(),
            },
            // **The key goes to a camera and nowhere else.** On this face that is an absence: the
            // section draws none of the three fields setup leaves behind — what stands there instead
            // is a sentence saying the press writes them and there is nothing to fill in.
            (Domain::Viewer, "key-stays-on-screen") => "In Amenbo's own settings, under Viewer, confirm nowhere on the section shows the server's address, an API token or an encryption key — and that what stands where they used to is a line saying the press above writes them and there is nothing here to fill in.".to_string(),
            (Domain::Tick, "banner") => match present(with) {
                true => "Confirm the band offering to watch due dates is standing across the app — it came up by itself, and it carries three buttons: one that starts the checking, one that declines it, one that puts it off."
                    .to_string(),
                false => "Confirm no band offering to watch due dates is anywhere on the screen."
                    .to_string(),
            },
            // Where the hourly check's own row stands. The two positions are named by what each
            // holds rather than by the word drawn on it, since the words are the interface's own —
            // and off is also where a device nobody asked stands, the row having two positions over
            // the answer's three states.
            (Domain::Tick, "setting") => match req(with, "position")? {
                "on" => "Confirm the hourly check's row in Amenbo's own settings stands in the position that has the check on — the one that holds a yes and a registered timer."
                    .to_string(),
                "off" => "Confirm the hourly check's row in Amenbo's own settings stands in the position that has the check off — the one that holds no registration."
                    .to_string(),
                other => {
                    return Err(format!("assert `setting` does not know the position `{other}`"))
                }
            },
            // What the menu offers, read rather than pressed — the one a row put up, or the one the
            // file being read did. The item is described and never quoted, its words being the
            // interface's own.
            (Domain::Files, "offers") => {
                let (there, gone) = menu_item(req(with, "item")?)?;
                match (present(with), with.get("state").and_then(|v| v.as_str())) {
                    (false, _) => format!("On the menu that is standing, confirm {gone}."),
                    // Greyed rather than gone: the item is drawn, and a press on it does nothing.
                    // Which of the two it is, is the whole of this reading, so the line says what
                    // to look at — the words are dimmed against every other item on the menu.
                    (true, Some("off")) => format!(
                        "On the menu that is standing, confirm {there} — and that it is drawn dimmed against the items around it, and does not answer a press."
                    ),
                    (true, Some("on")) => format!(
                        "On the menu that is standing, confirm {there} — and that it is drawn like the items around it rather than dimmed."
                    ),
                    (true, Some(other)) => {
                        return Err(format!("`state` does not know `{other}` — it is on or off"))
                    }
                    (true, None) => format!("On the menu that is standing, confirm {there}."),
                }
            },
            // Where the file face's own settings rows stand. The positions are named by what each
            // does rather than by the word drawn on the row, since the words are the interface's own.
            (Domain::Files, "setting") => match req(with, "position")? {
                "asks" => format!(
                    "In Amenbo's own settings, under the section about files, confirm the row for the question before {} stands in the position that has the panel ask.",
                    question(with)?.0
                ),
                "quiet" => format!(
                    "In Amenbo's own settings, under the section about files, confirm the row for the question before {} stands in the position that has the panel not ask.",
                    question(with)?.0
                ),
                other => {
                    return Err(format!("assert `setting` does not know the position `{other}`"))
                }
            },
            // The key that field is holding, read back. It is the one line on these roads whose word is
            // neither the interface's nor a title — a key is what a reader types for somewhere outside
            // Amenbo — so it is on the shot exactly once, in the field it was typed into.
            (Domain::Dimension, "key") => {
                let dimension = req(with, "dimension")?;
                let want = req(with, "equals")?;
                match arg_str(with, "value") {
                    Some(value) => format!(
                        "In the categories manager, confirm the field beside the value \"{value}\" under \"{dimension}\" holds the key \"{want}\"."
                    ),
                    None => format!(
                        "In the categories manager, confirm the field beside the name of \"{dimension}\" holds the key \"{want}\"."
                    ),
                }
            }
            // What the pane is showing. The words are the road's own, typed into that terminal by an
            // earlier step, so a reading that finds them found the pane drawing that session — and
            // the absent half is read with the ledger up, where the pane is hidden rather than gone.
            // What the pane's label carries. It is the row above the pane rather than the pane itself:
            // the words got there because the app read them out of the drop box the agent wrote to,
            // or because a person typed them on that row (`name-pane`), and never because they were
            // printed in the terminal.
            //
            // Which of the two hands put them there is not said, and that is the point of the reading
            // rather than a gap in it: what is on the row is what a reader is promised, and a step
            // that told the operator where to expect the words to have come from would have them mark
            // a working face red on the half it did not name.
            (Domain::Workspace, "label") => match present(with) {
                true => format!(
                    "On the row above the pane running a terminal, confirm the label carries \"{}\" — words of that pane's own, not any of the interface's, read off the screen.",
                    req(with, "shows")?
                ),
                false => format!(
                    "On the row above the pane running a terminal, confirm the label carries nothing saying \"{}\".",
                    req(with, "shows")?
                ),
            },
            // And the same words in the panel the row drops under itself, which is where they are
            // whole. The row cuts what it cannot fit; the panel wraps instead, so what is looked for
            // here is the run of words rather than a line of them.
            (Domain::Workspace, "label-in-full") => format!(
                "In the panel standing under the row above the pane — the one the previous step brought up, and which is gone the moment the pointer leaves — confirm \"{}\" is written out whole, over as many lines as it takes and with nothing dropped out of the middle of it.",
                req(with, "shows")?
            ),
            // What a project's tab is drawn with, down the edge of that same face. Both sides are a
            // picture and neither is an absence, the way `project icon`'s are: registered, the tab
            // wears the image, and with none registered it wears the project's colour with the first
            // letter of its name on it. So each line names what an eye should find rather than
            // asking for one of them to be missing.
            //
            // The tab is named and not pressed. Every project has one whether or not the face is
            // drawing that project's panes, and going to it first would have the road reading the tab
            // it had just moved the whole face onto — which is a tab that says nothing about the rest
            // of them being drawn from the same picture.
            (Domain::Workspace, "tab-icon") => match present(with) {
                true => format!(
                    "Down the edge of the workspace, confirm the tab the project \"{}\" carries is drawn with the image registered for it.",
                    req(with, "project")?
                ),
                false => format!(
                    "Down the edge of the workspace, confirm the tab the project \"{}\" carries is drawn with no image: it holds the project's colour with the first letter of its name on it.",
                    req(with, "project")?
                ),
            },
            // What is standing where a person types, with nothing run. Both halves are said: the words
            // being there, and the line not having gone — a build that sent the newline would draw
            // whatever the program did with it, and the input line would be empty again.
            (Domain::Workspace, "in-the-box") => {
                let pane = match arg_str(with, "on") {
                    Some(on) => format!("the pane showing \"{on}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                match present(with) {
                    true => format!(
                        "On {pane}, confirm \"{}\" is standing in the line you would type into — and that it has not been sent: nothing ran, and the words are still there to be edited.",
                        req(with, "shows")?
                    ),
                    false => format!(
                        "On {pane}, confirm \"{}\" is not in the line you would type into.",
                        req(with, "shows")?
                    ),
                }
            }
            // What is standing one row further down, in Amenbo's own box, with nothing sent. The
            // sentence carries both halves for the reason the one above does — the box and the
            // terminal are on one screen and one shot — and here the second half is the point of the
            // box at all: a line written is a line the person still has to send.
            //
            // **What it says of the terminal is that the box's own words are not in it**, rather than
            // that nothing has run there. A road may run a line of its own between the writing and
            // this reading — clearing the pane is how the words in the box are made the only ones on
            // the shot — and a sentence claiming an untouched terminal would have such an operator
            // mark a working build red.
            (Domain::Workspace, "still-to-send") => {
                let pane = match arg_str(with, "on") {
                    Some(on) => format!("the pane showing \"{on}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                match present(with) {
                    true => format!(
                        "Under {pane}, in the box below the terminal, confirm \"{}\" is standing there — and that it has not gone: the words are still in the box to be edited, and none of them went into the terminal above.",
                        req(with, "shows")?
                    ),
                    false => format!(
                        "Under {pane}, confirm \"{}\" is not standing in the box below the terminal.",
                        req(with, "shows")?
                    ),
                }
            }
            // The same box read for its shape. What the eye is walked through is one line at a time and
            // in the order the rules take them — the left edge first, because that is the one a
            // reading could never answer, and the end of the line last, because seeing it means
            // putting a caret there. The pane above is named as what to compare against: the rows are
            // still drawn as they were printed, so the difference between the two is on one screen.
            (Domain::Workspace, "tidied-in-box") => {
                let pane = match arg_str(with, "on") {
                    Some(on) => format!("the pane showing \"{on}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                format!(
                    "Under {pane}, read the box below the terminal for where its lines begin and end. \"{}\" stands hard against the left edge of the box, with nothing in front of it, although the row it was copied from is drawn indented on the pane above. \"{}\" stands under it, moved in by as much as it was moved in past that row on the pane and no more. Then click at the far right of the lower line: the caret lands against its last character rather than out beyond it, the spaces that row ended with having been left behind.",
                    req(with, "above")?,
                    req(with, "below")?
                )
            }
            // Which box the keyboard is in, read off the caret the box carries. Nothing stands beside
            // the box to say it: the box holds the caret for as long as the keyboard is in it, and the
            // press on the band under it draws one picture in both states
            // (`app/src/shell/TerminalPane.tsx`). A caret is dark for half of every second, so both
            // halves ask for a second's watching rather than a glance — the absent half above all,
            // where a blink and nothing at all look the same.
            (Domain::Workspace, "keys-in-the-box") => {
                let pane = match arg_str(with, "on") {
                    Some(on) => format!("the pane showing \"{on}\""),
                    None => "the pane that has a terminal running in it".to_string(),
                };
                match present(with) {
                    true => format!(
                        "Under {pane}, look into the box below the terminal for the caret — the upright line that blinks where the next character would land. Confirm it is standing there, watching for a second or two rather than glancing, since a caret is dark half the time. The caret is the box saying it has the keyboard, so a person typing now would be writing there."
                    ),
                    false => format!(
                        "Under {pane}, look into the box below the terminal and confirm no caret is standing in it — nothing blinking where a character would land, watched for a second or two rather than glanced at, since a caret between blinks looks like none at all. The keyboard is somewhere else, so what is typed now does not go into that box. Whatever is already written in the box stays where it was and is not this reading."
                    ),
                }
            }
            // Which pane the reader is in, read as one thing off two marks. The frame says the face's
            // answer and the cursor says the browser's, and a road that read only the first would go
            // green on a pane that is drawn picked out and takes none of the typing.
            // What the band says this session has filed. Read as numbers and not as a phrase: the words
            // beside them are the interface's own and are drawn in whatever language the run is in, so
            // what the operator is asked for is how many of each the row names. Both at zero is the
            // other reading entirely — a band with nothing on it, rather than a band saying none.
            (Domain::Workspace, "made") => {
                let tasks = count(with, "tasks")?;
                let decisions = count(with, "decisions")?;
                match (tasks, decisions) {
                    (0, 0) => format!(
                        "On the band below {}, confirm there is no count at all — nothing saying what this session has filed, and nothing to press where it would stand. The rest of the band is where it was.",
                        named_pane(with)
                    ),
                    _ => format!(
                        "On the band below {}, read what says how much this session has filed and confirm it names {} and {}. The words beside the numbers are the interface's own, in the run's language — what is being read is how many of each, and which of the two each number is for.",
                        named_pane(with),
                        counted("task", tasks),
                        counted("decision", decisions)
                    ),
                }
            }
            (Domain::Workspace, "worked-in") => format!(
                "Confirm the pane showing \"{}\" is the one being worked in: its frame is the one drawn picked out from the rest, and the block where you would type in it is filled in — the pane the keyboard is not in draws that block as an outline.",
                req(with, "shows")?
            ),
            // What the pane says about the ending, read on the line the pane draws for it and never
            // in the program's own output above: the two are a line apart on the screen and a road
            // that took the wrong one would be reading the provider.
            // The one ending that is not read off what the program left: a pane opened again on the
            // way back a record held, and a program that ended in moments, says so in a line of the
            // app's own. It is asked for beside `names`, which stays true of the same
            // line — what is added is the sentence under it.
            (Domain::Workspace, "ended") if arg_str(with, "why").is_some() => {
                match arg_str(with, "why") {
                    Some("no-way-back") => format!(
                        "Read what {pane} says now that the program in it has stopped — the pane's own lines about the ending, above where the program was running and not part of what it printed. Confirm it says the program ended, and beside that, in words, that this conversation cannot be opened again. The program's own last line is its own and is not this reading.",
                        pane = named_pane(with),
                    ),
                    other => return Err(format!(
                        "assert `ended` does not know what `{}` means for why a program stopped — the one reading it has is `no-way-back`",
                        other.unwrap_or_default()
                    )),
                }
            }
            (Domain::Workspace, "ended") => match req(with, "names")? {
                "none" => format!(
                    "Read what {pane} says now that the program in it has stopped — the pane's own line about the ending, above where the program was running and not part of what it printed. Confirm it says the program ended and nothing further: no file is named there and no reason is given. Whatever the program itself printed is its own and is not this reading.",
                    pane = named_pane(with),
                ),
                names => format!(
                    "Read what {pane} says now that the program in it has stopped — the pane's own line about the ending, above where the program was running and not part of what it printed. Confirm it also names `{names}`, which is a file of your own. The program printed a path of its own just above; it is a different one, inside a folder made for this pane, and a line naming that one instead has this reading failing.",
                    pane = named_pane(with),
                ),
            },
            (Domain::Workspace, "pane") => match present(with) {
                true => format!(
                    "Confirm the line \"{}\" is on the screen, on the pane that printed it — the same pane, drawn here. What is on a pane stays where it was printed, so a pane whose terminal has since ended still carries it.",
                    req(with, "shows")?
                ),
                false => format!(
                    "Confirm the line \"{}\" is nowhere on the screen — the pane that drew it is not being shown, the ledger being up, another page being the one on screen, the face being on another project's panes, or that pane having been taken away for good.",
                    req(with, "shows")?
                ),
            },
            // The lamp on a pane's label, on one of its two faces. Both hold still and
            // both are a picture: the lamp follows the stream and nothing is read into it, so neither
            // half is watched rather than shot.
            (Domain::Workspace, "dot") => match face(with)? {
                Face::Lit => format!("{LAMP_ROW} look at the lamp to the left of the name: confirm it is lit and holding still — a soft glow around it, in that pane's own colour, which is that terminal putting something out. **Read it while something is still arriving.** The lamp follows the stream and nothing else, so a pane that has already stopped — its last line on the screen with nothing following it — is one this reading came too late for: a sunk lamp there is the lateness and not a fault. Set that pane printing again and read the lamp while it is."),
                Face::Out => format!("{LAMP_ROW} look at the lamp to the left of the name: confirm it is sunk — dim, in that pane's own colour, with no glow around it. Out is the pane's resting state, not the pane having gone: the lamp is drawn either way."),
            },
            // The question about where a pane runs, pointed at by a folder it offers. Both halves name
            // the box rather than the folder, because the folder is on the column down the side of
            // this face either way — an eye closes them, and what it is being asked for is the box.
            // The absent half is the one the walking-away is proved by, and it is written to say what
            // a screen with nothing on it means here: the question is the box, so a face drawing
            // neither it nor a pane is a question that took its box with it.
            (Domain::Workspace, "asking-folder") => match present(with) {
                true => format!(
                    "Confirm the question about which folder this pane works in is standing where the pane would be, and that \"{}\" is one of the folders it offers — on the question itself, not on the column of folders down the side, which names it whatever is standing.",
                    req(with, "dir")?
                ),
                false => format!(
                    "Confirm the question about which folder a pane works in is nowhere on this screen — no box offering \"{}\", and nothing half-made standing where it was. The column of folders down the side goes on naming that folder either way, and it is not the question.",
                    req(with, "dir")?
                ),
            },
            // The way in answering that it cannot take the folder that was picked. It is read under
            // the control that was pressed and not elsewhere on the face: a reader who has just
            // chosen a folder is looking at the thing they pressed, and an answer drawn anywhere else
            // is one they never meet. What is confirmed beside it is that no pane came up — the fault
            // this reading exists to catch is a face that moved on as if the folder had been taken.
            (Domain::Workspace, "turned-away") => format!(
                "On the workspace, confirm no pane opened for the folder just chosen, and that the way in is answering under itself: it says the folder belongs to another store, and names \"{}\" as the store it belongs to.",
                req(with, "store")?
            ),
            // The browser the press was for, which is the one window on this road that is not Amenbo's.
            // It asks for the shot for the reason `repo mcp-in-app` does: the shot taken here is of the
            // build under test, and the answer is on another program's screen.
            //
            // What is asked for is the address bar and not the page. A run machine need not be on the
            // network for the press to have worked, and the sentence says so, because an operator
            // looking at an error page has to know whether they are looking at a pass.
            (Domain::Workspace, "opened-in-browser") => format!(
                "Confirm this machine's own browser has come forward with {} in its address bar — that \
                 address and nothing added to the end of it. Whether the page arrives is not the step: a \
                 machine off the network still shows where it was sent. Shoot that browser's window \
                 yourself and keep the picture with this run: the shot taken here is of Amenbo, which is \
                 not where the answer is.",
                req(with, "url")?
            ),
            // Whether a column is beside the panes. The absent half says what the width went to, so an
            // operator reading it knows a screen that merely drew the column narrower would be a fail.
            (Domain::Workspace, "side") => {
                let which = side(with)?;
                if let Side::Tabs = which {
                    return Err(TABS_NEVER_CLOSED.to_string());
                }
                match present(with) {
                    true => format!(
                        "On the workspace, confirm {} is beside the panes, taking width of its own.",
                        which.phrase()
                    ),
                    false => format!(
                        "On the workspace, confirm {} is nowhere on the screen — not narrowed, not emptied, gone — and that the panes have spread into the width it was using.",
                        which.phrase()
                    ),
                }
            }
            // And where its edge stands now. It is read against the shot before it rather than
            // against a number: what the drag is asked to have done is move this edge and nothing
            // else, and the two pictures side by side are what say so.
            // The width and nothing about the panes. A column dragged wider takes the room from
            // them, and the reading column at its wide width lies over them instead and takes none
            // — so what is the same in both, and all a person at the screen can be asked for, is
            // that the edge moved and the rest of the face did not.
            (Domain::Workspace, "side-width") => {
                let which = side(with)?;
                let moved = match flag(with, "wider")? {
                    true => "wider than it was on the shot before this one",
                    false => "narrower than it was on the shot before this one",
                };
                format!(
                    "Confirm {} is {} — its own edge moved, and nothing else on the face did.",
                    which.phrase(),
                    moved
                )
            }
            // And the same edge read off this shot alone. It is the reading a road reaches for once
            // the face has changed under it — after a move between projects, where every column is
            // redrawn and the shot before is a picture of somewhere else. The landmark is the panes,
            // because their width is whatever the column left them: the two answer for each other on
            // the one picture, and the operator is asked which of the two regions is the wider rather
            // than for a number nobody can read off a screen.
            (Domain::Workspace, "side-span") => {
                let which = side(with)?;
                format!("On the workspace, confirm {} is {}", which.phrase(), span(with, which)?)
            }
            // And the reading that stands where that one cannot: the wide width, which lies over
            // the panes instead of dividing the width with them. What is asked for is whether any of
            // the work is still showing beside the column, because that is the one thing about this
            // width that does not move with the size of the window — the width it ships with leaves a
            // strip of the panes on the narrowest window the application opens, and one dragged to
            // the stop leaves none on the widest.
            (Domain::Workspace, "side-cover") => match side(with)? {
                Side::Tabs => return Err(
                    "assert `side-cover` is the reading column's — the project tabs are never drawn over the panes, and have nothing for this reading to be about".to_string()
                ),
                Side::Rail => return Err(
                    "assert `side-cover` is the reading column's — the rail has one width, is never drawn over the panes, and has nothing for this reading to be about".to_string()
                ),
                // The panel is named and then read, in two sentences rather than one: what this
                // reading is about is the width at which it is no longer beside the panes, and the
                // name it goes by here says "beside" — running the two together would have the
                // sentence contradict itself in front of the person closing it.
                Side::Files => format!(
                    "On the workspace, look at {}. Confirm it is {}",
                    Side::Files.phrase(),
                    cover(with)?
                ),
            },
            // The shape the page is drawn in, read off the two panes standing on it. What it is about
            // is the width each of them ends up with rather than the arrangement for its own sake:
            // `down` is pressed so that a pane keeps the whole of it, and a grid that shuffled the
            // panes about without handing them that width would have honoured the press and missed
            // what it was for.
            // Which pane is where on the page. The places are said in reading order and named by the
            // words on the pane, because that is the pair an operator can hold against each other
            // without being told anything about how the page is cut.
            (Domain::Workspace, "pane-at") => {
                let place = match req(with, "place")? {
                    "first" => "the first place — the leftmost of the top row",
                    "second" => "the second place, counting the top row from the left and then the row under it",
                    "third" => "the third place, counting the top row from the left and then the row under it",
                    "fourth" => "the fourth place, counting the top row from the left and then the row under it",
                    other => {
                        return Err(format!(
                            "assert `pane-at` does not know the place `{other}` — it is first, second, third or fourth"
                        ))
                    }
                };
                format!(
                    "On the page, look at {place}. Confirm the pane standing there is the one showing \"{}\".",
                    req(with, "shows")?
                )
            }
            // And the size read back off the pane. What it is about is the room the pane ends up with
            // rather than the shape for its own sake, so the reading is said as a share of the page
            // between the columns — which is what an operator can hold a pane against without
            // measuring anything.
            // The list on the pane's row, opened and not picked from. The names are the interface's
            // own and in the language the run is in, so they are said by what they stand for.
            (Domain::Workspace, "size-list") => {
                let pane = match arg_str(with, "shows") {
                    Some(shows) => format!("the pane showing \"{shows}\""),
                    None => "the pane you are working in (the last one you opened or typed at)"
                        .to_string(),
                };
                format!(
                    "On the row above {pane}, bring the pointer onto the small mark beside its menu and leave it there. Confirm the list that opens holds six sizes in one row, from the whole page down — the whole page, half standing side by side, half lying across, a quarter, a sixth and an eighth — each drawn on the page's grid with its name under it, and that the one framed is {}. Then move the pointer away without pressing anything.",
                    size(with)?.phrase()
                )
            }
            (Domain::Workspace, "pane-size") => format!(
                "On the workspace, look at the pane you are working in — the one with the mark round it. Confirm it takes {}.",
                size(with)?.phrase()
            ),
            // What the empty frame is set to open with, read on the row above its press. The row is
            // every agent Amenbo knows how to start, and which of them this machine has is the
            // machine's own business: the ones it has not got are folded away behind a
            // press that says how many, and nothing behind that press can be chosen. So the reading
            // is about what is **on**, never about what is on the row — an operator told to expect
            // one shape of row would mark a working face red on the machine that draws the other.
            //
            // The button is read beside it. Nothing on the row being on is the one state that stops
            // the press, and it is what a build that forgot the choice would fall back to — so a step
            // that looked only at which name is lit could pass on a frame that opens nothing.
            (Domain::Workspace, "opens-with") => match req(with, "start")? {
                "shell" => "On the workspace, look at the empty frame — the box on the page that is not a terminal — and at the row above the press that opens a pane in it: confirm the plain shell is the one that is on, and that the press is live rather than asking to be told what to open with. What else is on the row is nothing to this reading: a press saying how many agents this machine has not got is left folded, and on a machine that can start none the plain shell may be the only thing there is to choose."
                    .to_string(),
                // The first run, which is a state and not a program: nobody has said, so the frame
                // says so instead of guessing. Both halves are read because either alone passes on
                // a build with the other fault — a row with nothing lit above a press that opens
                // anyway is a build guessing quietly, and a press that asks with a name already lit
                // is a build asking about an answer it has.
                //
                // The row has to be there to be read blank, and that is said out loud: this is the
                // one reading here a machine cannot be relied on to be able to give, and the road
                // that asks for it stood the machine up first (`can-start`).
                "none" => "On the workspace, look at the empty frame — the box on the page that is not a terminal — and at the row above the press that opens a pane in it: confirm the row is drawn, with several things on it to open with, and that **none of them is on**. The press below it does not open a pane: it asks to be told what to open with, and will not answer until one of the row is chosen. Leave folded any press saying how many agents this machine has not got — what is behind it cannot be chosen and is not part of this reading. Nothing is chosen here — that is the next step's — and if a name on that row is already on, this step has failed."
                    .to_string(),
                other => return Err(format!(
                    "assert `opens-with` cannot name `{other}` — the plain shell is the one thing every machine's row has, `none` is nobody having chosen yet, and which agents are on the row is that machine's own"
                )),
            },
            // The line the frame writes out under the model row. It is read from the end: the word it
            // begins with is the agent's own program name, which this cannot name and does not need
            // to (`opens-with`), and what follows it is the whole of what a model choice does.
            (Domain::Workspace, "starts-on") => match req(with, "model")? {
                "none" => "On the empty frame, look at the line the frame writes out under the model row — what it says the press would run. Confirm nothing on that line names a model: the agent's own program name is there and nothing follows it. A flag with a name behind it here is a build holding a choice the reader has not made, or has taken back."
                    .to_string(),
                model => format!(
                    "On the empty frame, look at the line the frame writes out under the model row — what it says the press would run. Confirm it ends with the model you named: a flag, spelled the way that agent spells it (`--model` on some of them, `-m` on others), and `{model}` after it, the same characters the row was answered with and nothing added or tidied. What the line begins with is the agent's own program name and is nothing to this reading."
                ),
            },
            // The first thing on the model row, and what the agent's own default comes to. It is read
            // on the row itself rather than off the line under it: what that choice puts on the line
            // is nothing, which is `starts-on`'s reading, and this is the other half — what the
            // agent will do with a line that names no model.
            (Domain::Workspace, "stands-for") => match req(with, "model")? {
                "none" => "On the empty frame, look at the model row under the agent you chose, at the first thing on it — the one that says the agent starts on whatever its own settings already say. Confirm it names no model: it says that and nothing more. This provider has never said which model it is on, and a name here would be Amenbo answering for it."
                    .to_string(),
                model => format!(
                    "On the empty frame, look at the model row under the agent you chose, at the first thing on it — the one that says the agent starts on whatever its own settings already say. Confirm it also names `{model}`, which is the model that comes to. The name is the agent's own answer and arrived with the row of candidates, so it is drawn there with nothing pressed and nothing else opened."
                ),
            },
            // What the row under a **running** pane says a press would do, read before it is pressed.
            // The first half is the provider's own command and the second is what the press costs the
            // reader outside this session — which is the half a build could stop saying while still
            // switching models correctly, with nothing else on the screen looking wrong.
            (Domain::Workspace, "switch-says") => {
                let keeps = match arg_str(with, "keeps") {
                    None | Some("none") => "Confirm it says nothing about a file of your own: this provider changes the session in front of you and nothing else, and a sentence naming a file here would be Amenbo promising a change it does not make.".to_string(),
                    Some(path) => format!("Confirm it also says the change reaches `{path}` — one of your own files, named before the press and not after it. This provider keeps the change past this session, so a press that said nothing about it would move your default without telling you."),
                };
                format!(
                    "With the candidates open over {pane}, read the sentence under them — what the press will put in the pane. Confirm it names `{command}`, which is this provider's own command and not a word of Amenbo's. {keeps}",
                    command = req(with, "command")?,
                    pane = named_pane(with),
                )
            }
            // And what it says once the press has been made. Both readings are of the row and never
            // of the pane's screen: three of the six providers say in words that the model moved and
            // three say nothing at all, so a build reading either would be parsing a provider's own
            // screen.
            (Domain::Workspace, "answers-on") => match req(with, "model")? {
                // Nothing has moved it yet, so there is nothing for it to name. The row is still
                // there — it is a pane running a provider Amenbo can name — and what it says is that
                // there is a model to choose.
                "none" => format!(
                    "Read the row under {pane} that names its model. Confirm it names no model at all: what it says is that there is one to choose, and nothing more. Nothing was put on this pane's launch line and this provider has never said which model it is on, so a name here is a build holding a choice nobody made.",
                    pane = named_pane(with),
                ),
                // The provider's own picker is standing open in the pane and the choosing has not
                // been made, so there is no model to name — and a row naming one here would be a
                // build claiming a change nobody has made.
                "waiting" => format!(
                    "Read the row under {pane} that names its model. Confirm it says the terminal is waiting for a choice, and that it names no model: this provider does not take a model name on that line, so what the press did was open the provider's own picker, and choosing in there is yours. A model named here is a build saying a change was made that was not.",
                    pane = named_pane(with),
                ),
                model => format!(
                    "Read the row under {pane} that names its model. Confirm it says `{model}` — the model this pane is running on. Amenbo says it for one of three reasons and no other: that name went on this pane's launch line, it went on a line this provider settles the model with, or the pane was started on no model of its own and this is the default the provider itself named. Never because anything was read off the pane's screen.",
                    pane = named_pane(with),
                ),
            },
            // A registered command as the frame draws it, name and line together. The line is read
            // character for character rather than recognised: a build that tidied it — trimmed the
            // quotes, dropped the arguments, rebuilt it from the first word — would draw something a
            // reader would still call the right one, and it is the one thing this reading exists to
            // catch.
            (Domain::Workspace, "registered") => format!(
                "On the empty frame, look under the row of things a pane can be opened with, at the list of the commands registered on this machine. Confirm one of them is called \"{}\" and that the line drawn beside it reads `{}` — the same characters in the same order, with nothing added, tidied or left out.",
                req(with, "name")?,
                req(with, "line")?,
            ),
            // The opening sentence, arrived in a pane whose launch line Amenbo did not compose, and
            // sent. It is written as a wait as much as a reading: the sentence goes in after the
            // program has drawn something and is submitted a moment later, so an operator who looked
            // the instant the pane opened would be reading a screen the app has not finished with.
            //
            // The marked line is the whole of it, and the instruction says why: what the pane echoes
            // proves only that Amenbo wrote into it, and the road's registered line is what puts the
            // sentence back on the screen with a word of the road's own in front of it.
            //
            // The absent half is a wait and nothing else, and how long is said out loud: the app
            // gives up after a minute, and an operator who looked away sooner would be reading a
            // screen that is still being tried. What it must not find is written as a line rather
            // than as a state, because the fault it catches leaves a mark and does not take one
            // away.
            (Domain::Workspace, "handed-over") => match present(with) {
                true => format!(
                    "In the pane the registered command is running in, wait a few seconds and then confirm Amenbo's opening sentence — the fixed English one, beginning \"Before you act on any request in this directory\" — is on a line the program gave back: the one marked \"{}\". Nothing is typed here; the sentence is put in and sent by Amenbo itself. The marked line is the reading — the pane shows the sentence as it goes in whether or not it was ever sent, and only the program giving it back says it was.",
                    req(with, "given-back")?
                ),
                false => format!(
                    "In the pane the registered command is running in, wait a full minute — that is how long Amenbo goes on trying — and then confirm no line marked \"{}\" is anywhere on it. The program hands back every line it is given, so a marked line would be a newline Amenbo sent into a pane that had shown it nothing, which is the one thing being read here. Nothing is typed during the wait, and the pane looking untouched apart from what the command printed at the start is the pass.",
                    req(with, "given-back")?
                ),
            },
            // A question the pane is holding, and whether anything answered it for the reader. The
            // absent half is the one a build gets wrong quietly: a dialogue swallows what is pasted
            // at it and draws not one character differently, so a newline sent on the strength of
            // the screen having moved picks the first choice — and the reader finds out from what
            // it ran.
            //
            // The waits are short and are said out loud. What would answer the question answers it
            // on the look after the paste lands, which is within seconds of the pane standing still;
            // the ten minutes Amenbo goes on trying for afterwards is the name being given up on, and
            // nothing that happens in them is what this reads.
            (Domain::Workspace, "answered") => match present(with) {
                true => format!(
                    "In the pane the agent is running in, confirm a line saying \"{}\" has come up — the program says that, and only that, for every line it is given. What went in is what you just sent, with whatever was sitting in the box ahead of it: the pane is reading, and a press of the reader's own is what reaches it.",
                    req(with, "given-back")?
                ),
                false => format!(
                    "In the pane the agent is running in, wait a few seconds and then confirm no line saying \"{}\" is anywhere on it. The program shows nothing of what is written into it and says that one thing for every line it is given, so such a line would be a newline Amenbo sent into a pane holding a question — the question answered for the reader. Nothing is typed during the wait, and the question standing there with the two choices under it untouched is the pass.",
                    req(with, "given-back")?
                ),
            },
            // How many panes are standing on the page. Counted rather than read: the boxes carry no
            // words of the road's, and the whole of what this asks is how many of them there are.
            //
            // What is ruled out is a page that filled its count with boxes, so the wording says what
            // may stand beside the panes and what may not: **one** empty frame where the page has
            // room, never a second, and nothing at all where the panes fill the count. An operator
            // who was told only to count the panes would pass on the screen this exists to catch.
            (Domain::Workspace, "frames") => {
                // What may be standing beside the panes. Said exactly where the road says so, and as
                // "at most one" where it does not: a page with room draws its one way in at the first
                // gap, and a page whose panes fill the count has no room to offer and must draw none.
                //
                // A full page is not bare all the same. With no gap to draw a frame in, the way in is
                // a strip on the right edge instead — thin enough to cost no pane its place — and an
                // operator told the page must hold nothing but panes would mark a working face red.
                let beside = |them: &str| match with.get("empty").and_then(|v| v.as_u64()) {
                    None => Ok(format!(
                        "Beside {them} there is at most one empty frame — never a second — and the rest of the page is bare."
                    )),
                    Some(0) => Ok(format!(
                        "Beside {them} there is no empty frame at all: the panes fill what this page draws, so it has no room to offer. What stands beside them is the thin way in down the right edge of the page — the strip that opens another pane — and nothing else."
                    )),
                    Some(1) => Ok(format!(
                        "Beside {them} there is exactly one empty frame, at the first gap in the page — never a second — and the rest of the page is bare."
                    )),
                    Some(n) => Err(format!(
                        "assert `frames` cannot ask for {n} empty frames — a page draws one at its first gap or none at all"
                    )),
                };
                match count(with, "count")? {
                    // A page with nothing standing on it always has room, so its way in is always
                    // drawn: asking for a page with neither is asking for a screen there is no way to
                    // reach, and an operator who went looking would find the empty frame and be right.
                    0 if with.get("empty").and_then(|v| v.as_u64()) == Some(0) => return Err(
                        "assert `frames` cannot ask for a page with no panes and no empty frame — a page with room always draws its one way in".to_string()
                    ),
                    0 => "On the workspace, confirm no pane is standing on the page at all — no terminal anywhere on it. What is on it is one empty frame, or, while it is standing, the question about where a pane runs — one box and no more, with the rest of the page bare."
                        .to_string(),
                    1 => format!(
                        "On the workspace, confirm exactly one pane is standing on the page. {}",
                        beside("it")?
                    ),
                    n => format!(
                        "On the workspace, count the panes standing on the page: confirm there are exactly {n}. {}",
                        beside("them")?
                    ),
                }
            }
            // ── the file face ─────────────────────────────────────────────────────────────────
            // What the folder-wide search found, read off its list. The line is named where a road
            // gave one: a file is drawn once in that list however many of its lines were found, so
            // the file alone says it is in there and the line says which part of it.
            (Domain::Files, "found") => {
                let name = req(with, "name")?;
                let at = match with.get("line") {
                    Some(_) => format!(" numbered {}", numbered(with, "line")?),
                    None => String::new(),
                };
                let shows = match with.get("shows").and_then(|v| v.as_str()) {
                    Some(words) => format!(", holding \"{words}\""),
                    None => String::new(),
                };
                match present(with) {
                    true => format!(
                        "In the list of what was found, confirm there is a heading `{name}` with a line under it{at}{shows}."
                    ),
                    false => format!(
                        "In the list of what was found, confirm there is no heading `{name}`. It is that list being asked about and no other — the tree beside it draws files this screen was not asked to look in."
                    ),
                }
            },
            (Domain::Files, "listed") => match present(with) {
                true => format!(
                    "In {}, confirm \"{}\" is one of the rows.",
                    section(with)?,
                    req(with, "name")?
                ),
                false => format!(
                    "In {}, confirm \"{}\" is not among the rows. It is that section being asked about and no other — and a section the screen draws nowhere holds nothing either.",
                    section(with)?,
                    req(with, "name")?
                ),
            },
            // The number over one of git's lists. **The number and never the word beside it**: the
            // word is the interface's own and is drawn in whatever language the machine is set to,
            // and the digits are the same in all of them.
            //
            // It is also read off the heading rather than by counting the rows, which is said out
            // loud: most of a long list is out of the document, so an operator who counted what they
            // could see would answer a different question and answer it wrong.
            (Domain::Files, "counted") => {
                let n = count(with, "count")?;
                let named = with.get("section").and_then(|v| v.as_str()).unwrap_or("");
                if !matches!(named, "changes" | "staged" | "conflicts") {
                    return Err(format!(
                        "assert `counted` reads the number over one of git's three lists — changes, staged or conflicts — and `{named}` is not one of them. Nothing else on this face draws a heading with a count in it, so a road asking for one there is asking for something the screen has not got"
                    ));
                }
                let which = section(with)?;
                // The one list that draws its number even at nought. The other two draw one only
                // where there is something to count, so their nought is a heading with no number on
                // it at all.
                let draws_nought = named == "conflicts";
                match (n, draws_nought) {
                    (0, false) => format!(
                        "Over {which}, confirm the heading carries no number at all — just the word. Do not count the rows: the number is what is being read, and an empty list is a heading with none."
                    ),
                    (n, _) => format!(
                        "Over {which}, confirm the heading carries the number {n}. Read that number rather than counting the rows — a long list has most of itself out of the document, so what can be counted on the screen is not what this asks. The word beside the number is the machine's own language and is no part of the reading."
                    ),
                }
            }
            // Whether git has a merge open, which the band is drawn from. It is read apart from the
            // list of conflicts on purpose: the band outlives the list.
            (Domain::Files, "merging") => match present(with) {
                true => "Under the line naming the branch, confirm the band saying a merge is underway is drawn — it is there whether or not anything is left in the list of conflicts below.".to_string(),
                false => "Under the line naming the branch, confirm no band says a merge is underway.".to_string(),
            },
            // What is left in one conflicted file, and the press that stands where the count stops.
            (Domain::Files, "marks") => match count(with, "n")? {
                0 => format!(
                    "In the list of conflicts, confirm the row \"{}\" no longer carries a count of what is left, and offers the way to declare it settled instead.",
                    req(with, "name")?
                ),
                n => format!(
                    "In the list of conflicts, confirm the row \"{}\" counts {n} of git's marks still standing in the file.",
                    req(with, "name")?
                ),
            },
            // Which branch the line at the top of git's half names.
            (Domain::Files, "on-branch") => match present(with) {
                true => format!(
                    "At the top of the half of the panel that is git's, confirm the line naming the branch says \"{}\".",
                    req(with, "name")?
                ),
                false => format!(
                    "At the top of the half of the panel that is git's, confirm the line naming the branch does not say \"{}\".",
                    req(with, "name")?
                ),
            },
            // git's own words, wherever on this half they landed. They are read as git wrote them, so
            // the words a road looks for are English however the interface around them is drawn.
            //
            // The place is left out on purpose. A door's refusal is drawn under the branch line, and
            // on a folder git would not answer about there is no branch line — the same sentence is
            // in the frame that says so. An operator told to look under a line that is not there
            // reads that as a build that lost the sentence.
            (Domain::Files, "git-said") => match present(with) {
                true => format!(
                    "In the half of the panel that is git's, confirm what git wrote is on the screen and carries \"{}\".",
                    req(with, "shows")?
                ),
                false => format!(
                    "In the half of the panel that is git's, confirm nothing on the screen carries \"{}\".",
                    req(with, "shows")?
                ),
            },
            // One row of the list of what is put aside, read while that list is standing. The line
            // is git's own sentence about where the stash was made, so the words a road looks for
            // are English whatever language the interface around them is in.
            (Domain::Files, "stashed") => match present(with) {
                true => format!(
                    "On the list of what is put aside, confirm one of the rows carries \"{}\".",
                    req(with, "shows")?
                ),
                false => format!(
                    "On the list of what is put aside, confirm no row carries \"{}\".",
                    req(with, "shows")?
                ),
            },
            // git's own text, drawn line by line. A line is found by the characters it is written
            // with, mark and all, because nothing here rewrites what a diff says.
            //
            // **What is drawn there may be several patches**, one per path picked out and each under
            // its own name, so the reading is taken across the whole of the column rather than on
            // the first of them.
            (Domain::Files, "patch") => match present(with) {
                true => format!(
                    "In the column across the panes, confirm the line \"{}\" stands somewhere in what is drawn there, scrolling through every patch on it.",
                    req(with, "shows")?
                ),
                false => format!(
                    "In the column across the panes, confirm the line \"{}\" is nowhere in what is drawn there, scrolling through every patch on it.",
                    req(with, "shows")?
                ),
            },
            // The two numbers beside the branch's name, each read as its own mark: an up mark for
            // what is recorded here and not on the other side, a down mark for the other way round.
            //
            // Zero is the absence and is said as one. The face draws a number only where there is
            // one, so an operator told to confirm a `0` would be hunting for something the screen
            // never puts there — which reads on the manifest exactly like a build that lost the
            // count.
            (Domain::Files, "ahead") => match count(with, "count")? {
                0 => "Beside the branch's name in the half of the panel that is git's, confirm there is no up mark and no number with it — nothing here is waiting to be sent.".to_string(),
                n => format!(
                    "Beside the branch's name in the half of the panel that is git's, confirm the up mark reads \"↑{n}\" — {} recorded here and not on the other side.",
                    counted("commit", n)
                ),
            },
            (Domain::Files, "behind") => match count(with, "count")? {
                0 => "Beside the branch's name in the half of the panel that is git's, confirm there is no down mark and no number with it — nothing on the other side is waiting to come in.".to_string(),
                n => format!(
                    "Beside the branch's name in the half of the panel that is git's, confirm the down mark reads \"↓{n}\" — {} on the other side and not here.",
                    counted("commit", n)
                ),
            },
            // The two halves of the question the window has put up. The line at the top is this
            // side's and carries the call that is waiting inside it; the words under it are git's
            // own, and the instruction says so — an operator who expected Amenbo's phrasing would
            // read a faithful sentence as a wrong one.
            (Domain::Files, "ask-doing") => match present(with) {
                true => format!(
                    "On the question the window has put up, confirm the line at the top names \"{}\" as what is waiting for an answer. The sentence around it is the interface's own, in whatever language the machine is set to; the call's name is not translated.",
                    req(with, "shows")?
                ),
                false => format!(
                    "On the question the window has put up, confirm the line at the top does not name \"{}\".",
                    req(with, "shows")?
                ),
            },
            (Domain::Files, "ask-asked") => match present(with) {
                true => format!(
                    "On the question the window has put up, confirm the words under that line carry \"{}\" — they are git's own sentence, drawn as git wrote it, so they are English however the rest of the window is drawn.",
                    req(with, "shows")?
                ),
                false => format!(
                    "On the question the window has put up, confirm the words under that line do not carry \"{}\".",
                    req(with, "shows")?
                ),
            },
            // Whether the box hides what goes into it. Read after something has been typed, since an
            // empty box hides nothing either way.
            (Domain::Files, "ask-hidden") => match present(with) {
                true => "On the question the window has put up, confirm the box draws what was typed as dots rather than as the characters themselves.".to_string(),
                false => "On the question the window has put up, confirm the box draws what was typed as the characters themselves rather than as dots.".to_string(),
            },
            // And whether the offer to keep the answer is on it at all.
            (Domain::Files, "ask-keep") => match present(with) {
                true => "On the question the window has put up, confirm there is a box to tick offering to keep the answer on this machine, with a line under it saying where it goes.".to_string(),
                false => "On the question the window has put up, confirm there is no box to tick offering to keep the answer — the question has nothing whole enough to keep.".to_string(),
            },
            (Domain::Files, "read-as") => match present(with) {
                true => format!(
                    "On the row the open file is named on, confirm what says how it was read now names \"{}\".",
                    req(with, "encoding")?
                ),
                false => format!(
                    "On the row the open file is named on, confirm what says how it was read does not name \"{}\".",
                    req(with, "encoding")?
                ),
            },
            // A picture is read for the words drawn in it, which is the one thing about a redrawn
            // picture a shot can carry: what a road wants to know is that the bytes on screen are the
            // new bytes, and two pictures that say different words answer that where two that differ
            // only in their pixels would need an eye. A PDF's page is read on the same terms — it is
            // drawn into the panel as an image of itself, and its words are inside it.
            (Domain::Files, "reading") if picture(with) => match present(with) {
                true => format!(
                    "Confirm what is drawn in the panel has \"{}\" written across it.",
                    req(with, "shows")?
                ),
                false => format!(
                    "Confirm what is drawn in the panel does **not** have \"{}\" written across it.",
                    req(with, "shows")?
                ),
            },
            (Domain::Files, "reading") if with.contains_key("as") => match form(with, "as")? {
                "source" => format!(
                    "Confirm the opened file shows \"{}\" as the text it is: the words stand in one plain size with the marks around them — a hash before a heading, and whatever else the file was written with — visible as characters.",
                    req(with, "shows")?
                ),
                _ => format!(
                    "Confirm the opened file shows \"{}\" as what the text says: no hash before it, and drawn as the heading it marks rather than in the size of the lines below.",
                    req(with, "shows")?
                ),
            },
            // Said of what the column has open rather than of a file, because the tab it is on may be
            // the draft page — which is not one, and has no name a road could have opened it by. The
            // two forms above stay a file's: what they are about is Markdown drawn one way or the
            // other, and the page is written on rather than read.
            (Domain::Files, "reading") => match present(with) {
                true => format!(
                    "Confirm what the panel has open shows \"{}\" — the words that are in it.",
                    req(with, "shows")?
                ),
                false => format!(
                    "Confirm \"{}\" is nowhere on the screen — what the panel has open did not put those words on it.",
                    req(with, "shows")?
                ),
            },
            // The words a preview draws out of an attachment, read under the row that names the file.
            // What is looked for is the line the operator was asked to put in that file, which is the
            // one thing on that part of the pane neither the interface nor the record wrote — so a
            // reading that finds it found the bytes coming back out of the store and onto the screen.
            (Domain::Attachment, "preview") => match present(with) {
                true => format!(
                    "Open the record \"{}\", find the attachment \"{}\" on it, and confirm the preview drawn under that row shows \"{}\".",
                    self.target_label(with),
                    req(with, "file")?,
                    req(with, "shows")?
                ),
                false => format!(
                    "Open the record \"{}\", find the attachment \"{}\" on it, and confirm \"{}\" is nowhere under that row.",
                    self.target_label(with),
                    req(with, "file")?,
                    req(with, "shows")?
                ),
            },
            // What git says about a row. The mark is named by the state rather than by the colour, so
            // the eye is told what to look for in words that outlive a palette.
            (Domain::Files, "row-mark") => match present(with) {
                true => format!(
                    "In {}, confirm the row \"{}\" is drawn in the colour this build gives to {} — a colour and not a word, so read it against the rows beside it that git says nothing about.",
                    section(with)?,
                    req(with, "name")?,
                    mark(with)?
                ),
                false => format!(
                    "In {}, confirm the row \"{}\" wears no colour of its own — it is drawn like the rows git says nothing about, and not in the colour that would say it is {}.",
                    section(with)?,
                    req(with, "name")?,
                    mark(with)?
                ),
            },
            // Either column can be the one that says it: the tree in the rail says a folder has gone
            // and the reading column says a file will not open, and the roads that read these lines
            // are about what was said rather than about which side of the panes said it.
            (Domain::Files, "says") => match present(with) {
                true => format!("Confirm what is drawn beside the panes says {}.", note(with)?),
                false => format!("Confirm what is drawn beside the panes does not say {}.", note(with)?),
            },
            // The line a stopped carry ends at, which comes up at the foot of the window and goes on
            // its own. The step is read rather than done, and the reading has to be made while the
            // line is still there — so the instruction says when to look rather than leaving it to be
            // found after the fact.
            //
            // An eye's, though the row's name is written on the line: that same name is on the tree
            // behind it, standing where the carry was made from. A reading of the shot would find it
            // there and pass a build that said nothing at all, which is the one thing this step
            // exists to catch.
            (Domain::Files, "stopped") => match present(with) {
                true => format!(
                    "Watch the foot of the window as the step above is made: confirm a line comes up there naming \"{}\" and saying {}. It goes on its own after a few seconds and a press takes it away sooner, so read it where it stands rather than looking for it afterwards.",
                    req(with, "name")?,
                    why(with)?
                ),
                false => format!(
                    "Watch the foot of the window as the step above is made: confirm nothing comes up there about \"{}\". The whole of the carry arrived, so there is nothing for that line to be about.",
                    req(with, "name")?
                ),
            },
            // The keeping, read rather than pressed. Where `save` names the control by what it does,
            // this one asks whether it would do it — and the answer is in how it is drawn, so the line
            // asks the operator to say what they saw.
            (Domain::Files, "save-shut") =>
                "In the row above the text — beside the file's name — confirm the way the panel offers to keep what was typed is standing there and will not take a press. It is drawn, and drawn shut: there is still something typed that has not been kept, so the control is not saying there is nothing to save. What tells a shut control from one that would take the hand is how it is drawn, so say what you saw."
                    .to_string(),
            // The row of tabs, read as a whole and in order. The draft page is left out of the list a
            // road writes: it is always the first of them and it is named in the interface's own
            // words, so what a road can say is which files stand after it.
            (Domain::Files, "tabs") => format!(
                "In the row of tabs above the file, confirm the tabs standing after the draft page's are exactly these, in this order and with no others among them:{}. Scroll the row sideways where it does not all fit — it scrolls and never wraps, so a tab off its end is still one of them.",
                names(with, "names")?
            ),
            // The mark on one of those tabs. What it is drawn as belongs to the theme, so it is named
            // by what it says rather than by its shape — and it is read on the tab named, because the
            // mark belongs to the file and not to whichever tab the reader is standing on.
            (Domain::Files, "tab-unsaved") => match present(with) {
                true => format!(
                    "In the row of tabs above the file, confirm the tab named \"{}\" carries a mark saying it is holding something that has not been saved. Rest on it where the mark alone does not say so: what the mark is drawn as belongs to the theme, and what it means is written out there.",
                    req(with, "name")?
                ),
                false => format!(
                    "In the row of tabs above the file, confirm the tab named \"{}\" carries no mark about anything unsaved — the name stands alone, beside the cross that closes it.",
                    req(with, "name")?
                ),
            },
            // The screen the two texts are on, read as a pair. Which side is which is the whole of
            // what is asked: the two are named above them on the screen, and a face that drew them
            // the wrong way round would have a reader keep the copy they meant to throw away.
            (Domain::Files, "compared") => format!(
                "On the screen putting the two texts side by side, confirm the side named as the disk's holds \"{}\" and the side named as yours holds \"{}\".",
                req(with, "theirs")?,
                req(with, "mine")?
            ),
            // What the hand-over left. Every one of the three is a `Review`, and for the same reason:
            // what settles it is not on Amenbo's window, which is the window the run shoots. The
            // operator standing at the screen is the one who saw it, so the line asks them for it.
            (Domain::Files, "handed-over") => match door(with)? {
                "usual" => "Confirm the machine took the file: the menu has gone, something came forward with the file open in it, and Amenbo drew nothing about the hand-over. Which application came forward, and what it does with the file, is not this road's — go no further than something having opened. The shot is of Amenbo's own window rather than of what came forward, so say what you saw."
                    .to_string(),
                "pick" => "Confirm something to choose an application from is on the screen. Which shape it takes belongs to the machine — on some it is a list of applications drawn where the menu was, on others the operating system's own chooser — and either one is right: what is read here is that a choice arrived, never who drew it. Leave it without choosing, and say which of the two you saw."
                    .to_string(),
                _ => "Confirm the file manager came forward with the file standing out in the folder it is in. Go no further into it — that the file reached it is the whole of this reading — and, the shot being of Amenbo's own window, say what you saw."
                    .to_string(),
            },
            // What the window says is on. `on` is the one field of that listing a screen answers:
            // the rest of it is the shape a terminal reads, and a road asking for one of those
            // here is asking the operator to read JSON off a picture.
            (Domain::Store, "skin-list") => match req(with, "field")? {
                "on" => match with.get("equals").and_then(|v| v.as_str()) {
                    Some(name) => format!(
                        "In the appearance part of Amenbo's own settings, confirm the skin shown as the one on is \"{name}\"."
                    ),
                    None => "In the appearance part of Amenbo's own settings, confirm no skin is shown as on — what is chosen is the entry standing for none of them.".to_string(),
                },
                other => return Err(format!(
                    "`skin-list` reads `{other}` off a listing, and a screen has no such listing to read: this face answers for `on` alone"
                )),
            },
            // ---- automation on screen ----------------------------------------------------------
            // A definition on the list. `placements` is the second half of what a row is read for —
            // what this is, and whether anything is built onto it yet.
            (Domain::Automation, "listed") => match present(with) {
                true => format!(
                    "On the automations tab, confirm a row for \"{}\" is listed{}{}.",
                    // A road that has just renamed one says what it wrote, and that is what the row
                    // now reads — so it wins over the name the binding was made under.
                    arg_str(with, "name").map(str::to_string).unwrap_or_else(|| self.target_label(with)),
                    match with.get("placements") {
                        Some(_) => format!(", saying {} actions are placed on it", count(with, "placements")?),
                        None => String::new(),
                    },
                    // Archived rows are folded at the end of the list, under their count, so a road
                    // reading one opens that fold first.
                    match with.get("archived").and_then(|v| v.as_bool()) {
                        Some(true) => ", in the fold of archived ones at the end of the list (open the fold to read it)",
                        Some(false) => ", among the rows in use rather than in the fold of archived ones",
                        None => "",
                    }
                ),
                false => format!(
                    "On the automations tab, confirm no row for \"{}\" is listed.",
                    arg_str(with, "name").map(str::to_string).unwrap_or_else(|| self.target_label(with))
                ),
            },
            // A library action's row. The number beside it is counted in automations and not in
            // placements, which is the whole reason a road reads it: it says how far a rewrite
            // carries.
            (Domain::Automation, "action-listed") => format!(
                "On the actions tab, confirm a row for \"{}\" is listed{}{}{}{}.",
                self.target_label(with),
                match with.get("used_by") {
                    Some(_) => format!(", saying {} automations use it", count(with, "used_by")?),
                    None => String::new(),
                },
                // How many steps it holds, in its own column. None is drawn in words rather than as
                // a zero, the way the count of automations is.
                match with.get("steps") {
                    Some(_) => match count(with, "steps")? {
                        0 => ", saying it holds no steps yet".to_string(),
                        n => format!(", saying it holds {n} steps"),
                    },
                    None => String::new(),
                },
                // The line under the name is the note's first one, and no line at all where there is
                // no note — which is what a road writing `""` is asking for.
                match arg_str(with, "note") {
                    Some("") => ", with no line under its name".to_string(),
                    Some(note) => format!(", reading \"{note}\" under its name"),
                    None => String::new(),
                },
                match arg_str(with, "reach") {
                    Some("device") => ", and that it is marked as global",
                    Some("project") => ", and that it is marked as this project's",
                    Some(other) => return Err(format!("`reach` does not know `{other}` — it is device / project")),
                    None => "",
                }
            ),
            // The sentence a refused move left under the row: it names each automation of another
            // project that places the action, so the one the road placed it on is a name to find.
            (Domain::Automation, "scope-refusal-names") => format!(
                "Under the row for \"{}\", confirm the refusal names the automation \"{}\" as one that places it.",
                self.target_label(with),
                {
                    let name = req(with, "names")?;
                    self.labels.get(name).cloned().unwrap_or_else(|| format!("<{name}>"))
                }
            ),
            // A row of the list the sidebar opens, naming the project it is in.
            (Domain::Automation, "every-listed") => format!(
                "On the automations tab the sidebar opened, confirm a row for \"{}\" is listed, naming the project \"{}\".",
                self.target_label(with),
                self.key_label(with, "project")
            ),
            // The build screen of a definition a run is going on — an automation's or an action's,
            // whichever the road has open. The band names the run, and the definition under it still
            // takes writes; once the run is over the band is gone.
            (Domain::Automation, "held-by") => match present(with) {
                true => match with.contains_key("target") {
                    true => "On the build screen, confirm a band is drawn over the picture, saying this run is using it, with a press that opens its pane and one mark whose list holds the moves its state has — the pause at the end of the action, the pause once the task is over and force-cancel for a run going, resume and cancel for a paused one. Confirm the definition still takes writes under it: the lines on the picture offer a box to put in, and the fields in the panel a box opens can be changed.".to_string(),
                    false => return Err("`held-by` names the run its band says — give it `target`, or say `present: false`".to_string()),
                },
                false => "On the build screen, confirm no band over the picture says a run is using it.".to_string(),
            },
            // The note a refused press leaves over the running tab's rows. Which automation it names is
            // the road's, and why is said as the launch check's reason, which the note lists.
            (Domain::Automation, "not-ready-note") => format!(
                "On the running tab, confirm a note over the rows says \"{}\" is not ready to start{}.",
                self.target_label(with),
                match arg_str(with, "reason") {
                    Some(reason) => format!(", and that one of the reasons it gives is {}", launch_reason(reason)?),
                    None => String::new(),
                }
            ),
            // A built-in opened to be read. What it declares is listed as names on its rows, and the
            // rows are the whole of it: nothing on the screen writes, so the way back is the one press.
            (Domain::Automation, "builtin-read") => {
                let builtin = builtin_words(req(with, "builtin")?)?;
                let rows = |key: &str, row: &str| -> Result<String, String> {
                    match with.get(key) {
                        None => Ok(String::new()),
                        Some(_) => {
                            let listed = builtin.listed(with, key)?;
                            Ok(format!(", the row for {row} listing{listed}"))
                        }
                    }
                };
                format!(
                    "Confirm the screen reading {} is open, every word of it in the interface's language: its name over it, what it does beside the chip marking it as built-in, and the lock saying it is not changed there{}{}{}. Confirm nothing on it can be written in or pressed but the button that goes back.",
                    builtin.called,
                    rows("settings", "settings")?,
                    rows("exits", "ways out")?,
                    match with.get("used_by") {
                        Some(_) => match count(with, "used_by")? {
                            0 => ", saying no automation runs it".to_string(),
                            n => format!(", saying it is run by {}", counted("automation", n)),
                        },
                        None => String::new(),
                    }
                )
            }
            // A role's picture marks no box as its start: its round is drawn from the box its waiting
            // tasks are taken by. A road asking for the mark is refused rather than told to find it.
            (Domain::Automation, "pictured") if with.contains_key("entry") => return Err(
                "a role's picture marks no box as its start — leave `entry` out".to_string(),
            ),
            // One box, and the mark it may wear. The mark is drawn as colour — an outline round the
            // whole — so a road naming it is asking an eye rather than a reading.
            (Domain::Automation, "pictured") => match present(with) {
                true => format!(
                    "In the build screen's picture, confirm {} is drawn{}.{}",
                    box_named(with, "name", "builtin")?,
                    match step_mark(with, "unfed")? {
                        Some(true) => ", outlined in the colour that says a required input has nothing reaching it, with a warning mark and the count of such inputs beside its name — resting the pointer on the mark names that input",
                        Some(false) => ", and that it is not outlined in the colour that says a required input has nothing reaching it, and wears no warning mark beside its name",
                        None => "",
                    },
                    builtin_note(with, "builtin")
                ),
                false => format!(
                    "In the build screen's picture, confirm {} is not drawn.{}",
                    box_named(with, "name", "builtin")?,
                    builtin_note(with, "builtin")
                ),
            },
            // A line leaving one box, and what is written along it: the way out's own name, and
            // where leaving by it goes. `present: false` is the line taken away — nothing said about
            // where that way out goes, which names no end because there is none.
            (Domain::Automation, "line-pictured") if !present(with) => match (arg_str(with, "to").or(arg_str(with, "to_builtin")), arg_str(with, "ends")) {
                // Nothing decided is drawn, not left out: a dashed line going to no
                // box, ending in the press that puts the next box on.
                (None, None) => format!(
                    "In the build screen's picture, confirm the line leaving {} by {} is drawn dashed, going on to no box and with nothing written at its foot about where it goes, and that it ends in the button that puts the next box on — the next action on an automation's picture, the next step on an action's, its words written in the interface's language.{}",
                    box_named(with, "from", "from_builtin")?,
                    way_out_of(with, "from_builtin")?,
                    builtin_note(with, "from_builtin")
                ),
                _ => return Err(
                    "a line that is not drawn goes nowhere — leave `to`, `to_builtin` and `ends` out of it".to_string(),
                ),
            },
            (Domain::Automation, "line-pictured") => format!(
                "In the build screen's picture, confirm a line leaves {} by {}, {}.{}",
                box_named(with, "from", "from_builtin")?,
                way_out_of(with, "from_builtin")?,
                // A built-in it goes on to is named by its key (`BUILTIN_WORDS`).
                match (
                    match (arg_str(with, "to"), arg_str(with, "to_builtin")) {
                        (Some(_), Some(_)) => return Err("a line goes on to one box — `to` or `to_builtin`, not both".to_string()),
                        (to, None) => to.map(|to| format!("the box \"{to}\"")),
                        (None, Some(key)) => Some(format!("the box of {}", builtin_words(key)?.called)),
                    }
                    .as_deref(),
                    arg_str(with, "ends"),
                ) {
                    (Some(to), None) => format!("going on to {to}"),
                    (None, Some("done")) => "and that what is written at its foot says the run ends".to_string(),
                    (None, Some("halt")) => "and that what is written at its foot says the run stops and calls a person".to_string(),
                    (None, Some("exit")) => format!("going into the output {} in the output frame under the picture", action_output(with)),
                    (None, Some(other)) => return Err(format!("`ends` does not know `{other}` — it is done / halt / exit")),
                    _ => return Err(
                        "a line goes on to a box (`to`, or `to_builtin`) or ends the run (`ends`), never both and never neither"
                            .to_string(),
                    ),
                },
                builtin_note(with, "from_builtin")
            ),
            // An action's build screen standing over its automation. What holds it there is the
            // backdrop, so the tabs, the sidebar and "＜" "＞" are pressed to see that nothing comes of
            // it — and a press outside and Escape, since neither may close it. The mark saying it is
            // still being made is the interface's own words, so the whole is an eye's.
            (Domain::Automation, "action-over") => format!(
                "Confirm the action build screen for \"{}\" stands over the automation's build screen, with the automation still behind it. {} Press a tab of the automations screen, an item in the sidebar, and \"＜\" and \"＞\" at the top left, and confirm none of them does anything. Press outside the screen over the automation and press Escape, and confirm it stays open.",
                req(with, "name")?,
                match step_mark(with, "draft")? {
                    Some(true) => "Confirm its head carries the mark saying the action is still being made, that its foot holds the button that stops making it and the button that saves it and goes back, and that there is neither a button going back to the automation nor one opening it full screen.",
                    Some(false) => "Confirm its head carries no mark saying the action is still being made, that it holds the button going back to the automation, named after it, and the one opening it full screen, and that its foot holds neither of the two buttons that finish or stop making it.",
                    None => "",
                }
            ),
            // The dashed outline around the boxes one task is worked by. What it is drawn with is a
            // broken line and nothing else — no fill, no colour — so it is an eye's.
            (Domain::Automation, "lap-pictured") => format!(
                "In the build screen's picture, confirm a dashed outline is drawn around the boxes reached from \"{}\", with the word for one task's span written over it.",
                req(with, "head")?
            ),
            // One row of the panel, read.
            (Domain::Automation, "panel-shows") => match (arg_str(with, "value"), step_mark(with, "on")?) {
                (Some(value), _) => format!(
                    "In the panel showing what the pressed box holds, confirm {} reads \"{value}\".",
                    step_words(req(with, "field")?)?
                ),
                // Whether a box is ticked is drawn and not written, so it is an eye's.
                (None, Some(on)) => format!(
                    "In the panel showing what the pressed box holds, confirm {} is {}.",
                    step_box(req(with, "field")?)?,
                    if on { "ticked" } else { "clear" }
                ),
                (None, None) => format!(
                    "In the panel showing what the pressed box holds, confirm {} is drawn.",
                    step_field(req(with, "field")?)?
                ),
            },
            // One cell of the table of every step's agent and model, which the "Agent and model" card on
            // the "Roles" tab opens. The ● and the muted colour are drawn, not written, so whether the
            // step chose the value itself is an eye's.
            (Domain::Automation, "carrier-shows") => {
                let column = carrier_column(req(with, "field")?)?;
                let mark = match step_mark(with, "marked")? {
                    Some(true) => ", in the colour of a value the step chose itself, with ● beside it",
                    Some(false) => ", drawn muted with no ● beside it — a value the step falls back to rather than one it chose",
                    None => "",
                };
                let row = req(with, "step")?;
                match arg_str(with, "value") {
                    Some(value) => format!(
                        "On the automation's build screen, on its \"Roles\" tab, open the table listing who carries out each step by pressing \"Overridden by steps: …\" on the \"Agent and model\" card, unless it is open already. In that table, confirm the row for \"{row}\" reads \"{value}\" in its {column} column{mark}."
                    ),
                    None => format!(
                        "On the automation's build screen, on its \"Roles\" tab, open the table listing who carries out each step by pressing \"Overridden by steps: …\" on the \"Agent and model\" card, unless it is open already. In that table, confirm there is a row for \"{row}\" and that its {column} column is filled in{mark}."
                    ),
                }
            }
            // What the build screen's head says: the start press, and under it what keeps it from being
            // pressed — which is where a half-built definition is named as such.
            // A road names core's own code for the reason, so what it walks is the refusal rather
            // than a sentence the interface owns.
            (Domain::Automation, "launch") => match (req_bool(with, "ready")?, arg_str(with, "reason")) {
                (true, _) => "On the build screen's head, confirm the button that starts a run can be pressed, and that no reason is listed under the head."
                    .to_string(),
                (false, None) => "On the build screen's head, confirm the button that starts a run cannot be pressed, and that the reasons it cannot are listed under the head."
                    .to_string(),
                // A reason named, either way round. **The absent half is the one a road walks after
                // fixing something**: the list is read once and drawn from what core answers, so a
                // build that had kept the first answer would still be listing what is no longer in
                // the way — and a road that only ever asked for a reason to be there could not
                // catch it.
                (false, Some(reason)) => format!(
                    "On the build screen's head, confirm the button that starts a run cannot be pressed, and that {} of the reasons listed under the head is {}{}{}{}.",
                    match present(with) {
                        true => "one",
                        false => "none",
                    },
                    launch_reason(reason)?,
                    match arg_str(with, "box") {
                        Some(named) => format!(", naming \"{named}\""),
                        None => String::new(),
                    },
                    match arg_str(with, "at") {
                        Some(at) => format!(" and \"{at}\" on it"),
                        None => String::new(),
                    },
                    // A reason about one box is a press that opens it; the ones about the automation as
                    // a whole are a line to read, and a click on one opens nothing.
                    match step_mark(with, "pressable")? {
                        Some(true) => ", and that its line is a press, with the word saying it is seen on the picture after it",
                        Some(false) => ", and that its line is not a press: nothing after it says it is seen on the picture, and clicking it opens nothing",
                        None => "",
                    }
                ),
            },
            // The pane a run is drawn in — its launch's. Its header is the launch's alone, with no row of
            // any one run under it (`app/src/talk/nameplate.ts`'s `headed`): a run is read
            // off its seat among the desks (`app/src/shell/RunPicture.tsx`'s `SeatRow`) — the task on
            // its first line, and on the second its number, written "#" and the number, and the step
            // it is on, by its name alone. A run that has ended has left its seat, so the road reads that
            // it is gone, and which step it ended on is the tab's to say (`run-row`); `step` and `task`
            // are not read for it. How many tasks into the run it is is drawn nowhere on the pane now.
            // `label` reads a pane's name and nothing else, which is why this one is here.
            (Domain::Automation, "run-pane") => match present(with) {
                // A road that bound no run — its start waited for a task (`start` with `waits`) — reads
                // the one launch's pane it stood, and the run that came to it since.
                true => {
                    if with.contains_key("nth") {
                        return Err("`nth` was said on the run's row under the header, which a launch's pane no longer draws".to_string());
                    }
                    let number = match with.contains_key("target") {
                        true => "this run's own number",
                        false => "the number of the run it opened",
                    };
                    let state = arg_str(with, "state");
                    let seat = match state {
                        Some("completed" | "canceled" | "failed") => format!(
                            ". Confirm no seat on the desks of its roles carries {number} any more: a run that has ended leaves its seat"
                        ),
                        _ => format!(
                            ". On the desks of its roles — pressing \"← Back to the roles\" first where the pane is on a terminal — confirm a seat whose second line starts with {number}, written \"#\" and the number, followed by which step it is on{}{}",
                            // The seat names the step by its own name, with no action beside it.
                            match arg_str(with, "step") {
                                Some(step) => format!(" (\"{step}\", and no action name with it)"),
                                None => String::new(),
                            },
                            // The first line is empty while the run is on no task, so a road that names
                            // none says nothing of it.
                            match with.get("task") {
                                Some(_) => format!(", and whose first line names the task it is working (\"{}\")", self.labels
                                    .get(with.get("task").and_then(|v| v.as_str()).unwrap_or(""))
                                    .cloned()
                                    .unwrap_or_else(|| "<the task>".to_string())),
                                None => String::new(),
                            },
                        ),
                    };
                    format!(
                        "In the workspace, confirm a pane is standing for {}, headed with the chip saying it is automatic and the automation's name, with no row of any one run under that header{seat}{}.",
                        match with.contains_key("target") {
                            true => "the launch this run is a seat of",
                            false => "the launch",
                        },
                        pane_state(state)?
                    )
                }
                // Where the road bound no run, there is none to speak of: what it is saying is that
                // the press it just made stood nothing up.
                false => match with.contains_key("target") {
                    true => "In the workspace, confirm no pane is standing for this run.".to_string(),
                    false => "In the workspace, confirm the press stood no new pane up.".to_string(),
                },
            },
            // Which face the pane's body is turned to, and on the roles which desk stands and what it
            // says. Whether a role is a desk or on the bar is an eye's, so the line asks for the desk to
            // be looked at rather than read. Nothing on the row turns the face: a seat pressed does, and
            // the bar over a seat's terminal turns it back (`app/src/shell/RunPicture.tsx`), as another
            // round starting once the round in front is over does (`app/src/shell/WorkspaceFace.tsx`).
            (Domain::Automation, "run-roles") => match req(with, "face")? {
                "roles" => {
                    let mut line = "In the workspace, confirm the body of the pane this run is drawn in is the desks of its roles rather than a terminal, with no bar saying \"← Back to the roles\" standing in it".to_string();
                    if let Some(desk) = arg_str(with, "desk") {
                        line.push_str(&format!(". Confirm a desk named \"{desk}\" stands there"));
                        if let Some(step) = arg_str(with, "step") {
                            line.push_str(&format!(", with a seat saying the step \"{step}\" and how long its round has run"));
                        }
                    } else if let Some(step) = arg_str(with, "step") {
                        line.push_str(&format!(". Confirm the desk standing there has a seat saying the step \"{step}\" and how long its round has run"));
                    }
                    line.push('.');
                    line
                }
                "terminal" => "In the workspace, confirm the body of the pane this run is drawn in is a terminal — or the card of the built-in under way — rather than the desks of its roles, with a bar over it carrying \"← Back to the roles\", the name of this run's role and its seat.".to_string(),
                other => return Err(format!("`face` does not know `{other}` — it is roles / terminal")),
            },
            // What keeps a launch's role waiting, read off the role on the bar of the launch's pane
            // (`app/src/shell/RunPicture.tsx`, `RunRoles`). Only the tasks a person has to do something
            // for are counted, in one line per role, and only how many: which value or decision holds
            // them is not listed, and the line is not pressed.
            (Domain::Automation, "held-back") => format!(
                "In the workspace, in the pane standing for this automation's launch, on the bar of its roles under the desks, confirm that one role's line carries, after its name and headcount, \"Tasks waiting for a person: {}\" as plain text with nothing to press, and that no task is listed one by one under it.",
                count(with, "tasks")?
            ),
            // The header of the launch's pane (`app/src/shell/LaunchHead.tsx`). Where the launch stands
            // is said by the chip after its name and by which moves are drawn: a launch going has the
            // pause, the pause's cancel or the resume beside "Stop", and one that has ended has none. It
            // says nothing of any one run and counts no one at work: that is the roles'.
            // A pause asked for is `pausing` while a seat still works its task — the chip then counts the
            // seats stopped (`stopped` of `seats`, both or neither) — and `paused` once every seat has.
            (Domain::Automation, "launch-head") => {
                if with.contains_key("working") || with.contains_key("of") {
                    return Err("the header counts no one at work — read a role's count with `launch-role`".to_string());
                }
                let state = req(with, "state")?;
                let counts = match (with.contains_key("stopped"), with.contains_key("seats")) {
                    (false, false) => None,
                    (true, true) if state == "pausing" => Some((count(with, "stopped")?, count(with, "seats")?)),
                    (true, true) => return Err("`stopped` and `seats` are read while a pause is taking hold — `state: pausing`".to_string()),
                    _ => return Err("`stopped` and `seats` are one phrase on the header — name both or neither".to_string()),
                };
                let said = match state {
                    "running" => "the chip after the automation's name says \"Running\", and that beside \"See the history\" its buttons are \"Pause\" and \"Stop\"".to_string(),
                    "pausing" => format!(
                        "the chip after the automation's name says \"Pausing: {} seats stopped\", and that beside \"See the history\" its buttons are \"Cancel the pause\", pressed, and \"Stop\"",
                        match counts {
                            Some((stopped, seats)) => format!("{stopped} / {seats}"),
                            None => "n / m".to_string(),
                        }
                    ),
                    "paused" => "the chip after the automation's name says \"Paused\" and nothing more, and that beside \"See the history\" its buttons are \"Resume\", pressed, and \"Stop\"".to_string(),
                    "ended" => "it carries the chip saying it is automatic, the automation's name and \"See the history\" and nothing else — no chip saying where the launch stands, and neither a pause, \"Resume\" nor \"Stop\"".to_string(),
                    other => return Err(format!("`state` does not know `{other}` on the launch's header — it is running / pausing / paused / ended")),
                };
                format!("In the workspace, on the header of the pane this run is drawn in — the top line of the pane, with no row of any one run under it — confirm {said}.")
            }
            // The pane of a launch with no run yet (`app/src/talk/layout.ts`'s `stoodForLaunch`), named by
            // its automation since there is no run to name it by. Its body is the roles, which stand on
            // the bar while none has a task; no seat's row, no terminal and no button to open one.
            (Domain::Automation, "launch-pane") => "In the workspace, confirm a pane is standing for this automation's launch, headed with the chip saying it is automatic, the automation's name and the chip saying \"Running\", with no row of a run under that header and no terminal or button to open one in it, and that its body is the roles of the launch — each role on the bar under the desks, by its name and its headcount.".to_string(),
            // One role of the launch, read off its desk (`app/src/shell/RunPicture.tsx`, `DeskView` and
            // `deskLetGo`): the count of seats working out of the headcount on its head, as "2 / 3" with
            // a square per seat beside it, the note of the seats still to go under it, and the tag a role
            // stopped after the task carries on the line under its head. The note is
            // drawn only while there is something to say, so a road that names the numbers is also
            // saying it is not there. The default headcount is said in the desk's "⋯" menu alone, beside
            // the stepper, with the way back to it where the two differ.
            (Domain::Automation, "launch-role") => {
                let role = req(with, "role")?;
                let headcount = match with.contains_key("headcount") {
                    true => Some(count(with, "headcount")?),
                    false => None,
                };
                let under_way = match with.contains_key("under_way") {
                    true => Some(count(with, "under_way")?),
                    false => None,
                };
                let held = with.get("held").and_then(|v| v.as_bool());
                let mut said: Vec<String> = Vec::new();
                match (under_way, headcount) {
                    (Some(u), Some(h)) => said.push(format!("its head says \"{u} / {h}\", with a square beside it for each seat")),
                    (None, Some(h)) => said.push(format!("the count on its head ends \"/ {h}\"")),
                    (Some(_), None) => return Err("`under_way` is read beside the headcount on the desk's head — name `headcount` too".to_string()),
                    (None, None) => {}
                }
                if with.contains_key("defined") {
                    let d = count(with, "defined")?;
                    let h = headcount.ok_or("`defined` is read against the headcount on the desk — name `headcount` too")?;
                    said.push(match d == h {
                        // A launch that has ended draws no menu, and its roles are back at the default.
                        true => format!("where its head has a \"⋯\" menu, that menu, opened, says \"Default: {d}\" beside the headcount and offers no \"Back to the default headcount\" (close the menu again with Escape)"),
                        false => format!("its \"⋯\" menu, opened, says \"Default: {d}\" beside the headcount of {h} and offers \"Back to the default headcount\" (close the menu again with Escape)"),
                    });
                }
                if with.contains_key("to_let_go") {
                    let k = count(with, "to_let_go")?;
                    match k {
                        0 => said.push("no note under its head counts seats still to go".to_string()),
                        _ if held == Some(true) => {
                            return Err("a role stopped after the task draws no note of the seats to go — read `to_let_go` at the terminal".to_string())
                        }
                        _ => {
                            let (Some(u), Some(h)) = (under_way, headcount) else {
                                return Err("the note of the seats to go says the runs under way and the headcount — name `under_way` and `headcount` too".to_string());
                            };
                            said.push(format!("a note under its head says \"Cutting {u} → {h}. Seats still to go as their tasks end: {k}\""));
                        }
                    }
                }
                match held {
                    Some(true) => said.push("the line under its head carries the tag \"Stop after the task\", and each seat at work says \"Stops after this task\"".to_string()),
                    Some(false) => said.push("no tag saying \"Stop after the task\" stands on the line under its head".to_string()),
                    None => {}
                }
                let said = match said.is_empty() {
                    true => "that it stands".to_string(),
                    false => said.join(", "),
                };
                format!("In the workspace, in the pane this run is drawn in, on the desk named \"{role}\", confirm {said}.")
            }
            // Read by typing, because the screen alone cannot say it: the last lines stay whether or
            // not the program is still there. The wait is the watch's look, a few seconds at most.
            (Domain::Automation, "run-pane-ended") => format!(
                "In the pane this run is drawn in, {TO_ITS_TERMINAL}, give it up to ten seconds after the run is over, then type `echo still-here` and press Return. Confirm the program in that pane has ended: its last lines are still on the screen, and nothing answers the line — no `still-here` comes back and no new prompt appears."
            ),
            // A row of the running tab. It draws every run this device is carrying, across projects,
            // so the row names the project as well as where the run has got to.
            (Domain::Automation, "run-row") => match present(with) {
                true => format!(
                    "On the running tab, confirm a row for this run is drawn, showing it is {}{}{}.",
                    row_state(req(with, "state")?)?,
                    match arg_str(with, "reason") {
                        Some(reason) => format!(", with the line under it saying {}", run_ending(reason)?),
                        None => String::new(),
                    },
                    match with.get("project") {
                        Some(_) => format!(", and naming the project \"{}\"", self.labels
                            .get(with.get("project").and_then(|v| v.as_str()).unwrap_or(""))
                            .cloned()
                            .unwrap_or_else(|| "<the project>".to_string())),
                        None => String::new(),
                    }
                ),
                false => "On the running tab, confirm no row for this run is drawn.".to_string(),
            },
            // A row of the history tab: the same line the running tab draws, once the run is over.
            // A failure is here only once acknowledged, so it is said as failed and nothing more.
            (Domain::Automation, "history-row") => match present(with) {
                true => format!(
                    "On the history tab, confirm a row for this run is listed, the chip beside its name saying it {}{}{}.",
                    match req(with, "state")? {
                        "completed" => "completed",
                        "failed" => "failed",
                        "canceled" => "was canceled",
                        other => return Err(format!(
                            "`state` does not know `{other}` on the history — it is completed / failed / canceled"
                        )),
                    },
                    match arg_str(with, "reason") {
                        Some(reason) => format!(", with the line under it saying {}", run_ending(reason)?),
                        None => String::new(),
                    },
                    match with.get("project") {
                        Some(_) => format!(", and naming the project \"{}\"", self.key_label(with, "project")),
                        None => String::new(),
                    }
                ),
                false => "On the history tab, confirm no row for this run is listed.".to_string(),
            },
            // The step the test run's pane stands on. Its head saying no agent is running, a built-in's
            // name and every way out's word are the interface's own, so the line hands them to an eye;
            // a road's word is what a reading is taken on (`expect`).
            (Domain::Automation, "test-pane") => {
                let at = with.get("step").and_then(|v| v.as_u64()).ok_or("`step` is which step, counted from 1")?;
                let total = with.get("total").and_then(|v| v.as_u64()).ok_or("`total` is how many steps the walk opened")?;
                let named = match (arg_str(with, "name"), arg_str(with, "builtin")) {
                    (Some(name), None) => format!("the step \"{name}\""),
                    (None, Some(key)) => builtin_words(key)?.called.to_string(),
                    _ => return Err("a step is named by `name`, or by `builtin` for a built-in's key — one of the two".to_string()),
                };
                // A built-in left without `exit` leaves by the done way out, said as what it is — the
                // interface draws its word in the machine's language.
                let exit = match (arg_str(with, "builtin"), arg_str(with, "exit")) {
                    (Some(key), None) => builtin_words(key)?.word(DONE_EXIT)?.to_string(),
                    _ => way_out_of(with, "builtin")?,
                };
                let mut said = format!(
                    "In the test run's pane, its head saying no agent is running, confirm it stands on step {at} of {total}, which is {named} and leaves by {exit}."
                );
                match arg_str(with, "prompt") {
                    Some(prompt) => said.push_str(&format!(" Confirm the prompt an agent would be started on carries \"{prompt}\" among what it is handed.")),
                    None => said.push_str(" Confirm it shows no prompt, since no agent would be started on it."),
                }
                // A built-in is its own box; a step inside an action is marked on the box the action
                // stands on, which the road names.
                match (arg_str(with, "builtin"), arg_str(with, "box")) {
                    (Some(_), Some(_)) => return Err("a built-in is its own box — `box` names the one an action's step is marked on".to_string()),
                    (Some(_), None) => said.push_str(" Confirm that built-in's box is the one picked out on the picture."),
                    (None, Some(mark)) => said.push_str(&format!(" Confirm the box \"{mark}\" is the one picked out on the picture.")),
                    (None, None) => {}
                }
                said
            }
            // Past the last step. How it ended is the interface's sentence, so it is an eye's.
            (Domain::Automation, "test-pane-ended") => format!(
                "In the test run's pane, past its last step, confirm it says the walk {}, and that the button going to the next step cannot be pressed.",
                match req(with, "ended")? {
                    "completed" => "went all the way to the end",
                    "looped" => "stopped because a step was reached again with no way out left to try",
                    "too_long" => "stopped partway because too many steps were opened",
                    other => return Err(format!("`ended` does not know `{other}` — it is completed / looped / too_long")),
                }
            ),
            // A row naming the automation, on the tab the screen stands on.
            (Domain::Automation, "rows-name") => format!(
                "On the tab the automations screen stands on, confirm {} row names \"{}\".",
                if present(with) { "a" } else { "no" },
                self.target_label(with)
            ),
            _ => return Err(unmapped(domain, op)),
        })
    }
}

/// A scenario's screen road as the instructions it renders into — what [`walk`] derives step by
/// step, without the shooting. A road nobody can render is a road nobody can walk, and that answer
/// should not have to wait for a person to be standing in front of a screen.
pub fn instructions(scenario: &Scenario) -> Result<Vec<String>, String> {
    let mut instructor = Instructor::new();
    instructor.learn(&scenario.given);
    scenario.steps(Driver::Gui).iter().map(|s| instructor.render(s)).collect()
}

/// One axis and one value, written the way the `--filter` grammar writes them — which is the one
/// name a chip and a terminal share, since the chip itself reads in whatever language the app was
/// started in. The two builtin keys join with a colon (`status:todo`); a classification axis is
/// already a `dim:`-prefixed key and takes its value after `=` (`dim:theme=main`), because the axis
/// there is the user's own word and the grammar needs the two halves told apart.
fn filter_pair(axis: &str, value: &str) -> String {
    let sep = if axis.starts_with("dim:") { '=' } else { ':' };
    format!("{axis}{sep}{value}")
}

/// The same pair, for the axis a decision's state is read on. Not everything that axis offers is a
/// state: whether the writing is finished is a flag, and being replaced is an edge, and both are
/// offered among the states because that is where a reader looks for them — while the terminal writes
/// each on a key of its own. The instruction names the grammar, so it names the key the terminal really
/// uses; everything else is the pair as the step wrote it.
fn decision_filter_pair(axis: &str, value: &str) -> String {
    match (axis, value) {
        ("status", "draft") => "draft:yes".to_string(),
        ("status", "superseded") => "superseded:yes".to_string(),
        _ => filter_pair(axis, value),
    }
}

/// A handful of things said as a person would say them, so an instruction reads as a sentence
/// rather than as a list somebody has to parse.
fn listed(items: &[String]) -> String {
    match items {
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
        [] => String::new(),
    }
}

/// A mark a road named, either way round, or nothing where it named none. A mark is worth saying the
/// absence of: one that never comes off is a build reading a definition it had already read, and a
/// road that could only ask for one to be there could not catch it.
fn step_mark(with: &Args, key: &str) -> Result<Option<bool>, String> {
    match with.contains_key(key) {
        true => Ok(Some(flag(with, key)?)),
        false => Ok(None),
    }
}

/// Which of the automations screen's four tabs a road means. The screen is one place and the tabs
/// are what is on it, so an instruction names the tab and never a screen of its own.
fn automation_tab(tab: &str) -> Result<&'static str, String> {
    Ok(match tab {
        "running" => "the tab holding the runs that are under way",
        "automations" => "the tab holding the automations",
        "actions" => "the tab holding the library of actions",
        "history" => "the tab holding the runs that are over",
        other => return Err(format!("`tab` does not know `{other}` — it is automations / actions / running / history")),
    })
}

/// The way out of the action an `exit` line returns to, as its output frame names it — `exit_to` left
/// out is the done way out every action is born with.
fn action_output(with: &Args) -> String {
    match arg_str(with, "exit_to") {
        None => format!("\"{DONE_EXIT}\""),
        Some("*") => "that stands for its error way out".to_string(),
        Some(name) => format!("\"{name}\""),
    }
}

/// **Amenbo's built-ins, as a screen road points at them.**
///
/// A built-in's words are Amenbo's, and the screen draws them in the machine's language — so no road
/// quotes them. It names the built-in by its key, and a setting, a choice or a way out of it by the
/// word the store keeps it under: the same word a terminal road draws an edge off it with. What an
/// operator is told is what each one is, which they find in whatever language the screen is in. A
/// reading looks for the road's own words on a shot, and there are none here — so a step that would
/// read a built-in's words is an eye's.
struct BuiltinWords {
    key: &'static str,
    /// What it is, as the operator is told to find it.
    called: &'static str,
    /// Each word the store keeps for it — its settings and their choices, its inputs, its ways out
    /// and what they hand on — and what that word is.
    words: &'static [(&'static str, &'static str)],
}

const BUILTIN_WORDS: &[BuiltinWords] = &[
    BuiltinWords {
        key: "take_task",
        called: "the built-in that takes a task (it reserves the next task its filter matches)",
        words: &[
            ("絞り込み", "the setting saying which tasks it takes (its filter)"),
            ("着手した", "the way out for having taken a task"),
            ("タスク", "the task it took"),
        ],
    },
    BuiltinWords {
        key: "cut_worktree",
        called: "the built-in that cuts a worktree for the task",
        words: &[("worktree", "the path of the worktree it cut")],
    },
    BuiltinWords {
        key: "fold_worktree",
        called: "the built-in that folds the task's worktree away",
        words: &[
            (
                "既定ブランチに無い変更があるとき",
                "the setting saying what it does with changes the default branch does not have",
            ),
            ("捨てずに残す", "the choice that keeps them, and leaves by the way out for a branch not yet merged"),
            (
                "コミットしていない変更も含めて捨てて畳む",
                "the choice that discards them, uncommitted changes included, and folds the worktree away",
            ),
            ("未マージ", "the way out for a branch not yet merged"),
        ],
    },
    BuiltinWords {
        key: "close_task",
        called: "the built-in that closes the task",
        words: &[
            ("コミット", "the input for the commit it records"),
            ("完了", "the way out for having closed the task"),
        ],
    },
    BuiltinWords {
        key: "hand_back_task",
        called: "the built-in that hands the task back to a person (back in todo, given to whoever launched the run)",
        words: &[("完了", "the way out for having handed the task back")],
    },
    BuiltinWords {
        key: "defer_task",
        called: "the built-in that puts the task off (back in todo, on whoever it was on)",
        words: &[("完了", "the way out for having put the task off")],
    },
    BuiltinWords {
        key: "fetch",
        called: "the built-in that goes and fetches (it looks at a URL, a file or a command set beforehand)",
        words: &[
            ("形式", "the setting saying which form the place it looks at is written in"),
            ("URL", "the choice that looks at a URL"),
            ("ファイルパス", "the choice that reads a file"),
            ("コマンド", "the choice that runs a command"),
            ("見に行く先", "the setting saying where it looks"),
            ("取ってきた", "the way out for having brought something back"),
            ("見つからない", "the way out for there being nothing there"),
            ("中身", "what it brought back"),
        ],
    },
    BuiltinWords {
        key: "make_task",
        called: "the built-in that files a task",
        words: &[
            ("起票したタスク", "the setting saying what becomes of the task it files"),
            ("未着手のまま、出口「起票した」へ進む", "the choice that leaves the task not started"),
            ("進行中にして、出口「起票して着手した」へ進む", "the choice that takes the task it files"),
            ("タイトル", "the input for the new task's title"),
            ("役割", "the setting naming the role the task it files is worked under, by the role's name"),
            ("起票した", "the way out for having filed a task"),
            ("起票して着手した", "the way out for having filed a task and taken it"),
        ],
    },
    BuiltinWords {
        key: "split_by_dim",
        called: "the built-in that splits the task by its value on one axis",
        words: &[("分類なし", "the way out for a task with no value on that axis")],
    },
    BuiltinWords {
        key: "split_by_value",
        called: "the built-in that splits by its input (it leaves by the way out named as the value it is handed)",
        words: &[
            ("値", "the input for the value it chooses its way out by"),
            ("当てはまらない", "the way out for a value no way out is named as, or an empty one"),
        ],
    },
    BuiltinWords {
        key: "wait",
        called: "the built-in that waits (it holds the run until the time handed to it, or for the hours, minutes and seconds set on it)",
        words: &[
            ("時刻", "the input for the time it waits until"),
            ("時間", "the setting for how many hours it waits"),
            ("分", "the setting for how many minutes it waits"),
            ("秒", "the setting for how many seconds it waits"),
            ("完了", "the way out for having waited"),
        ],
    },
];

/// The built-in a road names by `key`, or why there is none.
fn builtin_words(key: &str) -> Result<&'static BuiltinWords, String> {
    BUILTIN_WORDS.iter().find(|one| one.key == key).ok_or_else(|| {
        let known: Vec<&str> = BUILTIN_WORDS.iter().map(|one| one.key).collect();
        format!("no built-in has the key `{key}` — it is {}", known.join(" / "))
    })
}

impl BuiltinWords {
    /// What the store's `word` is on this built-in, as the operator is told it.
    fn word(&self, word: &str) -> Result<&'static str, String> {
        self.words
            .iter()
            .find(|(one, _)| *one == word)
            .map(|(_, what)| *what)
            .ok_or_else(|| format!("the built-in `{}` keeps no word `{word}`", self.key))
    }

    /// The store's words listed under `key`, each said as what it is.
    fn listed(&self, with: &Args, key: &str) -> Result<String, String> {
        let entries = with
            .get(key)
            .and_then(|v| v.as_sequence())
            .ok_or_else(|| format!("arg `{key}` is a selection, so it is a list"))?;
        let words = entries
            .iter()
            .map(|one| {
                let word = one.as_str().ok_or_else(|| format!("every entry under `{key}` must be a name"))?;
                self.word(word).map(str::to_string)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match words.as_slice() {
            [] => " none of them".to_string(),
            words => format!(" {}", listed(words)),
        })
    }
}

/// The box a road names: by the name it gave (`name_key`), or a built-in by its key (`builtin_key`) —
/// one of the two, in the words the operator is told to find it by. A built-in's is followed by
/// [`builtin_note`], as a sentence of its own.
/// What the operator is told after a box named by a built-in's key: its name is not the road's to quote.
fn builtin_note(with: &Args, builtin_key: &str) -> &'static str {
    match with.contains_key(builtin_key) {
        true => " Its name is written in the interface's language.",
        false => "",
    }
}

/// **How a road reaches the terminal of a run's seat**, said in front of everything typed or read there.
/// The pane is its launch's and opens on the desks of its roles; a seat pressed there turns it to that
/// seat's terminal, and the bar over the terminal names the role and the seat
/// (`app/src/shell/RunPicture.tsx`). A step that may wait for a person has turned it there already.
const TO_ITS_TERMINAL: &str = "turned to the terminal of this run's seat (where the desks of its roles are up, press the seat this run sits in — the one carrying its task — and the bar over the terminal names its role and seat)";

/// **A start hands the run nothing**: its press only opens the run, with no dialog
/// asking what to hand over. Work reaches a run as a task filed under one of its roles, so a road that
/// names a `title`, `notes`, `dim` or `file` on a start is refused rather than said.
fn hands_nothing_at_start(with: &Args) -> Result<(), String> {
    match ["title", "notes", "dim", "file"].into_iter().find(|key| arg_str(with, key).is_some()) {
        Some(key) => Err(format!(
            "a start hands the run nothing, so `{key}` has nowhere to go — file a task under one of its roles instead"
        )),
        None => Ok(()),
    }
}

/// **What a test run is handed**, said as what to put in its dialog, which asks only for the task the
/// entry files: its `title` and `notes` typed in, and a value chosen on each axis `dim` names (one
/// `axis=value` a line). It asks for no file: nothing a test run writes is kept. There is no text to
/// type: the dialog has no field for one. A road that names none of them leaves the dialog empty.
fn test_handing(with: &Args) -> String {
    let (title, notes, dim) = (arg_str(with, "title"), arg_str(with, "notes"), arg_str(with, "dim"));
    if title.is_none() && notes.is_none() && dim.is_none() {
        return "In that dialog, leave anything it asks for empty and press its test run button.".to_string();
    }
    let mut said = "In that dialog,".to_string();
    if let Some(title) = title {
        said.push_str(&format!(" type \"{title}\" as the title of the task to file,"));
    }
    if let Some(notes) = notes {
        said.push_str(&format!(" type \"{notes}\" as its notes,"));
    }
    for line in dim.unwrap_or_default().lines().map(str::trim).filter(|line| !line.is_empty()) {
        match line.split_once('=') {
            Some((axis, value)) => {
                said.push_str(&format!(" choose \"{}\" on the axis \"{}\",", value.trim(), axis.trim()))
            }
            None => said.push_str(&format!(" choose \"{line}\",")),
        }
    }
    said.push_str(" and press its test run button.");
    said
}

fn box_named(with: &Args, name_key: &str, builtin_key: &str) -> Result<String, String> {
    match (arg_str(with, name_key), arg_str(with, builtin_key)) {
        (Some(name), None) => Ok(format!("the box \"{name}\"")),
        (None, Some(key)) => Ok(format!("the box of {}", builtin_words(key)?.called)),
        (Some(_), Some(_)) => Err(format!("a box is named by `{name_key}` or by `{builtin_key}`, not both")),
        (None, None) => Err(format!("name the box — `{name_key}`, or `{builtin_key}` for a built-in's key")),
    }
}

/// The way out a box leaves by, where the box may be a built-in's (`builtin_key`, its key). A
/// built-in's way out is drawn in the machine's language, so it is said as what it is, off the word
/// the store keeps it under (`exit`).
fn way_out_of(with: &Args, builtin_key: &str) -> Result<String, String> {
    match arg_str(with, builtin_key) {
        None => Ok(way_out(with)),
        Some(key) => match arg_str(with, "exit") {
            Some(exit) => Ok(builtin_words(key)?.word(exit)?.to_string()),
            None => Err("a built-in's way out is named — `exit`, by the word the store keeps it under".to_string()),
        },
    }
}

/// The way out a box leaves by, said the way the panel and the picture both say it. Left out, it is
/// the done way out every box is born with; the error one is the name core fixes and is not quoted.
fn way_out(with: &Args) -> String {
    match arg_str(with, "exit") {
        None => format!("its way out \"{DONE_EXIT}\""),
        Some("*") => "its error way out".to_string(),
        Some(name) => format!("its way out \"{name}\""),
    }
}

/// One row of the panel, named the way the panel names it. A road reads a screen, so what it says is
/// the row and not the column underneath.
///
/// **The rows that are a step's are drawn on both panels.** Inside an action they are the pressed
/// step's own; on an automation's picture they are the step the placed action opens first — so a
/// road reads them on either, and the name is the pressed box's. **But for `agent` and `model`**:
/// who carries a step out is the placement's, so those two rows are drawn on the automation's panel
/// alone, and core's lint refuses a road reading them inside an action.
fn step_field(field: &str) -> Result<&'static str, String> {
    Ok(match field {
        "name" => "the name",
        "task" => "the line saying which task it is about",
        "prompt" => "the prompt",
        "agent" => "the control saying who carries the step out",
        "model" => "the control saying which model it runs on",
        "folder" => "the control saying where the step runs",
        "interactive" => "the box saying the step may stop and wait for a person",
        "report" => "the box saying the step's report also lands on the task",
        "history" => "the box saying the step is handed the run's story so far",
        "task_notes" => "the box saying the step is handed the task's notes",
        "task_decisions" => "the box saying the step is handed the decisions linked to the task",
        "task_comments" => "the box saying the step is handed the comments on the task",
        other => {
            return Err(format!(
                "`field` does not know `{other}` — it is name / task / prompt / agent / model / folder / interactive / report / history / task_notes / task_decisions / task_comments"
            ))
        }
    })
}

/// One column of the table of who carries each step out, named the way the table heads it.
fn carrier_column(field: &str) -> Result<&'static str, String> {
    match field {
        "agent" => Ok("agent"),
        "model" => Ok("model"),
        other => Err(format!("`field` does not know `{other}` — the table's columns are agent / model")),
    }
}

/// The rows that are a box to tick. Whether one is ticked is a yes or a no (`on`), and no words
/// stand in it, so a road naming a `value` for one is refused rather than told to type into a box.
const STEP_BOXES: [&str; 6] = ["interactive", "report", "history", "task_notes", "task_decisions", "task_comments"];

/// A row that is a box to tick, for a road that names `on`.
fn step_box(field: &str) -> Result<&'static str, String> {
    match STEP_BOXES.contains(&field) {
        true => step_field(field),
        false => Err(format!("`on` ticks a box, and `{field}` is not one — it takes a `value`")),
    }
}

/// A row with words in it, for a road that names a `value`.
fn step_words(field: &str) -> Result<&'static str, String> {
    match STEP_BOXES.contains(&field) {
        true => Err(format!("`{field}` is a box to tick — it takes `on`, not a `value`")),
        false => step_field(field),
    }
}

/// What a port carries, in the words the two dialogs offer it by.
fn port_kind(kind: &str) -> Result<&'static str, String> {
    Ok(match kind {
        "value" => "a value",
        "file" => "a file",
        "task_take" => "a task it goes and takes",
        "task_make" => "a task it makes",
        other => {
            return Err(format!(
                "`kind` does not know `{other}` — it is value / file / task_take / task_make"
            ))
        }
    })
}

/// Which of the three lists on the panel a declaration is in — what the list is called, and what one
/// row of it is. They are three families of one thing: a box says what it declares, and the panel
/// draws each of them the same way.
fn declared_family(what: &str) -> Result<(&'static str, &'static str), String> {
    Ok(match what {
        "exit" => ("the ways out", "way out"),
        "setting" => ("the settings", "setting"),
        "input" => ("the inputs", "input"),
        other => {
            return Err(format!("`what` does not know `{other}` — it is exit / setting / input"))
        }
    })
}

/// What a declaration of that family carries, in the words the control offers it by. A way out
/// carries nothing chosen on the row — what leaves by one is declared on the way out itself — so
/// naming a kind there is a road describing a control that is not drawn.
fn declared_kind(what: &str, kind: &str) -> Result<&'static str, String> {
    match what {
        "input" => port_kind(kind),
        "setting" => cfg_kind(kind),
        _ => Err("a way out has no kind on its row — what leaves by one is declared on it".to_string()),
    }
}

/// What a setting holds, in the words its control offers it by.
fn cfg_kind(kind: &str) -> Result<&'static str, String> {
    Ok(match kind {
        "taskfilter" => "a filter over tasks",
        "folder" => "a folder",
        "choice" => "one of a list written out below it",
        "number" => "a number",
        "text" => "words",
        other => {
            return Err(format!(
                "`kind` does not know `{other}` — it is taskfilter / folder / choice / number / text"
            ))
        }
    })
}

/// The choices a `choice` setting is to offer, a line apiece in the box under it.
fn declared_choices(with: &Args) -> Result<Vec<String>, String> {
    let Some(value) = with.get("choices") else { return Ok(Vec::new()) };
    let Some(seq) = value.as_sequence() else {
        return Err("`choices` is a list of what the setting offers".to_string());
    };
    seq.iter()
        .map(|v| {
            v.as_str()
                .map(|one| format!("\"{one}\""))
                .ok_or_else(|| "`choices` is a list of what the setting offers".to_string())
        })
        .collect()
}

/// One thing standing between an automation and a launch, said as a reader meets it rather than as
/// core codes it. A road names the code, so that what it is walking is the refusal and not a
/// sentence the interface owns.
fn launch_reason(reason: &str) -> Result<&'static str, String> {
    Ok(match reason {
        "never_saved" => "that it has never been saved",
        "no_steps" => "that no action is placed on it",
        "role_starts_nowhere" => "that one of its roles starts its round nowhere",
        "no_failures_to" => "that nobody is chosen to file a failed round to",
        "action_empty" => "that an action placed on it has no step to start at",
        "action_draft" => "that an action placed on it is still being created",
        "role_start_takes_no_task" => "that one of its roles starts its round at something that takes no task",
        "role_start_takes_task" => "that one of its roles starts by a trigger, yet its round starts by taking a task",
        "needs_task_not_taken" => "that a role started by a trigger reaches a box that works on the run's task before taking one",
        "take_task_off_start" => "that the built-in that takes a task stands where no role starts",
        "open_exit" => "that nothing is set to happen after one of a box's ways out",
        "unwired_input" => "that nothing reaches one of a box's required inputs",
        "unanswered_cfg" => "that one of a placement's required settings is unanswered",
        "agent_missing" => "that this machine cannot start what a step is carried out by",
        "model_missing" => "that this machine's agent does not offer the model a step names",
        "task_left_open" => "that a way out goes on to a box that takes another task with this one still open",
        "task_left_open_at_end" => "that a way out ends the run with the task still open",
        "hands_on_task_taken" => "that a way out hands on the task the run works, which only a built-in takes",
        "unfilled_exit_output" => "that no step inside an action placed on it hands anything to a required output of one of the action's ways out",
        other => {
            return Err(format!(
                "`reason` does not know `{other}` — it is one of the codes the launch check answers with"
            ))
        }
    })
}

/// What a row of the "running" tab is pressed for. A run's moves sit in the list behind its one mark —
/// two bars while it is going, a triangle while it is held, each with a small caret — and are picked
/// from there. Of the two pauses there, `pause` waits for the action under way and
/// `pause-before-next-task` for the task the run is on: it is this run's alone, where the pane's pause
/// after the current task is the whole launch's (`launch_press`).
fn run_press(press: &str) -> Result<&'static str, String> {
    Ok(match press {
        "open" => "press the row itself — the workspace comes forward with that run's pane picked out",
        "pause" => "open the list behind the run's mark and pick the one that pauses it once the action under way is over",
        "pause-before-next-task" => "open the list behind the run's mark and pick \"Pause after the current task\", the one that pauses it once the task it is on is over",
        "resume" => "open the list behind the run's mark and pick the one that picks it up again",
        "stop" => "open the list behind the run's mark and pick the one that force-cancels it. A question asks first, saying that changes made part way through and the worktree may be left behind — answer it with the press that goes through with it",
        "cancel" => "open the list behind the run's mark and pick the one that cancels it — the run is paused, so it ends on the spot and nothing asks first",
        "roles" | "terminal" => return Err(format!("`press: {press}` is the pane's — the row has no face to turn")),
        other => {
            return Err(format!(
                "`press` does not know `{other}` — it is open / pause / pause-before-next-task / resume / stop / cancel"
            ))
        }
    })
}

/// What is pressed on the pane a run is drawn in. **The pane is its launch's**
/// (`app/src/shell/LaunchHead.tsx`), so its moves are the launch's, on its header: the pause there is the one after the current task, for every role at once, and there is no
/// cancel. The other two turn its body: the seat this run sits in, among the desks, and the way back
/// on the bar over a seat's terminal (`app/src/shell/RunPicture.tsx`).
fn launch_press(press: &str) -> Result<&'static str, String> {
    Ok(match press {
        "pause" => "on the header, press \"Pause\". Confirm the header's chip now says the launch is pausing or paused, and that the button in its place says \"Cancel the pause\" or \"Resume\", pressed",
        // "Cancel the pause" while a seat still works its task, "Resume" once every one has stopped:
        // the same press either way (`resumeLaunch`).
        "resume" => "on the header, press \"Cancel the pause\" or \"Resume\", whichever stands there. Confirm the header's chip says \"Running\" again, and that the button in its place says \"Pause\"",
        "stop" => "on the header, press \"Stop\". A question asks first, saying every role's step under way ends where it stands and that changes made partway and worktrees may be left behind — answer it with \"Stop\", the press that goes through with it",
        "terminal" => "where the desks of its roles are up, press the seat this run sits in — the one carrying its task. Confirm the pane turns to that seat's terminal, with a bar over it naming the role and the seat",
        "roles" => "on the bar over the terminal, press \"← Back to the roles\". Confirm the pane turns back to the desks of its roles",
        "open" => return Err("`press: open` is the row's — the pane is where it leads".to_string()),
        "cancel" => {
            return Err("`press: cancel` is the row's — a launch's header has no cancel; `stop` ends the launch".to_string())
        }
        other => {
            return Err(format!("`press` does not know `{other}` on the pane — it is pause / resume / stop / terminal / roles"))
        }
    })
}

/// **Opening a role's menu** on the pane the run is drawn in: the "⋯" at the right end of its desk's
/// head, labelled after the role. A step goes on from here inside the menu.
fn desk_menu(role: &str) -> String {
    format!(
        "In the workspace, in the pane this run is drawn in, on the desk named \"{role}\", press the \"⋯\" at the right end of its head — the button labelled \"Actions for {role}\" — so its menu opens under it"
    )
}

/// Where a run has got to, said as the row says it.
/// Why a failed run ended, in the words the row carries under its state. A road names the code core
/// writes, so what it is reading is the ending and not a sentence the interface owns — the same line
/// the reasons under the build screen's head are read on.
fn run_ending(reason: &str) -> Result<&'static str, String> {
    Ok(match reason {
        "crashed" => "its step ended without reporting",
        "max_times" => "it went round too many times",
        "no_agent" => "its agent could not be started",
        "no_input" => "a required input had nothing to fill it",
        "no_way_on" => "there was nothing left to open",
        "halted" => "a way out called for a person",
        "left_task_open" => "it tried to go on without closing its task",
        other => {
            return Err(format!(
                "`reason` does not know `{other}` — it is one of the reasons a failed run is given"
            ))
        }
    })
}

/// **Where a run stands, as its launch's pane says it** — on its seat among the desks while it holds
/// one. Nothing where the road did not ask.
///
/// A seat at work ends its first line with how long its round has run; a paused one, and one going to
/// hold at the end of the action it is on, with a chip saying so in its place. A run that has ended has
/// left its seat (`run-pane`). No one run speaks for a launch's pane, so no band under its header says
/// a run failed, whatever the run: why a run failed is the running tab's row's to say (`run-row`). The
/// control that takes the pane away is not read for: it can be pressed whatever the run, and taking the
/// pane away stops the launch (`close-run-pane`).
fn pane_state(state: Option<&str>) -> Result<String, String> {
    let Some(state) = state else {
        return Ok(String::new());
    };
    run_state(state)?;
    Ok(match state {
        "running" => ". Confirm too that the seat's first line ends with how long its round has run and no chip for where the run stands, and that no band under the header says it failed".to_string(),
        // Pausing is still `running` until the action it is on ends, so the pane stays as fixed as
        // a held one.
        "pausing" => ". Confirm too that the seat's first line ends with a chip saying it is pausing, and that no band under the header says it failed".to_string(),
        "paused" => ". Confirm too that the seat's first line ends with a chip saying it has stopped, and that no band under the header says it failed".to_string(),
        _ => ". Confirm too that no band under the header says it failed".to_string(),
    })
}

fn run_state(state: &str) -> Result<&'static str, String> {
    Ok(match state {
        "running" => "under way",
        // Pause pressed while a step is open: the run is still `running`, and the row says it will
        // hold once that step reports rather than either of the two it sits between.
        "pausing" => "going to hold at the end of the action it is on",
        "paused" => "held",
        "completed" => "completed",
        "failed" => "failed, waiting for somebody to acknowledge it",
        "canceled" => "canceled",
        other => {
            return Err(format!(
                "`state` does not know `{other}` — it is running / pausing / paused / completed / failed / canceled"
            ))
        }
    })
}

/// **Where a run stands, as its row on the running tab shows it** — by marks rather than words: the
/// dot in front of the name in the state's colour, a chip beside the name where the dot alone would
/// not say it, and for a failure nobody has acknowledged the whole row painted.
fn row_state(state: &str) -> Result<&'static str, String> {
    Ok(match state {
        "running" => "under way — the dot in front of its name in the colour of work going on, and no chip beside the name",
        "pausing" => "going to hold at the end of the action it is on — a chip beside its name saying it is pausing, and in the list behind its mark the pause at the end of the action greyed out",
        "paused" => "held — a chip beside its name saying it is paused",
        "failed" => "failed, waiting for somebody to acknowledge it — the whole row painted in the stop colour, with the press that acknowledges it beside it",
        "completed" | "canceled" => {
            return Err(format!("`state` `{state}` is the history tab's — a run over and needing nobody has left the running tab"))
        }
        other => run_state(other)?,
    })
}

fn unmapped(domain: Domain, op: &str) -> String {
    format!(
        "op `{op}` for domain `{domain:?}` is in the scenario registry but not yet mapped in the GUI harness"
    )
}

/// Which pane a step means, said the way every pane step says it: by words the road put on its screen
/// itself (`type-line`, and the first line a stand-in prints), or — where the road named none — the
/// one pane there is.
///
/// A page can hold several panes, and on one that does "the pane" names three boxes — so a road that
/// opened more than one says which. Where it opened exactly one, naming it would be asking the
/// operator to match text for nothing.
fn named_pane(with: &Args) -> String {
    match arg_str(with, "shows") {
        Some(shows) => format!("the pane showing \"{shows}\""),
        None => "the pane".to_string(),
    }
}

/// How many of one kind, written the way an instruction says it: "no tasks", "one task", "3 tasks".
fn counted(noun: &str, n: u64) -> String {
    match n {
        0 => format!("no {noun}s"),
        1 => format!("one {noun}"),
        n => format!("{n} {noun}s"),
    }
}

fn arg_str<'a>(with: &'a Args, key: &str) -> Option<&'a str> {
    with.get(key).and_then(|v| v.as_str())
}

/// The words on screen for what an action made — what a later step's `target:` has to be read back
/// as. A record is written under a `title`, and the two things that hold records (a project, a
/// dimension's axis) under a `name`; a remark is written under neither, and what it says is the whole
/// of how an operator picks it out of a timeline, so its `text` answers for it. An action that wrote
/// none of the three has no label to offer.
fn label(with: &Args) -> Option<&str> {
    arg_str(with, "title").or_else(|| arg_str(with, "name")).or_else(|| arg_str(with, "text"))
}

/// The name the file an attach hangs has to carry, which is the whole of what the road needs of it:
/// what a search reaches of an attachment is what it is called, never its bytes.
///
/// The file itself is the operator's to bring, and that is the one thing this move cannot be handed.
/// Both ways in on screen — the picker and the drop — read the disk the operator is sitting at, and
/// nothing a run lays down is anywhere either of them is pointed. A link is turned away for the other
/// half of the same fact: those two ways in take bytes, and the screen offers no face that takes an
/// address.
fn file_named(with: &Args) -> Result<&str, String> {
    if with.contains_key("url") {
        return Err(
            "`url` hangs a link, and the screen has no way in for one — the picker and the drop both take a file"
                .to_string(),
        );
    }
    req(with, "file")
}

/// The line the operator has to have written in that file, as a clause on the end of the instruction.
///
/// It is empty where the step does not say, which is every road that only hangs the file and never
/// reads it back. Where a road does read it back, the words have to be in the file before they can be
/// on a shot of it — nothing a run lays down is where the picker is pointed, so the only way they get
/// there is by being asked for.
fn written_in(with: &Args) -> String {
    match arg_str(with, "written") {
        Some(words) => format!(" Write the line \"{words}\" in that file first — it is what a later step reads off the screen."),
        None => String::new(),
    }
}

fn req<'a>(with: &'a Args, key: &str) -> Result<&'a str, String> {
    arg_str(with, key).ok_or_else(|| format!("arg `{key}` must be a string"))
}

/// The names a step lists under `key`, as one clause an operator reads off. It is a list because what
/// it stands for is a selection, and the words are the reader's own — project names, which the screen
/// draws and nothing here can shorten.
fn names(with: &Args, key: &str) -> Result<String, String> {
    let listed = with
        .get(key)
        .and_then(|v| v.as_sequence())
        .ok_or_else(|| format!("arg `{key}` is a selection, so it is a list"))?;
    let words: Vec<&str> = listed
        .iter()
        .map(|one| one.as_str().ok_or_else(|| format!("every entry under `{key}` must be a name")))
        .collect::<Result<_, _>>()?;
    match words.as_slice() {
        [] => Ok(" none of them".to_string()),
        words => Ok(format!(" {}", words.join(", "))),
    }
}

/// The surfaces a background step names under `on`, as one clause an operator reads, and whether
/// there is more than one of them — the caller needs the number to agree with the verb after it.
///
/// A skin lays a picture per place, and the places are the four the application is built out of
/// (`BACKGROUNDS`, `crates/amenbo-core/src/skin.rs`). A fixture carries only the ones it wrote, so
/// what the line may ask an operator to look at is what the road declared. The place names are the
/// skin document's own, which is what the road is written against; the words for them are here,
/// because `c-sunken` is not something anyone can find on a screen.
fn surfaces(with: &Args) -> Result<(String, bool), String> {
    let listed = with.get("on").and_then(|v| v.as_sequence()).ok_or_else(|| {
        "`material: background` lays a picture per place, so the step names the places under `on`"
            .to_string()
    })?;
    let places: Vec<&str> = listed
        .iter()
        .map(|one| match one.as_str() {
            Some("c-bg") => Ok("the window behind everything"),
            Some("c-surface") => Ok("the cards standing on it"),
            Some("c-sunken") => Ok("the wells sunk into those cards"),
            Some("c-pane-bg") => Ok("the field a terminal pane prints on"),
            Some(other) => Err(format!(
                "`on` names a place a skin lays a picture — `c-bg`, `c-surface`, `c-sunken` or \
                 `c-pane-bg`; `{other}` is none of the four"
            )),
            None => Err("every entry under `on` names a place".to_string()),
        })
        .collect::<Result<_, _>>()?;
    match places.as_slice() {
        [] => Err("`on` is empty, which leaves the step with nothing to look at".to_string()),
        [one] => Ok(((*one).to_string(), false)),
        [rest @ .., last] => Ok((format!("{}, and {last},", rest.join(", ")), true)),
    }
}

/// The projects a row is read as having ticked, where the road says which — an empty tail where it
/// does not, since a row's selection is not what every reading of it is about.
fn ticked(with: &Args) -> Result<String, String> {
    match with.get("projects") {
        None => Ok(String::new()),
        // The ticks are under the fold, unlike the two halves the row says folded — so a step asking
        // for them asks for that row open. Nothing is said about shutting it again: the screen comes
        // back folded whenever it is opened afresh, which `mcp-open` already carries.
        Some(_) => Ok(format!(
            " With that row open, confirm the projects ticked on it are exactly these, and no others:{}.",
            names(with, "projects")?
        )),
    }
}

/// What the stream says of a decision, said as the operator has to read it off the row. The set is
/// closed: an event outside it is refused here rather than handed on as a row to go and look for.
fn decision_event(kind: &str) -> Result<&'static str, String> {
    Ok(match kind {
        "decision.proposed" => "was recorded",
        "decision.decided" => "was decided",
        "decision.rejected" => "was turned down",
        other => {
            return Err(format!("`event: {other}` is not something the stream says of a decision"))
        }
    })
}

/// What a smart view's row stands for, said without its label. The sidebar is translated, so a road
/// that named the wording would be held to whichever language the run was started in — while what the
/// row is for is the same in all of them.
fn view_row(id: &str) -> Result<&'static str, String> {
    Ok(match id {
        "inbox" => "the smart view that gathers what is waiting on the reader",
        "due" => "the smart view that stands for the days work is due on",
        "activity" => "the smart view that runs everything that has happened",
        "automations" => "the smart view that gathers every project's automations",
        other => {
            return Err(format!("`view: {other}` is not a smart view the sidebar draws"))
        }
    })
}

/// Which side of the activity stream a road narrowed to, said by what the chip leaves rather than by
/// the word on it: the labels are the interface's own and are drawn in whatever language the run is
/// in ([`view_row`]'s reason).
fn activity_kind(kind: &str) -> Result<&'static str, String> {
    Ok(match kind {
        "system" => "the chip that leaves only what the store wrote by itself",
        "comment" => "the chip that leaves only what somebody wrote",
        other => {
            return Err(format!(
                "`kind: {other}` is not a side of the stream the view narrows to — it is `system` or `comment`"
            ))
        }
    })
}

/// Which half of a reopened value a `field` step reads — `axis` or `value` — when the field is one of
/// `premise_change.reopened_values`, and nothing for any other field.
fn reopened_value_part(field: &str) -> Option<&str> {
    let rest = field.strip_prefix("premise_change.reopened_values.")?;
    let (index, part) = rest.split_once('.')?;
    (index.parse::<usize>().is_ok() && matches!(part, "axis" | "value")).then_some(part)
}

/// One of a task's own controls, named by what it does rather than by what it is labelled with — the
/// labels are translated, and a road that spelled one would be held to whichever language the run was
/// started in. The set is closed: a name outside it is refused here rather than passed on to an
/// operator as a control to go and look for.
///
/// Both halves are written out per control, because what stands in a control's place is the control's
/// own business. The status is the one that matters: taken away, it does not leave a gap — the status
/// still reads, as plain text — so an operator sent looking for "nothing at all" would find the word
/// and answer no over a build that had it right.
fn task_control(control: &str) -> Result<(&'static str, &'static str), String> {
    Ok(match control {
        "status" => (
            "the status stands in a control that offers the other statuses",
            "the status reads as plain text, with no control offering another",
        ),
        "drag" => (
            "the card can be picked up and dropped into another status column",
            "the card cannot be picked up at all",
        ),
        "finish-creating" => (
            "the button that ends the task's creation is there to press",
            "no button offers to end the task's creation",
        ),
        "delete" => (
            "the button that deletes the task outright is there to press",
            "no button offers to delete the task",
        ),
        other => return Err(format!(
            "`control: {other}` is not a control a task's face keeps (status / drag / finish-creating / delete)"
        )),
    })
}

/// What a decision's pane offers to press, as the phrase for the button being there and the phrase for
/// it not being there. Both halves are written out for [`task_control`]'s reason: a button that is not
/// drawn leaves no words behind to look for, so the absent half has to say what is not there.
///
/// The three are the doors the draft flag turns on and off (`app/src/screens/DecisionDetailPane.tsx`).
/// Each is said as what it does to the decision rather than as the word on it, because a run in any of
/// the nineteen languages draws a different word and the same button.
fn decision_control(control: &str) -> Result<(&'static str, &'static str), String> {
    Ok(match control {
        "finish-writing" => (
            "the button that ends the decision's writing is there to press",
            "no button offers to end the decision's writing",
        ),
        "reject" => (
            "the button that turns the decision down is there to press",
            "no button offers to turn the decision down",
        ),
        "reopen" => (
            "the button that puts the decision back to being written is there to press",
            "no button offers to put it back to being written",
        ),
        other => return Err(format!(
            "`control: {other}` is not a control a decision's pane keeps \
             (finish-writing / reject / reopen)"
        )),
    })
}

/// Which of the two faces a task wears its controls on, said as the move that gets an operator in front
/// of it. A card is the task among the others; a page is the task on its own. The claim means nothing
/// without one of them: a control taken off the card and left on the page is a build that half-carried
/// the change, and a road that did not say where would read green over either half.
fn task_face(where_: &str, label: &str) -> Result<String, String> {
    Ok(match where_ {
        "card" => format!("Find the task \"{label}\" among the cards on the board"),
        "page" => format!("Open the task \"{label}\" on its own page"),
        other => return Err(format!(
            "`where: {other}` is not a face a task is drawn on (card / page)"
        )),
    })
}

/// The step a warning is drawn on, in the ladder's own words and in the colour that carries them. Both
/// halves are said: the step is what the road means, and the colour is what the eye closing the shot
/// has to find.
fn warn_step(step: &str) -> Result<&'static str, String> {
    Ok(match step {
        "stop" => "the stop step, drawn in red — its day has gone, or its day is today",
        "heed" => "the heed step, drawn in amber — its day is tomorrow",
        other => return Err(format!(
            "`step: {other}` is not a step a row warns on (stop / heed)"
        )),
    })
}

/// A count a step names, which is a number and not a word — YAML types it, and a road that wrote it
/// quoted would arrive here as a string nothing could compare.
fn count(with: &Args, key: &str) -> Result<u64, String> {
    with.get(key)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("arg `{key}` must be a whole number"))
}

/// The four places a hit can be on, in words an operator reads off the row. The set is closed and a
/// name outside it is refused here rather than passed through: this is what the reader is asked to
/// confirm, and a line inviting them to look for a phrase the screen has no word for would be closed
/// on nothing.
fn place(landed_on: &str) -> Result<&'static str, String> {
    Ok(match landed_on {
        "task" => "a task",
        "task-comment" => "a comment on a task",
        "decision" => "a decision",
        "decision-comment" => "a comment on a decision",
        other => return Err(format!(
            "`landed_on: {other}` is not one of the four places a hit is on (task / task-comment / decision / decision-comment)"
        )),
    })
}

/// Which of the two faces a step is about, said the way a reader meets it rather than by the word the
/// store files it under. The row draws the pair one above the other, each under its own display name,
/// and only one of those names is the same in every language — so what the line names is the face
/// itself, which is what tells the two slots apart on any screen.
fn facet_face(with: &Args) -> Result<&'static str, String> {
    match req(with, "facet")? {
        "human" => Ok("human"),
        "ai" => Ok("AI"),
        other => Err(format!("`facet` is one of `human` / `ai`, not `{other}`")),
    }
}

/// Whether a step asks for what it names to be on screen, rather than gone from it. Absence is
/// always said out loud, so an unsaid one is a step asking that something is there.
fn present(with: &Args) -> bool {
    with.get("present").and_then(|v| v.as_bool()).unwrap_or(true)
}

/// A yes-or-no the step is required to carry. The loader has already seen it — every key here is one
/// an `OpSpec` asked for — so what is left is reading it, and a value of another shape is a road that
/// would otherwise be walked as its opposite.
fn req_bool(with: &Args, key: &str) -> Result<bool, String> {
    with.get(key)
        .and_then(|v| v.as_bool())
        .ok_or_else(|| format!("`{key}` has to be true or false"))
}

/// How long a pane set printing goes on putting something out.
///
/// It answers to both ends of the one road it is on. Long enough that the lamp is still lit after a
/// second pane has been opened beside it and the row has been looked at; short enough that the step
/// waiting for it to stop is a pause inside a road rather than a break from one. The road does not
/// name it — what a road says is that the pane keeps printing and then does not.
///
/// **What it has to outlast is the road's own steps, not the one press.** Thirty seconds did not:
/// on a walk through this road the pane beside it took twenty-two of them to open, and by the
/// reading after that the printing had run out — a lamp doing exactly what it should, read as a lamp
/// that would not light. What the number covers now is two of these steps, each of them a whole turn
/// of whoever is walking the road, with room for a slower one.
const KEEP_PRINTING_SECONDS: u32 = 90;

/// How many lines `print-past-what-is-kept` asks for.
///
/// The cap a pane keeps is 256 KiB (`RECENT`, `app/src-tauri/src/pty.rs`), and each of these lines is
/// a little over twenty bytes — so this is something over two capfuls, which leaves room for a line
/// that comes out shorter than counted on and still buries what the session said as it started. It is
/// written rather than measured because the road is walked by a person: what they can check is that
/// the printing stopped, and the number is what makes that check enough.
const PAST_WHAT_IS_KEPT_LINES: u32 = 25_000;

/// How one of the three presses that reach the shared repository ends — the sentence on the end of
/// its instruction. Written once because the three share it, and it is the whole of what `stops`
/// changes about any of them.
fn ends(with: &Args) -> &'static str {
    match flagged(with, "stops") {
        true => "It does not come back on its own: the other side stops to ask who is sending, and what comes up is a question over the window.",
        false => "Wait for the row to come back within reach before going on.",
    }
}

/// An optional yes-or-no argument, false where it was not written. Unlike [`present`], whose default
/// is the half most asserts want, these ask for a shape a step takes only when it says so.
fn flagged(with: &Args, key: &str) -> bool {
    with.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Which way a step about a folder is going. Opening is the ordinary ask — a road reaches down a
/// tree far more often than it puts one away — so a step that says nothing is opening one.
fn unfolds(with: &Args) -> bool {
    with.get("open").and_then(|v| v.as_bool()).unwrap_or(true)
}

/// A required yes-or-no argument. It is not `present`'s neighbour: that one has a default because most
/// asserts want one, and a value the op requires has none to fall back to.
fn flag(with: &Args, key: &str) -> Result<bool, String> {
    with.get(key)
        .and_then(|v| v.as_bool())
        .ok_or_else(|| format!("arg `{key}` must be true or false"))
}

/// Which of the face's columns a step is about.
///
/// They are named by what each holds rather than by any heading, for the reason the sections below
/// are: what is written on them is the interface's own words, and the run's language is whatever the
/// machine is set to.
///
/// **Two of the three are beside the panes and the third is not.** The tabs stand at the edge of the
/// face, are never closed and are never drawn over the panes, so the readings about closing and
/// covering turn them away by name rather than answering with a sentence that cannot be true.
#[derive(Clone, Copy)]
enum Side {
    Tabs,
    Rail,
    Files,
}

impl Side {
    /// The words an instruction is built around, written to fit after "confirm" and after "between".
    fn phrase(self) -> &'static str {
        match self {
            Side::Tabs => "the column of project tabs at the edge of the face",
            Side::Rail => "the column of folders down one side",
            Side::Files => "the panel beside the panes",
        }
    }

    /// Where the line a drag takes hold of runs, written to fit after "the line".
    ///
    /// For the two columns beside the panes it is the edge they share with them, which is the
    /// landmark an operator finds it by. The tabs are at the very edge of the face, and what stands
    /// on the other side of their line is whichever of the other columns is open — so theirs is
    /// named by the column itself rather than by a neighbour that is not always there.
    fn edge(self) -> &'static str {
        match self {
            Side::Tabs => "down the far edge of the column of project tabs, the side of it away from the window's own edge",
            Side::Rail => "between the column of folders down one side and the panes",
            Side::Files => "between the panel beside the panes and the panes",
        }
    }
}

/// What a step is turned away with when it asks the project tabs to close, or to be read as closed.
///
/// It is the one column on this face with no way to put it away, and that is what it buys: a turn
/// standing in a project nobody is looking at is said by a dot on its tab, and a column that could
/// be closed would be a way to stop being told. A road written against it is asking for a control
/// that is deliberately not there, so it is refused where it is written rather than handed to an
/// operator who would go looking for it.
const TABS_NEVER_CLOSED: &str = "the project tabs are the one column with no way to close them — a road that folds a column means the folders or the reading panel";

/// Which pane's row the lamp is read on, said the same way for all three faces.
///
/// A road can have more than one pane on the screen by the time it reads one, and the lamp says
/// nothing about which pane it belongs to that an operator could use to pick it out — the hue does,
/// but only against the other lamps. So the step points at the pane by what the road has been doing
/// rather than by anything on the screen: the one the steps before it were about.
const LAMP_ROW: &str = "On the row above the pane the steps before this one were about — where another pane has been opened since, it is still that first one —";

/// Which of the lamp's two faces a step is reading (`app/src/talk/nameplate.ts`).
#[derive(Clone, Copy)]
enum Face {
    Lit,
    Out,
}

fn face(with: &Args) -> Result<Face, String> {
    match with.get("face").and_then(|v| v.as_str()) {
        Some("lit") => Ok(Face::Lit),
        Some("out") => Ok(Face::Out),
        Some(other) => Err(format!("`face` does not know `{other}` — it is lit or out")),
        None => Err("arg `face` must say which of the two faces the lamp is on".to_string()),
    }
}

/// Which half of the panel beside the panes a step is about — the folder's own names, or what git
/// says about them (`app/src/shell/FolderRail.tsx`).
///
/// A pair and not a `Side`: those are the three columns of the face, and these are the two lists one
/// of those columns holds one at a time. Named by what each half holds, for the reason every other
/// control here is — the words on the tabs are the interface's own.
#[derive(Clone, Copy)]
enum Half {
    Files,
    Git,
}

fn half(with: &Args) -> Result<Half, String> {
    match with.get("half").and_then(|v| v.as_str()) {
        Some("files") => Ok(Half::Files),
        Some("git") => Ok(Half::Git),
        Some(other) => Err(format!("`half` does not know `{other}` — it is files or git")),
        None => Err("arg `half` must say which half of the column".to_string()),
    }
}

fn side(with: &Args) -> Result<Side, String> {
    match with.get("side").and_then(|v| v.as_str()) {
        Some("tabs") => Ok(Side::Tabs),
        Some("rail") => Ok(Side::Rail),
        Some("files") => Ok(Side::Files),
        Some(other) => Err(format!("`side` does not know `{other}` — it is tabs, rail or files")),
        None => Err("arg `side` must say which of the columns".to_string()),
    }
}

/// How the column and the panes divide the width between them, read off one shot.
///
/// Coarse on purpose. What closes this is an eye at a picture, and the two answers are the two a
/// person can give without measuring anything: the panes are plainly the wider of the pair, or they
/// are not. A third answer between them would be asking for a judgement nobody can make twice.
fn span(with: &Args, which: Side) -> Result<&'static str, String> {
    // The landmark the two are read against is not the same for all three. A column beside the panes
    // divides the width between the two columns with them, which is the region an eye at that shot
    // is looking at; the tabs are outside that region, at the edge of the face, so naming it would
    // have the operator comparing the column with a width it is not part of.
    let (thin, broad) = match which {
        Side::Tabs => (
            "the narrower of the two by a plain margin — a strip at the edge of the face, with most of the width left to the panes in the middle.",
            "as wide as what is left of the panes, or wider — the strip at the edge has become a column of about the panes' own width, rather than the band it started as.",
        ),
        Side::Rail | Side::Files => (
            "the narrower of the two by a plain margin — a strip at the edge, with most of the width between the two columns left to the panes.",
            "as wide as what is left of the panes, or wider — the width between the two columns split roughly in two, rather than the column standing as a strip at the edge of it.",
        ),
    };
    match with.get("span").and_then(|v| v.as_str()) {
        Some("thin") => Ok(thin),
        Some("broad") => Ok(broad),
        Some(other) => Err(format!("`span` does not know `{other}` — it is thin or broad")),
        None => Err("arg `span` must say how the column and the panes divide the width".to_string()),
    }
}

/// How much of the panes the reading column has taken at its wide width, read off one shot.
///
/// Two answers, and a presence rather than a proportion. [`span`] divides the width between the
/// column and the panes, which is an answer the wide width cannot be told apart by: the width it
/// ships with takes about half on the window the application opens and less than half on a wider
/// one, so the same build reads differently depending on how far somebody dragged the window. What
/// is showing behind the column does not move with the window — the shipped width leaves a strip of
/// the panes on the narrowest window there is, and the width dragged to the stop leaves nothing on
/// the widest.
fn cover(with: &Args) -> Result<&'static str, String> {
    match with.get("cover").and_then(|v| v.as_str()) {
        Some("part") => Ok("lying over the panes with some of the work still showing beside it — the panes run on underneath the column and are cut off by its edge, and a strip of them is left standing between that edge and the column at the other edge of the face."),
        Some("all") => Ok("lying over the panes with none of the work showing beside it — the column has taken the whole width the panes were drawn in, from the column at the other edge of the face right out to this one, and no part of a pane is anywhere in view."),
        Some(other) => Err(format!("`cover` does not know `{other}` — it is part or all")),
        None => Err("arg `cover` must say whether any of the panes is left showing beside the column".to_string()),
    }
}

/// The two widths the ledger's own column is drawn at, said twice over: what an operator is to leave
/// the column standing at, and what an eye is to find on the shot.
///
/// They are told apart by the names, because the names are the only thing folding takes. The marks
/// and the icons are drawn at both widths, so a line written on those would read the same at either
/// one — and the words beside them are the rows' own, which is what keeps this readable in whichever
/// language the app was started in: a project's name is the reader's, and a smart view's row is
/// pointed at by where it stands rather than by what it says (`view_row`).
struct SidebarWidth {
    /// Written to fit after "Have the column standing".
    wanted: &'static str,
    /// Written to fit after "Confirm the column down the left of the ledger is standing".
    drawn: &'static str,
}

fn sidebar_width(with: &Args) -> Result<SidebarWidth, String> {
    match with.get("names").and_then(|v| v.as_str()) {
        Some("shown") => Ok(SidebarWidth {
            wanted: "with its names, each row's words beside its mark",
            drawn: "at its wide width: every row's words beside its mark, and a heading over each group of rows.",
        }),
        Some("hidden") => Ok(SidebarWidth {
            wanted: "with its names away, the marks alone in a column about one mark wide",
            drawn: "at its narrow width, about one mark wide: one mark to a row — a project's colour with a letter on it, or the image it was given, and a drawn icon for every other row — with no words beside any of them and no heading over any group.",
        }),
        Some(other) => Err(format!("`names` does not know `{other}` — it is shown or hidden")),
        None => Err("arg `names` must say which of the column's two widths the step is about".to_string()),
    }
}

/// How much of a page one pane takes (`app/src/talk/layout.ts`).
///
/// They are named by the share of the page they come to and not by a heading, for the reason
/// [`Side`] is: the control that picks between them is drawn rather than written, so there is no
/// word on the screen for an operator to read any of them off.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneSize {
    Whole,
    Half,
    HalfDown,
    Quarter,
    Sixth,
    Eighth,
}

impl PaneSize {
    /// The share in words, written to fit after "it takes". The width and the height are both said
    /// wherever they differ: half the page comes two ways round, and an operator told only "half"
    /// would have no way to tell the press that was made from the one that was not.
    fn phrase(self) -> &'static str {
        match self {
            PaneSize::Whole => "the whole of the page between the columns",
            PaneSize::Half => "half the page — half the width, and the whole height",
            PaneSize::HalfDown => "half the page — the whole width, and half the height",
            PaneSize::Quarter => "a quarter of the page — half the width, and half the height",
            PaneSize::Sixth => "a sixth of the page — a third of the width, and half the height",
            PaneSize::Eighth => "an eighth of the page — a quarter of the width, and half the height",
        }
    }
}

fn size(with: &Args) -> Result<PaneSize, String> {
    match with.get("size").and_then(|v| v.as_str()) {
        Some("whole") => Ok(PaneSize::Whole),
        Some("half") => Ok(PaneSize::Half),
        Some("half-down") => Ok(PaneSize::HalfDown),
        Some("quarter") => Ok(PaneSize::Quarter),
        Some("sixth") => Ok(PaneSize::Sixth),
        Some("eighth") => Ok(PaneSize::Eighth),
        Some(other) => Err(format!(
            "`size` does not know `{other}` — it is whole, half, half-down, quarter, sixth or eighth"
        )),
        None => Err("arg `size` must say how much of the page the pane takes".to_string()),
    }
}

/// Which of the file face's sections a row is being looked for in, as a phrase an instruction can be
/// built around. It is named by what it is about because its heading is the interface's own words,
/// and the run's language is whatever the machine is set to.
///
/// **The section for what had changed lately is gone** — what it answered was "yesterday", and what
/// git says now goes on the tree's own rows instead. What took its place is not in the same column:
/// `changes` is a list in the half beside the tree, and a row is in it because git has something to
/// say about that path right now (`app/src/files/GitPanel.tsx`).
///
/// They are one arg because a row is a row wherever it stands — the same name, drawn to be pressed
/// and looked for — and the phrase is what tells the operator which list to look down. Getting to
/// the list is somebody else's: `show-half` puts git's half up, `history` opens the column across
/// the panes, and `history-open` goes a layer into it. Naming a section says where to look, never
/// what to press to get there.
fn section(with: &Args) -> Result<&'static str, String> {
    match with.get("section").and_then(|v| v.as_str()) {
        Some("tree") => Ok("the folder's own section"),
        Some("changes") => Ok("the list of what has changed, in the half of the panel that is git's"),
        Some("staged") => Ok("the list of what is staged, in the half of the panel that is git's"),
        Some("conflicts") => Ok("the list of conflicts, in the half of the panel that is git's"),
        Some("history") => Ok("the list of what has been recorded, in the column across the panes"),
        Some("touched") => Ok("the list of the paths one commit touched, in the column across the panes"),
        Some(other) => Err(format!(
            "`section` does not know `{other}` — it is tree, changes, staged, conflicts, history or touched"
        )),
        None => Err("arg `section` must say which section".to_string()),
    }
}

/// Which of git's two lists a carried row is let go on, said the way [`section`] says the one it
/// came from. The list of conflicts is not among them: staging a conflict is the reader saying the
/// merge is settled there, and a press that travelled across a panel is no way to say it.
fn landing(with: &Args) -> Result<&'static str, String> {
    match with.get("into").and_then(|v| v.as_str()) {
        Some("changes") => Ok("the list of what has changed, in the half of the panel that is git's"),
        Some("staged") => Ok("the list of what is staged, in the half of the panel that is git's"),
        Some(other) => Err(format!("`into` does not know `{other}` — it is changes or staged")),
        None => Err("arg `into` must say which list the row is let go on".to_string()),
    }
}

/// Which of the two questions the file face puts before something goes: the one before a row is put
/// in the machine's bin, and the one before what git has not been told about a file is thrown away.
/// Named by what is at stake rather than by the words on the row, for [`section`]'s reason.
///
/// It is said on every step that touches either — the settings row, the press's own question — because
/// the two rows stand together under one heading and the two questions read alike. What comes back is
/// the question, what its yes does, and what its no keeps, since a step naming the question alone
/// would leave the operator to work out which button was which.
/// One `with` key read as the number of a line.
///
/// **Refused rather than printed as it stands** where it is not one: a line is counted, and a step
/// that wrote a word there is a step whose instruction would name a line nobody can find. YAML types
/// an unquoted scalar by its shape, so what arrives here is a number wherever a road wrote one.
fn numbered(with: &Args, key: &str) -> Result<i64, String> {
    with.get(key)
        .and_then(|v| v.as_i64())
        .ok_or_else(|| format!("arg `{key}` is the number of a line, counted from one"))
}

fn question(with: &Args) -> Result<(&'static str, &'static str, &'static str), String> {
    match with.get("about").and_then(|v| v.as_str()) {
        Some("bin") => Ok((
            "binning a file",
            "bins the file",
            "keeps the file where it is",
        )),
        Some("restore") => Ok((
            "throwing away what git has not been told about a file",
            "throws the change away",
            "keeps the change",
        )),
        // The one in front of a replacement that reaches more than one file. It is not asked at all
        // for one file, which is what makes a road that answers it a road about the reach.
        Some("replace") => Ok((
            "writing over what was found in more than one file",
            "writes every one of them",
            "leaves the files as they are",
        )),
        Some(other) => Err(format!(
            "`about` does not know `{other}` — it is bin, restore or replace"
        )),
        None => Err("arg `about` must say which of the two questions".to_string()),
    }
}

/// One of the git items a row's menu draws, as the phrase for it being there and the phrase for it
/// not being there. Both halves are written out for [`task_control`]'s reason: an item that is not
/// drawn leaves no words behind to look for, so the absent half has to say what is not there.
fn menu_item(item: &str) -> Result<(&'static str, &'static str), String> {
    Ok(match item {
        "restore" => (
            "an item that throws away what git has not been told about that file is there to press",
            "no item offers to throw away what git has not been told about that file",
        ),
        // The two the menu greys rather than takes away (`git-panel-spec`, 2-8): git refuses to
        // stop following a set with something it has never followed in it, and one path's history
        // is one path's.
        "untrack" => (
            "an item that stops git following that file is there",
            "no item offers to stop git following that file",
        ),
        "file-history" => (
            "an item that opens that one file's history is there",
            "no item offers that one file's history",
        ),
        other => return Err(format!(
            "`item: {other}` is not an item a row's menu keeps (restore, untrack, file-history)"
        )),
    })
}

/// Which of a Markdown file's two forms a step is about — what the text says, or the text itself.
/// Named by the form and not by the word on the control, for the reason `section` and `note` are: the
/// switch says where it goes rather than where it is, and the run's language is the machine's.
///
/// The key is the caller's because the two sides of the same question read differently: the move says
/// the `form` to end in, and the reading says what the words are standing `as`.
/// Whether a reading is of something drawn rather than of a file's text — a picture, or the page of
/// a PDF. It is `as` like the other two forms and not an op of its own, because what
/// is being asked is still "what does the opened file show" — but it is the only one of the three a
/// shot can judge, so it is told apart here rather than in [`form`], which answers for the pair that
/// are about text.
fn picture(with: &Args) -> bool {
    with.get("as").and_then(|v| v.as_str()) == Some("picture")
}

fn form(with: &Args, key: &str) -> Result<&'static str, String> {
    match with.get(key).and_then(|v| v.as_str()) {
        Some("rendered") => Ok("rendered"),
        Some("source") => Ok("source"),
        Some(other) => Err(format!("`{key}` does not know `{other}` — it is rendered or source")),
        None => Err(format!("arg `{key}` must say which of the two forms")),
    }
}

/// Which of the three things git's answer is folded into a step is about. Named by the state and not
/// by the colour drawn for it, for the reason `section` and `note` are named as they are: what a row
/// is drawn in belongs to the theme, and a road naming a colour would go red the day one moved.
fn mark(with: &Args) -> Result<&'static str, String> {
    match with.get("mark").and_then(|v| v.as_str()) {
        Some("untracked") => Ok("something git has never seen"),
        Some("added") => Ok("something staged as new"),
        Some("modified") => Ok("something that has changed since git last recorded it"),
        Some(other) => {
            Err(format!("`mark` does not know `{other}` — it is untracked, added or modified"))
        }
        None => Err("arg `mark` must say what git says about the row".to_string()),
    }
}

/// Which of the three ways out of a file's menu a step is about. They are named by what each hands the
/// file to rather than by the item's words, for the reason `section` and `note` are: the words are the
/// interface's own, and the run's language is whatever the machine is set to.
fn door(with: &Args) -> Result<&'static str, String> {
    match with.get("door").and_then(|v| v.as_str()) {
        Some("usual") => Ok("usual"),
        Some("pick") => Ok("pick"),
        Some("manager") => Ok("manager"),
        Some(other) => Err(format!("`door` does not know `{other}` — it is usual, pick or manager")),
        None => Err("arg `door` must say which of the three ways out of the menu".to_string()),
    }
}

/// Which of the two items that open a naming box a step is about, named by what it makes rather than
/// by the item's words, for the reason `door` and `section` are named that way.
fn made(with: &Args) -> Result<&'static str, String> {
    match with.get("as").and_then(|v| v.as_str()) {
        Some("file") => Ok("file"),
        Some("folder") => Ok("folder"),
        Some(other) => Err(format!("`as` does not know `{other}` — it is file or folder")),
        None => Err("arg `as` must say which of the two the item makes".to_string()),
    }
}

/// What a folder being dragged in has to have in it, said at the hand-over so the operator brings one
/// that does. It is the folder case's alone — a file is read by its own name — and it renders to
/// nothing when a step names none, which is every drop of a single file.
fn holding(with: &Args) -> String {
    match with.get("holding").and_then(|v| v.as_str()) {
        Some(name) => format!(", with a file named \"{name}\" in it,"),
        None => String::new(),
    }
}

/// Why a carry stopped, named by what the line says rather than by its wording — the same reason
/// `note` is named that way, and the same five Amenbo decided for itself (`app/src/files/stopped.ts`).
/// What a filesystem refused comes back in that machine's own words, which no road can name.
fn why(with: &Args) -> Result<&'static str, String> {
    match with.get("why").and_then(|v| v.as_str()) {
        Some("taken") => Ok("that a file of that name is in that folder already"),
        Some("inside") => Ok("that a folder cannot be carried into itself"),
        Some("nameless") => Ok("that there is nothing for the thing being carried to take its name from"),
        Some("nobin") => Ok("that the drive it is on has no bin, so putting it there would leave no way back"),
        Some("emptied") => Ok("that it is not in the bin any more"),
        Some(other) => Err(format!("`why` does not know `{other}`")),
        None => Err("arg `why` must say what stopped the carry".to_string()),
    }
}

/// One of the file face's standing lines, named by what it says. The wording is the interface's, so an
/// instruction describes the line rather than quoting it.
fn note(with: &Args) -> Result<&'static str, String> {
    match with.get("note").and_then(|v| v.as_str()) {
        Some("not-text") => Ok("that this is not text and cannot be shown here"),
        Some("too-big") => Ok(
            "that this file is too large to show here, followed by how large it was measured to be",
        ),
        Some("cut") => Ok("that only the beginning of the file is shown"),
        Some("unreadable") => Ok("that the file could not be read"),
        // Told apart from the line above on purpose: a link is refused because it is a link, and
        // saying the file could not be read sends the one reader most likely to meet it — somebody
        // keeping one file in one place and pointing several projects at it — looking for damage.
        Some("link") => Ok("that this name is a link, which is not followed out of the project's folders"),
        Some("partial") => Ok("that some of the folder is not being watched"),
        Some("nothing-changed") => Ok("that nothing has changed yet"),
        Some("no-folder") => Ok("that this project has no folder yet"),
        // Said by the half that is git's, about the folder the column is on. It is told apart from
        // the two above because the folder is there and is bound — git simply has nothing to say
        // about it — and a reader sent looking for a missing folder would be looking for damage.
        Some("no-repo") => Ok("that this folder is not a repository"),
        // And the answer that never came, which is not the one above however alike the two halves of
        // the panel look. The folder is a repository and git was asked about it; what came back was a
        // refusal. A reader told there is no repository here would go looking for damage to a `.git`
        // they know is there, and git's own sentence — drawn in this frame — is what says otherwise.
        Some("no-answer") => Ok("that git did not answer about this folder"),
        // Said inside the list of what is put aside rather than in place of it, because that list is
        // also where a stash is made: a reader with nothing put aside still has the row that puts
        // the changes there.
        Some("nothing-stashed") => Ok("that nothing has been put aside, on the list standing open"),
        Some("folder-gone") => Ok("that this folder is not there any more"),
        // The file written under a reader who was typing in it. One line covers both ways it is
        // reached — the watch noticing while they type, and a save turned away for the same reason —
        // because the panel draws one state for them: what it says is the fact, and beside it is the
        // one thing it can do about it.
        Some("changed-underneath") => {
            Ok("that somebody wrote to this file after it was opened here")
        }
        // The two refusals a name comes back with, read under the box the name was typed into rather
        // than among the lines the column stands with. They are named by what the machine answered —
        // the name is in the folder already, or it is not a name this machine will hold — and not by
        // the sentence drawn for it, which is the interface's own.
        Some("taken") => Ok("that the name typed into the box is already in that folder"),
        Some("unnameable") => Ok("that this machine will not take what was typed as the name of one file"),
        Some(other) => Err(format!("`note` does not know `{other}`")),
        None => Err("arg `note` must say which of the face's lines".to_string()),
    }
}

/// Which way round a `dimension closed` step reads its value. Closed is what a road walks this assert
/// for, so it is the default, and `equals: false` is the reading after the way back was taken.
fn closed_equals(with: &Args) -> bool {
    with.get("equals").and_then(|v| v.as_bool()).unwrap_or(true)
}

/// Whether a step says the app it names already reaches this project. The op requires the key, so the
/// default is only what an unlinted step falls back to — and it falls back to the half a fresh machine
/// is in, nothing being set up until something sets it up.
fn set(with: &Args) -> bool {
    with.get("set").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Whether a `found` step asks for the top of the answer rather than merely a place in it. Off unless
/// written, the way every other reading of the shape a step wants is.
fn first(with: &Args) -> bool {
    with.get("first").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Render an arbitrary scalar arg for display: a string as itself, anything else through YAML so
/// `equals: false` reads `false` and `equals: 3` reads `3`.
fn show(v: &serde_yaml::Value) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => serde_yaml::to_string(v).unwrap_or_default().trim().to_string(),
    }
}

// ---------------------------------------------------------------------------
// Walking a scenario into per-step evidence with a verdict
// ---------------------------------------------------------------------------

/// One step's verdict. An action carries no screen judgment; an OCR-judged assert is `Pass` or
/// `Fail`; an assert closed by reading the store is `Read` (or `Fail`), and so is the press that
/// starts a run ([`starts_a_run`]); an assert neither of them can judge is `Review` — kept for an
/// AI/human eye, never a run failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Action,
    Pass,
    Fail,
    Review,
    Read,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Verdict::Action => "action",
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Review => "review",
            Verdict::Read => "read",
        }
    }
}

/// Whether an assert is closed by reading the store rather than by reading the screen.
///
/// What is on this table is state **no surface draws** — the original image an ingest kept, and
/// nothing else yet. Neither OCR nor an eye can settle that, so left to them it goes down as a
/// `Review` nobody can close, and a road walked before a release says nothing about it.
///
/// The table is closed and stays short on purpose. An assert whose words *are* on screen remains
/// the screen's: a road that read the store for those would be checking the build's records
/// against themselves, rather than against what a reader sees.
pub fn reads_the_store(domain: Domain, op: &str) -> bool {
    matches!((domain, op), (Domain::Store, "blobs"))
}

/// The same question of a whole step. An action is never one of these however it is written, with
/// the one exception of the press that starts a run ([`starts_a_run`]).
pub fn step_reads_the_store(step: &Step) -> bool {
    matches!(step, Step::Assert { domain, op, .. } if reads_the_store(*domain, op))
        || starts_a_run(step).is_some()
}

/// Whether this step is the press that starts a run, and if so, whether the road expects a run to
/// come of it: `Some(true)` for a plain start, `Some(false)` for one written with `refused:` — and
/// for one written with `waits: true`, which opens the launch and no run until a task turns up.
///
/// It is the one action the walk judges, and the store is what judges it. A start the app turned
/// away leaves a screen that reads like one it took — the pane a road reads next is a `Review`, and
/// a note saying why the press was refused is not a word any assert asks for — so a road whose start
/// was refused walked on green. Whether a run was raised is not a thing to read off a shot: it is a
/// row in the store or it is not. So the runs the automation has behind it are counted before the
/// press and again after it, through the driver that stood the world up, and the two are compared.
/// The count is what is compared, not one run looked for, because a road can press start on one
/// automation more than once.
pub fn starts_a_run(step: &Step) -> Option<bool> {
    match step {
        Step::Action { domain: Domain::Automation, op, with, .. } if op == "start" => {
            Some(!with.contains_key("refused") && with.get("waits").and_then(|v| v.as_bool()) != Some(true))
        }
        _ => None,
    }
}

/// Whether an assert is read off the window's accessibility tree rather than off the shot.
///
/// What is on this table is a name a screen **draws and elides**. A name is drawn in the space the
/// element carrying it stands in, and a space narrower than the name is drawn cut — stopped at the
/// space's edge, or with the tail replaced by one glyph. Two of them are known:
///
/// - `files listed` — the tree of a bound folder stands in a rail a person drags, and a row in a
///   rail left narrow draws `grafting.md` only as far as the rail's edge: the rest of the name is
///   read by scrolling the rail sideways, so a shot shows `grafti` and no more.
/// - `workspace label` — the row above a pane is only as wide as the pane, so a second pane beside
///   the first draws `SCENARIO named by hand` as `SCENARIO named by h.`.
///
/// A reader returns what is drawn, so either step goes red against a build doing exactly what it
/// should — and widening the rail, or closing the other pane, before every run is not a road
/// anybody walks.
///
/// The eliding is the drawing and not the element: the tree carries the whole name. So the reading
/// moves and nothing else does — the same window, the same expectation, the same match — and the
/// shot is still taken and still filed, because the picture is what an eye reads the step back from.
///
/// The table is closed and stays short, for the reason [`reads_the_store`]'s is. An assert whose
/// words a shot can be read for stays the shot's: a build asked what it drew is a build checked
/// against itself, where a reading is the screen checked against the road.
pub fn reads_the_tree(domain: Domain, op: &str) -> bool {
    matches!((domain, op), (Domain::Files, "listed") | (Domain::Workspace, "label"))
}

/// The CSS class the interface draws a section under, for a step that named one ([`section`]).
///
/// **A listing of the whole window cannot answer an absence.** "This name is not on that list" is a
/// question about one list, and a name the road is asking after is often on another part of the same
/// screen — the rail keeps its own list of what changed, and git's reply stands in the pane behind
/// the panel. Both reded a release run whose screen was right, and neither was the list being
/// asked about.
///
/// **The class and not the heading.** What is over each list is a word of the interface's, in
/// whatever language the machine is set to, and nothing in this harness is held to those (`section`
/// names them for a person and never for a match). A class is the same letters on every machine, and
/// the interface carries one on each of these boxes for exactly this (`app/src/files/GitPanel.tsx`).
///
/// **What is named is the list itself and not the box around it.** A plain `div` is not on the
/// accessibility tree at all — WebKit leaves out what carries no meaning of its own — so a class on
/// one is a class the tool can never find. Every name here is a list or a tree, which the tree does
/// carry.
///
/// A section this does not know, or a step that named none, lists the window whole — which is the
/// answer for the asserts that are about the window rather than about a list in it.
pub fn marks_the_section(with: &Args) -> Option<&'static str> {
    match with.get("section").and_then(|v| v.as_str())? {
        "tree" => Some("files__list--tree"),
        "changes" => Some("gitpanel__list--changed"),
        "staged" => Some("gitpanel__list--staged"),
        "conflicts" => Some("gitpanel__list--conflict"),
        "history" => Some("githist__list--history"),
        "touched" => Some("githist__list--touched"),
        _ => None,
    }
}

/// The asserts closed by reading the app's own menu bar ([`read_menu`]) rather than the shot.
///
/// One entry, and the table is closed for the reason the two above it are. What puts an assert here
/// is not that a shot reads it badly but that a shot cannot hold it at all: the bar is not on the
/// window a step is photographed at, and the items under a heading are drawn only while somebody is
/// holding that menu open.
pub fn reads_the_menu(domain: Domain, op: &str) -> bool {
    matches!((domain, op), (Domain::Store, "menu-reads"))
}

/// What one step left behind: its instruction, the screenshot proving the operator stood at it,
/// the verdict, and — for a judged assert — the expected text and whether OCR found it.
#[derive(Debug, Clone)]
pub struct StepRecord {
    pub index: usize,
    pub kind: &'static str,
    pub domain: String,
    pub op: String,
    /// The window this step was carried out in, as the road named it — `None` for the app's one
    /// window. It is kept on the record because a shot cannot say which window it is of: two windows
    /// of one app are the same app at the same size, and a manifest that did not name the window
    /// would leave a reader to tell them apart by what is drawn in them.
    pub window: Option<String>,
    pub instruction: String,
    pub screenshot: String,
    pub verdict: Verdict,
    pub expected: Option<Expectation>,
    pub found: Option<bool>,
    /// Whether the words met only once a misread character was forgiven ([`held`]). It is worth its
    /// own field rather than being folded into `found`: a step that passed on a tolerance is a step
    /// whose shot is worth an eye, and a run where several of them do is a reader going wrong rather
    /// than a screen.
    pub slipped: bool,
    /// What the store answered, for an assert closed by reading it ([`reads_the_store`]) — the same
    /// line the CLI road reports that assert with. It is the whole of the evidence for such a step:
    /// the shot beside it is of a screen that draws none of what was asked. For the press that
    /// starts a run ([`starts_a_run`]), it is how many runs were counted before the press and after.
    pub told: Option<String>,
}

/// The whole walk: the per-step records and the roll-up. `passed` is the AND of every assert a
/// machine judged — the OCR-judged ones and the ones read off the store — and of every press that
/// starts a run, judged by whether a run was raised ([`starts_a_run`]). The other actions and
/// `Review` steps never fail it, so a release gate reads it directly.
#[derive(Debug)]
pub struct WalkOutcome {
    pub records: Vec<StepRecord>,
    pub passed: bool,
}

/// A step as it is handed over — everything there is to know about it *before* it is carried out.
/// It is the record's own front half ([`StepRecord`]), minus everything only the shot can say.
#[derive(Debug, Clone, Copy)]
pub struct StepBrief<'a> {
    /// Zero-based, as [`StepRecord::index`] is; a reader counting steps adds one.
    pub index: usize,
    /// `action` or `assert` — what is being asked of whoever is standing at the screen.
    pub kind: &'static str,
    /// The window the step is carried out in, as the road named it — `None` for the app's one
    /// window. Whoever is driving stands at that window before answering.
    pub window: Option<&'a str>,
    /// The step rendered as the sentence an operator reads.
    pub instruction: &'a str,
    /// What OCR will be asked to find on the shot, for an assert that named it. `None` on an action,
    /// and on an assert whose check no reading can settle — the shot goes to a human eye instead.
    pub expected: Option<&'a Expectation>,
    /// Whether that reading is taken off the window's accessibility tree rather than off the shot
    /// ([`reads_the_tree`]). What is expected is the same either way; where it is looked for is not,
    /// and a name the column drew cut is on the one and not the other.
    pub from_the_tree: bool,
}

/// Walk a scenario step by step: capture one screenshot per step into `evidence_dir`, and for an
/// assert OCR can judge, read the shot back and decide `Pass`/`Fail` against the expected text.
/// Every side effect is injected — `capture` and `read_text` shell out to the screen tool,
/// `hand_over` gives the step away before it is taken, `read_store` asks the store what a shot
/// cannot show; a test passes closures that only touch/return fixtures — so the walk is verifiable
/// without a GUI. A capture failure aborts the walk (a missing shot is missing evidence); each
/// OCR-judged step's reading is written next to its shot as it came back from the reader, before
/// the fold the match is taken on.
///
/// `hand_over` is what puts somebody at the screen for every shot. It is called with
/// the step about to be taken, **before** anything is captured, and it is called for the first step
/// as well as the rest — so the screen a shot is taken of is one somebody was asked to stand up,
/// and no shot is filed as evidence of a step nobody carried out. A hand-over that fails aborts the
/// walk, since a run nobody is holding would shoot whatever screen was left standing.
///
/// `run_again` is the one step nobody at the screen can take ([`ends_the_run`]): the app ends and
/// another comes up on the same store. It is called **before** that step is handed over rather than
/// after, which is what lets the operator be asked about a window that is already there — they are
/// the one who can say it is a new one, and there is nothing for them to do to bring it about. A
/// failure to start the app again aborts the walk: every step after it would be shot against an
/// app that is not running.
///
/// `read_tree` closes the asserts on [`reads_the_tree`], and it is the same reading in a different
/// place: the window the shot was aimed at, listed off its accessibility tree instead of read off
/// the picture. The shot is taken either way — the reading moves, the evidence does not. It is
/// handed the window and the part of it the step named ([`marks_the_section`]), which is what lets
/// an absence be about one list rather than about the whole screen.
///
/// `read_menu` does the same for [`reads_the_menu`], one step further out: the app's menu bar, which
/// no window holds and no shot of one can carry.
///
/// `read_store` closes the asserts on [`reads_the_store`], and it is asked **in the step's own
/// place** rather than once the road has been walked. The order is the whole point: a road says how
/// many blobs the store holds before an image is registered and again after, and a reading taken at
/// the end would answer both with the state the last step left. Those steps are handed over and shot
/// like every other, since what makes the reading honest is that the screen ahead of it is the one
/// the step before stood up.
///
/// `count_runs` closes the press that starts a run ([`starts_a_run`]). It answers how many runs the
/// automation the step names has behind it, and it is asked twice: before the step is handed over,
/// and again once it is shot. A plain start passes when the second count is the higher, and one
/// written with `refused:` passes when it is not. Either way the step is red when the store says
/// otherwise, since a press the app refused leaves nothing on the screen any assert asks about.
///
/// `say` is where the walk speaks to whoever is driving without asking them anything, and it carries
/// one remark: an `action` whose shot came back as the picture the step before it left
/// ([`same_picture`]). That is the trace a step handed over and never carried out leaves — the hand-
/// over returns, the screen is still the last one, and the shot is filed as evidence of a move
/// nobody made. It is said and not refused, because an action that was never going to move anything
/// (a face already showing, a tree already open) reads exactly the same and is right to go on; the
/// driver is the one who can tell the two apart. The remark is made on the spot rather than kept for
/// the summary, so a run can be stopped while there is still something to stop.
///
/// `take_away` is the harness's second move of its own: `workspace take-away` takes one agent back
/// off the machine the premise stood up, named by the program it is started as. It is done before the
/// step is handed over, the way `run-again` is — the directory it reaches into is the run's, and
/// nobody at the screen can name it — and a machine that would still answer for the name ends the
/// walk there, since every step after it would be reading an agent that had not gone.
// One argument per side effect the walk has on the world outside it, which is what makes the walk
// testable without a screen: a struct around them would name each of them and hide none.
#[allow(clippy::too_many_arguments)]
pub fn walk<C, O, T, M, H, R, S, N, Q, A>(
    scenario: &Scenario,
    evidence_dir: &Path,
    mut capture: C,
    mut read_text: O,
    mut read_tree: T,
    mut read_menu: M,
    mut hand_over: H,
    mut run_again: R,
    mut read_store: S,
    mut count_runs: N,
    mut say: Q,
    mut take_away: A,
) -> Result<WalkOutcome, String>
where
    C: FnMut(Option<&str>, &Path) -> Result<(), String>,
    O: FnMut(&Path) -> Result<Reading, String>,
    T: FnMut(Option<&str>, Option<&str>) -> Result<Reading, String>,
    M: FnMut() -> Result<Reading, String>,
    H: FnMut(&StepBrief<'_>) -> Result<(), String>,
    R: FnMut() -> Result<(), String>,
    S: FnMut(&Step) -> Result<(bool, String), String>,
    N: FnMut(&Step) -> Result<usize, String>,
    Q: FnMut(&str),
    A: FnMut(&str) -> Result<(), String>,
{
    std::fs::create_dir_all(evidence_dir)
        .map_err(|e| format!("could not create evidence dir {}: {e}", evidence_dir.display()))?;

    let mut instructor = Instructor::new();
    instructor.learn(&scenario.given);
    let mut records = Vec::new();
    let mut passed = true;
    // The shot the step before this one left, and the window it was aimed at — held so an action can
    // be asked whether it moved anything. The window is held with it because two shots are only the
    // same screen twice when they are of the same window.
    let mut before: Option<(Option<String>, PathBuf)> = None;

    let steps = scenario.steps(Driver::Gui);
    for (i, step) in steps.iter().enumerate() {
        let (kind, domain, op) = match step {
            Step::Action { domain, op, .. } => ("action", *domain, op.clone()),
            Step::Assert { domain, op, .. } => ("assert", *domain, op.clone()),
        };
        let instruction = instructor.render(step)?;
        let expected = instructor.expectation(step);
        let window = step.window();
        let from_store = kind == "assert" && reads_the_store(domain, &op);
        let from_tree = kind == "assert" && reads_the_tree(domain, &op);
        // Which part of the window that listing is of, where the step named a section
        // (`marks_the_section`).
        let within = match step {
            Step::Assert { with, .. } if from_tree => marks_the_section(with),
            _ => None,
        };
        let from_menu = kind == "assert" && reads_the_menu(domain, &op);
        let domain = domain_str(domain);
        let screenshot = format!("{:02}-{kind}-{domain}-{op}.png", i + 1);
        let shot_path = evidence_dir.join(&screenshot);

        // The app put through a run of its own, where the road asks for one. It happens before the
        // hand-over so that what the operator is asked to confirm is a window already standing:
        // there is nothing for them to press, and the app they had is gone by the time they read
        // the line.
        if ends_the_run(step) {
            run_again()
                .map_err(|e| format!("step {}: starting the app again failed: {e}", i + 1))?;
        }
        if let Some(command) = takes_away(step) {
            take_away(command)
                .map_err(|e| format!("step {}: taking `{command}` away failed: {e}", i + 1))?;
        }

        // The runs the automation has behind it before anyone presses start, so the count after the
        // press has something to be compared with (`starts_a_run`).
        let start = starts_a_run(step);
        let runs_before = match start {
            Some(_) => Some(
                count_runs(step)
                    .map_err(|e| format!("step {}: counting the runs failed: {e}", i + 1))?,
            ),
            None => None,
        };

        // Handed over first, shot second. The screen is nobody's until somebody has been asked to
        // stand it up, and a shot taken before that is a photograph of the step before this one.
        hand_over(&StepBrief {
            index: i,
            kind,
            window,
            instruction: &instruction,
            expected: expected.as_ref(),
            from_the_tree: from_tree,
        })
        .map_err(|e| format!("step {}: handing the step over failed: {e}", i + 1))?;

        // The app sent out the door by the step just handed over, and another brought up in its
        // place. The operator is the one who ended it — that is the whole of what these roads are
        // about — and the harness is the one who can bring it back: every shot is aimed at a pid,
        // and an app that has gone has none. It happens **after** the hand-over rather than before
        // it, which is the whole difference from `run-again`: there the operator confirms a window
        // already standing, and here they watch the one they were working in go.
        if goes_out_the_door(step) {
            run_again()
                .map_err(|e| format!("step {}: starting the app again failed: {e}", i + 1))?;
        }

        // Shot at the window the step named, except where the step is the closing of that window:
        // there the shot is of what is left standing. The road names where the press goes, not where
        // the camera does, and on `fold-back` those are two different windows — one of which no
        // longer exists by the time there is anything to photograph.
        let shot_at = if closes_its_window(step) { None } else { window };
        capture(shot_at, &shot_path)
            .map_err(|e| format!("step {}: capturing `{screenshot}` failed: {e}", i + 1))?;

        // An action that left the screen where it found it, said out loud before the run goes on.
        // Only an action, since an assert is meant to shoot the screen the step before it stood up;
        // and not the app's own restart, which is the harness's move and comes back to a window that
        // may well look the same, nor an agent taken away, which moves nothing on the screen at all.
        if kind == "action"
            && !ends_the_run(step)
            && !goes_out_the_door(step)
            && takes_away(step).is_none()
        {
            if let Some((aimed, shot)) = &before {
                if aimed.as_deref() == shot_at && same_picture(shot, &shot_path) {
                    say(&format!(
                        "step {}: the screen is the one the step before it left — this shot and that \
                         one are the same picture. An action that was never going to move anything \
                         reads like this too, but so does one nobody carried out.",
                        i + 1
                    ));
                }
            }
        }
        before = Some((shot_at.map(str::to_string), shot_path.clone()));

        // The press that starts a run, judged by whether the store holds one more run than it did
        // before the press — or, for a press the road says is refused, by its not holding one.
        if let (Some(raises), Some(was)) = (start, runs_before) {
            let now = count_runs(step)
                .map_err(|e| format!("step {}: counting the runs failed: {e}", i + 1))?;
            let raised = now > was;
            let pass = raised == raises;
            if !pass {
                passed = false;
            }
            records.push(StepRecord {
                index: i,
                kind,
                domain: domain.to_string(),
                op,
                window: window.map(str::to_string),
                instruction,
                screenshot,
                verdict: if pass { Verdict::Read } else { Verdict::Fail },
                expected: None,
                found: None,
                slipped: false,
                told: Some(format!(
                    "the automation had {was} run(s) before the press and {now} after ({}, expected {}, {})",
                    if raised { "a run was started" } else { "no run was started" },
                    if raises { "one started" } else { "none, the start refused" },
                    if pass { "as expected" } else { "MISMATCH" }
                )),
            });
            continue;
        }

        // The asserts nothing draws, put to the store instead of to the shot. Asked first, since a
        // step on that table names no expectation and would otherwise fall through to `Review`.
        if from_store {
            let (pass, note) = read_store(step)
                .map_err(|e| format!("step {}: reading the store failed: {e}", i + 1))?;
            if !pass {
                passed = false;
            }
            records.push(StepRecord {
                index: i,
                kind,
                domain: domain.to_string(),
                op,
                window: window.map(str::to_string),
                instruction,
                screenshot,
                verdict: if pass { Verdict::Read } else { Verdict::Fail },
                expected: None,
                found: None,
                slipped: false,
                told: Some(note),
            });
            continue;
        }

        // Judge an assert that named an expectation; keep the reading as evidence.
        let (verdict, found, slipped) = match (kind, &expected) {
            ("assert", Some(exp)) => {
                // Off the app's menu bar for the asserts on that table, off the tree of the window
                // the shot was aimed at for the ones on the other — off the shot for every other one.
                // All three answer the one question below, so only where the reading came from
                // differs.
                let reading = if from_menu {
                    read_menu()
                        .map_err(|e| format!("step {}: reading the menu bar failed: {e}", i + 1))?
                } else if from_tree {
                    read_tree(shot_at, within)
                        .map_err(|e| format!("step {}: reading the screen failed: {e}", i + 1))?
                } else {
                    read_text(&shot_path)
                        .map_err(|e| format!("step {}: reading `{screenshot}` failed: {e}", i + 1))?
                };
                let hit = held_whatever_the_spacing(&reading.text, &fold(&exp.text));
                let _ = std::fs::write(
                    evidence_dir.join(format!("{:02}-{kind}-{domain}-{op}.txt", i + 1)),
                    &reading.raw,
                );
                let pass = hit.found == exp.present;
                if !pass {
                    passed = false;
                }
                (
                    if pass { Verdict::Pass } else { Verdict::Fail },
                    Some(hit.found),
                    hit.found && hit.slipped,
                )
            }
            ("assert", None) => (Verdict::Review, None, false),
            _ => (Verdict::Action, None, false),
        };

        let record = StepRecord {
            index: i,
            kind,
            domain: domain.to_string(),
            op,
            window: window.map(str::to_string),
            instruction,
            screenshot,
            verdict,
            expected,
            found,
            slipped,
            told: None,
        };
        records.push(record);
    }
    Ok(WalkOutcome { records, passed })
}

/// Whether this step is the app itself being run again — one of the two moves on a road carried out
/// by the harness rather than by whoever is standing at the screen.
///
/// It is asked of the step rather than declared in the scenario, because it is not a thing a road
/// chooses: an op that ends the run ends it, and a road that could ask for the step without the
/// restart would be reading a window nothing had put in front of it.
fn ends_the_run(step: &Step) -> bool {
    matches!(step, Step::Action { domain: Domain::Store, op, .. } if op == "run-again")
}

/// The agent this step takes off the machine, where it is `workspace take-away` — the other move on
/// a road the harness carries out itself ([`ends_the_run`] being the first).
fn takes_away(step: &Step) -> Option<&str> {
    match step {
        Step::Action { domain: Domain::Workspace, op, with, .. } if op == "take-away" => {
            with.get("command").and_then(|v| v.as_str())
        }
        _ => None,
    }
}

/// Whether this step is the operator ending the app — the way out pressed, and answered so that it
/// is taken.
///
/// It is asked of the step rather than declared in the scenario, for the reason [`ends_the_run`] is:
/// an answer that takes the door takes it, and a road that could say otherwise would be reading a
/// window nothing had left standing. Three steps do it — a `quit` nothing was asked about
/// (`asks: false`), an `answer-quit` answered anything but `cancel`, an omitted answer included, and
/// a `files edit-and-leave` taken through the menu, which is that same first door pressed with
/// something still unwritten on the page.
fn goes_out_the_door(step: &Step) -> bool {
    match step {
        Step::Action { domain: Domain::Store, op, with, .. } if op == "quit" => {
            with.get("asks").and_then(|v| v.as_bool()) == Some(false)
        }
        // The draft page's way out, which is the same door with something unwritten still on the
        // page: `menu` ends the app and `split-window` ends one window of two.
        Step::Action { domain: Domain::Files, op, with, .. } if op == "edit-and-leave" => {
            with.get("how").and_then(|v| v.as_str()) == Some("menu")
        }
        Step::Action { domain: Domain::Store, op, with, .. } if op == "answer-quit" => {
            with.get("answer").and_then(|v| v.as_str()) != Some("cancel")
        }
        _ => false,
    }
}

/// Whether this step closes the window it is carried out in — the one place on these roads where the
/// window a step is pressed in and the window its shot is taken of come apart.
///
/// It is asked of the step rather than declared in the scenario, for the reason [`ends_the_run`] is:
/// a road names the window the operator stands at, and both ways out of a split window — the control
/// that folds it back, and the close at its own corner — are pressed in the window that goes away. Left to the road, the field would have to mean two things at once — the
/// window to press in, and the window to shoot — and the second would be unanswerable here, because
/// the window that is left is the app's one window and a road says that by saying nothing.
fn closes_its_window(step: &Step) -> bool {
    match step {
        Step::Action { domain: Domain::Workspace, op, .. } if op == "fold-back" => true,
        // The same window shut by its own corner rather than by the control that folds it back. What
        // is left standing is the board, which is the app's one window again — so the shot goes where
        // the fold's does, and for the same reason.
        Step::Action { domain: Domain::Files, op, with, .. } if op == "edit-and-leave" => {
            with.get("how").and_then(|v| v.as_str()) == Some("split-window")
        }
        _ => false,
    }
}

/// Whether two shots are the same picture, byte for byte.
///
/// Byte equality and not a likeness, because the two errors are not worth the same. Two shots that
/// differ by a blinking caret are two pictures here, and the walk says nothing about them — a
/// remark withheld costs a run the driver would have caught anyway. A remark made where the screen
/// did move would cost the driver their trust in every later one.
///
/// A shot that cannot be read back is not the same picture as anything: the silence is the safe
/// answer, and a shot that failed to land has already stopped the walk at the capture.
fn same_picture(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(u), Ok(v)) if u == v)
        }
        _ => false,
    }
}

/// A domain as a road writes it — the other half of the `store blobs` a message names a step by.
pub fn domain_str(d: Domain) -> &'static str {
    match d {
        Domain::Task => "task",
        Domain::Decision => "decision",
        Domain::Comment => "comment",
        Domain::Project => "project",
        Domain::Dimension => "dimension",
        Domain::Store => "store",
        Domain::Folder => "folder",
        Domain::Attachment => "attachment",
        Domain::Automation => "automation",
        Domain::Repo => "repo",
        Domain::Mcp => "mcp",
        Domain::Tick => "tick",
        Domain::Workspace => "workspace",
        Domain::Files => "files",
        Domain::Notify => "notify",
        Domain::Viewer => "viewer",
    }
}

/// Write the run's manifest — the scenario, the world it was walked from, the roll-up, and every
/// step's instruction, verdict and evidence — as JSON into the evidence dir, so a later pass (a
/// human closing the `Review`s, or a release gate) reads the checklist and its verdicts back
/// without re-walking the scenario.
///
/// `stood` is what the premise put in the store before the first shot, a line per step. It belongs
/// in the evidence for the reason the shots do: what a screen showed is only as good as the world it
/// was showing, and a reader coming back to a manifest cannot ask the store — it went out with the
/// run.
pub fn write_manifest(
    dir: &Path,
    scenario: &Scenario,
    stood: &[String],
    outcome: &WalkOutcome,
) -> Result<PathBuf, String> {
    let steps: Vec<String> = outcome
        .records
        .iter()
        .map(|r| {
            let expect = match (&r.expected, r.found) {
                (Some(e), Some(found)) => format!(
                    ",\"expected\":{},\"present\":{},\"found\":{},\"slipped\":{}",
                    js(&e.text),
                    e.present,
                    found,
                    r.slipped
                ),
                _ => String::new(),
            };
            // The window only when the road named one: an app with a single window has nothing to
            // say here, and a key carrying `null` on every step of every road would read as a
            // question each of them had been asked.
            let window = match &r.window {
                Some(w) => format!(",\"window\":{}", js(w)),
                    None => String::new(),
                };
            // What the store answered, for a step the screen had no answer for. It carries the whole
            // reading rather than a flag: the verdict says whether the count met, and this says what
            // it was — which is what a reader coming back to a red step needs and cannot re-ask for.
            let told = match &r.told {
                Some(t) => format!(",\"told\":{}", js(t)),
                None => String::new(),
            };
            format!(
                "{{\"step\":{},\"kind\":{},\"domain\":{},\"op\":{},\"verdict\":{},\"instruction\":{},\"screenshot\":{}{}{}{}}}",
                r.index + 1,
                js(r.kind),
                js(&r.domain),
                js(&r.op),
                js(r.verdict.as_str()),
                js(&r.instruction),
                js(&r.screenshot),
                window,
                expect,
                told
            )
        })
        .collect();
    let world: Vec<String> = stood.iter().map(|s| js(s)).collect();
    let json = format!(
        "{{\"scenario\":{},\"title\":{},\"passed\":{},\"world\":[{}],\"steps\":[{}]}}",
        js(&scenario.id),
        js(&scenario.title),
        outcome.passed,
        world.join(","),
        steps.join(",")
    );
    let path = dir.join("manifest.json");
    std::fs::write(&path, json).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// Encode a string as a JSON string literal (correct escaping, no bespoke struct just for output).
fn js(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// The same JSON-string encoding, for the bin's own `--json` line.
pub fn js_out(s: &str) -> String {
    js(s)
}

// ---------------------------------------------------------------------------
// Tests — the pure walk, the instruction/expectation rendering, and the OCR
// verdict, all with injected side effects (no GUI, no Vision required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const SCENARIO: &str = r#"
id: sample
title: A task assigned to me-ai surfaces in the listing
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: assign
    with: { target: seed, assignee: me-ai }
  - type: assert
    domain: task
    op: listed
    with: { filter: "assignee:me-ai status:todo", target: seed, present: true }
"#;

    /// A reading as the tool hands one back: what the reader returned, and that folded. The fold is
    /// the tool's own in a real run, so a test standing in for it applies the same rule here rather
    /// than writing a folded string by hand that nothing would keep honest.
    fn reading(raw: &str) -> Reading {
        Reading { text: fold(raw), raw: raw.to_string() }
    }

    fn load(yaml: &str) -> Scenario {
        let s = amenbo_scenario::load_str(yaml).expect("parses");
        s.validate().expect("valid");
        s
    }

    /// The reader handed to a walk over a road with no step on [`reads_the_store`]. Being called at
    /// all is this harness sending a step somewhere it does not belong, so it says so rather than
    /// answering.
    fn nothing_to_read(_: &Step) -> Result<(bool, String), String> {
        unreachable!("no step on this road is closed by reading the store")
    }

    /// The counter handed to a walk over a road that presses no start ([`starts_a_run`]).
    fn nothing_started(_: &Step) -> Result<usize, String> {
        unreachable!("no step on this road starts a run")
    }

    /// The same, for [`reads_the_tree`]: a road with no step on that table is never to reach for
    /// the accessibility tree, and a walk that did would be reading a screen off the wrong side.
    fn nothing_on_the_tree(_: Option<&str>, _: Option<&str>) -> Result<Reading, String> {
        unreachable!("no step on this road is read off the accessibility tree")
    }

    /// The same for the menu bar: a road with no step on that table is never to reach for one.
    fn nothing_on_the_menu() -> Result<Reading, String> {
        Err("the menu bar was read on a road with no step that reads it".into())
    }

    /// Where a walk's remarks go in a test that is not about them. It drops them rather than
    /// refusing to be called: these walks shoot one fixture over and over, so every action after the
    /// first is a screen that did not move and the walk is right to say so.
    fn unheard(_: &str) {}

    /// Every screen op the automation domain carries, rendered. What this guards is that the
    /// mapping is there at all: an op in the registry with no arm here fails closed
    /// ([`unmapped`]), which is exactly what a road written against it would meet, and the roads
    /// this vocabulary was grown for are all still to be written.
    #[test]
    fn every_automation_screen_op_renders_an_instruction() {
        let s = load(r#"
id: x
title: y
given:
  - { type: action, domain: automation, op: create, with: { name: Morning round }, as: auto }
  - { type: action, domain: automation, op: action-add, with: { name: Review }, as: act }
  - { type: action, domain: task, op: create, with: { title: SEED }, as: seed }
  - { type: action, domain: project, op: create, with: { name: Another }, as: another }
steps_gui:
  - type: action
    domain: automation
    op: screen
    with: { tab: automations }
  - type: assert
    domain: automation
    op: listed
    with: { target: auto, placements: 3, present: true }
  - type: action
    domain: automation
    op: create
    with: { name: Evening round }
    as: evening
  - type: action
    domain: automation
    op: open
    with: { target: auto }
  - type: assert
    domain: automation
    op: lap-pictured
    with: { head: take }
  - type: assert
    domain: automation
    op: pictured
    with: { name: work, unfed: true }
  - type: assert
    domain: automation
    op: line-pictured
    with: { from: take, exit: got one, to: work }
  - type: assert
    domain: automation
    op: line-pictured
    with: { from: work, ends: done }
  - type: action
    domain: automation
    op: pick-box
    with: { name: work }
  - type: assert
    domain: automation
    op: panel-shows
    with: { field: prompt, value: do it }
  - type: action
    domain: automation
    op: panel-set
    with: { field: name, value: implement }
  - type: action
    domain: automation
    op: answer-filter
    with: { setting: which, row: assignee, value: My AI }
  - type: action
    domain: automation
    op: answer-choice
    with: { setting: which way, value: take the next one }
  - type: action
    domain: automation
    op: pick-wire
    with: { input: note, from: take }
  - type: action
    domain: automation
    op: insert-box
    with: { after: work, exit: got one, name: review }
  - type: action
    domain: automation
    op: add-output
    with: { exit: got one, name: note, kind: value, required: true }
  - type: assert
    domain: automation
    op: launch
    with: { ready: false, reason: unwired_input, box: work, at: note }
  - type: assert
    domain: automation
    op: launch
    with: { ready: true }
  - type: action
    domain: automation
    op: start
    with: { target: auto }
    as: run
  - type: assert
    domain: automation
    op: run-pane
    with: { target: run, step: work, task: seed, present: true }
  - type: assert
    domain: automation
    op: run-row
    with: { target: run, state: running }
  - type: assert
    domain: automation
    op: run-row
    with: { target: run, state: failed, reason: no_way_on }
  - type: action
    domain: automation
    op: press-run
    with: { target: run, press: pause }
  - type: action
    domain: automation
    op: press-run
    with: { target: run, press: resume, on: pane }
  - type: action
    domain: automation
    op: close-run-pane
    with: { target: run }
  - type: assert
    domain: automation
    op: action-listed
    with: { target: act, used_by: 2, reach: project }
  - type: action
    domain: automation
    op: action-make
    with: { name: Triage, reach: device }
    as: triage
  - type: action
    domain: automation
    op: action-open
    with: { target: act }
  - type: action
    domain: automation
    op: action-rewrite
    with: { step: look, prompt: look at it twice }
  - type: assert
    domain: automation
    op: every-listed
    with: { target: auto, project: another }
  - type: action
    domain: automation
    op: start-from-list
    with: { target: auto }
    as: from_list
  - type: assert
    domain: automation
    op: history-row
    with: { target: from_list, state: canceled }
  - type: action
    domain: automation
    op: every-open
    with: { target: auto, project: another }
  - type: action
    domain: automation
    op: action-scope
    with: { target: act, reach: device }
  - type: action
    domain: automation
    op: action-scope
    with: { target: act, reach: project, refused: invalid }
  - type: assert
    domain: automation
    op: scope-refusal-names
    with: { target: act, reach: project, names: auto }
  - type: assert
    domain: automation
    op: not-ready-note
    with: { target: auto, reason: open_exit }
  - type: assert
    domain: automation
    op: held-by
    with: { target: run }
  - type: action
    domain: automation
    op: held-go
    with: { target: run }
  - type: assert
    domain: automation
    op: held-by
    with: { present: false }
"#);
        let mut ins = Instructor::new();
        // What the premise made is what the road then points at, so its labels are learnt without a
        // word of it being rendered.
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> =
            steps.iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("automations"), "{}", lines[0]);
        assert!(lines[1].contains("Morning round") && lines[1].contains("3 actions"), "{}", lines[1]);
        assert!(lines[2].contains("\"Evening round\"") && lines[2].contains("build screen"), "{}", lines[2]);
        assert!(lines[6].contains("\"got one\"") && lines[6].contains("\"work\""), "{}", lines[6]);
        assert!(lines[7].contains("the run ends"), "{}", lines[7]);
        assert!(lines[15].contains("row that opens inside that card") && lines[15].contains("a value"), "{}", lines[15]);
        assert!(lines[16].contains("nothing reaches one of a box's required inputs"), "{}", lines[16]);
        assert!(lines[19].contains("\"work\"") && lines[19].contains("no action name") && !lines[19].contains("\"build\""), "{}", lines[19]);
        assert!(
            lines.iter().any(|l| l.contains("makes an action") && l.contains("\"Triage\"") && l.contains("the global library")),
            "the action made from the list is said with its reach",
        );
        let n = lines.len();
        assert!(
            lines[n - 4].contains("\"Morning round\" is not ready to start")
                && lines[n - 4].contains("nothing is set to happen after one of a box's ways out"),
            "{}",
            lines[n - 4]
        );
        assert!(lines[n - 3].contains("using it") && lines[n - 3].contains("still takes writes"), "{}", lines[n - 3]);
        assert!(lines[n - 2].contains("opens its pane") && lines[n - 2].contains("pane the run is drawn in"), "{}", lines[n - 2]);
        assert!(lines[n - 1].contains("no band"), "{}", lines[n - 1]);
    }

    /// A cell of the table of who carries each step out: read for what it says, and for the ● that
    /// tells a value the step chose from one it falls back to.
    #[test]
    fn a_carrier_cell_is_read_for_its_value_and_its_mark() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: automation
    op: carrier-shows
    with: { step: write, field: agent, value: Claude Code, marked: false }
  - type: assert
    domain: automation
    op: carrier-shows
    with: { step: write, field: model, value: scenario-model-09, marked: true }
  - type: assert
    domain: automation
    op: carrier-shows
    with: { step: write, field: agent }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let fallen = ins.render(&steps[0]).expect("renders");
        assert!(
            fallen.contains("row for \"write\" reads \"Claude Code\" in its agent column") && fallen.contains("no ●"),
            "{fallen}"
        );
        let chosen = ins.render(&steps[1]).expect("renders");
        assert!(chosen.contains("in its model column") && chosen.contains("with ● beside it"), "{chosen}");
        let drawn = ins.render(&steps[2]).expect("renders");
        assert!(drawn.contains("its agent column is filled in") && !drawn.contains('●'), "{drawn}");

        let read = |st: &Step| ins.expectation(st).map(|e| e.text);
        assert_eq!(read(&steps[0]).as_deref(), Some("Claude Code"));
        assert_eq!(read(&steps[2]), None, "a cell with no value named leaves the reading to an eye");
    }

    /// A reason under the build screen's head is pressed by its code and the box it names, and a
    /// reading of one says whether its line is a press at all.
    #[test]
    fn a_launch_reason_is_pressed_and_read_for_whether_it_is_a_press() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: press-reason
    with: { reason: unwired_input, box: work }
  - type: assert
    domain: automation
    op: launch
    with: { ready: false, reason: unwired_input, box: work, pressable: true, present: true }
  - type: assert
    domain: automation
    op: launch
    with: { ready: false, reason: no_steps, pressable: false, present: true }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("find the reason") && lines[0].contains("\"work\" is picked out"), "{}", lines[0]);
        assert!(lines[1].contains("its line is a press"), "{}", lines[1]);
        assert!(lines[2].contains("not a press") && lines[2].contains("opens nothing"), "{}", lines[2]);
    }

    /// A reason whose gap is inside an action says it opens the action to fix it, and the press lands
    /// on that action's build screen — on the step it names, or on nothing for an action with no step.
    /// `opens` is refused on a reason that names no step inside one.
    #[test]
    fn a_launch_reason_inside_an_action_opens_the_action_on_its_step() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: press-reason
    with: { reason: open_exit, box: write, opens: draft }
  - type: action
    domain: automation
    op: action-back
  - type: action
    domain: automation
    op: press-reason
    with: { reason: action_empty, box: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: unanswered_cfg, box: take, opens: take }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let inside = ins.render(&steps[0]).expect("renders");
        assert!(inside.contains("opens the action to fix it") && inside.contains("\"draft\" opens over"), "{inside}");
        assert!(inside.contains("the step \"write\" picked out"), "{inside}");
        let back = ins.render(&steps[1]).expect("renders");
        assert!(back.contains("going back to the automation") && back.contains("in front again"), "{back}");
        let empty = ins.render(&steps[2]).expect("renders");
        assert!(empty.contains("\"draft\" opens over") && empty.contains("no step picked out"), "{empty}");
        assert!(ins.render(&steps[3]).is_err(), "a setting on the placement is not inside the action");
    }

    /// The rest of the reasons mended inside an action: one still being created and one handing on the
    /// task open it with nothing picked, and a line inside ending the run with the task open opens it
    /// on that step. The same line ending the run from the placement's own way out, and a way out going
    /// on to a box that takes another task, are the placement's, so their press picks the box.
    #[test]
    fn the_rest_of_the_launch_reasons_inside_an_action_open_it() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: press-reason
    with: { reason: action_draft, box: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: hands_on_task_taken, box: write, opens: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: hands_on_task_taken, box: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: task_left_open_at_end, box: write, opens: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: task_left_open_at_end, box: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: task_left_open, box: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: task_left_open, box: draft, opens: draft }
  - type: action
    domain: automation
    op: press-reason
    with: { reason: action_draft, box: write, opens: draft }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        for step in &steps[0..3] {
            let line = ins.render(step).expect("renders");
            assert!(line.contains("opens the action to fix it") && line.contains("\"draft\" opens over"), "{line}");
            assert!(line.contains("no step picked out"), "{line}");
        }
        let inside = ins.render(&steps[3]).expect("renders");
        assert!(inside.contains("\"draft\" opens over") && inside.contains("the step \"write\" picked out"), "{inside}");
        for step in &steps[4..6] {
            let line = ins.render(step).expect("renders");
            assert!(!line.contains("opens the action") && line.contains("\"draft\" is picked out"), "{line}");
        }
        assert!(ins.render(&steps[6]).is_err(), "a way out onto a box taking a task is the placement's");
        assert!(ins.render(&steps[7]).is_err(), "an action still being created names the action, not a step");
    }

    /// A test run is pressed on the build screen's head and stepped through in its pane: each step is
    /// said with which of how many, its way out and its prompt, the end with how the walk ended, and a
    /// reading is taken on the road's own words alone. A built-in named with a `box` is refused.
    #[test]
    fn a_test_run_is_stepped_through_in_its_pane() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - { type: action, domain: automation, op: test-run }
  - { type: assert, domain: automation, op: test-pane, with: { step: 1, total: 2, builtin: take_task, exit: 着手した } }
  - { type: action, domain: automation, op: test-move, with: { press: next } }
  - { type: assert, domain: automation, op: test-pane, with: { step: 2, total: 2, name: fix, prompt: fix it, box: work } }
  - { type: assert, domain: automation, op: test-pane-ended, with: { ended: completed } }
  - { type: assert, domain: automation, op: test-pane, with: { step: 1, total: 2, builtin: close_task, box: work } }
  - { type: action, domain: automation, op: test-move, with: { press: up } }
  - { type: assert, domain: automation, op: test-pane, with: { step: 2, total: 2, builtin: close_task } }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let press = ins.render(&steps[0]).expect("renders");
        assert!(press.contains("as a test run") && press.contains("asks for no file") && press.contains("test run button"), "{press}");
        let take = ins.render(&steps[1]).expect("renders");
        assert!(take.contains("step 1 of 2") && take.contains("the way out for having taken a task"), "{take}");
        assert!(take.contains("shows no prompt") && take.contains("built-in's box"), "{take}");
        assert!(ins.render(&steps[2]).expect("renders").contains("next step"));
        let fix = ins.render(&steps[3]).expect("renders");
        assert!(fix.contains("the step \"fix\"") && fix.contains("\"fix it\"") && fix.contains("box \"work\""), "{fix}");
        assert!(ins.render(&steps[4]).expect("renders").contains("all the way to the end"));
        assert!(ins.render(&steps[5]).is_err(), "a built-in is its own box");
        assert!(ins.render(&steps[6]).is_err(), "next / prev only");
        let close = ins.render(&steps[7]).expect("renders");
        assert!(close.contains("the way out for having closed the task") && !close.contains("\"完了\""), "{close}");
    }

    /// A run's pane goes to the ledger by its header's "See the history".
    #[test]
    fn a_run_pane_goes_to_the_history() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: see-history
"#);
        let mut ins = Instructor::new();
        let line = ins.render(&s.steps(Driver::Gui)[0]).expect("renders");
        assert!(line.contains("on the header") && line.contains("history tab"), "{line}");
    }

    /// A run's pane is read for the face it is turned to, and on the roles for the desk that stands and
    /// the step a seat of it says. A seat pressed turns it to the terminal and the bar over that is the
    /// way back — the pane's presses, never the row's.
    #[test]
    fn a_run_pane_is_read_for_its_face_and_turned_by_its_seat() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: automation
    op: run-roles
    with: { face: roles, desk: review, step: wait }
  - type: assert
    domain: automation
    op: run-roles
    with: { face: terminal }
  - type: assert
    domain: automation
    op: run-roles
    with: { face: roles }
  - type: action
    domain: automation
    op: press-run
    with: { press: terminal, on: pane }
  - type: action
    domain: automation
    op: press-run
    with: { press: roles, on: pane }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("desks of its roles") && lines[0].contains("a desk named \"review\""), "{}", lines[0]);
        assert!(lines[0].contains("the step \"wait\""), "{}", lines[0]);
        assert!(lines[1].contains("\"← Back to the roles\"") && !lines[1].contains("a desk named"), "{}", lines[1]);
        assert!(lines[2].contains("desks of its roles") && !lines[2].contains("a desk named"), "{}", lines[2]);
        assert!(lines[3].contains("press the seat this run sits in") && !lines[3].contains("\"Terminal\""), "{}", lines[3]);
        assert!(lines[4].contains("press \"← Back to the roles\""), "{}", lines[4]);

        let row = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: press-run
    with: { press: roles }
"#);
        let mut ins = Instructor::new();
        let refused = ins.render(&row.steps(Driver::Gui)[0]).expect_err("the row has no face to turn");
        assert!(refused.contains("the pane's"), "{refused}");
    }

    /// A row carries both pauses in the list behind its mark: the one after the action under way, and
    /// the one after the task the run is on, which is this run's alone. The workspace's header has no
    /// pause of its own to press.
    #[test]
    fn a_run_row_pauses_after_its_action_or_after_its_task() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: start
    as: run
  - type: action
    domain: automation
    op: press-run
    with: { target: run, press: pause }
  - type: action
    domain: automation
    op: press-run
    with: { target: run, press: pause-before-next-task }
  - type: action
    domain: automation
    op: pause-before-next-task
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let action = ins.render(&steps[1]).expect("the press renders");
        assert!(action.contains("on the row for this run") && action.contains("the action under way"), "{action}");
        let task = ins.render(&steps[2]).expect("the press renders");
        assert!(task.contains("on the row for this run"), "{task}");
        assert!(task.contains("\"Pause after the current task\"") && task.contains("the task it is on"), "{task}");
        assert!(!task.contains("the action under way"), "{task}");
        let header = ins.render(&steps[3]).expect_err("the workspace's header has no pause");
        assert!(header.contains("not yet mapped"), "{header}");
    }

    /// The pane is its launch's, so what is pressed on it is the launch's header: the pause after the
    /// current task, the resume and the stop — and no cancel.
    #[test]
    fn a_run_pane_presses_its_launch_header() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: press-run
    with: { press: pause, on: pane }
  - type: action
    domain: automation
    op: press-run
    with: { press: resume, on: pane }
  - type: action
    domain: automation
    op: press-run
    with: { press: stop, on: pane }
  - type: action
    domain: automation
    op: press-run
    with: { press: cancel, on: pane }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let line = |ins: &mut Instructor, i: usize| ins.render(&steps[i]).expect("the press renders");
        let pause = line(&mut ins, 0);
        assert!(pause.contains("on the header") && pause.contains("\"Pause\""), "{pause}");
        let resume = line(&mut ins, 1);
        assert!(resume.contains("\"Cancel the pause\" or \"Resume\""), "{resume}");
        let stop = line(&mut ins, 2);
        assert!(stop.contains("press \"Stop\"") && stop.contains("A question asks first"), "{stop}");
        let refused = ins.render(&steps[3]).expect_err("a launch's header has no cancel");
        assert!(refused.contains("the row's"), "{refused}");
    }

    /// The launch's header is read for where the launch stands — a pause taking hold by how many of its
    /// seats have stopped — and an ended one for having no moves left. It counts no one at work.
    #[test]
    fn a_launch_header_is_read_for_where_it_stands() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: automation
    op: launch-head
    with: { state: running }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: pausing, stopped: 1, seats: 3 }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: paused }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: ended }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: running, working: 1, of: 1 }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: paused, stopped: 1, seats: 1 }
  - type: assert
    domain: automation
    op: launch-head
    with: { state: pausing, stopped: 1 }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let running = ins.render(&steps[0]).expect("renders");
        assert!(running.contains("says \"Running\"") && running.contains("\"Pause\""), "{running}");
        let pausing = ins.render(&steps[1]).expect("renders");
        assert!(pausing.contains("\"Pausing: 1 / 3 seats stopped\"") && pausing.contains("\"Cancel the pause\", pressed"), "{pausing}");
        let paused = ins.render(&steps[2]).expect("renders");
        assert!(paused.contains("says \"Paused\"") && paused.contains("\"Resume\", pressed"), "{paused}");
        let ended = ins.render(&steps[3]).expect("renders");
        assert!(ended.contains("neither") && ended.contains("\"Stop\""), "{ended}");
        assert!(ins.render(&steps[4]).is_err(), "the header counts no one at work");
        assert!(ins.render(&steps[5]).is_err(), "the seats stopped are counted while a pause takes hold");
        assert!(ins.render(&steps[6]).is_err(), "the two counts are one phrase");
    }

    /// A start with no task to take is said as the press that stands the launch's pane, and that pane
    /// is read by the automation, with its roles on the bar and no run's row.
    #[test]
    fn a_start_that_waits_is_read_on_its_launch_pane() {
        let s = load(r#"
id: x
title: y
given:
  - { type: action, domain: automation, op: create, with: { name: a }, as: auto }
steps_gui:
  - type: action
    domain: automation
    op: start
    with: { waits: true }
  - type: action
    domain: automation
    op: start
  - type: assert
    domain: automation
    op: launch-pane
    with: { target: auto }
  - type: assert
    domain: automation
    op: run-pane
    with: { step: build, present: true }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let waits = ins.render(&steps[0]).expect("renders");
        assert!(waits.contains("no run starts") && waits.contains("a pane standing for the launch"), "{waits}");
        let plain = ins.render(&steps[1]).expect("renders");
        assert!(!plain.contains("no run starts"), "{plain}");
        let pane = ins.render(&steps[2]).expect("renders");
        assert!(pane.contains("no row of a run") && pane.contains("on the bar") && pane.contains("headcount"), "{pane}");
        // The run the launch opened once a task turned up, read in that pane with no run bound.
        let seated = ins.render(&steps[3]).expect("renders");
        assert!(seated.contains("for the launch,") && seated.contains("the number of the run it opened"), "{seated}");
        assert!(!seated.contains("this run"), "{seated}");
    }

    #[test]
    fn a_launch_pane_going_or_held_is_not_read_as_one_that_cannot_be_taken_away() {
        for state in ["running", "pausing", "paused"] {
            let line = pane_state(Some(state)).expect("the state renders");
            assert!(!line.contains("cannot be pressed"), "{state}: {line}");
        }
        let line = pane_state(Some("pausing")).expect("the state renders");
        assert!(line.contains("a chip saying it is pausing"), "{line}");
    }

    /// `held-by` reads the band a run is named in, so a road reading it names which run; only the
    /// band gone names none.
    #[test]
    fn held_by_names_the_run_its_band_says() {
        let ins = Instructor::new();
        let mut with = Args::new();
        assert!(ins.assert(Domain::Automation, "held-by", &with).is_err());
        with.insert("present".to_string(), serde_yaml::Value::Bool(false));
        assert!(ins.assert(Domain::Automation, "held-by", &with).is_ok());
    }

    /// A built-in is named by its key at each place a road meets one — its row on the actions tab, the
    /// head for the built-ins a line's `+` opens, the screen that reads it, and its box on the picture
    /// — and what it declares by the store's words. Its words are drawn in the machine's language, so
    /// the operator is told what each one is and never its words, and nothing of it is read off a shot.
    #[test]
    fn a_built_in_is_named_by_its_key_and_told_by_what_it_is() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - { type: action, domain: automation, op: builtin-open, with: { builtin: take_task } }
  - { type: assert, domain: automation, op: builtin-read, with: { builtin: take_task, settings: [絞り込み], exits: [着手した], used_by: 0 } }
  - { type: action, domain: automation, op: insert-box, with: { after: draft, exit: drafted, builtin: wait } }
  - { type: action, domain: automation, op: open-placed }
  - { type: assert, domain: automation, op: builtin-read, with: { builtin: wait, used_by: 1 } }
  - { type: action, domain: automation, op: pick-box, with: { builtin: take_task } }
  - { type: assert, domain: automation, op: pictured, with: { builtin: take_task } }
  - { type: assert, domain: automation, op: line-pictured, with: { from: draft, exit: drafted, to_builtin: close_task } }
  - { type: action, domain: automation, op: answer-choice, with: { builtin: fold_worktree, setting: 既定ブランチに無い変更があるとき, value: 捨てずに残す } }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).expect("every step renders")).collect();
        let take = "the built-in that takes a task";
        for line in &lines {
            assert!(!line.contains("タスクに着手する"), "a built-in's name is never quoted: {line}");
        }
        assert!(lines[0].contains(take) && lines[0].contains("interface's language"), "{}", lines[0]);
        assert!(
            lines[1].contains("settings listing the setting saying which tasks it takes")
                && lines[1].contains("ways out listing the way out for having taken a task")
                && !lines[1].contains("no task to take")
                && lines[1].contains("no automation runs it"),
            "{}", lines[1]
        );
        assert!(
            lines[2].contains("head for the built-ins")
                && lines[2].contains(&format!("confirm no row is listed for {take}"))
                && lines[2].contains("Press the row for the built-in that waits"),
            "{}", lines[2]
        );
        assert!(lines[3].contains("opens the action's build screen"), "{}", lines[3]);
        assert!(lines[4].contains("run by one automation"), "{}", lines[4]);
        assert!(lines[5].contains("press the box of") && lines[5].contains(take), "{}", lines[5]);
        assert!(lines[6].contains(take), "{}", lines[6]);
        assert!(lines[7].contains("going on to the box of the built-in that closes the task"), "{}", lines[7]);
        assert!(
            lines[8].contains("the setting saying what it does with changes the default branch does not have")
                && lines[8].contains("the choice that keeps them"),
            "{}", lines[8]
        );

        assert!(ins.expectation(&steps[1]).is_none(), "the screen's words are the machine's, not the road's");
        assert!(ins.expectation(&steps[6]).is_none(), "and so are the box's");
        let with = serde_yaml::from_str::<Args>("{ after: draft, action: act, builtin: take_task }").unwrap();
        assert!(
            ins.action(Domain::Automation, "insert-box", &with).is_err(),
            "a box picked off the library and off the built-ins at once is refused"
        );
        let with = serde_yaml::from_str::<Args>("{ after: draft, exit: drafted, builtin: take_task }").unwrap();
        assert!(
            ins.action(Domain::Automation, "insert-box", &with).unwrap_err().contains("start-role"),
            "the built-in that takes a task is offered on no line, so a road placing it there is refused"
        );
        let with = serde_yaml::from_str::<Args>("{ after: draft, exit: drafted, undecided: true, builtin: take_task }").unwrap();
        assert!(
            ins.action(Domain::Automation, "insert-box", &with).is_err(),
            "nor after a way out nothing has been decided for"
        );
        let with = serde_yaml::from_str::<Args>("{ builtin: タスクに着手する }").unwrap();
        assert!(
            ins.action(Domain::Automation, "builtin-open", &with).is_err(),
            "a built-in is named by its key, and its name is not one"
        );
        let with = serde_yaml::from_str::<Args>("{ builtin: take_task, setting: 絞り込み, value: 着手した }").unwrap();
        assert!(
            ins.action(Domain::Automation, "answer-choice", &with).is_ok(),
            "a word the built-in keeps is told by what it is"
        );
        let with = serde_yaml::from_str::<Args>("{ builtin: take_task, setting: nope, value: 着手した }").unwrap();
        assert!(
            ins.action(Domain::Automation, "answer-choice", &with).is_err(),
            "a word it does not keep is refused"
        );
    }

    /// What the dialog that puts a box in is told to declare on it. One of a thing and several read
    /// differently, and a road that wrote one way out should not be handed a sentence written for a
    /// list.
    #[test]
    fn a_box_made_on_a_line_is_asked_a_name_and_a_library_only() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: insert-box
    with: { after: take, name: work, reach: device }
  - type: action
    domain: automation
    op: insert-box
    with: { after: take, name: work, prompt: do it }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let line = ins.render(&steps[0]).expect("it renders");
        assert!(line.contains("write \"work\" in the search box"), "{line}");
        assert!(line.contains("the global library"), "{line}");
        assert!(line.contains("leave it open") && !line.contains("goes back"), "{line}");
        assert!(ins.render(&steps[1]).is_err(), "a prompt is the action's steps', not the dialog's");
    }

    /// A way out nothing has been decided for is pressed at the end of its dashed line, not on a `+`,
    /// and read as that dashed line rather than as no line. What is made there is still being made,
    /// over the automation, until one of the pair at its foot is pressed.
    #[test]
    fn an_action_is_made_off_a_way_out_nothing_was_decided_for() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: insert-box
    with: { after_builtin: take_task, exit: 着手した, undecided: true, name: work }
  - type: assert
    domain: automation
    op: action-over
    with: { name: work, draft: true }
  - type: action
    domain: automation
    op: add-step
    with: { name: write, prompt: write the draft }
  - type: action
    domain: automation
    op: pick-box
    with: { name: write }
  - type: action
    domain: automation
    op: set-next
    with: { ends: exit }
  - type: action
    domain: automation
    op: action-finish-creating
  - type: assert
    domain: automation
    op: line-pictured
    with: { from: work, present: false }
  - type: action
    domain: automation
    op: action-abandon
  - type: assert
    domain: automation
    op: line-pictured
    with: { from_builtin: take_task, exit: 着手した, present: false }
  - type: assert
    domain: automation
    op: action-over
    with: { name: work, draft: false }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> =
            steps.iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("dashed line") && !lines[0].contains("`+`"), "{}", lines[0]);
        assert!(lines[1].contains("still being made") && lines[1].contains("Escape"), "{}", lines[1]);
        assert!(lines[5].contains("saves the action and goes back") && lines[5].contains("finishes creating"), "{}", lines[5]);
        assert!(lines[6].contains("drawn dashed") && lines[6].contains("the box \"work\""), "{}", lines[6]);
        assert!(lines[7].contains("stops making") && lines[7].contains("goes ahead"), "{}", lines[7]);
        assert!(lines[8].contains("drawn dashed") && lines[8].contains("interface's language"), "{}", lines[8]);
        assert!(lines[9].contains("no mark saying the action is still being made"), "{}", lines[9]);
        assert!(ins.expectation(&steps[1]).is_none(), "the mark is the interface's words, an eye's");
    }

    /// The box a line leaves is named one way, the same as a box on the picture.
    #[test]
    fn a_line_leaves_a_box_named_one_way() {
        for with in ["{ exit: a }", "{ from: a, from_builtin: take_task, exit: 着手した }"] {
            let doc = format!(
                "id: x\ntitle: y\nsteps_gui:\n  - type: assert\n    domain: automation\n    op: line-pictured\n    with: {with}\n"
            );
            let s = amenbo_scenario::load_str(&doc).expect("parses");
            assert!(s.validate().is_err(), "{with}");
        }
    }

    /// The action build screen's three: a step added from the press above the picture, what leaving a
    /// way out leads to said on its row — and taken back — and a step deleted past the question the
    /// machine puts. A line taken away is read by an eye, the way out's name standing on its box.
    #[test]
    fn an_action_is_built_from_its_own_screen() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: add-step
    with: { name: draft, prompt: write it }
  - type: action
    domain: automation
    op: set-next
    with: { exit: drafted, to: review, max_times: 3 }
  - type: action
    domain: automation
    op: set-next
    with: { exit: drafted }
  - type: action
    domain: automation
    op: set-next
    with: { exit: drafted, ends: halt }
  - type: action
    domain: automation
    op: remove-step
  - type: assert
    domain: automation
    op: line-pictured
    with: { from: draft, exit: drafted, present: false }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> =
            steps.iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("adds a step on its own") && lines[0].contains("\"draft\""), "{}", lines[0]);
        assert!(lines[1].contains("opens \"review\"") && lines[1].contains("write 3"), "{}", lines[1]);
        assert!(lines[2].contains("nothing is said yet"), "{}", lines[2]);
        assert!(lines[3].contains("stops and calls a person"), "{}", lines[3]);
        assert!(lines[4].contains("deletes this step") && lines[4].contains("goes ahead"), "{}", lines[4]);
        assert!(lines[5].contains("the line leaving the box \"draft\"") && lines[5].contains("drawn dashed"), "{}", lines[5]);
        assert!(ins.expectation(&steps[5]).is_none(), "a line gone is an eye's");
    }

    /// The dialog that adds a step asks a name and a prompt alone, so a road that names ways out or
    /// inputs on it is refused rather than told to fill fields that are not there.
    #[test]
    fn a_step_added_with_ways_out_is_refused() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: add-step
    with: { name: draft, prompt: write it, exits: [drafted] }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        assert!(ins.render(&steps[0]).is_err());
    }

    /// The automation build screen's own: a role that starts nowhere given its start by the press
    /// beside the picture, which is the built-in that takes a task and nothing to choose, a box put
    /// in on a line leaving that built-in, and a placement taken off past the machine's question.
    #[test]
    fn an_automation_is_built_by_placing_actions_on_its_own_screen() {
        let s = load(r#"
id: x
title: y
given:
  - { type: action, domain: automation, op: action-add, with: { name: draft }, as: draft }
steps_gui:
  - type: action
    domain: automation
    op: start-role
  - type: action
    domain: automation
    op: set-next
    with: { builtin: take_task, exit: 着手した, ends: done }
  - type: action
    domain: automation
    op: insert-box
    with: { after_builtin: take_task, exit: 着手した, action: draft }
  - type: action
    domain: automation
    op: remove-placement
  - type: assert
    domain: automation
    op: pictured
    with: { builtin: take_task }
"#);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> =
            steps.iter().map(|st| ins.render(st).expect("every step renders")).collect();
        assert!(lines[0].contains("starts this role with") && lines[0].contains("that takes a task"), "{}", lines[0]);
        assert!(lines[0].contains("the button is gone"), "{}", lines[0]);
        assert!(lines[1].contains("the way out for having taken a task") && !lines[1].contains("着手した"), "{}", lines[1]);
        assert!(lines[2].contains("the box of the built-in that takes a task") && lines[2].contains("\"draft\""), "{}", lines[2]);
        assert!(lines[3].contains("takes this placement off") && lines[3].contains("goes ahead"), "{}", lines[3]);
        assert!(ins.expectation(&steps[4]).is_none(), "a built-in's box is an eye's");
    }

    /// The empty picture's press that placed the first action off three built-ins, and the start's
    /// pulldown that changed it, are gone from the screen, so a road naming either is refused as an op
    /// the driver does not know. A role's picture marks no box as its start, so a road asking for the
    /// mark is refused rather than told to find what is never drawn.
    #[test]
    fn a_start_chosen_or_marked_on_the_picture_is_refused() {
        for op in ["place-action", "replace-entry"] {
            let s = amenbo_scenario::load_str(&format!(
                "id: x\ntitle: y\nsteps_gui:\n  - {{ type: action, domain: automation, op: {op}, with: {{ builtin: take_task }} }}\n"
            ))
            .expect("parses");
            assert!(s.validate().is_err(), "{op}");
        }
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: automation
    op: pictured
    with: { builtin: take_task, entry: true }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        assert!(ins.render(&steps[0]).is_err(), "a role's picture marks no start");
    }

    /// A value the run writes some seconds after the move is waited for, and the line says how long:
    /// the road goes on as soon as it is there, and a value that never comes is left to the assert. A
    /// length written in words is refused rather than read out to the operator as it stands.
    #[test]
    fn a_value_the_run_writes_is_waited_for_up_to_the_seconds_given() {
        let s = load(r#"
id: x
title: y
given:
  - { type: action, domain: task, op: create, with: { title: the one it takes }, as: seed }
steps_gui:
  - type: action
    domain: task
    op: wait-field
    with: { target: seed, field: status, equals: in_progress, seconds: 30 }
  - type: action
    domain: task
    op: wait-field
    with: { target: seed, field: status, equals: in_progress, seconds: half a minute }
"#);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let line = ins.render(&steps[0]).expect("renders");
        assert!(line.contains("\"the one it takes\"") && line.contains("status = in_progress"), "{line}");
        assert!(line.contains("up to 30 seconds") && line.contains("go on anyway"), "{line}");
        assert!(ins.expectation(&steps[0]).is_none(), "a wait proves nothing");
        assert!(ins.render(&steps[1]).is_err(), "a length that is not a number of seconds is refused");
    }

    /// A limit belongs to a way out going on to a box, so a road writing one on an end is refused
    /// rather than handed a box the panel never draws.
    #[test]
    fn a_limit_on_a_way_out_that_ends_is_refused() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: set-next
    with: { exit: drafted, ends: done, max_times: 2 }
"#);
        let mut ins = Instructor::new();
        assert!(ins.render(&s.steps(Driver::Gui)[0]).is_err());
    }

    /// The name the output row's box starts on is the one thing it does for a reader, so a road
    /// naming the way out's own name is told to read the box rather than to fill it.
    #[test]
    fn the_output_dialog_is_read_where_the_name_is_the_way_outs_own() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: add-output
    with: { exit: drafted, name: drafted, kind: file, required: true }
  - type: action
    domain: automation
    op: add-output
    with: { exit: drafted, name: the draft, kind: file, required: true }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        assert!(
            ins.render(&steps[0]).expect("it renders").contains("already reads \"drafted\""),
            "the box starts on the way out's own name, so the road reads it",
        );
        assert!(
            ins.render(&steps[1]).expect("it renders").contains("write the name \"the draft\""),
            "a name of the reader's own is written",
        );
    }

    /// The marks on a step's box are colour, and a reading answers which words are on a shot — so a
    /// road naming one is an eye's, while the same box named without one is read.
    #[test]
    fn a_mark_on_a_step_is_left_to_an_eye_and_the_box_itself_is_read() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: automation
    op: pictured
    with: { name: work, present: true }
  - type: assert
    domain: automation
    op: pictured
    with: { name: work, unfed: true }
"#);
        let ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        assert_eq!(
            ins.expectation(&steps[0]).map(|e| e.text),
            Some("work".to_string()),
            "the box's own name is on the shot",
        );
        assert!(
            ins.expectation(&steps[1]).is_none(),
            "the outline saying an input is unfed is a colour, which no reading answers",
        );
    }

    #[test]
    fn instructions_read_a_bound_target_by_its_title() {
        let s = load(SCENARIO);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("the head of the todo column") && lines[0].contains("a task titled \"SEED\""));
        assert!(lines[1].contains("\"SEED\"") && lines[1].contains("me-ai"));
        assert!(lines[2].contains("\"SEED\"") && lines[2].contains("present in"));
    }

    /// What a library action is for is written on its own build screen and read on the library's
    /// row. The row is read on the note where the road names one — the name alone would pass a row
    /// that lost the line under it — and a rename moves the label later steps look for.
    #[test]
    fn an_actions_note_is_written_on_its_screen_and_read_on_its_row() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: automation
    op: action-make
    with: { name: Triage }
    as: act
  - type: action
    domain: automation
    op: action-update
    with: { target: act, name: Sorting, note: sorts what came in }
  - type: assert
    domain: automation
    op: action-listed
    with: { target: act, note: sorts what came in }
  - type: assert
    domain: automation
    op: action-listed
    with: { target: act, note: "" }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[1].contains("action build screen for \"Triage\"")
                && lines[1].contains("set the name to \"Sorting\"")
                && lines[1].contains("set the notes to \"sorts what came in\"")
                && lines[1].contains("Move off the box"),
            "got: {}", lines[1]
        );
        assert!(
            lines[2].contains("\"Sorting\"") && lines[2].contains("reading \"sorts what came in\" under its name"),
            "the rename moved the label, and the note is said: {}", lines[2]
        );
        assert!(lines[3].contains("no line under its name"), "got: {}", lines[3]);
        assert_eq!(ins.expectation(&steps[2]).map(|e| e.text).as_deref(), Some("sorts what came in"));
        assert!(ins.expectation(&steps[3]).is_none(), "a line that is not there is an eye's");

        let bare = load("id: x\ntitle: y\nsteps_gui:\n  - type: action\n    domain: automation\n    op: action-make\n    with: { name: T }\n    as: act\n  - type: action\n    domain: automation\n    op: action-update\n    with: { target: act }\n");
        let mut ins = Instructor::new();
        let said = bare.steps(Driver::Gui).iter().map(|st| ins.render(st)).collect::<Result<Vec<_>, _>>();
        assert!(said.is_err_and(|e| e.contains("writes a name or a note")), "a write naming nothing is refused");
    }

    /// A number the store issues is nothing a road could write, and nothing these lines could print:
    /// they are rendered from the YAML alone, before any world stands up. So the operator is sent to
    /// the record instead and reads the number off the screen, and the shape it goes in as is said.
    #[test]
    fn a_number_is_named_by_the_record_that_carries_it() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: narrow
    with: { number_of: seed }
  - type: assert
    domain: task
    op: found
    with: { number_of: seed, spelled: hash, target: seed, first: true }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[1].contains("the number of the task \"SEED\"") && !lines[1].contains("`#`"),
            "got: {}", lines[1]
        );
        assert!(lines[2].contains("the number of the task \"SEED\"") && lines[2].contains("`#`"), "got: {}", lines[2]);
        assert!(lines[2].contains("first of the answer"), "and the top is what the step asks for: {}", lines[2]);
    }

    /// The two boxes that read one side each. A number carrying no type code is whichever side the box
    /// it was typed into reads, so the line has to say which of the two tabs the operator is standing
    /// at — one that named neither could be walked on either.
    #[test]
    fn the_two_boxes_that_read_one_side_each_are_told_apart() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: decision
    op: create
    with: { title: WHY }
    as: why
  - type: action
    domain: task
    op: narrow
    with: { number_of: seed }
  - type: action
    domain: decision
    op: narrow
    with: { number_of: why }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[2].contains("On the board") && lines[2].contains("over the columns"), "got: {}", lines[2]);
        assert!(
            lines[3].contains("On the decisions tab") && lines[3].contains("the number of the decision \"WHY\""),
            "got: {}", lines[3]
        );
    }

    /// A number written into another record's text is said the same way a number typed into a box is:
    /// by the record that carries it, the operator reading it off the screen.
    #[test]
    fn a_number_written_into_text_is_named_by_the_record_that_carries_it() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: create
    with: { title: OTHER }
    as: other
  - type: action
    domain: task
    op: update
    with: { target: other, notes: SEE, mentions: seed }
  - type: action
    domain: task
    op: comment
    with: { target: other, text: SEE, mentions: seed }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        for line in &lines[2..] {
            assert!(
                line.contains("followed by the number of the task \"SEED\""),
                "got: {line}"
            );
        }
    }

    /// Where a hit stands is not something a reading gives back, so that step is left for an eye —
    /// while every other `found` keeps the expectation the reader closes it with.
    #[test]
    fn the_top_of_an_answer_is_left_for_an_eye() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: assert
    domain: task
    op: found
    with: { number_of: seed, target: seed, first: true }
  - type: assert
    domain: task
    op: found
    with: { number_of: seed, target: seed }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        for st in steps {
            ins.render(st).unwrap();
        }
        assert!(ins.expectation(&steps[1]).is_none(), "the top of the answer is the eye's to close");
        assert!(ins.expectation(&steps[2]).is_some(), "and merely being in it is still read");
    }

    /// **What is standing in the input line and what a program printed are one screen and two
    /// readings.** Both are read off the same shot, so nothing but the sentence tells the operator
    /// which they are being asked for — and the difference is the whole of what a hand-over owes: a
    /// build that sent the newline would have drawn what the program did with it, leaving the line
    /// empty, and a road that read either as the other would go green over exactly that.
    #[test]
    fn what_is_standing_unsent_is_asked_for_as_unsent() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: files
    op: hand-to-pane
  - type: assert
    domain: workspace
    op: in-the-box
    with: { shows: /work/notes.md }
  - type: assert
    domain: workspace
    op: pane
    with: { shows: /work/notes.md }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(lines[0].contains("pastes the row's path into the pane"), "got: {}", lines[0]);
        // The item leaves the path for the person, so the line says to leave it alone.
        assert!(lines[0].contains("leave it there"), "got: {}", lines[0]);
        assert!(lines[1].contains("not been sent"), "got: {}", lines[1]);
        assert_ne!(lines[1], lines[2], "the two readings are one screen and must not be one line");

        // And it is read off the shot, the same as what a program printed: the words are on it.
        assert_eq!(
            ins.expectation(&steps[1]),
            Some(Expectation { text: "/work/notes.md".to_string(), present: true })
        );
    }

    /// **A word an input method is still writing is on the screen and in no field, so the line has to
    /// say where to stop.** The operator is told not to settle it, because settling it here walks
    /// past the one moment the road exists for — and the press that sends it is one press rather than
    /// two once the keyboard has been away, a build that settled the word having closed the
    /// conversion with it.
    #[test]
    fn a_word_left_under_its_mark_is_sent_with_one_press_once_the_keyboard_has_been_away() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: workspace
    op: write-a-word
    with: { text: しなりおのことば }
  - type: action
    domain: workspace
    op: send-a-word
  - type: action
    domain: workspace
    op: send-a-word
    with: { away: true }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(lines[0].contains("input method"), "got: {}", lines[0]);
        assert!(lines[0].contains("しなりおのことば"), "got: {}", lines[0]);
        assert!(lines[0].contains("do not press return"), "the word is left standing: {}", lines[0]);

        assert!(lines[1].contains("press return twice"), "got: {}", lines[1]);
        assert!(!lines[1].contains("command and press tab"), "nothing takes the keyboard away here: {}", lines[1]);

        // The two are not one line with a word changed: what parts them is how many presses the
        // operator is asked for, which is the whole of what the second half reads.
        assert!(lines[2].contains("command and press tab"), "got: {}", lines[2]);
        assert!(lines[2].contains("once, and only once"), "got: {}", lines[2]);
    }

    /// **A hand full and a hand with one thing in it are two gestures, and the line has to say which.**
    /// Two files let go one after the other end on the same input line as a pair let go together, so
    /// an instruction that named them one at a time would be walked as two drops and read as proof of
    /// something nobody asked about. The pair form says the selecting, the one movement and the one
    /// release, because each of the three is a place an operator would otherwise split it.
    #[test]
    fn a_pair_dragged_in_together_is_one_movement_and_says_so() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: workspace
    op: drop-in
    with: { brings: seeds.csv }
  - type: action
    domain: workspace
    op: drop-in
    with: { brings: seeds.csv, beside: labels.txt }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(lines[0].contains("drag a file named \"seeds.csv\""), "got: {}", lines[0]);
        assert!(!lines[0].contains("labels.txt"), "got: {}", lines[0]);

        assert!(lines[1].contains("\"seeds.csv\""), "got: {}", lines[1]);
        assert!(lines[1].contains("\"labels.txt\""), "got: {}", lines[1]);
        assert!(lines[1].contains("together"), "the selecting is what makes it one hand: {}", lines[1]);
        assert!(lines[1].contains("one movement"), "got: {}", lines[1]);
    }

    /// **The three ways out of a file's menu are three different sentences, and none of them is shot.**
    /// What the operator is told to press has to name one item and not another — the three sit next to
    /// each other on one menu — and what they are then asked to confirm cannot be read off the picture
    /// the run takes: an application that came forward, or the operating system's own chooser, is not on
    /// Amenbo's window. An expectation appearing on any of the three would send OCR hunting Amenbo's
    /// window for words that were never going to be there, and fail the road over the harness.
    #[test]
    fn each_way_out_of_a_files_menu_is_its_own_line_and_none_of_them_is_read_off_the_shot() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: files
    op: menu
    with: { name: watering.md, section: tree }
  - type: action
    domain: files
    op: hand-over
    with: { door: usual }
  - type: assert
    domain: files
    op: handed-over
    with: { door: usual }
  - type: action
    domain: files
    op: hand-over
    with: { door: pick }
  - type: assert
    domain: files
    op: handed-over
    with: { door: pick }
  - type: action
    domain: files
    op: hand-over
    with: { door: manager }
  - type: assert
    domain: files
    op: handed-over
    with: { door: manager }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(lines[0].contains("right-click the row \"watering.md\""), "got: {}", lines[0]);
        assert!(lines[1].contains("already opens that kind of file with"), "got: {}", lines[1]);
        assert!(lines[3].contains("an application you pick"), "got: {}", lines[3]);
        assert!(lines[5].contains("shows the file in the file manager"), "got: {}", lines[5]);

        for i in [2, 4, 6] {
            assert_eq!(ins.expectation(&steps[i]), None, "step {i} is not a reading of the shot");
        }
    }

    /// Closing a tab is three states and not one, so it is three instructions. A tab holding
    /// something the disk does not have asks before it goes and the answer is the reader's; a tab
    /// with nothing to lose is closed without a word. An operator told to expect a question that
    /// never comes stops and reports the face, which is why the arm with no answer says so plainly.
    #[test]
    fn closing_a_tab_says_whether_it_asks_and_what_to_answer() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: files
    op: close-tab
    with: { name: watering.md }
  - type: action
    domain: files
    op: close-tab
    with: { name: watering.md, answer: "no" }
  - type: action
    domain: files
    op: close-tab
    with: { name: watering.md, answer: "yes" }
  - type: action
    domain: files
    op: close-tab
    with: { name: watering.md, answer: later }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();

        let quiet = ins.render(&steps[0]).unwrap();
        assert!(quiet.contains("Nothing is asked"), "got: {quiet}");
        let kept = ins.render(&steps[1]).unwrap();
        assert!(kept.contains("answer no") && kept.contains("stays"), "got: {kept}");
        let gone = ins.render(&steps[2]).unwrap();
        assert!(gone.contains("answer yes") && gone.contains("The tab goes"), "got: {gone}");
        // An answer outside the two the question offers is a scenario bug, met here rather than in
        // front of a screen.
        let err = ins.render(&steps[3]).unwrap_err();
        assert!(err.contains("does not know the answer `later`"), "got: {err}");
    }

    /// The two readings a file written underneath needs: which tab is holding something, and which
    /// side of the comparison is whose. Both are about telling two things apart — a mark that
    /// followed the reader rather than the text, and two texts drawn the wrong way round — so both
    /// name what they are about rather than leaving it to whatever is on top.
    #[test]
    fn the_mark_and_the_comparison_both_name_which_is_which() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: files
    op: tab-unsaved
    with: { name: watering.md }
  - type: assert
    domain: files
    op: tab-unsaved
    with: { name: soil.md, present: false }
  - type: assert
    domain: files
    op: compared
    with: { theirs: the hose, mine: not yet kept }
"#);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(lines[0].contains("\"watering.md\"") && lines[0].contains("has not been saved"), "got: {}", lines[0]);
        assert!(lines[1].contains("\"soil.md\"") && lines[1].contains("no mark"), "got: {}", lines[1]);
        assert!(
            lines[2].contains("disk's holds \"the hose\"") && lines[2].contains("yours holds \"not yet kept\""),
            "got: {}",
            lines[2]
        );
        // None of the three is read off the shot: what a mark is drawn as belongs to the theme, and
        // the comparison is a screen an eye is standing in front of.
        for (i, st) in steps.iter().enumerate() {
            assert_eq!(ins.expectation(st), None, "step {i} is not a reading of the shot");
        }
    }

    #[test]
    fn a_listed_assert_expects_the_bound_title_present() {
        let s = load(SCENARIO);
        let mut ins = Instructor::new();
        for st in s.steps(Driver::Gui) {
            ins.render(st).unwrap();
        }
        let exp = ins.expectation(&s.steps(Driver::Gui)[2]).expect("listed has an expectation");
        assert_eq!(exp, Expectation { text: "SEED".to_string(), present: true });
    }

    /// A card past the states a road is watching is a card that has ended, and its title is on screen
    /// with a line through it. Both halves are checked, since the absent one is the half that would
    /// otherwise read green off a reading that found nothing because it could read nothing.
    #[test]
    fn a_step_naming_an_ended_task_is_left_for_review() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: SCENARIO — work is over }
    as: finished
  - type: action
    domain: task
    op: status
    with: { target: finished, status: done }
  - type: action
    domain: task
    op: create
    with: { title: SCENARIO — still to be taken }
    as: waiting
steps_gui:
  - type: assert
    domain: task
    op: narrowed
    with: { target: finished, present: true }
  - type: assert
    domain: task
    op: narrowed
    with: { target: finished, present: false }
  - type: assert
    domain: task
    op: narrowed
    with: { target: waiting, present: true }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();

        assert!(ins.expectation(&steps[0]).is_none(), "a struck title is not OCR's to read");
        assert!(ins.expectation(&steps[1]).is_none(), "and its absent half is not either");
        assert!(lines[0].contains("line through it"), "the line says why an eye is owed: {}", lines[0]);

        // The card beside it is untouched: this is about the one state that draws the line, not about
        // every card on a board that happens to hold one.
        assert_eq!(
            ins.expectation(&steps[2]).expect("a task still open is read as ever"),
            Expectation { text: "SCENARIO — still to be taken".to_string(), present: true }
        );
        assert!(!lines[2].contains("line through it"));
    }

    /// The state moves rather than being set once: a world that took a task through a terminal state
    /// and back out leaves a title an eye is not owed. Written as a premise because that is where it
    /// can be written — the harness maps no op that ends a task onto the screen, so a road has no way
    /// to walk one.
    #[test]
    fn a_task_taken_back_out_of_a_terminal_state_is_readable_again() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: status
    with: { target: seed, status: done }
  - type: action
    domain: task
    op: status
    with: { target: seed, status: in_progress }
steps_gui:
  - type: assert
    domain: task
    op: listed
    with: { filter: "status:in_progress", target: seed, present: true }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let line = ins.render(&steps[0]).unwrap();
        assert_eq!(
            ins.expectation(&steps[0]).expect("no line is drawn through it any more"),
            Expectation { text: "SEED".to_string(), present: true }
        );
        assert!(!line.contains("line through it"));
    }

    #[test]
    fn a_field_assert_is_left_for_review() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: a
  - type: assert
    domain: task
    op: field
    with: { target: a, field: status, equals: todo }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.render(&s.steps(Driver::Gui)[0]).unwrap();
        assert!(ins.expectation(&s.steps(Driver::Gui)[1]).is_none(), "a field assert is not OCR-judged");
    }

    /// A task is taken on its status pulldown, and the two statuses that end it are left to `done`:
    /// the screen asks for their text first, and a status step carries none.
    #[test]
    fn a_status_step_is_a_pick_on_the_pulldown_short_of_an_ending() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: a
  - type: action
    domain: task
    op: status
    with: { target: a, status: in_progress }
  - type: action
    domain: task
    op: status
    with: { target: a, status: done }
"#;
        let s = load(yaml);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        ins.render(&steps[0]).unwrap();
        let line = ins.render(&steps[1]).unwrap();
        assert!(line.contains("\"T\"") && line.contains("choose in progress on its status pulldown"), "{line}");
        let err = ins.render(&steps[2]).unwrap_err();
        assert!(err.contains("`done`"), "{err}");
    }

    /// A value opened again after the reserve is read where the screen tells it — the card's bell and
    /// the detail pane's field — and not as a dotted path the pane never draws.
    #[test]
    fn a_reopened_value_is_read_off_the_bell_and_the_detail_pane() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: a
  - type: assert
    domain: task
    op: field
    with: { target: a, field: premise_change.reopened_values.0.axis, equals: Release }
  - type: assert
    domain: task
    op: field
    with: { target: a, field: premise_change.reopened_values.0.value, equals: v1 }
"#;
        let s = load(yaml);
        let steps = s.steps(Driver::Gui);
        let mut ins = Instructor::new();
        ins.render(&steps[0]).unwrap();
        for (step, named) in [(&steps[1], "is Release"), (&steps[2], "v1 as a value opened again")] {
            let line = ins.render(step).unwrap();
            assert!(line.contains("bell") && line.contains(named), "{line}");
            assert!(!line.contains("premise_change"), "{line}");
        }
        assert_eq!(reopened_value_part("premise_change.reopened_values.0.value"), Some("value"));
        assert_eq!(reopened_value_part("premise_change.reopened_values.x.value"), None);
        assert_eq!(reopened_value_part("premise_change.added_blockers.0"), None);
    }

    /// The quote a pane puts round a pasted path and a box does not. `fold` keeps letters and
    /// digits, so `'/` reaches the match as nothing at all — a needle every reading holds, which
    /// leaves the `present: false` half red on every screen there is. What carries a letter beside
    /// the mark is read as ever.
    #[test]
    fn an_expectation_the_fold_leaves_nothing_of_is_the_eyes() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: files
    op: reading
    with: { shows: "'/", present: false }
  - type: assert
    domain: files
    op: reading
    with: { shows: ".png" }
"#;
        let s = load(yaml);
        let ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        assert!(
            ins.expectation(&steps[0]).is_none(),
            "punctuation alone is not something a reading answers for"
        );
        assert_eq!(
            ins.expectation(&steps[1]),
            Some(Expectation { text: ".png".to_string(), present: true }),
            "an expectation with letters in it stays the shot's"
        );
    }

    /// The tick's band: each button is named by what pressing it leaves behind, the answer travels
    /// as a value, and every step of the road is closed by an eye — the band's offer is put in the
    /// interface's own words, and its absent half is an absence no reading settles.
    #[test]
    fn the_ticks_band_is_answered_by_what_each_press_leaves_and_read_by_an_eye() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: tick
    op: banner
    with: { present: true }
  - type: action
    domain: tick
    op: banner-answer
    with: { answer: later }
  - type: action
    domain: tick
    op: banner-answer
    with: { answer: start }
  - type: action
    domain: tick
    op: banner-answer
    with: { answer: never }
  - type: assert
    domain: tick
    op: banner
    with: { present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("standing across the app") && lines[0].contains("three buttons"), "got: {}", lines[0]);
        assert!(lines[1].contains("puts the question off"), "got: {}", lines[1]);
        assert!(lines[2].contains("answers yes") && lines[2].contains("registers the timer"), "got: {}", lines[2]);
        assert!(lines[3].contains("declines it for good"), "got: {}", lines[3]);
        assert!(lines[4].contains("no band") && lines[4].contains("anywhere on the screen"), "got: {}", lines[4]);
        for st in s.steps(Driver::Gui) {
            assert!(ins.expectation(st).is_none(), "the band's words are the interface's — an eye closes these");
        }
    }

    /// The row that holds the answer afterwards: moved by what the position does rather than by the
    /// word drawn on it, and read the same way — which of two drawn words is standing is nothing a
    /// reading settles, so the assert is left for an eye.
    #[test]
    fn the_ticks_settings_row_is_moved_and_read_by_its_position() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: tick
    op: setting
    with: { position: off }
  - type: action
    domain: tick
    op: set
    with: { position: on }
  - type: assert
    domain: tick
    op: setting
    with: { position: on }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("check off") && lines[0].contains("no registration"), "got: {}", lines[0]);
        assert!(lines[1].contains("turns the check on") && lines[1].contains("timer is registered"), "got: {}", lines[1]);
        assert!(lines[2].contains("check on") && lines[2].contains("registered timer"), "got: {}", lines[2]);
        for st in s.steps(Driver::Gui) {
            assert!(ins.expectation(st).is_none(), "the row's positions are words of the interface — an eye closes these");
        }
    }

    /// An answer or a position outside the ones the screen offers is a scenario bug, and it is met
    /// at render time rather than in front of a screen.
    #[test]
    fn an_unknown_tick_answer_or_position_is_refused() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: tick
    op: banner-answer
    with: { answer: maybe }
  - type: action
    domain: tick
    op: set
    with: { position: sideways }
  - type: assert
    domain: tick
    op: setting
    with: { position: sideways }
"#);
        let mut ins = Instructor::new();
        let err = ins.render(&s.steps(Driver::Gui)[0]).unwrap_err();
        assert!(err.contains("does not know the answer `maybe`"), "got: {err}");
        let err = ins.render(&s.steps(Driver::Gui)[1]).unwrap_err();
        assert!(err.contains("does not know the position `sideways`"), "got: {err}");
        let err = ins.render(&s.steps(Driver::Gui)[2]).unwrap_err();
        assert!(err.contains("does not know the position `sideways`"), "got: {err}");
    }

    /// The way out of a pane asks one question and only one, whatever its session is holding.
    /// What has to survive is that the step still says what the press costs — the
    /// terminal ends and the place does not come back — because an operator who was not told has no
    /// way to tell an app that lost a pane from one doing exactly as it said.
    #[test]
    fn the_way_out_of_a_pane_says_what_the_press_costs() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: workspace
    op: remove-pane
    with: { shows: SCENARIO the pane }
"#);
        let mut ins = Instructor::new();
        let line = ins.render(&s.steps(Driver::Gui)[0]).expect("the question renders");
        assert!(line.contains("SCENARIO the pane"), "got: {line}");
        assert!(line.contains("answer it yes"), "got: {line}");
        assert!(line.contains("the pane goes"), "got: {line}");
    }

    /// The way out of the app is two steps and the question stands between them, so each half has to
    /// hold on its own: the press says which door was taken and what came of it, and the answer says
    /// which of the two was pressed and what it left behind. The two ways of writing it wrong — a
    /// door nobody has and an answer nobody offers — are turned away rather than rendered into a line
    /// an operator could not act on.
    #[test]
    fn the_way_out_of_the_app_says_which_door_it_took_and_what_the_answer_left_behind() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: store
    op: quit
    with: { asks: true }
  - type: action
    domain: store
    op: quit
    with: { how: last-window, asks: true }
  - type: action
    domain: store
    op: quit
    with: { how: menu, asks: false }
  - type: action
    domain: store
    op: answer-quit
  - type: action
    domain: store
    op: answer-quit
    with: { answer: leave }
  - type: action
    domain: store
    op: answer-quit
    with: { answer: cancel }
  - type: action
    domain: store
    op: quit
    with: { how: sideways, asks: true }
  - type: action
    domain: store
    op: answer-quit
    with: { answer: think-about-it }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);

        // The doors are two, and said apart. Left out, it is the menu.
        let menu = ins.render(&steps[0]).expect("renders");
        assert!(menu.contains("from its own menu"), "got: {menu}");
        assert!(menu.contains("does not end"), "got: {menu}");
        let window = ins.render(&steps[1]).expect("renders");
        assert!(window.contains("close at the corner"), "got: {window}");

        // Nothing open to lose: the app goes on the gesture, and the run brings another up.
        let silent = ins.render(&steps[2]).expect("renders");
        assert!(silent.contains("Nothing is asked"), "got: {silent}");
        assert!(silent.contains("brings another up"), "got: {silent}");

        // The answer, whether it is said or left out. Both go, and neither names a task: what the
        // question stands in front of is the terminals, and what any of them was doing was never a
        // thing this box could say honestly.
        for (i, step) in steps.iter().enumerate().take(5).skip(3) {
            let line = ins.render(step).unwrap_or_else(|e| panic!("step {i}: {e}"));
            assert!(line.contains("names no task"), "step {i} got: {line}");
            assert!(line.contains("Answer it yes"), "step {i} got: {line}");
            assert!(line.contains("still held"), "step {i} got: {line}");
        }
        // The one answer the app survives says so, and says nothing about coming back.
        let stay = ins.render(&steps[5]).expect("renders");
        assert!(stay.contains("Amenbo is still running"), "got: {stay}");
        assert!(!stay.contains("brings Amenbo up again"), "got: {stay}");

        let err = ins.render(&steps[6]).unwrap_err();
        assert!(err.contains("does not know the way out `sideways`"), "got: {err}");
        let err = ins.render(&steps[7]).unwrap_err();
        assert!(err.contains("does not know the answer `think-about-it`"), "got: {err}");
    }

    /// The question about which folder a pane works in, on both of its halves. Neither is a reading:
    /// the question only comes up where a project binds more than one folder, and that is exactly the
    /// case where the column of folders down the side puts a heading over each of them — so the folder
    /// the step names is on the shot standing or gone. Left as a reading, the absent half would fail on
    /// every build and the standing half would pass on one that had stopped offering the folder. Both
    /// instructions therefore point at the box, and the absent one says the column is not it.
    #[test]
    fn the_question_about_where_a_pane_runs_is_read_by_an_eye_and_not_by_the_folder_it_names() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: workspace
    op: asking-folder
    with: { dir: orchard }
  - type: assert
    domain: workspace
    op: asking-folder
    with: { dir: orchard, present: false }
"#);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("standing where the pane would be"), "got: {}", lines[0]);
        assert!(lines[0].contains("not on the column of folders"), "got: {}", lines[0]);
        assert!(lines[1].contains("nowhere on this screen"), "got: {}", lines[1]);
        assert!(lines[1].contains("it is not the question"), "got: {}", lines[1]);
        for (i, step) in steps.iter().enumerate() {
            assert!(
                ins.expectation(step).is_none(),
                "step {i}: the folder is on the column either way — an eye closes this"
            );
        }
    }

    /// The press through a hit: the move names the word asked for and the record pressed, and what the
    /// reading after it is sent looking for is the phrase, never the title. The title stands on the hit
    /// row too, so an expectation derived from it would be satisfied by the screen the press was made
    /// from — which is the failure this road exists to catch.
    #[test]
    fn an_opened_assert_expects_the_phrase_and_not_the_title() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: Retire the nightly reconciliation job }
    as: nightly
  - type: action
    domain: task
    op: open-hit
    with: { words: reconciliation, target: nightly }
  - type: assert
    domain: task
    op: opened
    with: { target: nightly, shows: Closed by hand every Sunday }
  - type: assert
    domain: task
    op: opened
    with: { target: nightly, shows: Untouched since the migration, present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[1].contains("\"reconciliation\"")
                && lines[1].contains("\"Retire the nightly reconciliation job\""),
            "got: {}",
            lines[1]
        );
        assert!(lines[2].contains("standing open"), "got: {}", lines[2]);
        assert!(lines[3].contains("is not"), "got: {}", lines[3]);

        assert_eq!(
            ins.expectation(&steps[2]).expect("an opened assert is OCR-judged"),
            Expectation { text: "Closed by hand every Sunday".to_string(), present: true }
        );
        assert_eq!(
            ins.expectation(&steps[3]).expect("and so is its absent half"),
            Expectation { text: "Untouched since the migration".to_string(), present: false }
        );
    }

    /// The image a project shows for itself, given and taken away on the same face. Both moves end at
    /// the button the form is written with, since the picker and the button beside it change what is
    /// drawn and nothing else — a line that stopped at the choosing would have the road reading a
    /// screen that had moved on from a store that had not. The two readings are told apart by what an
    /// eye should find, never by an absence: with no image the square holds the project's colour with
    /// the first letter of its name on it, and both are pictures, so neither is a reading.
    #[test]
    fn an_image_a_project_shows_for_itself_is_given_read_and_taken_away() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
    as: greenhouse
steps_gui:
  - type: assert
    domain: project
    op: icon
    with: { target: greenhouse, present: false }
  - type: action
    domain: project
    op: set-icon
    with: { target: greenhouse, file: scenario-icon.png }
  - type: assert
    domain: project
    op: icon
    with: { target: greenhouse, present: true }
  - type: action
    domain: project
    op: clear-icon
    with: { target: greenhouse }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[0].contains("first letter of its name") && lines[0].contains("Greenhouse"),
            "the fallback is named rather than an absence looked for: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("scenario-icon.png") && lines[1].contains("save the form"),
            "the file is named and the form is written: {}",
            lines[1]
        );
        assert!(lines[2].contains("draw the image registered for it"), "got: {}", lines[2]);
        assert!(
            lines[3].contains("takes its image away") && lines[3].contains("save the form"),
            "clearing waits for the same button: {}",
            lines[3]
        );

        for (i, st) in s.steps(Driver::Gui).iter().enumerate() {
            assert!(ins.expectation(st).is_none(), "step {i} reads a picture, which no reading settles");
        }
    }

    /// The other surface that draws the same image: the tab a project carries down the edge of the
    /// workspace. Both lines name what an eye should find — the image, or the colour with the
    /// first letter of the name on it — and neither is settled by a reading, a tab holding a
    /// picture whichever of the two it is. Nothing presses the tab either: what the road is asking is
    /// that every tab is drawn from the one picture the face is handed, and going to the project
    /// first would have moved the whole face onto the one tab being read.
    #[test]
    fn a_projects_tab_is_read_for_the_image_it_carries_without_being_pressed() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
    as: greenhouse
steps_gui:
  - type: assert
    domain: workspace
    op: tab-icon
    with: { project: Greenhouse, present: true }
  - type: assert
    domain: workspace
    op: tab-icon
    with: { project: Greenhouse, present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[0].contains("Greenhouse") && lines[0].contains("image registered for it"),
            "the tab is named by the project that carries it: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("first letter of its name"),
            "the fallback is named rather than an absence looked for: {}",
            lines[1]
        );
        for line in &lines {
            assert!(!line.contains("press"), "the tab is read where it stands: {line}");
        }

        for (i, st) in s.steps(Driver::Gui).iter().enumerate() {
            assert!(ins.expectation(st).is_none(), "step {i} reads a picture, which no reading settles");
        }
    }

    /// The two faces a store writes as, each given an image and one of them cleared again. No line
    /// waits for a button: this row writes the store as the picker closes, so a step that asked for a
    /// save would be asking for a press the screen has none of. The readings are told apart by what an
    /// eye should find, never by an absence — a face with no image of its own is drawn as a pattern,
    /// and both are pictures, so neither is a reading.
    #[test]
    fn a_face_is_given_to_each_facet_read_back_and_cleared() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: store
    op: avatar
    with: { facet: human, present: false }
  - type: action
    domain: store
    op: set-avatar
    with: { facet: human, file: scenario-avatar.png }
  - type: assert
    domain: store
    op: avatar
    with: { facet: ai, present: false }
  - type: action
    domain: store
    op: open-settings
  - type: assert
    domain: store
    op: avatar
    with: { facet: ai, present: true }
  - type: action
    domain: store
    op: clear-avatar
    with: { facet: human }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[0].contains("the slot for the human face") && lines[0].contains("pattern"),
            "the pattern is named rather than an absence looked for: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("scenario-avatar.png") && !lines[1].contains("save"),
            "the file is named and nothing is saved: {}",
            lines[1]
        );
        assert!(lines[2].contains("the slot for the AI face"), "the neighbour is named as itself: {}", lines[2]);
        assert!(lines[3].contains("Amenbo's own settings"), "the way back on is its own step: {}", lines[3]);
        assert!(lines[4].contains("draws the image registered for it"), "got: {}", lines[4]);
        assert!(
            lines[5].contains("the slot for the human face") && lines[5].contains("puts back the pattern"),
            "clearing names the button by what it does: {}",
            lines[5]
        );

        for (i, st) in s.steps(Driver::Gui).iter().enumerate() {
            assert!(ins.expectation(st).is_none(), "step {i} reads a picture, which no reading settles");
        }
    }

    /// What a hit row draws, which is the half only a screen has: which of the four places it calls
    /// itself, and the run of characters marked inside its excerpt. Both ride the same step as the
    /// reading that finds the row, so the line an eye closes says everything it is being asked at once.
    #[test]
    fn a_hit_row_is_read_for_the_place_it_names_and_the_run_it_marks() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: assert
    domain: task
    op: found
    with: { words: sweep, target: seed, face: comment, landed_on: task-comment, marked: sweep }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        ins.render(&steps[0]).unwrap();
        let line = ins.render(&steps[1]).unwrap();
        assert!(line.contains("on its comment"), "got: {line}");
        assert!(line.contains("calls the place a comment on a task"), "got: {line}");
        assert!(line.ends_with("with \"sweep\" marked inside its excerpt."), "got: {line}");
    }

    /// The control a reader can see, reach and not use. The line has to stand the screen up as well as
    /// read it — the box is shut by the side being unchosen, and the step before this one on a real road
    /// has chosen one — and it has to name what is standing in the box, since shut and empty look alike
    /// until those words are read. It is closed by an eye: neither half leaves anything on a shot that a
    /// reading could match without being held to one language.
    #[test]
    fn the_narrowing_box_is_read_for_refusing_the_hand_while_no_side_is_chosen() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: task
    op: narrowing-shut
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let step = &s.steps(Driver::Gui)[0];
        let line = ins.render(step).unwrap();
        assert!(line.contains("leave the side unchosen"), "got: {line}");
        assert!(line.contains("cannot be typed into"), "got: {line}");
        assert!(line.contains("choose a side first"), "got: {line}");
        assert!(ins.expectation(step).is_none(), "the shut box is closed by an eye, not by a reading");
    }

    /// The other narrowing that board has. A press is named by the pair the CLI writes, since the chips
    /// carrying it are in the reader's own language, and it says the values already chosen stay chosen —
    /// an axis takes a set, so a line a reader could satisfy by clearing its neighbours would be walking
    /// a different road. What the fold leaves is read by an eye on both of its halves.
    #[test]
    fn the_values_are_opened_pressed_by_the_pair_the_cli_writes_and_folded_away() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: open-filters
  - type: action
    domain: task
    op: choose-filter
    with: { axis: status, value: in_progress }
  - type: action
    domain: task
    op: close-filters
  - type: assert
    domain: task
    op: filters-folded
    with: { axes: 2 }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("how many axes are narrowing"), "got: {}", lines[0]);
        assert!(lines[1].contains("`status:in_progress`"), "got: {}", lines[1]);
        assert!(lines[1].contains("already chosen on that axis chosen"), "got: {}", lines[1]);
        assert!(lines[2].contains("room they were taking"), "got: {}", lines[2]);
        assert!(lines[3].contains("says 2 axes are narrowing"), "got: {}", lines[3]);
        assert!(
            ins.expectation(&steps[3]).is_none(),
            "an absence and a bare number are closed by an eye, not by a reading"
        );
    }

    /// The same panel on the other tab. What is asked of it is that the road says which of the two the
    /// operator is standing on: the board's line and this one describe the same act, so a line that did
    /// not name its screen could be walked on either tab and would prove neither.
    #[test]
    fn the_decisions_tab_has_the_same_values_and_says_it_is_the_decisions_tab() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: decision
    op: open-filters
  - type: action
    domain: decision
    op: choose-filter
    with: { axis: dim:theme, value: main }
  - type: action
    domain: decision
    op: close-filters
  - type: assert
    domain: decision
    op: filters-folded
    with: { axes: 1 }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("On the decisions tab"), "got: {}", lines[0]);
        assert!(lines[0].contains("how many axes are narrowing"), "got: {}", lines[0]);
        // The pair as the grammar writes it: a classification axis is a `dim:` key and takes `=`,
        // where the two builtin keys take a colon. A chip pressed off the wrong spelling is a chip
        // an operator has to guess at.
        assert!(lines[1].contains("`dim:theme=main`"), "got: {}", lines[1]);
        assert!(lines[2].contains("the decisions have back the room"), "got: {}", lines[2]);
        assert!(lines[3].contains("says 1 axes are narrowing"), "got: {}", lines[3]);
        assert!(
            ins.expectation(&steps[3]).is_none(),
            "an absence and a bare number are closed by an eye, not by a reading"
        );
    }

    /// The row the narrowing left. It is read off the shot by the decision's own title, both ways round:
    /// a row that should have gone and one that should have stayed are the same screen until the title
    /// is looked for, and the line names no narrowing of its own because the press before it did that.
    #[test]
    fn a_decision_row_is_read_against_the_list_the_narrowing_left() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: decision
    op: create
    with: { title: SCENARIO — the retention window }
    as: retention
steps_gui:
  - type: action
    domain: decision
    op: choose-filter
    with: { axis: status, value: decided }
  - type: assert
    domain: decision
    op: narrowed
    with: { target: retention, present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let line = ins.render(&steps[1]).unwrap();
        assert!(line.contains("the list the narrowing left"), "got: {line}");
        assert!(line.contains("not among"), "got: {line}");
        assert!(!line.contains("search"), "got: {line}");
        let e = ins.expectation(&steps[1]).expect("a row that went is read off the shot");
        assert_eq!(
            e,
            Expectation { text: "SCENARIO — the retention window".into(), present: false }
        );
    }

    /// What a decision's pane offers, read as a button being there and as one not being there. Both
    /// halves are rendered because the absent one is the half the two stages are told apart by: a
    /// build drawing every door at both stages would pass a road that only pressed them.
    #[test]
    fn a_door_a_decision_keeps_is_read_both_ways() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: decision
    op: create
    with: { title: SCENARIO — the retention window }
    as: retention
steps_gui:
  - type: assert
    domain: decision
    op: offers
    with: { target: retention, control: finish-writing, present: true }
  - type: assert
    domain: decision
    op: offers
    with: { target: retention, control: reopen, present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);

        let there = ins.render(&steps[0]).unwrap();
        assert!(there.contains("SCENARIO — the retention window"), "got: {there}");
        assert!(there.contains("ends the decision's writing is there to press"), "got: {there}");

        let gone = ins.render(&steps[1]).unwrap();
        assert!(gone.contains("no button offers to put it back to being written"), "got: {gone}");

        // An eye, like every other reading of what a pane offers: a button that is not drawn leaves
        // no words on the shot for a reading to match.
        assert!(ins.expectation(&steps[0]).is_none(), "a control is read by an eye");
    }

    /// A control the pane keeps none of is refused at the step rather than turned into a line nobody
    /// can walk.
    #[test]
    fn a_door_a_decision_has_no_such_thing_as_is_refused() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: decision
    op: create
    with: { title: SCENARIO — the retention window }
    as: retention
steps_gui:
  - type: assert
    domain: decision
    op: offers
    with: { target: retention, control: supersede, present: true }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let e = ins.render(&steps[0]).expect_err("no such control");
        assert!(e.contains("finish-writing / reject / reopen"), "got: {e}");
    }

    /// The card the narrowing left, read the same way whichever narrowing left it — the line names none,
    /// because the move in front of it is what did the narrowing and saying it twice is what would let
    /// the two disagree.
    #[test]
    fn a_card_is_read_against_the_board_the_narrowing_left() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: SCENARIO — still to be taken }
    as: waiting
steps_gui:
  - type: action
    domain: task
    op: choose-filter
    with: { axis: assignee, value: me-ai }
  - type: assert
    domain: task
    op: narrowed
    with: { target: waiting, present: false }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        let steps = s.steps(Driver::Gui);
        let line = ins.render(&steps[1]).unwrap();
        assert!(line.contains("the board the narrowing left"), "got: {line}");
        assert!(!line.contains("search"), "got: {line}");
        let e = ins.expectation(&steps[1]).expect("a card that went is read off the shot");
        assert_eq!(e, Expectation { text: "SCENARIO — still to be taken".into(), present: false });
    }

    #[test]
    fn a_place_outside_the_four_a_hit_can_be_on_is_refused() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: assert
    domain: task
    op: found
    with: { words: sweep, target: seed, landed_on: project }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        ins.render(&steps[0]).unwrap();
        let err = ins.render(&steps[1]).expect_err("a place off the list has no instruction");
        assert!(err.contains("project"), "got: {err}");
    }

    /// Hanging a file on a record and on a remark on one. Both lines say where on screen the file goes,
    /// because that is the whole of what separates them — and the remark is named by what it says,
    /// since a timeline offers nothing else to pick one out by.
    #[test]
    fn a_file_is_hung_where_the_screen_keeps_the_way_in_for_it() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: comment
    with: { target: seed, text: the sweep runs nightly }
    as: remark
  - type: action
    domain: task
    op: attach
    with: { target: seed, file: throughput.log }
  - type: action
    domain: comment
    op: attach
    with: { target: remark, file: handover.log }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        for step in &steps[..2] {
            ins.render(step).unwrap();
        }
        let on_record = ins.render(&steps[2]).unwrap();
        assert!(on_record.contains("the task \"SEED\""), "got: {on_record}");
        assert!(on_record.contains("attachments section on its pane"), "got: {on_record}");
        let on_remark = ins.render(&steps[3]).unwrap();
        assert!(on_remark.contains("the comment \"the sweep runs nightly\""), "got: {on_remark}");
        assert!(on_remark.contains("under the remark itself"), "got: {on_remark}");
    }

    /// What a preview is read for has to be in the file before the file is hung, and the file is the
    /// operator's to bring — so the line asks for it, and the reading asks for it back.
    #[test]
    fn what_the_preview_will_be_read_for_is_asked_for_at_the_attach() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: attach
    with: { target: seed, file: run.log, written: line one }
  - type: assert
    domain: attachment
    op: preview
    with: { target: seed, file: run.log, shows: line one }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        ins.render(&steps[0]).unwrap();
        let hung = ins.render(&steps[1]).unwrap();
        assert!(hung.contains("Write the line \"line one\" in that file first"), "got: {hung}");
        let read = ins.render(&steps[2]).unwrap();
        assert!(read.contains("the attachment \"run.log\""), "got: {read}");
        assert!(read.contains("the preview drawn under that row shows \"line one\""), "got: {read}");
        // And it is read off the shot, which is what makes the line worth a screenshot at all.
        let expectation = ins.expectation(&steps[2]).expect("a reading");
        assert_eq!(expectation.text, "line one");
        assert!(expectation.present);
    }

    /// A link named where a file belongs. The screen's two ways in both take bytes off a disk, so there
    /// is nothing to instruct — and an operator handed a line about a URL would go looking for a face
    /// the app does not have.
    #[test]
    fn a_link_has_no_way_in_on_the_screen_and_is_refused() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: task
    op: attach
    with: { target: seed, url: "https://example.com/spec" }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        ins.render(&steps[0]).unwrap();
        let err = ins.render(&steps[1]).expect_err("a link is not something this screen hangs");
        assert!(err.contains("url") && err.contains("picker"), "got: {err}");
    }

    /// Where the screen has a form for what the CLI does with a command, the road takes the domain's
    /// own op and the harness renders it as that form. Nothing is invented for the screen here — what
    /// a screen road needs of its own is a card to open, never a project to raise.
    #[test]
    fn the_screen_renders_a_domain_op_as_the_form_it_is_carried_out_on() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: project
    op: create
    with: { name: Seedbed }
  - type: action
    domain: folder
    op: bind
    with: { dir: greenhouse }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("\"Seedbed\"") && lines[0].contains("raises a project"), "got: {}", lines[0]);
        assert!(lines[1].contains("\"greenhouse\"") && lines[1].contains("folder picker"), "got: {}", lines[1]);
    }

    /// The first loop: what OCR is sent looking for is the command the handed-over request tells
    /// the reader's AI to run — a command, so the reading does not turn on the app's language.
    /// The order the same screen puts its moves in is not something a reading settles, so that step
    /// is a `Review` and its instruction is what an eye closes it by.
    #[test]
    fn a_first_loop_assert_expects_the_command_its_request_names() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: folder
    op: first-loop
    with: { hands_over: agent --json }
  - type: assert
    domain: folder
    op: first-loop-order
    with: { order: "the first loop, then the other moves, then the way on to the board" }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("\"agent --json\"") && lines[0].contains("linked folder"), "got: {}", lines[0]);
        assert!(lines[1].contains("then the way on to the board"), "got: {}", lines[1]);

        let exp = ins.expectation(&s.steps(Driver::Gui)[0]).expect("the request's command is OCR-judged");
        assert_eq!(exp, Expectation { text: "agent --json".to_string(), present: true });
        assert!(ins.expectation(&s.steps(Driver::Gui)[1]).is_none(), "an order is not something a reading settles");
    }

    /// A title carrying an em dash is what the scenarios are actually written with, and Vision hands
    /// it back as a hyphen. Judged verbatim, such a title can never match however plainly it is on
    /// screen — so the reading and the expectation meet folded.
    #[test]
    fn a_reading_meets_its_expectation_through_the_words_alone() {
        assert_eq!(fold("SCENARIO SEED — handed to me-ai"), "scenario seed handed to me ai");
        assert!(fold("… SCENARIO SEED - handed to me-ai\nAMB-T-1 …")
            .contains(&fold("SCENARIO SEED — handed to me-ai")));
        // The reading Vision hands back for that same card on a Japanese screen: the em dash as a long
        // vowel mark, which is a letter to Unicode and would otherwise be the one glyph left standing.
        assert!(fold("… SCENARIO SEED ー handed to me-ai\nAMB-T-9 …")
            .contains(&fold("SCENARIO SEED — handed to me-ai")));
        // And a word that carries the mark as itself still meets the title it was written into.
        assert!(fold("メニューバーの表示").contains(&fold("メニューバー")));
        // A card that wrapped mid-title reads as two lines, and folds back to the one it was written as.
        assert!(fold("SCENARIO SEED — handed to\nme-ai").contains(&fold("handed to me-ai")));
        // Japanese is words too, so a screen in Japanese is judged by the same rule.
        assert_eq!(fold("入れたあとに設定するもの: Channel webhook (必須)"), "入れたあとに設定するもの channel webhook 必須");
        // What is not there is still not there.
        assert!(!fold("some other card").contains(&fold("SEED")));
    }

    /// The ways in: the judged one is judged by what must **not** be read back — a command is the
    /// same words in any language, so a screen carrying one is the failure. The project the card
    /// asks for is a name the side of every screen carries too, so that one is left for an eye.
    ///
    /// Between the two asserts sit the moves that get from the first screen to the second, written
    /// as steps of their own: each is an instruction to carry out, and the shot each leaves behind
    /// is the screen it arrived at.
    #[test]
    fn a_ways_in_assert_expects_the_command_to_be_absent() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: folder
    op: ways-in
    with: { absent: "bind --project" }
  - type: action
    domain: folder
    op: open-existing-card
  - type: action
    domain: folder
    op: choose-project
    with: { project: Greenhouse }
  - type: assert
    domain: folder
    op: open-existing
    with: { project: Greenhouse }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("\"bind --project\"") && lines[0].contains("two ways in"), "got: {}", lines[0]);
        assert!(lines[1].contains("Open the card") && lines[1].contains("already holds"), "got: {}", lines[1]);
        assert!(lines[2].contains("\"Greenhouse\"") && lines[2].contains("choose"), "got: {}", lines[2]);
        assert!(lines[3].contains("\"Greenhouse\"") && lines[3].contains("which project"), "got: {}", lines[3]);

        let exp = ins.expectation(&s.steps(Driver::Gui)[0]).expect("the command is what must not be read back");
        assert_eq!(exp, Expectation { text: "bind --project".to_string(), present: false });
        assert!(ins.expectation(&s.steps(Driver::Gui)[3]).is_none(), "a name the whole window carries is not a reading");
    }

    /// The board's own warning is read the same way round, and the words it names buy two readings for
    /// one: they are what both of the notices it stands ahead of hand over, so a shot they are missing
    /// from says neither of those is up in its place.
    #[test]
    fn a_none_linked_assert_expects_the_other_notices_command_to_be_absent() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: folder
    op: none-linked
    with: { absent: "agent --json" }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let line = ins.render(&s.steps(Driver::Gui)[0]).unwrap();
        assert!(line.contains("\"agent --json\"") && line.contains("no folder linked"), "got: {line}");

        let exp = ins.expectation(&s.steps(Driver::Gui)[0]).expect("the command is what must not be read back");
        assert_eq!(exp, Expectation { text: "agent --json".to_string(), present: false });
    }

    /// Starting a folder's AI on Amenbo, as the screen walks it: the report standing on the board, and
    /// the button that takes a copy of the text. The file it names is the reading — it appears nowhere
    /// else on that board — so a shot taken where the report is not standing is a red and not a shot of
    /// the same words somewhere else.
    #[test]
    fn the_screen_road_that_starts_a_folders_ai_reads_the_file_the_text_goes_into() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json }
  - type: action
    domain: repo
    op: ai-launch-copy
    with: { tool: claude-code }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("\".claude/settings.json\"") && lines[0].contains("report"), "got: {}", lines[0]);
        assert!(lines[1].contains("\"claude-code\"") && lines[1].contains("takes the text"), "got: {}", lines[1]);

        let notice = ins.expectation(&s.steps(Driver::Gui)[0]).expect("the file is what only the report names");
        assert_eq!(notice, Expectation { text: ".claude/settings.json".to_string(), present: true });
        // The tool's name is written the catalog's way and drawn the reader's way; the fold is what
        // leaves those the same words.
        assert!(fold("This folder looks like Claude Code's.").contains(&fold("claude-code")));
    }

    /// The other way in, read off the screen that lists the apps: the folder an app's entry names is the
    /// reading, and the two rows either side of it are the two roads. A row read with no folder named is
    /// a `Review` — the words that say whether an app is set up are the interface's own, and so is the
    /// label on the button that says which road it offers.
    #[test]
    fn the_folder_an_apps_entry_names_is_what_the_mcp_row_is_read_by() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: repo
    op: mcp-open
  - type: assert
    domain: repo
    op: mcp-app
    with: { app: claude-code, set: true, dir: /Users/reader/greenhouse }
  - type: assert
    domain: repo
    op: mcp-app
    with: { app: claude-desktop, set: false }
  - type: assert
    domain: repo
    op: mcp-road
    with: { app: claude-desktop, road: file }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let steps = s.steps(Driver::Gui);
        let lines: Vec<String> = steps.iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("where an AI is connected"), "got: {}", lines[0]);
        assert!(
            lines[1].contains("\"/Users/reader/greenhouse\"") && lines[1].contains("already set up"),
            "got: {}",
            lines[1]
        );
        assert!(lines[2].contains("not set up") && lines[2].contains("no folder"), "got: {}", lines[2]);
        assert!(lines[3].contains("file") && lines[3].contains("no request"), "got: {}", lines[3]);

        let folder = ins.expectation(&steps[1]).expect("the folder is what only this row draws");
        assert_eq!(folder, Expectation { text: "/Users/reader/greenhouse".to_string(), present: true });
        // The row with no folder to read, and the road beside it: both are the interface's own words.
        assert!(ins.expectation(&steps[2]).is_none(), "a row with no folder named is an eye's to close");
        assert!(ins.expectation(&steps[3]).is_none(), "a button's label is an eye's to close");
    }

    /// A road Amenbo has no such thing as is refused where it is written, not met halfway through a run.
    #[test]
    fn an_mcp_road_the_screen_does_not_offer_is_refused() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: mcp-road
    with: { app: claude-desktop, road: whistle }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let err = ins.render(&s.steps(Driver::Gui)[0]).expect_err("no such road");
        assert!(err.contains("whistle"), "got: {err}");
    }

    /// The same road in a folder that names no tool: the pick is what carries the screen from one
    /// tool's text to another's, and the two readings on either side of it are the two files. A picker
    /// that moved its own label and left the text alone leaves both shots reading the first file, which
    /// is the red this pair is written to catch.
    #[test]
    fn picking_a_tool_moves_the_reading_to_that_tools_own_file() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json }
  - type: action
    domain: repo
    op: ai-launch-pick
    with: { tool: gemini-cli }
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: gemini-cli, paste_into: .gemini/settings.json }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[1].contains("\"gemini-cli\"") && lines[1].contains("choose"), "got: {}", lines[1]);

        let before = ins.expectation(&s.steps(Driver::Gui)[0]).expect("the file is the reading");
        let after = ins.expectation(&s.steps(Driver::Gui)[2]).expect("the file is the reading");
        assert_eq!(before, Expectation { text: ".claude/settings.json".to_string(), present: true });
        assert_eq!(after, Expectation { text: ".gemini/settings.json".to_string(), present: true });
    }

    /// The report a project keeps standing: one text, and the folders it is still waiting on listed under
    /// it. The folder names are the readings — they are the reader's own words, and the board names no
    /// folder anywhere else — so a report that had shrunk to one folder leaves the second shot red.
    /// A road that points at what the premise stood up reads by the card's own title. The world is
    /// the driver's to stand up and never an instruction — but the operator is sent to a card, and
    /// a binding is a name only the file uses.
    #[test]
    fn a_road_reads_what_the_premise_stood_up_by_its_title() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
    as: greenhouse
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
steps_gui:
  - type: action
    domain: task
    op: assign
    with: { target: seed, assignee: me-ai }
  - type: assert
    domain: task
    op: listed
    with: { filter: "status:todo", target: seed, present: true }
"#;
        let s = load(yaml);
        let lines = instructions(&s).expect("the road renders");
        assert_eq!(lines.len(), s.steps(Driver::Gui).len(), "the premise is no instruction of its own");
        assert!(lines[0].contains("\"SEED\""), "got: {}", lines[0]);

        // And the same name is what the shot is read for — a run judged against `<seed>` would fail
        // every time, on a screen that was right.
        let mut ins = Instructor::new();
        ins.learn(&s.given);
        assert_eq!(
            ins.expectation(&s.steps(Driver::Gui)[1]),
            Some(Expectation { text: "SEED".to_string(), present: true })
        );
    }

    #[test]
    fn the_standing_report_reads_each_folder_the_one_text_is_waiting_on() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json }
  - type: assert
    domain: repo
    op: ai-launch-folder
    with: { tool: claude-code, dir: frontend }
  - type: assert
    domain: repo
    op: ai-launch-folder
    with: { tool: claude-code, dir: worker }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[1].contains("\"frontend\"") && lines[1].contains("standing once"), "got: {}", lines[1]);
        assert!(lines[2].contains("\"worker\""), "got: {}", lines[2]);

        let first = ins.expectation(&s.steps(Driver::Gui)[1]).expect("the folder's own name is the reading");
        let second = ins.expectation(&s.steps(Driver::Gui)[2]).expect("the folder's own name is the reading");
        assert_eq!(first, Expectation { text: "frontend".to_string(), present: true });
        assert_eq!(second, Expectation { text: "worker".to_string(), present: true });
        // The list carries whole paths and the scenario names the folder alone; the fold leaves the one
        // inside the other.
        assert!(fold("/Users/reader/work/frontend").contains(&fold("frontend")));
    }

    /// The same folder read where it is listed whatever the board is carrying. Here the name settles
    /// nothing — the project's own settings list it a second time, among the folders bound to it — so
    /// the step is an eye's, and the instruction has to say which of the two lists is meant.
    #[test]
    fn the_settings_inventory_names_which_list_the_folder_is_read_in() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-waiting
    with: { dir: frontend }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let line = ins.render(&s.steps(Driver::Gui)[0]).unwrap();
        assert!(line.contains("\"frontend\"") && line.contains("not the one of folders bound"), "got: {line}");
        assert!(
            ins.expectation(&s.steps(Driver::Gui)[0]).is_none(),
            "a name the same screen carries twice is not a reading"
        );
    }

    /// Putting the report aside and finding it again: the two readings are the same file, read one way
    /// and then the other, with the walk off the board and back onto it between them. What they have to tell apart is
    /// the button that answers nothing from the one beside it that answers for good — so the instruction
    /// for the press names what it does rather than what it says, and the last read is the whole claim.
    #[test]
    fn closing_the_report_reads_the_board_without_it_then_the_board_with_it_again() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json }
  - type: action
    domain: repo
    op: ai-launch-close
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json, present: false }
  - type: action
    domain: project
    op: open-settings
    with: { project: Greenhouse }
  - type: action
    domain: project
    op: open
    with: { project: Greenhouse }
  - type: assert
    domain: repo
    op: ai-launch-notice
    with: { tool: claude-code, paste_into: .claude/settings.json }
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[1].contains("answers nothing"), "got: {}", lines[1]);
        assert!(lines[2].contains("nowhere on the screen"), "got: {}", lines[2]);
        assert!(lines[4].contains("\"Greenhouse\"") && lines[4].contains("again"), "got: {}", lines[4]);

        let gone = ins.expectation(&s.steps(Driver::Gui)[2]).expect("the file is the reading either way");
        assert_eq!(gone, Expectation { text: ".claude/settings.json".to_string(), present: false });
        let back = ins.expectation(&s.steps(Driver::Gui)[5]).expect("and it is the reading on the way back");
        assert_eq!(back, Expectation { text: ".claude/settings.json".to_string(), present: true });
    }

    /// The way back out of a refusal, read where the record is kept: the no standing, the press, and the
    /// project back to never having been answered for. Neither read is a reading — all three answers are
    /// words of the interface — so what the pair has to carry is the difference between them in the
    /// instruction, which is what an eye closes them on.
    #[test]
    fn clearing_the_answer_reads_the_refusal_then_a_project_never_answered_for() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: repo
    op: ai-launch-answer
    with: { answer: "no" }
  - type: action
    domain: repo
    op: ai-launch-consent-clear
  - type: assert
    domain: repo
    op: ai-launch-answer
    with: { answer: unanswered }
  - type: assert
    domain: repo
    op: ai-launch-consent-clear-shut
"#;
        let s = load(yaml);
        let mut ins = Instructor::new();
        let lines: Vec<String> = s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(lines[0].contains("answered no") && lines[0].contains("only way back"), "got: {}", lines[0]);
        assert!(lines[1].contains("clears its answer"), "got: {}", lines[1]);
        assert!(lines[2].contains("not been answered for") && lines[2].contains("nothing left to clear"), "got: {}", lines[2]);
        // And the button, sent to the eye as something drawn rather than something wired: the line names
        // the fade and the pointer, and says out loud that a press going nowhere is not what closes it.
        assert!(lines[3].contains("faded") && lines[3].contains("cursor"), "got: {}", lines[3]);
        assert!(lines[3].contains("does nothing when pressed is not the reading"), "got: {}", lines[3]);
        assert!(
            s.steps(Driver::Gui).iter().all(|st| ins.expectation(st).is_none()),
            "an answer drawn in the interface's own words is not a reading, and neither is paint"
        );
    }

    /// The two claims a road makes about a smart view, and the one of them a reading cannot close. The
    /// row is read before anything is opened and the listing after, so what proves the pair is that the
    /// badge goes to an eye — it is a bare number in a sidebar full of bare numbers, told apart from
    /// them by a colour — while the rows under it are read off the shot like any other listing.
    #[test]
    fn the_badge_on_a_view_is_an_eyes_and_the_rows_under_it_are_read() {
        let warns = Step::Assert {
            domain: Domain::Task,
            op: "view-warns".to_string(),
            with: [
                ("view".to_string(), serde_yaml::Value::from("due")),
                ("step".to_string(), serde_yaml::Value::from("stop")),
                ("count".to_string(), serde_yaml::Value::from(3)),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        let said = Instructor::new().render(&warns).unwrap();
        assert!(said.contains("nothing opened"), "the row is read before the press: {said}");
        assert!(said.contains("red"), "and the eye is told which colour to find: {said}");
        assert!(
            Instructor::new().expectation(&warns).is_none(),
            "a bare number told apart by its colour is a Review",
        );

        let lists = Step::Assert {
            domain: Domain::Task,
            op: "view-lists".to_string(),
            with: [
                ("target".to_string(), serde_yaml::Value::from("t")),
                ("view".to_string(), serde_yaml::Value::from("due")),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        assert!(
            Instructor::new().expectation(&lists).is_some(),
            "a title standing in a listing is read off the shot",
        );
    }

    /// A step with nothing on the step it names says so as an absence, and the line has to carry the
    /// reason: a badge that is simply not drawn and a badge an eye skipped over look alike on a shot.
    #[test]
    fn a_step_with_nothing_on_it_asks_for_no_badge_at_all() {
        let step = Step::Assert {
            domain: Domain::Task,
            op: "view-warns".to_string(),
            with: [
                ("view".to_string(), serde_yaml::Value::from("due")),
                ("step".to_string(), serde_yaml::Value::from("heed")),
                ("count".to_string(), serde_yaml::Value::from(0)),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("no badge"), "got: {said}");
        assert!(said.contains("nothing stands on that step"), "and why there is none: {said}");
    }

    /// A view the sidebar does not draw, and a step the ladder does not have, are refused where they
    /// are written rather than carried to a screen as an instruction nobody can act on.
    #[test]
    fn a_view_or_a_step_the_screen_has_no_such_thing_of_is_refused() {
        let open = Step::Action {
            domain: Domain::Task,
            op: "open-view".to_string(),
            with: [("view".to_string(), serde_yaml::Value::from("overdue"))].into_iter().collect(),
            bind: None,
            window: None,
        };
        let err = Instructor::new().render(&open).unwrap_err();
        assert!(err.contains("overdue"), "got: {err}");

        let warns = Step::Assert {
            domain: Domain::Task,
            op: "view-warns".to_string(),
            with: [
                ("view".to_string(), serde_yaml::Value::from("due")),
                ("step".to_string(), serde_yaml::Value::from("plain")),
                ("count".to_string(), serde_yaml::Value::from(1)),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        let err = Instructor::new().render(&warns).unwrap_err();
        assert!(err.contains("plain"), "got: {err}");
    }

    /// A count written as words rather than as a number is refused here, not compared at the far end of
    /// a run. YAML types an unquoted scalar by its shape, so a quoted one arrives as a string — and a
    /// string is what the badge can never be.
    #[test]
    fn a_count_that_is_not_a_number_is_refused() {
        let step = Step::Assert {
            domain: Domain::Task,
            op: "view-warns".to_string(),
            with: [
                ("view".to_string(), serde_yaml::Value::from("due")),
                ("step".to_string(), serde_yaml::Value::from("stop")),
                ("count".to_string(), serde_yaml::Value::from("three")),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        let err = Instructor::new().render(&step).unwrap_err();
        assert!(err.contains("count"), "got: {err}");
    }

    /// An answer the record cannot hold is refused where it is written, the same way a consent answered
    /// with neither yes nor no is.
    #[test]
    fn an_answer_the_record_does_not_hold_is_refused() {
        let step = Step::Assert {
            domain: Domain::Repo,
            op: "ai-launch-answer".to_string(),
            with: [("answer".to_string(), serde_yaml::Value::from("maybe"))].into_iter().collect(),
            window: None,
        };
        let err = Instructor::new().render(&step).unwrap_err();
        assert!(err.contains("maybe"), "got: {err}");
    }

    /// An answer the road does not have is refused where it is written, not carried to a screen as an
    /// instruction nobody can act on — the same way an unmapped op is. A yes is one of them here: the
    /// screen no longer asks, so there is no button on it that gives one.
    #[test]
    fn a_consent_answered_with_anything_but_the_refusal_is_refused() {
        for answer in ["later", "yes"] {
            let step = Step::Action {
                domain: Domain::Repo,
                op: "ai-launch-consent".to_string(),
                with: [("answer".to_string(), serde_yaml::Value::from(answer))].into_iter().collect(),
                bind: None,
                window: None,
            };
            let err = Instructor::new().render(&step).unwrap_err();
            assert!(err.contains(answer), "got: {err}");
        }
    }

    /// The demand an axis can carry, and the two controls this face answers it with. A terminal meets
    /// both refusals as codes on an exit status; here there is no code to compare, so what stands in
    /// for each one is a control held shut — the box that would raise a demand nobody could answer,
    /// and the button that would end a creation the demand is not met on. The held creation is the one
    /// line whose instruction changes with `refused:`: a reader told to press a button that is shut
    /// would be hunting for a press that was never on offer.
    #[test]
    fn a_demand_an_axis_carries_is_answered_by_the_controls_it_holds_shut() {
        let raise = |dimension: &str, on: Option<bool>, refused: bool| {
            let mut with: Args =
                [("dimension".to_string(), serde_yaml::Value::from(dimension))].into_iter().collect();
            if let Some(on) = on {
                with.insert("required".to_string(), serde_yaml::Value::from(on));
            }
            if refused {
                with.insert(
                    "refused".to_string(),
                    serde_yaml::Value::from("invalid_dimension_required_without_values"),
                );
            }
            Step::Action { domain: Domain::Dimension, op: "required".to_string(), with, bind: None, window: None }
        };
        let said = Instructor::new().render(&raise("Focus", None, true)).unwrap();
        assert!(said.contains("Focus") && said.contains("turn on"), "got: {said}");
        assert!(said.contains("turned away rather than to go through"), "got: {said}");
        let lowered = Instructor::new().render(&raise("Medium", Some(false), false)).unwrap();
        assert!(lowered.contains("turn off"), "the other half of the same box: {lowered}");

        // The creation the demand holds, and the same step once it is answered. Both name the task, and
        // only the held one names the button as shut.
        let finish = |refused: bool| {
            let mut with: Args =
                [("target".to_string(), serde_yaml::Value::from("seed"))].into_iter().collect();
            if refused {
                with.insert(
                    "refused".to_string(),
                    serde_yaml::Value::from("invalid_task_required_dimension"),
                );
            }
            Step::Action { domain: Domain::Task, op: "finish-creating".to_string(), with, bind: None, window: None }
        };
        let held = Instructor::new().render(&finish(true)).unwrap();
        assert!(held.contains("shut") && held.contains("named beside it"), "got: {held}");
        let ended = Instructor::new().render(&finish(false)).unwrap();
        assert!(ended.contains("press the button"), "got: {ended}");

        // Finishing the task goes through the dialog that asks for the report, and the report is
        // what the step says to write there — not a remark added once the task is closed.
        let done = Step::Action {
            domain: Domain::Task,
            op: "done".to_string(),
            with: [
                ("target".to_string(), serde_yaml::Value::from("seed")),
                ("report".to_string(), serde_yaml::Value::from("carried out")),
            ]
            .into_iter()
            .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&done).unwrap();
        assert!(said.contains("status pulldown") && said.contains("write \"carried out\""), "got: {said}");

        // And the answer itself, put on from the task's own pane — the place the held button sends a
        // reader, so the line names the axis as well as the value.
        let set = Step::Action {
            domain: Domain::Dimension,
            op: "set".to_string(),
            with: [
                ("target".to_string(), serde_yaml::Value::from("seed")),
                ("dimension".to_string(), serde_yaml::Value::from("Medium")),
                ("value".to_string(), serde_yaml::Value::from("print")),
            ]
            .into_iter()
            .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&set).unwrap();
        assert!(said.contains("Medium") && said.contains("print"), "got: {said}");
    }

    /// The key a category answers to, renamed on the one face that can rename it and read back off the
    /// field it was typed into. Both rows are walked — the axis's own key and one of its values' — since
    /// the manager draws a field beside each name and a line naming only the category would leave a
    /// reader typing into the wrong one. A refusal here is read on the key that was there before: the
    /// field is put back, so the old key standing is what says the guard bit.
    #[test]
    fn a_key_is_typed_beside_the_name_it_belongs_to_and_read_back_off_that_field() {
        let rekey = |value: Option<&str>, slug: &str, refused: Option<&str>| {
            let mut with: Args = [
                ("dimension".to_string(), serde_yaml::Value::from("Medium")),
                ("slug".to_string(), serde_yaml::Value::from(slug)),
            ]
            .into_iter()
            .collect();
            if let Some(value) = value {
                with.insert("value".to_string(), serde_yaml::Value::from(value));
            }
            if let Some(code) = refused {
                with.insert("refused".to_string(), serde_yaml::Value::from(code));
            }
            Step::Action { domain: Domain::Dimension, op: "rekey".to_string(), with, bind: None, window: None }
        };
        let axis = Instructor::new().render(&rekey(None, "channel", None)).unwrap();
        assert!(axis.contains("Medium") && axis.contains("channel"), "got: {axis}");
        assert!(axis.contains("categories"), "the field is in the manager: {axis}");
        let value = Instructor::new().render(&rekey(Some("print"), "paper", None)).unwrap();
        assert!(value.contains("print") && value.contains("paper"), "got: {value}");
        let turned =
            Instructor::new().render(&rekey(None, "focus", Some("invalid_dimension_slug_taken"))).unwrap();
        assert!(turned.contains("turned away rather than to go through"), "got: {turned}");

        // And the reading. A key is on the shot in the field it was typed into and nowhere else, so
        // both rows are judged rather than left to an eye.
        let read = |value: Option<&str>| {
            let mut with: Args = [
                ("dimension".to_string(), serde_yaml::Value::from("Medium")),
                ("equals".to_string(), serde_yaml::Value::from("channel")),
            ]
            .into_iter()
            .collect();
            if let Some(value) = value {
                with.insert("value".to_string(), serde_yaml::Value::from(value));
            }
            Step::Assert { domain: Domain::Dimension, op: "key".to_string(), with, window: None }
        };
        let exp = Instructor::new().expectation(&read(None)).expect("a key is read, not reviewed");
        assert_eq!(exp.text, "channel");
        assert!(exp.present, "the key is looked for rather than looked past");
        let said = Instructor::new().render(&read(Some("print"))).unwrap();
        assert!(said.contains("print") && said.contains("channel"), "got: {said}");
    }

    /// Taking a day back off names the button beside that day, since the picker's own way of emptying
    /// itself is not drawn on every platform — and a field the screen keeps no such button for is
    /// refused where it is written rather than sent to an operator who would go looking for one.
    #[test]
    fn taking_a_day_off_names_the_button_beside_it_and_no_other_field_has_one() {
        let clear = |field: &str| Step::Action {
            domain: Domain::Task,
            op: "clear".to_string(),
            with: [
                ("target".to_string(), serde_yaml::Value::from("seed")),
                ("field".to_string(), serde_yaml::Value::from(field)),
            ]
            .into_iter()
            .collect(),
            bind: None,
            window: None,
        };

        for (field, day) in [("due", "due date"), ("start", "start date")] {
            let said = Instructor::new().render(&clear(field)).unwrap();
            assert!(said.contains(day), "the line names which day: {said}");
            assert!(said.contains("button beside"), "and where the button stands: {said}");
        }

        let err = Instructor::new().render(&clear("priority")).unwrap_err();
        assert!(err.contains("priority"), "the refusal names what was written: {err}");
    }

    /// And the reading that closes it: a field written as `null` is asked for as an absence on the
    /// pane, never as the word — there is nothing on screen for an operator to match that against.
    #[test]
    fn a_field_written_as_null_is_read_as_nothing_standing_there() {
        let step = Step::Assert {
            domain: Domain::Task,
            op: "field".to_string(),
            with: [
                ("target".to_string(), serde_yaml::Value::from("seed")),
                ("field".to_string(), serde_yaml::Value::from("due_on")),
                ("equals".to_string(), serde_yaml::Value::Null),
            ]
            .into_iter()
            .collect(),
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("shows no due_on"), "the absence is what is asked for: {said}");
        assert!(!said.contains("null"), "and never the word itself: {said}");
        assert!(
            Instructor::new().expectation(&step).is_none(),
            "nothing standing there is not a reading",
        );
    }

    /// The moves a page is worked with, and the two ways a pane is opened. What the road has to be
    /// able to say is which control was pressed: a pane is opened by pressing the empty frame either
    /// way, and the strip a full page draws is a press before it that only moves the screen, so a
    /// step that named neither would leave an operator to pick between them.
    #[test]
    fn the_page_moves_name_the_control_they_press() {
        let s = load(r#"
id: x
title: A page is re-cut, paged and opened on
steps_gui:
  - type: action
    domain: workspace
    op: stretch-pane
    with: { size: whole }
  - type: action
    domain: workspace
    op: go-page
    with: { page: 2 }
  - type: action
    domain: workspace
    op: open-pane
    with: { from: face }
  - type: action
    domain: workspace
    op: open-pane
    with: { from: strip }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[0].contains("the small grip at the bottom right corner"),
            "got: {}", lines[0]
        );
        assert!(lines[1].contains("page digits, press 2"), "got: {}", lines[1]);
        assert!(
            lines[2].contains("the empty frame") && !lines[2].contains("beside the name"),
            "the face's way in is the empty frame and nothing before it: {}",
            lines[2]
        );
        assert!(
            lines[3].contains("the thin strip")
                && lines[3].contains("Nothing opens")
                && lines[3].contains("the empty frame waiting there"),
            "the strip moves the screen, and the pane opens at the empty frame: {}",
            lines[3]
        );
        // Both say to leave the row above the press alone: which agent a pane opens with is another
        // road's, and a step silent about it would be walked with whatever happened to be on. Both
        // also say what to do on the machine where nothing on it is on yet, since there the press
        // does not answer and an operator left to work that out would mark a working face red.
        for one in [&lines[2], &lines[3]] {
            assert!(one.contains("leaving the row above that press as it came up"), "got: {one}");
            assert!(one.contains("choose any of them first"), "got: {one}");
        }
    }

    /// The corner pulled to a size, and the reading that closes it. Four things have to be on the
    /// instruction: where the grip is, since a pull begun anywhere else on a pane is a person
    /// selecting the output they are reading; that the pane does not change under the hand and the
    /// outline snaps, since somebody letting go at the width they wanted would let go at whatever it
    /// had snapped to; which pane it is about, since a page holding two would leave a reader to
    /// choose; and that the panes behind it are laid down again, since somebody expecting a page that
    /// held still would read a pane moved onto the next one as a pull that went wrong. What the
    /// reading is about is the share of the page a pane came out with rather than where the boxes
    /// went: a grid that shuffled them about and handed none of them more room would have honoured
    /// the pull and missed what it was for.
    #[test]
    fn a_size_is_pulled_by_the_corner_and_read_by_the_share_it_gives() {
        let s = load(r#"
id: x
title: A pane is given the whole width and then half of it
steps_gui:
  - type: action
    domain: workspace
    op: stretch-pane
    with: { size: half-down }
  - type: assert
    domain: workspace
    op: pane-size
    with: { size: half-down }
  - type: action
    domain: workspace
    op: stretch-pane
    with: { size: half, shows: SCENARIO the pane that was named }
  - type: assert
    domain: workspace
    op: pane-size
    with: { size: half }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[0].contains("the pane you are working in (the last one you opened or typed at)")
                && lines[0].contains("the whole width, and half the height"),
            "a pull that named no pane is the one being worked in: {}",
            lines[0]
        );
        assert!(
            lines[2].contains(r#"the pane showing "SCENARIO the pane that was named""#)
                && lines[2].contains("half the width, and the whole height"),
            "and a pull that named one says that one: {}",
            lines[2]
        );
        for pulled in [&lines[0], &lines[2]] {
            assert!(
                pulled.contains("the small grip at the bottom right corner"),
                "where the grip is, the rest of the pane belonging to what runs in it: {pulled}"
            );
            assert!(
                pulled.contains("does not change while you pull")
                    && pulled.contains("snaps to one of the six sizes"),
                "and that the outline snaps rather than following the pointer: {pulled}"
            );
            assert!(
                pulled.contains("that pane alone") && pulled.contains("laid down again"),
                "and what it does to the panes behind it: {pulled}"
            );
        }
        assert!(
            lines[1].contains("the whole width, and half the height"),
            "the reading is the share of the page, not the arrangement: {}",
            lines[1]
        );
        assert!(
            lines[3].contains("half the width, and the whole height"),
            "and the size it started in is read the same way: {}",
            lines[3]
        );
        // Neither is a reading: what tells the sizes apart is how much of the page a box is taking,
        // and the road's own lines are on the pane whatever share it comes out with.
        for step in s.steps(Driver::Gui) {
            assert!(
                Instructor::new().expectation(step).is_none(),
                "how much of a page a pane takes is an eye's, not a reading's",
            );
        }
    }

    /// Where the project keeps several folders, both ways in meet the same question and neither opens
    /// anything — so the press is said per control and what follows it is said once. An operator told
    /// "nothing is asked" while a question stood in front of them would mark a working face red.
    #[test]
    fn a_press_that_meets_the_folder_question_does_not_promise_a_pane() {
        let open = |from: &str, asks: bool| Step::Action {
            domain: Domain::Workspace,
            op: "open-pane".to_string(),
            with: [
                ("from".to_string(), serde_yaml::Value::from(from)),
                ("asks".to_string(), serde_yaml::Value::from(asks)),
            ]
            .into_iter()
            .collect(),
            bind: None,
            window: None,
        };

        for from in ["face", "strip"] {
            let said = Instructor::new().render(&open(from, true)).unwrap();
            assert!(said.contains("Nothing opens"), "the press opens no pane: {said}");
            assert!(said.contains("which of them it works in"), "and what it meets instead: {said}");
            assert!(!said.contains("nothing is asked"), "a question is standing: {said}");
        }

        let quiet = Instructor::new().render(&open("face", false)).unwrap();
        assert!(quiet.contains("nothing is asked"), "one folder is not a question: {quiet}");
    }

    /// Answering it. The row is found by the folder's name at the end of the path it draws — a road
    /// knows what it calls a folder and not where the run put it — and the list the answer is picked
    /// out of is itself what the step is about, so the operator is told what may be on it.
    #[test]
    fn the_folder_a_pane_works_in_is_picked_out_of_this_projects_own() {
        let step = Step::Action {
            domain: Domain::Workspace,
            op: "pick-folder".to_string(),
            with: [("dir".to_string(), serde_yaml::Value::from("greenhouse-benches"))]
                .into_iter()
                .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("greenhouse-benches"), "got: {said}");
        assert!(said.contains("path ends in"), "a road names a folder, not a place: {said}");
        assert!(said.contains("no picker"), "the list is the goal: {said}");
    }

    /// A folder setting answered from the machine's picker. The folder is named, not placed, and the
    /// operator is told it lies outside the project — the pulldown under the setting would never offer it.
    #[test]
    fn a_folder_setting_is_answered_from_the_machines_picker() {
        let step = Step::Action {
            domain: Domain::Automation,
            op: "answer-folder".to_string(),
            with: [
                ("setting".to_string(), serde_yaml::Value::from("save to")),
                ("dir".to_string(), serde_yaml::Value::from("potting-shed")),
            ]
            .into_iter()
            .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("\"save to\""), "got: {said}");
        assert!(said.contains("potting-shed"), "got: {said}");
        assert!(said.contains("folder picker"), "the picker, not the pulldown: {said}");
        assert!(said.contains("not bound to"), "a folder outside the project: {said}");
    }

    /// Going to a project. What the step says is where the screen is afterwards rather than that it
    /// changed: which project the face came up on is the run's business, so a road may press the one
    /// already shown, and that press is allowed to do nothing.
    #[test]
    fn going_to_a_project_says_where_the_face_lands_rather_than_that_it_moved() {
        let step = Step::Action {
            domain: Domain::Workspace,
            op: "go-project".to_string(),
            with: [("project".to_string(), serde_yaml::Value::from("Greenhouse"))]
                .into_iter()
                .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("\"Greenhouse\""), "got: {said}");
        assert!(said.contains("tabs at the edge"), "the tabs are where the press is: {said}");
        assert!(
            said.contains("colours alone"),
            "a compact tab carries no name to press by: {said}"
        );
        assert!(
            !said.contains("changes") && !said.contains("swaps"),
            "the press may land where the face already was: {said}"
        );
    }

    /// A way in the face does not have is refused here rather than rendered into a sentence nobody
    /// could carry out — the same fail-closed contract an unmapped op keeps.
    #[test]
    fn a_way_into_a_pane_the_face_does_not_offer_is_refused() {
        let step = Step::Action {
            domain: Domain::Workspace,
            op: "open-pane".to_string(),
            with: [("from".to_string(), serde_yaml::Value::from("keyboard"))]
                .into_iter()
                .collect(),
            bind: None,
            window: None,
        };
        let err = Instructor::new().render(&step).unwrap_err();
        assert!(err.contains("face or strip"), "got: {err}");
    }

    /// What the empty frame will open with is read on the frame rather than on the pane it has not
    /// made yet, and the press is read beside the row: nothing on it being on is the one state that
    /// stops that press, so a step that only looked at which name is lit could pass on a frame that
    /// opens nothing.
    #[test]
    fn the_empty_frame_is_read_for_what_it_will_open_with_and_for_a_live_press() {
        let step = Step::Assert {
            domain: Domain::Workspace,
            op: "opens-with".to_string(),
            with: [("start".to_string(), serde_yaml::Value::from("shell"))]
                .into_iter()
                .collect(),
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("plain shell is the one that is on"), "got: {said}");
        assert!(said.contains("press is live"), "the press is half the reading: {said}");
        assert!(
            said.contains("nothing to this reading"),
            "the row carries what this machine has not got as well, so the step has to put those out \
             of the reading rather than leave an operator counting them: {said}"
        );
        assert!(
            Instructor::new().expectation(&step).is_none(),
            "the names on the row are the interface's own words, so no reading is expected off the shot"
        );
    }

    /// The first run, which is the one reading on that frame that is not a program: the row is read
    /// for being drawn and blank, and the press for refusing to open. Both halves, because either
    /// alone passes on a build carrying the other fault.
    #[test]
    fn the_first_run_is_read_as_a_row_with_nothing_on_it_and_a_press_that_asks() {
        let step = Step::Assert {
            domain: Domain::Workspace,
            op: "opens-with".to_string(),
            with: [("start".to_string(), serde_yaml::Value::from("none"))]
                .into_iter()
                .collect(),
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("none of them is on"), "got: {said}");
        assert!(
            said.contains("does not open a pane"),
            "the press refusing is half the reading: {said}"
        );
        assert!(
            said.contains("several things on it"),
            "a blank row has to be a row that is there: {said}"
        );
        assert!(
            Instructor::new().expectation(&step).is_none(),
            "the names on the row are the interface's own words, so no reading is expected off the shot"
        );
    }

    /// A start only opens the run, so no line for it asks for a dialog to be answered —
    /// neither the build screen's press nor the one beside a row of the list.
    #[test]
    fn a_start_answers_no_dialog() {
        for (op, with) in [
            ("start", vec![]),
            ("start-from-list", vec![("target", "auto")]),
        ] {
            let step = Step::Action {
                domain: Domain::Automation,
                op: op.to_string(),
                with: with
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), serde_yaml::Value::from(v)))
                    .collect(),
                bind: None,
                window: None,
            };
            let said = Instructor::new().render(&step).unwrap();
            assert!(said.contains("starts"), "got: {said}");
            assert!(!said.contains("dialog"), "got: {said}");
        }
    }

    /// A road naming something to hand a start is refused: there is nowhere for it to go.
    #[test]
    fn a_start_handing_something_over_is_refused() {
        for key in ["title", "notes", "dim", "file"] {
            let step = Step::Action {
                domain: Domain::Automation,
                op: "start".to_string(),
                with: [(key.to_string(), serde_yaml::Value::from("x"))].into_iter().collect(),
                bind: None,
                window: None,
            };
            assert!(Instructor::new().render(&step).is_err(), "{key}");
        }
    }

    /// A start refused because the workspace is closed is turned away at the press.
    #[test]
    fn a_start_refused_for_a_closed_workspace_answers_no_dialog() {
        let step = Step::Action {
            domain: Domain::Automation,
            op: "start".to_string(),
            with: [("refused".to_string(), serde_yaml::Value::from("workspace_closed"))]
                .into_iter()
                .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        assert!(said.contains("starts a run"), "got: {said}");
        assert!(!said.contains("dialog"), "got: {said}");
    }

    /// An agent named on that row is refused rather than rendered. Which agents are on it is a probe
    /// of the run machine's own `PATH`, so a road that named one would be a road that runs where that
    /// tool happens to be installed and nowhere else.
    #[test]
    fn a_start_the_row_cannot_be_named_by_is_refused() {
        let step = Step::Assert {
            domain: Domain::Workspace,
            op: "opens-with".to_string(),
            with: [("start".to_string(), serde_yaml::Value::from("claude-code"))]
                .into_iter()
                .collect(),
            window: None,
        };
        let err = Instructor::new().render(&step).unwrap_err();
        assert!(err.contains("that machine's own"), "got: {err}");
    }

    /// What the lit face of the lamp rests on: a pane set printing carries on putting lines out while
    /// the road walks around it, and the line it ends with is what the road waits on. The command is
    /// spelt out because an improvised one is the step itself being improvised, and both counts are
    /// there because a pane comes up in one of two shells.
    #[test]
    fn a_pane_is_set_printing_with_a_line_that_says_when_it_stopped() {
        let step = Step::Action {
            domain: Domain::Workspace,
            op: "keep-printing".to_string(),
            with: [("text".to_string(), serde_yaml::Value::from("SCENARIO that is all"))]
                .into_iter()
                .collect(),
            bind: None,
            window: None,
        };
        let said = Instructor::new().render(&step).unwrap();
        // The shape is what is pinned, not the count: how long a pane prints for is a number tuned
        // against how long the road's own steps take (`KEEP_PRINTING_SECONDS`), and a test spelling
        // it out a second time would only have to be changed alongside it.
        assert!(
            said.contains(&format!("ping -c {KEEP_PRINTING_SECONDS}")),
            "the run is bounded, and spelt out: {said}"
        );
        assert!(
            said.contains(&format!("-n {KEEP_PRINTING_SECONDS}")),
            "the other shell counts its pings differently: {said}"
        );
        assert!(
            said.matches("SCENARIO that is all").count() == 2,
            "the road's own line is what it ends with and what the road waits on: {said}"
        );
        assert!(
            said.contains("Leave the pane alone"),
            "a pane stopped by hand is a pane the road put out itself: {said}"
        );
    }

    /// The lamp's two faces. Both are a picture and neither is a reading: what the lamp
    /// follows is the stream, and the face that once said a pane was asking for a person is gone with
    /// the word it was drawn from.
    #[test]
    fn the_lamp_is_read_by_its_face_and_neither_face_is_a_reading() {
        let dot = |face: &str| Step::Assert {
            domain: Domain::Workspace,
            op: "dot".to_string(),
            with: [("face".to_string(), serde_yaml::Value::from(face))].into_iter().collect(),
            window: None,
        };
        let lit = Instructor::new().render(&dot("lit")).unwrap();
        assert!(lit.contains("glow") && lit.contains("holding still"), "got: {lit}");
        assert!(
            lit.contains("came too late for"),
            "a lamp read after the printing stopped is the road being late, and the road has to say so: {lit}"
        );
        let out = Instructor::new().render(&dot("out")).unwrap();
        assert!(out.contains("sunk"), "got: {out}");
        assert!(
            out.contains("not the pane having gone"),
            "out is the resting state, and a lamp that vanished would say the pane had: {out}"
        );
        let err = Instructor::new().render(&dot("calling")).unwrap_err();
        assert!(err.contains("lit or out"), "the face read off a word is gone with it: {err}");
        assert!(
            Instructor::new().expectation(&dot("out")).is_none(),
            "a mark with no words on it is not a reading",
        );
    }

    /// Ending a program, on the two steps that do it. Neither may say it with a line: the words on a
    /// pane are what every `shows` names it by, so a step that ended an agent by typing `exit` would
    /// put its own word on every pane it walked through, and a road that came back to one would be
    /// reading a screen the harness had written on. Both say control-D instead, which is the end of
    /// input and no part of a line.
    #[test]
    fn a_program_is_ended_by_a_press_so_the_road_keeps_the_pane_to_itself() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: workspace
    op: open-shell
  - type: action
    domain: workspace
    op: end-pane
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        for (i, line) in lines.iter().enumerate() {
            assert!(
                line.contains("holding control and pressing D")
                    || line.contains("hold control and press D"),
                "step {i} got: {line}"
            );
            assert!(!line.contains("run: exit"), "step {i} still types the ending: {line}");
            assert!(line.contains("which pane it means"), "step {i} does not say why: {line}");
        }
        // And the plain shell is still reached from all three shapes the face can be in, with which
        // of them applies said rather than left to the operator: a page holding a pane draws an empty
        // frame carrying the same list, and a shell opened there is the second pane that walked
        // `stack-the-two-panes-so-each-keeps-the-whole-width` into a full page at step 06.
        assert!(
            lines[0].contains("in the pane already standing on the page, never in a new one")
                && lines[0].contains("where no pane is standing at all is the frame the way in")
                && lines[0].contains("offering several agents"),
            "got: {}",
            lines[0]
        );
    }

    /// Running a command for its output, and pressing a ref out of what it drew. Three things are
    /// worth holding: the pane is cleared before a command, since "the ref" is otherwise one of
    /// several places on the screen; a command needing a record's own number says so, because a road
    /// cannot spell a number the run will mint; and the folded press asks for the fold rather than
    /// for a width, which is the run machine's to settle.
    #[test]
    fn a_ref_is_pressed_out_of_what_a_command_drew() {
        let s = load(r#"
id: x
title: A ref drawn in a pane is pressed
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: workspace
    op: run
    with: { command: amenbo task list --actor ai }
  - type: action
    domain: workspace
    op: press-ref
    with: { target: seed }
  - type: action
    domain: workspace
    op: run
    with: { command: 'echo "... <ref>"', target: seed }
  - type: action
    domain: workspace
    op: press-ref
    with: { target: seed, folded: true }
"#);
        let mut ins = Instructor::new();
        let lines: Vec<String> =
            s.steps(Driver::Gui).iter().map(|st| ins.render(st).unwrap()).collect();
        assert!(
            lines[1].contains("clear what is on it") && lines[1].contains("amenbo task list"),
            "a command is run on a cleared pane: {}",
            lines[1]
        );
        assert!(!lines[1].contains("<ref>"), "a command needing no ref says nothing of one: {}", lines[1]);
        // The clearing is a key press: a line typed to clear would name the pane, and a name taken
        // that way is one no later step can take back.
        assert!(
            lines[1].contains("hold control and press L") && !lines[1].contains("`clear`"),
            "the clearing is pressed, not typed: {}",
            lines[1]
        );
        assert!(
            lines[2].contains("\"SEED\"") && !lines[2].contains("broken across"),
            "an ordinary press names the record and no fold: {}",
            lines[2]
        );
        assert!(
            lines[3].contains("<ref>") && lines[3].contains("\"SEED\""),
            "a command that needs the number names the record it belongs to: {}",
            lines[3]
        );
        assert!(
            lines[4].contains("broken across two rows") && lines[4].contains("Drag"),
            "the folded press asks for the fold, not for a width: {}",
            lines[4]
        );
    }

    #[test]
    fn an_unmapped_op_fails_closed() {
        let step = Step::Action {
            domain: Domain::Task,
            op: "frobnicate".to_string(),
            with: Args::new(),
            bind: None,
            window: None,
        };
        let err = Instructor::new().render(&step).unwrap_err();
        assert!(err.contains("not yet mapped"), "got: {err}");
    }

    /// The whole walk with fakes: every step shot, the `listed` assert OCR-judged green when the
    /// title is on screen, and one screenshot + one manifest per run.
    #[test]
    fn walk_captures_every_step_and_judges_the_assert_green() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-green-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let shots: RefCell<usize> = RefCell::new(0);
        let outcome = walk(
            &s,
            &dir,
            |_, p| {
                *shots.borrow_mut() += 1;
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            // The board OCRs to text that contains the seed title.
            |_| Ok(reading("me-ai board\nSEED\nsome other card")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed, "the listed assert is green when SEED is on screen");
        assert_eq!(*shots.borrow(), s.steps(Driver::Gui).len(), "one shot per step");
        let assert_rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(assert_rec.verdict, Verdict::Pass);
        assert_eq!(assert_rec.found, Some(true));
        // The reading is kept next to the shot as evidence, as the reader gave it.
        let kept = std::fs::read_to_string(dir.join("03-assert-task-listed.txt")).expect("the reading");
        assert!(kept.contains("me-ai board"), "got: {kept}");

        let stood = ["raised the project `Greenhouse`".to_string()];
        let manifest = write_manifest(&dir, &s, &stood, &outcome).expect("manifest");
        let text = std::fs::read_to_string(&manifest).unwrap();
        assert!(text.contains("\"passed\":true"));
        assert!(text.contains("\"verdict\":\"pass\""));
        // What the shots were taken in front of is written down with them: the store the run stood
        // on is gone by the time anyone reads this back.
        assert!(text.contains("\"world\":[\"raised the project `Greenhouse`\"]"), "got: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A road that names a window says it to all three: the operator standing at the screen, the tool
    /// taking the shot, and whoever reads the manifest afterwards. The tool's half is what nothing
    /// else can recover — two windows of one app are the same app at the same size, so a shot cannot
    /// be traced back to the window it is of.
    #[test]
    fn a_window_a_road_names_reaches_the_operator_the_tool_and_the_manifest() {
        let s = load(&SCENARIO.replace(
            "    with: { filter: \"assignee:me-ai status:todo\", target: seed, present: true }",
            "    with: { filter: \"assignee:me-ai status:todo\", target: seed, present: true }\n    window: \"Amenbo — Terminal\"",
        ));
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-window-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut aimed: Vec<Option<String>> = Vec::new();
        let mut handed: Vec<String> = Vec::new();
        let outcome = walk(
            &s,
            &dir,
            |window, p| {
                aimed.push(window.map(str::to_string));
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("SEED — a card on the me-ai board")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |brief| {
                handed.push(brief.instruction.to_string());
                Ok(())
            },
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        // The tool is aimed at the named window on the step that named one, and at the app's one
        // window on the steps that did not — a road says which screen per step, not per run.
        assert_eq!(aimed, vec![None, None, Some("Amenbo — Terminal".to_string())]);
        // The operator is told where to stand before being told what to do there.
        assert!(
            handed[2].starts_with("In the window called \"Amenbo — Terminal\": "),
            "got: {}",
            handed[2]
        );
        assert_eq!(outcome.records[2].window.as_deref(), Some("Amenbo — Terminal"));

        let manifest = write_manifest(&dir, &s, &[], &outcome).expect("manifest");
        let text = std::fs::read_to_string(&manifest).unwrap();
        assert!(text.contains("\"window\":\"Amenbo — Terminal\""), "got: {text}");
        // And a step that named none carries no window at all, rather than a null saying it was
        // asked and left blank.
        assert_eq!(text.matches("\"window\"").count(), 1, "got: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The one step whose window is pressed in and not shot: folding the terminal back closes the
    /// window the road named, so the shot is of the window left standing. Aimed at the named one, the
    /// run dies at the last step of an otherwise green road, and the tool is right to refuse — there
    /// is no such window any more.
    #[test]
    fn folding_back_is_shot_in_the_window_that_is_left() {
        let s = load(
            r#"
id: sample
title: The terminal goes out into a window of its own and comes back
steps_gui:
  - type: action
    domain: workspace
    op: split-out
    window: Amenbo
  - type: action
    domain: workspace
    op: fold-back
    window: "Amenbo — "
"#,
        );
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-fold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut aimed: Vec<Option<String>> = Vec::new();
        let mut handed: Vec<String> = Vec::new();
        let outcome = walk(
            &s,
            &dir,
            |window, p| {
                aimed.push(window.map(str::to_string));
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| unreachable!("no step on this road is judged by reading a shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |brief| {
                handed.push(brief.instruction.to_string());
                Ok(())
            },
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert_eq!(aimed, vec![Some("Amenbo".to_string()), None]);
        // What the road named still reaches the operator and the manifest: the press is in the window
        // that is about to go, and only the camera is moved off it.
        assert!(
            handed[1].starts_with("In the window called \"Amenbo — \": "),
            "got: {}",
            handed[1]
        );
        assert_eq!(outcome.records[1].window.as_deref(), Some("Amenbo — "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The way out's question, on the half the plain sentence cannot say. Two things are held down
    /// here: a pane can be opened on a **named** provider once the road has stood the machine up, and
    /// the question is read for that name — off the shot, because a provider's name is a product's own
    /// and the same letters in every language, and the board the question comes up on carries it
    /// nowhere else. The absent half is the plain sentence, read the same way.
    #[test]
    fn the_way_out_is_read_for_the_provider_whose_panes_do_not_come_back() {
        let s = load(
            r#"
id: sample
title: The way out names a pane that will not be in its conversation again
steps_gui:
  - type: action
    domain: workspace
    op: pick-start
    with: { agent: Gemini CLI }
  - type: assert
    domain: store
    op: quit-names
    with: { agent: Gemini CLI }
  - type: assert
    domain: store
    op: quit-names
    with: { agent: Gemini CLI, present: false }
"#,
        );
        let steps = s.steps(Driver::Gui);
        let picked = Instructor::new().render(&steps[0]).unwrap();
        assert!(
            picked.contains("Gemini CLI") && picked.contains("by its name"),
            "the row is chosen by the provider's name rather than by a position: {picked}"
        );
        let named = Instructor::new().render(&steps[1]).unwrap();
        assert!(
            named.contains("Gemini CLI") && named.contains("not be in their conversation"),
            "and the question is read for that name: {named}"
        );
        assert_eq!(
            Instructor::new().expectation(&steps[1]).map(|e| (e.text, e.present)),
            Some(("Gemini CLI".to_string(), true)),
            "read off the shot, both halves"
        );
        assert_eq!(
            Instructor::new().expectation(&steps[2]).map(|e| (e.text, e.present)),
            Some(("Gemini CLI".to_string(), false)),
        );
    }

    /// Two ways of saying which thing on the row is a step that has said nothing: the driver refuses
    /// it rather than picking one, which would be the road's choice made by whoever read it.
    #[test]
    fn a_row_chosen_by_both_a_name_and_a_position_is_refused() {
        let s = load(
            r#"
id: sample
title: A road that names the agent and counts along the row at once
steps_gui:
  - type: action
    domain: workspace
    op: pick-start
    with: { agent: Gemini CLI, at: second }
"#,
        );
        let told = Instructor::new().render(&s.steps(Driver::Gui)[0]).unwrap_err();
        assert!(told.contains("both `agent` and `at`"), "and it says which two: {told}");
    }

    /// Why a carry stopped, and the two things that keep the step honest. It is read at the foot of
    /// the window while the line is still up, because the line goes on its own — a step that left the
    /// looking until afterwards would be asking for a screen that has moved. And it is left to an eye:
    /// the row's name is written on that line, but it is on the tree behind it too, so a reading of
    /// the shot would find it on a build that said nothing at all.
    #[test]
    fn a_carry_that_stopped_is_read_at_the_foot_of_the_window_by_an_eye() {
        let s = load(
            r#"
id: sample
title: A name the folder already holds stops a carry
steps_gui:
  - type: assert
    domain: files
    op: stopped
    with: { name: watering.md, why: taken }
  - type: assert
    domain: files
    op: stopped
    with: { name: almanac.md, why: taken, present: false }
"#,
        );
        let steps = s.steps(Driver::Gui);
        let said = Instructor::new().render(&steps[0]).unwrap();
        assert!(
            said.contains("foot of the window") && said.contains("watering.md"),
            "the line is read where it comes up, and it names the row it stopped on: {said}"
        );
        assert!(
            said.contains("in that folder already"),
            "and it says which of the five stopped the carry: {said}"
        );
        assert!(
            Instructor::new().expectation(&steps[0]).is_none(),
            "left to an eye: the row's name stands on the tree behind the line, so a reading settles nothing",
        );
        let none = Instructor::new().render(&steps[1]).unwrap();
        assert!(
            none.contains("nothing comes up") && none.contains("almanac.md"),
            "and the absent half watches the same place for the same row: {none}"
        );
    }

    /// Which box the keyboard is in, read off the caret in it and read on both boxes. The pane is
    /// named the way every other reading of a box names one, and the step settles nothing by itself:
    /// a caret is a line a pixel wide that blinks, and a shot's reading has no word to look for, so
    /// it is left to an eye like the other readings that part two things on one screen.
    #[test]
    fn which_box_has_the_keyboard_is_read_off_its_caret_by_an_eye() {
        let s = load(
            r#"
id: sample
title: A press moves the keyboard to the box of the pane it moves the work to
steps_gui:
  - type: assert
    domain: workspace
    op: keys-in-the-box
    with: { on: SCENARIO the pane pressed }
  - type: assert
    domain: workspace
    op: keys-in-the-box
    with: { on: SCENARIO the pane left behind, present: false }
"#,
        );
        let steps = s.steps(Driver::Gui);
        let has = Instructor::new().render(&steps[0]).unwrap();
        assert!(
            has.contains("SCENARIO the pane pressed") && has.contains("Confirm it is standing there"),
            "the box named is the pane's, and what is read is the caret standing in it: {has}"
        );
        let has_not = Instructor::new().render(&steps[1]).unwrap();
        assert!(
            has_not.contains("SCENARIO the pane left behind")
                && has_not.contains("confirm no caret is standing in it"),
            "and the other half reads the same caret away on the other pane: {has_not}"
        );
        assert!(
            Instructor::new().expectation(&steps[0]).is_none(),
            "left to an eye: a caret is a blinking line, and there is no word on the screen to read it by",
        );
    }

    /// The two presses the box's rule was changed around. Sending is return held with a
    /// modifier, so the line names the pair and says what return alone now does — a road that pressed
    /// return would grow a line in the box and read a pane that had been given nothing. And the presses
    /// that mean "stop" are handed on over a box with something in it, which the other three are not:
    /// asking for one of those is refused rather than turned into an instruction that contradicts the
    /// rule under test. The up arrow over an empty box is the road out, so its line says the keyboard
    /// leaves with the press and the other four say nothing of the kind.
    #[test]
    fn the_send_is_a_held_return_and_the_stop_goes_through_a_written_box() {
        let s = load(
            r#"
id: sample
title: A line written under a pane, sent and stopped
steps_gui:
  - type: action
    domain: workspace
    op: send-written
  - type: action
    domain: workspace
    op: press-through
    with: { key: ctrl-c, holding: true }
  - type: action
    domain: workspace
    op: press-through
    with: { key: escape }
  - type: action
    domain: workspace
    op: press-through
    with: { key: up, holding: true }
  - type: action
    domain: workspace
    op: press-through
    with: { key: up }
"#,
        );
        let steps = s.steps(Driver::Gui);
        let sent = Instructor::new().render(&steps[0]).unwrap();
        assert!(
            sent.contains("hold the key this machine sends with") && sent.contains("Return on its own is a new line"),
            "the send names the pair and what return alone does: {sent}"
        );
        let stopped = Instructor::new().render(&steps[1]).unwrap();
        assert!(
            stopped.contains("leaving what is written in it exactly where it is"),
            "the stop is pressed over the line rather than after emptying it: {stopped}"
        );
        let emptied = Instructor::new().render(&steps[2]).unwrap();
        assert!(
            emptied.contains("make sure nothing at all is written in it"),
            "and without `holding` the box is emptied first, as it always was: {emptied}"
        );
        let refused = Instructor::new().render(&steps[3]).unwrap_err();
        assert!(
            refused.contains("that press is the box's own"),
            "one of the other three over a written box is refused, and says why: {refused}"
        );
        let left = Instructor::new().render(&steps[4]).unwrap();
        assert!(
            left.contains("The keyboard goes with it") && !emptied.contains("The keyboard goes with it"),
            "the up arrow is the one of the five that takes the keyboard, and says so: {left}"
        );
    }

    /// The draft page's own way out, on both of its doors. The two are one op and the harness reads
    /// them apart: through the menu the app goes and another is brought up after the step is handed
    /// over, and on the split window's close nothing restarts and the shot moves to the board.
    #[test]
    fn leaving_the_draft_page_takes_whichever_door_the_step_named() {
        let s = load(
            r#"
id: sample
title: A sentence typed on the draft page outlives the window it was typed in
steps_gui:
  - type: action
    domain: files
    op: edit-and-leave
    window: "Amenbo — "
    with: { types: SCENARIO a line, how: split-window }
  - type: action
    domain: files
    op: edit-and-leave
    with: { types: SCENARIO another line, how: menu }
"#,
        );
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-leave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let aimed: RefCell<Vec<Option<String>>> = RefCell::new(Vec::new());
        let done: RefCell<Vec<String>> = RefCell::new(Vec::new());
        walk(
            &s,
            &dir,
            |window, p| {
                aimed.borrow_mut().push(window.map(str::to_string));
                done.borrow_mut().push("shot".to_string());
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| unreachable!("no step on this road is judged by reading a shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |b| {
                done.borrow_mut().push(format!("handed {}", b.index));
                Ok(())
            },
            || {
                done.borrow_mut().push("ran again".to_string());
                Ok(())
            },
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert_eq!(
            *done.borrow(),
            vec!["handed 0", "shot", "handed 1", "ran again", "shot"],
            "the window's close restarts nothing; the menu's is the app going, and it comes back \
             after the operator has been asked to watch it go"
        );
        // And where the camera stands: off the window that was closed, and on the one window there
        // is by the time the app is up again.
        assert_eq!(*aimed.borrow(), vec![None, None]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When the expected title is NOT on the shot, a `present: true` assert fails and reddens the
    /// run — the reading is the whole verdict, not a pixel diff.
    #[test]
    fn walk_reds_the_run_when_the_expected_text_is_missing() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| Ok(reading("an empty board with no such card")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(!outcome.passed, "SEED absent ⇒ the present-assert fails");
        let assert_rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(assert_rec.verdict, Verdict::Fail);
        assert_eq!(assert_rec.found, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The one thing the walk says without being asked: an action whose shot came back as the
    /// picture the step before it left. It is said of the action alone — an assert is meant to shoot
    /// the screen the step before it stood up — and it leaves the verdict where it found it.
    #[test]
    fn an_action_that_left_the_screen_where_it_was_is_said_out_loud() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-still-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let said: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let outcome = walk(
            &s,
            &dir,
            // One screen for the whole road: the second action moved nothing, and the assert after
            // it is shooting what that action was supposed to have stood up.
            |_, p| std::fs::write(p, b"one-screen").map_err(|e| e.to_string()),
            |_| Ok(reading("me-ai board\nSEED")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            |line| said.borrow_mut().push(line.to_string()),
            |_| Ok(()),
        )
        .expect("walk");

        // Green, because the remark is a remark: the assert is still judged on its reading alone.
        assert!(outcome.passed, "a screen that did not move does not redden the run");
        let said = said.borrow();
        assert_eq!(said.len(), 1, "the action, and not the assert behind it: {said:?}");
        assert!(said[0].starts_with("step 2:"), "got: {}", said[0]);
        assert!(said[0].contains("same picture"), "got: {}", said[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// And a road whose every step moved something is walked in silence — the remark is worth having
    /// only as long as it is not made about screens that did change.
    #[test]
    fn a_screen_that_moved_is_not_remarked_on() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-moved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let shots: RefCell<usize> = RefCell::new(0);
        let said: RefCell<Vec<String>> = RefCell::new(Vec::new());
        walk(
            &s,
            &dir,
            |_, p| {
                *shots.borrow_mut() += 1;
                std::fs::write(p, format!("screen-{}", shots.borrow())).map_err(|e| e.to_string())
            },
            |_| Ok(reading("me-ai board\nSEED")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            |line| said.borrow_mut().push(line.to_string()),
            |_| Ok(()),
        )
        .expect("walk");

        assert!(said.borrow().is_empty(), "got: {:?}", said.borrow());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two shots of two different windows are not one screen shot twice, whatever their bytes say.
    /// Folding the terminal back is the case on these roads: the press is in the window that goes,
    /// and the shot is of the one left standing, so there is nothing to compare it with.
    #[test]
    fn a_shot_of_another_window_is_not_the_screen_that_did_not_move() {
        let s = load(
            r#"
id: sample
title: The terminal goes out into a window of its own and comes back
steps_gui:
  - type: action
    domain: workspace
    op: split-out
    window: Amenbo
  - type: action
    domain: workspace
    op: fold-back
    window: "Amenbo — "
"#,
        );
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let said: RefCell<Vec<String>> = RefCell::new(Vec::new());
        walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"one-screen").map_err(|e| e.to_string()),
            |_| unreachable!("no step on this road is judged by reading a shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            |line| said.borrow_mut().push(line.to_string()),
            |_| Ok(()),
        )
        .expect("walk");

        assert!(said.borrow().is_empty(), "got: {:?}", said.borrow());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reading that started this: one glyph inside a word Vision otherwise read perfectly. The
    /// fold cannot help — `days` and `davs` are two words to it — so the tolerance is what carries it.
    #[test]
    fn one_misread_character_still_meets_the_words() {
        let title = "Post the day's finished tasks to the team channel";
        let misread = "Post the dav's finished tasks to the team channel";
        let hit = held(&fold(misread), &fold(title));
        assert_eq!(hit, Held { found: true, slipped: true });

        // And the reading that needed nothing forgiven says so, which is what keeps the two greens
        // apart in the evidence.
        assert_eq!(held(&fold(title), &fold(title)), Held { found: true, slipped: false });
    }

    /// The reading that this one came from: a category's key drawn in a monospace face, where the
    /// `l` came back as a `1`. It is seven characters, so the budget below cannot reach it — the
    /// confusable fold is the whole of what makes it green.
    #[test]
    fn a_key_misread_on_a_glyph_the_screen_draws_alike_still_meets_it() {
        assert_eq!(held("medium channe1", "channel"), Held { found: true, slipped: true });
        // The other pair, and the fold going the other way — the expectation carrying the digit and
        // the reading the letter.
        assert_eq!(held("the r0ute", "route"), Held { found: true, slipped: true });
        assert_eq!(held("the route", "r0ute"), Held { found: true, slipped: true });
    }

    /// What the fold does not buy: a key that differs anywhere else is still a different key, however
    /// short it is.
    #[test]
    fn a_key_that_differs_elsewhere_stays_red() {
        assert_eq!(held("medium channe1", "channet"), Held { found: false, slipped: false });
        assert_eq!(held("medium focus", "channel"), Held { found: false, slipped: false });
        // And a lowercase `i` is not in the pairs, so it keeps its own glyph.
        assert_eq!(held("medium channei", "channel"), Held { found: false, slipped: false });
    }

    /// The floor. A short expectation is a word where one character is most of the meaning, and two
    /// values a scenario really tells apart are exactly that far from each other.
    #[test]
    fn a_short_expectation_forgives_nothing() {
        assert_eq!(held("gore", "core"), Held { found: false, slipped: false });
        // Long enough, and the same single slip is met.
        assert_eq!(
            held("still to be taken", "still to be token"),
            Held { found: true, slipped: true }
        );
    }

    /// The budget is one character over the whole expectation, so a reading that went wrong twice is
    /// a shot for a person rather than a green.
    #[test]
    fn two_slips_are_not_forgiven() {
        assert_eq!(
            held("the boavd is navrowed", "the board is narrowed"),
            Held { found: false, slipped: true }
        );
    }

    /// Counted in characters and not in words, because the screen under test is also read in
    /// Japanese, where the fold leaves a title with no spaces to count.
    #[test]
    fn the_tolerance_reaches_a_language_the_fold_leaves_unspaced() {
        let title = fold("絞り込んだあとに板へ残る仕事");
        let misread = fold("絞り込んだあとに版へ残る仕事");
        assert!(!title.contains(' '), "the fold leaves this one word");
        assert_eq!(held(&misread, &title), Held { found: true, slipped: true });
    }

    /// The reading that started this, taken off the reader itself: one shot of a terminal pane,
    /// where the pane broke `before` across two rows **and** the reader ran `the run` together
    /// inside the row above. Neither is a letter got wrong, and together they are two more than the
    /// budget can carry — which is how a line plainly on the screen came back absent.
    #[test]
    fn a_line_the_reader_respaced_is_still_the_line_that_was_typed() {
        let shot = fold(
            "Greenhouse project\n\
             admin@Manageds-Virtual-Machine waterside o SCENARIO the\n\
             terminal of\n\
             therun be\n\
             fore\n\
             zsh: command not found: SCENARIO",
        );
        let expected = fold("SCENARIO the terminal of the run before");
        assert_eq!(held(&shot, &expected), Held { found: false, slipped: true });
        assert_eq!(
            held_whatever_the_spacing(&shot, &expected),
            Held { found: true, slipped: false }
        );
    }

    /// A wrap on its own, which the budget did carry — and should stop paying for. Met on the
    /// letters, the shot needs nothing forgiven, so what the budget is for is still there.
    #[test]
    fn a_wrap_no_longer_spends_the_budget_a_misread_needs() {
        let shot = fold("SCENARIO the terminal of the run be\nfore");
        let expected = fold("SCENARIO the terminal of the run before");
        assert_eq!(held(&shot, &expected), Held { found: true, slipped: true });
        assert_eq!(
            held_whatever_the_spacing(&shot, &expected),
            Held { found: true, slipped: false }
        );

        // And the budget, now unspent, carries the misread on the same line that it is for.
        let with_a_slip = fold("SCENARIO the terminal of tho run be\nfore");
        assert_eq!(held(&with_a_slip, &expected), Held { found: false, slipped: true });
        assert_eq!(
            held_whatever_the_spacing(&with_a_slip, &expected),
            Held { found: true, slipped: true }
        );
    }

    /// What the reader owes for the tolerance above: the two halves of a wrapped word have to come
    /// back next to each other. Anything put between them is a row of the screen standing in the
    /// middle of a word, and no reading of the letters can take it out again — which is why a row
    /// only a quarter of the shot was read for goes in the gap it fills rather than at the end of
    /// the reading (`scripts/screen.swift`).
    #[test]
    fn a_row_dropped_between_the_halves_of_a_wrap_puts_the_word_out_of_reach() {
        let expected = fold("SCENARIO this second line went by the press beside the box");
        let in_order = fold("SCENARIO this second line went by the pre\nss beside the box");
        assert_eq!(
            held_whatever_the_spacing(&in_order, &expected),
            Held { found: true, slipped: false }
        );

        let parted = fold(
            "SCENARIO this second line went by the pre\n\
             zsh: command not found: SCENARIO\n\
             ss beside the box",
        );
        assert_eq!(
            held_whatever_the_spacing(&parted, &expected),
            Held { found: false, slipped: true }
        );
    }

    /// Taking the spaces out is not a second chance at the letters: a line that is not on the shot
    /// is not on either reading of it.
    #[test]
    fn a_line_that_was_never_there_is_not_found_by_respacing_it() {
        let shot = fold("admin@host waterside % SCENARIO the terminal of the run be\nfore");
        assert_eq!(
            held_whatever_the_spacing(&shot, &fold("SCENARIO the terminal of the run beside")),
            Held { found: false, slipped: true }
        );
    }

    /// Which way the looseness leans. The same tolerance that finds a misread title on a step saying
    /// it should be there finds it on a step saying it should be gone — so it can red a run and never
    /// green one on a screen nobody stood up.
    #[test]
    fn a_forgiven_reading_counts_against_a_step_that_wanted_the_card_gone() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SCENARIO — nobody holds it }
    as: nobodys
  - type: assert
    domain: task
    op: narrowed
    with: { target: nobodys, present: false }
"#;
        let s = load(yaml);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-slip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| Ok(reading("SCENARIO — nobodv holds it")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(!outcome.passed, "the card is still on screen, misread or not");
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.found, Some(true));
        assert!(rec.slipped, "and the evidence says the words met on a forgiven character");

        let manifest = write_manifest(&dir, &s, &[], &outcome).expect("manifest");
        let text = std::fs::read_to_string(manifest).unwrap();
        assert!(text.contains("\"slipped\":true"), "got: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_capture_failure_aborts_the_walk() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = walk(
            &s,
            &dir,
            |_, _| Err("no screen".to_string()),
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("step 1") && err.contains("no screen"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every step is handed over, the first one included, and each hand-over comes before that
    /// step's shot exists — so nothing is ever captured off a screen nobody was asked to stand up.
    #[test]
    fn every_step_is_handed_over_before_it_is_shot() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let handed: RefCell<Vec<(usize, &'static str, usize)>> = RefCell::new(Vec::new());
        let shots: RefCell<usize> = RefCell::new(0);
        let outcome = walk(
            &s,
            &dir,
            |_, p| {
                *shots.borrow_mut() += 1;
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("me-ai board\nSEED")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |b| {
                // The shot count taken at the hand-over says which side of the capture it fell on:
                // step `i` is handed over with `i` shots on disk, never `i + 1`.
                handed.borrow_mut().push((b.index, b.kind, *shots.borrow()));
                assert!(!b.instruction.is_empty(), "a step is handed over as a sentence to carry out");
                Ok(())
            },
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert_eq!(outcome.records.len(), 3);
        assert_eq!(
            *handed.borrow(),
            vec![(0, "action", 0), (1, "action", 1), (2, "assert", 2)],
            "one hand-over per step, from the first, each before its own shot"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The one step nobody at the screen carries out. The app is put through a run of its own before
    /// the step is handed over, and the order is the whole of it: handed the step first, the operator
    /// would be asked to confirm a new window while still standing in front of the old one.
    #[test]
    fn the_app_is_run_again_before_that_step_is_handed_over() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
  - type: action
    domain: store
    op: run-again
"#);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let done: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let outcome = walk(
            &s,
            &dir,
            |_, p| {
                done.borrow_mut().push("shot".to_string());
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |b| {
                done.borrow_mut().push(format!("handed {}", b.index));
                Ok(())
            },
            || {
                done.borrow_mut().push("ran again".to_string());
                Ok(())
            },
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert_eq!(
            *done.borrow(),
            vec!["handed 0", "shot", "ran again", "handed 1", "shot"],
            "the app is started again for that step alone, and before it is handed over"
        );
        assert_eq!(outcome.records[1].op, "run-again", "and the step is recorded like any other");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent taken away is taken by the harness, before the step is handed over — the operator is
    /// told it has gone rather than asked to take it — and for that step alone.
    #[test]
    fn an_agent_is_taken_away_before_its_step_is_handed_over() {
        let s = load(r#"
id: x
title: y
given:
  - type: action
    domain: workspace
    op: can-start
    with: { count: 2 }
steps_gui:
  - type: action
    domain: workspace
    op: show-face
    with: { face: workspace }
  - type: action
    domain: workspace
    op: take-away
    with: { command: codex }
"#);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let done: RefCell<Vec<String>> = RefCell::new(Vec::new());
        walk(
            &s,
            &dir,
            |_, p| {
                done.borrow_mut().push("shot".to_string());
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |b| {
                done.borrow_mut().push(format!("handed {}", b.index));
                Ok(())
            },
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |command| {
                done.borrow_mut().push(format!("took {command}"));
                Ok(())
            },
        )
        .expect("walk");

        assert_eq!(*done.borrow(), vec!["handed 0", "shot", "took codex", "handed 1", "shot"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A machine that still answers for the name ends the walk there: every step after it would be
    /// reading an agent that had not gone.
    #[test]
    fn an_agent_that_will_not_go_aborts_the_walk() {
        let s = load(r#"
id: x
title: y
given:
  - type: action
    domain: workspace
    op: can-start
    with: { count: 2 }
steps_gui:
  - type: action
    domain: workspace
    op: take-away
    with: { command: codex }
"#);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-take-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let err = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Err("the operator's install answers for it".to_string()),
        )
        .unwrap_err();

        assert!(err.contains("step 1") && err.contains("codex"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The other order, and the reason there are two. Here the operator is the one who ends the app,
    /// so the step is handed over first and the app brought back after — before the shot, because a
    /// shot is aimed at a pid and an app that has gone has none. The answer that stays is not a way
    /// out at all and nothing is restarted for it.
    #[test]
    fn the_app_is_brought_back_after_the_operator_sends_it_out_the_door() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: store
    op: answer-quit
    with: { answer: cancel }
  - type: action
    domain: store
    op: answer-quit
    with: { answer: leave }
  - type: action
    domain: store
    op: quit
    with: { asks: false }
given:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
"#);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-quit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let done: RefCell<Vec<String>> = RefCell::new(Vec::new());
        walk(
            &s,
            &dir,
            |_, p| {
                done.borrow_mut().push("shot".to_string());
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |b| {
                done.borrow_mut().push(format!("handed {}", b.index));
                Ok(())
            },
            || {
                done.borrow_mut().push("ran again".to_string());
                Ok(())
            },
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert_eq!(
            *done.borrow(),
            vec![
                "handed 0",
                "shot",
                "handed 1",
                "ran again",
                "shot",
                "handed 2",
                "ran again",
                "shot",
            ],
            "the app comes back after the step that ended it, and only for the steps that end it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An app that would not come up again ends the walk there. Every step after it would be shot
    /// against nothing running, and those shots would read on the manifest like any others.
    #[test]
    fn an_app_that_will_not_start_again_aborts_the_walk() {
        let s = load(r#"
id: x
title: y
steps_gui:
  - type: action
    domain: store
    op: run-again
  - type: assert
    domain: workspace
    op: frames
    with: { count: 0, empty: 1 }
"#);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-again-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let shots: RefCell<usize> = RefCell::new(0);
        let err = walk(
            &s,
            &dir,
            |_, p| {
                *shots.borrow_mut() += 1;
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Err("no window came up".to_string()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(err.contains("step 1") && err.contains("no window came up"), "got: {err}");
        assert_eq!(*shots.borrow(), 0, "nothing was shot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A hand-over that cannot be made is an execution failure, not a nod — and it fails at the
    /// first step, before any shot: were it swallowed, the run would shoot whatever screen was left
    /// standing and file it as evidence of steps nobody carried out.
    #[test]
    fn a_hand_over_failure_aborts_the_walk_before_the_first_shot() {
        let s = load(SCENARIO);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-step-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let shots: RefCell<usize> = RefCell::new(0);
        let err = walk(
            &s,
            &dir,
            |_, p| {
                *shots.borrow_mut() += 1;
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| Ok(reading("")),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Err("nobody is watching".to_string()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("step 1") && err.contains("nobody is watching"), "got: {err}");
        assert_eq!(*shots.borrow(), 0, "nothing was shot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A road whose last step asks the store something no screen draws.
    const OFF_THE_STORE: &str = r#"
id: sample-store
title: The bytes an ingest kept, which no screen draws
steps_gui:
  - type: action
    domain: store
    op: open-settings
  - type: assert
    domain: store
    op: blobs
    with: { count: 1 }
"#;

    /// The table is what decides where an assert goes, and it holds only what no surface draws. A
    /// slot a reader can see stays the screen's — a road that read the store for that would be
    /// checking the build's records against themselves.
    #[test]
    fn only_what_no_screen_draws_is_read_off_the_store() {
        assert!(reads_the_store(Domain::Store, "blobs"));
        assert!(!reads_the_store(Domain::Store, "avatar"), "a slot on screen is OCR's or an eye's");
        assert!(!reads_the_store(Domain::Task, "listed"));
        assert!(
            !step_reads_the_store(&Step::Action {
                domain: Domain::Store,
                op: "blobs".to_string(),
                with: Args::new(),
                bind: None,
                window: None,
            }),
            "an action is never read as an assert, however it is written",
        );
    }

    /// The step nothing draws, closed by the store rather than by the shot: it never reaches the
    /// reader, it carries what the store said, and its shot is kept beside it all the same.
    #[test]
    fn an_assert_nothing_draws_is_closed_by_reading_the_store() {
        let s = load(OFF_THE_STORE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let asked: RefCell<usize> = RefCell::new(0);
        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a step read off the store is never sent to OCR"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            |_| {
                *asked.borrow_mut() += 1;
                Ok((true, "the store holds 1 blob file(s) (expected 1, as expected)".to_string()))
            },
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed);
        assert_eq!(*asked.borrow(), 1, "asked once, for the one step on the table");
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Read);
        assert_eq!(rec.found, None, "nothing was looked for on the shot");
        assert!(rec.told.as_deref().unwrap().contains("1 blob file"), "got: {:?}", rec.told);
        assert!(
            dir.join(&rec.screenshot).exists(),
            "the screen it was read beside is evidence too",
        );

        let manifest = write_manifest(&dir, &s, &[], &outcome).expect("manifest");
        let text = std::fs::read_to_string(manifest).unwrap();
        assert!(text.contains("\"verdict\":\"read\""), "got: {text}");
        assert!(text.contains("\"told\":\"the store holds 1 blob"), "got: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// And a store that says otherwise reddens the run, the way a missing word on a shot does — the
    /// whole point of the reading is that it is a gate and not a note for somebody to close.
    #[test]
    fn a_store_that_says_otherwise_reds_the_run() {
        let s = load(OFF_THE_STORE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-read-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a step read off the store is never sent to OCR"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            |_| Ok((false, "the store holds 0 blob file(s) (expected 1, MISMATCH)".to_string())),
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(!outcome.passed, "the reading is a gate, not a note");
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Fail);
        assert!(rec.told.as_deref().unwrap().contains("MISMATCH"), "got: {:?}", rec.told);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A store that could not be read at all is an execution failure, not a red step: the run has
    /// nothing to say about the state it was sent to ask about.
    #[test]
    fn a_store_that_cannot_be_read_aborts_the_walk() {
        let s = load(OFF_THE_STORE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-read-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let err = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a step read off the store is never sent to OCR"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            |_| Err("the binary would not run".to_string()),
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(err.contains("step 2") && err.contains("would not run"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A road that presses start twice on one automation: once where the road says the app turns the
    /// press away, and once where it should take it.
    const STARTS: &str = r#"
id: sample-start
title: A press the app turns away, and one it takes
given:
  - { type: action, domain: automation, op: create, with: { name: SEED }, as: auto }
steps_gui:
  - type: action
    domain: automation
    op: start
    with: { target: auto, refused: workspace_closed }
  - type: action
    domain: workspace
    op: show-face
    with: { face: workspace }
  - type: action
    domain: automation
    op: start
    with: { target: auto }
    as: run
"#;

    /// A counter that answers the counts it was given, one per call, and fails the test when it is
    /// asked more often than that.
    fn counting(counts: &[usize]) -> impl FnMut(&Step) -> Result<usize, String> + '_ {
        let mut next = counts.iter();
        move |_: &Step| Ok(*next.next().expect("asked to count more often than the road presses start"))
    }

    fn walk_starts(dir: &Path, counts: &[usize]) -> WalkOutcome {
        let s = load(STARTS);
        walk(
            &s,
            dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("no step on this road is read off the shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            counting(counts),
            unheard,
            |_| Ok(()),
        )
        .expect("walk")
    }

    /// Only `automation start` is a press the store judges, and it takes the road's `refused:` as
    /// the answer that no run comes of it.
    #[test]
    fn only_the_press_that_starts_a_run_is_counted_in_the_store() {
        let start = |with: Args| Step::Action {
            domain: Domain::Automation,
            op: "start".to_string(),
            with,
            bind: None,
            window: None,
        };
        assert_eq!(starts_a_run(&start(Args::new())), Some(true));
        let mut refused = Args::new();
        refused.insert("refused".to_string(), "workspace_closed".into());
        assert_eq!(starts_a_run(&start(refused)), Some(false));
        let mut waits = Args::new();
        waits.insert("waits".to_string(), true.into());
        assert_eq!(starts_a_run(&start(waits)), Some(false), "a start that waits opens no run");
        assert!(step_reads_the_store(&start(Args::new())), "a road with no world cannot count runs");
        assert_eq!(
            starts_a_run(&Step::Action {
                domain: Domain::Automation,
                op: "start-from-list".to_string(),
                with: Args::new(),
                bind: None,
                window: None,
            }),
            None,
        );
    }

    /// The red this was written for: start pressed, the app turned it away, and nothing on the screen
    /// any assert asks about says so. The store holding no new run is what reds the step.
    #[test]
    fn a_start_that_raised_no_run_reds_the_run() {
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-start-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        // The refused press: none before, none after. The second press: still none after it.
        let outcome = walk_starts(&dir, &[0, 0, 0, 0]);

        assert!(!outcome.passed, "a start that raised no run is not green");
        let refused = &outcome.records[0];
        assert_eq!(refused.verdict, Verdict::Read, "the press the road says is refused raised none, as expected");
        let pressed = &outcome.records[2];
        assert_eq!(pressed.verdict, Verdict::Fail);
        let told = pressed.told.as_deref().unwrap();
        assert!(told.contains("no run was started") && told.contains("MISMATCH"), "got: {told}");

        let manifest = write_manifest(&dir, &load(STARTS), &[], &outcome).expect("manifest");
        let text = std::fs::read_to_string(manifest).unwrap();
        assert!(text.contains("\"passed\":false"), "got: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same road with the press taken: one run more after it than before, and the run is green.
    /// The count before is taken ahead of the hand-over, and the count after once the step is shot.
    #[test]
    fn a_start_that_raised_a_run_is_green_and_is_counted_around_the_press() {
        let s = load(STARTS);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-start-green-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let order: RefCell<Vec<&str>> = RefCell::new(Vec::new());
        let counts = RefCell::new([0usize, 0, 0, 1].into_iter());
        let outcome = walk(
            &s,
            &dir,
            |_, p| {
                order.borrow_mut().push("shot");
                std::fs::write(p, b"fake-png").map_err(|e| e.to_string())
            },
            |_| unreachable!("no step on this road is read off the shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| {
                order.borrow_mut().push("hand");
                Ok(())
            },
            || Ok(()),
            nothing_to_read,
            |_| {
                order.borrow_mut().push("count");
                Ok(counts.borrow_mut().next().expect("counted twice per press"))
            },
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed);
        assert_eq!(outcome.records[2].verdict, Verdict::Read);
        assert!(outcome.records[2].told.as_deref().unwrap().contains("0 run(s) before the press and 1 after"));
        assert_eq!(
            *order.borrow(),
            ["count", "hand", "shot", "count", "hand", "shot", "count", "hand", "shot", "count"],
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A press the road says is refused is red when a run comes of it anyway.
    #[test]
    fn a_refused_start_that_raised_a_run_reds_the_run() {
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-start-leak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk_starts(&dir, &[0, 1, 1, 2]);

        assert!(!outcome.passed);
        assert_eq!(outcome.records[0].verdict, Verdict::Fail);
        assert_eq!(outcome.records[2].verdict, Verdict::Read);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A store the runs could not be counted in is an execution failure, the way any other reading
    /// of it is.
    #[test]
    fn runs_that_cannot_be_counted_abort_the_walk() {
        let s = load(STARTS);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-start-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let err = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("no step on this road is read off the shot"),
            nothing_on_the_tree,
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            |_| Err("the binary would not run".to_string()),
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(err.contains("step 1") && err.contains("would not run"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The road this was found on. Its start now waits (`waits: true`): the one task its role would
    /// take is held back, so the launch opens and no run does. Whatever the screen read, the store
    /// holding a new run reds it — the task was taken while it should have been held.
    #[test]
    fn the_waiting_launch_road_is_red_when_its_start_raises_a_run() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("verification/")
            .join("scenarios/follow-a-waiting-run-to-the-value-that-holds-it.yaml");
        let s = load(&std::fs::read_to_string(path).expect("the road"));
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-start-road-{}", std::process::id()));

        for (after, green) in [(0usize, true), (1, false)] {
            let _ = std::fs::remove_dir_all(&dir);
            let mut asked = 0;
            let outcome = walk(
                &s,
                &dir,
                |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
                |_| Ok(reading("")),
                |_, _| Ok(reading("")),
                || Ok(reading("")),
                |_| Ok(()),
                || Ok(()),
                nothing_to_read,
                |_| {
                    asked += 1;
                    Ok(if asked % 2 == 0 { after } else { 0 })
                },
                unheard,
                |_| Ok(()),
            )
            .expect("walk");

            let start = outcome
                .records
                .iter()
                .find(|r| r.domain == "automation" && r.op == "start")
                .expect("the road presses start");
            let want = if green { Verdict::Read } else { Verdict::Fail };
            assert_eq!(start.verdict, want, "told: {:?}", start.told);
            if !green {
                assert!(!outcome.passed, "a start that took the held task is not green");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The action build road reads its steps' names off a screen that also draws the action's own
    /// name. A seed named after a step the road deletes is read as still drawn, and one named after a
    /// step the road adds is read as drawn before it is, so no word a reading of that road looks for
    /// stands in the name the road opens on.
    #[test]
    fn the_action_build_road_seeds_a_name_holding_none_of_the_words_it_reads() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("verification/")
            .join("scenarios/build-what-an-action-holds-on-its-own-screen.yaml");
        let s = load(&std::fs::read_to_string(path).expect("the road"));
        let seeds: Vec<String> = s
            .given
            .iter()
            .filter_map(|st| match st {
                Step::Action { with, .. } => arg_str(with, "name").map(fold),
                _ => None,
            })
            .collect();
        assert!(!seeds.is_empty(), "the road opens on a named action");

        let ins = Instructor::new();
        let words: Vec<String> =
            s.steps(Driver::Gui).iter().filter_map(|st| ins.expectation(st)).map(|e| fold(&e.text)).collect();
        assert!(!words.is_empty(), "the road reads words off the picture");
        for seed in &seeds {
            for word in &words {
                assert!(
                    !held_whatever_the_spacing(seed, word).found,
                    "the seed {seed:?} holds {word:?}, which the road reads off the picture"
                );
            }
        }
    }

    /// A road whose assert is of a row in a column narrow enough to draw the name cut.
    const OFF_THE_TREE: &str = r#"
id: sample-tree
title: A name the rail draws cut, which the tree carries whole
steps_gui:
  - type: action
    domain: workspace
    op: show-face
    with: { face: workspace }
  - type: assert
    domain: files
    op: listed
    with: { name: grafting.md, section: tree }
"#;

    /// The road the narrowing is for: a name the road says is **not** on one list, while the same
    /// name stands somewhere else on the same screen.
    const NOT_ON_THAT_LIST: &str = r#"
id: sample-elsewhere
title: A name on the screen, and not on the list being asked about
steps_gui:
  - type: action
    domain: workspace
    op: show-face
    with: { face: workspace }
  - type: assert
    domain: files
    op: listed
    with: { name: sieving.md, section: staged, present: false }
"#;

    const OFF_THE_MENU: &str = r#"
id: sample-menu
title: The bar above the app, in the language the reader picked
steps_gui:
  - type: action
    domain: store
    op: set-language
    with: { language: ja }
  - type: assert
    domain: store
    op: menu-reads
    with: { shows: "編集" }
"#;

    /// The bar is read off the app rather than off the shot, and off the app rather than off a
    /// window's tree: the two tables are separate because what they answer for is.
    #[test]
    fn the_menu_bar_is_read_off_the_app_and_nothing_else_is() {
        assert!(reads_the_menu(Domain::Store, "menu-reads"));
        assert!(!reads_the_menu(Domain::Files, "listed"), "a rail is on the window");
        assert!(!reads_the_tree(Domain::Store, "menu-reads"), "the bar is on no window");
    }

    /// A word on the bar and nowhere on the window: the shot reads as a screen without it, the bar
    /// says it is there, and the step is green off the bar. The shot is taken and the listing filed
    /// beside it all the same.
    #[test]
    fn a_word_on_the_menu_bar_is_read_off_the_bar() {
        let s = load(OFF_THE_MENU);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a word read off the bar is never sent to the reader"),
            nothing_on_the_tree,
            || Ok(reading("AXMenuBarItem\t編集\nAXMenuItem\t編集\tカット")),
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed, "the heading is on the bar the app draws");
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Pass);
        assert!(dir.join("02-assert-store-menu-reads.png").exists(), "the shot is still filed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bar that cannot be read at all is an execution failure, not a red step — the run has
    /// nothing to say about the word it was sent to look for.
    #[test]
    fn a_menu_bar_that_cannot_be_read_aborts_the_walk() {
        let s = load(OFF_THE_MENU);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-menuerr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let err = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a word read off the bar is never sent to the reader"),
            nothing_on_the_tree,
            || Err("the app answered with no menu bar".to_string()),
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(err.contains("step 2") && err.contains("no menu bar"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The table is what decides where an assert is read, and it holds only a name the space around
    /// it can draw cut. Everything else stays the shot's — a name read off the tree where a picture
    /// would answer is the build saying what it meant to draw.
    #[test]
    fn only_a_name_its_space_can_elide_is_read_off_the_tree() {
        assert!(reads_the_tree(Domain::Files, "listed"));
        assert!(reads_the_tree(Domain::Workspace, "label"), "a row is as wide as the pane under it");
        assert!(!reads_the_tree(Domain::Files, "reading"), "what an open file draws is the shot's");
        assert!(!reads_the_tree(Domain::Workspace, "pane"), "a session is drawn out in the pane body");
        assert!(!reads_the_tree(Domain::Task, "listed"), "a card is drawn with room for its title");
    }

    /// The row whose name the rail drew cut: the reader returns `grafti` and would go red on it,
    /// the tree carries `grafting.md`, and the step is green off the tree. The shot is taken and the
    /// listing filed beside it all the same — the picture is what an eye reads the step back from.
    #[test]
    fn a_name_a_column_drew_cut_is_read_off_the_tree() {
        let s = load(OFF_THE_TREE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let asked: RefCell<Vec<(Option<String>, Option<String>)>> = RefCell::new(Vec::new());
        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a row read off the tree is never sent to the reader"),
            |window, within| {
                asked.borrow_mut().push((window.map(str::to_string), within.map(str::to_string)));
                Ok(reading("AXRow\tgrafting.md\t504 379 123 22"))
            },
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed, "the whole name is on the tree, however the rail drew it");
        assert_eq!(
            *asked.borrow(),
            vec![(None, Some("files__list--tree".to_string()))],
            "asked once, at the window the shot was aimed at and at the section the road named",
        );
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Pass);
        assert_eq!(rec.found, Some(true));
        assert!(dir.join(&rec.screenshot).exists(), "the shot is evidence either way");
        let kept =
            std::fs::read_to_string(dir.join("02-assert-files-listed.txt")).expect("the listing");
        assert!(kept.contains("AXRow"), "the listing is filed as the tool gave it — got: {kept}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The caution is for the step that will be read off its shot, and for the half of it that a
    /// photograph can miss: a card cut off at the window's bottom edge is drawn and unreadable at
    /// once. Its absent half needs none — a line the window cut is a line the shot does not read,
    /// which is the answer that step wanted anyway — and a reading taken off the window's own
    /// listing needs none either, since that listing carries what the window cut.
    #[test]
    fn what_is_to_be_read_off_a_shot_is_asked_for_whole() {
        let present = Expectation { text: "SCENARIO SEED".to_string(), present: true };
        let absent = Expectation { text: "SCENARIO SEED".to_string(), present: false };
        assert!(
            bring_it_into_the_window(false, &present)
                .is_some_and(|said| said.contains("fully into the window")),
            "a step read off its shot asks for the whole of what it reads",
        );
        assert!(bring_it_into_the_window(false, &absent).is_none(), "an absence is not cut into");
        assert!(bring_it_into_the_window(true, &present).is_none(), "the listing carries it whole");
    }

    /// The failure the narrowing was written for: a `present: false` step reded a screen that was
    /// right, because the name it asked after stood somewhere else on the same window — the rail's
    /// own list of what changed, and git's reply in the pane behind the panel — both on one release
    /// run. The listing is of the list the road named, so the screen answers the question that was
    /// asked.
    #[test]
    fn an_absence_is_read_off_the_list_the_road_named() {
        let s = load(NOT_ON_THAT_LIST);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a row read off the tree is never sent to the reader"),
            |_, within| {
                Ok(match within {
                    // The list the road is asking about holds nothing but the line saying so.
                    Some("gitpanel__list--staged") => reading("AXStaticText\tNothing is staged yet."),
                    // The window whole holds the name, on a list nobody asked about. A walk that
                    // read this would red the step.
                    _ => reading("AXRow\tsieving.md\t20 300 120 22"),
                })
            },
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(outcome.passed, "the name is not on the list the road named");
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Pass);
        assert_eq!(rec.found, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// And the other half of that narrowing: the box is drawn only while it has something to hold, so
    /// the list a road asks an absence of is often not on the screen at all — the staged list once
    /// what was staged has been recorded, the list of changes in a folder that is no repository. The
    /// tool refuses, a person driving a screen wants that refusal, and a step asking whether a name is
    /// on that list has been answered by it.
    #[test]
    fn a_box_that_is_not_drawn_is_a_list_the_name_is_not_on() {
        let said = "`screen find` failed: screen: no part of the window is drawn under \
                    gitpanel__list--staged";
        let read = a_refusal_as_a_reading(Refused { code: Some(NOTHING_TO_LIST), said: said.into() })
            .expect("nothing to list is an answer, not a failure");
        assert_eq!(read.text, "", "nothing was listed, so no name is on it");
        assert!(read.raw.contains("gitpanel__list--staged"), "what the tool said is the evidence");
        assert!(
            !held_whatever_the_spacing(&read.text, &fold("alpha.md")).found,
            "which is what a `present: false` step asked",
        );
        assert!(
            a_refusal_as_a_reading(Refused { code: Some(1), said: "no such window".into() }).is_err(),
            "every other refusal is still a failure",
        );
        assert!(
            a_refusal_as_a_reading(Refused { code: None, said: "could not run swift".into() }).is_err(),
            "and so is an end no code stands for",
        );
    }

    /// And the half that keeps it a reading: a row the face is not drawing is on neither the shot nor
    /// the tree, so the step goes red where a road said it should be there.
    #[test]
    fn a_row_the_tree_does_not_carry_still_reds_the_run() {
        let s = load(OFF_THE_TREE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-notree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let outcome = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a row read off the tree is never sent to the reader"),
            |_, _| Ok(reading("AXRow\tpruning.md\t504 357 123 22")),
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .expect("walk");

        assert!(!outcome.passed);
        let rec = outcome.records.iter().find(|r| r.kind == "assert").unwrap();
        assert_eq!(rec.verdict, Verdict::Fail);
        assert_eq!(rec.found, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tree that cannot be read at all is an execution failure, not a red step — the run has
    /// nothing to say about the row it was sent to look for.
    #[test]
    fn a_tree_that_cannot_be_read_aborts_the_walk() {
        let s = load(OFF_THE_TREE);
        let dir = std::env::temp_dir().join(format!("amenbo-verify-gui-treeerr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let err = walk(
            &s,
            &dir,
            |_, p| std::fs::write(p, b"fake-png").map_err(|e| e.to_string()),
            |_| unreachable!("a row read off the tree is never sent to the reader"),
            |_, _| Err("the window answered with nothing".to_string()),
            nothing_on_the_menu,
            |_| Ok(()),
            || Ok(()),
            nothing_to_read,
            nothing_started,
            unheard,
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(err.contains("step 2") && err.contains("answered with nothing"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
