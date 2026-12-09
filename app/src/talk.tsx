// The talk window's entry — the window the workspace is split out into, so the two faces can sit on
// two displays (`AMB-D-753`). It is not opened at launch and is not declared in `tauri.conf.json`:
// the app comes up as one window showing the board, and this one is built when it is asked for
// (`crate::windows`).
//
// **What is in it is the workspace, whole.** The rail, the pages, the split, the files beside
// them — the same component the board puts up, with the same arrangement under it
// (`./shell/WorkspaceFace`). Splitting out is meant to put the workspace on another display, so a
// window that arrived there with one pane and a way back would be a person carrying a terminal out
// rather than moving where they work. The only difference is the one the reader asked for: the
// ledger is not in this window, and the button that says so folds the app back.
//
// **Nothing is handed over to build it.** Which panes there are, whose project each is and which one
// was being worked in are all kept with the arrangement, and the terminals still running are asked
// of the host — the same two questions the board answers when the app folds back into one window.
// So the split says nothing and the window reads everything, which is one answer rather than two
// that can disagree. What does cross afterwards is a press: "start in the workspace", made on the
// board, names a folder this window has to open — and that is an ask, not a state the two windows
// could hold different copies of (`crate::windows::talk_raise`).
//
// The terminals it draws are the ones that were already running in the board, and folding back hands
// them over the same way. Neither end restarts anything — a pane is a drawing of a session, not the
// session (`./talk/terminal`).
//
// What it owns from the start is a name that says which face it holds. Two windows both titled
// "Amenbo" are indistinguishable in the window list, the taskbar and the switcher, and the words
// that tell them apart live in the webview's dictionary rather than in Rust (`AMB-D-396`) — so the
// title is set here rather than in `tauri.conf.json`, which can only hold one fixed string. The
// configured title is the product name, which is what shows for the moment before this runs.
//
// The store is read before anything is drawn, the way the board reads it (`./App`): the face names
// projects, offers folders and writes in the reader's language, and every one of those is the
// snapshot's to answer. A migration is not waited on here — this window is only ever built by a
// board that is already past one.
import { StrictMode, useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { LedgerPlaceDto, OpenInDto } from "./bindings/bindings";
import { AppErrorBoundary } from "./components/AppErrorBoundary";
import { NoticeToast } from "./components/NoticeToast";
import { currentLang, errText, t, tf } from "./core/i18n";
import { invoke } from "./core/ipc";
import { RefNavProvider, type RefNav } from "./core/refNav";
import { followStore, loadSnapshot, subscribe } from "./core/snapshot";
import { writesOn, writeUnwritten } from "./core/unwritten";
import { initTheme } from "./core/theme";
import { initSkin } from "./core/skin";
import { carryOverKeptColumns } from "./talk/columns";
import { ElevationBand } from "./talk/elevation";
import { WorkspaceFace } from "./shell/WorkspaceFace";
import "./styles/tokens.css";
import "./styles/global.css";
import "./components/components.css";
import "./styles/talk.css";

initTheme();
initSkin();
carryOverKeptColumns();

/**
 * Name the window, so a list of windows tells this one from the board (`AMB-D-396`).
 *
 * The name is the face's, not the window's: what was split out is the workspace, whole, and the
 * tab it was split out of says "workspace" too. A window with a name of its own would be a second
 * word for the one thing the reader is looking at — so the title is written from `face.workspace`,
 * the key every other place naming that face already reads.
 */
function retitle(): void {
  void getCurrentWindow()
    .setTitle(tf("app.talkWindow", { face: t("face.workspace") }))
    // Outside Tauri (`npm run dev` in a browser) there is no window to name, and a title that could
    // not be set is not worth failing an otherwise-working window over.
    .catch(() => {});
}

/**
 * The window: the workspace, and above it anything standing that has to be said about the
 * process it runs in.
 *
 * A record clicked here is read on the board, which is the other window — so the navigation seam
 * goes to the host rather than to a screen this page has (`crate::windows::show_ref`). It is the
 * same road a ref clicked inside a pane takes (`./talk/terminal`), and for the same reason: a window
 * cannot raise its sibling.
 */
function TalkWindow() {
  const [elevated, setElevated] = useState(false);
  useEffect(() => {
    // Asked once, and answered for the life of the process: a token is inherited at launch and
    // cannot be handed back (`./talk/elevation`). Nothing answering is nothing established to warn
    // about — a band raised on a failed question would be shown in every browser this page opens in.
    void invoke<boolean>("elevated").then(setElevated).catch(() => {});
  }, []);

  // A folder the ledger asked for, and the project it named — "start in the workspace", pressed on
  // the board while the face is here (`./components/FirstLoop`).
  //
  // It arrives from the host rather than from a press in this tree, for the reason a ref clicked
  // here leaves the same way: the two faces are in two windows, and neither can reach the other
  // (`crate::windows::talk_raise`). What is left to do here is hand it down, because what to do
  // about a folder — open a pane or go to the one already in it — is the face's own
  // (`./shell/WorkspaceFace`). An ask that names a pane instead of a folder travels the same road and
  // is handed down the same way (`AMB-D-897`).
  //
  // `nth` is what makes the same folder pressed twice two answers, the way it does on the board: a
  // second press is a reader saying it again, not a state that has not moved.
  const [openIn, setOpenIn] = useState<{ project: number; dir?: string; pane?: string; run?: number; launch?: number; nth: number } | null>(null);
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen<OpenInDto>("terminal-open-in", (e) => {
          setOpenIn((asked) => ({ ...e.payload, nth: (asked?.nth ?? 0) + 1 }));
        }),
      )
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      // Outside Tauri (`npm run dev` in a browser) there is no host to hear from, and a page that
      // draws the face is worth more than one that failed over a road nothing travels.
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Both ways out of this window write what is unwritten first, and there are two of them: the
  // button below, and the close on the title bar — which the host holds open and asks about, because
  // a window destroyed never unloads the page in it (`crate::windows::talk_going`). The app ending
  // is a third, and it is the app's own ask rather than this window's (`crate::quit`).
  const goAway = useCallback(() => {
    void writeUnwritten().then(() => invoke("talk_close")).catch(() => {});
  }, []);
  useEffect(() => writesOn("talk://going", goAway), [goAway]);
  useEffect(() => writesOn("quit://going", () => void invoke("quit_written").catch(() => {})), []);

  const nav = useMemo<RefNav>(() => ({
    selectTask: (id) => void invoke("show_ref", { kind: "task", id }).catch(() => {}),
    selectDecision: (id) => {
      if (id !== null) void invoke("show_ref", { kind: "decision", id }).catch(() => {});
    },
    // A run's pane followed to the ledger, which is the other window here (`crate::windows::show_ledger`).
    openAutomation: (project, automation, placement) => {
      const place: LedgerPlaceDto = { project, automation, ...(placement === null ? {} : { placement }) };
      void invoke("show_ledger", { place }).catch(() => {});
    },
    openRuns: (project, runs) => {
      const place: LedgerPlaceDto = { project, runs };
      void invoke("show_ledger", { place }).catch(() => {});
    },
    // The sidebar's "see all" under what starts on its own, and the bar's chip of every project's
    // triggers, which names none (`AMB-D-1275`).
    openTriggers: (project) => {
      const place: LedgerPlaceDto = { ...(project === null ? {} : { project }), triggers: true };
      void invoke("show_ledger", { place }).catch(() => {});
    },
    // A value holding a waiting run's tasks back is closed on the ledger's board (`AMB-D-999`).
    openDimension: (project, dimension) => {
      const place: LedgerPlaceDto = { project, dimension };
      void invoke("show_ledger", { place }).catch(() => {});
    },
  }), []);

  return (
    <RefNavProvider value={nav}>
      <div className="talk">
        {elevated && <ElevationBand />}
        {/* What the face has to say in passing — a folder import that stopped on a name, a pane that
            would not start. The bus these arrive on drops what nobody is listening for, and until
            this stood here nobody in this window was (`AMB-T-4668`). */}
        <NoticeToast />
        <WorkspaceFace
          ownWindow
          // Fold the app back to one window. The board is told nothing: this window going is what
          // says it, whether it went from here or from the title bar (`crate::windows`).
          onWindow={goAway}
          // Nothing here is the shell's to say about the face — the window that could not be built
          // is the board's news, and this is the window that was.
          note={null}
          openIn={openIn}
        />
      </div>
    </RefNavProvider>
  );
}

/** The page once the store has answered, or what stopped it answering. */
function TalkPage() {
  // The whole page is rebuilt when the language changes, the way the shell is (`./shell/AppShell`):
  // anything that took a translated word into its own state at mount keeps the old one across a
  // plain re-render, and only a remount re-reads it.
  const lang = useSyncExternalStore(subscribe, currentLang);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    loadSnapshot()
      .then(() => { if (alive) setReady(true); })
      .catch((e: unknown) => { if (alive) setError(errText(e)); });
    // The store moves under this window all the time — the board writes it, and so does this face
    // binding a project's first folder. Held from the first read, the projects on the rail would be
    // the ones there were when the window opened. The board reads each change and hands it over here;
    // only while the board is closed does this window read for itself.
    void followStore().then((un) => { if (alive) unlisten = un; else un(); });
    return () => { alive = false; unlisten?.(); };
  }, []);

  useEffect(retitle, [lang, ready]);

  // Say so, once there is something on the page — the host is holding the open until it hears this,
  // and takes the window away again if it never does (`crate::windows::talk_ready`). An error is as
  // much of an answer as the face is: the reader can see what happened and close the window, which
  // is not true of a window that drew nothing at all. Announced from here rather than from the face
  // below, because the face is what is missing in the case this guards.
  const drawn = ready || error !== null;
  useEffect(() => {
    if (drawn) void invoke("talk_ready").catch(() => {});
  }, [drawn]);

  if (error !== null) {
    return (
      <div style={{ padding: 24, fontFamily: "system-ui", color: "#c0392b" }}>
        <strong>{t("app.loadError")}</strong>
        <pre style={{ whiteSpace: "pre-wrap" }}>{error}</pre>
      </div>
    );
  }
  if (!ready) return <div style={{ padding: 24, fontFamily: "system-ui", opacity: 0.6 }}>{t("app.loading")}</div>;
  return <TalkWindow key={lang} />;
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <AppErrorBoundary>
      <TalkPage />
    </AppErrorBoundary>
  </StrictMode>,
);
