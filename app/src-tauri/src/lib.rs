// This crate is not published, and whoever reads its docs sees the private items too (the gate runs
// with `--document-private-items`). Linking from a public item to a private helper is therefore
// correct here; only a broken link should warn.
#![allow(rustdoc::private_intra_doc_links)]

/// Start at login: the per-user registration each OS reads when the user signs in, and the one door
/// that writes or removes it (`AMB-D-541`).
mod autostart;
/// Reading an automation's definition, and saying whether it could be started — what the automations
/// screen and its build screen draw from. The building itself is core's
/// (`amenbo_core::ops::automation`).
mod automation;
mod blobproto;
/// The machine's own clipboard, holding files rather than words — what `⌘C` and `⌘V` mean in the
/// file panel (`AMB-D-796`).
mod clipboard;
mod commands;
mod diag;
mod dto;
/// Whether a drop was a copy or a move: the keys held as it landed, read off the keyboard because no
/// operating system puts them on the drag event (`AMB-T-3740`).
mod dropped;
/// What a file's bytes say, and how to say it back the same way: the encoding a file is really in,
/// read off a mark, the standard library, or a guess — because reading everything as UTF-8 wrote a
/// `?` over every byte it could not read (`AMB-D-773`).
mod encoding;
mod error;
/// The custom protocol that hands the webview a file by its path, and the fence that keeps that from
/// meaning any path: a project, one of the folders it is bound to, and then a path inside that
/// folder.
mod fileproto;
/// What a folder holds, which the door above refuses to say: the names inside it, what changed in it
/// lately, and what one file has to show. Rooted at a folder the project is bound to (`AMB-T-3602`).
/// The three questions behind that are a module each — the fence, the walk and the bytes.
mod folder;
/// What one file has to show, read off its bytes rather than its name: the text it holds, the
/// picture it is, or the reason it is neither (`AMB-T-3547`).
mod folder_bytes;
/// How far a name may reach: the folders a project is bound to, and the one path under them a
/// caller's segments are allowed to mean (`AMB-D-782`).
mod folder_fence;
/// What is in a folder, read by walking it: the names directly inside one, and the folders under it
/// a reader would call theirs rather than a build's (`AMB-D-786`).
mod folder_walk;
/// What git says about that folder: one status per bound folder for the colour of a tree row, the
/// commits behind it, and the branches and stashes a reader is offered to choose from. It reads and
/// never writes (`AMB-D-774`), and the front git puts on every path comes back off here.
mod folder_git;
/// What the Git panel does to that folder — staging, writing down, stashing, branches, and the
/// network — with the four conditions that make writing from a window safe beside an agent in a
/// pane (`AMB-D-906`).
mod folder_git_write;
/// The window's end of the wire git's askpass helper calls back on: what a git child is told so
/// that the question it would have asked a terminal reaches the person instead (`AMB-D-913`).
mod folder_git_askpass;
/// Being told what changed in that folder instead of going to look: one watch where the OS covers a
/// tree with one and a watch per pruned folder where it does not (`AMB-D-779`), and a scan to say
/// what actually moved (`AMB-T-3604`).
mod folder_watch;
/// Looking through the whole of that folder for a word, sent back while it is being found and
/// called off when the reader types the next one (`AMB-D-910`).
mod folder_search;
/// Writing other text where that search found something, over as many files as it found it in —
/// every one of them checked for writability before any of them is written (`AMB-D-911`).
mod folder_replace;
/// Changing what that folder holds — making a name, renaming one, moving and copying — behind the
/// same fence the reading doors are behind, and answering a carry that stopped part way with where
/// it got to (`AMB-D-782`).
mod folder_save;
mod folder_write;
/// The talk window's face while the app is up — where its panes are and what they are called.
mod frames;
/// The third door onto a file in that folder: opening it with an application the reader picks. Two
/// operating systems have a chooser of their own and one has none, so it is three implementations
/// rather than one behind a `cfg` (`AMB-T-3642`).
mod open_with;
/// Giving an agent its opening instruction after its pane is already open — pasted, watched for on
/// the screen, and submitted only once it is there. The route for a launch line with nowhere to put
/// an argument in (`AMB-D-793`).
mod handover;
/// What a terminal is started as on each operating system — the shell the user signed in with, and
/// what a terminal owes the program in it. Detecting a tool and starting it go through here
/// together, so a probe cannot find what the pane could not have started (`AMB-D-747`).
mod launch;
#[cfg(target_os = "macos")]
mod macos_notify;
mod menu;
/// Migration at startup. It runs through the same execution site as the CLI, ahead of anything that
/// opens the store: neither the watcher nor a command may read a store caught mid-version, and if
/// the CLI got there first we wait at the same lock — one path, mutually exclusive. The waiting
/// happens on a thread, not in `setup`: waiting in setup means no window is ever created, and a long
/// migration becomes an app that hangs in silence. So the window comes up first, as the migration
/// screen, while `migrate::gate()` blocks every path that would open the store.
mod migrate;
/// A directory of its own for the AI in each pane, so "the last session" in it is that pane's and
/// no other's (`AMB-D-869`, `AMB-D-875`).
mod pane_home;
/// What a pane settles in a file it was handed a copy of, carried back to the reader's own
/// (`AMB-D-878`).
mod pane_settled;
mod perf;
/// The long-lived mount of the outbox drive: the one the write seam runs after each mutating command, over
/// the store's own cursor (`AMB-D-380`), and the one this app makes as it comes up for what a previous run
/// left half carried (`AMB-D-399`).
mod delivery;
/// The pseudo-terminal a pane of the talk window is filled with: opening one, carrying its bytes
/// both ways, and telling it how large the pane on screen is (`AMB-D-747`).
mod pty;
/// The way out of the app, and the question asked on the way: quitting ends every terminal in the
/// process, and none of them comes back.
mod quit;
/// The mark a CLI reads to know the app is up on this store (`AMB-D-995`).
mod running;
/// One process per store: what turns a second launch into the window that is already open, coming to
/// the front. Desktop-only, because the claim it holds is an OS primitive with no shape elsewhere.
#[cfg(desktop)]
mod single_instance;
/// The door a skin's own pictures come out of: a background lives inside the zip the skin is kept
/// as, so it is served rather than pointed at (`AMB-D-936`).
mod skinproto;
/// Which agent a folder's pane is opened with: the folder's trace times what this machine can
/// start (`AMB-T-3591`).
mod wake;
/// Which models an agent can be started on, asked of the agent's own command (`AMB-D-865`).
mod agent_models;
/// The handle a provider that names its own is resumed from, read back out of its list
/// (`AMB-D-869`).
mod agent_sessions;
/// The doors the Viewer is worked through from the screen — the server in the reader's own Cloudflare
/// account, the phone that may read it, and the carrying (`AMB-D-884`).
mod viewer;
/// The one thread the synchronous commands that touch the store run on, in the order the page sent
/// them — so a read or a write no longer holds the screen still (`AMB-T-5682`).
mod store_worker;
/// OS-specific file watching — the half that wakes `commands::watch_store`. It does not depend on
/// tauri, so the integration test (`tests/store_watch.rs`) can drive the real behaviour on all three
/// operating systems.
pub mod store_watch;

/// The thread that keeps a run going — it looks at what is running and opens whatever step is waiting
/// (`AMB-D-945`). A run is the subject of its own progress rather than an answer to the store moving.
mod automation_watch;
/// The hourly tick's startup pass: what this device answered about being woken, settled against what
/// its scheduler holds (`AMB-D-707`).
mod tick;
/// Taking a row out of that folder: into the machine's own bin and never past it, and back out again
/// on the pair of paths each OS's bin hands over (`AMB-D-777`).
mod trash;
/// What every custom-protocol answer owes, whatever door it came out of — the served type's allowlist,
/// the headers that keep it from being read back as a document, and `Range`.
mod webproto;
/// The labels of the windows this app can open (the board, and the talk window someone splits the
/// terminal out into), which of them anything raising a window from outside the webview means, and
/// the door that second window is opened and closed through (`AMB-D-753`).
mod windows;
#[cfg(target_os = "windows")]
mod windows_notify;

/// Name of the custom protocol that streams content-addressed blobs to the webview. Rather than
/// inline a large file (audio, video, PDF) as a data URL, `<scheme>://localhost/<store>/<hash>?mime=…`
/// serves the bytes out of the blob store with Range support. The frontend hands the URL that
/// [`blobproto`] builds to the src of an img, audio, video or iframe element.
const BLOB_SCHEME: &str = "amenboblob";

/// Name of the custom protocol that streams a file out of a session's folder. Unlike [`BLOB_SCHEME`] it is
/// addressed by path, so `<scheme>://localhost/<session>/<path>` is the whole of what may be named: the
/// session says which folder, and [`fileproto`] refuses everything that is not inside it.
const FILE_SCHEME: &str = "amenbofile";

/// Name of the custom protocol that hands out a picture the skin on this device carries.
/// `<scheme>://localhost/<skin>/<file>` names a skin and a file inside the zip it is kept as, and
/// [`skinproto`] serves only the ones that skin's document lays as a background — the author writes
/// a filename, never an address (`AMB-D-936`).
const SKIN_SCHEME: &str = "amenboskin";

/// Emitted to the webview when the user picks "check for updates" from the app menu
/// (`menu::CHECK_UPDATES_ID`). The front end runs a fresh check and shows the update banner, or an
/// "up to date" note when there is nothing newer. Nothing is checked in the menu handler itself —
/// the network call belongs on the UI side, where its progress and result can be shown.
const CHECK_UPDATES_EVENT: &str = "menu://check-updates";

/// What the windows are told when the skin changes, which is the same word the page uses when it is
/// changed from the settings screen (`app/src/core/skin.ts`). Emitted here for the menu item, whose
/// click never reaches the page.
const SKIN_CHANGED_EVENT: &str = "skin-changed";

/// Starts the long-lived threads that keep the store open. Call it **only once migration is
/// through**, so nothing ever reads a store caught mid-version or left at an old one — which is why
/// there are exactly two callers: startup (no migration needed, or migration succeeded) and a
/// successful `migration_retry` — so this launch is tallied exactly once however the store was
/// reached. Device-local housekeeping (tallying the launch, then garbage-collecting read receipts and
/// the inbox archive) opens the store and scans, so it goes to a thread of its own rather than hold up
/// launch; a failure there is not fatal and is only logged.
fn start_store_threads(app: tauri::AppHandle) {
  // What keeps an automation going. It is started with the other store threads and for the same
  // reason: the store it reads is the migrated one, or none at all (`automation_watch`).
  std::thread::spawn({
    let app = app.clone();
    move || automation_watch::watch(app)
  });
  std::thread::spawn(move || commands::watch_store(app));
  std::thread::spawn(|| {
    // One thread for both, in this order: they open the same store, so running them in turn is what
    // keeps them from contending for it — and the tally is what the nudges are judged on (`AMB-D-542`),
    // so it is written before anything reads it.
    if let Err(e) = commands::record_launch() {
      log::warn!("record_launch failed: {e}");
    }
    if let Err(e) = commands::gc_device_state() {
      log::warn!("gc_device_state failed: {e}");
    }
  });
  // What a previous run left half carried (`AMB-D-399`). Started with the other store threads, and after
  // a migration for the same reason they are: the store this reads is the migrated one or none at all.
  std::thread::spawn(delivery::resume);
}

/// The store a notification sender was launched over, if this process was one — read off `argv` behind
/// [`delivery::SENDER_FLAG`].
///
/// The match is exact and positional (the flag first, then exactly [`delivery::SENDER_ARGS`] arguments), so
/// nothing an operating system adds of its own — macOS's `-psn_…` on a launched app, say — can be mistaken
/// for it.
fn sender_argv() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 + delivery::SENDER_ARGS || args[1] != delivery::SENDER_FLAG {
        return None;
    }
    Some(args[2].clone())
}

/// Post one drive's worth of notifications and return, instead of starting the app (`AMB-D-885`). `true`
/// when that is what happened, which is the caller's signal to start nothing else.
///
/// The app sends for the notifications it queued itself: one binary per face, and no second one to ship or
/// to keep in step.
#[must_use = "start the app only when this says the process was not launched as a sender"]
pub fn run_notify_sender() -> bool {
    let Some(store) = sender_argv() else {
        return false;
    };
    amenbo_core::notify_dispatch::send_process(store.into());
    true
}

/// The store a Viewer carrier was launched over, if this process was one — read off `argv` behind
/// [`delivery::CARRIER_FLAG`], the same exact, positional match the sender's is.
fn carrier_argv() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 + delivery::CARRIER_ARGS || args[1] != delivery::CARRIER_FLAG {
        return None;
    }
    Some(args[2].clone())
}

/// Take the Viewer's send — a turn, and another while writes land under it — and return, instead of
/// starting the app (`AMB-D-884`). `true` when that is what happened, which is the caller's signal to start
/// nothing else.
///
/// The app carries for the writes it made itself: one binary per face, and no second one to ship or to keep
/// in step.
#[must_use = "start the app only when this says the process was not launched as a carrier"]
pub fn run_viewer_carrier() -> bool {
    let Some(store) = carrier_argv() else {
        return false;
    };
    amenbo_core::viewer::send::carry_process(store.into());
    true
}

/// The `platforms` key this build asks the update manifest for — the machine's, not the build's
/// (`AMB-D-551`).
///
/// Left to itself the plugin keys the lookup on the architecture it was compiled for, so a build
/// running under emulation asks for its own kind forever and the machine never comes off the
/// translation layer. Only the architecture is asked of the machine, through the same door the CLI
/// uses ([`amenbo_core::update_check::native_arch`]); the operating system half has no such
/// question, no one running a Windows build on a Mac.
///
/// The vocabulary here is the updater plugin's, which is neither Amenbo's nor wharfy's: `darwin`
/// for macOS, and `aarch64` / `x86_64` where wharfy writes `arm64` / `x64`. Naming the key outright
/// also settles which one is read — the plugin otherwise tries a bundle-type-suffixed key first,
/// and the manifest Amenbo publishes (`scripts/build-tauri-manifest.sh`) has only the plain ones.
/// `None` is "nothing to say": an operating system or an architecture with no name in that
/// vocabulary leaves the plugin on its own default, which is what it had before this.
#[cfg(desktop)]
fn updater_target() -> Option<String> {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        return None;
    };
    let arch = match amenbo_core::update_check::native_arch() {
        "arm64" => "aarch64",
        "x64" => "x86_64",
        _ => return None,
    };
    Some(format!("{os}-{arch}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  // Read once and handed to `run` at the end: the claim below needs the bundle identifier while the
  // app is still being built, and this is where that name lives (the build may override it — a
  // theme's preview does).
  let context = tauri::generate_context!();
  #[allow(unused_mut)]
  let mut builder = tauri::Builder::default();
  // One process per store, claimed before anything else this app does: a builder plugin is
  // initialized while the app is still being built, so a launch that finds the claim taken ends
  // before a window, a watcher or a migration screen exists to be doubled (`single_instance`).
  #[cfg(desktop)]
  if single_instance::guards_this_run() {
    builder = builder.plugin(single_instance::init(&context.config().identifier));
  }
  builder
    // The open terminals, held for the life of the app rather than of any command that touches one:
    // what a pane types into and what drains its output both reach for the same session, from
    // different threads and long after the call that opened it returned (`pty`).
    .manage(pty::Terminals::default())
    .manage(automation::StepsStanding::default())
    .manage(folder_watch::FolderWatches::default())
    .manage(folder_search::FolderSearches::default())
    // What this run of the app has put in the machine's bin, held for the life of the app rather
    // than of the command that binned it: undo is a later press, and what it needs is the pair of
    // paths the bin handed back at the time (`trash`).
    .manage(trash::Bin::default())
    // The face of the talk window, held for the life of the app rather than of either window: the
    // two windows hand the arrangement between themselves through it, and none of it is kept
    // (`frames`).
    .manage(frames::TalkFace::default())
    .manage(windows::TalkDrawn::default())
    .menu(menu::build)
    .on_menu_event(|app, event| {
      if event.id() == menu::CHECK_UPDATES_ID {
        use tauri::Emitter;
        let _ = app.emit(CHECK_UPDATES_EVENT, ());
      }
      // The one way out of a set of colours that made the window unreadable. It is written here
      // rather than asked of the page, because the page is the thing that cannot be read — and
      // every window is told, down the road a skin already travels (`app/src/core/skin.ts`).
      if event.id() == menu::SKIN_OFF_ID {
        use tauri::Emitter;
        if commands::skin_use(None).is_ok() {
          let _ = app.emit(SKIN_CHANGED_EVENT, Option::<()>::None);
        }
      }
      // Quit is the app's own item rather than the platform's, so that this line exists at all
      // (`quit`, `menu`). What happens next is a question or an exit, depending on whether anything
      // is running in a pane.
      if event.id() == quit::QUIT_ID {
        quit::requested(app);
      }
    })
    .register_asynchronous_uri_scheme_protocol(BLOB_SCHEME, |_ctx, request, responder| {
      // Keep the file IO (the Range read) off the webview and main threads.
      std::thread::spawn(move || responder.respond(blobproto::serve(&request)));
    })
    .register_asynchronous_uri_scheme_protocol(FILE_SCHEME, |_ctx, request, responder| {
      // Same reason as above, and one more: the fence reads the store and resolves the path on the real
      // filesystem, which on a cold cache is the slowest part of answering.
      std::thread::spawn(move || responder.respond(fileproto::serve(&request)));
    })
    .register_asynchronous_uri_scheme_protocol(SKIN_SCHEME, |_ctx, request, responder| {
      // Same reason again: answering reads the skin's file off the disk and opens the zip in it.
      std::thread::spawn(move || responder.respond(skinproto::serve(&request)));
    })
    .setup(|app| {
      let config = amenbo_core::config::Paths::resolve()
        .map(|p| amenbo_core::config::Config::load(&p.config_file))
        .unwrap_or_default();
      perf::install(&config);
      // What an earlier run left in the temporary directory when it ended without closing its terminals.
      // Off the launch path: it is a scan of a directory, and nothing here waits on it.
      std::thread::spawn(pty::sweep);
      // And what the per-pane homes have come to, which is a walk of two directories and a removal
      // where they are over the budget (`crate::pane_home`, `AMB-D-898`). Off the launch path for
      // the same reason: it reads the store and then a tree, and nothing here waits on it.
      std::thread::spawn(pane_home::rotate);
      // And the directory a removed feature left in app-data. Amenbo wrote a row there for every status
      // move made inside a pane, to say which pane was holding which task; nothing writes or reads it
      // any more, so what is left is bytes with nothing in the tree to explain them. Removed once, on
      // the run that first has no use for it, and after that there is nothing to find.
      if let Ok(paths) = amenbo_core::config::Paths::resolve() {
        let _ = std::fs::remove_dir_all(paths.base_dir.join("sessions"));
      }
      // The diagnostic log (`AMB-D-382`), in every build — see the `diag` module for what it may hold and why
      // its size is bounded. A logger that cannot start is not a reason to refuse to start the app, so
      // the error is dropped rather than raised: there is nowhere left to report it to anyway.
      let _ = app.handle().plugin(diag::logger().build());
      // And a panic goes into it, before the abort that can follow leaves nothing behind (`diag`).
      diag::install_panic_hook();
      // The mark a CLI reads to know the app is up (`running`). After the logger, so a mark that could
      // not be taken is written down.
      running::claim(app.handle());
      // Where git is on this machine, settled now rather than under the first thing that wants it
      // (`AMB-D-774`). `sys::git` keeps its answer for the life of the process, so this is the one call
      // that pays for it — and what it can cost is a login shell (~40ms measured), which is why it is on
      // a thread and not on the path the window is waiting on. A machine with no git is remembered as
      // having none and never spawns one; the callers all have a "git said nothing" path already.
      //
      // Started after the logger so the answer is written down: on macOS this is the one line that says
      // which git a `.app` found, and the two cases it decides between are a dialog on the user's screen
      // and silence (`amenbo_core::sys::git`).
      std::thread::spawn(|| match amenbo_core::sys::git() {
        Some(git) => log::info!("git: {}", git.get_program().to_string_lossy()),
        None => log::info!("git: none on this machine — nothing will ask it anything"),
      });
      // The folder picker ("open a folder" = bind to an existing store).
      app.handle().plugin(tauri_plugin_dialog::init())?;
      app.handle().plugin(tauri_plugin_notification::init())?;
      app.handle().plugin(tauri_plugin_opener::init())?;
      // GUI self-update (desktop only; the plugin has no mobile target). It only exposes check /
      // download+install to the front end — the apply is a user action from the update banner, and
      // minisign verification is mandatory (the pubkey lives in tauri.conf.json's `plugins.updater`).
      //
      // A development build does not get it. The endpoint compiled in is production's manifest, and
      // a dev build is normally behind what that manifest names, so an apply would overwrite the
      // bundle under test with the production one. Not registering the plugin is the half that fails
      // closed no matter who asks: the front end is never offered the update either (`upstream_release`
      // in commands.rs), and neither half depends on the other holding.
      //
      // What it is aimed at is the machine rather than this build (`updater_target`), so an Amenbo
      // running under emulation lands on the native one the next time the user applies an update,
      // instead of fetching its own kind forever.
      #[cfg(desktop)]
      if !amenbo_core::config::Paths::is_dev_channel() {
        let mut updater = tauri_plugin_updater::Builder::new();
        if let Some(target) = updater_target() {
          updater = updater.target(target);
        }
        app.handle().plugin(updater.build())?;
      }
      // Start at login (`AMB-D-541`). A development build does not get it either, and for a reason of
      // its own: the executable it would register sits in a working tree that gets rebuilt and thrown
      // away, so the registration outlives what it points at and tries to start a file that is gone
      // (`AMB-D-547`). Not registering the plugin is again the half that fails closed — the settings
      // screen withholds the switch, `autostart::set` refuses, and neither leans on the other.
      #[cfg(desktop)]
      if !amenbo_core::config::Paths::is_dev_channel() {
        app.handle().plugin(autostart::init())?;
        // The two states drift between runs — the registration is a file the user can delete, and it
        // holds a path that stops naming this executable once the app is moved — so they are settled
        // here, before the window can draw a switch out of a setting the login no longer honours.
        autostart::reconcile(app.handle());
      }
      // The hourly tick's own two states, settled the same way and on the same occasion. Unlike the
      // login registration it is not withheld from a development build: nothing is registered that was
      // not asked for, so a build that was asked is the one that has to tidy up after itself. On macOS
      // this is the only face that can make the pass at all — see the module docs.
      tick::reconcile();
      // Who a git that needs a password is to ask. The door it is asked through is opened under the
      // first git that runs, and it is a thread of its own by then — so the app has to be handed
      // over here, while there is still a handle to hand over (`crate::folder_git_askpass`).
      folder_git_askpass::init(app.handle().clone());
      #[cfg(target_os = "macos")]
      macos_notify::init(app.handle().clone());
      // The board is declared in `tauri.conf.json`, so it is already a window by the time this runs —
      // which is the one moment its webview can be spoken to before a pane in it asks to read the
      // clipboard (`windows::allow_clipboard_read`). The talk window is given the same answer where
      // it is built, because the ask is a window's and not the application's.
      #[cfg(target_os = "linux")]
      {
        use tauri::Manager;
        if let Some(board) = app.get_webview_window(windows::BOARD) {
          windows::allow_clipboard_read(&board);
        }
      }
      let handle = app.handle().clone();
      if migrate::is_pending() {
        migrate::begin(); // set before the window mounts, so the first `migration_status` says `running`.
        std::thread::spawn(move || {
          if migrate::run(&handle) {
            start_store_threads(handle);
          }
          // On failure this build cannot open this store, so the long-lived threads stay down: the
          // screen states why, and a successful "retry" starts them via `migration_retry`, the same way.
        });
      } else {
        start_store_threads(handle);
      }
      Ok(())
    })
    // Every synchronous command that touches the store is queued for one thread of its own, in the
    // order it arrived; the rest go where they always went (`crate::store_worker`).
    .invoke_handler(store_worker::route::<tauri::Wry>(tauri::generate_handler![
      commands::snapshot,
      automation::automation_page,
      automation::automation_page_everywhere,
      automation::automation_add,
      automation::automation_import,
      automation::automation_edit,
      automation::automation_trigger_add,
      automation::automation_trigger_update,
      automation::automation_trigger_delete,
      automation::automation_trigger_set_enabled,
      automation::automation_trigger_skip_next,
      automation::automation_trigger_list,
      automation::automation_triggers_hold,
      automation::automation_triggers_resume,
      automation::automation_trigger_count,
      automation::automation_trigger_axes_empty,
      automation::automation_trigger_try,
      automation::automation_trigger_try_stop,
      automation::automation_remove,
      automation::automation_history,
      automation::automation_action_page,
      automation::automation_action_page_everywhere,
      automation::automation_action_add,
      automation::automation_value_split_add,
      automation::automation_action_edit,
      automation::automation_action_set_scope,
      automation::automation_action_remove,
      automation::automation_action_save,
      automation::automation_action_discard,
      automation::automation_action_abandon,
      automation::automation_builtin_page,
      automation::automation_builtin_insert,
      automation::automation_builtin_insert_at_exit,
      automation::automation_placement_insert_new,
      automation::automation_placement_insert_new_at_exit,
      automation::automation_placement_remove,
      automation::automation_step_edit,
      automation::automation_step_file_add,
      automation::automation_step_file_edit,
      automation::automation_step_file_remove,
      automation::automation_step_insert,
      automation::automation_step_insert_at_exit,
      automation::automation_step_add,
      automation::automation_step_remove,
      automation::automation_action_step_insert,
      automation::automation_action_step_insert_at_exit,
      automation::automation_action_entry_set,
      automation::automation_action_detail,
      automation::automation_output_add,
      automation::automation_output_edit,
      automation::automation_step_mcp_add,
      automation::automation_step_mcp_edit,
      automation::automation_step_mcp_remove,
      automation::automation_edge_add,
      automation::automation_edge_edit,
      automation::automation_edge_remove,
      automation::automation_cfg_answer,
      automation::automation_placement_step_set,
      automation::automation_placement_version_set,
      automation::automation_role_add,
      automation::automation_role_start_take_task,
      automation::automation_role_start_at,
      automation::automation_role_start_at_builtin,
      automation::automation_role_start_new,
      automation::automation_role_edit,
      automation::automation_run_limit_set,
      automation::automation_prioritized_set,
      automation::automation_priority_order_set,
      automation::automation_role_remove,
      automation::automation_exit_declare,
      automation::automation_exit_rename,
      automation::automation_exit_remove,
      automation::automation_cfg_declare,
      automation::automation_cfg_edit,
      automation::automation_cfg_remove,
      automation::automation_input_declare,
      automation::automation_input_edit,
      automation::automation_input_remove,
      automation::automation_wire_set,
      automation::automation_wire_clear,
      automation::automation_detail,
      automation::automation_launch_check,
      automation::automation_save,
      automation::automation_discard,
      automation::automation_export,
      automation::automation_launch,
      automation::automation_launch_asks,
      automation::automation_test_run,
      automation::automation_step_open,
      automation::automation_steps_standing,
      automation::automation_running_page,
      automation::automation_run_cards,
      automation::automation_launch_incidents,
      automation::automation_launch_state,
      automation::automation_launches_live,
      automation::automation_run_of_incident,
      automation::automation_run_held_back,
      automation::automation_history_page,
      automation::automation_run_acknowledge,
      automation::automation_run_pause,
      automation::automation_pause_before_next_task,
      automation::automation_run_resume,
      automation::automation_run_stop,
      automation::automation_run_cancel,
      automation::automation_launch_pause,
      automation::automation_launch_pause_before_next_task,
      automation::automation_launch_resume,
      automation::automation_launch_cancel,
      automation::automation_launch_stop,
      automation::automation_launch_stop_with_triggers,
      automation::automation_launch_triggers,
      automation::automation_launch_headcount_set,
      automation::automation_launch_headcount_reset,
      automation::automation_launch_limit_set,
      automation::automation_launch_limit_reset,
      automation::automation_launch_priority_set,
      automation::automation_launch_role_hold,
      automation::automation_launch_role_release,
      commands::store_signature,
      commands::version_status,
      commands::check_updates_fresh,
      commands::skin_add,
      commands::skin_font_licence,
      commands::skin_in_use,
      commands::skin_read,
      commands::skin_template_to,
      commands::skin_write_out,
      commands::skin_list,
      commands::skin_tables,
      commands::skin_use,
      commands::store_locations,
      commands::dev_badge,
      commands::cli_command_name,
      commands::open_logs_dir,
      commands::licenses,
      commands::activity_page,
      commands::changes_since,
      commands::change_cursor,
      commands::task_activity,
      commands::task_page,
      commands::task_due_span,
      commands::task_due_days,
      commands::task_search,
      commands::tasks_by_ids,
      commands::decision_page,
      commands::decision_search,
      commands::search,
      commands::decisions_by_ids,
      commands::resolve_ref,
      commands::task_add,
      commands::task_finish_creating,
      commands::task_status,
      commands::task_done,
      commands::task_reject,
      commands::task_delete,
      commands::comment_add,
      commands::comment_remove,
      commands::comment_edit,
      commands::decision_comments,
      commands::decision_comment_add,
      commands::decision_comment_remove,
      commands::decision_comment_edit,
      commands::decision_add,
      commands::decision_finish_writing,
      commands::decision_reject,
      commands::decision_reopen,
      commands::decision_edit,
      commands::decision_supersede,
      commands::decision_amend,
      commands::decision_builds_on,
      commands::decision_unlink_edge,
      commands::decision_set_link,
      commands::decision_promote,
      commands::task_set_notes,
      commands::task_set_title,
      commands::task_set_priority,
      commands::task_set_due,
      commands::task_set_start,
      commands::project_add_folder,
      commands::project_get,
      commands::project_list_archived,
      commands::project_update,
      commands::project_move,
      commands::project_set_archived,
      commands::project_delete,
      commands::dimension_add,
      commands::dimension_rename,
      commands::dimension_set_slug,
      commands::dimension_update,
      commands::dimension_sequential_held,
      commands::dimension_move,
      commands::dimension_rm,
      commands::dimension_value_add,
      commands::dimension_value_rename,
      commands::dimension_value_set_slug,
      commands::dimension_value_set_period,
      commands::dimension_value_set_closed,
      commands::dimension_value_move,
      commands::dimension_value_rm,
      commands::task_set_dimension_value,
      commands::task_unset_dimension_value,
      commands::task_dimensions,
      commands::decision_set_dimension_value,
      commands::decision_unset_dimension_value,
      commands::decision_dimensions,
      commands::project_dimension_assignments,
      commands::dimension_value_task_count,
      commands::project_decision_dimension_assignments,
      commands::task_assign,
      commands::task_set_role,
      commands::project_roles,
      commands::config_set_language,
      commands::config_set_perf_log,
      commands::config_set_update_check,
      commands::config_set_default_view,
      commands::config_set_autostart,
      commands::set_facet_avatars,
      commands::set_facet_names,
      commands::read_receipts,
      commands::mark_task_seen,
      commands::mark_mailbox_seen,
      commands::mailbox_comment_tasks,
      commands::mailbox_triggered_at,
      commands::inbox_archived,
      commands::inbox_archive,
      commands::inbox_unarchive,
      commands::mailbox_notified_ids,
      commands::mailbox_notified_add,
      commands::pending_nudges,
      commands::mark_nudge_put,
      commands::notify_os,
      commands::run_backup,
      commands::run_restore,
      commands::run_export,
      commands::cancel_data_op,
      commands::ui_language,
      commands::restart_app,
      commands::migration_status,
      commands::migration_retry,
      commands::attachments_for,
      commands::attachment_add,
      commands::attachment_open,
      commands::attachment_save,
      commands::attachment_remove,
      commands::task_commits,
      commands::task_commit_add,
      commands::task_commit_remove,
      commands::task_dependencies,
      commands::task_made_in,
      commands::decision_made_in,
      commands::task_pane_opens_again,
      commands::decision_pane_opens_again,
      commands::reveal_folder,
      commands::open_terminal,
      commands::project_bound_folders,
      commands::project_bind_folder,
      commands::project_unbind_folder,
      commands::folder_open,
      commands::stale_managed_blocks,
      commands::resync_managed_blocks,
      commands::orphan_bindings,
      commands::forget_orphan_bindings,
      commands::pointer_issues,
      commands::repair_pointers,
      commands::hook_offer,
      commands::hook_notices,
      commands::hook_answer,
      commands::handover_notice,
      commands::handover_told,
      commands::tick_banner,
      commands::tick_answer,
      commands::tick_banner_later,
      commands::agent_hook_project_wiring,
      commands::agent_hook_requests,
      commands::agent_hook_answer,
      commands::agent_hook_consent,
      commands::agent_hook_consent_clear,
      commands::mcp_setup,
      commands::mcp_request_for,
      commands::mcp_bundle_write,
      commands::doctor_report,
      commands::doctor_fix,
      commands::open_latest_installer,
      commands::notify_targets,
      commands::notify_target_add,
      commands::notify_target_save,
      commands::notify_target_set_default,
      commands::notify_target_delete,
      commands::notify_target_check,
      commands::notify_target_test,
      commands::project_notify,
      commands::project_notify_set_enabled,
      commands::project_notify_set_mail_to,
      commands::project_notify_select_target,
      commands::project_notify_set_event,
      viewer::viewer_state,
      viewer::viewer_asks_for_setup_again,
      viewer::viewer_app,
      viewer::viewer_setup,
      viewer::viewer_set_carrying,
      viewer::viewer_pairing,
      viewer::viewer_pair_code,
      viewer::viewer_cut_off,
      viewer::viewer_send,
      viewer::viewer_repair,
      wake::wake_probe,
      wake::wake_remember,
      wake::wake_chose,
      wake::wake_forget,
      wake::wake_choices,
      wake::wake_rescan,
      wake::wake_register,
      wake::wake_amend,
      wake::wake_unregister,
      wake::wake_model,
      wake::wake_chose_model,
      wake::wake_forget_model,
      wake::wake_switch,
      agent_models::agent_models,
      agent_models::agent_default_model,
      frames::frame_names,
      frames::panes_without_a_way_back,
      frames::name_frame,
      frames::frame_on_model,
      frames::frame_model,
      commands::project_memo,
      commands::set_project_memo,
      frames::talk_layout,
      frames::save_talk_layout,
      launch::elevated,
      windows::show_ref,
      windows::show_ledger,
      folder::folder_entries,
      folder_git::folder_git_status,
      folder_git::folder_git_log,
      folder_git::folder_git_show,
      folder_git::folder_git_diff,
      folder_git::folder_git_tree_diff,
      folder_git::folder_git_branches,
      folder_git::folder_git_stashes,
      folder_git::folder_git_marks,
      folder_git_write::folder_git_stage,
      folder_git_write::folder_git_unstage,
      folder_git_write::folder_git_commit,
      folder_git_write::folder_git_restore,
      folder_git_write::folder_git_untrack,
      folder_git_write::folder_git_ignore,
      folder_git_write::folder_git_stash,
      folder_git_write::folder_git_stash_pop,
      folder_git_write::folder_git_switch,
      folder_git_write::folder_git_branch_create,
      folder_git_write::folder_git_merge,
      folder_git_write::folder_git_merge_continue,
      folder_git_write::folder_git_merge_abort,
      folder_git_write::folder_git_take,
      folder_git_write::folder_git_fetch,
      folder_git_write::folder_git_pull,
      folder_git_write::folder_git_push,
      folder_git_askpass::folder_git_askpass_said,
      folder_bytes::folder_read,
      folder_bytes::folder_encodings,
      folder::folder_names,
      folder::folder_open_file,
      folder::folder_reveal_file,
      dropped::drop_effect,
      open_with::folder_open_with,
      open_with::folder_open_file_with,
      folder_watch::folder_watch,
      folder_watch::folder_unwatch,
      folder_search::folder_search,
      folder_search::folder_search_stop,
      folder_replace::folder_replace,
      folder_save::folder_save,
      folder_write::folder_make,
      folder_write::folder_rename,
      folder_write::folder_move,
      folder_write::folder_copy,
      trash::folder_trash,
      trash::folder_untrash,
      folder_write::folder_import,
      folder_write::folder_clip_copy,
      folder_write::folder_clip_paste,
      clipboard::clip_files,
      pty::pty_open,
      pty::pty_sessions,
      pty::pty_close,
      pty::pty_attach,
      pty::pty_write,
      pty::pty_brief,
      pty::pty_rename,
      pty::pty_paste_image,
      pty::pty_resize,
      windows::talk_open,
      windows::talk_close,
      windows::talk_ready,
      windows::talk_raise,
      quit::app_quit,
      quit::quit_written,
    ]))
    .build(context)
    .expect("error while building tauri application")
    // Built rather than run, so the loop's own events can be read. The one that is read is the close
    // pressed on a window's own title bar: it is the one way out that arrives without passing
    // through the page, so both the closes that mean something to this side are held here and
    // answered by the module that owns them — the app ending (`quit`), and the talk window going
    // (`windows`). A close on the talk window is never `destroy`, which is what the page's own way
    // out uses, so this holds a person's press and nothing else.
    .run(|app, event| {
      if let tauri::RunEvent::Exit = &event {
        running::release(app);
      }
      if let tauri::RunEvent::WindowEvent {
        label,
        event: tauri::WindowEvent::CloseRequested { api, .. },
        ..
      } = &event
      {
        if quit::is_the_app_ending(app, label) {
          api.prevent_close();
          quit::requested(app);
        } else if label.as_str() == windows::TALK {
          api.prevent_close();
          windows::talk_going(app);
        }
      }
    });
}

#[cfg(all(test, desktop))]
mod tests {
    /// The keys `scripts/build-tauri-manifest.sh` writes into the `platforms` object of every
    /// release. A target naming anything else finds no row and the update simply never arrives, so
    /// the mapping is worth holding against the list it has to hit.
    const PUBLISHED: [&str; 6] = [
        "darwin-aarch64",
        "darwin-x86_64",
        "windows-x86_64",
        "windows-aarch64",
        "linux-x86_64",
        "linux-aarch64",
    ];

    /// Whatever machine this runs on, the key it asks for is one the release actually carries.
    #[test]
    fn updater_target_names_a_published_platform() {
        let target = super::updater_target().expect("a machine Amenbo is built for names a target");
        assert!(
            PUBLISHED.contains(&target.as_str()),
            "the machine answered `{target}`, which no release publishes"
        );
    }
}
