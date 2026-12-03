//! Being told what changed in the folder, rather than going to look (`AMB-T-3604`).
//!
//! The file face asked a walk whenever it could think of a reason to (`crate::folder`), which is a
//! guess about when a person is looking and a walk they pay for whether or not anything moved. Here
//! the kernel does the waking, and the face is told.
//!
//! **Four things make this different from watching a store directory** ([`crate::store_watch`]),
//! which watches one folder that holds a handful of files:
//!
//! 1. **How many watches a folder takes is the OS's answer, not this module's** (`AMB-D-779`).
//!    macOS and Windows can cover a whole tree with one, so a folder gets exactly one; Linux has no
//!    such thing — asking for a recursive watch there walks the tree and adds one per folder anyway
//!    — so the pruned list of folders is watched one by one, as it always was. Neither side is a
//!    preference. FSEvents stops at 4,096 paths per stream and `notify` 8.2 answered `Ok` past it
//!    without ever firing again, and one repository of 3,760 folders is already inside the last few
//!    hundred of that (`AMB-T-3752` measured where the silence starts). Recursion on Linux
//!    instead costs 76 times as many inotify watches as the pruned list does, out of a supply
//!    counted per user and shared with whatever editor the reader has open.
//! 2. **What the events say is read for where, never for what.** macOS calls an append a `Create`,
//!    so new, changed and gone cannot be told apart from the event kind — and none of the three
//!    would be trustworthy anyway on a burst that arrived out of order. A wake-up still means only
//!    "something moved", and what changed is worked out by scanning again and comparing with what
//!    was held. The path is the exception: where one watch covers the tree, the kernel reports the
//!    build output the walk prunes away — 100% of what a 47-second build fired (`AMB-T-3752`) — and
//!    pruning it is now something this does on arrival rather than by declining to watch it
//!    ([`crate::folder_walk::pruned`]). Only what is *inside* the machine's folders is dropped: the
//!    tree draws `node_modules` itself, so its being made or removed is let through (`AMB-D-1039`).
//!    ⚠ That has to stay cheap: 50 µs an event took Windows from 0.1% of events missed to 69%
//!    (`AMB-T-3753`).
//! 3. **A kernel that dropped events says so, and that is not a burst to settle.** FSEvents'
//!    `MustScanSubDirs` and inotify's `Q_OVERFLOW` do not mean "something moved" but "what moved is
//!    not known", so they are not held back for the quiet that follows: nothing arriving after can
//!    make the answer any less unknown. Windows sends no such signal at all, which is why nothing
//!    here waits for one.
//! 4. **A watch that could not be installed is said out loud, and separately from a folder too big
//!    to walk.** The kernel's watch limit is per user (inotify's `max_user_watches`), and hitting
//!    it does not stop the ones already installed: the answer is a real but partial watch, and a
//!    face that drew it as a whole one would be telling the reader that nothing has changed in the
//!    half nobody is looking at. A walk that stopped at its own cap ([`crate::folder_walk::scan`])
//!    leaves the same half unwatched for a different reason, and the two are carried apart
//!    (`AMB-D-778`): one is answered by pointing the app at less, the other by giving the machine
//!    more watches, and one sentence covering both sends the reader down neither road.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use tauri::Emitter as _;

use crate::dto::FolderChangesDto;
use crate::error::CmdError;

/// How long to wait for quiet before scanning again. One write fires three or four events (the
/// file, its directory, an editor's temporary file and the rename over it), and a formatter or a
/// build fires them in bursts — so the scan is what the burst costs, once.
const DEBOUNCE: Duration = Duration::from_millis(400);

/// How often the thread looks up from waiting to ask whether it is still wanted. Nothing depends on
/// this being short: it is how long the thread outlives the face that asked for it, not how long a
/// change takes to arrive.
const HEARTBEAT: Duration = Duration::from_millis(500);

/// The event the webview listens for. What it carries is that the folder moved and nothing about
/// how: the face goes and asks — the tree for the names, git for the colour beside them — so a list
/// sent along would be a second copy of the truth to keep in step with the disk's (`AMB-D-785`).
const CHANGED_EVENT: &str = "folder://changed";

/// Whether one watch covers everything under the folder it is put on. The line four other products
/// draw, in the spelling Zed writes it in (`AMB-T-3752`, `AMB-D-779`); the reasoning is at the top.
const RECURSIVE: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// What a wake-up carries. Not which file — that is still never read (see the note at the top) —
/// only which of two things happened.
enum Wake {
    /// Something moved: under the root, or inside the repository's own directory where staging and
    /// committing write. Part of a burst, worth waiting out.
    ///
    /// **The two are one word on purpose.** Staging touches not a byte of the working tree
    /// (`AMB-T-3748` measured it), so a wake-up that told them apart would only be useful to
    /// somebody deciding whether the news is worth passing on — and that decision is not made here
    /// any more (see [`run`]).
    Moved,
    /// The kernel dropped events and is saying so. Not a burst: acted on where it lands.
    Rescan,
}

/// The watches this app has running, one per folder it was asked to watch (`AMB-D-778`).
///
/// **The key is the folder as the caller named it, not what the filesystem calls it.** Taking a
/// watch down has to work for a folder that has since been removed, and a canonical spelling is
/// something only a folder that is still there has. The fence is not weakened by that: what is
/// watched is what [`crate::folder_fence::root_of`] answered for the same name.
#[derive(Default)]
pub struct FolderWatches(Mutex<HashMap<String, Live>>);

/// Which mount of which part of which window asked for a watch: the window's own label, the name
/// the part goes by, and the count that tells one mount of it from the next ([`Live::askers`]).
type Who = (String, String, u64);

/// A watch that is up: the flag its thread reads to learn that it is not, and who it is up for.
///
/// **More than one part of one face watches the same folder.** The tree in the rail and the column
/// reading a file are both about a bound folder, and they come and go on their own — a reader who
/// closes the file they had open would otherwise take down the watch the tree is still listening
/// to, and the tree would go on drawing what the folder held at that moment with nothing left to
/// tell it otherwise (`AMB-T-4823`). So the askers are counted, and the watch comes down when the
/// last of them leaves rather than when the first one says so.
///
/// **The count in a `Who` is which mount asked, not who asked.** A part that remounts asks again
/// and lets its old mount go, and the two messages reach the host in either order: answering to
/// the name alone, the older one would take down the watch the newer one had just put up. The
/// count is the asker's own, so a window reloaded starts it again and writes over what the page
/// before it left — which is what keeps this list as short as the number of places that watch,
/// rather than as long as the number of times they have been drawn.
struct Live {
    stop: Arc<AtomicBool>,
    /// The mounts this watch is up for, by the part of the face that asked.
    askers: HashMap<(String, String), u64>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl FolderWatches {
    /// Put an asker on a folder's watch. Answers with the flag a new thread is to read, or nothing
    /// where one is already running — a second asker is one more listener, not one more walk of
    /// the tree, and every window hears what the one thread says ([`told`]).
    fn joined(&self, root: &str, who: Who) -> Option<Arc<AtomicBool>> {
        let (label, part, tag) = who;
        let mut registry = self.0.lock().expect("the watch registry");
        if let Some(live) = registry.get_mut(root) {
            live.askers.insert((label, part), tag);
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        registry.insert(
            root.to_string(),
            Live { stop: Arc::clone(&stop), askers: HashMap::from([((label, part), tag)]) },
        );
        Some(stop)
    }

    /// Take an asker off a folder's watch, and the watch down with the last of them.
    ///
    /// **A mount that has already been replaced takes nothing down.** What is up belongs to
    /// whoever asked last, and a message carrying any other count is one whose sender is gone.
    fn left(&self, root: &str, who: &Who) {
        let (label, part, tag) = who;
        let mut registry = self.0.lock().expect("the watch registry");
        let Some(live) = registry.get_mut(root) else { return };
        let named = (label.clone(), part.clone());
        if live.askers.get(&named) != Some(tag) {
            return;
        }
        live.askers.remove(&named);
        if live.askers.is_empty() {
            registry.remove(root);
        }
    }
}

/// Start watching one of a project's folders and answer with what is in it now.
///
/// Asking again for a folder that is already watched is not a second watch: the asker is written
/// down beside the one that is up, and what the thread finds is told to every window ([`told`]).
/// **Asking for a different folder adds one**, since a project's folders are drawn side by side and
/// each of them moves on its own (`AMB-D-778`).
///
/// `watcher` is the part of the face asking — the tree, the column reading a file — and `tag` is
/// which mount of it. Both come back in [`folder_unwatch`], and neither is the host's to guess:
/// the window is, which is why it is taken here rather than sent ([`Live`]).
///
/// A folder that is not there is refused here rather than answered for: what a face draws for one
/// it cannot find is a question about a folder it already knows the project is bound to. A folder
/// that goes away *while it is watched* is a different matter — that is `gone`, and it is what the
/// watch is there to notice.
///
/// **The walk is off the main thread.** A command with no `async` on it is run where the webview is
/// drawn ([`crate::agent_models`]), and the walk below covers the whole tree under the folder. A
/// project mounts its folders side by side, so the walks queue up and the window stands still for
/// the sum of them (`AMB-T-4897`). Only the walk moves: the registry below is a lock held for as
/// long as a `HashMap` takes, and it is what decides whether this asker is the one that installs —
/// a decision that has to be made where the asker still is.
#[tauri::command]
pub async fn folder_watch(
    app: tauri::AppHandle,
    window: tauri::Window,
    watches: tauri::State<'_, FolderWatches>,
    project_id: i64,
    root: String,
    watcher: String,
    tag: u64,
) -> Result<FolderChangesDto, CmdError> {
    let asked = root.clone();
    let (dir, scan) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(PathBuf, crate::folder_walk::Scan), CmdError> {
            let dir = crate::folder_fence::root_of(project_id, &asked)?;
            let scan = crate::folder_walk::scan(&dir);
            Ok((dir, scan))
        },
    )
    .await
    .map_err(|e| -> CmdError { format!("walking this folder did not finish: {e}").into() })??;
    let first = FolderChangesDto {
        root: root.clone(),
        // Nothing has been installed yet, so what is reported here is only what the walk itself hit.
        capped: scan.capped,
        unwatched: false,
        gone: false,
    };

    let Some(stop) = watches.joined(&root, (window.label().to_string(), watcher, tag)) else {
        // One is already running on this folder. The walk above is still what this asker is
        // answered with: what it wants is the folder as it stands now, not as it stood when
        // somebody else asked.
        return Ok(first);
    };

    let held = first.clone();
    std::thread::spawn(move || run(&dir, held, &stop, &|changes| told(&app, changes)));
    Ok(first)
}

/// Stop watching one folder, for the one mount that is saying so.
///
/// The face calls this for each folder each of its parts drew as that part goes away. The watch
/// itself comes down only with the last asker, and a mount that has already been replaced takes
/// nothing down ([`Live`]) — the two are what keep one part of the face from blinding another.
#[tauri::command]
pub fn folder_unwatch(
    window: tauri::Window,
    watches: tauri::State<'_, FolderWatches>,
    root: String,
    watcher: String,
    tag: u64,
) {
    watches.left(&root, &(window.label().to_string(), watcher, tag));
}

/// The thread behind one watch: install, wait, scan, tell — until the flag says the face has gone.
///
/// Where what it has to say goes is the caller's to give, and every window is where that is in the
/// app ([`told`]). Taking it as an argument is what lets the loop be run against a folder in a test
/// rather than only against a running window.
///
/// **Every wake-up that gets this far is passed on.** What used to decide it was comparing the rows
/// against the ones the face was holding, and there are no rows any more: the news *is* the news
/// (`AMB-D-785`). Nothing is lost by that — what the comparison dropped were touches that moved no
/// row, and the colour beside a row moves without a row moving, which is the case it had to be
/// excepted for anyway (`AMB-D-774`). What keeps this from being chatty is upstream: the reads and
/// the machine's own folders never reach the channel ([`handler`]), and a burst is one wake-up
/// ([`woke`]).
fn run(
    root: &Path,
    mut held: FolderChangesDto,
    stop: &AtomicBool,
    tell: &dyn Fn(&FolderChangesDto),
) {
    // Asked before the watcher is built, because what the handler lets through depends on it — and
    // asked once: a folder that becomes a repository while it is being watched is one the face
    // learns about when it next mounts, which is the same moment this thread starts again.
    let repo = crate::folder_git::repo_of(root).map(|repo| repo.git_dir);

    let (tx, rx) = std::sync::mpsc::channel::<Wake>();
    let Ok(mut watcher) = notify::recommended_watcher(handler(tx, root.to_path_buf(), repo.clone()))
    else {
        // No watcher at all. The face keeps the list it was answered with, which is true of the
        // moment it asked — and is told that this is all it will get.
        tell(&FolderChangesDto { unwatched: true, ..held });
        return;
    };

    // Where one watch covers the tree, the root is the whole of what gets watched however many
    // folders the walk found under it.
    let whole = [root.to_path_buf()];
    let mut scan = crate::folder_walk::scan(root);
    let mut watched = HashSet::new();
    let mut unwatched = install(&mut watcher, laid_over(&whole, &scan), &mut watched);
    watch_repo(&mut watcher, repo.as_deref());
    if unwatched != held.unwatched || scan.capped != held.capped {
        held.unwatched = unwatched;
        held.capped = scan.capped;
        tell(&held);
    }

    // Whether the folder is where it was. A watch does not follow it: on Windows and Linux the
    // kernel holds the folder itself, so one that is moved away keeps firing under a name that is
    // now somebody else's, and one made again where it was gets no watch at all (`AMB-T-3753`
    // measured both). So the walk is asked, not the events — and asked on every heartbeat, since a
    // folder that is not there is also a folder nothing arrives from.
    let mut present = !held.gone;

    while !stop.load(Ordering::Relaxed) {
        let awake = woke(&rx, stop);
        let here = root.is_dir();
        if !awake && here == present {
            continue;
        }
        // A folder that went away took its watches with it, the repository's among them.
        if here && !present {
            watch_repo(&mut watcher, repo.as_deref());
        }
        present = here;
        scan = crate::folder_walk::scan(root);
        // Where a folder needs a watch of its own, one made while the watch was up gets it here,
        // and one that is gone takes its watch with it — the walk is the only place either fact is
        // learned, since what the events said was never read. Where one watch covers the tree there
        // is nothing to keep up with: the list is the root, and the kernel is already inside it.
        watched.retain(|dir: &PathBuf| {
            let kept = scan.dirs.contains(dir);
            if !kept {
                let _ = watcher.unwatch(dir);
            }
            kept
        });
        // A folder that is not there is not a folder that is half watched: the walk found nothing
        // because there is nothing, and saying "some of this is unwatched" of it would send a
        // reader looking for the half that is. That holds for both halves — a walk of a folder that
        // is not there stops at nothing rather than at its cap.
        unwatched = present && install(&mut watcher, laid_over(&whole, &scan), &mut watched);

        held = FolderChangesDto {
            capped: present && scan.capped,
            unwatched,
            gone: !present,
            ..held
        };
        tell(&held);
    }
}

/// Wait for a wake-up and let the burst behind it settle. False when nothing came — the thread then
/// gets its chance to notice it is no longer wanted.
///
/// A dropped-events signal is not settled for. Waiting is what turns a burst into one scan, and
/// there is no burst here to fold: the signal already says the kernel has stopped accounting for
/// what moved, so the answer is the same whatever arrives next.
fn woke(rx: &Receiver<Wake>, stop: &AtomicBool) -> bool {
    match rx.recv_timeout(HEARTBEAT) {
        Err(_) => return false,
        Ok(Wake::Rescan) => return true,
        Ok(Wake::Moved) => {}
    }
    while let Ok(wake) = rx.recv_timeout(DEBOUNCE) {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        if matches!(wake, Wake::Rescan) {
            return true;
        }
    }
    true
}

/// Put the second watch on: the directory the repository keeps itself in, where staging and
/// committing write (`AMB-D-774`). Nothing is said when there is none — a folder that is not a
/// repository is not a lesser answer, it is the ordinary one.
///
/// **Not recursive, whatever the OS would allow.** What a commit does to `.git/objects` is
/// thousands of names nobody is shown; what a reader's screen turns on is `index` and `HEAD`, which
/// are directly inside.
///
/// **One watch per bound folder, even where two of them are the same repository.** Folding those
/// into one would leave the other folder's face unwoken unless something fanned the wake-up back
/// out — two watches on one directory is the cheaper of the two, now that a bound folder costs one
/// watch rather than one per folder under it (`AMB-D-779`).
fn watch_repo(watcher: &mut impl Watcher, repo: Option<&Path>) {
    let Some(dir) = repo else { return };
    if watcher.watch(dir, RecursiveMode::NonRecursive).is_err() {
        // The folder is a repository whose own directory could not be watched — the reader's
        // staging will not turn anything on, and everything else about the folder still will.
        log::warn!("folder watch: the repository's own directory could not be watched");
    }
}

/// The folders the watch is laid over: the root alone where one watch covers what is under it, and
/// every folder the walk found where it does not.
fn laid_over<'a>(whole: &'a [PathBuf], scan: &'a crate::folder_walk::Scan) -> &'a [PathBuf] {
    if RECURSIVE { whole } else { &scan.dirs }
}

/// Put a watch on every folder in `dirs` that has not got one. True when at least one could not be
/// installed — the kernel's per-user limit, most often, which leaves the watches already up working
/// and is the whole reason this is answered rather than swallowed.
fn install(
    watcher: &mut impl Watcher,
    dirs: &[PathBuf],
    watched: &mut HashSet<PathBuf>,
) -> bool {
    let mut refused = 0usize;
    for dir in dirs {
        if watched.contains(dir) {
            continue;
        }
        let mode = if RECURSIVE {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        match watcher.watch(dir, mode) {
            Ok(()) => {
                watched.insert(dir.clone());
            }
            Err(_) => refused += 1,
        }
    }
    if refused > 0 {
        // The path is not logged: a folder somebody chose is theirs, and the diagnostic log is not
        // where it belongs (`crate::diag`). How many were refused is enough to read the report by.
        log::warn!("folder watch: {refused} folder(s) could not be watched (the kernel's limit)");
    }
    refused > 0
}

/// What is made of an event, on the kernel's own thread: at most which of the two things happened
/// ([`Wake`]).
/// Whether anything really changed is still answered by scanning, not by the event — the kinds
/// cannot be trusted to say (see the note at the top).
///
/// **Everything dropped is dropped here**, before the channel. Nothing is masked out in `notify`
/// itself (the watcher takes its default event kinds, which include opens), and a Linux folder
/// walked while `git status` runs fires 37,000 events a second (`AMB-T-3753`): sending those on
/// and dropping them downstream is the same thing as not dropping them.
fn handler(
    tx: Sender<Wake>,
    root: PathBuf,
    repo: Option<PathBuf>,
) -> impl Fn(notify::Result<notify::Event>) + Send + 'static {
    move |res| {
        let Ok(event) = res else { return };
        if event.need_rescan() {
            let _ = tx.send(Wake::Rescan);
            return;
        }
        // inotify wakes on a file being *opened*, and reading is what a machine with an agent on it
        // does most: one `git status` is 1,029 of them, and the walk this module answers with would
        // wake itself in a loop (`AMB-T-3753`). Nothing a reader sees is a read, so nowhere loses
        // anything by this.
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        // `.git` is on the floor the tree is pruned by, so the one directory this is here to hear
        // from is the one the prune would throw away. What is let back through is what is *directly*
        // inside it — `index`, `HEAD`, the refs a commit moves — and not the thousands of names a
        // commit writes under `objects`, which are as much nobody's business as a build's output.
        let staged = |path: &Path| {
            repo.as_deref().is_some_and(|dir| path.parent() == Some(dir))
        };
        if event.paths.iter().any(|path| staged(path)) {
            let _ = tx.send(Wake::Moved);
            return;
        }
        // A rename carries both names; either one being a name a reader would see is reason enough.
        if !event.paths.is_empty()
            && event.paths.iter().all(|path| crate::folder_walk::pruned(&root, path))
        {
            return;
        }
        let _ = tx.send(Wake::Moved);
    }
}

/// Tell every window. The face is drawn in the board's window today, and a second one drawing it
/// would be looking at the same folder.
fn told(app: &tauri::AppHandle, changes: &FolderChangesDto) {
    let _ = app.emit(CHANGED_EVENT, changes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installing is once per folder: a scan that names the same folders again asks the kernel for
    /// nothing, which is what keeps a watch that is up from being rebuilt on every wake-up.
    #[test]
    fn a_folder_is_watched_once() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path().to_path_buf();
        let (tx, _rx) = std::sync::mpsc::channel::<Wake>();
        let mut watcher =
            notify::recommended_watcher(handler(tx, root.clone(), None)).expect("a watcher");
        let mut watched = HashSet::new();

        assert!(!install(&mut watcher, std::slice::from_ref(&root), &mut watched));
        assert_eq!(watched.len(), 1);
        assert!(!install(&mut watcher, std::slice::from_ref(&root), &mut watched));
        assert_eq!(watched.len(), 1);
    }

    /// A folder that is not there cannot be watched, and that is the shape the kernel's limit
    /// arrives in too: the call fails, the watches already up keep working, and the answer says so.
    #[test]
    fn a_watch_that_will_not_install_is_reported() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (tx, _rx) = std::sync::mpsc::channel::<Wake>();
        let mut watcher = notify::recommended_watcher(handler(tx, dir.path().to_path_buf(), None))
            .expect("a watcher");
        let mut watched = HashSet::new();

        assert!(install(&mut watcher, &[dir.path().join("never-made")], &mut watched));
        assert!(watched.is_empty());
    }

    /// One wake-up per event that a reader could see, and none at all for the ones a build fires
    /// into the folders the tree prunes away — which is where a recursive watch spends nearly all
    /// of its noise.
    #[test]
    fn a_build_writing_where_nobody_looks_does_not_wake_anybody() {
        let root = PathBuf::from("/projects/thing");
        let (tx, rx) = std::sync::mpsc::channel::<Wake>();
        let wake = handler(tx, root.clone(), None);

        for quiet in ["target/debug/x.o", ".git/index", "node_modules/left-pad/index.js"] {
            wake(Ok(notify::Event::new(notify::EventKind::Modify(
                notify::event::ModifyKind::Any,
            ))
            .add_path(root.join(quiet))));
        }
        assert!(rx.try_recv().is_err(), "the machine's folders are not the reader's");

        // The folder itself is a row in the tree: its coming and going is something to see.
        wake(Ok(notify::Event::new(notify::EventKind::Remove(
            notify::event::RemoveKind::Folder,
        ))
        .add_path(root.join("node_modules"))));
        assert!(matches!(rx.try_recv(), Ok(Wake::Moved)));

        wake(Ok(notify::Event::new(notify::EventKind::Modify(
            notify::event::ModifyKind::Any,
        ))
        .add_path(root.join("src/lib.rs"))));
        assert!(matches!(rx.try_recv(), Ok(Wake::Moved)));
    }

    /// A file being opened is not a change, and on Linux it is most of what arrives: `git status`
    /// alone fires a thousand of them, and the scan this module answers with fires thousands more.
    #[test]
    fn reading_a_file_is_not_a_change() {
        let root = PathBuf::from("/projects/thing");
        let (tx, rx) = std::sync::mpsc::channel::<Wake>();
        let wake = handler(tx, root.clone(), None);

        wake(Ok(notify::Event::new(notify::EventKind::Access(
            notify::event::AccessKind::Open(notify::event::AccessMode::Read),
        ))
        .add_path(root.join("src/lib.rs"))));
        assert!(rx.try_recv().is_err());
    }

    /// "What moved is not known" is not a change under a path, so neither the prune nor the wait
    /// for quiet applies to it: it arrives having already said everything it is going to say.
    #[test]
    fn a_kernel_that_lost_track_is_heard_out_at_once() {
        let root = PathBuf::from("/projects/thing");
        let (tx, rx) = std::sync::mpsc::channel::<Wake>();
        let wake = handler(tx, root.clone(), None);

        wake(Ok(notify::Event::new(notify::EventKind::Any)
            .add_path(root.join("target/debug/x.o"))
            .set_flag(notify::event::Flag::Rescan)));
        assert!(matches!(rx.try_recv(), Ok(Wake::Rescan)));

        let (tx, rx) = std::sync::mpsc::channel::<Wake>();
        tx.send(Wake::Rescan).expect("the channel");
        let stop = AtomicBool::new(false);
        // Nothing follows it, and it does not wait for anything to.
        assert!(woke(&rx, &stop));
    }

    /// What the mode is for: a file written in a folder that never got a watch of its own still
    /// wakes somebody. Where every folder needs one this passes because the walk found that folder;
    /// where one covers the tree it passes because the kernel is already inside it — and that is
    /// the whole claim, since nothing here installs a watch on the folder the write lands in.
    #[test]
    fn a_write_deep_in_the_tree_wakes_somebody() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("src/deep")).expect("a folder");

        let (tx, rx) = std::sync::mpsc::channel::<Wake>();
        let mut watcher =
            notify::recommended_watcher(handler(tx, root.clone(), None)).expect("a watcher");
        let scan = crate::folder_walk::scan(&root);
        let whole = [root.clone()];
        let mut watched = HashSet::new();
        assert!(!install(&mut watcher, laid_over(&whole, &scan), &mut watched));

        std::fs::write(root.join("src/deep/note.md"), b"mine").expect("a file");
        let stop = AtomicBool::new(false);
        // One wait is a heartbeat long, which is how often the thread looks up — not how long a
        // kernel has to get round to it. A machine with something else on it takes longer than one.
        let woken = (0..20).any(|_| woke(&rx, &stop));
        assert!(woken, "a write under the root is what the watch is for");
    }

    /// One window, one part of it, one mount of that part — what a `Who` is built out of in these
    /// tests, where the window is the only one there is.
    fn who(part: &str, tag: u64) -> Who {
        ("main".to_string(), part.to_string(), tag)
    }

    /// Taking one folder's watch down is that folder's own business: what stops is its thread, and
    /// the others go on. Dropping the entry is the whole of the mechanism, which is why the
    /// registry holds one per folder rather than one for the app.
    #[test]
    fn one_folder_stops_and_the_others_do_not() {
        let watches = FolderWatches::default();
        let mut flags = HashMap::new();
        for root in ["/work/repo", "/work/plugins"] {
            let stop = watches.joined(root, who("tree", 1)).expect("the first asker starts one");
            flags.insert(root, stop);
        }

        watches.left("/work/repo", &who("tree", 1));
        assert!(flags["/work/repo"].load(Ordering::Relaxed), "the one taken down stops");
        assert!(!flags["/work/plugins"].load(Ordering::Relaxed), "the other one does not");
        assert_eq!(watches.0.lock().expect("the registry").len(), 1);
    }

    /// Asking again for a folder that is already watched lays no second watch over it — the same
    /// thread is already telling every window what that folder does ([`told`]).
    #[test]
    fn asking_again_for_a_folder_adds_no_second_watch() {
        let watches = FolderWatches::default();
        assert!(watches.joined("/work/repo", who("tree", 1)).is_some(), "the first starts one");
        assert!(watches.joined("/work/repo", who("file", 1)).is_none(), "the second joins it");
        assert_eq!(watches.0.lock().expect("the registry").len(), 1);
    }

    /// The whole of what `AMB-T-4823` was: the column reading a file and the tree in the rail watch
    /// the same folder, and a reader closing the file took the tree's watch down with it. Nothing
    /// then woke the tree — it went on drawing what the folder held at that moment, and only
    /// folding a folder shut and opening it again put the rows right.
    #[test]
    fn one_part_of_the_face_letting_go_leaves_the_others_watching() {
        let watches = FolderWatches::default();
        let stop = watches.joined("/work/repo", who("tree", 1)).expect("the tree starts one");
        assert!(watches.joined("/work/repo", who("file", 1)).is_none());

        watches.left("/work/repo", &who("file", 1));
        assert!(!stop.load(Ordering::Relaxed), "the tree is still looking at this folder");
        assert_eq!(watches.0.lock().expect("the registry").len(), 1);

        watches.left("/work/repo", &who("tree", 1));
        assert!(stop.load(Ordering::Relaxed), "the last one out takes the watch down");
        assert!(watches.0.lock().expect("the registry").is_empty());
    }

    /// A part that remounts asks again and lets its old mount go, and the two messages arrive in
    /// whichever order the host gets to them. Answering to the name alone, the older one would take
    /// down the watch the newer one had just put up.
    #[test]
    fn a_mount_that_has_been_replaced_takes_nothing_down() {
        let watches = FolderWatches::default();
        let stop = watches.joined("/work/repo", who("tree", 1)).expect("the first mount starts one");
        // The new mount asks before the old one has been let go of.
        assert!(watches.joined("/work/repo", who("tree", 2)).is_none());

        watches.left("/work/repo", &who("tree", 1));
        assert!(!stop.load(Ordering::Relaxed), "the mount that is drawn is still watching");
        assert_eq!(watches.0.lock().expect("the registry").len(), 1);

        watches.left("/work/repo", &who("tree", 2));
        assert!(stop.load(Ordering::Relaxed));
    }

    /// Two windows drawing the same folder are two askers, not one said twice: one of them closing
    /// is not the other one closing.
    #[test]
    fn two_windows_on_one_folder_are_two_askers() {
        let watches = FolderWatches::default();
        let stop = watches
            .joined("/work/repo", ("main".to_string(), "tree".to_string(), 1))
            .expect("the first window starts one");
        assert!(watches
            .joined("/work/repo", ("talk".to_string(), "tree".to_string(), 1))
            .is_none());

        watches.left("/work/repo", &("main".to_string(), "tree".to_string(), 1));
        assert!(!stop.load(Ordering::Relaxed), "the other window is still drawing it");
    }

    /// A folder that is removed is not a folder with nothing in it, and the difference is the
    /// whole of what a reader can act on. Nothing arrives from a folder that is not there — the
    /// walk is what answers, and it keeps answering, so a folder made again where this one was is
    /// watched again without anybody asking.
    #[test]
    fn a_folder_that_goes_away_says_so_and_says_when_it_is_back() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path().join("watched");
        std::fs::create_dir(&root).expect("the folder");

        let (tx, rx) = std::sync::mpsc::channel::<FolderChangesDto>();
        let stop = Arc::new(AtomicBool::new(false));
        let held = FolderChangesDto {
            root: root.to_string_lossy().into_owned(),
            capped: false,
            unwatched: false,
            gone: false,
        };
        let thread = {
            let (root, stop) = (root.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                run(&root, held, &stop, &|changes| {
                    let _ = tx.send(changes.clone());
                });
            })
        };

        std::fs::remove_dir_all(&root).expect("take the folder away");
        let told = next_saying(&rx, |changes| changes.gone);
        assert!(told.gone, "a folder that is not there is said to be gone");
        assert!(!told.capped && !told.unwatched, "and not drawn as a folder that is half watched");

        std::fs::create_dir(&root).expect("put it back");
        let told = next_saying(&rx, |changes| !changes.gone);
        assert!(!told.gone, "a folder made again where it was is watched again");

        stop.store(true, Ordering::Relaxed);
        thread.join().expect("the watch thread");
    }

    /// The first answer that satisfies `wanted`, or a failure rather than a hang. Long enough for a
    /// machine with something else on it: what is waited for is a heartbeat, not a kernel.
    fn next_saying(
        rx: &Receiver<FolderChangesDto>,
        wanted: impl Fn(&FolderChangesDto) -> bool,
    ) -> FolderChangesDto {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(changes) if wanted(&changes) => return changes,
                Ok(_) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(other) => panic!("the watch thread went away: {other}"),
            }
        }
        panic!("nothing said what was waited for");
    }

    /// Staging is the wake-up nothing else here would notice: `git add` writes inside the
    /// repository's own directory and touches not one byte of the working tree, so nothing about
    /// the folder itself moved — and the colour beside every row of it did (`AMB-D-774`).
    #[test]
    fn staging_something_wakes_the_face_although_nothing_moved() {
        let Some(_) = amenbo_core::sys::git() else {
            // A machine with no git to run. What is under test is git writing in its own directory.
            return;
        };
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path().to_path_buf();
        for args in [&["init"][..], &["config", "user.email", "a@b"], &["config", "user.name", "A"]]
        {
            let done = amenbo_core::sys::git()
                .expect("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .expect("git ran");
            assert!(done.status.success(), "{args:?}");
        }
        // Written before the watch is up, so the only thing that moves afterwards is inside `.git`.
        std::fs::write(root.join("note.md"), b"mine").expect("a file");

        let (tx, rx) = std::sync::mpsc::channel::<FolderChangesDto>();
        let stop = Arc::new(AtomicBool::new(false));
        let held = FolderChangesDto {
            root: root.to_string_lossy().into_owned(),
            capped: false,
            unwatched: false,
            gone: false,
        };
        let thread = {
            let (root, stop) = (root.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                run(&root, held, &stop, &|changes| {
                    let _ = tx.send(changes.clone());
                });
            })
        };
        // Whatever the first walk had to say, said and done with, so what is waited for below can
        // only be the staging.
        while rx.recv_timeout(Duration::from_secs(2)).is_ok() {}

        let staged = amenbo_core::sys::git()
            .expect("git")
            .arg("-C")
            .arg(&root)
            .args(["add", "note.md"])
            .output()
            .expect("git ran");
        assert!(staged.status.success());

        let told = rx.recv_timeout(Duration::from_secs(20)).expect("the face is told");
        assert!(!told.gone);
        assert!(!told.capped && !told.unwatched);

        stop.store(true, Ordering::Relaxed);
        thread.join().expect("the watch thread");
    }

    /// The same, in a linked worktree — where `.git` is a *file* and the directory that holds the
    /// index is somewhere else entirely. A watch laid on `<folder>/.git` would be watching a file
    /// nothing writes, and every commit made in the worktree would go unnoticed.
    #[test]
    fn staging_in_a_linked_worktree_wakes_it_too() {
        let Some(_) = amenbo_core::sys::git() else { return };
        let dir = tempfile::tempdir().expect("a temp dir");
        let main = dir.path().join("main");
        std::fs::create_dir(&main).expect("the repository");
        let linked = dir.path().join("linked");
        std::fs::write(main.join("first.md"), b"a commit to branch from").expect("a file");
        for args in [
            &["init"][..],
            &["config", "user.email", "a@b"],
            &["config", "user.name", "A"],
            &["add", "first.md"],
            &["commit", "-m", "first"],
            &["worktree", "add", linked.to_str().expect("a path"), "-b", "side"],
        ] {
            let done = amenbo_core::sys::git()
                .expect("git")
                .arg("-C")
                .arg(&main)
                .args(args)
                .output()
                .expect("git ran");
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        }
        assert!(linked.join(".git").is_file(), "a linked worktree keeps a file there, not a folder");
        std::fs::write(linked.join("note.md"), b"mine").expect("a file");

        let (tx, rx) = std::sync::mpsc::channel::<FolderChangesDto>();
        let stop = Arc::new(AtomicBool::new(false));
        let held = FolderChangesDto {
            root: linked.to_string_lossy().into_owned(),
            capped: false,
            unwatched: false,
            gone: false,
        };
        let thread = {
            let (root, stop) = (linked.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                run(&root, held, &stop, &|changes| {
                    let _ = tx.send(changes.clone());
                });
            })
        };
        while rx.recv_timeout(Duration::from_secs(2)).is_ok() {}

        let staged = amenbo_core::sys::git()
            .expect("git")
            .arg("-C")
            .arg(&linked)
            .args(["add", "note.md"])
            .output()
            .expect("git ran");
        assert!(staged.status.success());

        rx.recv_timeout(Duration::from_secs(20)).expect("the face is told");
        stop.store(true, Ordering::Relaxed);
        thread.join().expect("the watch thread");
    }

    /// How many watches a folder takes is the OS's answer, and the two answers are laid over
    /// different things: the root alone, or every folder the walk kept.
    #[test]
    fn what_is_watched_follows_the_os() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/deep")).expect("a folder");
        let whole = [root.to_path_buf()];
        let scan = crate::folder_walk::scan(root);
        assert!(scan.dirs.len() > 1);

        let over = laid_over(&whole, &scan);
        if RECURSIVE {
            assert_eq!(over, whole, "one watch already covers what is under it");
        } else {
            assert_eq!(over.len(), scan.dirs.len(), "every folder needs its own");
        }
    }
}
