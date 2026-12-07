//! amenbo-scenario — the schema and validating loader for pre-distribution
//! verification scenarios.
//!
//! A scenario is one declarative YAML file: what is being proved, stated once as the `title`,
//! and the way there written per driver. `steps_cli` is the road the CLI driver
//! (`verification/cli`) walks as shipped-binary invocations; `steps_gui` is the one the mac GUI
//! harness (`verification/gui`) walks as screen instructions. The Linux OCR harness
//! (`scripts/docker/gui-e2e.sh`) is fed the card title its host launcher (`make verify-gui-linux`)
//! resolves through this crate's JSON face (the `emit` bin), since that container carries no
//! toolchain to read the YAML itself. Nothing here knows about a command line or a pixel.
//!
//! Steps having an owner is what says which drivers run the file: a list with steps in it is that
//! driver's to carry, an empty one is a road it is not asked to walk. There is no separate
//! declaration to disagree with the steps.
//!
//! Two layers of checking, both surfaced as clear failures:
//!   * [`load_str`] / [`load_file`] — the YAML must parse into the typed model. A key nothing takes
//!     is named rather than dropped, on the scenario by `deny_unknown_fields` and on a step by
//!     [`RawStep`], which gathers the leftovers the attribute cannot reach.
//!   * [`Scenario::validate`] — the semantic pass, run over each driver's steps on its own:
//!     known ops only, required args present, each arg of the type its op takes, and every
//!     `target:` resolving to an earlier `as:` binding in the same list.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// A whole scenario: one goal, under an id and a human title, and the ordered steps each driver
/// takes to reach it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Stable kebab-case identifier, unique across the scenario set.
    pub id: String,
    /// One-line human description of what the scenario proves.
    pub title: String,
    /// Optional longer prose (rationale, preconditions).
    #[serde(default)]
    pub description: Option<String>,
    /// The world that has to be standing before any road is walked — the records a road takes for
    /// granted and does not make: a project that is already there, a folder already linked, a device
    /// already set up to report somewhere. Written as actions, and left to the driver
    /// to stand up before it starts, so an operator reads what a screen needs rather than guessing
    /// it. What it may not carry is the screen's own moves: those are what a road is for, and a
    /// premise that carried them would verify itself.
    #[serde(default)]
    pub given: Vec<Step>,
    /// The road the CLI driver walks. Empty means the CLI is not asked to walk one.
    #[serde(default)]
    pub steps_cli: Vec<Step>,
    /// The road the GUI harnesses walk — written on its own because a screen's road is a different
    /// shape, not a rendering of the CLI's. Linking a folder to a project is one command to type and
    /// three things to do on screen; written once for both, one of the two comes out bent.
    #[serde(default)]
    pub steps_gui: Vec<Step>,
}

/// A driver a scenario can be run through — the harnesses that map the one goal to their world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Driver {
    /// `verify-cli` / `verify-all`: drives the shipped binary and judges `--json`.
    Cli,
    /// `verify-gui`: renders the scenario as a screen checklist, judged by OCR (the mac harness, and
    /// the Linux container the same card is passed into).
    Gui,
}

impl Driver {
    /// Both drivers, in the order a report names them.
    pub const ALL: [Driver; 2] = [Driver::Cli, Driver::Gui];

    /// The wire token, as it is written in a scenario.
    pub fn as_str(self) -> &'static str {
        match self {
            Driver::Cli => "cli",
            Driver::Gui => "gui",
        }
    }

    /// The key this driver's steps are written under, for a message that has to name it.
    pub fn steps_key(self) -> &'static str {
        match self {
            Driver::Cli => "steps_cli",
            Driver::Gui => "steps_gui",
        }
    }
}

/// One step. `type` selects the variant; every step names the [`Domain`] object it
/// touches and the `op` performed on it.
///
/// A key the step does not take is refused rather than dropped, by way of [`RawStep`] — serde has no
/// `deny_unknown_fields` for the variants of an internally tagged enum, so the leftover keys are
/// gathered there and named.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", try_from = "RawStep")]
pub enum Step {
    /// A domain operation that changes state — or, with `refused:` among its args, one the
    /// scenario says Amenbo will turn away.
    Action {
        domain: Domain,
        op: String,
        /// Named arguments for the op. A string value under the key `target` is a
        /// reference to an earlier step's `as:` binding.
        ///
        /// One key is not the op's own: `refused: <error code>` says this operation is expected to
        /// be **rejected**, and names the code it must be rejected with. Then the step is judged
        /// like an assert — the refusal is what passes, going through is what fails, and a refusal
        /// for some other reason fails too, since a guard that turns the operation away for the
        /// wrong reason is not the guard under test.
        #[serde(default)]
        with: Args,
        /// Which of the app's windows this step is carried out in, named by the title drawn in its
        /// bar. See [`Step::window`].
        #[serde(default)]
        window: Option<String>,
        /// Optional binding name so later steps can refer to what this produced.
        #[serde(default, rename = "as")]
        bind: Option<String>,
    },
    /// An expected result about domain state.
    Assert {
        domain: Domain,
        op: String,
        #[serde(default)]
        with: Args,
        /// Which of the app's windows this step is read against. See [`Step::window`].
        #[serde(default)]
        window: Option<String>,
    },
}

/// A step as it is written, before the loader has looked at whether every key on it is one a step
/// takes. The named fields are [`Step`]'s own; `rest` is everything else on the mapping, which is
/// what [`Step`]'s conversion refuses on.
///
/// It exists because the alternative silently loses work: a `refused:` written one level out — beside
/// `with` instead of inside it — was read as no refusal at all, so the step ran as an ordinary one
/// and the road went green on a guard it never reached.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RawStep {
    Action {
        domain: Domain,
        op: String,
        #[serde(default)]
        with: Args,
        #[serde(default)]
        window: Option<String>,
        #[serde(default, rename = "as")]
        bind: Option<String>,
        #[serde(flatten)]
        rest: Args,
    },
    Assert {
        domain: Domain,
        op: String,
        #[serde(default)]
        with: Args,
        #[serde(default)]
        window: Option<String>,
        #[serde(flatten)]
        rest: Args,
    },
}

impl TryFrom<RawStep> for Step {
    type Error = String;

    fn try_from(raw: RawStep) -> Result<Self, Self::Error> {
        match raw {
            RawStep::Action { domain, op, with, window, bind, rest } => {
                refuse_stray_keys(&rest, "an action")?;
                Ok(Step::Action { domain, op, with, window, bind })
            }
            RawStep::Assert { domain, op, with, window, rest } => {
                refuse_stray_keys(&rest, "an assert")?;
                Ok(Step::Assert { domain, op, with, window })
            }
        }
    }
}

/// Refuse the keys a step was written with that a step does not take. `type` is not among them: the
/// tag is taken out before the remainder is gathered.
///
/// The op's own arguments are the common mistake, and they get their own sentence — one level out is
/// exactly where a hand reaches for `refused:` — because "unknown key" alone leaves the writer
/// looking for a typo in a word that is spelled correctly.
fn refuse_stray_keys(rest: &Args, what: &str) -> Result<(), String> {
    let stray: Vec<&str> = rest.keys().map(String::as_str).collect();
    if stray.is_empty() {
        return Ok(());
    }
    let named = stray.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ");
    let hint = if stray.contains(&"refused") {
        " — `refused` is an argument of the op, so it goes under `with:`"
    } else {
        " — an op's arguments go under `with:`"
    };
    Err(format!("{what} step does not take {named}{hint}"))
}

impl Step {
    fn kind(&self) -> Kind {
        match self {
            Step::Action { .. } => Kind::Action,
            Step::Assert { .. } => Kind::Assert,
        }
    }
    fn domain(&self) -> Domain {
        match self {
            Step::Action { domain, .. } | Step::Assert { domain, .. } => *domain,
        }
    }
    fn op(&self) -> &str {
        match self {
            Step::Action { op, .. } | Step::Assert { op, .. } => op,
        }
    }
    fn with(&self) -> &Args {
        match self {
            Step::Action { with, .. } | Step::Assert { with, .. } => with,
        }
    }

    /// Which of the app's windows this step happens in, named by the title drawn in its bar — or
    /// `None` for the app's one window, which is what a road says by saying nothing.
    ///
    /// A screen driver's business alone: the CLI has no windows, and a road written for it carries
    /// none. It sits beside `with` rather than inside it because it is not an argument of the op —
    /// the same op, in either window, is the same operation on the same store; what differs is which
    /// screen it is done on, and which screen the answer is read off.
    ///
    /// Saying nothing is the honest default while an app draws one window, and it stops being a
    /// default the moment it draws two: the tool behind a screen driver refuses to guess, so a road
    /// that has not said which window fails loudly rather than reading whichever one was in front.
    pub fn window(&self) -> Option<&str> {
        match self {
            Step::Action { window, .. } | Step::Assert { window, .. } => window.as_deref(),
        }
    }
}

/// Free-form named arguments. Values stay as YAML so a driver interprets them; the loader
/// only inspects the few keys it validates (`target`, `present`, `ok`, `refused`).
pub type Args = std::collections::BTreeMap<String, serde_yaml::Value>;

/// Which of Amenbo's two number spaces a binding's id lives in — the answer a driver needs before it
/// can hand that id back to Amenbo. Tasks and decisions number independently, so `dimension set` takes
/// the kind code and refuses a bare number; a driver that spelled every binding `AMB-T-n` would file a
/// decision onto whatever task happened to carry the same digits.
///
/// Only the two kinds a road classifies are here. A binding may stand for a project, a folder or an
/// attachment as well, and none of those is a thing an axis is set on, so [`BoundKind::of_domain`]
/// answers `None` for them rather than inventing a third arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundKind {
    Task,
    Decision,
}

impl BoundKind {
    /// The kind an action of this domain binds, or `None` where what it binds is neither. Read off the
    /// domain rather than off the op: every op that binds in `task` binds a task, and the same in
    /// `decision`, so the domain is the whole of the answer and both drivers can take it here.
    pub fn of_domain(domain: Domain) -> Option<BoundKind> {
        match domain {
            Domain::Task => Some(BoundKind::Task),
            Domain::Decision => Some(BoundKind::Decision),
            _ => None,
        }
    }

    /// The id spelled as the reference Amenbo reads it back by (`AMB-T-n` / `AMB-D-n`).
    pub fn spell(self, id: i64) -> String {
        match self {
            BoundKind::Task => format!("AMB-T-{id}"),
            BoundKind::Decision => format!("AMB-D-{id}"),
        }
    }

    /// What an instruction written for a person calls it.
    pub fn noun(self) -> &'static str {
        match self {
            BoundKind::Task => "task",
            BoundKind::Decision => "decision",
        }
    }
}

/// The domain object a step touches. Kept small and closed on purpose — an unknown domain
/// is a scenario bug, not an extension point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Task,
    Decision,
    Comment,
    Project,
    /// A classification axis and its values. The axis and its value are named by the words a user
    /// types — a dimension is reached by name, not by an id an earlier step bound.
    Dimension,
    /// This device's Amenbo itself, rather than anything filed in it: its configuration, the
    /// identity it answers `whoami` with, the build in place — and the store as a whole, which is
    /// what comes out of it (`export`), what is set aside (`backup`), what goes back in (`restore`)
    /// and whether it is sound (`doctor`).
    Store,
    /// A folder and the project its `.amenbo` pointer names — what an AI launched there may reach.
    Folder,
    /// A file or a link hung on a task, a decision or a comment — the one place Amenbo carries bytes.
    Attachment,
    /// The working folder Amenbo is used from, rather than anything in the store: the files a person
    /// has lying there, and the git repository the lint hooks stand in front of the commits of.
    Repo,
    /// Amenbo reached the other way round: a server the host of an AI starts, spoken to over
    /// JSON-RPC rather than typed at. A domain of its own because what a road walks here is the
    /// protocol — a server standing for one folder, the tools it publishes, and what a call through
    /// one comes back with — and none of that is a record in the store.
    Mcp,
    /// The hourly wake-up: the machine's own scheduler starting Amenbo, what Amenbo works out once
    /// it is awake — and the device's consent to any of it, which is the one part of the
    /// tick a person meets on a screen: the band that puts the question across the app, and the
    /// settings row that holds the answer afterwards. A domain of its own because all of it is about
    /// this device's timer and none of it about a record in the store. The wake itself still has
    /// nobody at the keyboard — the caller is the scheduler, the occasion is a calendar day, and
    /// what comes of it leaves through the outbox — while the screen's half decides nothing but
    /// whether that wake is registered at all.
    Tick,
    /// The workspace: the pane an agent is run in, and whether it is a face of the app's one
    /// window or a window of its own. A domain of its own because none of it is a record — a session
    /// is a process, and which window is drawing it is this machine's arrangement of one screen. The
    /// screen's alone, bar one premise: a terminal is what a reader is already typing in, so the
    /// moves here are the operator's and the CLI driver walks none of them. What it does stand up is
    /// the machine underneath — which agents a pane could be opened with (`can-start`) — because that
    /// is settled before the app comes up and is no more a screen than a project already on the board
    /// is.
    Workspace,
    /// The file face: the folder a project is bound to, read from inside Amenbo — what has changed
    /// in it lately, and the tree folded down it. A domain of its own rather than part of
    /// `Terminal`, because none of it is about the pane it is drawn beside: both of its sections
    /// belong to the **project**, and what they say does not change when the pane beside them does.
    ///
    /// The screen's alone. Reading a file at a shell is `cat`, and there is nothing about that
    /// Amenbo is the subject of.
    Files,
    /// Where a project's notifications go: the connections this device can send through, and the
    /// selection a project makes from them. A domain of its own because the two halves are kept in
    /// two places on purpose — the connection on the device, the choosing on the project — and a
    /// road that means to prove one goes where the other says has to walk both.
    ///
    /// **Nothing here posts.** A road that sent would need a channel somebody owns and a relay that
    /// would take it, and a release gate that reached either would be a gate holding a release on
    /// whether a third party answered today. What is walked is everything up to the sending: the
    /// shelf, the selection, and the check that reads the settings without a message leaving.
    Notify,
    /// An automation: the picture agents are walked along, the library of actions placed on it and
    /// the steps inside each — and a run of it.
    ///
    /// **One domain and not two**, though a definition and a run are different rows. What a road
    /// walks is one subject: a definition is built so that it can be started, and a run is read to
    /// see what the definition did. Splitting them would put the halves of every road in two
    /// vocabularies and leave each of them unable to say what it was about.
    ///
    /// **What a step of a run types is not here** (`automation step-out` / `step-done`). Those are
    /// typed inside the terminal a run opened, which this driver has none of — and a run started at
    /// the terminal opens no step, there being no window to draw one in. A road for them waits on the
    /// door that opens a step without a screen.
    Automation,
    /// The phone that reads this store, and the server it reads from in the reader's own Cloudflare
    /// account. A domain of its own because none of it is a record: the server is a
    /// Worker somebody owns, the read code is one code the server holds, and the switch is this
    /// device's.
    ///
    /// **Nothing here stands a server up.** Doing so needs an API token for an account somebody
    /// owns, and a gate that asked for one would hold a release on whose account it was and what it
    /// cost. What is walked is everything before that: where the app is got, which answers on a
    /// device nobody has set anything up on; the refusal that names the one command that makes a
    /// server; and the key never reaching anywhere but a screen. The same line `Notify` draws in
    /// front of sending.
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Action,
    Assert,
}

// ---------------------------------------------------------------------------
// The op registry — the closed vocabulary a scenario may use. The loader fails
// closed: an op not listed here is rejected, so a typo never runs as a no-op.
// Drivers grow this table (and their own mapping) as new ops are needed.
// ---------------------------------------------------------------------------

struct OpSpec {
    kind: Kind,
    domain: Domain,
    op: &'static str,
    /// `with` keys that must be present.
    required: &'static [&'static str],
    /// `with` keys whose value names an earlier `as:` binding. `target` is the usual one, but an op
    /// that joins two objects names both sides, and each has to be checked or a typo on the second
    /// one reaches the driver as a binding that was never produced.
    refs: &'static [&'static str],
    /// `with` keys whose value must be a string when the step carries it — the words the op hands
    /// the binary, rather than the yes/no and the counts it also takes. YAML types an unquoted
    /// scalar by its shape, so a value that happens to look like a number or a date arrives as one
    /// (a SHA of nothing but digits is the case that bit), and the driver only meets it at the far
    /// end of a run. Named here, the lint meets it first.
    strings: &'static [&'static str],
    /// Whether this op may carry an `as:` binding (true only for ops that produce something a
    /// later step can name — an object in the store, or the file a `store` action writes beside it).
    binds: bool,
}

const REGISTRY: &[OpSpec] = &[
    // Actions
    // `project` names the board it lands on, for a world that has to put work in front of a project
    // the run does not itself stand in — a board with a card on it is a different screen from an
    // empty one, and which project it is drawn for is the whole question where a road walks to a
    // named project. Left out, it is the run's own project like everything else.
    // `dimension` / `value` classify it as it is created — the flag the create itself carries, which
    // is a different road from filing the record and classifying it afterwards: what the two name is
    // written in one transaction, so there is no moment where the record exists unclassified.
    // `at` names which of the project's folders the work is done in — a project on two or more
    // folders refuses a create that leaves it out.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "create", required: &["title"], refs: &["project"], strings: &["title", "dimension", "value", "at"], binds: true },
    // The other half of that creation. Between the two the task is on the board and in every listing,
    // out of the mailbox and refused a reservation, so a road that means to hand work over walks this
    // step — and one that reserves has to, or it meets the guard instead. It names the task and
    // nothing else: nobody is being asked to approve it, so there is nothing further for a step to
    // say, and it binds nothing because the task it finishes was bound where it was created.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "finish-creating", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The task side of `decision create-in-pane`, and the same op for the same reason: what a record
    // keeps of the session that made it, and what the band under a pane counts, are both written only
    // where the create ran with the pane's own variables around it. A task filed on the board is
    // neither recorded nor counted, so a road that means to read either has to say where the line was
    // typed. `shows` names the pane exactly as the decision's twin does.
    //
    // It does **not** finish the creation. A task filed at a shell is a task still being written, the
    // same as one filed anywhere else, and a road that wanted it reservable walks `finish-creating`
    // above like every other.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "create-in-pane", required: &["title", "shows"], refs: &[], strings: &["title", "shows"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "assign", required: &["target", "assignee"], refs: &["target"], strings: &["assignee"], binds: false },
    // A value something other than the road writes, waited for. An automation waiting for a
    // task is asked again only every so often, so a task handed to the AI is reserved some seconds after
    // the hand-over and not at it: the `field` assert right after the move would read the task before the
    // automation had been asked.
    // `seconds` is how long the road gives it, and the wait ends as soon as the value is there. It is an
    // action and not an assert, since it proves nothing — a value that never comes is left for the
    // `field` assert behind it to read.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "wait-field", required: &["target", "field", "equals", "seconds"], refs: &["target"], strings: &["field"], binds: false },
    // Posting binds the comment, since editing, removing and promoting one all name it afterwards.
    // `mentions` names a record whose **number** is written into the text, after the words the step
    // wrote. It is a key rather than something a road spells out because the store issues the number:
    // a scenario knows which record it means and never what that record was numbered, so a road that
    // wants one record's text to carry another's number has no way to type it. What the number is for
    // is a search: a number is asked as a word underneath the record it pins, and that is only visible
    // where some other record has it written in it.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "comment", required: &["target", "text"], refs: &["target", "mentions"], strings: &["text"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Comment, op: "edit", required: &["target", "text"], refs: &["target"], strings: &["text"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Comment, op: "rm", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // Promoting writes a decision, so it carries the same `dimension` / `value` a decision's own
    // create does: an axis the project requires is read here too, and a road that could not answer it
    // could only ever walk the refusal.
    //
    // `actor` names the facet it is typed under, here and at `decision create` — a step that names none
    // is a person's. The AI is the one a saved decision asks to check it before the writing is ended, so
    // a road about that check has to be able to say who saved it.
    OpSpec { kind: Kind::Action, domain: Domain::Comment, op: "promote", required: &["target", "title"], refs: &["target"], strings: &["title", "dimension", "value", "actor"], binds: true },
    // The progress states, each by the command a user reaches for: `status` is the explicit move
    // (and the reserve), `done` / `reopen` / `block` are the three the CLI gives their own verb.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "status", required: &["target", "status"], refs: &["target"], strings: &["status"], binds: false },
    // A task is finished with its report, the way it is rejected with its reason: what was done is
    // written in the same move that closes it, since a closed task is read by nobody afterwards.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "done", required: &["target", "report"], refs: &["target"], strings: &["report"], binds: false },
    // The other terminal. A reason is required by the command, so it is required here: what separates
    // work decided against from work carried out is why, and it is recorded rather than remembered.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "reject", required: &["target", "reason"], refs: &["target"], strings: &["reason"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "reopen", required: &["target"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "block", required: &["target", "reason"], refs: &["target"], strings: &["reason"], binds: false },
    // Editing a task's own fields: `update` sets the ones it names, `clear` takes one back.
    //
    // `at` is the odd one among them. It is written like the others — a word under its own key — but
    // what the word names is a **folder**, one of the folders the task's own project offers, so the
    // driver hands over the path it placed that folder at rather than the word itself. It is also the
    // only field here that another road can take away: unbinding the folder empties it.
    // `role_of` names an automation, and puts the task under the role that automation was born with.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "update", required: &["target"], refs: &["target", "mentions", "role_of"], strings: &["title", "notes", "due", "start", "priority", "at"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "clear", required: &["target", "field"], refs: &["target"], strings: &["field"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "move", required: &["target"], refs: &["target", "project"], strings: &["position"], binds: false },
    // Narrowing a listing that is already drawn, by the words a reader types over it. The words travel
    // as words and not as a line of filter grammar — that grammar splits on whitespace, so a phrase
    // would arrive as its first word alone — and they are ANDed over the record, across every face the
    // word index covers rather than the two a card shows.
    //
    // A screen road alone. A terminal has no listing standing in front of it to narrow: the words and
    // the reading are one command there, which is what `found` walks.
    //
    // What is typed is `words`, or `number_of` naming a record whose **number** is typed instead —
    // one of the two, since they are the one query written two ways (see `takes_a_query`). A number
    // is what a reader types to reach a record they already hold the ref of, and it cannot be written
    // as words: the store issues it, so no scenario knows it in advance. `spelled` is the shape it is
    // typed in — `bare` (`12`) or `hash` (`#12`), both of which the box reads.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "narrow", required: &[], refs: &["number_of"], strings: &["words", "spelled"], binds: false },
    // The same box over the decisions tab, and a separate entry for the reason the panel's three moves
    // are: a road has to say which of the two tabs it is standing on, or it could be walked on either.
    // The side is what the box is read in — a number typed here is a decision's, where the same number
    // typed over the board is a task's.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "narrow", required: &[], refs: &["number_of"], strings: &["words", "spelled"], binds: false },
    // The other narrowing on that same board, and the three moves it takes: the values are opened, some
    // of them are chosen, and they are folded away again. Opening and folding are written as moves of
    // their own rather than left around the choosing, because what the fold gives back is the room the
    // tasks were drawn in — a thing only the shot after it says.
    //
    // A screen road alone, all three. A terminal writes the whole narrowing as one line of grammar it
    // hands the command, so there is nothing standing in front of it to open, and nothing that would
    // take room back by being shut.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "open-filters", required: &[], refs: &[], strings: &[], binds: false },
    // One press, on one value of one axis. A set is composed by repeating it, which is what the axis
    // takes: the values already chosen there stay chosen, and the board is narrowed to their union.
    // Both words are the CLI's own — the axis is a `--filter` key and the value is what that key takes
    // — since the words on screen are each reader's own language, and the pair the two sides share is
    // the one thing a road can be written in.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "choose-filter", required: &["axis", "value"], refs: &[], strings: &["axis", "value"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "close-filters", required: &[], refs: &[], strings: &[], binds: false },
    // The same three on the decisions tab, which has the same panel over a different list. They are
    // separate entries rather than one shared with the board's because a road has to say which of the
    // two tabs it is standing on — a step that named neither could be walked on either and would prove
    // whichever the operator happened to be looking at.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "open-filters", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "choose-filter", required: &["axis", "value"], refs: &[], strings: &["axis", "value"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "close-filters", required: &[], refs: &[], strings: &[], binds: false },
    // Pressing a hit through to the record it points at. The excerpt beside a hit is cut to say where
    // the words are written and never to be read in place of the record, so the press is what the hit
    // is for. The words are named here because a hit has to be standing before there is one to press,
    // and asking for them is the move that draws it.
    //
    // A screen road alone. A terminal prints its hits as text and the reader types the ref it read
    // into `show`, so there is nothing there to press.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "open-hit", required: &["target"], refs: &["target", "number_of"], strings: &["words", "spelled"], binds: false },
    // Onto a smart view, from the row in the sidebar that stands for it. A smart view is a standing
    // selection of tasks and not a project's board, so opening one is a move of its own: what the row
    // says before it is pressed and what the press lands on are two claims about the same view, and
    // only a road that makes the move between them can hold one to the other.
    //
    // A screen road alone. A terminal has no standing selection to press — it writes the selection out
    // as a `--filter` each time it asks, which is what `listed` walks.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "open-view", required: &["view"], refs: &[], strings: &["view"], binds: false },
    // The column down the left of the ledger, at one of its two widths: drawn with its names, or
    // folded to the marks alone. There is no width that takes it away, which is what lets the control
    // live at the column's own foot rather than in the bar over both faces.
    //
    // `names` is the width to end at rather than the press to make, for the reason `files show-as`
    // is: the one control is a toggle, so a road saying "press it" would mean the other width on a
    // face already standing where it wanted.
    //
    // A screen road alone. What a column is drawn at is a thing on a screen, and a terminal has no
    // column to fold.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "sidebar", required: &["names"], refs: &[], strings: &["names"], binds: false },
    // The window's own way back and way forward, the two arrows at the top-left over both faces
    // (`app/src/shell/TopBar.tsx`). They walk one trail of where the window has been: a sidebar row
    // pressed, and a place moved to inside a screen — the automations screen's pulldown, its tabs, and
    // what it has open. They are the window's and not a panel's, which is what sets them
    // apart from `files back` and `files history-back`: those take one layer off one column, and these
    // move the whole window, the sidebar's selection with it.
    //
    // Two ops rather than one with a direction, because they are two controls pressed in two places.
    //
    // A screen road alone. A terminal has no trail of where it has been to walk back along.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "back", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "forward", required: &[], refs: &[], strings: &[], binds: false },
    // A project's own life: its fields, where it sits in the list, and whether it is still in play.
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "create", required: &["name"], refs: &[], strings: &["name"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "update", required: &["target"], refs: &["target"], strings: &["name", "notes", "view"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "move", required: &["target", "position"], refs: &["target"], strings: &["position"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "archive", required: &["target"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "unarchive", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The end of the line, and the one project operation that reaches outside the store: the folders
    // bound to a deleted project are released with it, so a scenario naming this op is asking about the
    // teardown as much as about the row.
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "delete", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // Standing on the screen a project keeps for itself. The project is named rather than bound: the
    // world such a road wants is often stood up outside the run, so there is no earlier step to have
    // made this project.
    //
    // A screen road alone. A terminal is already standing in a project — the folder it is run from says
    // which — so there is nowhere to move to and nothing this would do.
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "open-settings", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // The image a project shows for itself, given to it and taken away again — the one pair of moves on
    // that face carrying bytes rather than words. `file` names the image to choose, and it is a file a
    // premise laid down rather than one the operator brings: an attachment is reached by what it is
    // called and this is reached by what it looks like, so any file of the right name would do there and
    // none would do here. Clearing names nothing beside the project, a row holding one image and not a
    // set of them.
    //
    // Both write the form rather than the row, so both end at the button the name and the colour beside
    // them wait for: a road that stopped at the picker would be reading a screen that has changed and a
    // store that has not.
    //
    // A screen road alone. `project update` is the terminal's whole door onto these fields and it takes
    // a name, a note, a colour and a view — there is nowhere to hand it an image, so a road written here
    // would be naming a command that does not exist.
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "set-icon", required: &["target", "file"], refs: &["target"], strings: &["file"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "clear-icon", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // And back onto the board that project keeps. It is the move a road needs where what is under test
    // is drawn when a project is opened rather than held from before: walking out and back in is the
    // only way to ask a screen what it does on arrival, and a road that assumed the arrival would be
    // reading the screen it never left.
    OpSpec { kind: Kind::Action, domain: Domain::Project, op: "open", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // A classification axis, its values, and the assignment that files a task under one. The axis and
    // the value travel as words — a name, or the key the row answers to, since the command resolves the
    // key before it tries a name.
    // `slug` names the readable key the axis or the value is to answer to outside Amenbo. Left out,
    // the door derives one from the id, which is what nearly every row keeps — so a road writes it
    // only where the key itself is what is under test.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "create", required: &["name"], refs: &[], strings: &["name", "slug"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "value-add", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value", "slug"], binds: false },
    // The value gone again, and with it the classification of every task that answered with it. `to`
    // names another value of the same axis for those tasks to land on instead — which a required axis
    // demands whenever any of them exists, since letting the value go would empty them out behind the
    // creation premise's back. Left out where the demand is up, and on the last value of such an axis,
    // the removal is turned away, which is what a road walks it for.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "value-rm", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value", "to"], binds: false },
    // Filing something under one of the axis's values. `target` is a task **or** a decision — one axis
    // and one set of values, whichever kind is being filed — so the driver spells the binding with its
    // kind code (BoundKind, above) rather than handing back a number the command would refuse.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "set", required: &["target", "dimension", "value"], refs: &["target"], strings: &["dimension", "value"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "unset", required: &["target", "dimension", "value"], refs: &["target"], strings: &["dimension", "value"], binds: false },
    // Whether the axis belongs on the board's task cards. The answer is the axis's own rather than a
    // reader's setting, which is what lets a screen road stand it up from the command line: what a
    // card draws follows from the store, so the world a `given:` sets is the world any face opens
    // on. `show: false` lowers it again, for a road that needs the axis off the card.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "show-on-card", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // Whether the axis refuses to be left empty. It is the axis's own answer like the one above it,
    // and it bites in exactly one place — the step that ends a creation — so a road that raises it
    // proves it by being turned away there and nowhere else. `required: false` lowers it again, for a
    // road that needs the demand out of the way. An axis offering no values could never be answered,
    // so raising it on one is refused, which is a road of its own to walk.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "required", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // How many of the axis's values one record may answer it with. It is a flag like the
    // two above it — `multi: false` lowering it again — and the way down is the direction that can be
    // refused: a record still answering with several would have every value but one thrown away, so
    // core turns it back and names the count. A multi-select axis cannot also be the time axis, which
    // resolves one era, so the pair is refused at whichever of the two moved.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "cardinality", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // Which of the two sides of the store the axis classifies at all. `side` is a word and not a
    // switch — there are three answers, and unlike the two flags above it the axis starts on the wide
    // one — so a road here narrows rather than raises, and takes `side: both` to widen back.
    // Narrowing takes no filing away, only the offer, which is why a road that walks it reads the
    // filings back afterwards rather than treating the narrowing as a delete.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "applies-to", required: &["dimension", "side"], refs: &[], strings: &["dimension", "side"], binds: false },
    // Which axis is the project's time axis — the role that makes a value's period mean anything, and
    // that puts the era containing today on a task and a decision as each is created. It is a flag like
    // the two above it, `time_axis: false` taking the role away again, and it is a move of its own
    // rather than an arg on `create` for the reason `rekey` is: the screen names an axis the time axis
    // from the manager, on an axis that already exists, so a road that wrote the role at birth could
    // not be walked there.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "time-axis", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // The window one value of that axis covers — `start` and `end` as `YYYY-MM-DD`, either one alone
    // leaving that side open. A period is payload of the time-axis role and not an attribute any value
    // carries, so this is written after the role is named, and on that axis's values alone. Like the
    // role, it is set on a value that already exists: that is the door the screen has, its date fields
    // sitting on the value in the manager.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "period", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value", "start", "end"], binds: false },
    // Whether the axis retires its values by closing them instead of deleting them. It is the other
    // nomination the role slot holds, so it is written the way `time-axis` above it is — on an axis
    // that already exists, which is the door the manager has — and `closable: false` gives it up
    // again. One slot means one role, so naming this takes the time axis off the same axis.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "closable", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // Whether the axis's values carry an order a person chose. Written on an axis that already exists,
    // as the two above are, since that is the door the manager has; `ordered: false` takes it off.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "ordered", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // Whether a task on the axis waits until every value ordered before its own is closed. It stands on
    // the three above — ordered, closable, and an axis holding one value per record — so a road raises
    // it after them, and `sequential: false` takes it off again.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "sequential", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // Retiring one of that axis's values, and bringing it back. Closing is the payload of the role
    // above the way a period is the time axis's, and it is not `value-rm` in a quieter form: everything
    // already filed under the value keeps it and a filter naming it goes on resolving, while nothing
    // new is filed under it from here on. The two directions are not one move either — closing asks for
    // the role, and is refused on the last value a required axis still offers, where reopening is free
    // on any axis, so an axis that gave the role up strands nothing.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "value-close", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "value-reopen", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value"], binds: false },
    // Following a task's wait to where it is cleared: the value a task waits on, pressed in the field
    // its detail pane names such values in, which opens the classification panel on that value's axis.
    // Closing the value there is the only thing that lets the task start, and this is the one way the
    // task itself points at it. `dimension` and `value` name which of the values it waits on is pressed.
    //
    // A screen road alone. The terminal names the wait in a listing and a refusal, and has no panel to
    // arrive at.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "open-waiting-value", required: &["target", "dimension", "value"], refs: &["target"], strings: &["dimension", "value"], binds: false },
    // Renaming that key afterwards — the axis's own, or one of its values' where `value` names one.
    // It is a move of its own rather than an arg on the ops above, because naming a key at birth and
    // renaming one are two different doors: the screen has only the second, so a road that wrote the
    // key where the row was created could not be walked there at all.
    OpSpec { kind: Kind::Action, domain: Domain::Dimension, op: "rekey", required: &["dimension", "slug"], refs: &[], strings: &["dimension", "value", "slug"], binds: false },
    // Ordering between two tasks, and the anchor back to the history that carried the work out.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "depend", required: &["target", "on"], refs: &["target", "on"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "undepend", required: &["target", "on"], refs: &["target", "on"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "commit-add", required: &["target", "sha"], refs: &["target"], strings: &["sha"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "commit-rm", required: &["target", "sha"], refs: &["target"], strings: &["sha"], binds: false },
    // `project` names the shelf it is filed on, for a scenario about where a record ends up; left
    // out, it is the run's own project like everything else.
    // Classified as it is recorded, the same way a task is — and on this side it is also how a
    // required axis is answered before the step that ends the writing reads it: the record itself is
    // never turned away over one.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "create", required: &["title"], refs: &["project"], strings: &["title", "dimension", "value", "actor"], binds: true },
    // The same record written from inside a pane, which is a different road and not the same one typed
    // somewhere else. What a record keeps of the session that made it is written only where the create
    // was run with the pane's own variables around it — the window sets them on every terminal it opens
    // and nothing else does (`amenbo_core::session::PANE_VAR`) — so a create made on the
    // board leaves no such row, and a road that means to read one has to say it was typed in a pane.
    //
    // `shows` is which pane, and the two roads read it differently because a pane is a different thing
    // to each. On the screen it is the words a road typed into that pane earlier, the way every pane
    // step names one — and the pane is left as it was found, with those words still on it, because the
    // steps after this one point at it the same way. At a terminal there is no pane on any screen, so
    // the words are a handle: the driver stands one up under them, mints the id and the way back the
    // window would have set, and puts them in the environment the create reads. Naming the same handle
    // twice is the same pane both times, which is what lets a road walk two of them.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "create-in-pane", required: &["title", "shows"], refs: &[], strings: &["title", "shows"], binds: true },
    // Onto the face a project's decisions are read on, which sits beside the views its tasks are read
    // on rather than under them: a decision is not a task drawn another way. A road that wants to read
    // a row of that list has to press it, and pressing it is the only way there.
    //
    // A screen road alone. A terminal asks for decisions by naming them, and never has to be anywhere.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "open-face", required: &[], refs: &[], strings: &[], binds: false },
    // Pressing the row that names the pane a record was made in, which is the whole of what that row is
    // for: the name is what is left to read where the pane is gone, and the press is the way back while
    // it is still there. Where it lands is the workspace, at that pane — read by the
    // step after it, since what a press did is not something the press can say of itself.
    //
    // A screen road alone. The row is drawn on a record's own page and a terminal has no page to draw
    // it on: what a reader types there is `decision show`, which prints the name and presses nothing.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "press-made-in", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // A decision's own life. It is saved settled and still being written, so what the second stage ends
    // is the writing and not the deciding; the link is what makes it a task's premise.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "edit", required: &["target", "body"], refs: &["target"], strings: &["body"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "finish-writing", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The other two ends the writing can meet: turned down, and — once it is over — opened again to be
    // written further. A `reason` is optional here as it is on the command, and lands on the decision's
    // timeline.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "reject", required: &["target"], refs: &["target"], strings: &["reason"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "reopen", required: &["target"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "link", required: &["target", "task"], refs: &["target", "task"], strings: &[], binds: false },
    // The edges between decisions, each named from the newer one: `supersede` replaces an older
    // decision, `builds-on` names a premise to read first, and `unlink` takes an edge back. A pair
    // carries one edge, so naming the pair is how the last one names which.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "supersede", required: &["target", "replaces"], refs: &["target", "replaces"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "builds-on", required: &["target", "on"], refs: &["target", "on"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "unlink", required: &["target", "from"], refs: &["target", "from"], strings: &[], binds: false },
    // A decision's timeline is its own: the body holds what was decided, the timeline everything said
    // about it, before the writing ended and after.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "comment", required: &["target", "text"], refs: &["target"], strings: &["text"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "comment-edit", required: &["target", "text"], refs: &["target"], strings: &["text"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "comment-rm", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The other promotion. A decision's comment is raised into a record of its own, and it is an op
    // apart from the task side's because the two comment tables number independently: which one a
    // number names is said in the ref, and a step cannot leave that to be guessed.
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "comment-promote", required: &["target", "title"], refs: &["target"], strings: &["title"], binds: true },
    // The store as a whole. `export` and `backup` write a file the run keeps, and bind it by the
    // same `as:` every other producing op uses — so `restore` names the archive it puts back the
    // way a step names any other earlier result, and a mistyped name is caught here rather than in
    // a driver.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "export", required: &[], refs: &[], strings: &[], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "backup", required: &[], refs: &[], strings: &[], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "restore", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // Erasing content from the truth source itself: a comment goes in full, a decision keeps its
    // number and loses its body to the replacement text.
    OpSpec { kind: Kind::Action, domain: Domain::Comment, op: "hard-erase", required: &["target"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "hard-erase", required: &["target", "body"], refs: &["target"], strings: &["body"], binds: false },
    // The store's own settings, changed the one way a user can change them.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "config-set", required: &["key", "value"], refs: &[], strings: &["key", "value"], binds: false },
    // A skin: one document of token values, carried from person to person as a file. The five moves
    // are the whole of what anybody does with one — write a starting point out, read a file over
    // before trusting it, take it in, put it on, take it off the device — and they sit in `store`
    // rather than in a domain of their own for the reason the settings above do: a skin is this
    // device's. None of it is filed under a project and none of it syncs.
    //
    // `skin-template` writes a file and binds it, so a road can hand what came out to the reading
    // that follows without a path being written down twice. The two that name a `path` name one
    // the run already has on disk — the fixture a road copies in, or what the template wrote.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-template", required: &[], refs: &[], strings: &[], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-validate", required: &["path"], refs: &[], strings: &["path"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-add", required: &["path"], refs: &[], strings: &["path"], binds: false },
    // `name` is the skin's own name, which is the word both faces take. `none` is not a skin's name
    // and cannot be one, so `skin-use` with it is how a road takes off whatever is on.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-use", required: &["name"], refs: &[], strings: &["name"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-rm", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Handing a held skin back out — the file it arrived in, byte for byte, materials and all. It
    // names a path where `skin-template` does not, because what comes out is wanted twice: once as
    // bytes an assert looks into, and once as a file a later step takes in again. It is bound as
    // well, so the first of those needs no second spelling of the path.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "skin-write-out", required: &["name", "path"], refs: &[], strings: &["name", "path"], binds: true },
    // The one of those settings a road walks rather than declares: the language the interface is
    // read in. It is written as a move and not as a premise because what turns on it is what the
    // screen does **when it changes** — a listing drawn in one language and redrawn in another is
    // the whole of what a translated catalog line has to survive, and a store that opened in the
    // second language proves nothing about the first.
    //
    // A screen road alone. The setting is reachable from a terminal (`config-set`), but nothing there
    // is drawn in it: what the CLI prints is English whatever this says, so a road that set it in a
    // terminal would be changing a value nothing it could then read depends on. `language` is the code
    // the store keeps, and the instruction says it in full.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "set-language", required: &["language"], refs: &[], strings: &["language"], binds: false },
    // The view a project created without one of its own comes up in. Like the language beside it, it
    // is written as a move rather than as a premise, and for the same reason twice over: what turns on
    // it is what happens **after** it changes — the next project raised — and a store that opened with
    // the value already set proves nothing about the setting having been reachable.
    //
    // `view` is the word the store keeps (`list` / `board` / `calendar` / `timeline`), which is also
    // the word `config set default_view` takes. The pull-down draws each of the four in the reader's
    // own language, and a table of those here would be a second copy of nineteen dictionaries.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "set-default-view", required: &["view"], refs: &[], strings: &["view"], binds: false },
    // The face each of the two facets is given, registered and taken away again on the row that draws
    // the pair of them. `facet` names which slot the step is about — `human` or `ai`, the two words the
    // store files them under — and `file` the image to choose. That file is one a premise laid down
    // rather than one the operator brings, for the reason a project's icon is: what is under test is a
    // picture being drawn, so any file of the right name would prove nothing.
    //
    // Neither move waits for a button beside it. Choosing writes the store where it stands and so does
    // clearing, so each step ends where the picker closes rather than at a form being saved.
    //
    // A screen road alone. `config set human_avatar` is the terminal's whole door onto this and what it
    // takes is the display version as a data URL — the original that version was baked from arrives
    // only where a picker handed the bytes over, so a road written for the CLI would walk past the
    // half this one exists for.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "set-avatar", required: &["facet", "file"], refs: &[], strings: &["facet", "file"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "clear-avatar", required: &["facet"], refs: &[], strings: &["facet"], binds: false },
    // And back onto the screen those two are made on, for a road that walked off it. It is the move the
    // avatar road turns on: a slot redrawn where the operator is standing says the screen heard, and
    // only an arrival says the store did.
    //
    // A screen road alone: a terminal stands in a folder and not on a screen, so it has nothing to
    // open and nothing to come back to.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "open-settings", required: &[], refs: &[], strings: &[], binds: false },
    // The other face of the integrity check: the one that puts right what the reading face reports.
    // It is an action and not an assert precisely because it writes — what it swept is read back by
    // asking the reading face again.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "doctor-fix", required: &[], refs: &[], strings: &[], binds: false },
    // The bytes an attachment left behind, aged past the boundary that spares a young blob
    // (`GC_MIN_AGE`, an hour). Removing an attachment reclaims its blob only if it is already old
    // enough, so what a run creates is always too young to sweep — and the sweep that exists for
    // exactly this would go unproven. Backdating is the only way to reach the state from a scenario,
    // the way `folder legacy-pointer` reaches its own.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "age-blobs", required: &[], refs: &[], strings: &[], binds: false },
    // A device somebody has been coming back to. What says so is two numbers the store keeps and no
    // command sets: how many times the app has been launched here, and on how many separate days
    // something was written. They are what a usage nudge is held behind, and both are reached by
    // living rather than by doing — a run that tried to earn them would have to be several days long.
    // So the driver backdates them, the way `age-blobs` backdates the bytes a sweep is about:
    // `launches` is written to the tally as it stands, and `days` spreads the records already in the
    // store back over that many separate days (the store has to hold at least that many).
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "worn-in", required: &["launches", "days"], refs: &[], strings: &[], binds: false },
    // A device the plugins were taken into on the way to this build. What the migration
    // leaves behind is one account of what it carried, and every road about the sentence a person is
    // owed opens on that account already lying there — nothing this build does writes one, since the
    // step that would is the upgrade itself, and an upgrade is not a move any road has.
    //
    // It is the reach `worn-in` makes: a row Amenbo writes itself, written by the driver because the
    // only thing that would otherwise write it is a day in the past. `plugins` names which of the four
    // this device had, comma-separated in the order the migration takes them; `targets` and `projects`
    // are how much of the notification settings came across, and `viewer` whether the Viewer did.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "carried-in", required: &["plugins"], refs: &[], strings: &["plugins"], binds: false },
    // A machine nobody has raised anything on. The driver raises a project as it boots — the store
    // has to have somewhere to file what a premise stands up — so a road that opens on the screen a
    // first-time reader meets could not be given a world at all: the moment it declared one, there
    // was a project on the screen it was written without. This takes the store back to none.
    //
    // It goes **first** in a premise. Losing a project releases the folders still pointing at it, so
    // anything laid on the disk beforehand goes with the projects — what such a road wants lying in
    // a folder is written by the steps after this one, the way `folder legacy-pointer` writes its
    // own. `project delete` is the same move on a road and is not this: a road that emptied the
    // device would be walking `retire-a-project` instead of its own.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "nothing-raised", required: &[], refs: &[], strings: &[], binds: false },
    // A device whose panes were held at a split — the shape a build before this one wrote. How much
    // of a page a pane takes is the pane's own answer now, and what said it before was one count
    // for a whole project; what converts the one into the other is a migration, run as a
    // build opens a store it finds behind. No road reaches that world: a run makes its store with
    // the build under test, so it is already in this build's shape before the app is launched at it.
    // The premise writes the older shape, and the app is the thing that reads it.
    //
    // `project` is the project the split was set on, `count` the split it was held at, `orient`
    // which way round a two is (`down` is one above the other, and no other count takes one), and
    // `panes` how many panes stood on that project. `dir` is the folder those panes worked in, named
    // the way every folder step names one — the project's own, so the places come back where they
    // were. One call is one project's answer, and the face comes up on the project the first call
    // names.
    //
    // **It stands last in a premise, and the validator holds it there.** Every other premise op is
    // carried out with the shipped CLI, and a CLI that opens the store migrates it — so a step after
    // this one would convert the older shape away before the app ever met it, and the road would go
    // green having watched nothing.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "held-at-a-split", required: &["project", "count", "panes"], refs: &["project"], strings: &["orient", "dir"], binds: false },
    // The answer given to a nudge that came up on its own. A screen road alone: nothing in a terminal
    // puts one, so the CLI driver never meets it.
    //
    // The answer travels as a value rather than in the op's name, the way a consent answer does. The
    // one this road gives is the refusal, and it is the only one the driver takes: an acceptance
    // registers this machine's login with the OS, which is the one piece of state no throwaway store
    // can hold and no run can hand back — that half is walked on real machines instead.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "nudge-answer", required: &["nudge", "answer"], refs: &[], strings: &["nudge", "answer"], binds: false },
    // The band saying where the plugins went, put away. It takes no answer — nothing is being asked —
    // so the press is the whole of the op, and what makes it worth a step of its own is that the
    // putting away is what records the turn: the window is marked told by this press and by nothing
    // else, and a band dismissed over a store that refused the write stays up with the reason on it
    // (`app/src/components/HandoverBanner.tsx`).
    //
    // A screen road alone. The terminal says the same sentence, but it says it on the way past —
    // beside whatever command was typed — and takes its own turn with no press to make.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "handover-away", required: &[], refs: &[], strings: &[], binds: false },
    // The app ended and opened again on the same store. It is not a move on a screen at all: it is a
    // run of Amenbo going out and another coming up, which is the one gap a road cannot otherwise
    // reach and the only place several promises are kept. What a person set and comes back to is
    // settled here, against everything that was this run's own and goes with it — the places a
    // terminal was drawn in, the names on them — which the app keeps for a run and no longer.
    //
    // **It is the harness's own step**, as `workspace take-away` is. The run owns the app it shoots —
    // the store it is pointed at is the run's, and the pid is how a shot names this window rather
    // than whatever else of the same build is open — so an operator who quit Amenbo and opened it
    // again from their machine would bring up a second app, on their own backlog, that the run
    // cannot shoot. The instruction handed over says so: there is nothing to press, and what is read
    // is the window that came back.
    //
    // The app is ended rather than asked to leave, for the reason a run takes it down at the end:
    // asking goes through the app's name, and a name cannot pick out one instance. It is the harder
    // half of what is under test besides — what outlives a run is written as it is changed rather
    // than on the way out, so a build that only wrote at the door would go red here and be right to.
    //
    // A screen road alone. A CLI command is a run of its own that ends when it has printed, so a
    // terminal carries nothing across and there is no gap here for this op to be.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "run-again", required: &[], refs: &[], strings: &[], binds: false },
    // The app up on this store, for the rest of the road. `automation start` refuses to start a run
    // with no app up, because a step's terminal is opened by the app — so a terminal
    // road about a run stands one up first, and a road that leaves it off walks the refusal.
    //
    // A terminal road alone. A screen road is walked on the app itself, which is up for as long as
    // the road is, so there is nothing for this to stand up there.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "app-up", required: &[], refs: &[], strings: &[], binds: false },
    // The app asked to end. It is the gesture and not what comes of it: a process with a terminal
    // open has something to lose and says so, and one with none goes on the press
    // (`app/src-tauri/src/quit.rs`). Which of the two happened is the whole of what these roads read.
    //
    // `how` is which way out was taken, and the two are named rather than left to whoever is standing
    // at the screen, because they arrive by different roads. `menu` is the item this app wrote for
    // itself, which is what `⌘Q` reaches — the platform's predefined quit is wired to the operating
    // system's own terminate and never offers this side a say (`app/src-tauri/src/menu.rs`).
    // `last-window` is the close pressed on the app's one window, which passes no menu at all and is
    // caught in the run loop instead (`app/src-tauri/src/lib.rs`). A road that walked one would leave
    // the other's gate unproven. Left out, it is the menu — the way out that is pressed the most.
    //
    // `asks` is what the road says will come of it, and it is required because it is the reading:
    // there is no default that would not be a road quietly agreeing with whatever the app did. It
    // settles what becomes of the app besides — a quit nothing stood in front of is the app gone, and
    // the harness brings another up in its place so there is still a window for the step to be shot
    // against.
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "quit", required: &["asks"], refs: &[], strings: &["how"], binds: false },
    // What that question says about the panes it is about to take. The plain sentence promises every
    // one of them will be in its conversation again at the next start, and a pane whose provider has
    // no way back breaks that promise — so the question names such a provider when one is open
    // (`app/src-tauri/src/frames.rs`, `panes_without_a_way_back`).
    //
    // `agent` is the provider's own name as the screen draws it, and it is read off the shot rather
    // than left to an eye: it is a product's name and not a word of the interface's, so it is the
    // same letters whatever language the machine is set to, and the sentence around it is the one
    // place on that screen the name appears. `present: false` is the other half and the one the
    // plain sentence is read by — a build that named a provider whose panes all come back would be
    // frightening a reader off a quit that costs them nothing.
    //
    // It is written between the question and the answer, because the question is what it reads: the
    // road raises it with `quit`'s `asks: true`, which leaves it standing and presses nothing.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "quit-names", required: &["agent"], refs: &[], strings: &["agent"], binds: false },
    // The answer given to that question, and where the app actually goes. It is a step of its own
    // rather than an arg on the one above, because the question stands between them: the app is still
    // running with the box on its board, and what a road has there is a screen it can read. The way
    // out of one pane folds its answer into the press for the opposite reason — there the `✕` and the
    // question it raises are one gesture at one place, while this way out is pressed in a menu and
    // answered on the board.
    //
    // `answer` is which way: `leave` goes and every terminal in the process ends with the app,
    // `cancel` stays. Left out, it is `leave` — the answer the question was raised on the way to.
    //
    // **The question names nothing and moves nothing.** What it says is that a terminal
    // is open and about to go; what any of those terminals was doing was read through a key the world
    // could rewrite behind the pane, and it is gone. A reservation left standing is on the ledger,
    // which is where a road reads it (`task field`).
    OpSpec { kind: Kind::Action, domain: Domain::Store, op: "answer-quit", required: &[], refs: &[], strings: &["answer"], binds: false },
    // What a folder's binding is made of. A folder is named, not pointed at: `dir` is a plain name
    // the driver places somewhere of its own, since a pointer is answered by where a folder sits.
    // `init` raises a project of its own and binds it (hence the binding), `bind` points a folder at
    // one that already exists — this run's, unless `project` names another.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "init", required: &["dir"], refs: &[], strings: &["dir"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "bind", required: &["dir"], refs: &["project"], strings: &["dir"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "unbind", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "sync-guide", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // A pointer left in the shape an older Amenbo wrote, in a folder that is bound. Nothing Amenbo
    // does today writes one — it is the state a repair exists for, so a scenario about the repair has
    // to put the folder in it, the way `repo write-file` puts a file a person already had.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "legacy-pointer", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // A pointer another store's build left in that folder. A device carries one store per channel —
    // what a release installs, the one a developer builds, the throwaway one a task is checked in —
    // and a pointer's `project_id` is a primary key in the numbering of the store that wrote it. So a
    // folder claimed by one channel and then read by another lands on whatever that other one happens
    // to keep at the same key, which is a different project under the same number.
    //
    // Only another store can leave one, since a build stamps its own name as it writes: the state is
    // out of reach from the build under test the way a `legacy-pointer` is, and for the same reason it
    // is made here instead. `store` is the name the folder was claimed by, and the road wants one this
    // build is not — claimed by the build's own name is a folder it is welcome in, which is every
    // other road in this file.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "foreign-pointer", required: &["dir", "store"], refs: &[], strings: &["dir", "store"], binds: false },
    // A pointer naming a project the store under test does not have. It is what a folder is left
    // holding when the store that answered for it goes — a channel wiped, a throwaway store dropped,
    // an export restored somewhere else — and nothing on the folder says so: the file is well formed,
    // this build wrote it, and only the number it carries leads nowhere.
    //
    // Made here for the reason its two neighbours are. A build names a project it has as it writes,
    // so the one state it cannot arrive at is this one, and on screen there is no move that leaves a
    // folder behind at all. What it is made out of is this run's own pointer with the number moved,
    // so everything a build reads before it resolves that number agrees — which is what leaves the
    // number as the whole of what the road is about.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "lost-pointer", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // A folder that went somewhere else. Renamed, moved, restored beside where it was — to the
    // registry they are one thing, since what it holds is a path and the path no longer leads
    // anywhere. `dir` is the folder as it stood and `to` where it stands now, and what is in it
    // travels with it — the pointer included, the way it does when a person drags a folder.
    //
    // Deleting one is a different road and is not written here: a folder that is gone has nowhere to
    // be re-pointed to, so what answers it is `unbind` or a fresh `bind`, both of which are already
    // said. What has no other answer is the folder that is still there under another name.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "move", required: &["dir", "to"], refs: &[], strings: &["dir", "to"], binds: false },
    // The binding that folder had, brought onto where it stands now — **keeping its id**, which is
    // the whole difference from binding it again. A second bind records a new row, and whatever named
    // the old one — a task that says which of its project's folders it is worked in, among others —
    // is left naming a row nobody points at.
    //
    // `dir` is the folder's new home and `moved` names the folder it was, which is how a road names a
    // binding whose number it cannot know: the id is the store's own, and the one place it is
    // published is the answer `bind` gives in a folder whose project has one that vanished. So this
    // has to **follow that folder's `move`** — before it, there is nothing gone to re-point.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "rebind", required: &["dir", "moved"], refs: &["project"], strings: &["dir", "moved"], binds: false },
    // The moves a screen's road is made of where a terminal's road has none. Linking a folder to a
    // project is one command to type; on screen it is a card that opens, and that then asks which of
    // this device's projects the folder is to be linked to. Both are written down as steps rather
    // than as a note beside the file, and for two reasons: a move nobody wrote down is a move nobody
    // shoots, so the card as it opens is evidence that exists nowhere else — and an assert reached by
    // a hand quietly tidying the screen between shots passes without the run ever proving it could
    // get there.
    //
    // A screen road alone: there is no card to open in a terminal, so the CLI driver never meets
    // these and maps neither.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "open-existing-card", required: &[], refs: &[], strings: &[], binds: false },
    // Which project is answered by name, the way a person answers it — the card lists what the store
    // holds, and a name is what they read there. It is not a binding: nothing in a screen road made
    // this project, it was already on the device before the run started.
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "choose-project", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // Hanging bytes or a link on a record. Each `attach` names either a `file` the run wrote or a
    // `url`, and binds the attachment, since managing one afterwards means naming it.
    //
    // `written` is the line that file has in it, and it is the screen road's alone: at a terminal the
    // run laid the file down itself and knows every byte of it, while on screen the file is the
    // operator's to bring and only its name crosses (`amenbo_verify_gui`). Named here, the words the
    // preview will be read for are words somebody was told to put in the file.
    OpSpec { kind: Kind::Action, domain: Domain::Task, op: "attach", required: &["target"], refs: &["target"], strings: &["file", "url", "name", "written"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Decision, op: "attach", required: &["target"], refs: &["target"], strings: &["file", "url", "name", "written"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Comment, op: "attach", required: &["target"], refs: &["target"], strings: &["file", "url", "name", "written"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Attachment, op: "rm", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The folder the run works in: the files a person already has there, the repository the hooks
    // are written into, and the two hook commands themselves.
    // `dir` names one of the folders a `folder` step binds, for a file that has to be lying in *that*
    // folder rather than in the one the run stands in — what a folder traces is read off its own
    // contents, so a world where a bound folder already carries a provider's settings is only
    // reachable by writing inside it. Left out, the file lands in the run's own folder.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "write-file", required: &["path", "content"], refs: &[], strings: &["path", "content", "dir"], binds: false },
    // The same, `count` times over — a folder holding more files than a road could write down one at
    // a time.
    //
    // **It exists because some readings only appear in quantity.** A list drawn a window at a time
    // draws every row it has while the rows are few, so a road standing up three of them is green on
    // a build whose window never worked at all. What that guard is worth is read on a list long
    // enough that the window has to be right, and a road cannot say `write-file` three thousand
    // times.
    //
    // `path` is the name each file gets, with `{n}` standing where its number goes — so the road
    // says which folder they land in and what they are called, and the op says only how many. The
    // number is written to the width of `count` (`0001` of three thousand), because git names paths
    // in the order their bytes sort and an unpadded `10` sorts before `2`: a road that means the last
    // row would otherwise be naming a row in the middle.
    //
    // `content` is what every one of them holds, and left out each holds a line carrying its own
    // number — so a road that opens one has something in it to read, and no two of them are the
    // same file twice.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "write-many", required: &["path", "count"], refs: &[], strings: &["path", "content", "dir"], binds: false },
    // `executable: true` lets the copy be run as a program — the shelf's bytes come over without the
    // permission to execute, and a script step's program is refused at launch without it.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "copy-fixture", required: &["from", "path"], refs: &[], strings: &["from", "path", "dir"], binds: false },
    // And bytes too big to keep on a shelf. A road about what a provider does with a **large**
    // picture needs one of a named size, and the smallest that walks such a road is over four
    // megabytes — six times the largest file this repository tracks, and about seven per cent on its
    // pack, carried by everyone who ever clones it for one road. So the size is said and the run
    // draws it: nothing is added to the tree, and a road can ask for twenty megabytes the day the
    // provider's threshold moves.
    //
    // `megabytes` is a count and not a word, which is why it is not among the strings: what the
    // lint is watching for there is a value YAML typed by its shape, and this one is meant to be a
    // number.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "write-picture", required: &["path", "megabytes"], refs: &[], strings: &["path", "dir"], binds: false },
    // The clipboard filled from outside Amenbo, which is the only way a road can put a real one in
    // front of the panel. It is not stood up in a premise: what is under test is the machine's own
    // clipboard, and a premise that filled it with something other than a file manager would be
    // testing a road nobody walks.
    //
    // They are the operator's own hands on their own file manager, so what is named is the file and
    // the folder as the road calls them, never a path or an application.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "copy-outside", required: &["path"], refs: &[], strings: &["path", "dir"], binds: false },
    // `path` is the folder inside the bound one to paste into, and it is not optional: pasting into
    // the folder the file was copied from makes the file manager rename what it writes, and what it
    // renames it to is that machine's own word in its own language. A road reading that name back
    // would be reading the file manager rather than Amenbo.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "paste-outside", required: &["path"], refs: &[], strings: &["path", "dir"], binds: false },
    // The same hands, putting a **picture** on the clipboard rather than a file. It is a second op and
    // not a flag on the one above, because what ends up on the clipboard is a different thing: a file
    // manager's copy leaves a file the host can name (`clip_files`), and this leaves bytes nothing can
    // name until they are written down. A road that could not tell the two apart would
    // go green on the file road while the picture road was broken.
    //
    // So the step says how, and the how is the point: the file is **opened** in whatever this machine
    // shows pictures in and copied from inside it. Copying the row in a file manager puts the file on,
    // which is the other road.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "copy-image-outside", required: &["path"], refs: &[], strings: &["path", "dir"], binds: false },
    // And a name in that folder that is a link rather than a file. `path` is the name, `to` is what
    // it points at, read in the run's own folder — which is outside every folder a `folder` step
    // binds, so the link a road makes is the one people really make: a file kept in one place and
    // pointed at from a project. A link is what its own name is, not what it leads to, so nothing
    // has to be lying at `to` for the road to walk.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "symlink", required: &["path", "to"], refs: &[], strings: &["path", "to", "dir"], binds: false },
    // `git-init` takes the same `dir`, and for a reason of its own: what git says about a folder is
    // drawn on the file face of the folder a project is *bound* to, so a road reading those colours
    // needs the repository to be that folder and not the one the run stands in.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-init", required: &[], refs: &[], strings: &["dir"], binds: false },
    // Everything lying in the folder, recorded. It exists for one state no road could otherwise
    // reach: git naming a file while saying nothing about the folder holding it. A repository that
    // has only ever been `init`-ed has nothing tracked in it, so git names the top folder and stops
    // — and the tree's rollup, which is about a folder git did **not** name, is never walked.
    // `dir` follows `git-init`'s rule and for its reason.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-commit", required: &[], refs: &[], strings: &["dir"], binds: false },
    // Which branch the folder is standing on when the road opens. One op and not two: it cuts the
    // branch where there is none by that name and steps onto it where there is, because a premise
    // declares where the reader finds the folder rather than the order the branches were made in.
    // `dir` follows `git-init`'s rule and for its reason, and this follows `git-init` itself — a
    // branch cannot be cut where nothing has been recorded.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-branch", required: &["name"], refs: &[], strings: &["name", "dir"], binds: false },
    // A folder whose files of some shape are kept by Git LFS — the state `git lfs install` leaves a
    // machine in, written into this repository instead of into the reader's own configuration.
    // Which paths go through it is `.gitattributes`, written by `write-file` like any other file a
    // premise leaves lying there: one half is the machine's and the other the repository's, and a
    // road standing on both says both.
    //
    // It needs no `git-lfs` on the machine, and the roads that walk it are about what the window
    // does where there is none on the path it runs git with.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "uses-lfs", required: &[], refs: &[], strings: &["dir"], binds: false },
    // And somewhere for that repository to send to. A branch is `ahead` and `behind` of something,
    // and with nothing on the other side git measures it against nothing at all — so a road reading
    // either number opens on a repository that already has a remote and a branch measured by it.
    //
    // What stands on the other side is a bare repository in the run's own throwaway space, reached
    // by a path. That is deliberate and it is the whole reason this walks offline: a path asks for
    // no key and no account, so the numbers are git's own arithmetic rather than a network's. The
    // one road a path cannot walk is git stopping to ask who is sending, and that road is somebody
    // else's.
    //
    // It sends what is recorded as it goes, because a branch git has never been told where to send
    // is refused by `push` with a sentence about `--set-upstream` — a true answer, and not the one a
    // road about the numbers is asking for. `dir` follows `git-init`'s rule and for its reason.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-remote", required: &[], refs: &[], strings: &["dir"], binds: false },
    // And the other side moving on afterwards. `behind` is a count of what somebody else recorded,
    // so a road that means to read it has to let somebody else record something — from their own
    // checkout of the same shared repository, which is what the driver stands in for here.
    //
    // **It is a step and not a premise.** The whole of what a fetch is for is that the number moves
    // while the window is up and shows it, so a world where the other side had already moved before
    // the app opened would prove a first read rather than a read taken again.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-remote-move", required: &["path", "content"], refs: &[], strings: &["path", "content", "dir"], binds: false },
    // And the other side that stops to ask who is sending, which is the one road a path cannot
    // walk. What stands there is a loopback host that turns every request away with a `401` and the
    // header naming what it wanted — the least that makes git go looking for a credential — so the
    // question a road is about is git's own, put the way a repository nobody is logged in to puts
    // it.
    //
    // Nothing on the other side is a repository, and nothing needs to be: git asks before it has
    // been answered once, and a road about the asking ends where the answer would have gone. That is
    // also what keeps it offline — the host is on `127.0.0.1` and the port is the one the machine
    // handed out, so no name is looked up and no account exists to be locked.
    //
    // It replaces `git-remote` rather than standing beside it: a repository sends to one place, and
    // a road walking this one is not reading the counts. `dir` follows `git-init`'s rule and for its
    // reason.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "git-remote-asking", required: &[], refs: &[], strings: &["dir"], binds: false },
    // A checkout of the task's own, cut and folded. The road walks the two commands a
    // person working a task actually types, and the refusals that stand between them — which is why
    // `start` is here rather than only the state it leaves: what a second one meets is the whole of
    // what keeps two sessions off one checkout.
    //
    // The task is named by the binding an earlier step made rather than by a number, as everywhere
    // else; where the repository is follows `git-init`'s rule, said by `dir:` and never by a path.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "worktree-start", required: &["target"], refs: &["target"], strings: &["dir"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "worktree-finish", required: &["target"], refs: &["target"], strings: &["dir"], binds: false },
    // Work nobody has recorded, left in a task's checkout. It exists for one state no other op can
    // reach: the checkout lies outside the run's own folder, so no path a road may write reaches into
    // it — and without it the guard that refuses to fold uncommitted work away is a guard no road
    // walks.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "worktree-write-file", required: &["target", "path", "content"], refs: &["target"], strings: &["path", "content", "dir"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "hooks-install", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "hooks-uninstall", required: &[], refs: &[], strings: &[], binds: false },
    // The paste that starts this folder's AI on Amenbo at every session, put where the build says it
    // goes. Amenbo hands the text over and never writes that file, so somebody has to do it for the
    // road to carry on — the driver stands in for the hand that pastes, the way `write-file` stands
    // in for a file a person already had. `tool` is the provider, by the name the build's own
    // catalog answers to.
    // Where it lands follows `write-file`'s rule and for the same reason: the run's own folder unless
    // the step names one a `folder` step bound, since a bound folder reads as wired only from what is
    // inside it. That is also what lets this stand a world up — a road that opens on a folder somebody
    // already wired has no other way to arrive there, the wiring being a file and not a record.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "wire-ai", required: &["tool"], refs: &[], strings: &["tool", "dir"], binds: false },
    // An app already reaching a folder over MCP — the state a folder nothing opens a shell in is in,
    // and the one thing that tells it apart from a folder nobody has set up yet. `app` is the app by
    // the name the build's own catalog answers to, and where it lands follows `write-file`'s rule:
    // the run's own folder unless the step names one a `folder` step bound.
    //
    // **Only an app whose settings live inside the folder may be named**, and the driver refuses the
    // rest. Most of the catalog keeps one file for the whole machine — the operator's own — and a run
    // that wrote into it would be setting the person driving it up as a side effect of a road.
    //
    // Unlike `wire-ai` this cannot ask the build for what to write: the entry an app is set up from is
    // handed over on screen, and the one app Amenbo writes a file for takes a bundle a person opens.
    // So the shape is the driver's, and it drifts the safe way round — an entry the build no longer
    // reads leaves the folder unreached, which turns the road that says the report went red rather
    // than green.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "mcp-reach", required: &["app"], refs: &[], strings: &["app", "dir"], binds: false },
    // The moves the same road is made of on screen, where the report stands on the project's own board and
    // carries every button there is. The copy is the handing over itself — it puts the text on the
    // clipboard, which no screenshot reads, so the road ends at the press and what the text says is held
    // from the other end (`ai-launch-text`).
    //
    // `ai-launch-consent` is the refusal, and the screen takes no other answer: nothing here asks, so
    // there is no yes to give, and the one button that writes anything is the one that ends the report.
    // It is a move and not a note beside the file, because the record it leaves is only evidence of
    // anything if the run is what wrote it. The answer travels as a value rather than being folded into
    // the op's name, so a road reads as an answer given rather than as a button pressed.
    //
    // Choosing which tool the text is for, where more than one is on offer. It is the move that says the
    // offer is a catalog and not a single line: a folder that points at no provider is handed every one
    // Amenbo knows, and the only way to show they are all reachable is to reach one the folder shows no
    // trace of and read the text change to it (`ai-launch-notice` on that tool's own file).
    //
    // And dropping the answer, which is a move of its own rather than a third answer: it puts the project
    // back to never having been asked, so the report comes back. A refusal is silent from then on, and
    // this is the only way out of one.
    //
    // A screen road alone: a terminal asks inline and prints the text where it stands, so there is
    // nothing there to answer, to choose between, or to press — and the answer it writes it never reads
    // back, so it has no face to clear it from either.
    //
    // And putting the report aside, which is the move that answers nothing: it takes the report off the
    // screen in front of the reader and writes no record, so what proves it apart from the refusal is
    // the report standing again when the project is next opened. It is a road of its own for that
    // reason — two buttons side by side, one of which is for good and one of which is not, is exactly
    // where a build can swap them and nothing else notice.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-consent", required: &["answer"], refs: &[], strings: &["answer"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-close", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-pick", required: &["tool"], refs: &[], strings: &["tool"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-copy", required: &["tool"], refs: &[], strings: &["tool"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-consent-clear", required: &[], refs: &[], strings: &[], binds: false },
    // The same two moves on the project's own settings, where the way to the text is open whatever the
    // report is doing. They are ops of their own rather than the ones above read on another screen: the
    // report is what those name, and on a folder already wired there is no report to name — so an
    // instruction sending the operator to it would be one nobody could carry out. Which is the whole
    // state this pair exists for, the reader who wired one tool and then moved to another.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-request-pick", required: &["tool"], refs: &[], strings: &["tool"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "ai-launch-request-copy", required: &["tool"], refs: &[], strings: &["tool"], binds: false },
    // The other way in for an AI whose host cannot open a folder at all, which is folded away until it
    // is asked for. Most readers never need it — somebody working from a terminal has Amenbo already —
    // so it is one item to walk past, and everything about it is behind this one move.
    //
    // Opening it is a step of the road rather than something the operator does on the way, and for the
    // reason every other move on a screen road is: the screen it opens onto is what the asserts after
    // it are read against, and a screen nobody opened leaves them read against the one in front of it.
    // It is also the way *back*: a road that left for another app and returned reads the same rows
    // again, and a re-open is what makes the second reading a reading rather than a cached draw.
    // A screen road alone — a terminal reaches a project by standing in its folder, and has no list of
    // apps at all.
    //
    // Not `Domain::Mcp`, for all that the name says MCP: that domain is the protocol itself — a
    // server standing for a folder and being called over two streams — and nothing here speaks it. What
    // this reads is settings lying on the machine, which is this domain's, and the family it belongs
    // beside is the wiring text one screen over.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "mcp-open", required: &[], refs: &[], strings: &[], binds: false },
    // Asserts
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "listed", required: &["filter"], refs: &["target"], strings: &["filter", "position"], binds: false },
    // A listing that is **turned away** rather than answered. It is a verdict of its own and not a
    // `refused:` on the line above, for the reason `refused` is an action's word: a listing already
    // comes back with an answer, and "refused" is not one of the answers it can come back with. The
    // two say different things — an empty page is "nobody carries that value", a refusal is "that
    // question does not run here" — and a road that could only write the first could not tell them
    // apart. `code` is the error code the refusal has to carry, so a line written against one guard
    // cannot pass on another's.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "filter-refused", required: &["filter", "code"], refs: &[], strings: &["filter", "code"], binds: false },
    // Where a word is written. Separate from `listed` because the question is a different one: a
    // listing answers which records match, and this answers which *places* carry the word — so the
    // step names the face it expects to be found on, which a listing has no way to say. The side is
    // the domain's, since a hit says whose it is and a bound id alone does not.
    //
    // The face appears twice under two names because the step asks two different things of it:
    // `face` is what the answer is read against (the hit landed *there*), `only_face` is the
    // narrowing put to the search on the way in. One key could not be both — a step that narrows to
    // a face and then reads the face back would be asserting the narrowing against itself.
    //
    // `standing` is the other thing a row says: where the record it points at stands, which is what
    // separates a place in work still to be taken from a place in work that is over.
    //
    // `landed_on` and `marked` are the two things only a screen says, so they belong on a `steps_gui`
    // road and the CLI driver turns them away rather than passing over them. `landed_on` is what the
    // row calls the place — a task, a decision, or a remark on either — which is the one reading that
    // tells an attachment on a record from an attachment on a remark, the pair a face alone leaves
    // together. `marked` is the run of characters the excerpt has to show marked, which does not
    // survive a pipe at all: a highlight is a pair of offsets in `--json` and paint on the screen.
    //
    // The question is `words`, or `number_of` naming a record whose **number** is asked for instead —
    // one of the two (see `takes_a_query`), and `spelled` is `bare` or `hash`. A number is a question
    // no scenario can write as words, the store being the one that issues it, and it is a different
    // question from a word besides: the record it names is put at the top of the answer whether or not
    // anything is written on it. `first` is that top — a step naming it asks not only that the record
    // is among the hits but that it is ahead of what the words matched.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "found", required: &["target"], refs: &["target", "project", "number_of"], strings: &["words", "spelled", "face", "only_face", "kind", "filter", "standing", "landed_on", "marked"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "found", required: &["target"], refs: &["target", "project", "number_of"], strings: &["words", "spelled", "face", "only_face", "kind", "filter", "standing", "landed_on", "marked"], binds: false },
    // The box `filter` is written into, asked whether it can be used at all. The grammar it is read in
    // is the side's own, so with no side chosen there is none for the words to be read in and the box
    // takes nothing — which is a state only a screen has. A flag either arrives on a command line or it
    // does not, so a terminal holds nothing that stands where it always stands and refuses the hand;
    // what a screen holds instead is a control a reader can see, reach and not use.
    //
    // It takes no argument, and neither the side nor a `present` is one of them. Naming a side would be
    // asking about a screen that has already moved past this state, and the other half — the same box
    // taking typing once a side is named — is not a second reading of the box but every `found` below it
    // that carries a `filter`.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "narrowing-shut", required: &[], refs: &[], strings: &[], binds: false },
    // What a narrowing left standing. Separate from `listed` because there is no filter to write it
    // as: the narrowing is the screen's own, and the question it answers is which of the cards drawn a
    // moment ago are drawn still. What did the narrowing — words typed over the board, or values chosen
    // on its axes — belongs to the move that did it; repeating it here would be the one place a step and
    // the move in front of it could disagree, so one assert answers for both.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "narrowed", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The values folded away, and what the control standing in their place says while they are gone.
    // `axes` is how many of them are narrowing — a count and not a list, since what a folded control
    // has room to say is a number. It is its own assert rather than a reading of the board: a narrowing
    // still in force with its values out of sight looks like tasks that are simply gone, so what the
    // count is worth proving against is the fold itself.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "filters-folded", required: &["axes"], refs: &[], strings: &[], binds: false },
    // Whose record the press opened. The title is no witness — the hit row carries it too — so the step
    // names a phrase only the record's own face holds, and `present: false` puts the same question to a
    // record that was not the one pressed.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "opened", required: &["target", "shows"], refs: &["target"], strings: &["shows"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "field", required: &["target", "field", "equals"], refs: &["target"], strings: &["field"], binds: false },
    // Which folder the task says it is worked in — read as a folder rather than as a value, which is
    // why it is not a `field` path: what the task holds is a binding, and what it answers with is the
    // path that binding points at, a path no road can write down (the driver is the one that places
    // its folders). `dir` names the folder the way every `folder` step does; `present: false` is the
    // other half and needs no name, since a task holding none has nothing to name.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "worked-in", required: &["target"], refs: &["target"], strings: &["dir"], binds: false },
    // Which of a task's own controls the face draws, and which it does not. `opened` asks
    // *whose* record is standing there and answers it with a phrase off the record's face; this asks
    // what that face **offers to press**, which no phrase witnesses — a control that was taken away
    // leaves no word behind to look for, and the word its absence would be read by is on every other
    // card besides.
    //
    // `control` names one of the four (`status`, `drag`, `finish-creating`, `delete`) and `where` says
    // on which of the two faces a task wears them, the card or its own page. Both halves are worth a
    // step: `present: false` is the guard, and `present: true` beside it is what keeps a build that
    // drew nothing at all from reading green.
    //
    // A screen road alone — a terminal offers no controls, only commands, and what it refuses is
    // already `status`'s `refused:`.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "offers", required: &["target", "control", "where", "present"], refs: &["target"], strings: &["control", "where"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "field", required: &["target", "field", "equals"], refs: &["target"], strings: &["field"], binds: false },
    // What the answer that saved a decision said to check before its writing is ended. It is read off
    // that answer and nowhere else — no read of the decision hands it back — so `target` has to be a
    // decision a step of the same road saved. `present` says whether a check was due at all, and
    // `contains` names words it has to say.
    //
    // A terminal road alone: the check is said to the one who typed the command.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "asked-to-check", required: &["target", "present"], refs: &["target"], strings: &["contains"], binds: false },
    // The same reading on the other side of the store, for the same reason the task's own exists: a
    // decision's pane draws its doors off whether the writing is finished, and a build that drew them
    // all at both stages would let every road that only presses one of them read green. Pressing a
    // button says the button is there; nothing a road can press says a button is gone.
    //
    // **There is no `where`.** A task wears its controls on two faces and a road that did not say
    // which would pass on either half; a decision has one pane and nothing else draws these at all.
    //
    // The three are the ones the draft flag turns on and off, and the note about editing a settled
    // decision is not among them: it is drawn inside the form for editing rather than on the pane, so
    // reading it is a road that has opened that form — which is a different claim from what the pane
    // offers at rest.
    //
    // A screen road alone, like the task's: what a terminal offers is commands, and what it refuses is
    // said by the refusal itself.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "offers", required: &["target", "control", "present"], refs: &["target"], strings: &["control"], binds: false },
    // What that row carries, which is a name and never an id: a reader who cannot get back to the pane
    // still has something to read, and that is the whole of why the name is kept beside the way back.
    //
    // **Each road brings its own key, and neither is required of both**, because what can be asked is
    // not the same on the two faces.
    //
    // `shows` is the screen's: the name expected on the row. **It is the name the pane goes by now** —
    // a pane renamed since the record was written is found among the panes under the new name, and the
    // old one would send a reader looking for a row that is not on the screen
    // (`app/src/components/MadeIn.tsx`). **Where the pane is gone it is the name the record kept**,
    // which is the same rule read from its other end: there is no pane to be called anything today, so
    // what the row draws is what it was called when the record was written.
    //
    // `pane` is the terminal's, and it is the handle `create-in-pane` stood the pane up under. No name
    // reaches a road there: what a pane is called is kept on the pane's own row, which the window
    // writes and a terminal never does, so `decision show` prints the id alone — and an id is minted by
    // the run, which no road can spell. So what is asked instead is identity: the record names the pane
    // the create was typed in, which the driver knows both halves of.
    //
    // `present: false` is the other half on either face, and the road that walks it is one where the
    // record was made outside a pane: nothing is written down, so the row is not drawn and the line is
    // not printed.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "made-in", required: &["target"], refs: &["target"], strings: &["shows", "pane"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "listed", required: &["filter"], refs: &["target"], strings: &["filter", "position"], binds: false },
    // The row the panel left standing, and the fold it folded into — the decision-side twins of the
    // board's `narrowed` / `filters-folded`, and separate for the same reason the moves are. `listed`
    // above is the terminal's answer to the same question: it carries the narrowing as a `--filter`
    // line, where this one is read off the list a press already narrowed.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "narrowed", required: &["target"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "filters-folded", required: &["axes"], refs: &[], strings: &[], binds: false },
    // The same verdict on the other face, and the one the pair is most often written for: an axis
    // narrowed to tasks is refused here, and an axis narrowed to decisions is refused there.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "filter-refused", required: &["filter", "code"], refs: &[], strings: &["filter", "code"], binds: false },
    // Whether one decision points at another, named by the side the edge is read from (`supersedes`
    // / `superseded_by` / `builds_on` / `built_on_by` / `amends` / `amended_by`). A `field` path can
    // say an edge is *there*; only this can say it is gone, which is the whole of `unlink`.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "edge", required: &["target", "kind", "other"], refs: &["target", "other"], strings: &["kind"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "commit", required: &["target", "sha"], refs: &["target"], strings: &["sha"], binds: false },
    // What a timeline holds: the comments on an object, and the shared stream a task's own events
    // land in. `text` is what to look for; `present: false` asks that it is gone.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "commented", required: &["target", "text"], refs: &["target"], strings: &["text"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "commented", required: &["target", "text"], refs: &["target"], strings: &["text"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "activity", required: &["target"], refs: &["target"], strings: &["text", "kind"], binds: false },
    // The other side's entries on that same stream. It is an op apart from the task's rather than the
    // same one widened, because the two ask different questions. A task's history can be scoped to the
    // task and read whole, so a road can ask whether the stream is fed at all; a decision's cannot be
    // scoped by anything the surfaces offer, so a road has to name the entry it means — which is why
    // `event` is required here and there is nothing to narrow by kind.
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "activity", required: &["target", "event"], refs: &["target"], strings: &["event"], binds: false },
    // What a `store` action left behind: the archive on disk, and whether an export carries the row
    // for an object an earlier step made. `from` names the export the same way `target` names the
    // object, so both sides are checked back to a binding. `absent` asks the archive's bytes for a
    // word that must not be in them — the one question about a file Amenbo hands out that needs no
    // reading of its layout, and the only way to say a secret really stayed out of it.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "snapshot", required: &["target"], refs: &["target"], strings: &["absent", "contains"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "exported", required: &["target", "from"], refs: &["target", "from"], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Decision, op: "exported", required: &["target", "from"], refs: &["target", "from"], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Comment, op: "exported", required: &["target", "from"], refs: &["target", "from"], strings: &[], binds: false },
    // The two integrity reads, each by the command a user reaches for. `ok` is the verdict asked
    // of it; `validate` narrows to one object when a `target` is given. `doctor` also takes an
    // `issue` — the kind of problem to look for in what it listed — since most of what it raises is
    // a warning, and a warning leaves the verdict alone: without naming the kind there is no way to
    // say a problem appeared, or that a repair took it away.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "doctor", required: &["ok"], refs: &[], strings: &["issue"], binds: false },
    // How many blob files the store is holding. The sweep that reclaims them raises no issue and
    // reports nothing a machine reads, so what says it ran is the count going down.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "blobs", required: &["count"], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "validate", required: &["ok"], refs: &["target"], strings: &[], binds: false },
    // Whether the nudge named is standing on screen. A screen road alone — a nudge is put on a
    // surface, and a terminal has none to put it on. `shows` is the sentence the question is put in,
    // and it is what the reading is matched against: the id is the name the build declares the nudge
    // under, it never reaches a screen, and a line naming only that could not be judged from a shot.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "nudge", required: &["nudge", "present", "shows"], refs: &[], strings: &["nudge", "shows"], binds: false },
    // Whether the band saying where the plugins went is standing across the app. A screen road alone,
    // for the reason the nudge's is. There is only one such band, so `present` alone picks it out and
    // no id is named.
    //
    // `names` is the plugin list the band should be drawing, and it is the one thing on it a road may
    // read: those are the plugins' own names, the same in every language, where the sentences around
    // them are the interface's own and belong to whatever language the machine is set to. Left out,
    // the reading is that the band is there at all.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "handover", required: &["present"], refs: &[], strings: &["names"], binds: false },
    // What a command said **beside its answer** — the advisory a terminal puts on stderr on the way
    // past, which is where the same sentence about the plugins is said to a person who types rather
    // than presses. `shows` is the text it must carry and `present` says which way it is read.
    //
    // **A terminal road alone**, and the one reading whose act and reading are the same move: a
    // screen stands the sentence up and waits, so a road there reads a window that is already
    // holding it, while a terminal says it on the way through a command and is done. So this reading
    // types one — and the turn the build takes is taken by that typing, which is what lets the road
    // ask a second time and be told nothing.
    //
    // The words are quoted here, where a screen road would not quote the interface's own: the
    // terminal's advisories are the build's English and are not translated, so there is no language
    // for a road to be wrong about. `shows` is named either way rather than optional — a terminal
    // has other advisories it may put on the way past, so a road asking whether *anything* was said
    // would be asking about those too.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "advice", required: &["present", "shows"], refs: &[], strings: &["shows"], binds: false },
    // What the app's own menu bar carries — a heading, or a word inside one of the menus under it.
    // `shows` is that word and `present` says which way it is read, the same pair every reading takes.
    //
    // **A screen road alone, and one that names words of the interface on purpose.** Everywhere else
    // a road stays off the interface's own wording, because which language a machine is in is not a
    // road's to know; here the road has just said which language (`store set-language`), and what is
    // under test is whether the bar followed. A word named without the language having been set would
    // be the usual mistake, and the instruction says which language it is asking about.
    //
    // It is not read off a shot. The menu bar is not on the window a step is photographed at — it
    // stands above every window and belongs to whichever app is frontmost — and a menu that has not
    // been pulled down draws none of its items anywhere. So the reading is taken off the app's own
    // menu tree instead (`amenbo_verify_gui::reads_the_menu`), and the shot beside it is the screen
    // the operator stood at.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "menu-reads", required: &["shows"], refs: &[], strings: &["shows", "menu"], binds: false },
    // An attachment read back three ways: its own row, the owner's list it hangs in, and — for a
    // blob — the bytes coming out again, which is the only proof the ingest kept them.
    OpSpec { kind: Kind::Assert, domain: Domain::Attachment, op: "field", required: &["target", "field", "equals"], refs: &["target"], strings: &["field"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Attachment, op: "listed", required: &["target", "owner", "owner_kind"], refs: &["target", "owner"], strings: &["owner_kind", "position"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Attachment, op: "saved", required: &["target", "content"], refs: &["target"], strings: &["content"], binds: false },
    // What the row draws under itself, which is a screen road's alone: a terminal hands the bytes
    // back by saving them out (`saved` above), and nothing there is drawn. `target` is the record the
    // attachment hangs on rather than the attachment, because that is what an operator opens and what
    // the screen names; `file` picks the row out among the record's own, and `shows` is the words the
    // preview has to have drawn out of it.
    OpSpec { kind: Kind::Assert, domain: Domain::Attachment, op: "preview", required: &["target", "file", "shows"], refs: &["target"], strings: &["file", "shows"], binds: false },
    // The repository-side gates: what the lint found in a file, and what is in a hook slot.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "lint", required: &["path", "hits"], refs: &[], strings: &["path"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "hooks", required: &["hook", "state"], refs: &[], strings: &["hook", "state"], binds: false },
    // Whether a task's checkout is standing — the directory and the branch together, because half of
    // either is not a state a fold may leave behind.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "worktree", required: &["target", "present"], refs: &["target"], strings: &["dir"], binds: false },
    // The way in that `worktree start` hands back: one `cd` line on stdout and nothing else, which is
    // the whole of its return value. It reads what the call wrote rather than the disk, so it has to
    // follow that call — the constraint every assert over a return value here carries.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "worktree-way-in", required: &["target"], refs: &["target"], strings: &["dir"], binds: false },
    // What `agent --json` recommends here, read by whether a named cycle — or a named step inside one
    // — is in what the reader was handed. `present: false` is the reading with the weight in it.
    //
    // **Advice a reader cannot act on is worse than none.** How to work in a folder is Amenbo's own
    // answer, and a good deal of it is git's: cutting a checkout per task, anchoring a commit's SHA,
    // offering the hooks. A reader whose folder git has never touched is told to do things there is
    // nothing to do them with, and the whole of the rest reads as advice from somewhere else.
    //
    // **The gate is per step and not only per cycle**, which is why `step` is here. A cycle whose
    // every line is git's comes off whole; one with a single line that stands without git — the lint
    // reads a path and standard input, and opens no repository — is kept for that line alone. Read at
    // the cycle's grain only, a build that dropped the cycle whole would pass, and the one
    // recommendation that reaches this reader would be gone.
    //
    // **It is a reading of the entry point and not of a source file.** What is under test is what the
    // shipped binary hands a reader standing in their own folder, which is where the folder is
    // actually looked at; the tables the advice is built from are held by tests inside the build.
    //
    // `dir` is that folder, and it is required rather than defaulted: what gates the advice is the
    // folder holding the pointer the run resolved, and a road that left it unsaid would be reading a
    // place where nothing is bound — a third state, and not the one this is about.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "agent-cycle", required: &["cycle", "present", "dir"], refs: &[], strings: &["cycle", "step", "dir"], binds: false },
    // Whether anything in this folder starts its AI on Amenbo at session start (`wired`), and — while
    // nothing does — which provider the folder is told about by name (`tool`). The two are one
    // question asked from either end: the answer Amenbo carries on every response until the paste
    // lands, and the silence that follows it.
    //
    // `wired` is the whole vocabulary here. A folder is wired or it is not: whether the hook then
    // fires, and whether what it injects reaches the model, is outside Amenbo, so nothing here says
    // enabled and nothing says it works.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch", required: &["wired"], refs: &[], strings: &["tool"], binds: false },
    // The same report read on one tool's own row (`tool`), and whether that row says wired (`wired`).
    // `ai-launch` above answers for the folder as a whole, and names only what Amenbo can point at —
    // a provider whose directory is right there. This one answers for a provider the folder shows no
    // sign of, which is the reader that opens a folder somebody else wired with a tool of their own:
    // it knows which harness it is where nothing in the folder does, and its own row is the only place
    // the answer is. Where a row says unwired it has to carry the way to that tool's text as well, an
    // answer that leaves the reader unable to act being no answer.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-tool", required: &["tool", "wired"], refs: &[], strings: &["tool"], binds: false },
    // The text handed over to make that happen: what it carries (`carries` — the launch instruction,
    // which is the one part of it that is not the provider's own shape) and the file it says to put
    // it in (`paste_into`). What is under test is the handing over, since Amenbo's whole part in this
    // is the text: a snippet that named the wrong file, or that injected something other than the
    // launch instruction, would leave a reader pasting in good faith and no better off.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-text", required: &["tool", "carries"], refs: &[], strings: &["tool", "carries", "paste_into"], binds: false },
    // What the screen says about the same wiring: the report standing on the project's own board, which
    // names the provider it traces (`tool`) and the file the text goes into (`paste_into`). The file is
    // the half that carries the reading, since it is the one thing on the road that appears nowhere else
    // on that screen — and that the report outlives an answer is the line the screen road exists for:
    // consent is not wiring, and only the paste landing ends the telling.
    //
    // `present: false` asks for the board without it, which is how a road says the report went: the file
    // is the one word that would be there, so its absence from the shot is the report's. It reads a
    // board and never a blank — a road that shot some other screen would pass it — so it is written
    // between a step that put the report there and one that brings it back.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-notice", required: &["tool", "paste_into"], refs: &[], strings: &["tool", "paste_into"], binds: false },
    // The record, read where the project keeps its own face. `answer` is `yes`, `no` or `unanswered` —
    // three states and not a truth value, because unanswered is what a project starts in: a screen that
    // could only say yes or no would report a refusal from a project nobody has answered for, and the way
    // out of a refusal would be offered where there is nothing to take back. The yes reaches the record
    // from the terminal, which is where the question is still put.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-answer", required: &["answer"], refs: &[], strings: &["answer"], binds: false },
    // The other half of that face: the button the answer is taken back with, read where there is nothing
    // left to take back. `ai-launch-answer: unanswered` says the record is gone and stops there, so a
    // build that left the way out standing open beside it passes that read — and offers a press that
    // undoes nothing.
    //
    // What it asks about is the drawing, not the wiring. A button shut in the markup is turned away
    // whatever it looks like, so the miss this exists to catch is the one only a hand meets: shut, and
    // drawn pixel for pixel like a button that can be pressed. Naming the attribute would close it on the
    // half that was already right.
    //
    // Hence a `Review`, twice over: a control refusing the hand leaves no text on a shot either way, and
    // what separates a shut one from a live one is paint. A screen road alone, like the press it reads —
    // a terminal writes the answer and never reads it back, so it has no face to clear it from, and none
    // to draw a way out shut on.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-consent-clear-shut", required: &[], refs: &[], strings: &[], binds: false },
    // A folder named among the ones that one text is still waiting on. Consent is answered for a project
    // and the paste lands in a folder, so what a reader who answered yes still owes is a list — and the
    // report puts its text up once with that list under it rather than repeating the request per folder.
    // The two halves need an op apiece: `ai-launch-notice` reads the text and the file it goes into,
    // this reads a folder standing under it, and a road that names more than one folder writes one step
    // each. `dir` is a plain name, the way `folder bind` takes one: where a folder sits is the run's to
    // decide, and what the scenario writes down is what it called the one it placed.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-folder", required: &["tool", "dir"], refs: &[], strings: &["tool", "dir"], binds: false },
    // The same folder read where it is listed whatever the board is carrying: the project's own settings.
    // A board holds one standing notice, so the report is only on it when nothing with a missing premise
    // is standing ahead of it — and the folders behind it go on waiting either way. This is the place
    // they are counted, which is what makes the board's single notice a choice of where to act rather
    // than a list quietly cut short.
    //
    // It names no tool, because the inventory does not: a folder that names no tool it uses waits on
    // every one in the catalog, so grouping the list by tool would put the same path up five times and
    // read as five folders left. What is outstanding is a folder.
    //
    // A `Review`, and not by omission: the same path is listed a second time on that screen, among the
    // folders bound to the project. A reading answers which words are on a shot and never which part of
    // it they came from, so one taken here would pass over a build that dropped the inventory entirely.
    // The shot is what an eye closes it by.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-waiting", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // The text itself, read on the project's own settings rather than on a report: the tool it is for
    // (`tool`) and the file it goes into (`paste_into`), the same two halves `ai-launch-notice` reads
    // and the same file carrying the reading.
    //
    // It is a separate op because what it stands against is the report being the only way there. Every
    // other face of this hangs on the notice, which falls silent the moment a folder is wired — and the
    // reader who most needs the text is the one who wired a tool and then changed to another. So this is
    // read where nothing is being reported, which is a state `ai-launch-notice` cannot be asked in: its
    // own line names a report, and `present: false` there is the absence rather than a way in.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "ai-launch-request", required: &["tool", "paste_into"], refs: &[], strings: &["tool", "paste_into"], binds: false },
    // One app's row on the screen `mcp-open` opens: whether that app already reaches Amenbo at all, the
    // folder its entry names when it does, and — where the road is about them — the projects standing
    // ticked on it.
    //
    // `projects` is the row's own opening state, which is read off the settings rather than remembered:
    // a reader who has set this app up before has to arrive at their own selection, and a build that
    // opened every row empty would have them rebuild it before touching anything. It is a list because
    // the selection is one, and the reading is exact — a project ticked that the entry does not reach
    // is as wrong as one missing.
    //
    // The folder is a second word rather than part of the first because the two are separately true:
    // an app is set up for *some* folder, and which one is the half a reader cannot work out — an entry
    // pointing at a folder nobody works in is drawn exactly like one pointing at the right folder. A row
    // saying "set up" with nothing after it is still the truth, so `dir` is named only where the road is
    // about which folder was named.
    //
    // `set` alone is a `Review`: both answers are words of the interface, and which of them is standing
    // is not something the presence of text can settle. Named with a `dir`, the folder is the reading —
    // it is the reader's own path, which the interface has no word of its own for.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "mcp-app", required: &["app", "set"], refs: &[], strings: &["app", "dir"], binds: false },
    // Which of the two roads that same row offers: the file Amenbo writes for the one app that cannot
    // run a command, or the request handed to the AI every other app has of its own. One row draws one
    // of them, and which it is is the catalog's word rather than the screen's.
    //
    // It is read rather than pressed because pressing is where the road would end anyway — a request
    // goes to the clipboard, which no shot reads back, and a file goes wherever the reader picks. What
    // is under test is that the two rows are not offered the same thing, which is what a build folding
    // both roads into one button would break in silence.
    //
    // A `Review`: what separates the two is the label on a button, and a label is a word of the
    // interface.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "mcp-road", required: &["app", "road"], refs: &[], strings: &["app", "road"], binds: false },
    // That same road, read while the row has nothing ticked. What is ticked *is* what goes over — the
    // file names those folders and the request carries them — so an empty selection has nothing to hand
    // anybody, and the road has to say so before it is pressed rather than after: a request handed over
    // naming no folder is written into another app's settings as an entry that cannot run, and by then
    // it is in a file Amenbo does not own.
    //
    // It takes `road` for the same reason `mcp-road` does: which button a row carries is the catalog's
    // word, so the step names the one it means by what that button does.
    //
    // A `Review`, like the other way out drawn shut: what separates a shut button from a live one is
    // paint, which leaves no text on a shot either way. A screen road alone — a button is a face, and
    // the CLI has none.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "mcp-road-shut", required: &["app", "road"], refs: &[], strings: &["app", "road"], binds: false },
    // Ticking a row's projects and taking the road it offers — the one move on this screen that writes
    // anything. What goes out is the **whole** selection every time, so the step names every project
    // that is to be ticked and says the rest are to be left clear: a build that added to what was there
    // instead would pass a road that only ever named one.
    //
    // It is an action rather than an assert because what it produces leaves Amenbo — a request goes to
    // the clipboard and a file goes wherever the reader picks — so what is read afterwards is the app
    // it was carried into (`mcp-in-app`) and the row itself, read again.
    OpSpec { kind: Kind::Action, domain: Domain::Repo, op: "mcp-choose", required: &["app", "projects"], refs: &[], strings: &["app"], binds: false },
    // Where that file ends up: the app itself, with Amenbo standing among its servers and a tool of
    // Amenbo's under it. One app only, and the one the file road is for — it is the single app whose
    // settings Amenbo writes with nobody in between, so a format it got wrong is Amenbo's fault and
    // nothing catches it short of the app reading the file. Every other app is handed a request its own
    // AI carries out, and what Amenbo owns there is the wording, which a harness can hold up on its own.
    //
    // Named tool by tool for the reason the protocol road names them so: what a road is about is one
    // tool being reachable, and the whole set would fail on a tool nobody was asking about.
    //
    // Not `Domain::Mcp`, though this is the protocol coming up: that domain is the harness speaking it
    // — a server it stood and calls it made over two streams — and here the speaking is the app's. What
    // is read is another program's screen, which nothing in this workspace drives, so the step belongs
    // beside the fold that wrote the file rather than beside the calls.
    //
    // It is a `Review`, and further out than the others: the reading behind an OCR verdict is taken off
    // a shot of the build under test, and the window worth reading here is a different program's. The
    // instruction asks the attending AI for that shot, which is the evidence the step leaves.
    OpSpec { kind: Kind::Assert, domain: Domain::Repo, op: "mcp-in-app", required: &["app", "tool"], refs: &[], strings: &["app", "tool"], binds: false },
    // A project as it is read back: one row's fields, and whether it is in the listing at all (and
    // where). `archived: true` asks the listing that carries the archived ones.
    OpSpec { kind: Kind::Assert, domain: Domain::Project, op: "field", required: &["target", "field", "equals"], refs: &["target"], strings: &["field"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Project, op: "listed", required: &["target"], refs: &["target"], strings: &["position"], binds: false },
    // Whether the project draws the image it was given, read on the face it was given one from. The
    // absent side is not a blank: with no image a project draws its colour with the first letter of its
    // name on it, so the instruction names that fallback rather than asking an eye to find nothing.
    //
    // A screen road alone, and a `Review` it could be nothing else than: what stands on the shot is a
    // picture, and a reading answers which words are on one.
    OpSpec { kind: Kind::Assert, domain: Domain::Project, op: "icon", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // An axis as it is read back, by name: is it defined, and does it carry the value named?
    //
    // `side` asks a different question of the same listing — not whether the axis is defined but
    // whether the side named is offered it at all — and an axis narrowed off a side is defined exactly
    // as much as ever, so the two answers come apart there and nowhere else. `target`
    // rides with it for the face that has no listing to read the offer off: a screen reads it as the
    // control a record's own pane keeps per axis, so the road names the record whose pane is opened.
    //
    // A `value` on that face narrows the reading one step further, to whether the control offers that
    // value as an answer — which is the same question the terminal's listing answers, a closed value
    // being left out of both. The record is what the two come apart on: the pane goes on drawing a
    // closed value the record already carries, so a road reads the picker twice, once on a record
    // holding the value and once on a record that would newly take it.
    OpSpec { kind: Kind::Assert, domain: Domain::Dimension, op: "listed", required: &["dimension"], refs: &["target"], strings: &["dimension", "value", "side"], binds: false },
    // Whether one of the axis's values is closed. `listed` above asks what the axis still offers, and
    // a closed value is exactly what has stopped being offered while staying on the axis — so the two
    // together are what separates a value retired from one deleted, which neither says alone.
    // `equals: false` is the same reading after the way back was taken.
    //
    // The value has to be on the axis: one that is not there is a step naming the wrong value, not a
    // value that is open, and it is called that rather than answered — the line `key` draws too.
    OpSpec { kind: Kind::Assert, domain: Domain::Dimension, op: "closed", required: &["dimension", "value"], refs: &[], strings: &["dimension", "value"], binds: false },
    // Where that press lands: the classification panel open, scrolled to the axis named and marking its
    // row, so a reader who came from the task finds the value to close without hunting the panel for it.
    //
    // A screen road alone, and a `Review`: the mark is a frame drawn round the row, a style rather than
    // a word on a shot.
    OpSpec { kind: Kind::Assert, domain: Domain::Dimension, op: "focused", required: &["dimension"], refs: &[], strings: &["dimension"], binds: false },
    // The key an axis answers to, or one of its values where `value` names one. Read apart from
    // `listed` because it is a different question: that one asks whether the axis is defined at all,
    // and a row whose key was quietly left as its id-derived default is defined exactly as much as one
    // somebody named.
    OpSpec { kind: Kind::Assert, domain: Domain::Dimension, op: "key", required: &["dimension", "equals"], refs: &[], strings: &["dimension", "value", "equals"], binds: false },
    // What a card says about how its task is classified — the value carried on one axis, read off the
    // board with nothing opened. A screen road alone: a listing has no card, and the question is
    // about a surface rather than about the filing, which `dimension listed` and the
    // `dim:` filter already answer. The axis is named beside the value because whether the card draws
    // it at all is the axis's answer, so a step that named the value alone would not say what is
    // being asked of.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "carded", required: &["target", "dimension", "value"], refs: &["target"], strings: &["dimension", "value"], binds: false },
    // Which bucket of the "what to do now" view a task lands in (`overdue` / `due_today` /
    // `in_progress`) — the view is assembled from days, so the bucket is not the task's status field.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "status-bucket", required: &["target", "bucket"], refs: &["target"], strings: &["bucket"], binds: false },
    // What a smart view's row says before anyone opens it: how much stands on one of the steps it warns
    // on, read off the badge beside its name. `step` is the ladder's own word for what a colour asks of
    // the reader (`stop` / `heed`) rather than the colour itself, so a road is written against a
    // meaning and not against a palette. `count: 0` is the other half of the claim — a step with
    // nothing on it draws no badge at all, which is what keeps a quiet row quiet.
    //
    // A screen road alone. Being told without asking is the whole subject, and a terminal is only ever
    // asked; what it answers when asked is `status-bucket`'s.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "view-warns", required: &["view", "step", "count"], refs: &[], strings: &["view", "step"], binds: false },
    // Which of the two widths that column is standing at. `names` is what tells them apart because
    // it is the only thing folding takes: the marks and the icons are drawn at both widths, and the
    // words beside them and the headings over them at one.
    //
    // A screen road alone, for the action's reason.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "sidebar-drawn", required: &["names"], refs: &[], strings: &["names"], binds: false },
    // And what that view holds once it is opened. Apart from `listed`, whose filter the road writes
    // out: a smart view carries a selection of its own, so what is under test is that selection
    // agreeing with the warning the row gave — never a filter the road could have spelled to match.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "view-lists", required: &["target", "view"], refs: &["target"], strings: &["view"], binds: false },
    // Which smart view the sidebar has selected. It is what a walk back along the window's trail is
    // read for beside what the screen draws: the sidebar and the screen are two claims about where the
    // window is, and a trail that moved one without the other leaves them pointing at two places.
    //
    // A screen road alone, for `open-view`'s reason.
    OpSpec { kind: Kind::Assert, domain: Domain::Task, op: "view-selected", required: &["view"], refs: &[], strings: &["view"], binds: false },
    // The three faces the store shows of itself, each a dotted path into what that read prints:
    // `config` its settings, `identity` the name and the hardware it was raised on, `update` what a
    // check for a newer build comes back with.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "config", required: &["field", "equals"], refs: &[], strings: &["field"], binds: false },
    // What this device holds and which of them is on. One field read out of one listing, the way
    // every other `field`/`equals` assert here works. `on` is the field worth asking for: what
    // ships with the build stands in the same listing as what was taken in, so a row named by its
    // place in it moves the day a fifth one ships.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "skin-list", required: &["field", "equals"], refs: &[], strings: &["field"], binds: false },
    // What a skin's own materials come to on screen, once it is on: `background` for the pictures
    // behind the surfaces, `icons` for a drawing standing in place of one this build ships (`name`
    // says which), `font` for the face the text is set in. A skin that carries none of them is a
    // skin of colours, and this is the step that separates the two.
    //
    // A screen road alone, and a `Review` it could be nothing else than: a picture, a drawing and a
    // letterform are each a picture, and a reading answers which words are on a shot. The terminal
    // has no face for it — the check says what a file carries, and whether it reached the screen is
    // a different question, which is the one worth a step.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "skin-material", required: &["material"], refs: &[], strings: &["material", "name"], binds: false },
    // What the panel says about a file whose name the device already holds: that taking it in puts
    // this one in place of that one, and which version each of the two is. It is the only warning
    // a reader gets before a skin of theirs is written over, and the press that takes it in is the
    // same press either way — so a build that stopped saying it would replace a person's own file
    // on a screen that read exactly like a first import.
    //
    // A screen road alone. The terminal asks outright and takes an answer, which is a different
    // move and not a sentence on a panel.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "skin-replaces", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "identity", required: &["field", "equals"], refs: &[], strings: &["field"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "update", required: &["field", "equals"], refs: &[], strings: &["field"], binds: false },
    // Which of the two a facet's slot holds: the image registered for it, or the pattern Amenbo draws
    // for a face that has none. The absent side is not a blank, so the instruction names that pattern
    // rather than asking an eye to find nothing.
    //
    // A screen road alone, and a `Review` it could be nothing else than: both sides are a picture, and
    // a reading answers which words are on a shot.
    OpSpec { kind: Kind::Assert, domain: Domain::Store, op: "avatar", required: &["facet"], refs: &[], strings: &["facet"], binds: false },
    // Whether a folder is bound, asked from inside it — and, with `project`, which one it names.
    // `resynced` asks the other half: whether the guidance block there is at this build's version,
    // which is answered by a resync finding nothing left to write.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "bound", required: &["dir"], refs: &["project"], strings: &["dir"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "resynced", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // The other side of the same relation: not what the folder says, but what a **project** says about
    // its folders — the list its own settings offer, which is where a person goes to open one. The two
    // readings are worth keeping apart, because a folder re-pointed at another project is the one case
    // where they can disagree: the pointer names the new project the moment it is written, while the
    // list is an index that has to be kept up with it. `present: false` is that half — the project the
    // folder left no longer offering a way into it.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "listed", required: &["dir", "project"], refs: &["project"], strings: &["dir"], binds: false },
    // How many folders the project the last `unbind` was taken from has left. Taking the last one off
    // goes through like any other — re-homing folders means taking them all off before putting them
    // back, so a count that refused would force an order rather than protect anything — and what
    // stands in for the refusal is the answer saying what is left. `left: 0` is that line under test.
    //
    // It has to **follow its unbind**, the way every assert on a return value follows its call: the count is part
    // of what that command answered, and afterwards there is only the state it left, which reads the
    // same whether the answer said anything about it or not. The reading is taken on the number and
    // not on the sentence beside it: the same fact is published both ways on purpose, so that a
    // machine has something to read without parsing a line written in the reader's own language.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "folders-left", required: &["left"], refs: &[], strings: &[], binds: false },
    // What Amenbo says in a folder whose project has one that vanished: it stops, rather than going
    // quietly to work in whatever is left — and the answer lines the gone bindings up **by id**,
    // beside the command that re-points each of them.
    //
    // That listing is the whole door. An id is a number the store assigns and publishes nowhere else,
    // so a reader who was never shown it cannot pass it, and neither can anything else: this assert is
    // also where the road learns the number its `rebind` then hands back. `dir` is the folder the
    // question is asked from — any folder of that project that is still there, the moved one's new
    // home included — and `gone` names the folder whose old path has to be in the answer, so it
    // follows that folder's `move`.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "vanished", required: &["dir", "gone"], refs: &[], strings: &["dir", "gone"], binds: false },
    // The binding as the re-point answered for it: the id it kept, the folder it names now (`dir`),
    // and the path it named before (`previously`, the folder that moved).
    //
    // Read off that answer and not off the store, for the reason `folders-left` is: a binding's id is
    // in no read Amenbo offers, so the state left behind is the same shape whether the row moved or a
    // new one was recorded under a new number. What tells the two apart is the answer saying which
    // row it was, and it says it once. So this has to **follow its `rebind`**.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "repointed", required: &["dir", "previously"], refs: &[], strings: &["dir", "previously"], binds: false },
    // A folder another store claimed, met from a build that is not that store: the work stops, and the
    // answer names the store the folder belongs to — which binary to run instead is the reader's to
    // know, and nothing else on screen or on the wire says it.
    //
    // Refusing is the line under test rather than the reading. What stood here before was a warning,
    // and a warning is answered by the write that follows it: by the time anyone reads the sentence,
    // the command has already gone to work in the wrong project. So the verdict is taken on the door
    // being shut — the guard is asked before a store is opened at all — and the store's name is read
    // off the refusal, since a refusal that will not say whose folder this is leaves the reader
    // nowhere to go.
    //
    // `dir` is the folder the question is asked from, so this follows that folder's `foreign-pointer`,
    // and `store` is the name that has to be in what comes back.
    //
    // On screen there is no command to turn away — the interface holds its own store open the whole
    // time — so what answers for the same line is the row that lists the folder: it names the store
    // the folder belongs to, and stops calling the folder one an AI can be started in. The two roads
    // meet at the naming, which is the half a reader can act on either way.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "claimed", required: &["dir", "store"], refs: &[], strings: &["dir", "store"], binds: false },
    // The warning a project with no folder linked carries on its own board, and the one move that ends
    // it standing beside it. How much work the board holds is not part of the question: a project
    // carrying forty cards and no folder is exactly the one nothing else on the screen speaks about, so
    // the warning stands above those cards rather than in place of them.
    //
    // `absent` is judged the way `ways-in` is, the other way round. What it names is the command the
    // board's other two standing notices both hand over — the first loop's request, and the wiring text
    // — so a reading that comes back without it is what says this notice is standing alone. The
    // warning's own words are the interface's, in whatever language the app is in, and there is nothing
    // in them a reading could be held to.
    //
    // GUI only, and not by omission: which notice a board carries leaves behind exactly the rows the
    // others do. There is no read to ask, and the screen is the only witness.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "none-linked", required: &["absent"], refs: &[], strings: &["absent"], binds: false },
    // What a project with no work in it yet hands its reader: the loop that joins the two ends — the
    // reader asks their AI, the AI writes to Amenbo, and what it wrote lands on the board. Every move
    // the interface can make on their behalf it makes, so the whole of it is one press: a terminal
    // opens inside the linked folder and the agent in it is handed the request before it starts.
    //
    // `hands_over` is the words that request has to carry, and what they name is the command the AI is
    // sent to run before it does anything else. It is the one part of the card that is the same in
    // whatever language the app is in, so it is the part a reading can be held to — and it is read off
    // the way out to the reader's own terminal, which is where the request is written down now that
    // nobody on the one press has to paste it.
    //
    // GUI only, and not by omission: none of this reaches the store. A request that lost the command,
    // and a terminal opened somewhere other than the linked folder, leave exactly the rows behind
    // that a working one does — so there is no read to ask, and the screen is the only witness.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "first-loop", required: &["hands_over"], refs: &[], strings: &["hands_over"], binds: false },
    // Where that loop sits among everything else the same screen offers, written as one line naming
    // the order. A reading says which words are on a shot, never which of them came first, so this is
    // a `Review` — and is written down for exactly that reason: an arrangement is what a build
    // reorders without a single assert going red.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "first-loop-order", required: &["order"], refs: &[], strings: &["order"], binds: false },
    // The press itself — the one move the loop offers, taken rather than read. It goes to the
    // workspace with a pane already open in the linked folder, which is the whole of what the
    // loop promises and the one part of it no reading of the card reaches.
    //
    // It carries nothing. Which folder the pane works in and which project it belongs to are both
    // the card's own to know — the card is a project's, and the folder is the one it names above the
    // press — so a step that named either would be handing the screen an answer it is under test for
    // having. What the pane landed under is read afterwards, off the face itself, by the roads that
    // read any other pane (`workspace go-project`, `workspace pane`).
    OpSpec { kind: Kind::Action, domain: Domain::Folder, op: "start-terminal", required: &[], refs: &[], strings: &[], binds: false },
    // The ways in a reader is offered before there is a folder to work in: raise a project, or open
    // one this device already holds. Both are the interface's own to carry out, and what says so is
    // that neither hands over anything to type — `absent` names the words a card pointing at a
    // terminal would carry, and they have to be nowhere on the screen.
    //
    // GUI only, and not by omission: a folder linked from a terminal is a folder linked, so a card
    // that hands over the command leaves behind exactly the rows the one that links it does. There
    // is no read to ask, and the screen is the only witness.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "ways-in", required: &["absent"], refs: &[], strings: &["absent"], binds: false },
    // The second of those ways, once the steps above have opened it and answered it: it asks which
    // project the folder is to be linked to, and the choices are the projects this device holds.
    // `project` names the one the card is left asking for. It is a `Review` rather than a reading:
    // the same name sits in the list of projects down
    // the side of every screen, and a reading says which words are on a shot and not which part of
    // it they came from — so the card is what an eye is shown, and the shot is what it is closed by.
    OpSpec { kind: Kind::Assert, domain: Domain::Folder, op: "open-existing", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // Amenbo spoken to rather than typed at. A host starts one server for a set of folders, and
    // everything after that goes over the two streams — so the road is the protocol's shape rather
    // than the store's: stand a server, read what it publishes, call through it, read what came back.
    //
    // `serve` starts it for the folders named, and holds it up for the rest of the road — a server
    // dropped after the step that stood it would leave every later step talking to a closed pipe. It
    // also settles the handshake and takes the tool list once, which is what `offers` then reads: a
    // list fetched again per assert would be a second question, and the one worth asking is what this
    // server published when it came up.
    //
    // `dirs` is a list even when it holds one folder, because a set of one is what the server is
    // given — the spelling says so rather than leaving a road to imply it.
    OpSpec { kind: Kind::Action, domain: Domain::Mcp, op: "serve", required: &["dirs"], refs: &[], strings: &[], binds: false },
    // `call` is a tool called by name, in the folder `dir` names, with the words the caller sends
    // under it — `args` verbatim. The folder is required
    // here because it is required there: every tool takes one and none of them defaults it, so a road
    // that left it out would be walking a call no host can make. Naming one the server was not given
    // is a road too — the answer is out of reach, and that is a document like any other. What comes
    // back is read by `answered`, for the reason every other returned document is read by an assert of
    // its own: a call's answer is a document, and the step that made the call has no verdict to give
    // about it.
    OpSpec { kind: Kind::Action, domain: Domain::Mcp, op: "call", required: &["tool", "dir"], refs: &[], strings: &["tool", "dir"], binds: false },
    // What the standing server publishes: one tool, present or absent. Named one at a time rather
    // than as a list, because what a road is about is a tool being reachable — and a road that named
    // the whole set would fail on a tool nobody was asking about.
    OpSpec { kind: Kind::Assert, domain: Domain::Mcp, op: "offers", required: &["tool", "present"], refs: &[], strings: &["tool"], binds: false },
    // And what the last call came back with. `ok` is the half a protocol error cannot say: a tool that
    // ran and refused is a *result* that is marked as an error, not a fault of the transport, so the
    // model reads the refusal instead of the host swallowing it. `contains` is the words that refusal
    // — or that answer — has to carry, since a road about a door being shut is about which door.
    OpSpec { kind: Kind::Assert, domain: Domain::Mcp, op: "answered", required: &[], refs: &[], strings: &["contains"], binds: false },
    // ── the hourly wake-up ────────────────────────────────────────────────────────────────────────
    // Being woken is the whole of what a tick does, and what it reports on the way past is the whole
    // of what can be read about it: the day mark it leaves behind has no face of its own, and asking
    // for one would be a command written for this harness rather than for a reader. So the wake is
    // the assert — it carries out one hour's turn and judges what came back, which is exactly what a
    // scheduler would have got.
    // ---- notifications: the device's shelf, and what a project sends through it ----
    // Raising is one step and connecting is the next, because that is the order the store takes them
    // in: a credential needs a row to hang off, so there is no shape where a target arrives complete.
    // It binds, since everything after it names the target it raised.
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "raise", required: &["kind", "name"], refs: &[], strings: &["kind", "name"], binds: true },
    // The connection, written whole the way a form saves it. `secret` is the credential — a webhook
    // URL, a mail password — and it is a `with` key like any other here because a scenario is a
    // document nobody's real one belongs in: what a road writes is a value shaped like one.
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "connect", required: &["target"], refs: &["target"], strings: &["secret", "smtp_host", "smtp_user", "mail_from"], binds: false },
    // Where a newly created project starts out pointing. It changes nothing about the projects
    // already standing, which is the half a road has to walk to tell a default from a tier.
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "mark-default", required: &["target"], refs: &["target"], binds: false, strings: &[] },
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "remove", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The project's own switch. Apart from the selection on purpose: a fortnight away is one move,
    // and the settings are still standing on the way back.
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "report", required: &["on"], refs: &[], strings: &[], binds: false },
    // One target carrying this project's notifications, or no longer. A project may carry several,
    // which is what lets one reach a channel and an inbox at once.
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "carry", required: &["target", "on"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "address", required: &["to"], refs: &[], strings: &["to"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Notify, op: "choose", required: &["event", "on"], refs: &[], strings: &["event"], binds: false },
    // Asserts. The shelf row is read for the one thing the connection cannot say for itself — whether
    // a credential is held — because that is what decides whether the target can send at all, and the
    // value is never read back by anybody.
    OpSpec { kind: Kind::Assert, domain: Domain::Notify, op: "shelved", required: &["target", "credential"], refs: &["target"], strings: &[], binds: false },
    // What this project does with the shelf. `target` and `event` are each read where the step names
    // one, so a road can say "on, through this, reporting that" in the three steps it is three facts.
    OpSpec { kind: Kind::Assert, domain: Domain::Notify, op: "reports", required: &["on"], refs: &["target"], strings: &["event"], binds: false },
    // Whether the settings are usable, read without a message leaving. What that can mean is the
    // kind's — a relay is connected to, a webhook has the shape of its URL read — so a road saying
    // "usable" of a Slack target is saying the smaller thing on purpose.
    OpSpec { kind: Kind::Assert, domain: Domain::Notify, op: "usable", required: &["target", "yes"], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Tick, op: "woken", required: &["purpose", "carried_out"], refs: &[], strings: &["purpose"], binds: false },
    // What the run did to the registration the scheduler holds, read and never written. **No op here
    // registers one**: a registration is written outside the throwaway store this run makes — into
    // the launchd, systemd or Task Scheduler of whatever machine the gate is running on — and a road
    // that left one behind would leave an hourly timer on a release box. `be-offered-a-start-at-login`
    // draws the same line for the login registration. The half that registers is walked on the real
    // machines. `changed` is the difference across the run and not the machine's absolute answer,
    // because the throwaway store does not reach that far: on a machine where somebody uses the
    // hourly tick, a road asking whether one is held would read their registration and go red.
    OpSpec { kind: Kind::Assert, domain: Domain::Tick, op: "holds", required: &["changed"], refs: &[], strings: &[], binds: false },
    // The other half of the tick is the device's consent, and it is met on a screen:
    // a band across the whole app puts the question, and a row in Amenbo's own settings holds the
    // answer afterwards. Screen roads alone, the next four ops — the terminal's way in is
    // `tick install`, which asks nothing — so the CLI driver never meets them as steps.
    //
    // Whether the band is standing. It comes up only while three conditions hold together — the
    // device unanswered, a dated task still open, some project reporting `task.due` somewhere it can
    // reach — so the `present: false` half is what a road reads after any one of the three has
    // gone, and the road that proves the gate is the one that takes a single condition away.
    OpSpec { kind: Kind::Assert, domain: Domain::Tick, op: "banner", required: &["present"], refs: &[], strings: &[], binds: false },
    // The answer given on it. It travels as a value rather than in the op's name, the way a consent
    // answer does everywhere else: `start` writes the yes, `never` the no, `later` no answer and the
    // day the question was put off to. All three are walked — unlike the login nudge, a yes here can
    // be taken back on the settings row before the run ends — but what a road may read after a
    // `start` is the answer having landed, never the machine's registration as an absolute: the
    // registration lives outside the throwaway store, so `holds` reads it as a difference across the
    // run, and that line holds here.
    OpSpec { kind: Kind::Action, domain: Domain::Tick, op: "banner-answer", required: &["answer"], refs: &[], strings: &["answer"], binds: false },
    // Where the settings row stands: `on` is a device that answered yes, `off` one that answered no
    // — or was never asked, the row having two positions over the answer's three states, since what
    // an unanswered device holds on the machine is what off already says. The row is the way back
    // the band does not give — a no is taken back here and nowhere else — so what a road reads off
    // its position is that the way back is standing where a reader would look for it.
    OpSpec { kind: Kind::Assert, domain: Domain::Tick, op: "setting", required: &["position"], refs: &[], strings: &["position"], binds: false },
    // And moving it. `on` answers yes, `off` answers no, and the registration moves with the answer
    // — written before the yes is kept, taken away with the no — so a switch that moved is a timer
    // that moved. What a road asserts after it stays on the answer's side of that line, as it does
    // after the band.
    OpSpec { kind: Kind::Action, domain: Domain::Tick, op: "set", required: &["position"], refs: &[], strings: &["position"], binds: false },
    // The band already put off — a premise (see PREMISE_OPS), not a screen move. "later"'s whole
    // meaning is one day of quiet, and the band is judged once at launch, so no press this run makes
    // can show either half of it: the same-day silence needs a launch *after* the press, and the
    // return needs a day to have passed — which, like the passage of time `store worn-in` stands up,
    // a road can only be given. `when` is `today` (pressed before this launch, the quiet still
    // running) or `yesterday` (pressed a day ago, the quiet spent); the band returns after one day,
    // so anything further back is the same world as `yesterday`.
    OpSpec { kind: Kind::Action, domain: Domain::Tick, op: "deferred", required: &["when"], refs: &[], strings: &["when"], binds: false },
    // ── the workspace ─────────────────────────────────────────────────────────────────────────
    // Amenbo is one window with two faces and, for whoever wants them side by side, two windows.
    // Every op below is the screen's, bar the one premise that opens the block: what they are about
    // is where a running terminal is drawn, and a terminal is the one surface a reader is already
    // typing in — there is nothing for the CLI driver to walk, and no gap in it.
    //
    // The exception, and the reason it is one. What a pane can be opened *with* is not a record and
    // not a screen either: it is which agents this machine has installed, which the build asks by
    // running the pane's own login shell over the operator's `PATH`. So a road that means to read the
    // row of them has to be told what is on the machine before the app comes up, and this is the step
    // that says so. It stands programs up in a directory the app is launched with in front of its
    // `PATH` (`amenbo_verify_cli::domain::workspace`), which is a premise like any other — the world
    // standing before the road is walked — and is the screen's own moves' opposite.
    //
    // `count` is a **floor and never a ceiling**: nothing the harness hands the app can take an
    // install away from the operator's machine, so a road may ask for a row with more than one thing
    // on it and may not ask for one with less. That is the one shape worth standing up in any case:
    // where several can be started and nobody has chosen, the frame comes up asking, and that is a
    // state no machine's own `PATH` can be relied on to be in.
    //
    // `models` is how many models each of those agents answers with when the frame asks what it can
    // be started on — the second question a stand-in is put, and the one a road walking the model row
    // needs an answer to. Left off it is none, which is what a stand-in that says what it is and
    // stops answers, and the row then draws the shape a provider with no list door gives. Asked for,
    // each stand-in answers in its own provider's shape, the names being the harness's own
    // (`amenbo_verify_cli::domain::workspace`): a road never writes a real model name, because the
    // names on that row belong to the tools and to the account a run is signed in to.
    //
    // `then` is what a stand-in does once it has printed: `ends` — the default, and the pane every
    // road before this one read, with the output standing and nothing running — or `reads`, which
    // stays open and prints back every line it is given. A road that **moves a running pane** to
    // another model needs the second, and for two reasons at once: there is no control on a frame
    // whose program has gone, and what says the move arrived is the program that was given it.
    //
    // `runs` is the third, and it is `reads` with the line carried out after it is printed. What it
    // buys is a pane of an agent a road can type a command into: the only other pane a road can say
    // anything in is a plain shell, and a shell is the one pane with no way back into it — so a
    // record made at one names no session anybody could return to. A road that needs a record made in
    // a session that can be gone back into stands up this shape and types the create at it.
    //
    // `comes-back` is whether one honours a way back it is handed, and it is true unless a road says
    // otherwise. A stand-in issues no sessions, so every handle it ever sees is one it did not make;
    // carrying on regardless is what the roads that open the app again and find their panes resumed
    // read, and `false` is the stand-in that says so and exits at once. That second one is the only
    // way a road reaches what a pane says when the conversation behind a way back is not there any
    // more (`app/src/talk/terminal.ts`, `whyItStopped`).
    //
    // One that stays also **says so when it is stopped**, in a word of its own printed as it goes
    // (`amenbo_verify_cli::domain::workspace`). It is what lets a road read a press that ends a
    // program: a program that died quietly leaves a mark and a fresh prompt, which are the two a
    // shell was already drawing and nothing a shot can tell from the ones before the press.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "can-start", required: &["count"], refs: &[], strings: &["then"], binds: false },
    // One of those taken back off the machine, **part way along the road** — which is what `can-start`
    // cannot do, being a premise and settled before the app comes up. What it is for is an agent that
    // goes while a run is using it: a run looks again each time it opens a step (`amenbo_core::ops::automation_step::open`), and a
    // road can only reach that look with the agent there at the launch and gone by the next step.
    //
    // **It is the harness's step, not the operator's.** The directory it takes the program out of is
    // the run's own, and nobody at the screen can name it — so the harness does it before the step is
    // handed over, the way it runs the app again (`store run-again`), and the operator is told what was
    // done. `command` is the program's name rather than an agent's id, because a program is what is
    // taken: a step naming `codex-cli` is started as `codex`.
    //
    // Only a stand-in the premise wrote can be taken, and the harness asks afterwards whether anything
    // else answers for the name — the operator's install, uncovered — and refuses where something does
    // (`amenbo_verify_cli::take_away`).
    //
    // **The app does not notice by itself.** What a step is judged against is the answer the device's
    // settings last kept, so a road taking one away has something ask the machine again before the
    // step it means to refuse is opened — the build screen asks as it is opened, and keeps what comes
    // back for the next reader.
    //
    // A screen road alone. The CLI driver starts a run that opens no steps, so there is no look for
    // this to be reached by.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "take-away", required: &["command"], refs: &[], strings: &["command"], binds: false },
    // Which face the one window is showing. Pressed rather than arrived at: the segments are the only
    // way between the two, and a road that could not name which it pressed could not say which face
    // the assert after it read.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "show-face", required: &["face"], refs: &[], strings: &["face"], binds: false },
    // The way in. A face with no folder yet has one control on it, and pressing it is the whole of the
    // first run: the folder chosen is the one the AI is shown, it becomes a project's, and the pane
    // opens in it. It is an action rather than a premise because it is the road every other terminal
    // step stands on — a pane exists because somebody chose where it runs. `dir` is a name and not a
    // path, the way `folder bind`'s is: which folder the run works in is the run's to decide, and what
    // a road writes down is what to call the one it picked.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-folder", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // Getting the pane to a plain shell — a terminal with no agent started in it. A folder with an
    // agent on it opens on one, which is what a reader wants and what a road cannot speak in: what an
    // agent does with a line typed at it is the agent's own, so a gate resting on one carrying out a
    // command rests on a promise nothing holds it to. Every road that says something *in* a pane
    // takes this step first, and what it says afterwards is said to a shell. One op rather than
    // three, because the shell is reachable from every shape the face can come up in — which is the
    // whole of what lets these roads be walked on any machine.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-shell", required: &[], refs: &[], strings: &[], binds: false },
    // A command of the reader's own, written down on the frame. The catalog is a
    // shortcut and not a census, so what a pane can be opened with is not only what Amenbo lists —
    // and this is the road that says so.
    //
    // **It is the one terminal op that may name a program**, and the reason is that the program is
    // the road's own. Every other reading here is written around not naming one (`opens-with`): which
    // agents are on the row is a probe of the run machine's `PATH`, so a road that asked for Claude
    // Code would run on the machines that happen to have it and nowhere else. A registered `line` is
    // not that — it is text the road wrote, judged by its first word alone, so a road may name
    // something every machine has and get the same answer on all of them.
    //
    // `line` is written with an argument in it or the road proves nothing. What is under test is that
    // the whole line reaches the shell as it stands: a line of one bare word would read alike whether
    // Amenbo handed it over or rebuilt it from the first word, which is the fault this exists to
    // catch.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "register-start", required: &["name", "line"], refs: &[], strings: &["name", "line"], binds: false },
    // Opening a pane on one of those. It names the row by the `name` it was registered under and
    // never by a line, because a name is what the row is drawn by and the line is what it runs — the
    // two are separate on purpose, and a road that pressed by the line would be reading the one place
    // the screen does not put it.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-registered", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Choosing an agent on the row without opening anything, which is what puts the model row under
    // it: a model is asked of one agent, so nothing is asked until one is on.
    //
    // **By default it names no agent, and cannot.** Which agents are on the row is the machine's own
    // (`opens-with`), so what this names is a position: the first thing on it. The row is drawn in
    // Amenbo's own order — the agents it lists, then anything registered here, then the plain shell
    // — so the first is a catalogued agent on every machine, and on a road that stood the machine up
    // (`can-start`) it is one of the stand-ins that were put in front of the `PATH`.
    //
    // `at` is which position, and there are two: `first` — the default — and `second`. The second is
    // there because the six providers do not answer the same way, and the fault worth the most is
    // only on some of them: two read a model name typed at them as a prompt and charge for the
    // answer, which the six were measured doing, so a road about that has to reach one of those. The
    // position holds for
    // the same reason the first one does — a machine stood up puts the catalog's first commands in
    // front of the `PATH`, and the row is drawn in the catalog's order whatever else the operator
    // has installed.
    //
    // **Unless the road stood the machine up.** `can-start` puts the catalog's own commands in front
    // of the `PATH`, in the catalog's order, which is the one case where what is on the row is the
    // run's answer rather than the machine's — so a road that laid that premise may say `agent` and
    // name one. It is worth naming there because some roads are about a particular provider rather
    // than about a position: what the way out says of a pane that will not be in its conversation
    // afterwards is the provider's own name, and a road that has to read that name has to have
    // chosen it. `agent` is the name drawn on the row, which is the provider's own and the same word
    // in every language. Naming both it and `at` is refused: they are two ways of saying which one,
    // and a step that said both would leave which of them won to the driver.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "pick-start", required: &[], refs: &[], strings: &["at", "agent"], binds: false },
    // Naming the model that agent starts on. `name` is a name of the road's own, and `none` is the
    // choice that takes one back off — the agent starting on whatever its own settings say, which is
    // where everybody begins and is a choice rather than the absence of one.
    //
    // **A name of the road's own is the only kind it can write.** Amenbo holds no table of model
    // names: the row is whatever the agent's own command answered when it was asked, so a
    // road naming a real model would be a road about a tool, and about that tool's account on the day
    // it ran. On a stood-up machine no agent answers a list at all — the stand-ins say what they are
    // and stop — so the row is the shape a provider with no list draws, which is a box to write a
    // name in. That is the shape this walks, and it is the honest one to walk: it is what the row
    // gives for a provider that cannot be asked, and what it gives for one whose answer did not come.
    //
    // **`how` is which of the row's three shapes the choice is made in**, and a road says it because
    // the shape is what it is reading. `write` is the box, which is the shape above and the one a road
    // gets by standing a machine up with no models on it. `press` is a name on the row, which is what
    // a short answer draws. `narrow` is a long answer: the row stops at its own length and a box above
    // it cuts the list down, so `find` is what is typed there and `name` is what is pressed
    // afterwards. Each is refused where the row drew another shape — a road that meant to read a list
    // and found a box has learnt the answer never came, and a step that quietly typed the name
    // instead would pass on it.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "pick-model", required: &["name"], refs: &[], strings: &["name", "how", "find"], binds: false },
    // The press itself, on what the frame has been set to. It is the two rows' one outcome: an agent
    // is on, a model is named under it, and this is the press that opens a pane on both — which is
    // where a model choice stops being a line drawn on a frame and becomes an argument a program was
    // started with.
    //
    // **Nothing is chosen here.** Every other way of opening a pane carries its own choice
    // (`open-shell`, `open-registered`), and that is exactly what this one must not do: what is under
    // test is that what the frame said it would run is what ran, so the steps that chose it are the
    // ones before, and this one only presses.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-start", required: &[], refs: &[], strings: &[], binds: false },
    // Choosing the agent this project uses, on its settings screen — the project's own answer, which
    // its panes open with and the only one an automation's steps fall back on
    // (`amenbo_core::wake::step_agent`). `agent` is the name the field draws, the provider's own, so a
    // road names one only where it stood the machine up (`can-start`), as `pick-start` does; and the
    // field is drawn only where the machine has more than one agent to choose between. There is no
    // terminal road to it, which is why it is a screen move.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "project-agent", required: &["agent"], refs: &[], strings: &["agent"], binds: false },
    // ── Moving a pane that is already running ────────────────────────────────────────────────────
    // The other half of the model question, and a different question. Above it a model goes on a
    // launch line and is settled before the program starts; here the program has been running for an
    // hour and there is no line left to put anything on, so what Amenbo does is type the provider's
    // own command into the pane the way the person would.
    //
    // Opening the candidates, which is the press on the row under the pane. It is its own step
    // because there is a reading between opening and choosing: what the press will put in the pane,
    // and where this machine keeps it afterwards (`switch-says`).
    // Pressing what opens a pane in a frame that is standing with nothing running in it.
    //
    // **It is not the empty frame, and it is the one place that is not.** A frame put back by the row
    // naming the session a record was made in comes back with no terminal and nothing chosen
    // (`app/src/shell/WorkspaceFace.tsx`): the record holds the pane and the way back
    // into it, and never the folder or the provider, so what stands there is a frame with one control
    // on it rather than the row `open-start` presses under. Every other way a frame comes to be opens
    // itself — a pane pressed for on the empty frame, and a place that came back holding a way into
    // what was running in it.
    //
    // **Nothing is chosen here**, which is why it takes nothing: what opens is the folder the project
    // is bound to and what this machine last opened a pane with. A road that wanted to say either
    // would be saying it of a frame that was never asked.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-again", required: &[], refs: &[], strings: &[], binds: false },
    // Pressing what opens the next pane, on the row a frame draws once the program in it has gone.
    //
    // **It is a third place and neither of the other two.** The empty frame's press is `open-start`,
    // a frame the row naming a record's session put back is `open-again`, and this is the row under a
    // pane that has ended — a list of what can be started, set to what was running there, and a press
    // beside it (`app/src/talk/agent.ts`).
    //
    // **It takes nothing, and chooses nothing.** What the next pane starts as is what the row came up
    // holding, which is the provider the one before it was on: a road walks this to say that the pane
    // is the reader's to go on working in, and a road that named something else would be walking the
    // list rather than the press.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-next", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-models", required: &[], refs: &[], strings: &["shows"], binds: false },
    // What the row says a press would do, read before anything is pressed. `command` is the
    // provider's own — `/model` on five of the six — and `keeps` is the file this machine writes the
    // change into, or `none` for a provider that changes only the session in front of the reader.
    //
    // **The second half is why this is a step of its own.** Three of the six rewrite a file the
    // person edits by hand and a fourth keeps it in a database, so a control that moved somebody's
    // default without saying so would be Amenbo writing a provider's settings through the back door
    // — which Amenbo refuses at the front, writing no provider's settings at all. A build that
    // stopped saying it would still switch
    // models correctly, and nothing else on the screen would look wrong.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "switch-says", required: &["command"], refs: &[], strings: &["command", "keeps", "shows"], binds: false },
    // Pressing one of them. The shapes are `pick-model`'s and mean the same three things — a name on
    // the row (`press`), a box to write one in (`write`), and a long row reached through a box that
    // narrows it (`narrow`) — because the row under a pane is drawn from the same answer the row
    // under an agent is.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "switch-model", required: &["name"], refs: &[], strings: &["name", "how", "find", "shows"], binds: false },
    // What the row says once the press has been made. `model` is a name where the provider's own
    // command settles it in one line, and `waiting` where it opens a picker instead and the choosing
    // is the person's — which is a thing to say and never a model to claim has moved.
    //
    // `none` is a pane there is no name to put up for, and a pane started on no model is one only
    // where its provider has never said which model it is on either: where it has, that name is
    // what the row draws (`stands-for`).
    //
    // **Nothing here is read off the pane's screen**, and that is the reading this defends: three of
    // the six say in words that the model changed and three change a value on a status line and say
    // nothing, so a build that read either would be parsing a provider's screen — the one thing a
    // pane exists not to do.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "answers-on", required: &["model"], refs: &[], strings: &["model", "shows"], binds: false },
    // A line typed into the pane and sent. `text` is the reader's own words rather than the
    // interface's, which is what makes it worth reading back: it is on the screen because a person
    // put it there, in whatever language the app is in, so a road can follow it from one window to
    // the other. It is also how a road says *which* window it means once there are two: the pane is
    // named by it in every step that says `shows`.
    //
    // `shows` is which pane, named the way `remove-pane` names one: by the words a road typed into it
    // earlier. A pane just opened needs none — it is the only one on the page with nothing on it, and
    // the step before this one made it — but a road that comes *back* to a pane it left does, because
    // by then every box on the page has a terminal in it and "the pane" names three of them.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "type-line", required: &["text"], refs: &[], strings: &["text", "shows"], binds: false },
    // A word written into that same line **through the machine's own input method**, and left with
    // the conversion still open: the characters stand under the mark an emulator draws an unsettled
    // word with, and nothing has accepted them yet.
    //
    // It is not `type-line` in another language. There every key reaches the program as it is
    // pressed; here none of them do. An input method holds what has been typed and hands it over only
    // once it is settled, so between the first key and the last there is a word that is on the screen
    // and in no other place — and everything that can go wrong with a conversion goes wrong inside
    // that gap. A pane only ever typed at in Latin letters never stands in it.
    //
    // `text` is what stands under the mark: the reading as it was typed, and not the word a person
    // would have picked from it. That is what a build hands the program when a conversion is cut
    // short, so it is also what the road reads back once the line has been sent.
    //
    // Nothing is sent. The word is left standing for `send-a-word` below, which is where a road says
    // what became of it.
    //
    // `shows` is which pane, named the way `type-line` names one. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "write-a-word", required: &["text"], refs: &[], strings: &["text", "shows"], binds: false },
    // The press that gives that word to the program: return, made at the terminal's own line with the
    // word still standing on it.
    //
    // **`away` is what this op exists for.** It says the keyboard is taken out of the window and
    // brought straight back before the press, with the conversion still open — somebody answering a
    // message, or reaching for the window behind this one, in the middle of a word. The emulator
    // empties the field it keeps that word in the moment the keyboard leaves it, and the characters
    // have nowhere else to be (`app/src/talk/terminal.ts`), so a build that lets them go leaves a
    // person looking at a word that is no longer anywhere: the mark is still drawn under it, the
    // field beneath it is empty, and the press that would have accepted it arrives as a bare return
    // and sends the line without it. Alt-tabbing mid-word was enough to do it.
    //
    // **The leaving and the press are one step because a step between them would say nothing.** Every
    // step is handed over and then photographed, and a word that was thrown away is drawn exactly
    // like a word that was settled — same characters, same mark. Only the press after them tells the
    // two apart, which is why it stands in the same step as the leaving rather than in one of its
    // own.
    //
    // **How many returns it takes is half the reading.** A word still under the mark takes two: one
    // to accept it, one to send the line. After `away` it takes one, because a build that settled the
    // word told the emulator the conversion was over as well — and one left holding a conversion
    // answers the next return as part of it rather than as a send.
    //
    // `onto` is which pane, named the way `write-a-word` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "send-a-word", required: &[], refs: &[], strings: &["onto"], binds: false },
    // A file dragged in from outside and let go over a pane. It is the file face's `drop-in` aimed at
    // the other half of the screen, and it answers a different question: there the reader chose a
    // folder for it to land in, and here nothing lands anywhere — the file stays where it is and the
    // path it is at goes where the reader types.
    //
    // `brings` is a name rather than a path, for the reason the file face's is: a drop reads the disk
    // the operator is sitting at, and nothing a run lays down is anywhere a hand can reach from
    // there. Which pane is not named — a road drops on the one it just opened, and a road with two
    // says which by what it typed into them.
    //
    // `beside` is a second name carried in the same hand, and it is one arg rather than a second step
    // because what it is about is the gesture: several things picked up together and let go once put
    // every path on the line side by side, and two drops one after the other are two gestures that
    // happen to end in the same place. Only the first can say what a hand full of files does.
    //
    // `onto` is which pane, once saying so is the point: a drop lands where the pointer is, and on a
    // page with two panes that is a thing to prove rather than a thing to assume. Left out, it is
    // the page's one pane, which is what every road walked before there was a second one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "drop-in", required: &["brings"], refs: &[], strings: &["beside", "brings", "onto"], binds: false },
    // What is on the machine's clipboard put into a pane's input line. It is the drop above made
    // with the keys instead of the hand, and it answers the half the drop cannot: a drop carries
    // files the operator picked up on their own machine, and a paste carries whatever the last copy
    // left — which is how a road follows one copy from the file face through to the pane.
    //
    // Nothing is sent. The line is left standing for `in-the-box` to read, for the reason
    // `hand-to-pane` leaves it standing: a path put in front of an agent is a path the person has
    // still to send.
    //
    // `onto` is which pane, named the way `drop-in` names one. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "paste", required: &[], refs: &[], strings: &["onto"], binds: false },
    // A **picture** on the clipboard put into a pane, which is not the paste above with different
    // contents: the press differs by machine. macOS and Windows carry the image on the paste event
    // itself, so the ordinary paste key is the whole of it; WebKitGTK carries nothing there, so Linux
    // reads the clipboard itself and the read has to be asked for by a press of its own
    // (`Ctrl+Shift+V` — `app/src/core/clipFiles.ts`). One op naming both is what keeps a
    // road walkable on all three machines without a road per machine.
    //
    // What lands is a path and never the picture: the bytes are written into the pane's own directory
    // first, because a path is the only shape a terminal can take a picture in. It is quoted the way
    // every other path put in front of an agent is, and it is left standing — nothing is
    // sent, for the reason `paste` above sends nothing.
    //
    // `onto` is which pane, named the way `paste` names one. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "paste-image", required: &[], refs: &[], strings: &["onto"], binds: false },
    // **Several lines** put on the clipboard outside Amenbo and pasted into a pane in one press. It is
    // not `paste` with a longer value in it: what a pane owes a paste of one line is that it lands,
    // and what it owes a paste of several is that they land **together, and unsent**.
    //
    // A terminal is told to hand a paste over whole by the program running in it — the mode it asks
    // for as it starts — and a pane that does not know about that sends the lines as they are, which
    // is a line ending on every one of them but the last. Everything above the last then runs, at a
    // prompt the person was still writing at. So the two args are the two halves of that: `above` is
    // the line that must not go, and `below` is the one standing under it.
    //
    // **`above` is written to say so if it does go.** A line that ran is a line the pane echoed and
    // then answered, and both of those are on the screen with the words the road pasted — so a road
    // that read the words back could not tell the two apart. What it reads instead is what the line
    // *did*, which is why the step after this one is a reading of the pane rather than of the box.
    //
    // The clipboard is filled outside Amenbo for the reason a drop comes from outside: nothing a run
    // lays down is anywhere a hand can reach, and what is being proved is the press and not where the
    // words came from.
    //
    // `onto` is which pane, named the way `paste` names one. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "paste-lines", required: &["above", "below"], refs: &[], strings: &["above", "below", "onto"], binds: false },
    // A run of what the pane printed, taken by hand: pressed at the start of one row, let go at the
    // end of another. It is the only way characters are picked out of a terminal — there is no
    // command behind a selection and no control on the screen for it — so a road that means to read
    // what a copy carries has to make one itself.
    //
    // `from` and `to` are the rows it runs between, named by words the road printed there, and what
    // is taken is those rows **entire**: the space in front of the first, the space after the last,
    // and everything between. That is what the press below is then judged on — a selection stopping
    // at the first letter would have thrown the question away before asking it. A road taking one row
    // names it in both.
    //
    // `onto` is which pane, named the way `paste` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "select-in-pane", required: &["from", "to"], refs: &[], strings: &["from", "to", "onto"], binds: false },
    // The press that loads that selection, and it is not the machine copying what is drawn. The pane
    // takes the press in front of the terminal underneath it and puts a **tidied** string on the
    // clipboard: the space at the end of each row gone, the indentation the whole selection shares
    // gone, and the marks a particular agent draws down its edges gone with them
    // (`app/src/talk/copied.ts`). The screen is left exactly as it was — there is no second press for
    // the raw one, the drawing being the pane's width and the agent's marks rather than characters a
    // person chose.
    //
    // It is a step of its own rather than a word inside the selection above, because what this road
    // is about lies between the two: a road that selected and then read the pane has read the half
    // this press does not touch.
    //
    // `onto` is which pane, named the way `paste` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "copy-selection", required: &[], refs: &[], strings: &["onto"], binds: false },
    // What is standing in the pane's input line, **unsent**. It is not `pane` with a different
    // sentence: that one reads what a program printed, and this reads what nothing has run yet.
    //
    // The difference is the whole of what a hand-over owes. A path put in front of an agent is a path
    // the person still has to send, and a build that sent the newline for them would have answered
    // whatever the screen was asking at that moment — which on a first run is a question one of the
    // real answers to ran a script off the network. A reading that could not tell the
    // two apart would go green over exactly that.
    //
    // **`present: false` here has to be words that are nowhere on the window.** The input line, the
    // output above it and Amenbo's box under it are one screen and one shot, and what parts them is
    // the sentence the operator is given rather than the reading — so a road asking that a line it
    // has just *sent* is not in the input line is asking for the absence of words the program then
    // put up a row higher, which no shot of a right screen can give.
    //
    // `on` is which pane's line is being read, named by the words a road typed into it. Left out, it
    // is the page's one pane — a road with two says which, the same way it says which one to type
    // into.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "in-the-box", required: &["shows"], refs: &[], strings: &["on", "shows"], binds: false },
    // The box standing open under a pane, which is what every step below needs and no pane owes. A
    // pane is opened by somebody who is about to work the program in it, so it comes up with the box
    // folded away and its presses going to the terminal; a person who means to write asks for the
    // box, and this is that asking.
    //
    // **A road that touches the box walks this first.** There is nothing to click into while a pane
    // is folded, so a line written, pasted or read under one is a line the operator cannot carry out
    // at all — which is why it is an op of its own rather than something the steps below do quietly:
    // a press a road did not ask for is a press nobody can see in the road afterwards.
    //
    // **It is the state and not the press.** The control swaps the two over, so a step that pressed
    // it whatever it found would fold the box away on the day a pane comes up already open — which
    // is the day the reader's last answer is what a pane opens in. What the operator is asked for is
    // a box that is there, and pressing nothing is one of the ways to have one.
    //
    // **The keyboard is in that box afterwards.** A pane hands it there as the box comes up, whether
    // the reader asked for it or the pane opened that way (`app/src/shell/TerminalPane.tsx`), so a
    // road that wants the keyboard at the terminal after this puts it there itself, by typing at the
    // pane.
    //
    // There is no op for folding it away again: no road walks that, and one written for it would be
    // a mapping in every driver with nothing behind it.
    //
    // `onto` is which pane, named the way `write-to-pane` names one. Left out, it is the pane the
    // step before opened — which is where a road asks for this, a fresh pane being where the box is
    // most often not there.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-box", required: &[], refs: &[], strings: &["onto"], binds: false },
    // A line written into the box standing under the pane, and left there. It is **not** `type-line`
    // with the box named: that one types at the terminal, where every character reaches the program
    // as it is pressed, and this is Amenbo's own box drawn under it — what is written there belongs
    // to the page until a person sends it, which is what the assert below reads.
    //
    // `text` is the reader's own words, for the reason `type-line`'s are: what is on the screen has
    // to be something the interface would never write by itself.
    //
    // **The box is emptied first, whatever stood in it.** What a send leaves behind is another road's
    // question, and a step that typed onto the end of what was already there would be sending two
    // lines run together the day that answer changes.
    //
    // `onto` is which pane, named the way `paste` names one. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "write-to-pane", required: &["text"], refs: &[], strings: &["text", "onto"], binds: false },
    // What is standing in that box, **unsent**. It is `in-the-box` one row further down: that one
    // reads the terminal's own input line, where a paste and a handed-over path land, and this reads
    // the box the app draws under it.
    //
    // The two are on one screen and one shot, so what parts them is the sentence the operator is
    // given rather than the reading — the same way the terminal's input line is parted from what a
    // program printed above it. The half that matters is that nothing has gone: a build that sent
    // the line as it was written would have answered whatever the program was asking at that moment,
    // and a reading that could not tell writing from sending would go green over exactly that.
    //
    // `on` is which pane's box is being read, named the way `in-the-box`'s is. Left out, it is the
    // page's one pane.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "still-to-send", required: &["shows"], refs: &[], strings: &["on", "shows"], binds: false },
    // Which box the keyboard is standing in, read off the caret the box carries. That caret is the
    // keyboard and not a guess at it: a box takes the caret as it takes the keyboard and loses it
    // with it, and nothing is drawn beside the box to say the same thing twice
    // (`app/src/shell/TerminalPane.tsx`).
    //
    // **It is read rather than typed at.** A character sent to find out where the keyboard is would
    // be a character added to whatever is standing in the box, and this road reads that line
    // afterwards. The caret says the same thing and costs nothing.
    //
    // **A caret blinks**, so both halves of the reading are watched for a second rather than
    // glanced at — the absent half above all, where a caret between blinks and no caret at all look
    // the same.
    //
    // `on` is which pane's box, named the way `still-to-send`'s is; `present: false` is the other
    // half — a box the keyboard has left, which carries no caret.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "keys-in-the-box", required: &[], refs: &[], strings: &["on"], binds: false },
    // A **picture** on the clipboard put into that box. It is not `paste-image` with the box named:
    // that one lands in the terminal's own input line, and the two are reached by different presses
    // on Linux. A pane holds out for `Ctrl+Shift+V` there because `Ctrl+V` is `^V` to the program in
    // it; the box has no program behind it, so the press read there is the one a person writing
    // makes (`app/src/core/clipFiles.ts`). macOS and Windows carry the picture on the paste itself
    // and take the ordinary paste key at both.
    //
    // What lands is a path and never the picture, written into this pane's own directory first, and
    // it is **quoted** — the box's line goes to the program as the person's own, so there is a shell
    // behind it and a name with a space in it would be two words. That is the half that parts this
    // from the draft page and the editor, which are handed the same path bare.
    //
    // It goes in **at the caret**, and what was already written stays. A paste that replaced the
    // line would pass every reading of the path and have thrown a half-written sentence away, which
    // is why a road walks this with something standing in the box.
    //
    // Nothing is sent, for the reason `paste-image` sends nothing.
    //
    // `onto` is which pane's box, named the way `write-to-pane` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "paste-image-into-box", required: &[], refs: &[], strings: &["onto"], binds: false },
    // **Words** on the clipboard put into that same box, which is where a copy made in the pane above
    // is read back. It arrives bare: nothing quotes it, because what was copied is what the person
    // selected rather than a path being handed over, and the two are told apart by which door they
    // came through.
    //
    // It is not `paste` with the box named. That one lands in the terminal's own input line, where
    // what arrives is a line a shell is about to be given; this box holds what is put in it until a
    // person sends it, which is the only place a copy can be read at all — against a prompt, an
    // indentation that survived and one that was dropped draw the same screen.
    //
    // The box is emptied first, for the reason `write-to-pane` empties it: what a send leaves behind
    // is another road's question.
    //
    // `onto` is which pane's box, named the way `write-to-pane` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "paste-into-box", required: &[], refs: &[], strings: &["onto"], binds: false },
    // What that paste put there, read for its **shape** rather than for its words: where each line
    // begins, and where it ends. It is `still-to-send` one question further in — that one asks
    // whether the words arrived, this one whether what arrived is what a person would have typed.
    //
    // `above` is the line that has to stand hard against the left edge of the box, and `below` the one
    // under it, keeping only as much indentation as it had past `above` on the pane. Between them
    // they carry the two rules a plain shell can put on a screen: the space at the end
    // of a row, and the indentation a whole selection shares. The three that belong to a particular
    // agent — the bar down the right edge, the mark in front of an answer, the numbers down the left
    // — need that agent started to be drawn at all, and `app/src/talk/copied.test.ts` is what holds
    // them.
    //
    // **It is an eye's, and no reading's.** The fold a reading is matched through keeps letters and
    // digits and drops the rest, so a box that kept the indentation and a box that dropped it come
    // back as the same words. What the instruction does instead is say where to look, and the pane
    // above still draws the rows as they were printed for the eye to compare against.
    //
    // `on` is which pane's box, named the way `still-to-send`'s is.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "tidied-in-box", required: &["above", "below"], refs: &[], strings: &["above", "below", "on"], binds: false },
    // Sending what is written there, which is the press the whole box exists for.
    //
    // `by` is which of the two presses makes it go — `key` in the box, or `button` beside it —
    // because they are two controls and not one written twice, and a road that only ever pressed one
    // would leave the other unwalked. Left out, it is `key`.
    //
    // It is `key` rather than the key's own name because the name is the machine's: sending is the
    // return held with this machine's own modifier, which is not the same one everywhere. Return on
    // its own is a new line, which is what the box was made to allow —
    // a road that still said `return` here would press the key that writes rather than the one that
    // sends, and read a box that had grown a line instead of a pane that had been given one.
    //
    // What lands in the pane is the line whole, with a return after it: it is wrapped as a paste the
    // program is told to take entire, so a sentence with a line break in it arrives as a sentence
    // rather than as the first of two commands. It is the person's own press that sends it, which is
    // what a paste made by hand is allowed on the same terms.
    //
    // `onto` is which pane, named the way `write-to-pane` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "send-written", required: &[], refs: &[], strings: &["by", "onto"], binds: false },
    // A press made in that box **while nothing is written in it**, which the box hands straight on to
    // the program instead of answering itself.
    //
    // It is the other half of the box's whole rule, and the half a reader loses if it breaks: the
    // keys that walk a history, complete a word, or leave a menu are the ones somebody at a prompt
    // reaches for without looking, and a box that swallowed them would have taken them away by
    // standing there. What decides is what is written and never what the program is drawing — that
    // question cannot be asked of a terminal at all.
    //
    // `key` is which press: `up`, `down`, `tab`, `escape` or `ctrl-c`. `ctrl-c` is the one held with
    // a modifier, and it is here because it is the press that means "stop", which is the reason a
    // person looks away from what they were writing.
    //
    // `holding` says the box is **not** emptied first, which two of those five are handed on
    // regardless: escape and ctrl-c mean "stop", and a person reaching for one has
    // usually started writing the next thing already — a box that took them by standing there would
    // have taken away the only presses that answer what was just sent. The other three stay the
    // empty box's alone, so asking for them while it holds something is refused rather than walked:
    // that press is the box's own, and a road saying otherwise would be walking a rule that is not
    // there.
    //
    // `onto` is which pane, named the way `write-to-pane` names one.
    //
    // The one press a box hands on with something written in it is `press-out` below, which is the
    // hole deliberately left in this rule rather than an exception to it.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-through", required: &["key"], refs: &[], strings: &["key", "onto"], binds: false },
    // The one press a box with something **written** in it hands on: the up arrow, made on the first
    // line. It moves the keyboard to the terminal and goes there itself, so a menu the program put up
    // is walked by the one press rather than by a press to leave and a press to move.
    //
    // It is not `press-through` with a fuller box. That op is the rule — an empty box hands its
    // presses on — and this is the one hole deliberately left in the other half of it: while a line
    // is half written the arrows are the box's, which would leave a program that is asking something
    // unreachable, and there is no way to ask a terminal whether it is asking. Written as one op, a
    // road could say "press up" and mean either, and the two are green on opposite states of the box.
    //
    // **What was written stays where it is**, which is why the step after this one reads the box as
    // well as the terminal: a way out that emptied the box would be a way out nobody would take
    // twice.
    //
    // There is no `key`: this is one press and not a set of them. Below the first line the same key
    // is the box's own and walks up through what is written, which is why the operator is told where
    // to put the caret.
    //
    // `onto` is which pane, named the way `press-through` names one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-out", required: &[], refs: &[], strings: &["onto"], binds: false },
    // A command run in the pane, and waited on until what it printed is drawn. It is not `type-line`
    // with a longer word in it: that step's line is the reader's own and is written to be *left* on
    // the screen — the shell is not meant to know it — and this is a program being asked for output
    // the steps after it read. The pane is cleared first, and that is part of the op rather than a
    // nicety: a road that pressed "the ref" on a pane still holding two earlier runs would be naming
    // one of three places on the screen, and only the operator would ever know which they took.
    //
    // `target` is there because a road cannot spell a number the run will mint. Where a command needs
    // a record's own ref, it carries `<ref>` and names the record beside it — the operator puts the
    // ref in, reading it off the same pane a step above had it on.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "run", required: &["command"], refs: &["target"], strings: &["command"], binds: false },
    // Pressing a ref where a program drew it in the pane. The record is named rather than spelled out,
    // for the reason every `target` is: what is on the screen is the run's own numbering.
    //
    // `folded: true` asks for that press on a ref the pane broke across two rows, which is the one
    // place the two ways of finding a ref part company. What Amenbo's own output says of itself
    // travels beside the characters and a fold cannot touch it; what is read back off the drawn
    // screen has to be joined across the fold before it can be found at all. A road that only ever
    // pressed refs sitting whole on one row would leave that joining unwalked, and nothing else
    // reaches it — a pane is narrow, a ref near the end of a line is ordinary, and the miss it would
    // hide looks exactly like characters that were never a link.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-ref", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // Pressing an address where a program drew it in the pane. `url` is spelled out rather than named,
    // which is what parts it from `press-ref` above: a record's ref is the run's own numbering and an
    // address is the road's own words.
    //
    // `shows` is what was drawn where the drawing is not the address itself. A program that wrapped one
    // in OSC 8 puts words on the screen and the address beside them, so the operator is told which
    // words to press; left out, the address is both what is drawn and what is pressed. Those two are
    // the two ways a pane finds an address at all — one read back off the drawn screen, one carried
    // beside the characters — and neither reaches the other's half, the same way `press-ref`'s pair
    // does not.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-url", required: &["url"], refs: &[], strings: &["url", "shows"], binds: false },
    // What that press is for, and the one thing on this road that is not on Amenbo's screen: the
    // machine's own browser, standing at the address. It is a `Review` further out than the rest, for
    // the reason `repo mcp-in-app` is — every reading behind an OCR verdict is taken off a shot of the
    // build under test, and the window that settles this one belongs to another program — so the
    // instruction asks the attending AI for that shot, and an eye closes the step from it.
    //
    // What is read there is the address and not the page. A machine with no network still shows where
    // it was sent, and a step that waited for a page to arrive would be a step about somebody else's
    // uptime.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "opened-in-browser", required: &["url"], refs: &[], strings: &["url"], binds: false },
    // Something set running in the pane and left running, which is the one thing this face has no
    // other way to reach. The line `type-line` types is a command no shell knows, on purpose, so what
    // it puts on the screen arrives once and is over — and a pane that printed once has already gone
    // still by the time a road can look at it. `text` is the line printed last, and it is the road's
    // own words for the reason `type-line`'s are: what says the run is over has to be something the
    // interface would never write by itself.
    //
    // It is not `run` with a longer command in it. That one is waited on — the step is over when
    // the prompt is back — and this one is walked away from while the output is still arriving,
    // which is the whole of the difference and the whole of what the mark it feeds needs.
    //
    // It runs out on its own rather than being stopped, and that is the whole of how the `out` face of
    // `dot` is reached on a pane that was lit a moment before. Every control a pane has is on the pane
    // — ending it, typing at it — so a road that cut the output short by hand would be pressing on the
    // very pane it is about, and what it read afterwards would be a lamp gone out because the road put
    // it out. Left alone, the same pane crosses from lit to out untouched.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "keep-printing", required: &["text"], refs: &[], strings: &["text"], binds: false },
    // A pane made to print more than it keeps, from a job left running behind the prompt.
    //
    // What a pane hands on when it is drawn again is the tail of what its terminal wrote, and that
    // tail is capped (`app/src-tauri/src/pty.rs`). Everything a program said before the cap is
    // reached is gone from it — including the sequences that put the terminal into the modes the
    // program asked for, which are written once, at the start, and are the first thing to fall away.
    // A road that means to read what a pane built after that comes up in has to get the session past
    // the cap first, and this is the step that does it.
    //
    // **Behind the prompt, and not at it.** The printing is a job the shell is left running while it
    // sits where it was: a command run in front of the reader ends with a fresh prompt, and a shell
    // draws one by asking for its own modes again — which would put back the very bytes this step
    // exists to push out. Left in the background, the prompt is the one already on the screen and
    // nothing after it is the shell's.
    //
    // `text` is the line printed when it is over, which is how the road waits: what the steps after
    // this read is a pane that has stopped, and the amount is more than a person would sit through
    // guessing at.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "print-past-what-is-kept", required: &["text"], refs: &[], strings: &["text"], binds: false },
    // Splitting the terminal out into a window of its own, and folding it back. Two ops rather than
    // one with a direction, because they are pressed in different windows: the way out is on the
    // face, and the way back is in the window it made.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "split-out", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "fold-back", required: &[], refs: &[], strings: &[], binds: false },
    // What the pane is showing. `shows` is words a road put there itself with `type-line`, so the
    // reading finds them on the pane drawing that session and nowhere else — which is the whole of
    // how a road tells "the same terminal, moved" from "another terminal, started". The absent half
    // is what a road reads while the other face is up.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "pane", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // What the band under a pane says the session in it has filed — the running tally, which is a
    // different question from the row on a record and is answered in a different place. The row says
    // where one record came from and is read afterwards, off the record; this says how much this
    // session has filed and is read while it runs, off the pane.
    //
    // `tasks` and `decisions` are counted separately because the band names them separately, and a
    // build that counted both into one total would answer a step naming only a sum. Both at zero is
    // the reading that says the band draws **no count at all**: a session that has filed nothing has
    // nothing to say, and a row that drew a zero would be a row saying something.
    //
    // A screen road alone. The tally is drawn under a pane and lives as long as the window does; a
    // terminal keeps none, and what a reader asks there is `task list`.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "made", required: &["tasks", "decisions"], refs: &[], strings: &["shows"], binds: false },
    // The count pressed, which is what puts the records themselves on the screen: the band carries a
    // number because that is what a reader watching a session wants, and the refs behind it are for
    // the reader who wants one of them open.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-made", required: &[], refs: &[], strings: &["shows"], binds: false },
    // And one of those refs pressed. The record is named rather than spelled out, for the reason every
    // `target` is — the run mints the number — and what it opens is the screen a ref drawn in the pane
    // opens, which is what the step after it reads.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-made", required: &["target"], refs: &["target"], strings: &["shows"], binds: false },
    // Which pane of the page is the one being worked in, named the way every other pane step names
    // one. Two things are read at once because they are one fact to a reader: the frame drawn picked
    // out from the others, and the keyboard being in that pane rather than in the one they came from.
    //
    // The second half is read off the cursor and not by typing. A path handed to a pane is standing
    // in its input line unsent, so a character typed to find out where the keyboard is would be a
    // character added to the path — the road would be editing the very thing the step before it read.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "worked-in", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // What the pane says once the program in it has stopped — and, for the few endings Amenbo had a
    // hand in, which of the reader's own files the ending is about.
    //
    // **Nearly every ending is `names: none`, and that is the reading to walk first.** What a program
    // leaves on the screen is the whole of why it stopped, so a pane that added an account of its own
    // would be talking over it. A build that started explaining ordinary endings would be drawing
    // something no road would otherwise catch, the line being right in every other way.
    //
    // **The exception is an ending Amenbo helped cause.** A pane is given a home of its own so two
    // panes of one provider do not share a conversation, and a provider that stops over a file it was
    // pointed at there names *that* path — a directory thrown away with the pane. A reader who
    // follows the message edits a file nobody will read again, so `names` is the file it should have
    // said, and reading it is reading which file was named rather than the sentence around it.
    //
    // **`why` is the second exception, and it is not a file.** A pane opened again on the way back a
    // record held, whose program then ends in moments, says that the conversation cannot be opened
    // again — the person pressed to go back into it, and what they are owed is being told it is not
    // there (`app/src-tauri/src/pty.rs`). `no-way-back` is that reading, and it is the
    // sentence's own rather than a word a road wrote, so what is confirmed is the line saying it.
    // Asked for, it is the whole of the reading and `names` is what is *also* true of the line.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "ended", required: &["names"], refs: &[], strings: &["names", "shows", "why"], binds: false },
    // Ending the terminal in the pane. It is the only way out — a pane going away is a pane moving,
    // and the session outlives it — so it is also the only way a road reaches the state that follows
    // one: what a pane says once nothing is running in it any more.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "end-pane", required: &[], refs: &[], strings: &[], binds: false },
    // Getting rid of the place itself, which is the other control and the other outcome: the terminal
    // in it ends, the frame goes, the page closes up behind it, and the next run does not bring it
    // back. **It is the one move on this face nothing undoes**, which is why it asks before it is
    // carried out and why a road walks it at all — what a person has to be able to trust is that the
    // question stands between the press and the loss.
    //
    // `shows` names which pane by the words a road typed into it, the way the `pane` assert does. A
    // page has several and they carry nothing else a road put there, so a step that only said "the
    // pane" would leave the operator to choose one — and the whole of what follows is which one went.
    //
    // **The question is the plain one, whatever the session was doing**, so there is nothing for a
    // road to choose between and no task for it to name. What tied a pane to a task was a key the
    // world could rewrite behind the pane, and a question naming what was about to be lost named as
    // often work somebody had already finished elsewhere.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "remove-pane", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // Something the agent in the pane said about its own session — the surface layer, said with the
    // CLI from inside the terminal it is about. `verb` is which of the layer's words was used and
    // `text` is what was said in it. **The layer has one word left and it is `name`**;
    // `verb` stays a value all the same, because it is what a road is refused by where it asks for a
    // word the CLI would turn away.
    //
    // It is walked by a hand rather than by a driver on purpose. The layer exists only inside a pane
    // — said anywhere else it is refused — so there is no way to reach it except the one an agent
    // reaches it by, and a road that stood it up some other way would prove a path nobody walks.
    //
    // `shows` is which pane it is said in, named the way `press-pane` and `paste` name one: by the
    // words a road typed into it earlier. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "say", required: &["verb", "text"], refs: &[], strings: &["verb", "text", "shows"], binds: false },
    // A command left running in a pane the screen is about to leave — the one way a road reaches what
    // a session says while nothing is drawing it.
    //
    // **The gap is the whole of what it is for.** A statement is heard only where a pane is drawing
    // that session, so a pane on another page hears none of its own: what it said is kept on the
    // terminal and handed over when a pane takes it up again (`crate::pty::Pane::adopt`). No road can
    // reach that by typing — the pane is not on the screen to type in — so the operator arms the
    // command with a wait in front of it and walks on, and the step that takes the pane off the
    // screen is the next one in the road.
    //
    // It is `run`'s sibling and parts from it in the two ways that matter. **The pane is not
    // cleared**, the words already on it being how every step below says which pane it means. And
    // **nothing waits for the prompt**: the point is that the prompt comes back with nobody watching.
    //
    // `shows` is which pane, named the way `press-pane` and `paste` name one: by the words a road
    // typed into it earlier. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "run-when-away", required: &["command"], refs: &[], strings: &["command", "shows"], binds: false },
    // A name the person gives a pane, typed on that same row. It and the session's own `talk name` are
    // the only two things that name a frame, and this is the one that wins: the last word on a frame
    // is the person's, so a name typed here stands over whatever the session called itself
    // (`app/src/talk/frames.ts`). A pane neither has named is drawn by the folder it works in, which
    // is a fact about the place and not a name — so a road that needs its pane named says so here.
    //
    // **The way in is the row's menu, and that menu is drawn only while a terminal is running**
    // (`app/src/shell/TerminalPane.tsx`). A frame nobody has opened anything in is a place there is
    // nothing to call, so a road that named one would be pressing something that is not on the screen.
    //
    // `shows` names which pane, the way `press-pane` and `paste` name one: by the words a road typed
    // into it earlier. Left out, it is the page's one pane.
    //
    // There is no way to spell an empty name, and that is the door being closed rather than an
    // omission: an empty box takes nothing, so a road that asked for one would be asking for a step
    // that does nothing and reads as though it had.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "name-pane", required: &["name"], refs: &[], strings: &["name", "shows"], binds: false },
    // And what the pane's label carries afterwards. This is the whole of what the surface layer is
    // for: a word said in a terminal that nothing outside it can find out, arriving where a person
    // reads it. The words are the agent's own, so a reading finds them on the label and nowhere in
    // the interface around it. It reads a name a person typed (`name-pane`) the same way and for the
    // same reason — those words are the operator's own too, and are drawn on the row and nowhere else.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "label", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // The row's own answer to being unreadable: a pointer held on it drops a panel under it carrying
    // the whole of what the row holds, wrapped, with nothing cut out (`app/src/talk/nameplate.ts`).
    //
    // **Two ops and not one**, because the panel is up only while the pointer is on the row: an
    // assert that placed the pointer itself would be an assert that changed the screen, and one that
    // did not would read a panel that was never drawn. So the road holds the pointer in a step of its
    // own, and the shot the reading is made from is the one taken after it.
    //
    // A screen road alone, both of them. What the row cuts and what a hover gives back are things a
    // box on a screen does; the binary is handed none of it.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "hold-label", required: &[], refs: &[], strings: &["shows"], binds: false },
    // And what that panel carries. It is read off the shot rather than off the tree, the way almost
    // everything is: the panel is drawn for an eye and marked as the row said twice, so the tree does
    // not carry it at all.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "label-in-full", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // Which project's panes the face is drawing. The tabs down the edge of the face are not a
    // grouping laid over a list of panes: a pane belongs to a project and can work in no folder
    // outside it, so pressing a project is the division itself being moved. What is beside the panes
    // afterwards is that project's, and every other project's pane is off the screen — which is why a
    // road walks this at all, a pane carried off by it being a running terminal like any other.
    // `project` is the name the tab carries, which is the ledger's own word for it.
    //
    // It is pressed rather than arrived at, for the reason `show-face` is. Which project the face
    // opens on is the run's business — whatever the ledger had selected, or the first project where
    // it had none — so a road that named a project without pressing for it would be reading a screen
    // it had not put itself on.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "go-project", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // What one of those tabs is drawn with. A project wears the image it was registered for, or —
    // registered with none, which is nearly every project — its colour with the first letter of its
    // name on it. `present` says which of the two, the way `project icon` does on the settings:
    // neither side is an absence, so a step that asked for one of them to be missing would be asking
    // an eye to find nothing in a square that is never empty.
    //
    // It is read on the tab of a project without going to it, `project` naming the tab as
    // `go-project`'s does. That is the reading: every tab is drawn from the one picture the face is
    // handed, so an image that arrived on the settings and not here would be an image the tabs never
    // heard about.
    //
    // A screen road alone, for `project icon`'s reason — `project update` is the terminal's whole
    // door onto these fields and there is nowhere on it to hand over an image — and one more: a
    // terminal has no face to draw tabs down.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "tab-icon", required: &["project"], refs: &[], strings: &["project"], binds: false },
    // Opening a pane. A pane belongs to a project and works in a folder that project is bound to, so
    // where it is bound to one nothing is asked at all. `from` is which of the two controls is
    // pressed, and they are not the same place: `face` is the empty frame on a page with room in it,
    // and `strip` is the thin control a full page draws beside the panes. Neither names a page —
    // where a pane lands is the project's arithmetic, not the road's.
    //
    // `asks: true` is the other half of the folder. Where the project is bound to several, the press
    // opens nothing: what comes up where the pane would have been is the question of which of them it
    // works in, and `pick-folder` answers it. A road that walked that path without saying so would
    // tell an operator nothing was asked while the question stood on the screen in front of them.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "open-pane", required: &["from"], refs: &[], strings: &["from"], binds: false },
    // Which of this project's folders the pane about to be opened works in. It is only ever reached
    // from an `open-pane` that said `asks: true`: bound to one folder the face does not ask, and
    // bound to none it has no list to offer — that press goes to a picker, which is `open-folder`.
    //
    // The answer is given before the frame is made, which is what lets a reader walk away from the
    // question without leaving a half-opened box behind. `dir` is a name and not a path, the way
    // `open-folder`'s is: where a run keeps its folders is the run's to decide, and what a road
    // writes down is what to call the one it means. What the question *offers* is the whole of the
    // goal — this project's folders, and no way to anywhere outside them — so the list is part of
    // what the step puts in front of the operator rather than something read in a step of its own.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "pick-folder", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // Walking away from that question without answering it. A frame is made when the question is
    // answered and not when it is asked, so this is the one move that reaches the state after a
    // question nobody answered: what a face draws when somebody changed their mind. It is an op of
    // its own rather than a value on `open-pane`, because it is pressed after that step and not
    // instead of it — the question has to be standing before there is anything to leave.
    //
    // *How* it is left is the driver's to say and not the road's. The question comes down on a press
    // anywhere else on the face, and which of those places is nearest is the run machine's business;
    // a road that named one would be walking that control's own road instead of this one.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "leave-question", required: &[], refs: &[], strings: &[], binds: false },
    // Whether that question is standing, read by a folder it offers. `dir` is the road's own name for
    // one of the project's folders, the way `open-folder`'s is — so what a reading finds is a word the
    // road put in the world itself, and not one of the interface's, which is what lets both halves be
    // read on a screen in any language.
    //
    // The absent half is what the walking-away is proved by, and it says more than "the question is
    // gone": the question *is* the box, drawn where a pane would be, so a screen with neither on it is
    // a question that left nothing behind.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "asking-folder", required: &["dir"], refs: &[], strings: &["dir"], binds: false },
    // The way in saying it cannot take the folder that was picked, read by the store that folder
    // belongs to. Where a terminal meets a claimed folder as a refusal on the command it typed, the
    // face has no command to be turned away from — so what stands in for it is the way in answering
    // under itself, where the hand that pressed it still is.
    //
    // Read by the store's name for the reason `folder claimed` is read by it: it is a name the world
    // was stood up with rather than a word of the interface's, so it is found on this screen whatever
    // language the machine is set to — and it is the one word a reader turned away can act on. A face
    // that went quiet instead, or answered without saying whose folder this is, is the same verdict:
    // a reader left holding a folder nothing of theirs reaches.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "turned-away", required: &["store"], refs: &[], strings: &["store"], binds: false },
    // What the empty frame will open a pane with, read on the row above the press that opens one.
    // The row is every agent this machine can start with the plain shell beside them, and exactly one
    // of them is on. A road reads it to say that a choice made once is still the answer afterwards,
    // which is the whole of what the row is for and the half no press can show while it is being
    // made: what is on at the moment of choosing is what the hand just put there.
    //
    // `start` is `shell`, and only that. Which agents are on the row is a probe of the run machine's
    // own `PATH`, so a road that named one would be a road that runs on the machines that happen to
    // have that tool and nowhere else. The plain shell is on every row by construction — it is the
    // absence of an agent rather than one of them — which is what makes it the one thing a road can
    // name here, for the reason `open-shell` names it.
    //
    // Where the machine can start nothing at all, no row is drawn: one thing to open with is not a
    // question. The reading is the same on that machine — what the next pane starts with is the plain
    // shell — with less on the screen to read it off.
    //
    // `start: none` is the other reading, and it names no program: it is **nobody having said yet**.
    // The first run on a machine with more than one thing to start comes up with nothing on the row
    // and a press that asks to be told rather than opening on a guess, and that is one state and not
    // two — a build that lit a name it had never been given, and a build that opened on one, are the
    // same fault read from either end. It is the one reading here that cannot be taken on whatever
    // machine the run is on: where a single agent was found that one is on, and where none were there
    // is no row. So a road that asks for it stands the machine up first (`can-start`), and reads this
    // before anything on the frame has been pressed — a choice made anywhere in the run ends the
    // state for good, this person's answer being kept and outliving the press that made it.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "opens-with", required: &["start"], refs: &[], strings: &["start"], binds: false },
    // The line the frame writes out under the model row: what the press would run, before it is
    // pressed.
    //
    // **The reading is the flag and the name, and never the program.** Which agent is on the row is
    // the machine's own, so the line begins with a word this cannot name — what it can name is what
    // Amenbo put after it. `model` is the name the road chose, and `none` is the other reading: a
    // line with nothing on it that names a model, which is what a reader who has never been asked is
    // already getting (`crate::harness::opening`).
    //
    // It is worth reading at all for the reason the registration form's own line is: a
    // model choice is a flag on a command line, and the promise the frame makes is that the reader
    // sees the line before they press it. A build that drew the choice on the row and left the line
    // alone would keep that promise falsely — the row would say one thing and the pane would open on
    // another, and nothing on the screen would look wrong.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "starts-on", required: &["model"], refs: &[], strings: &["model"], binds: false },
    // The first thing on the model row, which is the agent starting on whatever its own settings
    // already say — and what that comes to, where the agent said so.
    //
    // **It is a different fact from every other reading of this row.** `starts-on` reads the line a
    // press would run, and the whole of what the first choice does there is put nothing on it; a
    // reader looking at that line learns what will *not* be sent and nothing about what the agent
    // will do with it. The name here is the agent's own answer to a question it was already asked
    // — it arrives with the list of candidates and costs no second ask — so `model` is that name,
    // and `none` is the four providers that name no default at all, which say what they said
    // before.
    //
    // A road walks both, and it has to: the reading is one word drawn beside another, so a build
    // that named a model it was never told of and a build that named the wrong one are the same
    // fault from either end, and a road with only the naming half would pass on a build that put a
    // name on every provider on the row.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "stands-for", required: &["model"], refs: &[], strings: &["model"], binds: false },
    // A registered command as the frame draws it: the `name` on the row, and the `line` written out
    // beside it.
    //
    // **Both halves are read, and the line is the half that matters.** What is registered runs in a
    // terminal exactly as it was written — Amenbo composes none of it — so the promise the screen
    // makes is that a reader can see what a press would start before they press it. A frame that drew
    // the name alone would keep that promise for nobody, and one that drew a line it had tidied up
    // would keep it falsely.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "registered", required: &["name", "line"], refs: &[], strings: &["name", "line"], binds: false },
    // The opening instruction, arrived in a pane Amenbo did not compose the launch line of, and sent
    // rather than left waiting.
    //
    // Every pane gets that sentence, and a row off the catalog takes it as an argument before its
    // program starts — nothing to read afterwards. A line the reader registered has nowhere to put an
    // argument, so the sentence follows it into the pane instead: pasted once the pane has drawn
    // something, and submitted only once the pane draws the sentence back. **That second half is what
    // this reads.** A build that pasted and never sent leaves the reader a sentence sitting in an
    // input box; a build that sent blind would answer whatever the program asked first.
    //
    // `given-back` is the mark the road's own registered line puts in front of what it is handed, and
    // it is the road's word rather than the screen's for the reason every quoted word here is. It is
    // also what makes the reading a reading at all: a pane echoes what is put into it, so the sentence
    // is on the screen either way, and only a line the program gave back says it was ever sent.
    //
    // **The sentence itself is named in the instruction, and it is the one text here that may be.**
    // What a screen draws is in the run machine's language, and no road quotes it; this is not that.
    // It is the fixed English Amenbo hands an agent, the same on a machine set to any language, and
    // what the operator is given to look for stops before the command name in it — so the reading
    // holds on a dev-channel build as well as on the shipped one.
    //
    // **The absent half is the dangerous half, and it is the half a build gets wrong quietly.** The
    // sentence is put in whatever the program does, so a pane that never showed it is a pane the
    // newline was withheld from — the sentence is left in the input box for the person, and nothing
    // was answered on their behalf. A road reads that with a line the program cannot have been sent:
    // it registers a command that swallows what it is shown but still hands back any line it is
    // given, so the marked line appearing at all is a newline that went in blind. Where such a build
    // would have answered the first thing the program asked, this reading is the whole of the guard.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "handed-over", required: &["given-back"], refs: &[], strings: &["given-back"], binds: false },
    // Whether a question the pane is holding was answered for the reader — a newline into a program
    // that is waiting on one, which picks whatever the program has first.
    //
    // **It is the other half of the withholding `handed-over` reads, on the other sentence.** The
    // opening instruction is carried into a pane that has just started; the pane's name is carried
    // into one somebody has been working in for an hour, where what a screen's movement means is the
    // opposite — an agent answering, not a program still drawing itself. So the rename submits on
    // the words coming back and on nothing else, and a pane that swallowed the paste is left holding
    // it (`app/src-tauri/src/handover.rs`, `Terms::Rename`). Before it did, one store's own records
    // carried two dozen dialogues answered that way, some of them on choices that run something.
    //
    // `given-back` is the mark the program prints for each line it is given, and the mark is the
    // whole of what it prints: a stand-in that printed the line as well would put the rename's own
    // words on the screen, where the loop carrying them reads them back and takes them for the paste
    // having landed. It is the road's word rather than the screen's, for the reason every quoted
    // word here is.
    //
    // **Both halves are read on one road or neither is a reading.** A pane with nothing running in
    // it says nothing back either, so the absent half alone would be green on a build where the
    // program never started — what makes it a guard is the present half after it, where a person
    // sends something of their own and the same mark comes up.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "answered", required: &["given-back"], refs: &[], strings: &["given-back"], binds: false },
    // How many panes the page being shown draws. It is not the room on the page read back: what a
    // pane's size leaves over is how much of the page is free, and this is how many panes are
    // actually standing in it. The two part company on exactly the thing worth defending — a face
    // that filled the room left with empty boxes would be asking the same question three times over,
    // and a reading of the room could never tell that from a face with one pane on it.
    //
    // `empty` is how many of the boxes beside them are the way in — 0 or 1, since the page draws one
    // at its first gap and never a second. Left out, the reading is that there is at most one, which
    // is all a road needs while the page has room. It is worth saying exactly where the panes fill
    // the count: room the page has not got must not be offered, and "at most one" cannot tell a full
    // page from a page still offering.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "frames", required: &["count"], refs: &[], strings: &[], binds: false },
    // How much of a page one pane takes, read back off the pane itself — how much of the page between
    // the columns it is actually taking. It is the whole of what `stretch-pane` is for: a build that
    // drew the outline without laying the page out again under it would draw exactly the screen the
    // reader pulled away from.
    //
    // A road walks two sizes and never the asked-for one alone. A page read only after the pull has
    // nothing to say about what it was before, so a face stuck at one size — the one a road happened
    // to ask for last — would come out green from end to end.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "pane-size", required: &["size"], refs: &[], strings: &["size"], binds: false },
    // Which pane is in which place on the page being shown. The panes are laid down in reading order
    // — the top row left to right, then the row under it — so `place` is `first`, `second`, `third`
    // or `fourth`, and `shows` is the words a road typed into the pane it expects there.
    //
    // **It is the only reading that can tell an order from a count.** Two panes swapped on one page
    // leave everything else exactly as it was: the same panes standing, the same room left over, the
    // same page. Nothing but where they are says the carry landed, so a road that walked the gesture
    // and read `frames` would be green on a build that dropped it entirely.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "pane-at", required: &["place", "shows"], refs: &[], strings: &["place", "shows"], binds: false },
    // One pane carried past the one beside it, on the page itself. The row above a pane
    // is the handle — the pane below it is a running terminal, and a drag that began anywhere on it
    // would be a person selecting text — so what is held is that row and nothing else.
    //
    // The two panes are named by the words a road typed into them, the way `press-pane` names one:
    // that is what an operator can see, and a row above a pane nobody has named carries its folder,
    // which two panes in one folder would carry alike.
    //
    // `side` is which half of the pane it was let go over, `before` or `after`, since that is the
    // whole of what decides where it lands. Which halves those are depends on the pane: one taking
    // the whole width has its neighbours above and below it, and every narrower one has them to the
    // left and right (`app/src/shell/paneDrag.ts`).
    //
    // **Nothing moves until it is let go**, which is the promise this op carries and the reason it is
    // one step rather than two. A pane is a terminal somebody is reading, so an order that rewrote
    // itself under the hand would move what is under their eyes while a program is running in it.
    // What appears while the pointer is over a pane is a mark on the half it would land on, and
    // nothing else on the page moves at all.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "drag-pane", required: &["pane", "onto", "side"], refs: &[], strings: &["pane", "onto", "side"], binds: false },
    // And the other gesture the page itself offers: the corner of a pane pulled until it is the size
    // the reader wants. It is the grip at the bottom right and nowhere else, for the reason the row
    // above is the handle — the rest of a pane belongs to what is running in it. It is one of the two
    // ways to a size, the other being the list on the pane's own row (`pick-pane-size`): the corner
    // measures from the pane's left edge, so a pane in the right-hand column cannot be pulled out to
    // the whole page, and the list is what reaches it.
    //
    // It is not a change of look. The panes are one list laid down in order and the pages fall out of
    // that, so a pane that grew takes room the ones behind it were in and pushes the overflow onto
    // the next page — which is why a road walks it at all: what has to survive the re-laying is the
    // terminals running inside them.
    //
    // `size` is the size it is pulled to, one of the six. They are not a continuous width: what the
    // pull lands on snaps to the nearest of them, so an operator is told the size to stop at rather
    // than a distance to pull.
    //
    // `shows` is which pane, named by the words a road typed into it, the way `press-pane` names one.
    // Left out, it is the pane being worked in — the last one opened or typed at — which is what a
    // road that pressed a pane first has already pointed at.
    //
    // **Nothing changes size until it is let go**, for the reason nothing reorders until a carry is:
    // the terminal inside would be re-drawn at every step of the pull. What moves while the pointer
    // does is an outline over the page, and the pane under it is the size it was.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "stretch-pane", required: &["size"], refs: &[], strings: &["size", "shows"], binds: false },
    // The size picked from the pane's own row instead: the mark beside the row's menu draws the size
    // the pane takes now, and the list it opens holds the six, each drawn and named. It lands the
    // way a let-go corner does — the pane at that size, the panes after it laid down again — and it
    // reaches every size, which the corner of a pane in the right-hand column cannot. `size` and
    // `shows` are read as on `stretch-pane`.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "pick-pane-size", required: &["size"], refs: &[], strings: &["size", "shows"], binds: false },
    // What that list holds, read with it open and nothing picked: the six sizes in order from the
    // whole page down, each drawn with its name under it, and the one the pane takes now framed —
    // `size` is that one. It is read because the names are the claim: two halves that differ only by
    // which way they lie are told apart by them, and a list of drawings alone would pass a mark.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "size-list", required: &["size"], refs: &[], strings: &["size", "shows"], binds: false },
    // The panes put in an order the person asked for. It is four ops and not one,
    // because what is being defended is that they are four separate moments: the modal is opened,
    // cards are carried about inside it, and then the arrangement is either taken or thrown away. A
    // road that said all of it in one step could not tell a build that reordered on the drag from one
    // that reordered on the press — and the whole promise here is that a pane a person is reading
    // does not move until they say so.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "reorder-panes", required: &[], refs: &[], strings: &[], binds: false },
    // One card carried onto another. Both are named by what their pane is called, because that is
    // what the operator can see: the cards are the panes, and a road that said "the second one" would
    // be naming a position that the previous step of the same road has just changed.
    //
    // `side` is which half of the card it was let go over — `before` or `after` — since that is the
    // whole of what decides where it lands. There is no empty box to aim at anywhere in the modal.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "carry-pane", required: &["pane", "onto", "side"], refs: &[], strings: &["pane", "onto", "side"], binds: false },
    // The press that makes the order the real one. Nothing about the arrangement moves before it.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "keep-order", required: &[], refs: &[], strings: &[], binds: false },
    // And leaving without it. `how` is which way out was taken — `button`, `escape` or `backdrop` —
    // because the three arrive by different roads inside the app and a road that walked one proves a
    // third of the gate. What every one of them owes is the same: the panes are where they were,
    // however much was dragged about in there.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "drop-order", required: &["how"], refs: &[], strings: &["how"], binds: false },
    // Which page is being shown, counted from 1. Paging is one of the two ways to a pane that is not
    // on the screen and by far the commoner, so it is the move a terminal has to be able to outlive:
    // the page left is scrolled off the screen, and the panes on it are still running there.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "go-page", required: &["page"], refs: &[], strings: &[], binds: false },
    // The columns beside the panes, put away and brought back. `side` says which of the two: the rail
    // that lists the panes, and the file face on the other edge.
    //
    // **Which control does it is the whole reason both halves are here.** A column is folded by a
    // control of its own — the rail from the row above the panes, the file face from a cross on the
    // panel itself — and both are opened again from that same row. A road that only folded one of
    // them would leave the pairing untested on the other, and a column with no way back is the one
    // failure this face cannot recover from: nothing else on the screen says the thing is still
    // there to be asked for.
    //
    // They are two ops rather than one carrying a direction, for the reason `split-out` and
    // `fold-back` are two: the press that puts a column away and the press that brings it back are
    // in different places, and a road that named the wrong one would be pressing something else.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "hide-side", required: &["side"], refs: &[], strings: &["side"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "show-side", required: &["side"], refs: &[], strings: &["side"], binds: false },
    // A column's edge, dragged. `toward` is which way — `wider` takes room from the panes,
    // `narrower` gives it back — and both halves are walked, because a width that only ever grows is
    // half a control and the half a reader is left with is the one that took their pane's room.
    //
    // `side` is `rail` or `files` for the two columns beside the panes, and `tabs` for the projects
    // at the edge of the face. The tabs' named width is dragged and kept the same way, for the
    // device rather than for the project it was dragged in; their folded width is the mark's own and
    // is not dragged, so a road that walks this one leaves the names drawn.
    //
    // `broad` is the third, and it is a place rather than a distance: drag until the column is about
    // as wide as the panes. It is here for the width a road has to be able to *recognise* later
    // (`side-span`), which the other two cannot hand it — a finger's width either way is a difference
    // between two shots, and nothing an eye can name on one.
    //
    // `cover` is the fourth, and a place as well: drag the wide width on until the panes are gone
    // behind it. It is separate from `broad` because the two stop in different places — the narrow
    // width stops where the panes would be squeezed away, the wide one goes on to the rail — and an
    // operator handed the wrong sentence would let go somewhere neither reading can name. What it is
    // for is `side-cover`, the way `broad` is for `side-span`.
    //
    // **It is the one step on these roads aimed at a line.** The edge carries no name, so nothing
    // reaches it the way a button is reached — the screen tool drags between two points, and working
    // those out of the screen is an operator's. So the instruction says where to put the pointer and
    // what to watch follow it, and the shot after it is what an eye closes.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "drag-side", required: &["side", "toward"], refs: &[], strings: &["side", "toward"], binds: false },
    // A press on a pane, meaning nothing but the press — a person going to that pane and to no other.
    //
    // **Three roads read it, and the first two read the same fact.** It is what puts the reading
    // column back to its narrow width, the next press outside that column saying where the reader is
    // looking; and it is what ends a turn an agent handed over, the hand going up by declaration and
    // coming down by the person arriving. Neither is about what the press does to the pane.
    //
    // **The third is about exactly that.** A press on a pane that was not the one being worked in
    // hands the keyboard to the box under it (`app/src/shell/TerminalPane.tsx`), so that what the
    // person types next lands where they pressed rather than in the pane they came from — which is
    // what `keys-in-the-box` reads. Nothing else in the pane moves, on that road or on the two
    // above it.
    //
    // **It is not `type-line` with the typing left out.** That step's press is a way to reach the
    // input line and what it is about is the line; this one leaves the pane as it found it, and a
    // road that typed to get here would be reading a column beside a pane that had changed under it.
    //
    // `shows` is which pane, named the way `type-line` and `paste` name one: by the words a road
    // typed into it earlier. Left out, it is the page's one pane.
    OpSpec { kind: Kind::Action, domain: Domain::Workspace, op: "press-pane", required: &[], refs: &[], strings: &["shows"], binds: false },
    // Whether a column is beside the panes at all. `present: false` is the half the folding is proved
    // by, and it is the half worth having: a column that went away is what gives the panes the width,
    // and a face that drew it anyway would look exactly like one that had honoured the press until
    // somebody measured. It is not required, the way it is on no assert this face has: absence is
    // said out loud and presence is what a step means when it says nothing.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "side", required: &["side"], refs: &[], strings: &["side"], binds: false },
    // And how wide it is, after a drag. `wider` says which way it should have gone, against where it
    // stood on the shot before — the two pictures side by side are the reading, which is why this one
    // is left to an eye rather than to a search for words.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "side-width", required: &["side", "wider"], refs: &[], strings: &["side"], binds: false },
    // And how wide it stands, on one picture. The neighbour above answers against the shot before it,
    // which is an answer a road loses the moment the whole face changes underneath: crossing to
    // another project redraws every column on it, and "wider than it was" is then about two faces
    // rather than about one width. So this one is read against what is beside the column on its own
    // shot — the panes, whose width is whatever the column left them.
    //
    // `span` is `thin` for a column the panes are plainly wider than, `broad` for one that has taken
    // about their width or more. It is the reading the tab column is dragged against too: the panes
    // are the landmark on that shot as much as on any other, whichever columns stand between. Two answers rather than a number, because what closes it is an eye
    // at a picture and a person at the screen has no ruler. Which is also why `broad` is reached by
    // `drag-side toward: broad` and not by the finger's width the other direction moves: a difference
    // an eye is to swear to has to be a difference an eye can see.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "side-span", required: &["side", "span"], refs: &[], strings: &["side", "span"], binds: false },
    // And how much of the panes is left beside the reading column at its wide width, which is the one
    // question the neighbour above cannot answer for that width. `span` divides the width between the
    // column and the panes, and the wide width the column ships with takes about half of it — so a
    // wide width somebody dragged out and the one nobody touched are the same answer on `span`
    // whenever the window is the size the application opens at, and on a window dragged wider the
    // shipped one turns `thin` while the build is perfectly correct. A reading resting on the size of
    // the window is a reading a road cannot carry.
    //
    // What does not rest on it is whether any of the panes is showing. The wide width lies over the
    // panes rather than beside them, and it stops at the rail: the one it ships with leaves a strip of
    // the work in view on the narrowest window the application opens, and one dragged to the stop
    // leaves none on the widest. So `cover` is `part` for a column with some of the panes still
    // showing beside it, `all` for one with none — a presence rather than a proportion, which is why
    // it stands as an op of its own instead of a third answer on `span`.
    //
    // `side` is here for the shape of the family and is `files`: the rail has one width and is never
    // drawn over anything, so there is nothing for this reading to be about on that side.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "side-cover", required: &["side", "cover"], refs: &[], strings: &["side", "cover"], binds: false },
    // Which face the lamp on a pane's label is showing. It is the one reading that says a pane is
    // *alive* rather than drawn: a terminal that ended leaves its last output where it was, so words
    // on a pane outlive the process that wrote them and a road reading only those cannot tell a
    // session that came back from the picture of one. `face` says which of the two is being read —
    // `lit` for output arriving, `out` for none. The lamp's hue is not this op's and
    // must not be read as its neighbour: hue says which pane, and the face says whether anything is
    // coming out of it.
    //
    // **Neither face moves**, so both are a picture and both can be shot. What the lamp follows is
    // the stream and nothing is read into it: a pane printing nothing may be building, thinking or
    // waiting on a person, and no face here tells those apart.
    OpSpec { kind: Kind::Assert, domain: Domain::Workspace, op: "dot", required: &["face"], refs: &[], strings: &["face"], binds: false },

    // ── the file face ─────────────────────────────────────────────────────────────────────────────
    // The folder a project is bound to, read from inside Amenbo: the folder itself, folded down, with
    // what git says about each row drawn as a colour on it. Every op is the screen's —
    // `cat` is not Amenbo doing anything — and `section` says which part of the column a row is being
    // looked for in: the folder's own names, the two lists in the half of the panel that is git's,
    // or one of the two layers of the history across the panes. All four are rows with a name on
    // them, which is what makes one arg enough.
    //
    // Which of the project's folders this panel is about, chosen from the list under the project's
    // name (`app/src/files/RootPick.tsx`). One folder is the window's answer to which
    // repository a press writes to, so what this op moves is not the tree alone: the half beside it
    // and the column on the far side of the panes read the same choice.
    //
    // The row is named by the folder's short name, which is what the list draws. The button carries
    // the whole path and the rows do not, so a road naming a path would be naming something no row
    // says.
    //
    // **The control is drawn only where there is more than one folder to choose**, which is one
    // project in twenty-one — so a road that walks this op stands up two folders itself rather than
    // expecting to find them.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "root-pick", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Which of the panel's two halves is up — the folder's own names, or what git says about them
    // (`app/src/shell/FolderRail.tsx`). A column this narrow has room for one, so the
    // two take turns and reaching either is a press.
    //
    // `half` is `files` or `git`. The step says the half to end in rather than the tab to press, the
    // way `show-side` says the column to end with: the pair is a switch between two states, and a
    // road that pressed regardless would land on the other half whenever a run came up already
    // standing on the one it asked for.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "show-half", required: &["half"], refs: &[], strings: &["half"], binds: false },
    // Unfolding the folder. It is a value and not two ops because it is one control that opens and
    // shuts, unlike the two windows' way out and way back, which are pressed in different places.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "tree", required: &["open"], refs: &[], strings: &[], binds: false },
    // One folder opened a level, or shut again with `open: false`. Folders are opened one at a time
    // on purpose — the level below is fetched when it is asked for — so a road reaching something
    // deep names each step of the way.
    //
    // The two halves are a value rather than two ops, the way the whole tree's are: what opens a
    // folder is the press that shuts it. Shutting one is how a road keeps a name on the screen once,
    // which is what a road pasting copies anywhere needs — a copy carries the name it came from.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "enter", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // A file opened, from whichever section it is being pressed in. The row is named by the words it
    // draws, which is the file's own name.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "open", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },
    // And back out of it, by the way drawn on the screen. It is one of two — the other is the key
    // below — and this is the one a reader finds without knowing it is there.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "back", required: &[], refs: &[], strings: &[], binds: false },
    // A key pressed on the file face. The vocabulary is closed at the driver rather than here: what
    // a key does is the face's, and a road naming one the face has no answer for is a road nobody
    // can walk.
    //
    // It is an op of its own and not an argument on the ops above, because what a key reaches is
    // decided by where the reader is standing rather than by what is being asked for: the key that
    // leaves takes one layer per press, so the same step means the file on one press and the panel
    // on the next.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "press", required: &["key"], refs: &[], strings: &["key"], binds: false },
    // Which of its two forms a Markdown file is drawn in — what the text says (`rendered`), or the
    // text itself, hashes and all (`source`). Markdown is the only file with two, and the control is
    // drawn for it and for nothing else.
    //
    // The step names the form to end in rather than the press, because the one control is a toggle:
    // a road saying "press it" would mean the other form on a face that had already been switched,
    // and what a road is about is where the screen ends up.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "show-as", required: &["form"], refs: &[], strings: &["form"], binds: false },
    // The open file read again as the encoding the reader names, chosen from the control on its own
    // row that says what it was read as. The guess reports no confidence and breaks nothing visible
    // when it is wrong, so this door is the only thing standing between a reader and a file that
    // quietly says something else — and a door nobody walks is a door nobody knows is shut.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "reopen-with", required: &["encoding"], refs: &[], strings: &["encoding"], binds: false },

    // ---- looking for words: in the file that is open, in the names of the tree, in the folder ----
    // **Three surfaces and three ops, because they are three questions.** What is in this file, what
    // a name in this folder is called, and what is inside every file under it: a road that said only
    // "find" would leave which of the three it meant to the operator, and the three answer with
    // different things on different parts of the screen.
    //
    // **Each folds the key into the act.** Opening a panel and typing into it is one thing a reader
    // does, and a road that parted them would have a step whose whole content is that a panel came
    // up. The key is named in the line all the same — it is what the road is proving reaches the
    // page, which is not true of every key a machine has: one of them is taken by the webview on
    // one operating system and reloads it, and the page never hears it at all.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "find", required: &["what"], refs: &[], strings: &["what"], binds: false },
    // Walking the matches. It is its own op because replacing is about the match the editor is
    // standing on, and after a word has just been typed it is standing on none.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "find-next", required: &[], refs: &[], strings: &[], binds: false },
    // What goes in their place, in the file that is open. `all` is the difference between the two
    // presses beside the box, and it is required rather than defaulted: which of them a road means
    // is the whole of what it is walking, and a road that left it out would be walking whichever one
    // this file happened to choose for it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "replace", required: &["with", "all"], refs: &[], strings: &["with"], binds: false },
    // The tree narrowed to the names holding a word. It reaches past what is open, which is what it
    // is for — a reader narrowing a tree is doing it instead of opening folders to look.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "filter", required: &["what"], refs: &[], strings: &["what"], binds: false },
    // And the inside of every file under the folder. `ignored` is the half the repository leaves
    // out and `regex` is whether the query is a pattern rather than a word, and both name the state
    // their control ends in rather than a press on it — the screen stands from the moment it is
    // opened, so a road looking through the same folder twice comes back to controls already
    // answering one way, and a step that meant "press it" would turn one off on the second of the
    // two. Left off, the search follows the ignore file the way the screen does and reads the query
    // as the letters it is.
    //
    // `regex` is named on the search rather than on the replacement although it is the replacement
    // it changes most: `$1` in `search-replace` is the first thing the *pattern* put in brackets,
    // and there is no pattern unless this control is in. A road writing a group says so here.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "search", required: &["what"], refs: &[], strings: &["what"], binds: false },
    // One hit pressed, which opens its file at its line. Both halves are named because a file is
    // drawn once in the list however many lines of it were found, and which line the press was on
    // is what the step after this one reads.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "search-open", required: &["name", "line"], refs: &[], strings: &["name"], binds: false },
    // One hit, or a whole file's worth of them, taken out of the list so that a replacement does not
    // reach it. `line` left out is the file's own way out, which takes every hit in it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "search-drop", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // What goes in the place of everything left in that list. **It is not `replace` with a wider
    // reach**: that one is the file on the screen and this one is files nobody has opened, and the
    // question in front of it is asked on that difference alone.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "search-replace", required: &["with"], refs: &[], strings: &["with"], binds: false },
    // Whether a row is standing in a section. `present: false` is the half several of these roads are
    // about — a file the folder holds but the face must not offer, because it is ignored.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "listed", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },
    // The number the heading over one of git's lists carries — how many paths git named for it.
    //
    // **It is read off the heading and never counted off the rows.** A window is drawn over these
    // lists, so most of what is in one is out of the document; counting what stands on the screen
    // would answer how tall the box is. The heading is the one place the whole is said.
    //
    // **What it defends is the number meaning files.** Asked with git's default, a folder nothing is
    // recorded from comes back as one line for the folder, and the heading then counts lines rather
    // than the files a reader is about to stage. The two answers differ by a number and by nothing
    // else on the screen, which is why a road needs this to tell them apart.
    //
    // `section` is which list, named the way `listed` names one, and it is one of git's three: the
    // tree and the two lists in the column across the panes carry no such number.
    //
    // `count: 0` is the reading that no number stands there. The lists of what has changed and what
    // is staged draw one only where there is something to count, so nought is an absence and the
    // instruction says so rather than sending an operator hunting for a `0`; the list of conflicts
    // draws its own number at nought like any other (`app/src/files/GitPanel.tsx`).
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "counted", required: &["section", "count"], refs: &[], strings: &["section"], binds: false },
    // What git says about a row, drawn on it as a colour. `mark` names which of the three
    // the row is wearing — `untracked`, `added`, `modified` — rather than the colour itself: what each
    // one is drawn in is a theme's to choose, and a road naming a colour would go red the day one moved.
    //
    // It is a `Review` on the screen, and the only assert on this face that could never be anything
    // else. A shot is read for words, and a colour is not one — the row says the same letters wearing
    // it as it does bare. `present: false` is the half an ignored row is read by: git records nothing
    // about it, so it wears no colour while standing on the tree like any other.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "row-mark", required: &["name", "section", "mark"], refs: &[], strings: &["name", "section", "mark"], binds: false },
    // What the open file says it was read as. The name is the one the build itself offers — a road
    // that spelt an encoding its own way would be asking for a label nothing draws — and what it
    // proves is that the row follows the reader rather than the guess.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "read-as", required: &["encoding"], refs: &[], strings: &["encoding"], binds: false },
    // What the column has open draws — a file, or the draft page that sits on the first of its tabs.
    // `shows` is words the road itself put there, so a reading finds them because what was written
    // reached the screen and for no other reason.
    //
    // `as` says what the words are standing in. Two of its three answers are a Markdown file's forms,
    // and asking for either hands the whole step to an eye: they carry the same words — that is what
    // makes them the same file — and what tells them apart is punctuation a reading throws away and a
    // size no reading reports, so a step judged on the words alone would pass on the very form it was
    // written to catch. The third is `picture`, and it is the opposite: the words are drawn inside the
    // file, so reading them off a shot is the whole of the question.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "reading", required: &["shows"], refs: &[], strings: &["shows", "as"], binds: false },
    // One of the face's standing lines, named by what it says rather than by its wording: the words are
    // the interface's own, and which language the run's machine is in is not a road's to know.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "says", required: &["note"], refs: &[], strings: &["note"], binds: false },
    // A hit standing in the folder-wide search's list. `name` is the file it is in and `line` the
    // line it is on; `shows` is words off that line, for a road proving *what* was found rather than
    // that something was. `present: false` is the half the switch is walked by — a file the
    // repository ignores is not in the list until the reader asks for it.
    //
    // The words looked for are `shows` where a road gave one and the file's name otherwise: a list
    // drawing the name of a file it found nothing in would be the failure, and the name is what says
    // it is there at all.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "found", required: &["name"], refs: &[], strings: &["name", "shows"], binds: false },
    // Why a carry stopped, said on the line that comes up at the foot of the window and goes on its
    // own (`app/src/components/NoticeToast.tsx`). A carry is not one act — it takes the rows it was
    // given in order and stops on the first that will not go — so what is on that line is the row it
    // got to and the reason it got no further (`app/src/files/stopped.ts`).
    //
    // It is a line of its own rather than one of `says`'s: those stand beside the panes for as long
    // as what they are about is true, and this one is said once, about an act, and goes. A road that
    // read it as a standing line would be told to look where it never was.
    //
    // `why` names the reason the way `note` names a line — by what it says, not by its wording. The
    // five are the ones Amenbo decided and can therefore say in any language; what a filesystem
    // refused comes back as that machine's own sentence, in whatever language it was built with, and
    // is nothing a road can name.
    //
    // `name` is the row it stopped on, and it is required for the reason a stopping is worth reading
    // at all: a carry of several rows leaves some of them in the folder, and a line that named no row
    // would leave the reader — and the road — unable to say which.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "stopped", required: &["name", "why"], refs: &[], strings: &["name", "why"], binds: false },
    // The way to keep what was typed, read as a control rather than pressed. A file the panel already
    // knows has moved under the reader cannot be saved from here — the mark it is holding is the one
    // the door refuses — so the control is shut, rather than taking a press that spends a round trip
    // and lands back on the screen the reader is already reading. It takes no arguments because the
    // face draws one of these, in the row above the text, and the file it belongs to is the one open.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "save-shut", required: &[], refs: &[], strings: &[], binds: false },

    // ── the branch the folder is standing on ──────────────────────────────────────────────────────
    // The line at the top of git's half, and the list it opens (`app/src/files/GitBranch.tsx`).
    //
    // Opening the list is not an op of its own, the way picking a folder is not: the list closes
    // itself on the next press anywhere outside it, so a road that opened it and stopped would be
    // describing a screen that is already going. Each of these is the press that opens it and the
    // row that is then pressed, together.
    //
    // Moving onto one that is already there, and making one that is not. Two ops because the rows
    // are two: the branches are the list, and making one is the row at its foot, which turns into a
    // box to type in. A name made there is made where the reader is standing and moves them onto it,
    // so there is nothing between the typing and the move for a road to say.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "branch-go", required: &["name"], refs: &[], strings: &["name"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "branch-new", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Which branch the folder is standing on, read off that same line. It is the one reading that
    // says a move went through: the list closes either way, and a refusal leaves the reader where
    // they were with nothing on the list to show for it.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "on-branch", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // What git wrote on the way back from one of this half's doors, drawn as git wrote it. `shows` is
    // part of that text, and it is git's own English rather than anything Amenbo says: a refusal here
    // is not rewritten, not summarised and not turned into a code with a template behind it, so what
    // a road looks for is the sentence the reader would have got at a terminal.
    //
    // **Where on the half it is drawn is not part of the reading.** A door's refusal lands under the
    // branch line, and the read that draws the branch line at all can be the thing that failed — on a
    // folder git would not answer about there is no branch line for a sentence to sit under, and the
    // words are in the frame that says so instead. A road that named the place would have to name a
    // different op for each of them, which is two names for one sentence.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "git-said", required: &["shows"], refs: &[], strings: &["shows"], binds: false },

    // ── a merge, and what it could not settle ─────────────────────────────────────────────────────
    // Bringing a branch in is asked of the same list as moving onto one, on a second face of it: the
    // names are the same names, and a row that did one thing on a press and another on a modifier
    // would be a row whose answer a reader cannot see before making it. So it is an op of its own
    // rather than an argument on `branch-go`.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "branch-merge", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Whether a merge is underway, read off the band under the branch line. **It is not the list of
    // conflicts**: the band hangs on git's own record of an unfinished merge, so it is still up when
    // every conflict has been settled and the list below has gone. That gap is the whole reason this
    // is a reading of its own — a road that took the list for the merge would call a merge finished
    // one press too early.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "merging", required: &[], refs: &[], strings: &[], binds: false },
    // How many marks git left in one of those paths, counted off the file rather than asked of git:
    // the file is settled by whoever settles it — the reader in the column across the panes, or the
    // agent in the pane — and nothing else on this face can say how far that has got.
    //
    // `n: 0` is not a nought on the screen. Once nothing is left the row stops counting and offers
    // the way to declare it settled instead, so the two never stand together and the reading says
    // which of them is drawn.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "marks", required: &["name", "n"], refs: &[], strings: &["name"], binds: false },
    // That declaration, which is staging the path. Nothing does it for the reader however few marks
    // are left: what the count says is that the file no longer holds git's marks, and what this says
    // is that a person looked at it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "settle", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // The commit that ends the merge. It is not `commit`: git wrote the message when the merge began
    // and takes that one, so there is no box to type into and nothing for a road to say but the
    // press.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "merge-continue", required: &[], refs: &[], strings: &[], binds: false },
    // And the way out of one, which asks first. `answer` is `yes` or `no`, and both are a road's to
    // walk: what a conflict settled by hand and never recorded is worth is exactly what the question
    // is for, and a question only ever answered one way is half a control.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "merge-abort", required: &["answer"], refs: &[], strings: &["answer"], binds: false },
    // ── what is put aside, and taken back out ─────────────────────────────────────────────────────
    // The list the last of the buttons under the branch line opens, which is the one door on this
    // half that opens a list rather than doing a thing (`app/src/files/GitPanel.tsx`).
    //
    // Only what git already follows goes into a stash here, so a road reaches this at all by having
    // changed a file git has recorded before — where nothing is followed the row that puts things
    // aside is not drawn, rather than drawn to come back with git's refusal.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "stash", required: &[], refs: &[], strings: &[], binds: false },
    // Opening that list and stopping there, which the branch's list has no op for and this one needs:
    // what is put aside is written nowhere else on the face, so a road with no way to hold the list
    // open has no way to read it. It closes on the next press anywhere outside it and that press
    // still lands, so a road reads the list and simply goes on.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "stash-list", required: &[], refs: &[], strings: &[], binds: false },
    // One of its rows pressed, which takes that stash back out and drops it. The row is named by the
    // line git wrote on the stash, for the reason `git-said` is read that way: the name it sits under
    // is `stash@{0}`, which says where a stash is and not which one it is — the row under that name
    // is a different stash the moment another is made.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "stash-restore", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // And that same line read rather than pressed. `shows` is part of git's own sentence about where
    // the stash was made — the branch it was made on, and the commit it was made over — so what a
    // road looks for is English however the interface around it is drawn.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "stashed", required: &["shows"], refs: &[], strings: &["shows"], binds: false },

    // ── what git is told, and what it has written down ────────────────────────────────────────────
    // The half of the panel that is git's is a pair of lists and one press under them: what has
    // changed, what is staged, and the commit that writes the second of those down
    // (`app/src/files/GitPanel.tsx`).
    //
    // **A row moves between the two lists by its own box**, and the box means the list it is in — a
    // row of the changes is staged by ticking it, and a row of the staged is taken back out by
    // unticking it. Two ops rather than one carrying a direction, because a road naming the wrong
    // one would be pressing a box in the other list: the same name stands in both while a path is
    // changed, staged, and changed again, and that is git's answer rather than a state to be tidied
    // away.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "stage", required: &["name"], refs: &[], strings: &["name"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "unstage", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // Space on the row the keyboard is standing on is the same box pressed from the keyboard, so it
    // is `press` and not an op here — the key is the driver's vocabulary, the way every other key on
    // this face is.
    //
    // **The box on the line a list is named on is a third thing, and it is the list's.** It takes
    // every row the list draws in one call out to git, whatever the reader has picked out — so a
    // road that walked the row's box has said nothing about it. Two ops rather than one carrying a
    // direction, for the reason `stage` and `unstage` are two: the box means the list it is on, and
    // naming the wrong one is pressing a box in the other list. Neither names a row, because what it
    // takes is not rows but the list.
    //
    // It is not drawn over a list with nothing in it: there is no list to take, and a box offering
    // to take one would be a press with nothing behind it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "stage-all", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "unstage-all", required: &[], refs: &[], strings: &[], binds: false },
    // The message written and the commit made, which is one move on this face: the box and the press
    // stand together under the lists, and a commit with nothing typed is refused by the control being
    // down rather than by anything a road could read.
    //
    // **What it writes down is what is staged and nothing else.** The paths are named on the command
    // git is given, so a pane that has staged something of its own in the same repository keeps it
    // (`git-panel-spec`, 3-2) — which is a reading a road takes on the lists afterwards rather than
    // an argument here.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "commit", required: &["message"], refs: &[], strings: &["message"], binds: false },
    // What has been written down, opened in the column across the panes. It is one press and it is
    // not drawn until it is made: the history costs a call of its own, and a face that asked for it
    // on the way past would charge every reader for a column they never opened.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "history", required: &[], refs: &[], strings: &[], binds: false },
    // One layer deeper into that column. It is one op for both layers because it is one row: the
    // list's rows are commits and a commit's rows are the paths it touched, and which of the two a
    // step means is decided by where the reader is standing — the same fact `press` turns on.
    //
    // The row is named by the words it draws: a commit's subject on the first layer, and a file's own
    // name on the second.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "history-open", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // And back out, one layer a press, by the way drawn at the top of the column. The key does the
    // same thing and is `press` — this is the one a reader finds without knowing it is there, which
    // is the reason `back` is an op of its own beside the key.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "history-back", required: &[], refs: &[], strings: &[], binds: false },
    // The patch git wrote for one path of one commit, at the bottom of that column. `shows` is a line
    // of it, and the line is git's own text: nothing here rewrites what a diff says, so a road can
    // name a line it put in the file itself and find it again with the character git marks it with.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "patch", required: &["shows"], refs: &[], strings: &["shows"], binds: false },

    // ── what is here and what is on the other side ────────────────────────────────────────────────
    // The three presses that reach the shared repository, in the row under the branch's name
    // (`app/src/files/GitPanel.tsx`). **The window makes these calls itself** rather than writing
    // them into a pane for somebody else to run.
    //
    // Three ops rather than one carrying which of them is meant, because they are three different
    // acts with three different answers: reading the other side leaves this one where it was,
    // bringing it in moves this one, and sending moves the other. A road naming the wrong one would
    // be pressing a control beside the one it meant, which is the reason `stage` and `unstage` are
    // two as well.
    //
    // `stops` says the call will not come back on its own: git has something to ask before it can go
    // out, and what comes up is a question rather than the row within reach again. It is on the step
    // rather than read off the screen because the operator is told what to do before they press, and
    // the two presses want opposite things of them — waiting for the row on the road where nothing
    // is asked, and answering on the road where something is.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "fetch", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "pull", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "push", required: &[], refs: &[], strings: &[], binds: false },
    // And the two numbers those presses move, drawn beside the branch's name: what is recorded here
    // and not on the other side, and what is on the other side and not here. They come off the same
    // read of git that the lists do, so a road walks them without anything else being asked of the
    // folder.
    //
    // `count: 0` is the reading that nothing stands there. The face draws a number only where there
    // is one to draw — a pair of zeroes says "nothing to do" in two numbers where none says it
    // better — so a road asking for zero is asking for the absence, and the instruction says so
    // rather than sending an operator hunting for a `0` that is never drawn.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "ahead", required: &["count"], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "behind", required: &["count"], refs: &[], strings: &[], binds: false },

    // ── the question git stopped to ask ───────────────────────────────────────────────────────────
    // What comes up when one of those three presses reaches a repository that wants to know who is
    // sending (`app/src/files/GitAsk.tsx`). It is filed here rather than under the face
    // it is drawn on because what raises it is a press on this half and nothing else does: the
    // window runs those three calls itself, and this is the one thing they can stop for.
    //
    // **Two ops read it, because the dialog is written by two hands.** `ask-asked` is git's own
    // sentence, word for word and in whatever language git wrote it, so `shows` is git's English and
    // not anything Amenbo says. `ask-doing` is the line above it, which is this side's: it names the
    // call that is waiting, and what a road looks for in it is the call's own name inside a frame
    // the interface translates.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "ask-doing", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "ask-asked", required: &["shows"], refs: &[], strings: &["shows"], binds: false },
    // Whether the box hides what is typed into it. git's two questions are one dialog drawn twice,
    // and this is one of the two things that tell them apart on the screen — a name goes in plain
    // and a password does not.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "ask-hidden", required: &[], refs: &[], strings: &[], binds: false },
    // And the other: whether the offer to keep the answer on this machine is there at all. It is
    // there only where the question names a whole credential — git's second, the one already
    // carrying the user — because there is nothing to keep before that, and `present: false` on the
    // first is what says so.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "ask-keep", required: &[], refs: &[], strings: &[], binds: false },
    // What the person types into it. `said` is the answer, and it is the road's own word rather than
    // anything real: a road about the asking ends before the answer is worth anything.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "ask-say", required: &["said"], refs: &[], strings: &["said"], binds: false },
    // And the two ways out, which are two ops and not one answer with a yes and a no. What they send
    // down the wire are different things: an answer git reads, and nobody having answered — and git
    // reads an empty password as a password, so the second cannot be spelled as the first with
    // nothing in the box.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "ask-go", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "ask-cancel", required: &[], refs: &[], strings: &[], binds: false },

    // ── the files the column is holding ───────────────────────────────────────────────────────────
    // The reading column holds several files at once, as a row of tabs above the one on top
    // (`app/src/files/FilesPanel.tsx`), and these are the three ways a road walks that row.
    //
    // One tab pressed, bringing its file up. `name` is the file's, which is what the tab is drawn
    // with; left out, it is the draft page, the one tab with no name a road could type — its words
    // are the interface's own, and it is the only tab that is always there. The two are one op
    // because they are one row, the way `menu-on-folder`'s two are one menu.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "tab", required: &[], refs: &[], strings: &["name"], binds: false },
    // The same file reached from the control at the end of that row instead. It is a second door and
    // not a convenience: the row scrolls sideways and never wraps, so a tab far enough along it is
    // off the end, and this is the only way to one that is. It names a file and never the draft
    // page — what the control lists is what a reader opened.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "more-tabs", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // And the row read back: which files it holds, in the order they were opened. `names` is all of
    // them, so a road reads what is **not** there as well — a file opened twice is one tab, and a
    // tab closed leaves the rest standing.
    //
    // A `Review`, though every word on it is the road's own. What is being asked is an order and a
    // whole: a reading finds each name wherever it stands, and finds them all with a fourth tab
    // beside them. Both are what this exists to catch.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "tabs", required: &["names"], refs: &[], strings: &[], binds: false },
    // The mark on one tab, which says that file is holding something the disk does not have. Named
    // by the file rather than read off whichever tab is on top: the mark belongs to the text, so
    // several tabs can carry one at once and a road says which it means.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "tab-unsaved", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // And one tab closed by the cross on it, which is the press that throws away what that file is
    // holding. `answer` is what the reader says to the question in front of it — `yes` closes the tab,
    // `no` leaves it standing — and is left out for a file with nothing to lose, where the press asks
    // nothing at all. It is not `back` with a name: that one closes the file being read, from the row
    // above it, and this is the row of tabs.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "close-tab", required: &["name"], refs: &[], strings: &["name", "answer"], binds: false },

    // ── changing what is in a file ────────────────────────────────────────────────────────────────
    // The words typed into the editor an opened file draws. They go on the end and on a line of their
    // own, which is what lets a road read the file afterwards for **both** what it already held and
    // what was added: a save that wrote only the typing would pass a reading of the new words and
    // have thrown the file away.
    //
    // It is one op and not two — the caret put where it goes, and then the typing — because on this
    // face they are one move, the same reasoning `name` is one op for.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "edit", required: &["types"], refs: &[], strings: &["types"], binds: false },
    // The same typing, with the way out pressed straight after it — one step, because the whole of
    // what it is about is the gap between the two.
    //
    // The draft page keeps what is typed on it without being asked, and it keeps it a moment after the
    // typing stops (`app/src/files/MemoPage.tsx`). So a road that typed in one step and left in the
    // next would be walking the moment's quiet, not the way out: every step here is handed over and
    // photographed before the next one starts, and the page has written and settled long before the
    // operator reaches the door. Said as one movement, what the door is asked to carry is a sentence
    // the page has not written yet.
    //
    // `how` is which door, and the two arrive by different roads inside the app. `menu` is the app's
    // own way out — the item `⌘Q` reaches — which ends every window there is; `split-window` is the
    // close on the window a terminal was split out into, which ends that window alone while the app
    // stands. A road that walked one would leave the other's half unproved, the unwritten sentence
    // being handed over separately on each.
    //
    // `types` is the reader's own words, for the reason `edit`'s are.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "edit-and-leave", required: &["types", "how"], refs: &[], strings: &["types", "how"], binds: false },
    // The same box filled from the clipboard instead of from the keyboard. It is a separate op and
    // not `edit` with the words left out, because a road cannot spell what goes in: what arrives is
    // whatever the last copy put there, and on the road this exists for that is a path the run
    // minted and nobody can write down beforehand.
    //
    // **It is an ordinary text box, and that is the whole of why it is here.** A path pasted into a
    // pane comes with the quoting a shell needs, so a road that read only the pane could not tell a
    // plain path on the clipboard from a quoted one. This is where the plain half is read, with
    // `files reading`.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "paste-into-editor", required: &[], refs: &[], strings: &[], binds: false },
    // The same box filled from a **picture** on the clipboard rather than from words, which is a
    // second op for the reason `workspace paste-image` is one beside `workspace paste`: what the
    // clipboard is holding decides what lands. Words land as themselves; a picture is written down
    // first and what lands is where it went, so a road that could not tell the two apart would go
    // green on the words while nothing was ever written.
    //
    // **The press is the same on all three machines**, which is where this parts company with the
    // pane's. A box a person writes in has no program to hand a control character to, so Linux reads
    // the clipboard on the plain paste key rather than on one of its own
    // (`app/src/core/clipFiles.ts`).
    //
    // **What lands is bare**, and that is the half worth reading here. A pane quotes the path it is
    // handed because a shell would otherwise read a name with a space in it as two words; a box a
    // person writes in has no shell behind it and quotes nothing, so the same picture reaches these
    // two places in two different shapes and only one of them can be read in a pane.
    //
    // It names no box: what is pasted into is whatever the column has open, the way `edit` and
    // `reading` name none — the draft page reached by `tab`, a file by `open`.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "paste-image", required: &[], refs: &[], strings: &[], binds: false },
    // And the typing kept. It takes no args: what is saved is the file that is open, and where the
    // bytes go is not a road's to say.
    //
    // **Nothing is asserted here**, and that is deliberate. What the panel draws once a save is
    // through is that there is nothing left to save, which is a reading of the control rather than of
    // the file — a face that drew it having written nothing would read exactly the same. So a road
    // that means to prove the bytes landed leaves the file and opens it again, which is the app
    // reading the disk, and the only reading that could not have come from what was on the screen.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "save", required: &[], refs: &[], strings: &[], binds: false },
    // The offer beside the line about the file having moved: take what is on the disk now, and lose
    // what was typed. It is the panel's whole answer to a file written under a reader — lining two
    // texts up is the pane's agent's work and not this face's — so it is one press and takes no args.
    //
    // **What it proves is the disk.** The editor holds what somebody typed until this is pressed, so
    // a reading taken after it is a reading of the bytes, and it is how a road tells a save that was
    // refused from one that went through without leaving the file and opening it again.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "read-again", required: &[], refs: &[], strings: &[], binds: false },
    // The question a reader cannot settle from the line alone: what actually differs. The press puts
    // the disk's text and the editor's side by side, and the two answers stand on that screen as well
    // as beside the line — so nobody chooses from memory after closing it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "see-difference", required: &[], refs: &[], strings: &[], binds: false },
    // And that screen read back: a word out of each side, named by which side it is on. Both are
    // asked for in one step because what it exists to catch is the two being drawn the wrong way
    // round, and a step that read one side could not see it.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "compared", required: &["theirs", "mine"], refs: &[], strings: &["theirs", "mine"], binds: false },
    // The other answer to a file written underneath: keep what was typed and write it over the file.
    // It takes no args because the control is one control — it stands beside the line and on the
    // comparison screen, and a reader presses whichever of the two is in front of them.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "keep-mine", required: &[], refs: &[], strings: &[], binds: false },

    // ── binning a row, throwing a change away, and the two questions before them ──────────────────
    // Where the file face's own settings rows stand: whether the panel asks before it bins a row, and
    // whether it asks before it throws away what git has not recorded. `about` says which of the two,
    // `bin` or `restore`, because the two rows stand together under the same heading and a step that
    // named neither would be moving whichever one the operator's eye landed on first.
    //
    // **They are two switches and not one.** A row in the bin comes back and a change git was never
    // told about does not, so a reader who silenced the reversible question has said nothing about the
    // other one.
    //
    // **This is what lets either question be walked at all.** Whether it is asked is a habit of the
    // machine the run is on, and the checkbox that turns it off is drawn inside the question it
    // silences — so the settings row is the only thing that puts the question back. A road that can
    // move it can put the machine where it needs it and then walk the question, instead of pressing
    // the bin and covering both endings.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "setting", required: &["position", "about"], refs: &[], strings: &["position", "about"], binds: false },
    // And moving it. `asks` puts the question back, `quiet` takes it away. The positions are named by
    // what each does rather than by the word drawn on the row, since the words are the interface's own
    // and the run's language is whatever the machine is set to.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "set", required: &["position", "about"], refs: &[], strings: &["position", "about"], binds: false },
    // The bin pressed on the file that is open. It takes no args for the reason `save` does: what goes
    // is the file on the screen, and where the machine keeps what it deleted is not a road's to say.
    //
    // **The press is the whole of this step, and the question is the next one.** Where a road put the
    // row in `asks`, the panel puts a question here and this step leaves it standing; `answer` is what
    // decides it. Where the row is in `quiet` there is no question and the row goes on the press. Both
    // are the same press, which is why they are the same op — what differs is whether a road wrote a
    // step after it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "trash", required: &[], refs: &[], strings: &[], binds: false },
    // The item on a row's menu that throws away what the working tree has done to that path
    // (`app/src/files/restore.tsx`). It takes no args because the menu is already standing on the row
    // it is about, the way the items `hand-over` presses are.
    //
    // **It is the one act this face offers that nothing takes back.** A commit, a stash and a branch
    // switch are all still in the reflog afterwards, and a change git was never told about is nowhere
    // once this is answered — which is why the question before it stands by default, and why its
    // switch is not the bin's.
    //
    // **The press is the whole of this step, and the question is the next one**, exactly as the bin's
    // is. In `asks` the panel puts a question here and this step leaves it standing; in `quiet` the
    // change goes on the press.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "restore", required: &[], refs: &[], strings: &[], binds: false },
    // Which of the git items the standing menu draws, read off the menu `menu` opened rather than off
    // the row under it. `item` names one by what it does rather than by the words on it, for the reason
    // `door` and `note` are named that way.
    //
    // `present: false` is the half this exists for. A row of the paths one commit touched is about what
    // was written down, and a record has no working tree to throw away — so the item is not drawn
    // there, and a build that drew it anyway would be offering a press with nothing behind it.
    //
    // **`state` is the third answer the menu can give**: an item the set is not in a state for is
    // drawn and greyed rather than taken away (`git-panel-spec`, 2-8), so "there" and "pressable"
    // are two questions. Left out, the reading is about the item being there and says nothing about
    // the press; `state: off` is the greyed half, and `state: on` the half that says a set holding
    // nothing awkward leaves the item whole.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "offers", required: &["item", "present"], refs: &[], strings: &["item", "state"], binds: false },
    // The question one of those two presses put, answered. `yes` goes ahead and `no` leaves things
    // where they are — and both are a road's to walk, since what a question is for is the second one.
    // `about` says which of the two questions, for the reason the settings rows are named that way.
    //
    // **The checkbox in it is not this op's.** Ticking it would turn that question off for every run
    // walked on this machine afterwards, which is the state these pairs exist to stop being permanent;
    // a road that wants the panel quiet says so with `set`.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "answer", required: &["answer", "about"], refs: &[], strings: &["answer", "about"], binds: false },
    // And taking it back, which on this face means the last press of the bin and nothing else — the
    // press above it is the one thing here that never comes back. What does it is the key the machine
    // already undoes with rather than a control Amenbo drew, so the line says the key — and says where
    // to be standing, because the column beside this one hears the same key as its own.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "undo", required: &[], refs: &[], strings: &[], binds: false },

    // ── picking rows out ──────────────────────────────────────────────────────────────────────────
    // Which rows the next act is about, said by pressing them rather than by naming them on the act
    // itself. What a key or a menu item does to "the files" is the question these roads ask, and a
    // step that named the rows on the act would be asking a different one — whether the face can be
    // told, one row at a time, which ones are meant.
    //
    // Two ops because the gestures are two questions. One row is the machine's own adding key, which
    // is also the way a row leaves a selection; a run of them is Shift, measured from wherever the
    // last press without it landed. Both name their row the way every row-addressed op here does.
    //
    // A screen road alone. What the binary is handed is the paths themselves, so there is nothing on
    // that side to pick out.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "pick", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "pick-to", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },

    // ── the machine's own copy and paste ──────────────────────────────────────────────────────────
    // What `⌘C` and `⌘V` mean on this face is what they mean everywhere else on the machine, so the
    // clipboard they go through is the machine's and not a pocket of Amenbo's. Where a paste lands is
    // worked out from the row the keyboard is on, the way a drop's landing is.
    //
    // Each names its row the way every other row-addressed op here does: a key reaches the row the
    // keyboard is standing on, and which row that is cannot be read off the screen afterwards — so a
    // step that left it unsaid would be handing the operator a choice the road meant to make.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "copy", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "paste", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },

    // ── bringing a file in from the machine ───────────────────────────────────────────────────────
    // A file dragged in from outside and let go over a row, which is the one way anything reaches this
    // folder that does not go through the folder itself. What is under test is the landing rather than
    // the carrying: the drop is caught by the application and not by the face, and what the face
    // decides is which folder was under the pointer when the hand opened.
    //
    // So the row is named the way every other row here is, and it is a folder's — a file's row opens a
    // file and has nothing to put anything in. The section is named beside it for the reason `open` and
    // `menu` name theirs.
    //
    // `brings` is a name rather than a path, and the operator brings the row it stands for. That is the
    // same fact `task attach` runs into on this face and for the same reason: a drop reads the disk the
    // operator is sitting at, and nothing a run lays down is anywhere a hand can reach from there. What
    // it holds is nothing this op reads — it is looked for by its name once it has landed.
    //
    // `as` says which of the two is being dragged, because the operator has to bring the right one and
    // the two prove different things: a file lands as itself, and a folder lands with everything in it,
    // which is a reading only a road that opens it can make.
    //
    // That reading is what `holding` is for, and it is the folder's alone: a road that opened the
    // folder and looked for a name would be looking for a name only the operator knows, having brought
    // the folder themselves. Named here, it is asked for at the hand-over instead — bring one with
    // *this* in it — and the row inside becomes something a shot can answer for.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "drop-in", required: &["as", "brings", "name", "section"], refs: &[], strings: &["as", "brings", "holding", "name", "section"], binds: false },

    // ── naming what is in the folder ──────────────────────────────────────────────────────────────
    // The menu again, over what a file's menu cannot be opened on. A folder's row carries no way out
    // to the machine and offers a name to make instead, and so does the heading at the top of the
    // tree — which is the folder itself, and the only way to make a name at the top level, there
    // being no row up there to point at.
    //
    // The two are one op because they are one menu, and which of them is meant travels as `name`
    // being there or not: a row is named the way every other row here is, and the heading is named by
    // nothing, having no name of its own to be told apart by. `section` is asked for either way, and
    // on the heading it is the whole of the answer — a project answering for several folders draws a
    // heading each.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "menu-on-folder", required: &["section"], refs: &[], strings: &["name", "section"], binds: false },
    // One name made, from the item on that menu through to the name being asked for. It is one op and
    // not two because the press and the typing are one move on this face: the item puts a box where a
    // row would be, and a box nobody typed into is a name nobody asked for — there is nothing in
    // between worth a road's while. `as` says which of the two items, by what it makes rather than by
    // the item's words.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "name", required: &["as", "name"], refs: &[], strings: &["as", "name"], binds: false },
    // And the same box over a name that is already there, from the item that opens it. What is typed
    // is the whole new name and not a change to the old one: the box opens holding what the row is
    // called, and what a step names is what the box is to be left holding — not the letters typed to
    // get there. The two differ, because the box picks out the part before the last dot rather than
    // the whole name, and the driver's line is what says so.
    //
    // **A name changed only in its letters' case is not a rename a road can read.** Every reading on
    // a screen road is folded to one case before the shot and the expectation meet, so a row that was
    // never renamed draws the same answer as one that was. It is the rename most worth walking — a
    // machine that reads two such names as one is the machine that would refuse it — which is why it
    // is said here: a road that named one would go green over a face that had done nothing.
    //
    // `by` says which door the box was opened by — the menu (left out, and the usual one) or the key
    // (`by: key`, where `press` with `f2` opened it a step earlier). Only the words differ: a step
    // that named the menu after a key had opened the box would send an operator hunting for a menu
    // nothing put on the screen.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "rename", required: &["name"], refs: &[], strings: &["name", "by"], binds: false },

    // ── handing a file to the machine ─────────────────────────────────────────────────────────────
    // The three ways out of this face that are not reading the file here, and all three are the
    // machine's own: the application it already opens that kind of file with, one the reader picks
    // for this file alone, and the file manager they keep their folders in. Amenbo chooses none of
    // them and remembers none of them, so the road stops at the hand-over and never follows what came
    // forward — where the file ended up is the machine's answer, not this face's.
    //
    // On a row the menu is a right-click. A folder's row opens one too, but it holds none of the
    // three: what a folder can be handed to is nothing, and what it is offered instead is a name to
    // make or to write over, which `menu-on-folder` above reaches. So this op names a file, the way
    // every other row here is named — by its name, and by the section it is standing in.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "menu", required: &["name", "section"], refs: &[], strings: &["name", "section"], binds: false },
    // The same menu, reached from the file that is open rather than from a row. It is a second door and not a
    // convenience: a file the face refuses to draw offers a way on to something built to open it, and there is no
    // row under the pointer to right-click by then — the column has been replaced by what the file turned out to
    // be. It takes no args for the same reason: one file is open, and it is the one the menu is about.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "menu-on-file", required: &[], refs: &[], strings: &[], binds: false },
    // One item on that menu pressed. `door` names which of the three rather than the words on the
    // item, for the reason `note` and `section` are named that way: the wording is the interface's
    // own, and which language the run's machine is in is not a road's to know.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "hand-over", required: &["door"], refs: &[], strings: &["door"], binds: false },
    // The one item on that menu that goes to something inside Amenbo rather than out to the machine:
    // what is running in the pane the reader is working in. It takes no args because there is nothing
    // to name — what is named is the row the menu was opened on, a folder as readily as a file, and
    // which pane is the face's own answer rather than a road's.
    //
    // It is its own op and not a fourth `door` for the reason the three above are one: those three
    // end off Amenbo's window and stop at the hand-over, and this one ends **on** it, in the pane,
    // where a shot can settle what happened. `workspace in-the-box` is what reads it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "hand-to-pane", required: &[], refs: &[], strings: &[], binds: false },
    // The item that puts the row on the machine's own clipboard — the file itself and its plain path
    // together. It takes no args for the reason the one above it does: what is copied is the row the
    // menu was opened on, a folder as readily as a file.
    //
    // **Nothing here can be read.** A clipboard is off every window a run shoots, so this op ends in
    // the press and says so, and what settles it is the paste after it — into a pane, into the
    // editor an opened file draws, or back into the tree. It is the one step on this menu whose
    // whole meaning is in the step that follows.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "copy-path", required: &[], refs: &[], strings: &[], binds: false },
    // The same hand-over made by hand: the row taken hold of and carried onto a pane, rather than
    // named to the one the reader is already in. It is a separate op from the menu item because the
    // difference is the whole of what it proves — the menu's pane is the face's answer and this one
    // is the reader's, and a road that walked only the menu would leave the gesture untested.
    //
    // `onto` names which pane, by the words a road typed into it, the way `type-line` and
    // `remove-pane` name one. It is what the road is about — a page with one pane cannot tell "where
    // it landed" from "where the reader was" — so unlike those two it is not optional.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "carry-to-pane", required: &["name", "section", "onto"], refs: &[], strings: &["name", "onto", "section"], binds: false },
    // The same gesture ending on a folder of this panel rather than on a pane, which is the one
    // landing where the file itself moves. What a pane is handed is words about a file — a path, put
    // in the line the person types into — and what a folder is handed is the file, so a road that
    // walked one has said nothing about the other.
    //
    // `into` is the folder it is let go over, named the way every row here is named. `how` is what
    // the keys asked for: left out is the plain carry, which moves — both ends are folders the
    // project is bound to, so nothing is taken out of a place Amenbo does not answer for — and
    // `how: copy` is the platform's own key for a copy, held as the row is let go. Which key that is
    // stays the driver's to say: it is the reader's own machine's, and a road that named one would
    // be wrong on the other two.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "carry-to-folder", required: &["name", "section", "into"], refs: &[], strings: &["how", "into", "name", "section"], binds: false },
    // The same gesture inside the half that is git's: a row taken hold of in one of its two lists
    // and let go on the other, which stages it or takes it back out.
    //
    // It is not `carry-to-folder` with another kind of landing. That one moves a file on the
    // filesystem and this one moves nothing at all — what it changes is what git has been told —
    // and the two would be one op whose meaning a road could not read off the step.
    //
    // `into` is the list it is let go on, said the way `section` says the one it came from. **What
    // goes is the set where the row is in one**, which is the rule every act on these rows is read
    // by, so a road that picked rows out first is carrying all of them with this one step.
    //
    // **A conflict is carried nowhere.** Staging one is the reader saying the merge is settled
    // there, and a press that travelled across a panel is no way to say it.
    OpSpec { kind: Kind::Action, domain: Domain::Files, op: "carry-to-list", required: &["name", "section", "into"], refs: &[], strings: &["into", "name", "section"], binds: false },
    // And what the press left. No shot settles it, and that is the point rather than a gap: what a
    // hand-over ends in is off Amenbo's own window — an application that came forward, or an
    // operating system's chooser drawn by the system — and the run shoots the window under test. The
    // eye that closes it is the one that was standing at the screen when the item was pressed.
    OpSpec { kind: Kind::Assert, domain: Domain::Files, op: "handed-over", required: &["door"], refs: &[], strings: &["door"], binds: false },

    // ---- the Viewer: the phone that reads this store, and the server it reads from ----
    // Standing the server up. **A road cannot walk it through**: it builds in a Cloudflare account
    // somebody owns, and a gate that asked for one would hold a release on whose account it was and
    // what building in it cost. So what is walked is the refusal — the press made with nothing
    // pasted in, which is the ordinary way to arrive at this form and get nowhere. The token itself
    // is never an argument anywhere, this op included: it is read from where the person is.
    OpSpec { kind: Kind::Action, domain: Domain::Viewer, op: "stand-up", required: &[], refs: &[], strings: &["account"], binds: false },
    // This device's switch. **The screen's alone**: the terminal has no word for it — `viewer` opens
    // with setup, the pairing and the carrying, and none of those is the switch — so the CLI driver
    // meets this as an unmapped op rather than as a road it is short of.
    OpSpec { kind: Kind::Action, domain: Domain::Viewer, op: "carry", required: &["on"], refs: &[], strings: &[], binds: false },
    // Asserts. Whether a server stands at all, which is the one fact every other road here turns on.
    // The terminal answers it by refusing: a device nobody has run setup on is told which command
    // makes one, and that refusal *is* the answer rather than a failure to report.
    OpSpec { kind: Kind::Assert, domain: Domain::Viewer, op: "served", required: &["yes"], refs: &[], strings: &[], binds: false },
    // Where the phone's half is got. It needs no server and no account, so it is the one road here
    // that answers in full on a device nobody has touched — which is also the device most likely to
    // be asking.
    OpSpec { kind: Kind::Assert, domain: Domain::Viewer, op: "app-offered", required: &[], refs: &[], strings: &[], binds: false },
    // The switch read back. The screen's alone, for the reason `carry` is.
    OpSpec { kind: Kind::Assert, domain: Domain::Viewer, op: "carrying", required: &["on"], refs: &[], strings: &[], binds: false },
    // **The key goes to a camera and nowhere else.** What that means differs by face and the road
    // says the same thing of both: at the terminal a read code is refused into a pipe and refused
    // into `--json`, before anything is issued; on the screen the three fields setup leaves behind
    // are drawn nowhere at all.
    OpSpec { kind: Kind::Assert, domain: Domain::Viewer, op: "key-stays-on-screen", required: &[], refs: &[], strings: &[], binds: false },

    // ---- automation: the picture agents are walked along, and a run of it ----------------------
    // **Building one is a road's premise more often than its subject.** Every road about a run needs a
    // definition to start, and a definition is three layers of rows that only mean anything together
    //: the automation places library actions, an action holds steps, and a step is one
    // terminal. So the verbs are here whole, and a road uses as many of them as its own goal needs.
    //
    // **Two pictures, one set of verbs.** An automation's picture has placements on it; an action's
    // has steps. A way out, an edge and a wire are drawn on either, so the verbs that draw them take
    // `in_action` to say which — left out, it is the automation's, the way the command reads it.
    //
    // The automation itself. `notes` is its one free-text field — what every step is told before its
    // own prompt is Amenbo's own, the same on every automation, so no road writes it. **On the screen
    // it is made from a name alone**, off the automations tab, and the press lands on its build
    // screen; the notes are the build screen's to write, so a screen road names none here.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "create", required: &["name"], refs: &["project"], strings: &["name", "notes", "failures_to"], binds: true },
    // The three fields the definition itself holds, written after it is built: its name, its notes,
    // and whether it is kept out of a reader's way. Archiving takes nothing away and stops nothing
    // already running, which is why it is one of the three rather than a verb of its own — and why
    // `archived` is a yes or a no rather than words, so it is not among the strings. `failure_dim`
    // (`<axis>=<value>`) is the classification a failed round's task is filed with: a project that
    // requires an axis refuses the save and the start until it carries a value on it. Only the
    // terminal road writes it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "update", required: &["target"], refs: &["target"], strings: &["name", "notes", "failure_dim"], binds: false },
    // Deleting one, with every placement, edge and wire built onto it. **Core refuses it while a run
    // stands behind the definition**, naming how many, because a run is filed under what it was
    // launched from — so a road that deletes one either never started it or reads that refusal. The
    // actions it placed stay in the library.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "remove", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // **The library.** An action is born empty — no prompt, no agent — and what it holds is written
    // with `step-add`. `project` is the shelf it lands on; left out, it is the project the run
    // stands in.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-add", required: &["name"], refs: &["project"], strings: &["name"], binds: true },
    // Its name, and `note` — what it is for, drawn where it is built and on the library's row, and
    // never carried into a launch. The screen writes both on the action's own build screen, each as
    // the caret leaves its box.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-update", required: &["target"], refs: &["target"], strings: &["name", "note"], binds: false },
    // Moving an action to the other library: `reach: device` into the one every project reaches,
    // `reach: project` into `project`'s, or the project the run stands in where the road names none.
    // Into the device's it always goes; into a project it goes only while no automation of any other
    // project places it, and otherwise it is refused (`invalid`) with each of those automations
    // named — which `scope-refusal-names` reads. **Nothing is copied**, so a road that moves one and
    // reads the library finds the same row wearing the other reach. On a screen the press is on the
    // row of the "actions" tab, whatever project the pulldown has picked.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-scope", required: &["target", "reach"], refs: &["target", "project"], strings: &["reach"], binds: false },
    // A step inside an action (`target`): its own prompt, or the program a script step starts (below).
    // Who carries a prompt out is not the step's — it is chosen where the action is placed (`agent-set`).
    //
    // What a step is handed besides its prompt is on unless somebody turns it off: the task the run
    // is on, part by part (`task_notes`, `task_decisions` and `task_comments` — its notes, the
    // decisions linked to it and its comments), and the run's story so far (`history`). A road writes
    // `false` for the one it means to leave out, and names none for the step every other road builds.
    //
    // **A script step** runs a program instead of a prompt, so it names `program_at` in place of
    // `prompt` — one of the two, never both and never neither. The program is a file an earlier `repo`
    // step wrote into the run's own folder (`copy-fixture` with `executable: true`), named by its path
    // there, and the driver hands the command the full path the step needs. `args` are its arguments,
    // each a string handed on as it is, and `timeout_minutes` how long it may run.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "step-add", required: &["target", "name"], refs: &["target"], strings: &["name", "prompt", "work_dir_ref", "program_at"], binds: true },
    // Turning any of those four back on or off on a step already there (`target`), the rest of it
    // left alone — or whether it may stop and wait for a person (`interactive`), which is what turns a
    // run's pane to its terminal while it runs. A road names at least one of them, since a rewrite
    // naming none writes nothing.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "step-update", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The step a placement of this action opens first. An action with none is one the launch check
    // names, the way it names an automation with no entry.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-entry", required: &["target", "step"], refs: &["target", "step"], strings: &[], binds: false },
    // **The picture.** An action placed on an automation (`target`). What stands on an automation's
    // picture is a placement of an action, never a prompt of its own, and it binds the placement —
    // the id a setting is answered on and an edge leaves from.
    //
    // What is placed is `action`, a library action bound earlier, or `builtin`, the key of one of
    // Amenbo's built-ins (`take_task`, …) — one of the two, never both. A built-in is defined in the
    // code and not in the store, so it is named by its key rather than by a binding. Its ways out
    // carry the names the code gives them, and an edge off one is written with that name.
    //
    // `axis` is the axis the built-in that splits by one (`split_by_dim`) splits by, named as the
    // project names it. There is one of that built-in per axis, and its ways out are the axis's values,
    // so an edge off one is written with a value's name.
    //
    // `starts: true` makes the placement where the round of the role the automation was born with
    // starts. An automation has no start of its own, so a road that starts a run names
    // one placement this way.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "place-add", required: &["target"], refs: &["target", "action"], strings: &["builtin", "axis"], binds: true },
    // Who carries one step (`step`) out at one placement (`target`), and the model where one is named.
    // A step a run could open with nobody chosen is refused at launch, so a premise
    // that stands up a definition to be run chooses for every step of every placement. `agent` is the
    // launch catalog's id (`claude-code`), not the command it runs — the launch check judges the
    // choice against the ids, and a road writing the command would be told the agent is not installed
    // on a machine that has it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "agent-set", required: &["target", "step", "agent"], refs: &["target", "step"], strings: &["agent", "model"], binds: false },
    // A way out, beyond the two each is born with — the done one (`DONE_EXIT`) and the error one. **Both a step
    // and an action declare their own**: a step's are where a line inside the action leaves from, and
    // an action's are what its placements leave by — and a step's way out reaches the action's only
    // along an edge that says so (`edge-add`'s `exit_to`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "exit-add", required: &["name"], refs: &["step", "action"], strings: &["name"], binds: true },
    // What a way out hands on, or what is taken in. Which of the two it is falls out of what it hangs
    // off, the way the command reads it: `target` is the way out, and `step` / `action` the side that
    // takes it in — the same pair `exit-add` is declared on, for the same reason. With `exit` beside
    // them it is that one's way out by name instead, which is how a road reaches the one every step
    // and action is born with: `exit-add` never bound it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "port-add", required: &["name", "kind"], refs: &["target", "step", "action"], strings: &["name", "kind", "exit"], binds: true },
    // A setting, which **only an action declares** — and every placement of it answers on a row of its
    // own. The two are apart because the declaring and the answering are, so a road standing up "a
    // required setting nobody has answered" needs the first without the second.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "cfg-add", required: &["action", "name", "kind"], refs: &["action"], strings: &["name", "kind", "options"], binds: true },
    // The answer, written on a placement (`target`) in the shape the setting's kind takes. **A task
    // filter is never one string here**: it is the parts that name it (`assignee`, `status`, `ready`,
    // …), each a list of what is any-of on that part, which is the same reading `--filter`'s
    // expression gives and the same shape the screen's rows take. `clear` leaves it unanswered, which
    // is a state of its own and not an empty answer. `sort` is the order a task filter takes its tasks
    // in — a key `task list --sort` takes — and rides beside the parts, never alone.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "cfg-set", required: &["target", "name"], refs: &["target"], strings: &["name", "folder", "choice", "text", "sort"], binds: false },
    // What happens after a way out is taken. The way out is named as the box and the name it carries,
    // because that pair is what the edge hangs on — the done one is the box with no `exit`, and `*`
    // is the error one. The box is a placement, or with `in_action` a step.
    //
    // Where it goes is one of four: on to another box (`to`), the run closed (the default), the run
    // stopped for a person (`halt`), or — inside an action only — out by one of the action's own ways
    // out (`exit_to`, where `""` is its done one). That last is what carries a step's way out up to
    // the automation's picture: without it, nothing a step does reaches the placement around it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "edge-add", required: &["target"], refs: &["target", "to"], strings: &["exit", "exit_to"], binds: true },
    // What is handed from one box to the next, port to port. **Inside an action the action itself is
    // one end of it**, where a road leaves that end out: no `target` is the action handing a step one of
    // its own inputs, and no `to` is a step filling what one of the action's ways out hands on. Which
    // of the action's ways out that is, is the one the step's way out is carried to (`edge-add`'s
    // `exit_to`), so that edge is drawn first. On an automation's picture both ends are placements,
    // and both are named.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "wire-add", required: &["from_port", "to_port"], refs: &["target", "to"], strings: &["exit", "from_port", "to_port"], binds: true },
    //
    // Saving it as its next version (`automation save`), which is what a start reads: one never saved
    // is refused at the start (`conflict` at a terminal), and on screen its start press is held shut
    // with `never_saved` listed under the head. The save asks the launch check, and is refused
    // (`not_ready_automation`) while anything is unmet — bar the agents and models this machine has,
    // which only a start and a run picking up the newer version ask. On screen it is the build
    // screen's Save.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "save", required: &[], refs: &["target"], strings: &[], binds: false },
    // The same for a library action (`automation action-save`): what is inside it saved as its next
    // version. A placement stands on the version that was newest when it was put down, and stays on it
    // through every later save of the action until `place-version` moves it (`target`, the placement,
    // onto `version`, a number the action has saved) — a move written on the automation's draft, which
    // a start reads only once the automation is saved again.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-save", required: &[], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "place-version", required: &["target", "version"], refs: &["target"], strings: &[], binds: false },
    //
    // Running one. `start` binds the run every other verb here names.
    //
    // A start hands the run nothing: work reaches it as a task filed under one of its
    // roles (`task create`, `task update` with `role_of`), its files attached to that task.
    //
    // `waits: true` is a start with no task there to take, on an automation whose entry waits for
    // one: the launch opens and no run does — the first run comes once a task turns up. Such a start
    // binds nothing (there is no run to bind), and its launch's pane is read with `launch-pane`.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "start", required: &[], refs: &["target"], strings: &[], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "pause", required: &[], refs: &["target"], strings: &[], binds: false },
    // A run paused at the end of an action goes on from the saved version it points at. One paused
    // before its next task moves to the automation's newest saved version and starts at that version's
    // entry — checked first as a launch is, and refused (`not_ready_automation`) with the run left
    // paused when the check finds anything unmet.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "resume", required: &[], refs: &["target"], strings: &[], binds: false },
    // The other pause: the run stops before it takes its next task, not at the end of the action
    // under way. A terminal asks it of one run, `target`; a run whose round takes no task is asked all
    // the same, and pauses where it comes back to where its round starts. A terminal's alone: on a
    // screen the workspace's header has no such pause, and a run is paused after its task from its row (`press-run`, `press: pause-before-next-task`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "pause-before-next-task", required: &[], refs: &["target"], strings: &[], binds: false },
    // `stop` is the force-cancel: the run ends `canceled` where it stands, whatever it is in the middle
    // of. `cancel` ends a paused run only — nothing is under way in one — and a run still going is
    // refused (`invalid_value`) with the two ways on: pause it first, or force-cancel it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "stop", required: &[], refs: &["target"], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "cancel", required: &[], refs: &["target"], strings: &[], binds: false },
    //
    // **One role of a launch, changed for that launch alone.** `target` is a run of the launch, and
    // `role` the role's name — the one its desk carries on the pane, which for the role an automation
    // is born with is the automation's name with core's suffix for it (`born_role`), not the bare
    // automation name. The definition is left as it is: once the launch ends, the next one copies it
    // again.
    //
    // How many are in the role for this launch (`headcount`), 1 to 10. Raised, the new seats are free
    // at once and a task waiting is taken into one; lowered, no task under way is cut off, and the
    // seats past the headcount go as their runs finish a task. None and past ten are refused
    // (`invalid`) at the terminal; the screen's stepper stops its presses at 1 and 10 and refuses a
    // typed 0 or 11 in its box, so a screen road names neither. On the screen it is the stepper in the
    // menu the desk's "⋯" opens.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "launch-headcount-set", required: &["role", "headcount"], refs: &["target"], strings: &["role"], binds: false },
    // Back to the definition's headcount — the button the menu carries only while the two differ.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "launch-headcount-reset", required: &["role"], refs: &["target"], strings: &["role"], binds: false },
    // **Stopping the role once its task is done**, and taking it up again. Each run of the role
    // finishes the task it is on and takes no new one; the headcount stays as it was, and taken up
    // again the role fills its seats back up to it. This is the role's, apart from the header's pause
    // after the current task, which is the whole launch's — and while the launch is paused as a whole
    // both are refused (`invalid`): on the screen the menu's item is shut, saying why. No terminal
    // pauses a launch as a whole, so that refusal is a screen road's alone.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "launch-role-hold", required: &["role"], refs: &["target"], strings: &["role"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "launch-role-release", required: &["role"], refs: &["target"], strings: &["role"], binds: false },
    // What the launch holds for that role, read beside its definition: `headcount` (this launch's),
    // `defined` (what the next launch starts with), `under_way` (its runs running or paused), `to_let_go`
    // (the seats still to go after the headcount was lowered) and `held` (stopped once its task is
    // done). The terminal reads them off `launch-show`; the screen off the role's desk — the count of
    // seats working out of the headcount, the default headcount said in the desk's "⋯" menu, the note
    // counting the seats still to go, and the tag saying the role stops after the task — drawn where the
    // role is held on its own, not for the whole launch's pause. A road names what it is sure of and
    // leaves the rest out.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "launch-role", required: &["role"], refs: &["target"], strings: &["role"], binds: false },
    //
    // Asserts. What a run is doing, read the way a person reads it back — from the run itself.
    // `stopped_reason` is asked only of a run that is stopped, and a road that names it is saying
    // which kind of stop this was.
    // `handed` is the text the run was handed as it started, read back off the run.
    // `pause_requested` and `pause_before_next_task` are the two pauses asked for and not yet settled
    // — at the end of the action, and before the next task.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "run", required: &["status"], refs: &["target"], strings: &["status", "stopped_reason", "handed"], binds: false },
    // The runs one automation has behind it, or the ones that worked one task — the two doors a run
    // is reached by, and the whole of what a listing of runs is (there is no listing of every run).
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "runs-listed", required: &[], refs: &["target", "automation", "task"], strings: &[], binds: false },
    //
    // **A test run** (`automation test-run`): the automation walked role by role, each from where it
    // starts, to its end with no agent started,
    // no built-in carried out and nothing kept. It takes what `start` takes bar the file,
    // and binds nothing — a test run leaves no run behind to name. What it answered is kept on the
    // driver for `test-run-walked`, since afterwards the store holds nothing of it to read back.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "test-run", required: &[], refs: &["target"], strings: &["title", "notes", "dim"], binds: false },
    // What the test run just before this one walked. `walked` is **every** step it opened, in order,
    // each as `[name, way out]` — the way out being the one it was taken to leave by, which is what says
    // a picture that goes round was walked once round and then out. `status` is how it ended, spelled
    // as a run's is. `runs` and `tasks` are counted afterwards off the store: how many runs the
    // automation has behind it and how many tasks the project holds, which is where anything a test run
    // wrongly kept would be found.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "test-run-walked", required: &["walked", "status"], refs: &["target"], strings: &["status"], binds: false },
    //
    // **The same test run, stepped through on the build screen** — the screen's road alone. The press
    // is `test-run` above, on the build screen's head: it asks what a launch asks, in the launch's own
    // dialog bar the file, and opens a pane beside the picture whose head says no agent is running.
    // The walk comes back whole, and the pane stands on one step of it at a time.
    //
    // Moving along it, by the pane's next (`press: next`) or the one before (`press: prev`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "test-move", required: &["press"], refs: &[], strings: &["press"], binds: false },
    // The step the pane stands on: which of how many (`step` of `total`, counted from 1), the step's
    // name — a road's word (`name`), or a built-in's key (`builtin`) — the way out it was taken to leave
    // by (`exit`, as `pick-box` names one; left out, the done one), the prompt an agent would be started
    // on (`prompt`), and the box the picture marks for it — a built-in's own, or for a step inside an
    // action the box that action stands on, which `box` names.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "test-pane", required: &["step", "total"], refs: &[], strings: &["name", "builtin", "exit", "prompt", "box"], binds: false },
    // Past the last step, the pane says how the walk ended: `completed` when it came out at an end,
    // `looped` when a step was reached again with no way out left to try, `too_long` when it opened
    // too many steps to go on.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "test-pane-ended", required: &["ended"], refs: &[], strings: &["ended"], binds: false },
    // Whether a row on the tab the automations screen stands on (`screen`) names the automation
    // (`target`). A test run keeps no run, so on the running tab and the history tab alike the answer
    // after one is no — which is how the screen proves what `test-run-walked` counts as `runs`.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "rows-name", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // ---- reading a definition back --------------------------------------------------------------
    // **The two listings are read on both faces**, which is why they stand here rather than under the
    // screen's heading below: the automations tab draws a row per definition and the actions tab one
    // per library action, and `automation list` / `automation action-list` print the same two rows.
    // A road asking either face whether a row is there is asking the one question.
    //
    // A definition on the list, and what the row says about it. `placements` is asked for where the
    // count is the point — a row says "what is this" and "is it built yet", and the second is that
    // number. `name` is the first of those two, and it is asked for by a road that has just renamed
    // one: the terminal has no binding to read a new name off, so the road says what it wrote.
    // `archived` is the mark the row carries, which is the whole of what archiving is to look at —
    // the row stays where it was and wears it.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "listed", required: &[], refs: &["target"], strings: &["name"], binds: false },
    // A library action's row. `used_by` is counted in automations and not in placements — what the
    // number is read for is how far a rewrite of what it holds carries — `steps` is how many it holds
    // (the terminal's alone: the tab's row draws no such count), and `reach` says which of the two
    // libraries the row is from. `note` is the line the row draws under the name: the first line of
    // what the action is for that is not blank, and `""` where it has none.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "action-listed", required: &[], refs: &["target"], strings: &["reach", "note"], binds: false },
    // What a refused move into a project says: `reach` and `project` are the move's, as on
    // `action-scope`, and `names` is an automation of another project that
    // places the action, and the refusal has to name it — the reader is told which placement stands in
    // the way rather than only that one does. The terminal asks the move again and reads the error it
    // is turned away with (nothing is written either time); a screen reads the sentence the refused
    // press left under the row.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "scope-refusal-names", required: &["target", "reach", "names"], refs: &["target", "project", "names"], strings: &["reach"], binds: false },
    //
    // **And a whole definition, read back as text — the terminal's alone.** It is read in two layers,
    // the way it is built: `automation show` prints the placements on an automation with what each
    // runs under, and `automation action-show` the steps inside one action. No screen puts either in
    // one place — the build screens draw a picture and open one box at a time in the panel beside it.
    // So the four below are `steps_cli`'s and the picture ops under the next heading are the screen's,
    // and neither is a gap in the other.
    //
    // One placement on an automation (`target`), named by the action standing on it — the name a
    // reader sees on its box. `exits`, `inputs` and `settings` are **the whole of what it runs
    // under**, not a sample of it: the first two in the order the action declares them, the third as
    // a name → answer mapping, where a road writes `~` for one this placement has not answered. A way
    // out is named the way `edge-add` names one — `""` is the done one, `*` the error one.
    // `version` is the saved version of the action it stands on, `latest` the newest the action has,
    // and `steps` the names of every step of the version it stands on, in display order. With `saved`
    // it is read off the automation's newest saved version (`automation show --saved`) — the definition
    // a start copies down — rather than off the draft.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "placement-read", required: &["name"], refs: &["target"], strings: &["name"], binds: false },
    // One step inside an action (`target`), named the way the action names it: the prompt it runs on,
    // and the ways out and the inputs it declares, read whole for the reason a placement's are.
    // `task_notes`, `task_decisions`, `task_comments` and `history` read whether it is handed each
    // part of the task the run is on and the run's story so far, the four `step-add` writes.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "step-read", required: &["name"], refs: &["target"], strings: &["name", "prompt"], binds: false },
    // Where leaving by one way out takes the run: on to a box (`to`), out by one of the action's own
    // ways out (`exit_to`, inside an action only), or to the end of the run (`ends`). The pair the edge
    // hangs on is `from` and `exit`, which is the pair `edge-add` writes it under, and both name boxes
    // by name rather than by binding — what the terminal prints back is a definition, and a road
    // reading one knows the names it wrote. `target` is an automation, or with `in_action` an action.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "edge-read", required: &["from"], refs: &["target"], strings: &["from", "exit", "to", "exit_to", "ends"], binds: false },
    // ---- automation on screen -------------------------------------------------------------------
    // **What these asserts read is the picture**, so they are here rather than beside the verbs
    // above: the boxes, the lines between them and the marks a build screen draws are the screen's
    // own, and no terminal has them.
    //
    // **There are two build screens, and one picture drawn on each**. On an
    // automation's the boxes are its placements, each named by the action standing on it; on an
    // action's they are the steps inside it. The picture, the panel beside it and the dialog that puts
    // a box in are the same three on both, so the ops below are named for the box and the panel and
    // read on whichever screen the road opened — `open` for the one, `action-open` for the other.
    //
    // Which of the automations screen's four tabs the reader is standing on. The screen is one place
    // and the tabs are what is on it, so a road says which rather than naming three screens.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "screen", required: &["tab"], refs: &[], strings: &["tab"], binds: false },
    // Opening one: the row is the press, and what it opens is the build screen rather than a pane
    // beside the list.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "open", required: &[], refs: &["target"], strings: &[], binds: false },
    // Opening a library action into its own build screen, and rewriting the prompt of one step inside
    // it. The rewrite reaches every automation placing the action, which is what the road that walks
    // this is about.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-open", required: &[], refs: &["target"], strings: &[], binds: false },
    // Making a library action from the actions tab. It asks for a name and which library it lands in
    // (`reach`: `project`, the one offered first, or `device`), and no prompt — an action is born
    // empty — and the press lands on the action build screen of what it made. It binds the action,
    // so a later step can read its row by it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-make", required: &["name"], refs: &[], strings: &["name", "reach"], binds: true },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-rewrite", required: &["step", "prompt"], refs: &[], strings: &["step", "prompt"], binds: false },
    //
    // The picture. One box, and the mark it may wear: `unfed` is the outline it takes on while a
    // required input has nothing reaching it. It is colour, so a road naming it is asking an eye. A
    // role's picture marks no box as its start, so there is no mark for that.
    //
    // **A box is a fixed size and the name in it is cut at two lines**, so a road gives its actions
    // and steps names short enough to stand whole — what is read here is the shot, and a cut name is
    // not on it.
    //
    // **A built-in's box is named by its key** (`builtin`), in place of `name`. Its name is Amenbo's
    // and drawn in the machine's language, so a road that quoted it would pass in one language only;
    // the driver says what the built-in is, and the box is an eye's.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "pictured", required: &[], refs: &[], strings: &["name", "builtin"], binds: false },
    // A line leaving one box, and what is written along it: the way out's own name, and where it
    // goes — on to a box (`to`, or `to_builtin` for a built-in's by its key), or to the end of the task
    // or the run (`ends`). `present: false` is nothing decided for that way out, and names neither: no
    // line goes anywhere, and what is drawn in its place is the dashed stub ending in the press that
    // puts the next box on. The box it leaves is `from`, or `from_builtin` for a
    // built-in's by its key — and its way out is then the word the store keeps it under.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "line-pictured", required: &[], refs: &[], strings: &["from", "from_builtin", "exit", "to", "to_builtin", "ends", "exit_to"], binds: false },
    // The dashed outline around the boxes one task is worked by, named by the box that takes it.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "lap-pictured", required: &["head"], refs: &[], strings: &["head"], binds: false },
    // Pressing a box, which is what puts what it holds in the panel beside the picture. A built-in's
    // box is named by its key (`builtin`), for `pictured`'s reason.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "pick-box", required: &[], refs: &[], strings: &["name", "builtin"], binds: false },
    // The `+` on an automation's picture, and the library it opens in the panel. The box is put in
    // **in front of** the line named: `after` is the box the line leaves and `exit` the way out it
    // leaves by, which is the pair a line hangs on. A line leaving a built-in's box names that box by
    // its key (`after_builtin`) and the way out by the word the store keeps it under.
    //
    // **A way out nothing has been decided for has no line to press a `+` on**. It is
    // drawn dashed, ending in a press of its own that is always shown — "+ place the next action" —
    // and `undecided: true` presses that one instead. The box goes in after the way out and goes on
    // to nothing, its own ways out as undecided as the one it was put on.
    //
    // What goes in is a placement: an action picked off the library (`action`), or one made on the
    // spot (`name`, and `reach` for which library keeps it — this project's where none is named).
    // One made on the spot is asked nothing else: it is born empty, its steps built on its own
    // screen, so a road that names a prompt, ways out or inputs here is refused. The name is
    // searched for first, and made off the press the search leaves when nothing is found. What it
    // lands on is its build screen over the automation's, **still being made**, and
    // the step ends there: only one of the two presses at its foot closes it (`action-finish-creating`,
    // `action-abandon`), and a road says which. Finishing is its first save, which an action with no
    // step is refused, so a road finishing it puts a step in first (`add-step`).
    //
    // Or one of Amenbo's built-ins (`builtin`), picked under the library's own head for them. It is
    // named by its key, the one word of it that is the same in every language: what its row draws is
    // Amenbo's own, in the machine's language, so the driver says what the built-in is and the
    // operator finds it by that.
    //
    // One made on the spot is bound, so a later step can read its row in the library by it — there,
    // or gone once it is given up.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "insert-box", required: &[], refs: &["action"], strings: &["after", "after_builtin", "exit", "name", "reach", "builtin"], binds: true },
    // The `＋` on a way out's card, and the row it opens inside that card.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "add-output", required: &["name", "kind"], refs: &[], strings: &["exit", "name", "kind"], binds: false },
    //
    // **The action build screen's own two.** Inside an action a picture has no line until two boxes
    // are joined, so `insert-box` has nothing to press on it: the first step, and every one after it
    // that is not put in on a line, comes from the press above the picture — `＋ First step` on an
    // empty action and `＋ Step` once one is there, the same dialog either way. It asks a name and a
    // prompt alone; what else the step declares is written on the panel afterwards (`declare`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "add-step", required: &["name", "prompt"], refs: &[], strings: &["name", "prompt"], binds: false },
    // Deleting the step the panel is showing. It takes what the step declared and every line naming
    // it, so the machine's own question stands between the press and the write, and the road answers
    // it with the answer that goes ahead.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "remove-step", required: &[], refs: &[], strings: &[], binds: false },
    // What leaving by one way out leads to, said on that way out's row of the panel rather than drawn
    // in the picture. `to` is a box to go on to, `ends` the end of the task or the run, and a step
    // naming neither takes what was said away — "nothing said yet", which is a state of its own.
    // `max_times` is the limit a way out going on to a box carries, and `~` empties it. On a built-in's
    // panel, `builtin` is its key and `exit` the word the store keeps that way out under.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "set-next", required: &[], refs: &[], strings: &["exit", "builtin", "to", "ends", "exit_to"], binds: false },
    // The action's own three places on its build screen, opened in the panel: the row for the action
    // itself, the input frame over the picture, the output frame under it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "open-part", required: &["part"], refs: &[], strings: &["part"], binds: false },
    // What fills one output a way out of the action hands on — a step's output, picked in the output
    // panel from the steps that leave by that way out.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "fill-output", required: &["output", "from"], refs: &[], strings: &["exit", "output", "from"], binds: false },
    //
    // **A role that starts nowhere is given its start by the press beside the picture.** Every
    // automation is born with one role and no start, and the built-in that takes a task is the only
    // start a role has — so the press puts that one on, makes it the picked role's start, and takes
    // nothing to choose. Every later box goes in on a line (`insert-box`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "start-role", required: &[], refs: &[], strings: &[], binds: false },
    // Taking the pressed placement off. It takes the settings answered on it and every line naming
    // it, and leaves the action in the library — so the machine's own question stands between the
    // press and the write, the way it does for deleting a step.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "remove-placement", required: &[], refs: &[], strings: &[], binds: false },
    // The press on the pressed placement's panel that opens the action standing on it, over the
    // automation (`action-over`). A library action opens into its build screen, and a built-in into
    // the screen that reads its definition.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "open-placed", required: &[], refs: &[], strings: &[], binds: false },
    //
    // **An action opened over its automation**. Reached from the automation's picture,
    // an action's build screen stands over it rather than in its place: the tabs, the sidebar and
    // "＜" "＞" are behind the backdrop, and neither a press outside nor Escape closes it.
    // `action-over` reads that screen for the action named (`name`). `draft` is the mark saying it is
    // still being made — with the pair at its foot that closes it, and neither the back nor "open full
    // screen" — or, `false`, the back named after the automation and "open full screen" beside it.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "action-over", required: &["name"], refs: &[], strings: &["name"], binds: false },
    // The two ways out of one still being made, the pair the CLI names alike. Finishing
    // saves it for the first time and lands on the automation — and an action with no step to start
    // at, or one whose steps leave a way out or an input open, is refused that save and stays in front,
    // still being made. Giving it up asks once — naming it and
    // saying the placement it stands on goes with it — and the road answers with the answer that goes
    // ahead; the action and its placement are taken away, and the automation is what is left.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-finish-creating", required: &[], refs: &[], strings: &[], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-abandon", required: &[], refs: &[], strings: &[], binds: false },
    //
    // **A built-in, read and never built.** The actions tab lists the built-ins after
    // the library's rows, and a press on one opens the screen that reads its definition in place of
    // the list. A built-in is named by its key (`builtin`), for `insert-box`'s reason.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "builtin-open", required: &["builtin"], refs: &[], strings: &["builtin"], binds: false },
    // That screen, read: the built-in's name over it, the line saying it is Amenbo's own and not
    // changed, and nothing to press but the way back. `settings` and `exits` are what its rows list,
    // each by the word the store keeps it under — the word a terminal road draws an edge off it with —
    // and `used_by` the automations placing it, the number a placement has just moved.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "builtin-read", required: &["builtin"], refs: &[], strings: &["builtin"], binds: false },
    //
    // The panel beside the picture — what the pressed box holds. `field` is the row it is read on or
    // written in, named the way the panel names it rather than by the column underneath: a road reads
    // a screen.
    //
    // **A row that is a box to tick takes `on`, not `value`**: whether it is ticked is a yes or a no,
    // and no words stand in it to be read. `panel-set` names one of the two and never both;
    // `panel-shows` names at most one, and naming neither asks only that the row is drawn.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "panel-shows", required: &["field"], refs: &[], strings: &["field", "value"], binds: false },
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "panel-set", required: &["field"], refs: &[], strings: &["field", "value"], binds: false },
    // **Who carries a step out, read off the table under an automation's picture** — not off a panel.
    // A step's own panel inside an action has no row for it: the agent and the model are chosen where
    // the action is placed, and what a step falls back to when nobody chose there — the
    // role's default, then Amenbo's — is drawn nowhere but this table. `step` is the row, by the
    // step's name; `field` the column, `agent` or `model`; `value` what the cell reads. `marked` is
    // the ● saying the step chose that value itself, and `false` reads a cell drawn muted with no ●,
    // a value the step fell back to.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "carrier-shows", required: &["step", "field"], refs: &[], strings: &["step", "field", "value"], binds: false },
    // One value pressed on one row of a task filter. The rows are axes and the values are what is on
    // them, which is the whole of how that setting is answered — there is no filter expression to
    // write, and no road here may write one. A setting is answered on a placement, so this is the
    // automation's panel's.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "answer-filter", required: &["setting", "row", "value"], refs: &[], strings: &["setting", "row", "value"], binds: false },
    // The order the same filter takes its tasks in, off the pulldown in the sentence under its rows.
    // `value` is the key `cfg-set`'s `sort` writes — `priority`, `due` or `created`, the three the
    // pulldown offers — so a road answering on the screen and one answering in a terminal name it alike.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "answer-sort", required: &["setting", "value"], refs: &[], strings: &["setting", "value"], binds: false },
    // One of the lines a `choice` setting offers, taken off the pulldown under it. What that
    // pulldown holds is what somebody wrote out under the row (`redeclare`'s `choices`) and nothing
    // else, so a road naming a line by its words is reading that writing back — which is the only
    // reading the panel gives of it, there being no control that shows the list as a list.
    //
    // A built-in's setting is Amenbo's writing, not the road's, and drawn in the machine's language:
    // `builtin` names whose it is by its key, and `setting` and `value` are then the words the store
    // keeps them under.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "answer-choice", required: &["setting", "value"], refs: &[], strings: &["setting", "value", "builtin"], binds: false },
    // The words a `text` setting is answered with — or the digits of a `number` one — typed into the
    // box under it. It is written when the box is left, the way the panel writes one. `builtin` names a built-in's setting as for
    // `answer-choice`, and `setting` is then the word the store keeps it under.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "answer-text", required: &["setting", "value"], refs: &[], strings: &["setting", "value", "builtin"], binds: false },
    // A `folder` setting answered from the machine's folder picker, opened by the control beside the
    // setting. It reaches past the folders the project is bound to, which is why it is an op of its
    // own rather than a value on `answer-choice`: the pulldown offers the project's folders and
    // nothing else, and this is the one way to a folder outside them. `dir` is a name and not a path,
    // the way `pick-folder`'s is — where a run keeps its folders is the run's to decide. What a
    // built-in's folder setting takes is checked against the project's folders before it starts, so
    // no road answers one of those here.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "answer-folder", required: &["setting", "dir"], refs: &[], strings: &["setting", "dir"], binds: false },
    // What fills one of a box's inputs, picked from what fits rather than drawn.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "pick-wire", required: &["input", "from"], refs: &[], strings: &["input", "from"], binds: false },
    //
    // **The three families a box declares**, put in and taken away on the panel. Ways out, settings
    // and inputs are declared the same way — a name written in a row, a kind chosen where the family
    // has one, and a press — so `what` says which family rather than there being nine ops for one
    // shape. It is the reading the screen offers: three lists, each with the same control under it.
    //
    // **On an automation's panel they are written on the action standing there**, not on the
    // placement: the panel draws the action's declarations with the controls that
    // change them, and a change reaches every other placement of the same action. What is the
    // placement's own is the answer to a setting and the wire into an input.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "declare", required: &["what", "name"], refs: &[], strings: &["what", "name", "kind"], binds: false },
    // One already there, changed on its own row: `to` renames it, `kind` is what it carries,
    // `required` the box beside it, and `choices` the lines a `choice` setting offers. A road names
    // whichever of them it is moving and leaves the rest alone, the row being read as a whole.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "redeclare", required: &["what", "name"], refs: &[], strings: &["what", "name", "to", "kind"], binds: false },
    // And taken away, which is the press at the end of the same row.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "undeclare", required: &["what", "name"], refs: &[], strings: &["what", "name"], binds: false },
    //
    // The build screen's start press and what it lists under its head, which is where a half-built
    // definition is named as such. `ready` is the whole
    // answer and `reason` one line of what stands in the way, spelled as core names it
    // (`unwired_input`, `unanswered_cfg`, …) so a road says which refusal it is walking rather than
    // quoting a sentence the interface owns. `box` is the name the reason carries — the action on a
    // placement, or a step inside one for the two reasons about who carries a step out — and `at`
    // what on it is named.
    //
    // `pressable` is whether that reason's line is a press. A reason about one box is: pressing it
    // picks that box out on the picture and opens its panel, or opens the action the gap is inside
    // (`press-reason`). The ones about the
    // automation as a whole (`never_saved` among them) name no box and are a line to read, which is
    // what `pressable: false` reads — a build that drew every line as a press would open nothing for
    // those.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "launch", required: &["ready"], refs: &[], strings: &["reason", "box", "at"], binds: false },
    // Pressing one of those reasons, named by its code and by the box it names (`box`), the way
    // `launch` reads it. What the press does is the picture's: that box is picked out and its panel
    // opens beside it, as pressing the box itself would — so a road goes on from here the way it
    // goes on from `pick-box`.
    //
    // **A reason whose gap is inside an action** is mended there, so its line says it opens the
    // action to fix it, and the press opens that action's build screen over the automation's. A way
    // out or an input of a step inside (`open_exit`, `unwired_input`) names that step in `box`, and
    // `opens` is the action the step sits in: the screen opens with the step picked out and its panel
    // beside it. A line inside ending the run with the task still open (`task_left_open_at_end`) is
    // pressed the same way, where `opens` says it is inside; without it, it is the placement's own
    // way out and picks the box. An action with no step (`action_empty`) or still being created
    // (`action_draft`) names the action itself, and it opens with nothing picked. So does a required
    // output of one of its ways out that no step inside hands anything to (`unfilled_exit_output`),
    // and one handing on the task (`hands_on_task_taken`), which may name a step inside — `opens`
    // then names the action. A road goes on from there the way it goes on inside an action, and
    // comes back with `action-back`.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "press-reason", required: &["reason", "box"], refs: &[], strings: &["reason", "box", "opens"], binds: false },
    // Going back from an action's build screen standing over its automation, by the button named
    // after the automation. The automation's build screen is in front again, so a road reads its
    // picture and the reasons under its head next.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "action-back", required: &[], refs: &[], strings: &[], binds: false },
    //
    // **The pane a run is drawn in is its launch's**: one launch, one pane, however many seats its
    // roles have, and the run whose terminal the pane turns to is the seat in front. Every op below that
    // names a run's pane names the pane of the launch that run is a seat of.
    //
    // The pane's header is the launch's alone (`launch-head`), with no row of any one run under it
    //. A run is read off its seat among the desks: the task it is on (`task`) on the
    // seat's first line, and on the second its number, written "#" and the number, and which step it
    // is on, by the step's own name and nothing else: which action the step belongs to is not drawn on
    // the seat. `label` reads a pane's name and nothing else, which is why this one is here.
    //
    // `state` is where the run stands, spelled as `run-row` spells it: at the end of the seat's first
    // line while it holds a seat. A run that has ended has left its seat, so the road reads that it is
    // gone, and `step` and `task` are not read for it. The pane outlives the runs that were
    // its seats, which is why a run that is over is read here at all. No one run speaks for the pane,
    // so a failure is not said on it: why a run failed is read on the running tab's row (`run-row`).
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "run-pane", required: &[], refs: &["target", "task"], strings: &["step", "state"], binds: false },
    // **The header of that pane** — the launch, not any one run of it: the chip saying
    // it is automatic, the automation's name, where the launch stands, "See the history" and its moves.
    // It counts no one at work: that is each role's (`launch-role`). `state` is `running`, `pausing`
    // (the header's "Pause" pressed while a seat still works its task — the chip counts the seats
    // stopped, `stopped` of `seats`, and the button says "Cancel the pause"), `paused` (every seat
    // stopped, and the button says "Resume") or `ended` (stopped, and its moves gone from the header).
    // `stopped` and `seats` are read with `pausing` alone, both or neither. `target` is a run of the
    // launch, whose pane is read.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "launch-head", required: &["state"], refs: &["target"], strings: &["state"], binds: false },
    // **The pane of a launch with no run yet** — Start pressed on an automation that waits for a task
    // to take, with none there (`start` with `waits: true`). `target` is the automation, since there is
    // no run to name the pane by. The pane stands all the same: the launch's header, no seat's row
    // under it, and its body the roles — every role on the bar under the desks, by its name and
    // headcount, while none has a task.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "launch-pane", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // **Which face that pane's body is turned to** (`face`): the desks of its roles, or the terminal of
    // one seat. A pane opens on its roles, and is turned to the terminal while a step that may wait
    // for a person runs. On the roles, a role whose round is under way is a desk the width of the pane,
    // standing in the order the roles are defined in, with a seat per run of it; a role with no round
    // is an icon on the bar under the desks. `desk` is the name the desk carries — the role's, or the
    // automation's where it defines no role — and `step` the step under way that a seat of it says. On
    // the terminal, a bar over it names the role and the seat and carries the press back to the
    // roles. A road names what it is sure of and leaves the rest out.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "run-roles", required: &["face"], refs: &["target"], strings: &["face", "desk", "step"], binds: false },
    // **Whether the program in that pane has ended**, once its run is over. The pane outlives the
    // run, and its last lines stay on the screen either way, so words on it cannot say whether the
    // terminal is still taking lines — a line typed at it is what does. A run that is over leaves no
    // terminal standing: Amenbo ends the last step's within seconds (`app/src-tauri/src/automation_watch.rs`).
    //
    // `target` is which run's pane, read the way `close-run-pane` reads it.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "run-pane-ended", required: &[], refs: &["target"], strings: &[], binds: false },
    // Taking that pane away, which is always asked about and stops the launch with it where the
    // launch is still going.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "close-run-pane", required: &[], refs: &["target"], strings: &[], binds: false },
    // **From a run's pane to the ledger.** The launch's header carries "See the history", which opens
    // the automations on the history tab whichever seat is in front. It brings the ledger forward, from
    // the workspace's own window as well as from the one it shares.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "see-history", required: &[], refs: &["target"], strings: &[], binds: false },
    // **What keeps a launch's role waiting for a person**, on the role's line on the bar
    // of the launch's pane: how many of its tasks move only once a person has done something — a value
    // ordered before theirs still open or a decision not settled (`tasks`). A task still being created
    // is not counted. The tasks are not listed one by one, nor what holds each, and the
    // line is not pressed. `target` is the automation, since a launch waiting with nothing to take has
    // no run to name.
    //
    // A screen road alone. The terminal says a run waits (`run-show`) and counts nothing.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "held-back", required: &["tasks"], refs: &["target"], strings: &[], binds: false },
    //
    // **What a step of a run types**, typed where the run opened a terminal for it. Which step is
    // being answered is not in any of them: it comes off the environment the window set on that
    // terminal (`amenbo_core::session::STEP_VAR`), and outside one the binary refuses rather than
    // guessing at the newest run. So these are the screen's, on a run the screen started — a run
    // begun at a terminal opens no pane, and there is nowhere to type them.
    //
    // `target` is which run's pane, read the way `close-run-pane` reads it.
    // One thing the step produced, under the name the port carrying it was declared with.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "out-in-pane", required: &["name", "value"], refs: &["target"], strings: &["name", "value"], binds: false },
    // The step finished: which way out it took — left out, the done one — and the report it owes
    // whichever it took.
    // A way out the step does not declare — an empty one included — is turned away with
    // `invalid_value`, nothing written and the step still running, so a road writes `refused:` on it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "done-in-pane", required: &["report"], refs: &["target"], strings: &["report", "exit"], binds: false },
    // **The same report, typed where the run's pane is not.** A step's terminal is started by the app
    // whether or not its pane is drawn (`app/src-tauri/src/pty.rs`, `open_step`), and the three ops
    // above cannot tell that from the old way: opening the pane to type in it starts the terminal on
    // the spot either way. So this one reports a step of a run nobody has opened, from a plain shell
    // in whatever pane is up, by putting the step the window would have named into the environment
    // by hand (`amenbo_core::session::STEP_VAR`). What says the terminal ran is the pane opened
    // afterwards standing on the step after it.
    //
    // `target` is which run, read off its row on the running tab — the row carries the run's number,
    // and the pane that also carries it is the one this road does not open. `report` and `exit` are
    // `done-in-pane`'s.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "done-outside-pane", required: &["report"], refs: &["target"], strings: &["report", "exit"], binds: false },
    // **Saying a failed run has been seen, typed rather than pressed** (`automation acknowledge`): the
    // same mark the row's and the pane's press sets, from a plain shell in whatever pane is up, which
    // is where an AI working for the person would say it. `target` is which run,
    // read off its row on the running tab as `done-outside-pane` reads it.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "acknowledge-in-shell", required: &[], refs: &["target"], strings: &[], binds: false },
    // **The program in that terminal ending by itself**, before the step has reported. It is the
    // agent going without a word, which is the one ending a run meets from inside its own step: the
    // host hears the terminal end and fails the run there (`crashed`). The other ways a terminal ends
    // are Amenbo's — the next step taking the place, a closed pane — and move nothing, so a road that
    // reached for one of those would be reading a run that was never going to fail.
    //
    // `end-pane` is not this op because it names no run: it is the workspace's, said of whichever
    // pane has a terminal in it. `target` is which run's pane, read the way `close-run-pane` reads it.
    // What ends the program is `exit` typed at the stand-in a road stood up to carry lines out
    // (`can-start`'s `then: runs`).
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "quit-in-pane", required: &[], refs: &["target"], strings: &[], binds: false },
    //
    // A row of the "running" tab. It draws what is going and every failure nobody has acknowledged,
    // across projects, so the row names the project as well as the state.
    //
    // `reason` is the line a failed row carries under its state, spelled as core names it
    // (`no_way_on`, `halted`, …) so a road says which ending it is reading rather than quoting a
    // sentence the interface owns. It belongs to `failed` alone — every other state is its own whole
    // answer — and a row read without it is a road asking about the state and nothing more.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "run-row", required: &["state"], refs: &["target", "project"], strings: &["state", "reason"], binds: false },
    // A row of the "history" tab — a run that is over and needs nobody: completed, canceled, or a
    // failure somebody acknowledged, so `state` is one of those three. A canceled run goes straight
    // here, since the person who stopped it knows already; a failure only once it is acknowledged.
    // `reason` is the failed row's line, as on `run-row`.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "history-row", required: &["state"], refs: &["target", "project"], strings: &["state", "reason"], binds: false },
    // What the row's own controls do: open the pane it is drawn in, hold the run, pick it up again,
    // force-cancel a run going (`stop`, through the question it asks first), or cancel a held one
    // (`cancel`).
    //
    // `on: pane` presses on the pane the run is drawn in rather than on the tab's row: a reader
    // watching a run is in its pane. The pane is the launch's, so its moves are the launch's, on its
    // header: `pause` is "Pause" — every run of it finishes the task it is on and takes no new one,
    // not the pause at the end of the action the row asks — `resume` ("Cancel the pause" while a seat
    // still works, "Resume" once every one has stopped) picks the launch up again, and `stop`
    // force-cancels every run of it, through the question it asks first.
    // `terminal` presses this run's seat among the desks, turning the pane to that seat's terminal, and
    // `roles` presses the way back on the bar over the terminal (`run-roles`). Left off, or `on: row`,
    // it is the row. `open` and `cancel` are the row's alone: the pane is where `open` leads, and a
    // launch's header has no cancel.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "press-run", required: &["press"], refs: &["target"], strings: &["press", "on"], binds: false },
    //
    // **The automations the sidebar opens**, every project's on one list (`open-view` with
    // `view: automations`). A screen road alone: the terminal has no list that crosses projects.
    //
    // A row, and the project it names. The project is the claim — a list drawn from many projects is
    // read by project first, and a row that dropped it would pass a reading of the name alone.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "every-listed", required: &["target", "project"], refs: &["target", "project"], strings: &[], binds: false },
    // Starting one from its row there. It makes the same run the build screen would: nothing is handed
    // over at the press.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "start-from-list", required: &["target"], refs: &["target"], strings: &[], binds: true },
    // Pressing the row, which goes to the project the automation is in and opens its build screen
    // there — an automation is changed in its own project, and this list changes nothing.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "every-open", required: &["target", "project"], refs: &["target", "project"], strings: &[], binds: false },
    // Narrowing the screen with the pulldown over its tabs: to one project with `project`, and back to
    // every project without it. Each pick is a place on the window's trail, so `task back` returns
    // the pulldown to what it said before.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "narrow", required: &[], refs: &["project"], strings: &[], binds: false },
    //
    // **A definition a run is going on, on its build screen** — an automation's or a library
    // action's, whichever is open. A run of it that is running or paused is named in a band over the
    // picture, and the definition under it still takes writes: the run goes on from the saved version
    // it points at, and what is written reaches it at the next start or at a resume from the pause
    // before its next task. A screen road alone: the terminal's half is the write going through.
    //
    // `target` is the run the band names. `present: false` is the band gone once the run is over, and
    // names no run.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "held-by", required: &[], refs: &["target"], strings: &[], binds: false },
    // Pressing the band's press that opens the run's pane, where it is drawn.
    OpSpec { kind: Kind::Action, domain: Domain::Automation, op: "held-go", required: &["target"], refs: &["target"], strings: &[], binds: false },
    // The note a press on the running tab leaves over its rows when the automation (`target`) is not
    // ready to start — what a resume from the pause before the next task is refused with, since it
    // checks the definition as it now stands the way a launch does. `reason` is one of the launch
    // check's codes, as `launch` names them. A screen road alone: the terminal's is the refusal itself.
    OpSpec { kind: Kind::Assert, domain: Domain::Automation, op: "not-ready-note", required: &["target"], refs: &["target"], strings: &["reason"], binds: false },
];

fn lookup(kind: Kind, domain: Domain, op: &str) -> Option<&'static OpSpec> {
    REGISTRY
        .iter()
        .find(|s| s.kind == kind && s.domain == domain && s.op == op)
}

/// The ops a premise may use — the second closed list, cut out of the first. What separates them is
/// not the op's shape but who carries it out: a premise is stood up by a driver before a road
/// begins, and everything on it is a record the store would hold whether or not this scenario ran.
/// A screen's own moves are the other half of the vocabulary — opening a card, answering the
/// question it puts, typing words over a listing — and a premise that stood those up would be
/// carrying out the very steps the road exists to watch.
///
/// It stays short on purpose: an entry here is a claim that a driver can reach this state without
/// the screen, so the list grows one line at a time, beside the driver that learned to seed it.
const PREMISE_OPS: &[(Domain, &str)] = &[
    // Where work is filed, and the work itself in whatever state the screen needs to find it.
    (Domain::Project, "create"),
    (Domain::Task, "create"),
    // With the step that ends the creation, since a world of work already on the board is work
    // somebody finished writing. Left out, every task a premise stands up would be a creation nobody
    // closed — a state a store really can be in, but not the one a road about ordinary work is
    // standing on, and the screen says so on every card.
    (Domain::Task, "finish-creating"),
    (Domain::Task, "assign"),
    (Domain::Task, "status"),
    (Domain::Task, "update"),
    // How that work is classified: the axes a project declares, the values they offer, the filing of
    // a task under one, and whether the axis goes on the card. A screen road about what the board
    // *says* of a classification has to open on one already there — filing is a road of its own
    // (`classify-work-along-an-axis`), and walking it again on screen would prove that road twice and
    // this one not at all.
    (Domain::Dimension, "create"),
    (Domain::Dimension, "value-add"),
    (Domain::Dimension, "set"),
    (Domain::Dimension, "show-on-card"),
    // And how many of its values one record may answer with, which is the same kind of answer: the
    // axis's own, written once and read by every face. A screen road about work already filed under
    // several values has to open on an axis that admits them — raising the flag is the classification
    // manager's own road, and walking it here would prove that road rather than this one.
    (Domain::Dimension, "cardinality"),
    // And whether its values carry an order and can be closed — the two an axis has to have before
    // its tasks can wait along it. A road about that wait opens on an axis already shaped for it:
    // nominating the role and ordering the values are the manager's own roads.
    (Domain::Dimension, "ordered"),
    (Domain::Dimension, "closable"),
    // And which axis is the project's time axis, with the windows its values already cover. A screen
    // road about the era is watching the era arrive on a record nobody was asked about, and that
    // reader set the axis up on some earlier day — designating it is a road of its own, on the manager,
    // and one walked here would prove that road rather than this one. A window is the payload of the
    // same role, so a value that already carries one is part of the same world; a road that means to
    // watch a window being written still writes that one itself.
    (Domain::Dimension, "time-axis"),
    (Domain::Dimension, "period"),
    // And the record on the other side, for a road that reads across both. A screen narrowed to one
    // project has to have a decision standing in another to leave out, and which project a decision
    // was filed under is nothing such a road proves — recording one is a road of its own.
    (Domain::Decision, "create"),
    // And the two ends its writing can reach, where a road opens on a corpus a reader is separating
    // rather than on one they are writing. Ending the writing is a road of its own
    // (`read-whether-a-decision-still-holds`), so a screen road that walked it to arrange its world
    // would prove that road twice and its own not at all — while a store holding a finished record, a
    // half-written one and one that was turned down is exactly the world anyone narrowing decisions is
    // standing in.
    (Domain::Decision, "finish-writing"),
    (Domain::Decision, "reject"),
    // A device that has been used for a while. It is the one premise no amount of doing reaches: what
    // it stands up is the passage of time itself — launches tallied across days written on — which a
    // road can only be given, never earn.
    (Domain::Store, "worn-in"),
    // And a device the plugins were taken into on the way here. It is out of reach for the same
    // reason one step further back: what writes the account is the upgrade from the build before
    // this one, so a road could only earn it by being two builds long.
    (Domain::Store, "carried-in"),
    // And a device nothing has been raised on at all, which is the world every road about the screen
    // a first-time reader meets opens on. It is here for the state it leaves rather than for the act,
    // the way `folder unbind` is: what the driver does to have somewhere to file a premise is itself
    // a project, so there is no other way to arrive at a store holding none — and no road reaches it
    // either, since a road that emptied the device would be walking `retire-a-project`.
    (Domain::Store, "nothing-raised"),
    // And a device whose panes were still held at a split, which is the store a build before this one
    // left. What stands between that shape and this one is a migration, and a migration runs on a
    // store a build finds already written — so a run whose store this build made has no way to be
    // holding one. The premise writes what the older build wrote; the road reads what this build
    // makes of it.
    (Domain::Store, "held-at-a-split"),
    // A folder already answering for a project — what a screen showing bindings has to be looking at.
    // Taking a pointer back off is here for the state it leaves rather than for the act: a project
    // with no folder left is what one whole notice is about, and creating a project links one, so
    // there is no other way to arrive at it.
    (Domain::Folder, "init"),
    (Domain::Folder, "bind"),
    (Domain::Folder, "unbind"),
    // And one of those folders already claimed by another store. It is here for the same reason
    // `store worn-in` is: no road reaches this world, whichever face is walking it. A build stamps
    // its own name as it writes a pointer, so the one store that cannot leave another's is the one
    // under test — and on screen there is not even a command to try it with. A road that reads the
    // claim has to open on it.
    (Domain::Folder, "foreign-pointer"),
    // And one whose store is gone rather than standing beside this one. It is out of reach for the
    // same reason and one step further: a build writes the number of a project it has, so a folder
    // naming one nothing answers for is a folder some other store wrote in and then went away.
    (Domain::Folder, "lost-pointer"),
    // A file already lying in one of those folders. What a folder traces is read off its contents and
    // recorded nowhere, so a bound folder that already carries a provider's settings — the state every
    // road about wiring an AI starts from — is a world no amount of store seeding reaches.
    (Domain::Repo, "write-file"),
    (Domain::Repo, "write-many"),
    // And the same for bytes a scenario cannot hold: an image is not text, so the file a road has an
    // operator choose in a picker comes off the fixtures shelf rather than out of the YAML. A screen
    // road cannot make a file at all — every move it has is a move on a record — so a road that needs
    // one lying on the disk has no other way to arrive at it.
    (Domain::Repo, "copy-fixture"),
    // And the same for bytes no shelf should hold. A picture of a named size is drawn rather than
    // tracked, and drawing one is not a move on any screen: there is no command in Amenbo that
    // makes a file, so a road needing a large one on the disk has no other way to arrive at it.
    (Domain::Repo, "write-picture"),
    // And one of those names being a link instead of a file. Amenbo makes no link and has no command
    // that would — a face that refuses to follow one is all it ever does about them — so the world a
    // road about that refusal opens on is one no face reaches.
    (Domain::Repo, "symlink"),
    // And the folder being a git repository, which is the world every road about what git says has to
    // open on. Amenbo makes no repository and has no command that would — it only ever reads one — so
    // no road reaches this state whichever face is walking it. It is a step as well, on the roads where
    // making one is what is being walked: the hook slots are written into a repository, and getting
    // there is those roads' own work rather than the ground they start from.
    (Domain::Repo, "git-init"),
    // And what was lying there being recorded in it. Same reason one line up, and one state further:
    // Amenbo makes no commit either, so a folder git is quiet about while a file inside it is new is
    // a world no face can reach. It is a premise and only that — a road that recorded something
    // mid-walk would be walking git rather than Amenbo.
    (Domain::Repo, "git-commit"),
    // And which branch the folder is standing on, which is the same kind of world one step further
    // again: Amenbo cuts no branch a premise could ask for, and the window's own way of making one is
    // a road of its own to walk. A road that opens on a repository with more than one branch in it
    // opens here.
    (Domain::Repo, "git-branch"),
    // And the folder's files being kept by Git LFS. Nothing in Amenbo wires that and nothing ever
    // will — it is the reader's own machine and their own repository — so a road about what the
    // window does in such a folder has no way to reach one but to be given it.
    (Domain::Repo, "uses-lfs"),
    // And somewhere for that repository to send to. Same reason again: Amenbo names no remote and
    // has no command that would, so a branch measured against another side is a world every road
    // about those numbers opens on rather than one it walks. The other side *moving* is not here —
    // that one is a step, because a number that moves while the window is up is the whole of what
    // the read taken again is for.
    (Domain::Repo, "git-remote"),
    // And the other side of that same kind that asks who is sending. Same reason once more, and the
    // world it stands up is the one a road about git's question has to open on: the asking happens
    // on the first call out, so a road that had to arrange it mid-walk would be arranging it after
    // the call it is about.
    (Domain::Repo, "git-remote-asking"),
    // And a folder already wired, which is the same kind of world one step further on. The wiring is a
    // file and not a record, so nothing in the store reaches it — and writing the settings out by hand
    // would put the launch command's own name in the scenario, which is the one thing the build under
    // test is supposed to say. This asks that build for its own text and makes the edit with it.
    (Domain::Repo, "wire-ai"),
    // And a folder an app already reaches over MCP, which is the same kind of world by a different
    // road: what reaches it is an entry in a settings file, so nothing in the store arrives there
    // either. A screen road that opens on such a folder has no other way to be standing in one.
    (Domain::Repo, "mcp-reach"),
    // A device that would carry a notification, and a project that has picked it up. It is a world a
    // road about the hourly check's band opens on rather than one it walks: the band is judged once at
    // launch, and its third condition is that some project reports somewhere it can reach — so the
    // shelf row, its credential and the project's selection are all standing before there is a screen
    // to read. Setting a project up to report is a road of its own
    // (`report-this-projects-work-to-a-channel`), and walking it here would prove that road rather
    // than this one. Nothing sends: no step of any of these reaches the network.
    (Domain::Notify, "raise"),
    (Domain::Notify, "connect"),
    (Domain::Notify, "report"),
    (Domain::Notify, "carry"),
    (Domain::Notify, "choose"),
    // The tick's band already put off. What it stands up is a day having passed — or not — since
    // "later" was pressed, and no run earns that: the band is judged once at launch, so the press
    // and the judgement it gates can never be in the same run. The same kind of reach as
    // `store worn-in`, one key further in.
    (Domain::Tick, "deferred"),
    // Which agents this machine can start. It is a premise and can be nothing else: the build asks
    // the question once, as it draws the frame, by running a login shell over the `PATH` it was
    // launched with — so the answer is fixed before there is a screen to press anything on. What it
    // arranges is the machine and never the app: programs in a directory of the run's own, handed to
    // the launch and to nothing else.
    (Domain::Workspace, "can-start"),
    // A definition already built. **Every screen road about an automation but the one that makes it
    // stands on one**: what reads a definition whole is the build screen, so a road that opens it has
    // to find something there. Building one on the road instead would make every road about the picture, the panel and
    // the launch place a road about building, which is `build-an-automation-from-the-terminal`'s to
    // be. So all three layers stand up here: the library action and the steps inside
    // it, the picture it is placed on, and what joins them.
    //
    // The screen's own moves over a definition are **not** here — putting a box in on a line,
    // declaring what a box needs, answering a setting, picking what fills an input. Those are what
    // a screen road watches.
    (Domain::Automation, "create"),
    (Domain::Automation, "action-add"),
    // The one way a premise has to put an action in the device's library: it is born in a project's,
    // and a world whose automations in two projects place one action needs it global first.
    (Domain::Automation, "action-scope"),
    (Domain::Automation, "step-add"),
    // A step made one that may wait for a person, which a world a screen road watches the pane of
    // needs standing before the run starts.
    (Domain::Automation, "step-update"),
    (Domain::Automation, "action-entry"),
    // An action saved before it is placed, so the placement stands on that version rather than on
    // rows anyone can still write — a world a road about moving placements between versions starts in.
    (Domain::Automation, "action-save"),
    // An automation saved once it is built, so a road that starts it from a screen with no build
    // screen open (the list's row) has a saved version to start: a start reads nothing else.
    (Domain::Automation, "save"),
    (Domain::Automation, "place-add"),
    (Domain::Automation, "agent-set"),
    (Domain::Automation, "exit-add"),
    (Domain::Automation, "port-add"),
    (Domain::Automation, "edge-add"),
    (Domain::Automation, "wire-add"),
    (Domain::Automation, "cfg-add"),
];

/// Whether this op may stand a world up (see [`PREMISE_OPS`]).
fn may_stand(domain: Domain, op: &str) -> bool {
    PREMISE_OPS.iter().any(|(d, o)| *d == domain && *o == op)
}

/// Whether this premise step is the one that takes the store back to the shape an older build wrote
/// — the step every other premise step has to stand in front of, for the reason its registry entry
/// gives.
fn holds_the_older_shape(step: &Step) -> bool {
    step.domain() == Domain::Store && step.op() == "held-at-a-split"
}

/// The ops whose step carries a query — the words a reader types, or the number of a record they
/// already hold. It is checked apart from `required` because neither key is required on its own:
/// exactly one of them is, and a spec can only say that a key must be there.
///
/// Why a number is not simply written as words: the store issues it, so a scenario has no way to
/// know it in advance, and `number_of` names the record instead and leaves the driver to fill it in.
fn takes_a_query(domain: Domain, op: &str) -> bool {
    matches!(
        (domain, op),
        (Domain::Task, "narrow" | "open-hit" | "found") | (Domain::Decision, "narrow" | "found")
    )
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// A failure to turn bytes on disk into a typed [`Scenario`].
#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Parse(serde_yaml::Error),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "read failed: {e}"),
            LoadError::Parse(e) => write!(f, "not a valid scenario: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Parse a scenario from a YAML string.
pub fn load_str(yaml: &str) -> Result<Scenario, LoadError> {
    serde_yaml::from_str(yaml).map_err(LoadError::Parse)
}

/// Read and parse a scenario file.
pub fn load_file(path: impl AsRef<Path>) -> Result<Scenario, LoadError> {
    let text = std::fs::read_to_string(path).map_err(LoadError::Io)?;
    load_str(&text)
}

// ---------------------------------------------------------------------------
// Semantic validation
// ---------------------------------------------------------------------------

/// A single semantic problem, anchored to the step that carries it (0-based) inside the list it
/// sits in. A step on no driver is one of the premise's, since the world belongs to the scenario
/// rather than to a road; both are `None` for a scenario-wide problem such as an empty id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// Whose road the step is on. Two lists number from one apiece, so a step number alone would
    /// name two places.
    pub driver: Option<Driver>,
    pub step: Option<usize>,
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.driver, self.step) {
            (Some(d), Some(i)) => write!(f, "{} step {}: {}", d.steps_key(), i + 1, self.message),
            // A step on no driver's road is one of the premise's: the world belongs to the scenario
            // rather than to either road, which is what having no driver says.
            (None, Some(i)) => write!(f, "given step {}: {}", i + 1, self.message),
            _ => write!(f, "{}", self.message),
        }
    }
}

impl Scenario {
    /// The road `driver` walks. Empty when this scenario does not give it one.
    pub fn steps(&self, driver: Driver) -> &[Step] {
        match driver {
            Driver::Cli => &self.steps_cli,
            Driver::Gui => &self.steps_gui,
        }
    }

    /// Whether this scenario is written to be run through `driver` — which is to say, whether it
    /// hands that driver any steps.
    pub fn runs_on(&self, driver: Driver) -> bool {
        !self.steps(driver).is_empty()
    }

    /// The drivers that have a road here, as their wire tokens, for a message that has to name them.
    pub fn driver_tokens(&self) -> Vec<&'static str> {
        Driver::ALL.iter().filter(|d| self.runs_on(**d)).map(|d| d.as_str()).collect()
    }

    /// Check the semantic rules the type system cannot: non-empty id/title, at least one driver's
    /// road, a known op for each step, its required args present and of the type it takes, and
    /// every `target:` resolving to an earlier `as:` binding. Returns every problem found, not
    /// just the first.
    ///
    /// Each driver's steps are checked on their own, bindings included: one road cannot name what
    /// the other one made, because the two are never walked together.
    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errs = Vec::new();
        let whole =
            |m: &str| ValidationError { driver: None, step: None, message: m.to_string() };

        if self.id.trim().is_empty() {
            errs.push(whole("id is empty"));
        }
        if self.title.trim().is_empty() {
            errs.push(whole("title is empty"));
        }
        // A scenario no driver walks is one nothing keeps honest: it rots silently while the set it
        // sits in reports green.
        if Driver::ALL.iter().all(|d| !self.runs_on(*d)) {
            errs.push(whole("scenario has no steps — give at least one of `steps_cli` / `steps_gui` a road"));
        }

        // The premise is walked first, and what it names is in scope on both roads: a card the world
        // was stood up with is the card a road then points at, and it is named the way any earlier
        // step is named.
        let standing = self.validate_list(None, &self.given, &HashSet::new(), &mut errs);

        // And the one rule about where a premise step stands rather than about the step itself.
        // `store held-at-a-split` leaves the store in the shape a build before this one wrote, and
        // every other premise op is carried out with the shipped CLI — which migrates a store as it
        // opens one. So a step after it converts the older shape away before the app is launched at
        // it, and the road goes green having watched the migration run at a moment nobody is
        // testing.
        if let Some(first) = self.given.iter().position(holds_the_older_shape) {
            for (i, step) in self.given.iter().enumerate().skip(first + 1) {
                if !holds_the_older_shape(step) {
                    errs.push(ValidationError {
                        driver: None,
                        step: Some(i),
                        message: format!(
                            "`{}` opens the store with the shipped CLI, which migrates it — and `store held-at-a-split` above has left it in the shape an older build wrote. Put the step that writes the older shape after the ones that stand the world up.",
                            step.op()
                        ),
                    });
                }
            }
        }
        for driver in Driver::ALL {
            self.validate_list(Some(driver), self.steps(driver), &standing, &mut errs);
        }

        // The rows a step's panel draws depend on which build screen it is on, and an action's has no
        // row for who carries the step out — the road reading one there is reading a row that is not
        // drawn, and nothing but a run in front of the screen would say so.
        for (i, field) in carrier_read_inside_an_action(self.steps(Driver::Gui)) {
            errs.push(ValidationError {
                driver: Some(Driver::Gui),
                step: Some(i),
                message: format!(
                    "the panel of a step inside an action has no `{field}` row — who carries a step out is chosen where the action is placed, so `open` the automation and `pick-box` the placement, or read `carrier-shows` in the table its role's \"Agent and model\" card opens"
                ),
            });
        }

        // An action made on the spot is born with no step, and finishing it is its first save, which
        // an action with no step is refused — so a road finishing one it put nothing in stays on the
        // build screen in front, and every step after it reads a screen that is not there.
        for i in finishing_an_empty_action(self.steps(Driver::Gui)) {
            errs.push(ValidationError {
                driver: Some(Driver::Gui),
                step: Some(i),
                message: "`action-finish-creating` saves the action for the first time, and one with no step is refused that save — put a step in with `add-step` before finishing it, or give it up with `action-abandon`".to_string(),
            });
        }

        // And the one rule that is about where a road has left the screen rather than about a step's
        // own text. A screen's question alone: the CLI's road has no column to draw a file in.
        for (i, op) in rendering_in_the_way(self.steps(Driver::Gui)) {
            errs.push(ValidationError {
                driver: Some(Driver::Gui),
                step: Some(i),
                message: format!(
                    "`{op}` needs the file's own text on the screen, and the Markdown file this road has open is drawn as what that text says — put the text up first with `show-as` (`form: source`)"
                ),
            });
        }

        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs)
        }
    }

    /// One list of steps, checked end to end — a driver's road, or (with no driver) the premise that
    /// stands before both. `standing` is what the premise already named; the bindings this list
    /// introduces come back, which is how the premise hands its names on.
    ///
    /// Two rules are the premise's alone, and both say the same thing: what stands before a road is
    /// a world, not the walking of it. So it takes actions rather than asserts — nothing is being
    /// proved yet — and only ops that can be reached without the screen ([`PREMISE_OPS`]).
    fn validate_list<'a>(
        &self,
        driver: Option<Driver>,
        steps: &'a [Step],
        standing: &HashSet<&'a str>,
        errs: &mut Vec<ValidationError>,
    ) -> HashSet<&'a str> {
        let at = |i: usize, m: String| ValidationError { driver, step: Some(i), message: m };
        let premise = driver.is_none();

        let mut bound: HashSet<&str> = standing.clone();
        for (i, step) in steps.iter().enumerate() {
            if premise && step.kind() == Kind::Assert {
                errs.push(at(
                    i,
                    "a premise stands a world up rather than proving anything — `given` takes actions alone"
                        .to_string(),
                ));
                continue;
            }
            // Which window a step happens in is a screen's question. On the premise it names a
            // window nothing has drawn yet, and on the CLI's road it names one that never exists —
            // both read as a road written for the screen and filed under the wrong key, which is
            // exactly the mistake a silently ignored field would leave standing.
            if let Some(window) = step.window() {
                if driver != Some(Driver::Gui) {
                    let where_ = match driver {
                        None => "a premise stands a world up before any window is drawn",
                        _ => "the CLI has no windows",
                    };
                    errs.push(at(i, format!(
                        "`window: {window}` says which screen this happens on, and {where_} — it belongs on `steps_gui`"
                    )));
                } else if window.trim().is_empty() {
                    errs.push(at(i, "`window` names a window by the title drawn in its bar, so it cannot be empty".to_string()));
                }
            }
            let spec = match lookup(step.kind(), step.domain(), step.op()) {
                Some(s) => s,
                None => {
                    let verb = match step.kind() {
                        Kind::Action => "action",
                        Kind::Assert => "assert",
                    };
                    errs.push(at(i, format!(
                        "unknown {verb} op `{}` for domain `{:?}`",
                        step.op(),
                        step.domain()
                    )));
                    continue;
                }
            };

            if premise && !may_stand(step.domain(), step.op()) {
                errs.push(at(i, format!(
                    "op `{}` cannot stand a world up — a premise is what a driver arranges before the road, and this is a step on one",
                    step.op()
                )));
                continue;
            }

            for key in spec.required {
                if !step.with().contains_key(*key) {
                    errs.push(at(i, format!("missing required arg `{key}`")));
                }
            }

            // Every reference key this op declares must name a binding introduced by an earlier
            // action's `as:`.
            for key in spec.refs {
                let Some(v) = step.with().get(*key) else { continue };
                match v.as_str() {
                    Some(name) if bound.contains(name) => {}
                    Some(name) => errs.push(at(
                        i,
                        format!("`{key}: {name}` does not resolve to an earlier `as:` binding"),
                    )),
                    None => errs.push(at(i, format!("`{key}` must be a string binding name"))),
                }
            }

            // Every key the op declared as a word has to have arrived as one.
            for key in spec.strings {
                let Some(v) = step.with().get(*key) else { continue };
                if v.as_str().is_none() {
                    errs.push(at(i, format!("`{key}` must be a string")));
                }
            }

            // The yes/no args are booleans wherever they appear: `present` asks whether something is
            // there, `ok` what verdict a check is expected to come back with, `required` whether an
            // axis is one no record may leave empty, `away` whether a word said in a pane is armed
            // and left behind, `folded` whether the ref being pressed in a pane is one the fold broke
            // across two rows, `asks` whether the press that opens a pane meets the question of which
            // folder rather than a pane, `first` whether a hit stands at the top of the answer
            // rather than merely somewhere in it, `stops` whether the call a press starts has
            // something to ask before it can go out, `in_action` whether a way out, an edge or a
            // wire is drawn inside an action rather than on an automation, and `task_notes`,
            // `task_decisions`, `task_comments` and `history` whether a step is handed each part of the
            // task the run is on and the run's story so far, `executable` whether a fixture's copy
            // may be run as a program, `saved` whether a definition is read off its newest saved
            // version rather than off the draft, and `held` whether a role of a launch is stopped once
            // its task is done, and `waits` whether a start finds no task and opens its launch alone.
            // The query, in whichever of its two spellings — one of them, never both and never
            // neither. `spelled` belongs to the number alone: a word is typed as it is written, so a
            // step naming a shape for one is a step that means a number and left the record out.
            if takes_a_query(step.domain(), step.op()) {
                let words = step.with().contains_key("words");
                let numbered = step.with().contains_key("number_of");
                if words && numbered {
                    errs.push(at(i, "`words` and `number_of` are the one query written two ways — name one of them".to_string()));
                } else if !words && !numbered {
                    errs.push(at(i, "the query is missing — write `words`, or `number_of` naming the record whose number is typed".to_string()));
                }
                if step.with().contains_key("spelled") && !numbered {
                    errs.push(at(i, "`spelled` is the shape a number is typed in, so it belongs with `number_of`".to_string()));
                }
                if let Some(v) = step.with().get("spelled") {
                    if !matches!(v.as_str(), Some("bare" | "hash")) {
                        errs.push(at(i, "`spelled` must be `bare` (`12`) or `hash` (`#12`)".to_string()));
                    }
                }
            }

            // What a step runs, a prompt or a program — one of them, never both and never neither.
            // What a program is handed is the program's alone, so a step with a prompt names neither.
            if step.domain() == Domain::Automation && step.op() == "step-add" {
                let prompt = step.with().contains_key("prompt");
                let program = step.with().contains_key("program_at");
                if prompt && program {
                    errs.push(at(i, "a step runs a prompt or a program — name `prompt` or `program_at`, not both".to_string()));
                } else if !prompt && !program {
                    errs.push(at(i, "what the step runs is missing — write `prompt`, or `program_at` naming the program a script step starts".to_string()));
                }
                for key in ["args", "timeout_minutes"] {
                    if !program && step.with().contains_key(key) {
                        errs.push(at(i, format!("`{key}` is what a script step's program is handed, so it belongs with `program_at`")));
                    }
                }
                if let Some(v) = step.with().get("args") {
                    let words = v.as_sequence().is_some_and(|args| args.iter().all(|a| a.as_str().is_some()));
                    if !words {
                        errs.push(at(i, "`args` is a list of strings, one per argument".to_string()));
                    }
                }
                if let Some(v) = step.with().get("timeout_minutes") {
                    if v.as_i64().is_none() {
                        errs.push(at(i, "`timeout_minutes` is a whole number of minutes".to_string()));
                    }
                }
            }

            // What a placement places, in whichever of its two kinds — one of them, never both and
            // never neither.
            if step.domain() == Domain::Automation && step.op() == "place-add" {
                let action = step.with().contains_key("action");
                let builtin = step.with().contains_key("builtin");
                if action && builtin {
                    errs.push(at(i, "a placement places one thing — name `action` or `builtin`, not both".to_string()));
                } else if !action && !builtin {
                    errs.push(at(i, "what is placed is missing — write `action` naming a library action, or `builtin` naming a built-in's key".to_string()));
                }
            }

            // A box on the picture is named one way: by the name the road gave it, or a built-in's by
            // its key — never both and never neither.
            if step.domain() == Domain::Automation && matches!(step.op(), "pictured" | "pick-box") {
                let name = step.with().contains_key("name");
                let builtin = step.with().contains_key("builtin");
                if name && builtin {
                    errs.push(at(i, "a box is named one way — `name`, or `builtin` for a built-in's key, not both".to_string()));
                } else if !name && !builtin {
                    errs.push(at(i, "which box is missing — write `name`, or `builtin` naming a built-in's key".to_string()));
                }
            }

            // The box a line leaves is named the same one way, under keys of its own.
            if step.domain() == Domain::Automation && step.op() == "line-pictured" {
                let name = step.with().contains_key("from");
                let builtin = step.with().contains_key("from_builtin");
                if name && builtin {
                    errs.push(at(i, "a line leaves one box — `from`, or `from_builtin` for a built-in's key, not both".to_string()));
                } else if !name && !builtin {
                    errs.push(at(i, "which box the line leaves is missing — write `from`, or `from_builtin` naming a built-in's key".to_string()));
                }
            }

            // A number written into text needs text to be written into. On an update that is a title
            // or a notes field, and a step that named neither would be asking for a number to be put
            // nowhere.
            if step.domain() == Domain::Task
                && step.op() == "update"
                && step.with().contains_key("mentions")
                && !step.with().contains_key("notes")
                && !step.with().contains_key("title")
            {
                errs.push(at(i, "`mentions` writes a number into text, so it needs a `notes` or a `title` to write it into".to_string()));
            }

            for key in [
                "present",
                "ok",
                "force",
                "required",
                "away",
                "folded",
                "asks",
                "first",
                "stops",
                "in_action",
                "task_notes",
                "task_decisions",
                "task_comments",
                "history",
                "interactive",
                "pressable",
                "executable",
                "saved",
                "held",
                "waits",
            ] {
                if let Some(v) = step.with().get(key) {
                    if v.as_bool().is_none() {
                        errs.push(at(i, format!("`{key}` must be a boolean")));
                    }
                }
            }

            // A start that waits opens no run, so it has nothing to bind and nothing to be refused with:
            // it is a press that went through and stood the launch up alone.
            if step.domain() == Domain::Automation
                && step.op() == "start"
                && step.with().get("waits").and_then(|v| v.as_bool()) == Some(true)
            {
                if matches!(step, Step::Action { bind: Some(_), .. }) {
                    errs.push(at(i, "a start that `waits` opens no run, so it binds nothing — read its launch's pane with `launch-pane`".to_string()));
                }
                if step.with().contains_key("refused") {
                    errs.push(at(i, "a start that `waits` went through — `refused` and `waits` are two different answers".to_string()));
                }
            }

            // Whether a reason's line is a press is a reading of one reason, so it needs the reason it is
            // about, and a reason said to be absent has no line to be pressed or not.
            if step.domain() == Domain::Automation && step.op() == "launch" && step.with().contains_key("pressable") {
                if !step.with().contains_key("reason") {
                    errs.push(at(i, "`pressable` is about one reason's line, so it needs the `reason`".to_string()));
                }
                if step.with().get("present").and_then(|v| v.as_bool()) == Some(false) {
                    errs.push(at(i, "`pressable` reads a line that is there, and `present: false` says it is not".to_string()));
                }
            }

            // A row of the automation panel is read or written by the words in it (`value`) or, where it
            // is a box to tick, by whether it is ticked (`on`) — never both, and a write names one.
            if step.domain() == Domain::Automation && matches!(step.op(), "panel-set" | "panel-shows") {
                let (value, on) = (step.with().get("value"), step.with().get("on"));
                if on.is_some_and(|v| v.as_bool().is_none()) {
                    errs.push(at(i, "`on` must be a boolean".to_string()));
                }
                match (value.is_some(), on.is_some()) {
                    (true, true) => errs.push(at(i, "`value` reads the words in a row and `on` a box to tick — name one, not both".to_string())),
                    (false, false) if step.op() == "panel-set" => errs.push(at(i, "`panel-set` writes a `value` or ticks a box (`on`) — a step naming neither writes nothing".to_string())),
                    _ => {}
                }
            }

            // A cell of the table of who carries each step out is a column of two, and the ● on it is a
            // yes or a no.
            if step.domain() == Domain::Automation && step.op() == "carrier-shows" {
                if !matches!(step.with().get("field").and_then(|v| v.as_str()), Some("agent" | "model")) {
                    errs.push(at(i, "`field` names a column of the table — `agent` or `model`".to_string()));
                }
                if step.with().get("marked").is_some_and(|v| v.as_bool().is_none()) {
                    errs.push(at(i, "`marked` must be a boolean".to_string()));
                }
            }

            // Which side of the store a step is talking about. It is a word rather than a boolean
            // because an axis has three answers to give — and the reading has two, `both` being a
            // state an axis is in and not a side anything is offered on — so the set is checked
            // against the kind of step rather than once for the key.
            //
            // Only where the word means that. `side` is also the terminal's word for which of its
            // panels is up (`files`, `memo`, `rail`), which is a different vocabulary under the same
            // key — so the domain is part of the question, not just the kind.
            if step.domain() == Domain::Dimension {
                if let Some(v) = step.with().get("side") {
                    let (ok, takes) = match step.kind() {
                        Kind::Action => (matches!(v.as_str(), Some("task" | "decision" | "both")), "`task`, `decision` or `both`"),
                        Kind::Assert => (matches!(v.as_str(), Some("task" | "decision")), "`task` or `decision`"),
                    };
                    if !ok {
                        errs.push(at(i, format!("`side` must be {takes}")));
                    }
                }
            }
            // A step that says its operation will be turned away. It is an action's word — an
            // assert already comes back with a verdict of its own — and what it names is the code
            // the refusal has to carry, so a step written against one guard cannot pass on another
            // guard's refusal.
            if let Some(v) = step.with().get("refused") {
                if premise {
                    errs.push(at(i, "a premise is the world a road starts from, so it cannot be an operation that was turned away — nothing stands up".to_string()));
                } else if step.kind() == Kind::Assert {
                    errs.push(at(i, "`refused` belongs on an action — an assert already carries a verdict".to_string()));
                } else if v.as_str().is_none() {
                    errs.push(at(i, "`refused` must be the error code the operation is expected to be rejected with".to_string()));
                }
                // Nothing came of an operation that was turned away, so there is nothing to name.
                if let Step::Action { bind: Some(name), .. } = step {
                    errs.push(at(i, format!("a refused op produces nothing, so `as: {name}` is not allowed")));
                }
            }

            // Record / guard the binding this step introduces.
            if let Step::Action { bind: Some(name), .. } = step {
                if !spec.binds {
                    errs.push(at(i, format!("op `{}` does not produce a binding, so `as:` is not allowed", step.op())));
                } else if !bound.insert(name.as_str()) {
                    errs.push(at(i, format!("binding `{name}` is already defined")));
                }
            }
        }
        // What this list named, for whoever walks after it. A road's own go nowhere — the two are
        // never walked together — and the premise's are what both roads then stand on.
        bound
    }
}

/// Every step on a screen road that types into a file whose text is not on the screen.
///
/// **A Markdown file opens on what its text draws, and a rendering has no editor** — the switch
/// beside the name is what puts the text up (`app/src/files/FilesPanel.tsx`). So a road that opens a
/// `.md` and goes straight to the typing reads perfectly and stops dead on the screen: the operator
/// finds a heading where the caret should be, and every step after it is unwalkable. That is the
/// road's fault and not the panel's, which is why it is caught here rather than left for the
/// pre-distribution run to find on the day.
///
/// What the column is holding is followed through the three doors a road has for changing it — a
/// file opened from the tree, a tab pressed, and the draft page, which is written on rather than
/// read and is nobody's Markdown — and the form it is drawn in through the two that change that:
/// the switch, and reading the bytes again as another encoding, which opens the file afresh.
fn rendering_in_the_way(steps: &[Step]) -> Vec<(usize, &str)> {
    let markdown = |name: &str| {
        let lower = name.to_lowercase();
        lower.ends_with(".md") || lower.ends_with(".markdown")
    };
    let mut holding_markdown = false;
    let mut as_source = false;
    let mut found = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        if step.domain() != Domain::Files {
            continue;
        }
        let named = step.with().get("name").and_then(|v| v.as_str());
        match step.op() {
            // The column comes to hold another file, drawn the way every file opens. A tab with no
            // name is the draft page, which is not a file at all.
            "open" | "tab" | "more-tabs" => {
                holding_markdown = named.is_some_and(markdown);
                as_source = false;
            }
            // The file closes, and what stands where it was is not one.
            "back" => {
                holding_markdown = false;
                as_source = false;
            }
            // Read again from its bytes, which is the file opened afresh — the form goes back with
            // it (`FilesPanel`).
            "reopen-with" => as_source = false,
            "show-as" => {
                as_source =
                    matches!(step.with().get("form").and_then(|v| v.as_str()), Some("source"));
            }
            // Saving is not one of them. What a person typed is caught on the way off the editor
            // and the rendering is drawn from it, so the offer stands over the same text in both
            // forms (`app/src/files/FilesPanel.tsx`).
            "edit" | "paste-into-editor" | "paste-image" if holding_markdown && !as_source => {
                found.push((i, step.op()));
            }
            _ => {}
        }
    }
    found
}

/// Every step reading or writing the `agent` or `model` row of a panel while an action's build screen
/// is in front, with the row it names.
///
/// **The step panel inside an action draws no such row**: the agent and the model are
/// the placement's, chosen on the automation's panel. So the build screen in front is followed through
/// the presses that change it — an action opened from the list, made there, opened from a placement,
/// or reached by pressing a reason that opens one — and the ones that leave it: another tab, an
/// automation opened, the way back, and finishing or giving up one being made. A reason pressed
/// without `opens` is counted as leaving, since most of them pick a box on the automation; a road
/// pressing one that opens an action with no step is not caught, and nothing is refused for it.
fn carrier_read_inside_an_action(steps: &[Step]) -> Vec<(usize, &str)> {
    let mut inside = false;
    let mut found = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        if step.domain() != Domain::Automation {
            continue;
        }
        match step.op() {
            "action-open" | "action-make" | "open-placed" => inside = true,
            "press-reason" => inside = step.with().contains_key("opens"),
            "screen" | "open" | "action-back" | "action-finish-creating" | "action-abandon" => inside = false,
            "panel-shows" | "panel-set" if inside => {
                if let Some(field @ ("agent" | "model")) = step.with().get("field").and_then(|v| v.as_str()) {
                    found.push((i, field));
                }
            }
            _ => {}
        }
    }
    found
}

/// Every `action-finish-creating` pressed on an action made on the spot that no step has gone into.
///
/// **What `insert-box` makes by a `name` is born empty**, and finishing it is its first save, which
/// an action with no step is refused. So the steps put in with `add-step` are counted from the press
/// that made it, less those taken out with `remove-step`, and the count is let go of once the action
/// is finished, given up, or left by another tab or automation. Only a step put in on this screen
/// is counted: what a road declares or joins after it does not make a step.
fn finishing_an_empty_action(steps: &[Step]) -> Vec<usize> {
    let mut making: Option<usize> = None;
    let mut found = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        if step.domain() != Domain::Automation {
            continue;
        }
        match step.op() {
            "insert-box" if step.with().contains_key("name") => making = Some(0),
            "add-step" => making = making.map(|n| n + 1),
            "remove-step" => making = making.map(|n| n.saturating_sub(1)),
            "action-finish-creating" => {
                if making == Some(0) {
                    found.push(i);
                }
                making = None;
            }
            "action-abandon" | "screen" | "open" => making = None,
            _ => {}
        }
    }
    found
}

/// Where the files a road copies into its world are kept when nobody says otherwise, resolved
/// against this crate so it is the same folder whatever the CWD.
///
/// It is answered here rather than beside the driver that reads from it, because the lint below has
/// to look in the very folder the run will: two answers to "where are the fixtures" is how a road
/// comes to name one that is not there and nothing says so until release day.
pub fn fixtures_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent() // verification/
        .map(|p| p.join("fixtures"))
        .unwrap_or_else(|| std::path::PathBuf::from("fixtures"))
}

/// Every fixture this scenario names that is not in `dir`.
///
/// **The one check in the lint that touches the disk**, and the reason it is not in
/// [`Scenario::validate`] with the rest: validate answers about the text of a road, and this asks
/// the filesystem. It is worth the exception because nothing else asks — `cargo test` and `--print`
/// both read a road without ever fetching what it copies, so a `from:` naming nothing is green
/// everywhere until the pre-distribution run walks it for real and stops.
fn missing_fixtures(scenario: &Scenario, dir: &Path) -> Vec<ValidationError> {
    let mut errs = Vec::new();
    let mut look = |driver: Option<Driver>, steps: &[Step]| {
        for (i, step) in steps.iter().enumerate() {
            if step.domain() != Domain::Repo || step.op() != "copy-fixture" {
                continue;
            }
            let Some(from) = step.with().get("from").and_then(|v| v.as_str()) else { continue };
            if dir.join(from).is_file() {
                continue;
            }
            errs.push(ValidationError {
                driver,
                step: Some(i),
                message: format!(
                    "there is no fixture at `{from}` — the path is read from {}",
                    dir.display()
                ),
            });
        }
    };
    look(None, &scenario.given);
    for driver in Driver::ALL {
        look(Some(driver), scenario.steps(driver));
    }
    errs
}

/// Load and validate in one call — the check a `lint` run performs on each file.
///
/// `fixtures` is the folder the run standing behind this lint will copy from; `None` is
/// [`fixtures_dir`], this repository's own. A caller that takes the folder on its own command line
/// hands the same value here, and the argument is what asks it to: the screen harness runs inside a
/// VM and copies from a folder in the guest, while this crate's compile-time path names nothing
/// there — so a lint left to answer for itself turns away every road that copies a file, and the
/// run never starts.
pub fn lint_file(path: impl AsRef<Path>, fixtures: Option<&Path>) -> Result<Scenario, Vec<String>> {
    let scenario = load_file(path).map_err(|e| vec![e.to_string()])?;
    let mut errs = scenario.validate().err().unwrap_or_default();
    // Only once the road itself reads: a `copy-fixture` whose op or args are wrong has already been
    // named, and a second line about the file it points at would be noise on top of the real fault.
    if errs.is_empty() {
        let dir = fixtures.map(Path::to_path_buf).unwrap_or_else(fixtures_dir);
        errs = missing_fixtures(&scenario, &dir);
    }
    if errs.is_empty() {
        Ok(scenario)
    } else {
        Err(errs.into_iter().map(|e| e.to_string()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
id: sample
title: A task assigned to me-ai surfaces in the me-ai listing
steps_cli:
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

    #[test]
    fn good_scenario_loads_and_validates() {
        let s = load_str(GOOD).expect("parses");
        s.validate().expect("valid");
        assert_eq!(s.steps(Driver::Cli).len(), 3);
    }

    /// A road that says which window it is walked in — the one thing a screen driver needs once an
    /// app draws more than one, and the one thing the other drivers have no use for.
    #[test]
    fn a_screen_road_may_say_which_window_a_step_is_walked_in() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: task
    op: narrowing-shut
    window: "Amenbo — Terminal"
"#;
        let s = load_str(yaml).expect("parses");
        s.validate().expect("valid");
        assert_eq!(s.steps(Driver::Gui)[0].window(), Some("Amenbo — Terminal"));
    }

    /// Written on the wrong road it is a road filed under the wrong key, and the loader says so
    /// rather than reading past it: a terminal has no windows to stand in front of, and a premise
    /// stands its world up before anything is drawn at all.
    #[test]
    fn a_window_off_the_screen_road_is_rejected() {
        for (key, step) in [
            ("steps_cli", "  - type: assert\n    domain: task\n    op: narrowing-shut\n    window: \"Amenbo\"\n"),
            ("given", "  - type: action\n    domain: project\n    op: create\n    with: { name: P }\n    window: \"Amenbo\"\n"),
        ] {
            let yaml = format!("id: x\ntitle: y\nsteps_gui:\n  - type: assert\n    domain: task\n    op: narrowing-shut\n{key}:\n{step}");
            let s = load_str(&yaml).expect("parses");
            let errs = s.validate().expect_err("the window is refused");
            assert!(
                errs.iter().any(|e| e.message.contains("belongs on `steps_gui`")),
                "{key}: {errs:?}"
            );
        }
    }

    /// A window is named by the title drawn in its bar, and no window is called nothing.
    #[test]
    fn an_empty_window_name_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: assert
    domain: task
    op: narrowing-shut
    window: "  "
"#;
        let s = load_str(yaml).expect("parses");
        let errs = s.validate().expect_err("an empty title is refused");
        assert!(errs.iter().any(|e| e.message.contains("cannot be empty")), "{errs:?}");
    }

    /// The road that reads right and cannot be walked: a Markdown file is drawn as what its text
    /// says, so there is no editor to click into until the switch beside the name is pressed.
    #[test]
    fn typing_into_a_markdown_file_still_drawn_as_markdown_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: files
    op: open
    with: { name: watering.md, section: tree }
  - type: action
    domain: files
    op: edit
    with: { types: SCENARIO a line }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("`show-as`") && e.step == Some(1)),
            "{errs:?}"
        );
    }

    /// And the three ways it is not a fault: the switch pressed, a file that has only one form to
    /// be drawn in, and the draft page, which is written on rather than read.
    #[test]
    fn the_text_on_the_screen_leaves_the_typing_alone() {
        for road in [
            "  - type: action\n    domain: files\n    op: open\n    with: { name: watering.md, section: tree }\n  - type: action\n    domain: files\n    op: show-as\n    with: { form: source }\n",
            "  - type: action\n    domain: files\n    op: open\n    with: { name: watering.txt, section: tree }\n",
            "  - type: action\n    domain: files\n    op: tab\n",
        ] {
            let yaml = format!(
                "id: x\ntitle: y\nsteps_gui:\n{road}  - type: action\n    domain: files\n    op: edit\n    with: {{ types: SCENARIO a line }}\n"
            );
            load_str(&yaml).unwrap().validate().expect("the text is on the screen");
        }
    }

    /// The action and the automation the roads below open, named the way a road names them.
    const WORLD: &str = "given:\n  - { type: action, domain: automation, op: action-add, with: { name: take }, as: take }\n  - { type: action, domain: automation, op: create, with: { name: Morning round }, as: auto }\n";

    /// The road that read the model a step names off the step's panel inside its action. That panel
    /// has had no row for who carries a step out since the agent and the model became the placement's,
    /// so the road reads right and stops in front of the screen.
    #[test]
    fn reading_who_carries_a_step_out_inside_an_action_is_rejected() {
        for (open, field) in [
            ("op: action-open\n    with: { target: take }", "model"),
            ("op: action-make\n    with: { name: Triage }", "agent"),
            ("op: open-placed", "model"),
            ("op: press-reason\n    with: { reason: open_exit, box: claim, opens: take }", "agent"),
        ] {
            let yaml = format!(
                "id: x\ntitle: y\n{WORLD}steps_gui:\n  - type: action\n    domain: automation\n    {open}\n  - type: action\n    domain: automation\n    op: pick-box\n    with: {{ name: claim }}\n  - type: assert\n    domain: automation\n    op: panel-shows\n    with: {{ field: {field}, value: scenario-model-09 }}\n"
            );
            let errs = load_str(&yaml).unwrap().validate().expect_err("the row is not drawn");
            assert!(
                errs.iter().any(|e| e.step == Some(2) && e.message.contains(&format!("no `{field}` row"))),
                "{open}: {errs:?}"
            );
        }
    }

    /// And the same rows read where they are drawn: on the automation's panel, once the road has left
    /// the action for it — and the action's other rows, read inside it.
    #[test]
    fn who_carries_a_step_out_is_read_on_the_automation() {
        for road in [
            "  - type: action\n    domain: automation\n    op: open\n    with: { target: auto }\n  - type: action\n    domain: automation\n    op: pick-box\n    with: { name: take }\n  - type: assert\n    domain: automation\n    op: panel-shows\n    with: { field: model, value: scenario-model-09 }\n",
            "  - type: action\n    domain: automation\n    op: action-open\n    with: { target: take }\n  - type: action\n    domain: automation\n    op: screen\n    with: { tab: automations }\n  - type: action\n    domain: automation\n    op: open\n    with: { target: auto }\n  - type: assert\n    domain: automation\n    op: panel-shows\n    with: { field: agent }\n",
            "  - type: action\n    domain: automation\n    op: open-placed\n  - type: action\n    domain: automation\n    op: action-back\n  - type: action\n    domain: automation\n    op: panel-set\n    with: { field: model, value: scenario-model-01 }\n",
            "  - type: action\n    domain: automation\n    op: action-open\n    with: { target: take }\n  - type: assert\n    domain: automation\n    op: panel-shows\n    with: { field: prompt, value: take the next task }\n",
        ] {
            let yaml = format!("id: x\ntitle: y\n{WORLD}steps_gui:\n{road}");
            load_str(&yaml).unwrap().validate().unwrap_or_else(|errs| panic!("{road}: {errs:?}"));
        }
    }

    /// The road that made an action on a line and finished it with nothing in it. Finishing is the
    /// action's first save, and one with no step is refused it, so the build screen stays in front and
    /// the road reads the picture behind it.
    #[test]
    fn finishing_an_action_made_with_no_step_is_rejected() {
        for between in [
            "",
            "  - type: action\n    domain: automation\n    op: add-step\n    with: { name: write, prompt: write the draft }\n  - type: action\n    domain: automation\n    op: remove-step\n",
        ] {
            let yaml = format!(
                "id: x\ntitle: y\n{WORLD}steps_gui:\n  - type: action\n    domain: automation\n    op: open\n    with: {{ target: auto }}\n  - type: action\n    domain: automation\n    op: insert-box\n    with: {{ after: take, exit: got one, name: work }}\n{between}  - type: action\n    domain: automation\n    op: action-finish-creating\n"
            );
            let errs = load_str(&yaml).unwrap().validate().expect_err("an empty action is not saved");
            let at = if between.is_empty() { 2 } else { 4 };
            assert!(
                errs.iter().any(|e| e.step == Some(at) && e.message.contains("`add-step`")),
                "{between}: {errs:?}"
            );
        }
    }

    /// And the roads that close it the ways that go through: a step put in before the finish, the
    /// action given up instead, and one picked off the library, which was saved before it was placed.
    #[test]
    fn an_action_finished_with_a_step_in_it_is_let_through() {
        for road in [
            "  - type: action\n    domain: automation\n    op: insert-box\n    with: { after: take, exit: got one, name: work }\n  - type: action\n    domain: automation\n    op: add-step\n    with: { name: write, prompt: write the draft }\n  - type: action\n    domain: automation\n    op: pick-box\n    with: { name: write }\n  - type: action\n    domain: automation\n    op: set-next\n    with: { ends: exit }\n  - type: action\n    domain: automation\n    op: action-finish-creating\n",
            "  - type: action\n    domain: automation\n    op: insert-box\n    with: { after: take, exit: got one, name: work }\n  - type: action\n    domain: automation\n    op: action-abandon\n",
            "  - type: action\n    domain: automation\n    op: insert-box\n    with: { after: take, exit: got one, name: work }\n  - type: action\n    domain: automation\n    op: add-step\n    with: { name: write, prompt: write the draft }\n  - type: action\n    domain: automation\n    op: action-finish-creating\n  - type: action\n    domain: automation\n    op: insert-box\n    with: { after: work, exit: done, action: take }\n",
        ] {
            let yaml = format!(
                "id: x\ntitle: y\n{WORLD}steps_gui:\n  - type: action\n    domain: automation\n    op: open\n    with: {{ target: auto }}\n{road}"
            );
            load_str(&yaml).unwrap().validate().unwrap_or_else(|errs| panic!("{road}: {errs:?}"));
        }
    }

    /// The table of who carries each step out is read by a column of two, and its ● is a yes or a no.
    #[test]
    fn a_carrier_cell_names_its_column_and_its_mark_as_a_boolean() {
        let road = |with: &str| {
            format!("id: x\ntitle: y\nsteps_gui:\n  - type: assert\n    domain: automation\n    op: carrier-shows\n    with: {with}\n")
        };
        load_str(&road("{ step: write, field: agent, value: Claude Code, marked: false }"))
            .unwrap()
            .validate()
            .expect("a cell read");
        for (with, says) in [
            ("{ step: write, field: prompt, value: x }", "`agent` or `model`"),
            ("{ step: write, field: agent, marked: yes please }", "`marked` must be a boolean"),
            ("{ field: agent }", "step"),
        ] {
            let errs = load_str(&road(with)).unwrap().validate().expect_err("refused");
            assert!(errs.iter().any(|e| e.message.contains(says)), "{with}: {errs:?}");
        }
    }

    /// And the keeping is walkable in either form. The text a person typed is caught on the way off
    /// the editor and the rendering is drawn from it, so the offer stands over the same text whether
    /// the file is showing as what it says or as what it is.
    #[test]
    fn saving_a_markdown_file_drawn_as_markdown_is_walkable() {
        let yaml = r#"
id: x
title: y
steps_gui:
  - type: action
    domain: files
    op: open
    with: { name: watering.md, section: tree }
  - type: action
    domain: files
    op: show-as
    with: { form: source }
  - type: action
    domain: files
    op: edit
    with: { types: SCENARIO a line }
  - type: action
    domain: files
    op: show-as
    with: { form: rendered }
  - type: action
    domain: files
    op: save
"#;
        load_str(yaml).unwrap().validate().expect("the save stands in both forms");
    }

    #[test]
    fn pressable_is_read_of_one_reason_that_is_there() {
        let no_reason = r#"
id: x
title: y
steps_gui:
  - { type: assert, domain: automation, op: launch, with: { ready: false, pressable: false } }
"#;
        let errs = load_str(no_reason).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("needs the `reason`")));
        let absent = r#"
id: x
title: y
steps_gui:
  - { type: assert, domain: automation, op: launch, with: { ready: false, reason: no_steps, pressable: false, present: false } }
"#;
        let errs = load_str(absent).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("`present: false` says it is not")));
    }

    #[test]
    fn unknown_key_is_a_parse_error() {
        let yaml = "id: x\ntitle: y\nbogus: 1\nsteps_cli: []\n";
        assert!(load_str(yaml).is_err());
    }

    #[test]
    fn unknown_op_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: frobnicate
    with: { title: T }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("unknown action op")));
    }

    #[test]
    fn dangling_target_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: assign
    with: { target: ghost, assignee: me-ai }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("does not resolve")));
    }

    /// An op that joins two objects is checked on both sides: the second reference is as easy to
    /// mistype as the first, and a driver would only meet it as a binding that was never produced.
    #[test]
    fn a_dangling_second_reference_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: decision
    op: create
    with: { title: D }
    as: rec
  - type: action
    domain: decision
    op: link
    with: { target: rec, task: ghost }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("`task: ghost` does not resolve")));
    }

    /// The query is one thing written two ways, and a step names one of them. Neither is `required`
    /// on its own, so this is the check that keeps a road from asking for nothing — or from asking
    /// for two things and leaving the driver to pick.
    #[test]
    fn a_search_step_names_one_query_and_not_two_or_none() {
        let road = |with: &str| {
            format!(
                "id: x\ntitle: y\nsteps_cli:\n  - type: action\n    domain: task\n    op: create\n    with: {{ title: T }}\n    as: seed\n  - type: assert\n    domain: task\n    op: found\n    with: {{ target: seed, {with} }}\n"
            )
        };
        let errs = |with: &str| {
            load_str(&road(with)).unwrap().validate().unwrap_err().iter().map(|e| e.message.clone()).collect::<Vec<_>>().join(" / ")
        };

        load_str(&road("words: SEED")).unwrap().validate().expect("words alone is a query");
        load_str(&road("number_of: seed")).unwrap().validate().expect("a record's number is the other one");
        load_str(&road("number_of: seed, spelled: hash")).unwrap().validate().expect("and it may say which shape");

        assert!(
            errs("words: SEED, number_of: seed").contains("one query written two ways"),
            "both at once leaves the driver to pick: {}", errs("words: SEED, number_of: seed")
        );
        assert!(errs("present: true").contains("the query is missing"), "neither asks for nothing");
        assert!(
            errs("words: SEED, spelled: hash").contains("belongs with `number_of`"),
            "a shape with no number is a step that meant one"
        );
        assert!(errs("number_of: seed, spelled: sideways").contains("`bare`"), "and the shapes are two");
        assert!(errs("number_of: ghost").contains("does not resolve"), "the record is a binding like any other");
    }

    /// A placement places a library action or a built-in, and a step names one of them. Neither is
    /// `required` on its own, so this is the check that keeps a road from placing nothing — or two
    /// things at once.
    #[test]
    fn a_placement_names_an_action_or_a_builtin_and_not_both_or_neither() {
        let road = |with: &str| {
            format!(
                "id: x\ntitle: y\ngiven:\n  - {{ type: action, domain: automation, op: action-add, with: {{ name: take }}, as: take }}\n  - {{ type: action, domain: automation, op: create, with: {{ name: auto }}, as: auto }}\n  - {{ type: action, domain: automation, op: place-add, with: {{ target: auto, {with} }} }}\nsteps_cli:\n  - {{ type: assert, domain: automation, op: run, with: {{ status: running }} }}\n"
            )
        };
        let errs = |with: &str| {
            load_str(&road(with)).unwrap().validate().unwrap_err().iter().map(|e| e.message.clone()).collect::<Vec<_>>().join(" / ")
        };

        load_str(&road("action: take")).unwrap().validate().expect("a library action alone is a placement");
        load_str(&road("builtin: take_task")).unwrap().validate().expect("a built-in's key is the other one");

        assert!(
            errs("action: take, builtin: take_task").contains("not both"),
            "both at once leaves the driver to pick: {}", errs("action: take, builtin: take_task")
        );
        assert!(errs("name: nothing").contains("what is placed is missing"), "neither places nothing");
        assert!(errs("action: ghost").contains("does not resolve"), "an action is a binding like any other");
    }

    /// A step runs a prompt or, as a script step, a program, and a road names one of them. Neither is
    /// `required` on its own, so this is the check that keeps a road from building a step that runs
    /// nothing — or both — and from handing a prompt the arguments only a program takes.
    #[test]
    fn a_step_runs_a_prompt_or_a_program_and_not_both_or_neither() {
        let road = |with: &str| {
            format!(
                "id: x\ntitle: y\ngiven:\n  - {{ type: action, domain: automation, op: action-add, with: {{ name: take }}, as: take }}\n  - {{ type: action, domain: automation, op: step-add, with: {{ target: take, name: look, {with} }} }}\nsteps_cli:\n  - {{ type: assert, domain: automation, op: run, with: {{ status: running }} }}\n"
            )
        };
        let errs = |with: &str| {
            load_str(&road(with)).unwrap().validate().unwrap_err().iter().map(|e| e.message.clone()).collect::<Vec<_>>().join(" / ")
        };

        load_str(&road("prompt: look")).unwrap().validate().expect("a prompt alone is a step");
        load_str(&road("program_at: script/leave-by.sh, args: [leave, \"3\"], timeout_minutes: 1"))
            .unwrap()
            .validate()
            .expect("a program with its arguments is the other one");

        assert!(errs("prompt: look, program_at: script/leave-by.sh").contains("not both"), "both at once runs two things");
        assert!(errs("work_dir_ref: here").contains("what the step runs is missing"), "neither runs nothing");
        assert!(errs("prompt: look, args: [leave]").contains("belongs with `program_at`"), "a prompt takes no arguments");
        assert!(errs("program_at: script/leave-by.sh, args: [leave, 3]").contains("a list of strings"), "an argument is a word");
        assert!(errs("program_at: script/leave-by.sh, timeout_minutes: soon").contains("whole number"), "a timeout is minutes");
    }

    /// A number written into one record's text is how a road shows that a number is still asked as a
    /// word: the store issues it, so there is no other way for a scenario to put one record's number
    /// inside another's. It needs text to land in, and the record it names is a binding like any other.
    #[test]
    fn a_number_written_into_text_needs_text_to_land_in() {
        let road = |with: &str| {
            format!(
                "id: x\ntitle: y\nsteps_cli:\n  - type: action\n    domain: task\n    op: create\n    with: {{ title: T }}\n    as: seed\n  - type: action\n    domain: task\n    op: update\n    with: {{ target: seed, {with} }}\n"
            )
        };
        let errs = |with: &str| {
            load_str(&road(with)).unwrap().validate().unwrap_err().iter().map(|e| e.message.clone()).collect::<Vec<_>>().join(" / ")
        };

        load_str(&road("notes: SEE, mentions: seed")).unwrap().validate().expect("notes is text to land in");
        load_str(&road("title: SEE, mentions: seed")).unwrap().validate().expect("and so is a title");

        assert!(
            errs("due: today, mentions: seed").contains("needs a `notes` or a `title`"),
            "a day is not text: {}", errs("due: today, mentions: seed")
        );
        assert!(errs("notes: SEE, mentions: ghost").contains("does not resolve"), "the record is a binding");
    }

    #[test]
    fn missing_required_arg_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: {}
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("missing required arg `title`")));
    }

    /// The case that bit: a SHA of nothing but digits is a number to YAML, and the lint used to
    /// pass it straight through to a run that could only fail on it.
    #[test]
    fn an_arg_that_must_be_a_word_is_rejected_as_a_number() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: t
  - type: action
    domain: task
    op: commit-add
    with: { target: t, sha: 4011201120112011201120112011201120112011 }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message == "`sha` must be a string"));
    }

    /// The check is on the value's type, not on the key being there: an op's optional words are
    /// only judged when a step carries them.
    #[test]
    fn an_absent_optional_word_is_not_a_problem() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: t
  - type: assert
    domain: task
    op: activity
    with: { target: t }
"#;
        load_str(yaml).unwrap().validate().expect("valid");
    }

    #[test]
    fn binding_on_a_non_producing_op_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: a
  - type: action
    domain: task
    op: assign
    with: { target: a, assignee: me-ai }
    as: b
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("does not produce a binding")));
    }

    /// A scenario that writes only a CLI road is run by the CLI alone. There is nothing else to
    /// read: the steps are the declaration.
    #[test]
    fn a_scenario_with_only_a_cli_road_runs_on_the_cli_alone() {
        let s = load_str(GOOD).expect("parses");
        assert!(s.runs_on(Driver::Cli));
        assert!(!s.runs_on(Driver::Gui), "the screen walks a road, or it is not asked to");
        assert_eq!(s.driver_tokens(), vec!["cli"]);
    }

    #[test]
    fn a_road_for_each_driver_puts_both_on_it() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
"#;
        let s = load_str(yaml).expect("parses");
        s.validate().expect("valid");
        assert!(s.runs_on(Driver::Cli) && s.runs_on(Driver::Gui));
        assert_eq!(s.driver_tokens(), vec!["cli", "gui"]);
    }

    /// A road belongs to the driver that walks it, so a binding does not cross between the two —
    /// the step that would read it is in a run the other list was never part of.
    #[test]
    fn a_binding_does_not_cross_from_one_road_to_the_other() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: seed
steps_gui:
  - type: action
    domain: task
    op: assign
    with: { target: seed, assignee: me-ai }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.to_string()
            == "steps_gui step 1: `target: seed` does not resolve to an earlier `as:` binding"));
    }

    /// A row of the automation panel is its words or a box to tick, and a write says which.
    #[test]
    fn a_panel_row_is_written_by_its_words_or_its_box_and_never_both() {
        let road = |with: &str| {
            format!("id: x\ntitle: y\nsteps_gui:\n  - {{ type: action, domain: automation, op: panel-set, with: {with} }}\n")
        };
        let errs = |with: &str| load_str(&road(with)).unwrap().validate().unwrap_err();
        assert!(load_str(&road("{ field: task_notes, on: false }")).unwrap().validate().is_ok());
        assert!(errs("{ field: history }").iter().any(|e| e.message.contains("naming neither")));
        assert!(errs("{ field: history, value: x, on: true }").iter().any(|e| e.message.contains("not both")));
        assert!(errs("{ field: history, on: yes }").iter().any(|e| e.message.contains("`on` must be a boolean")));
    }

    /// A start that waits opens no run: it binds nothing and is not refused, and its launch's pane is
    /// read by the automation.
    #[test]
    fn a_start_that_waits_binds_nothing_and_is_not_refused() {
        let road = |start: &str| {
            format!(
                "id: x\ntitle: y\ngiven:\n  - {{ type: action, domain: automation, op: create, with: {{ name: a }}, as: auto }}\nsteps_gui:\n  - {start}\n  - {{ type: assert, domain: automation, op: launch-pane, with: {{ target: auto }} }}\n"
            )
        };
        let errs = |start: &str| load_str(&road(start)).unwrap().validate().unwrap_err();
        assert!(load_str(&road("{ type: action, domain: automation, op: start, with: { target: auto, waits: true } }"))
            .unwrap()
            .validate()
            .is_ok());
        assert!(errs("{ type: action, domain: automation, op: start, with: { target: auto, waits: true }, as: run }")
            .iter()
            .any(|e| e.message.contains("binds nothing")));
        assert!(errs("{ type: action, domain: automation, op: start, with: { target: auto, waits: true, refused: x } }")
            .iter()
            .any(|e| e.message.contains("two different answers")));
        assert!(errs("{ type: action, domain: automation, op: start, with: { target: auto, waits: yes } }")
            .iter()
            .any(|e| e.message.contains("`waits` must be a boolean")));
    }

    #[test]
    fn a_steps_key_outside_the_two_is_a_parse_error() {
        let yaml = format!("steps_tui: []{GOOD}");
        assert!(load_str(&yaml).is_err(), "an unknown driver is a typo, not an extension point");
    }

    #[test]
    fn a_scenario_with_no_road_at_all_is_rejected() {
        let errs = load_str("id: x\ntitle: y\n").unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("no steps")));
    }

    /// The file a `store` action writes is named back through the one binding namespace every
    /// other result uses, so an archive named at the wrong step is caught here and not by a driver
    /// looking for a file nobody wrote.
    #[test]
    fn a_store_action_binds_the_file_it_wrote() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: store
    op: backup
    as: snapshot
  - type: action
    domain: store
    op: restore
    with: { target: snapshot }
  - type: assert
    domain: store
    op: snapshot
    with: { target: snapshot, present: true }
"#;
        load_str(yaml).unwrap().validate().expect("valid");
    }

    #[test]
    fn restoring_an_archive_nobody_wrote_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: store
    op: restore
    with: { target: snapshot }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("does not resolve")));
    }

    /// `ok` is the verdict a check is expected to report, so a string that merely reads like one
    /// ("true") is a scenario bug rather than something a driver should interpret.
    #[test]
    fn a_non_boolean_verdict_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: assert
    domain: store
    op: doctor
    with: { ok: "yes" }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("`ok` must be a boolean")));
    }

    /// The refusal vocabulary: an action may declare that Amenbo will turn it away, and the code it
    /// will be turned away with. The op and its args are the ordinary ones — what is under test is
    /// the guard in front of them, not a second spelling of the command.
    #[test]
    fn an_action_may_declare_the_refusal_it_expects() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    as: held
  - type: action
    domain: task
    op: status
    with: { target: held, status: in_progress }
  - type: action
    domain: task
    op: status
    with: { target: held, status: in_progress, refused: already_reserved }
"#;
        load_str(yaml).unwrap().validate().expect("valid");
    }

    /// The mistake this guards is not a typo: `refused` is spelled correctly, one level out from
    /// where the driver reads it. Dropped, the step ran as an ordinary one and the road passed a
    /// guard it never reached.
    #[test]
    fn a_refusal_written_outside_with_is_a_parse_error() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T }
    refused: already_reserved
"#;
        let e = load_str(yaml).unwrap_err().to_string();
        assert!(e.contains("`refused`"), "the key is named: {e}");
        assert!(e.contains("`with:`"), "and so is where it belongs: {e}");
    }

    #[test]
    fn a_stray_key_on_an_assert_is_a_parse_error() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: assert
    domain: task
    op: found
    with: { title: T }
    as: held
"#;
        let e = load_str(yaml).unwrap_err().to_string();
        assert!(e.contains("`as`"), "an assert produces nothing to bind: {e}");
    }

    /// The code is the whole of it: a refusal on some other ground is a different guard, so the
    /// arg has to name one rather than merely saying that something went wrong.
    #[test]
    fn a_refusal_without_a_code_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T, refused: true }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("must be the error code")));
    }

    #[test]
    fn a_refusal_declared_on_an_assert_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: assert
    domain: store
    op: doctor
    with: { ok: true, refused: already_reserved }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("belongs on an action")));
    }

    /// A binding on a refused op would name something that was never made — and every later step
    /// reading it would be asserting about a task the store does not hold.
    #[test]
    fn binding_a_refused_op_is_rejected() {
        let yaml = r#"
id: x
title: y
steps_cli:
  - type: action
    domain: task
    op: create
    with: { title: T, refused: out_of_reach }
    as: ghost
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("produces nothing")));
    }

    /// Written out and left empty is the same as never written: a road with nothing on it is not
    /// one, whichever way the file says so.
    #[test]
    fn roads_written_out_but_empty_are_rejected() {
        let s = load_str("id: x\ntitle: y\nsteps_cli: []\nsteps_gui: []\n").unwrap();
        let errs = s.validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("no steps")));
    }

    const WITH_PREMISE: &str = r#"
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
  - type: assert
    domain: task
    op: listed
    with: { filter: "status:todo", target: seed, present: true }
"#;

    /// What the premise stands up is named by the road that walks afterwards — that is the whole
    /// point of writing it down rather than leaving it to whoever prepares the screen.
    #[test]
    fn a_road_names_what_the_premise_stood_up() {
        let s = load_str(WITH_PREMISE).expect("parses");
        s.validate().expect("valid");
        assert_eq!(s.given.len(), 2);
    }

    /// The premise's names reach **both** roads, unlike a road's own: the world is the scenario's,
    /// and each road walks from it.
    #[test]
    fn both_roads_stand_on_the_premise() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
steps_cli:
  - type: action
    domain: task
    op: assign
    with: { target: seed, assignee: me-ai }
steps_gui:
  - type: action
    domain: task
    op: assign
    with: { target: seed, assignee: me-ai }
"#;
        load_str(yaml).unwrap().validate().expect("valid");
    }

    /// A premise proves nothing — it is the state a road starts from. An assert written there would
    /// be a verdict nobody reads, since no driver reports on the world it stood up.
    #[test]
    fn an_assert_in_the_premise_is_rejected() {
        let yaml = r#"
id: x
title: y
given:
  - type: assert
    domain: task
    op: listed
    with: { filter: "status:todo", present: true }
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("takes actions alone")));
    }

    /// The line the premise cannot cross: a screen's own move is what the road is watching, so a
    /// premise that carried it out would leave the road proving something already done.
    #[test]
    fn a_screen_move_cannot_stand_in_the_premise() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: folder
    op: open-existing-card
    with: { dir: shared }
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("cannot stand a world up")));
    }

    /// The world a road about a first-time reader's screen opens on: a device with nothing raised on
    /// it. The driver raises a project to have somewhere to file a premise, so this is the one world
    /// a scenario cannot arrive at by declaring records — it declares the absence of them instead.
    #[test]
    fn a_premise_may_take_the_device_back_to_nothing_raised_on_it() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: store
    op: nothing-raised
steps_gui:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
"#;
        load_str(yaml).unwrap().validate().expect("a premise may empty the device");
    }

    /// A refusal leaves nothing standing, so it cannot be a premise: a driver that seeded one would
    /// hand the road an empty world and report having prepared it.
    #[test]
    fn a_refusal_cannot_be_a_premise() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: T, refused: out_of_reach }
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("nothing stands up")));
    }

    /// The store taken back to the shape an older build wrote stands last in the premise. Every
    /// other premise op is carried out with the shipped CLI, and a CLI that opens the store migrates
    /// it — so a step after this one converts the older shape away before the app is ever launched
    /// at it, and the road goes green having watched nothing.
    #[test]
    fn the_older_shape_is_written_after_the_world_it_belongs_to() {
        let good = r#"
id: x
title: y
given:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
    as: greenhouse
  - type: action
    domain: store
    op: held-at-a-split
    with: { project: greenhouse, count: 2, panes: 2 }
steps_gui:
  - type: assert
    domain: workspace
    op: pane-size
    with: { size: half }
"#;
        load_str(good).unwrap().validate().expect("the older shape written last");

        let bad = r#"
id: x
title: y
given:
  - type: action
    domain: project
    op: create
    with: { name: Greenhouse }
    as: greenhouse
  - type: action
    domain: store
    op: held-at-a-split
    with: { project: greenhouse, count: 2, panes: 2 }
  - type: action
    domain: task
    op: create
    with: { title: SEED }
steps_gui:
  - type: assert
    domain: workspace
    op: pane-size
    with: { size: half }
"#;
        let errs = load_str(bad).unwrap().validate().unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("held-at-a-split") && e.step == Some(2)),
            "the step that would undo it is the one named: {errs:?}"
        );
    }

    /// A premise is not a road. A file carrying a world and no way through it is walked by nobody,
    /// which is the same rot an empty road is refused for.
    #[test]
    fn a_premise_alone_is_not_a_road() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: create
    with: { title: SEED }
    as: seed
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.message.contains("no steps")));
    }

    /// A problem in the premise is reported as the premise's, not as some road's step: the two lists
    /// number from one apiece, and a reader fixing it has to be told which file section to open.
    #[test]
    fn a_premise_problem_names_the_premise() {
        let yaml = r#"
id: x
title: y
given:
  - type: action
    domain: task
    op: assign
    with: { target: ghost, assignee: me-ai }
steps_gui:
  - type: action
    domain: task
    op: create
    with: { title: T }
"#;
        let errs = load_str(yaml).unwrap().validate().unwrap_err();
        assert!(errs.iter().any(|e| e.to_string().starts_with("given step 1:")), "{errs:?}");
    }

    /// The kind a binding carries, and the spelling it turns into. A driver that got this backwards
    /// would file a decision onto whatever task happens to carry the same digits — and be told
    /// nothing, both refs resolving to a live row. The domains that bind neither answer `None`
    /// rather than falling through to a default.
    #[test]
    fn a_binding_is_spelled_by_the_kind_the_domain_binds() {
        assert_eq!(BoundKind::of_domain(Domain::Task), Some(BoundKind::Task));
        assert_eq!(BoundKind::of_domain(Domain::Decision), Some(BoundKind::Decision));
        assert_eq!(BoundKind::of_domain(Domain::Project), None);
        assert_eq!(BoundKind::of_domain(Domain::Attachment), None);
        assert_eq!(BoundKind::Task.spell(42), "AMB-T-42");
        assert_eq!(BoundKind::Decision.spell(42), "AMB-D-42");
        assert_eq!(BoundKind::Task.noun(), "task");
        assert_eq!(BoundKind::Decision.noun(), "decision");
    }
}
