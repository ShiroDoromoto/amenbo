import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent } from "react";
import type { LedgerPlaceDto, RefTargetDto } from "../bindings/bindings";
import { TopBar } from "./TopBar";
import { WorkspaceFace } from "./WorkspaceFace";
import { useNavHistory, NO_SELECTION } from "./navHistory";
import { launchFrameId, paneIdOf } from "../talk/layout";
import { isBlankSpaceClose } from "./outsideClose";
import { endingConfirm } from "./openPanes";
import { Sidebar } from "./Sidebar";
import { BoardScreen } from "../screens/BoardScreen";
import { ActivityFeed } from "../screens/ActivityFeed";
import { AutomationsScreen, type AutoPlace, type AutoTab } from "../screens/AutomationsScreen";
import { UpdateBanner, UpdateCheckFeedback } from "../components/UpdateBanner";
import { HealthBanner } from "../components/HealthBanner";
import { ManagedBlockBanner } from "../components/ManagedBlockBanner";
import { SetupAgainBanner } from "../components/SetupAgainBanner";
import { OrphanBindingBanner } from "../components/OrphanBindingBanner";
import { HandoverBanner } from "../components/HandoverBanner";
import { HookSetupBanner } from "../components/HookSetupBanner";
import { TickBanner } from "../components/TickBanner";
import { ListScreen } from "../screens/ListScreen";
import { SearchScreen } from "../screens/SearchScreen";
import { SettingsScreen } from "../screens/SettingsScreen";
import { CreditsScreen } from "../screens/CreditsScreen";
import { OnboardingScreen } from "../screens/OnboardingScreen";
import { HookConsentModal } from "../screens/HookConsentModal";
import { ViewerUpdate } from "../screens/ViewerUpdate";
import { NudgeHost } from "../screens/NudgeHost";
import { NewProjectScreen } from "../screens/NewProjectScreen";
import { ProjectSettingsScreen } from "../screens/ProjectSettingsScreen";
import { McpAppsScreen } from "../screens/McpAppsScreen";
import { TaskDetailPane } from "../screens/TaskDetailPane";
import { DecisionDetailPane } from "../screens/DecisionDetailPane";
import { TaskComposePane } from "../screens/TaskComposePane";
import { dataAdapter } from "../mock/adapter";
import { checkForUpdatesFresh, inTauri, subscribe } from "../core/snapshot";
import { type Face, getWindowShape, setWindowShape, type WindowShape } from "../core/windowShape";
import { invoke } from "../core/ipc";
import { confirmDialog } from "../core/dialog";
import { clampRightpaneWidth, getRightpaneWidth, setRightpaneWidth } from "../core/rightpaneWidth";
import { clampSidebarWidth, getSidebarWidth, setSidebarWidth, SIDEBAR_COMPACT } from "../core/sidebarWidth";
import { getSidebarCompact, setSidebarCompact } from "../core/sidebarCompact";
import { RefNavProvider, type RunsTab } from "../core/refNav";
import { VisibleProvider } from "../core/visible";
import { PaneSlotProvider } from "./paneSlot";
import { writesOn } from "../core/unwritten";
import { currentLang, errLabel, t, type CmdError } from "../core/i18n";
import { Icon } from "../components/Icon";

/**
 * **What the automations screen has open is part of where you are** (`AMB-D-993`): `tab` is the tab
 * it stands on, `automation` the definition open on its build screen and `automationIn` the project
 * that definition is in, `action` the library action open and `builtin` the built-in open to be read.
 * Each move inside the screen is a place of its own, so ＜/＞ walk through them the way they walk
 * through screens, and the sidebar and what the screen shows never point at two different places.
 *
 * `projectSettings` is the settings screen, carrying the project id in `id`. Reached from the gear in the board toolbar.
 *
 * `placement` is the box that build screen arrives with pressed — from a run's pane, which is read in
 * the workspace and followed here (`AMB-T-5539`). `nth` counts those arrivals, so that a second press
 * on the same button opens the screen again rather than finding it already where it was sent and
 * leaving it as the reader has since moved it.
 *
 * `pick` is the project a screen should arrive already holding — the one the creation screen just
 * raised, carried into the MCP screen so its rows open on it (`AMB-D-684`), and the one the automations
 * screen's pulldown arrives on. It is part of where you
 * are rather than a message passed alongside, so ＜/＞ land back on the same screen holding the same
 * project; a way in that names no project simply leaves it off.
 */
export type Nav = {
  type: "view" | "project" | "projectSettings";
  id: string;
  pick?: number;
  tab?: AutoTab;
  automation?: number;
  automationIn?: number;
  action?: number;
  builtin?: string;
  placement?: number;
  /** The trigger that build screen arrives with its card open — pressed on the "triggers" tab. */
  trigger?: number;
  /** On a project: the axis its classification panel opens on (`openDimension`). */
  dimension?: number;
  nth?: number;
};

/**
 * Where a new task gets created. A task only gets placed in a project; classification (assigning it to a
 * dimension) is added afterwards from the task detail. `label` is the heading of the compose pane (the project
 * name), while write routing resolves from `projectId`.
 */
export type ComposeTarget = { projectId: number; label: string };

/** The smart views opened in the list screen. Browsing completed work is a project's list view plus a status:done filter. */
const LIST_VIEWS = ["inbox", "due"];

/**
 * The app frame. Nav and the right-pane selection are folded into a single Location on the history stack (so ＜/＞
 * restore both, and there is no second source of truth); only the transient compose pane stays off the history and
 * takes precedence over the selection when rendering. The language (config.language) lives outside the store, so it
 * never rides watchStore's store-changed — but setLanguage fires the snapshot listeners after its ack, so we
 * subscribe to `currentLang` and key the shell root on it: a switch remounts everything below, which is how
 * unsubscribed chrome and useQuery-driven screens pick up the new language (AppShell's own nav history and
 * right-pane width survive). Nothing is asked on a first launch: the language comes from the OS (App settles it),
 * the theme follows the OS, and the two display names start on their defaults — all three are the settings
 * screen's to change afterwards.
 */
export function AppShell() {
  // The initial screen is the first real project, resolved without regard to the current directory. With none at
  // all (no store on this machine = an explicit empty state) we show onboarding. No task is selected by default.
  const [initialNav] = useState<Nav>(() => {
    const first = dataAdapter.listProjects()[0];
    return first ? { type: "project", id: String(first.id) } : { type: "view", id: "onboarding" };
  });
  const { loc, go, back, forward, prev, canBack, canForward } = useNavHistory(initialNav);
  const nav = loc.nav;
  // The right-pane selection is derived from the current Location (no separate state; ＜/＞ restore the selection too).
  const selectedTaskId = loc.sel.type === "task" ? loc.sel.id : null;
  const selectedDecisionId = loc.sel.type === "decision" ? loc.sel.id : null;
  const [compose, setCompose] = useState<ComposeTarget | null>(null);

  // Has the hooks question had its turn? The setup banner reports on the same repositories the modal asks about, so it
  // waits for this rather than talking over it — and reads the disk only once the answers have been written to it.
  // The modal may report done more than once; latching a boolean is what makes that harmless. A nudge waits on it too,
  // for the other reason: not the same subject, but the same screen (see the question order at the end of the render).
  const [hooksAsked, setHooksAsked] = useState(false);
  const onHooksAsked = useCallback(() => setHooksAsked(true), []);

  const lang = useSyncExternalStore(subscribe, currentLang);

  // The app menu's "check for updates" action reports its progress here: `checking` while the fresh query runs, then
  // `null` when an update was found (the UpdateBanner takes over), or `uptodate` / `error` as a short-lived note.
  const [updateCheck, setUpdateCheck] = useState<"checking" | "uptodate" | "error" | null>(null);
  // Bumped each time a manual check surfaces an offer, so the UpdateBanner can lift a session dismissal the user has
  // now explicitly overridden by asking again (its persistent dismissal is already cleared in `checkForUpdatesFresh`).
  const [updateRecheck, setUpdateRecheck] = useState(0);
  // Whether the Viewer update screen is up. Held here rather than in the band that opens it: the band goes down
  // once the server answers with the new build, and the screen saying how the press went must outlive that.
  const [viewerUpdateOpen, setViewerUpdateOpen] = useState(false);
  // The slot the project header (the board toolbar) renders into. grid-area:header is a row spanning the full width
  // of main plus the right pane; BoardScreen portals its toolbar in here and the right pane sits below it.
  // A callback ref keeps the DOM node in state so the re-render after it settles can hand the portal target to the child.
  const [headerSlot, setHeaderSlot] = useState<HTMLDivElement | null>(null);

  // The left sidebar's width (a device-local, persisted UI setting). Dragging the right-edge handle widens it, up to
  // ~40% of the window; core/sidebarWidth owns the default and the bounds.
  const [sidebarWidth, setSidebarWidthState] = useState(() => getSidebarWidth());
  // pointerdown on the right-edge handle starts the drag: while moving we update state for immediate feedback, and
  // persist on pointerup. Width = the pointer's distance from the left edge of the viewport (sidebarWidth clamps it).
  const startSidebarResize = useCallback((e: ReactPointerEvent) => {
    e.preventDefault();
    const onMove = (ev: PointerEvent) => setSidebarWidthState(clampSidebarWidth(ev.clientX));
    const onUp = (ev: PointerEvent) => {
      document.removeEventListener("pointermove", onMove);
      document.removeEventListener("pointerup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      setSidebarWidthState(setSidebarWidth(ev.clientX));
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    document.addEventListener("pointermove", onMove);
    document.addEventListener("pointerup", onUp);
  }, []);

  // Whether the sidebar is drawn compact — a device-local, persisted UI setting. The control for it is
  // at the foot of the column itself (`./Sidebar`), which is where it can be reached at either width;
  // core/sidebarCompact owns persistence.
  const [sidebarCompact, setSidebarCompactState] = useState(() => getSidebarCompact());
  const onSidebarCompact = useCallback((want: boolean) => {
    setSidebarCompactState(setSidebarCompact(want));
  }, []);

  // Which face this window is showing, and whether the workspace has a window of its own
  // (`AMB-D-753`). A launch shows the ledger; the shape is what the machine was last used in.
  const [face, setFace] = useState<Face>("tasks");
  const [shape, setShapeState] = useState<WindowShape>(() => getWindowShape());
  // Has the workspace been asked for in this window at all? Until it has, there is no pane and no
  // shell — a launch that never leaves the ledger starts no process it was not asked to. Once asked
  // it stays true, because the face is hidden rather than taken down (`WorkspaceFace`).
  const [workspaceAsked, setWorkspaceAsked] = useState(false);
  const hostsWorkspace = shape === "one" && workspaceAsked;
  // Whether there is a workspace for a run to draw its panes in — what the press that starts one is
  // refused on when there is not (`../screens/AutomationBuildScreen`). Split out, it is the belief
  // this window works from everywhere else: the other window is asked for rather than checked, and
  // where the belief is wrong the raise is what discovers it (`goToTalkWindow`).
  const workspaceOpen = shape === "two" || hostsWorkspace;
  // The project the reader came to the workspace from, and nothing where they came from nowhere. A
  // launch puts the ledger on the first project by itself (`initialNav`), which is not a reader
  // saying what their workspace is about — a face handed that would open on it every launch instead
  // of on the project the last run was left on (`./WorkspaceFace`, `AMB-T-4517`).
  const cameFromProject = nav !== initialNav && nav.type === "project" ? Number(nav.id) : null;
  // Splitting out and folding back are the same move seen from either end, and both go through the
  // shape: the window is opened and closed by the effect below, so every way into two windows — the
  // button, and a launch that remembers being two — arrives at the same place.
  const setShape = useCallback((next: WindowShape) => setShapeState(setWindowShape(next)), []);
  // The window the workspace was split out into failing to become one. It is the one failure here a
  // person has to be told about, because they asked for the window and would otherwise watch the
  // button do nothing — and it is told on the face they are put back on, which is where they were
  // going. Two things can fail: the platform refusing to build the window at all, and a window that
  // was built around a page that never drew (`crate::windows::talk_open`).
  const [windowError, setWindowError] = useState<string | null>(null);
  // Whether an open is still out. The window is not this window's to watch, so what says the app is
  // doing something is the request not having come back yet — and the wait is real, since the host
  // holds the answer until the other window says it drew.
  const [opening, setOpening] = useState(false);
  /**
   * One window again, with the workspace as its face — and `note` to say why, where there is a why.
   *
   * Every way the second window can fail to be there ends here: it was refused, it drew nothing, or
   * it went without this window hearing. The reader was on their way to the workspace in all three,
   * so this is where they are put, and `workspaceAsked` is set because the face is only hosted once
   * it has been asked for — a launch that came up believing it was two windows never asked.
   */
  const foldBackToWorkspace = useCallback((note: string | null) => {
    setWindowError(note);
    setShapeState(setWindowShape("one"));
    setWorkspaceAsked(true);
    setFace("workspace");
  }, []);
  /**
   * A press meant for the workspace, made while this window believes the workspace is in the other one.
   *
   * It asks for that window rather than opening one, because opening is what a press means only when
   * the reader asked for two windows — and here they are asking to *see* the workspace. A `false`
   * means the belief was wrong and there is no window: the reader is put back on the face here
   * rather than left pressing at nothing, which is what a raise of a window that is not there
   * silently was (`crate::windows::talk_raise`).
   *
   * `openIn` is what the press was carrying, where it carried anything: the folder to work in and
   * whose project it is, handed on to the window that has the face. Raising without it would put the
   * reader in front of the workspace with nothing opened, which is not what they pressed.
   */
  const goToTalkWindow = useCallback((instead: () => void, openIn?: { project: number; dir?: string; pane?: string; run?: number; launch?: number }) => {
    void invoke<boolean>("talk_raise", { openIn: openIn ?? null })
      .then((there) => { if (!there) instead(); })
      .catch(instead);
  }, []);
  // Whether the window the shape is about to open was asked for by a press, and so comes to the
  // front. A launch restoring the shape was not asking for anything, and the window the user is
  // looking at is this one — "nothing comes forward but what somebody pressed" (`AMB-D-753`).
  const raiseTalk = useRef(false);
  // Nothing else travels with the press. What the window draws is the workspace whole, and the
  // face reads the arrangement this run holds and takes up the terminals still running — the same two
  // questions it answers when the app folds back into one window (`./WorkspaceFace`, `../talk.tsx`).
  useEffect(() => {
    if (!inTauri()) return;
    if (shape !== "two") {
      void invoke("talk_close").catch(() => {});
      return;
    }
    const raise = raiseTalk.current;
    raiseTalk.current = false;
    setOpening(true);
    void invoke("talk_open", { raise })
      .catch((e: unknown) => {
        // Back to one window, where the workspace still is: what was split out is put back rather
        // than left pointing at a window that was never built, or at one that was built and drew
        // nothing.
        foldBackToWorkspace(errLabel(e as CmdError));
      })
      .finally(() => setOpening(false));
  }, [shape, foldBackToWorkspace]);
  // The talk window going away, however it went: the button that folds the app back, and the title
  // bar's close, which is the one an app that only watched its own button would miss. Either way the
  // terminal is still running and is now nobody's to draw, so this window takes it and shows it —
  // landing where the user was looking when they closed the other window.
  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen("talk://closed", () => {
          setShape("one");
          setWorkspaceAsked(true);
          setFace("workspace");
        }),
      )
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [setShape]);
  // Pressing a segment. With the workspace in a window of its own there is nothing to switch to here,
  // so the press raises that window instead — and never opens a second one (`windows::talk_open`).
  const selectFace = useCallback((next: Face) => {
    if (next === "workspace" && shape === "two") {
      goToTalkWindow(() => foldBackToWorkspace(null));
      return;
    }
    if (next === "workspace") setWorkspaceAsked(true);
    setFace(next);
  }, [shape, goToTalkWindow, foldBackToWorkspace]);
  // The folder the ledger has asked the workspace to work in, whose project it is, and a count of the
  // asking: the face is a component, so what it is handed is where to work rather than a call to make
  // (`./WorkspaceFace`).
  const [openIn, setOpenIn] = useState<{ project: number; dir?: string; pane?: string; run?: number; launch?: number; nth: number } | null>(null);
  // An asking is for the face that is up when it is made. Once the face comes down it has been
  // answered, and a face stood again on folding back would answer it a second time — standing the
  // pane that was closed since, or starting a terminal in the folder again.
  useEffect(() => {
    if (!hostsWorkspace) setOpenIn(null);
  }, [hostsWorkspace]);
  /**
   * "Start in the workspace" — the one move the first loop offers (`../components/FirstLoop`).
   *
   * With the workspace split out into a window of its own, this window has no face to hand the folder
   * to — so the pair goes out to the host, which raises that window and hands it on
   * (`crate::windows::talk_raise`). **The press does the same thing in either shape**: a pane opens
   * in the folder that was pressed for. Raising the window and leaving the folder behind was a
   * button that did one thing in one window and another in two, with nothing on the screen to say
   * which (`AMB-T-4507`).
   *
   * **The project comes from the screen that was pressed on, and is not worked out here.** A pane
   * belongs to a project (`../talk/layout`), and the screens the button is on each know which one
   * they are about — the board from the project it draws, the completion step from the project it
   * has just made. Reading it off the navigation instead would be right on the board and wrong on
   * that step, where what is being looked at is a view and not a project at all (`AMB-T-3708`).
   */
  const startTerminalIn = useCallback((project: number, dir: string) => {
    const here = () => {
      setOpenIn((asked) => ({ project, dir, nth: (asked?.nth ?? 0) + 1 }));
      setWorkspaceAsked(true);
      setFace("workspace");
    };
    if (shape === "two") {
      // And where that window turns out not to exist, the folder is not dropped along with the
      // belief: the reader asked to work in it, and this window can now host the face that does.
      goToTalkWindow(() => { foldBackToWorkspace(null); here(); }, { project, dir });
      return;
    }
    here();
  }, [shape, goToTalkWindow, foldBackToWorkspace]);

  /**
   * **Go to a place in the workspace, by its id** — the pane a record was made in
   * (`AMB-D-897`, `../components/MadeIn`), or the one a run is drawn in.
   *
   * It travels the road "start in the workspace" travels, and for the same reason: the press is made
   * on the ledger and the face that answers it may be in the other window. What is different is what
   * it names — a pane rather than a folder — and the face does with it what only it can: go to that
   * place where it is on the screen, and stand it again under the same id where it is not
   * (`./WorkspaceFace`).
   *
   * **The way back into the conversation is not carried here.** It is already on that frame by the
   * time this runs — put there by the press, host-side, off the record itself
   * (`crate::commands::task_pane_opens_again`).
   */
  const goToPlace = useCallback((project: number, pane: string, run?: number, launch?: number) => {
    const here = () => {
      setOpenIn((asked) => ({ project, pane, run, launch, nth: (asked?.nth ?? 0) + 1 }));
      setWorkspaceAsked(true);
      setFace("workspace");
    };
    if (shape === "two") {
      goToTalkWindow(() => { foldBackToWorkspace(null); here(); }, { project, pane, run, launch });
      return;
    }
    here();
  }, [shape, goToTalkWindow, foldBackToWorkspace]);

  /** Go to the pane a task or a decision was made in (`AMB-D-897`, `../components/MadeIn`). */
  const goToPane = useCallback(
    (project: number, pane: string) => goToPlace(project, pane),
    [goToPlace],
  );

  /**
   * **Go to the pane a run is drawn in**, pressed on a row of the "running" tab
   * (`../screens/RunningTab`).
   *
   * It is the same road, and what it adds is the run: a run's place is worked out from the run
   * rather than drawn fresh (`../talk/layout`), and where nothing stands under that id yet — a run
   * still waiting for a lane has no pane — the face stands one **for the run**. Opened as an
   * ordinary empty pane it would carry the right id and not the run, and the step that opened next
   * would stand a second pane under the same id.
   *
   * **A run of a launch goes to its launch's pane** (`AMB-D-1123`): one launch is one pane, and the run
   * is the seat put in front in it (`../talk/layout`'s `Frame.launch`). A run kept from before launches
   * goes to a pane of its own.
   *
   * **A launch with no run yet goes to its pane all the same** (`run` null): Start on an automation
   * waiting for a task to take opens the launch and no run (`../components/StartAutomation`), and the
   * pane is stood with no seat in front.
   */
  const goToRun = useCallback(
    (project: number, run: number | null, launch?: number | null) => {
      if (run !== null) goToPlace(project, paneIdOf(run, launch), run, launch ?? undefined);
      else if (launch != null) goToPlace(project, launchFrameId(launch), undefined, launch);
    },
    [goToPlace],
  );


  // "Open in a separate window". The face comes down as the shape changes, leaving the terminals in
  // its panes running for the window that is about to draw them, and this window goes back to the
  // ledger — the face it is now the only one of.
  const splitOutWorkspace = useCallback(() => {
    setWindowError(null);
    raiseTalk.current = true;
    setFace("tasks");
    setShape("two");
  }, [setShape]);

  const rightpaneRef = useRef<HTMLDivElement>(null);
  // A build screen's panel, drawn into the same column (`./paneSlot`): how many panels are asking for
  // it, and the element they are portalled into once the column stands.
  const [paneClaims, setPaneClaims] = useState(0);
  const [paneSlotEl, setPaneSlotEl] = useState<HTMLElement | null>(null);
  const claimPane = useCallback(() => {
    setPaneClaims((n) => n + 1);
    return () => setPaneClaims((n) => n - 1);
  }, []);
  const paneSlot = useMemo(() => ({ slot: paneSlotEl, claim: claimPane }), [paneSlotEl, claimPane]);
  // The right pane's width (a device-local, persisted UI setting). Dragging the left-edge handle widens it, up to
  // ~50% of the window; core/rightpaneWidth owns the default and the bounds.
  const [rightWidth, setRightWidth] = useState(() => getRightpaneWidth());
  // pointerdown on the left-edge handle starts the drag: while moving we update state for immediate feedback, and
  // persist on pointerup. Width = the distance from the right edge of the viewport to the pointer (rightpaneWidth clamps it).
  const startResize = useCallback((e: ReactPointerEvent) => {
    e.preventDefault();
    const onMove = (ev: PointerEvent) => setRightWidth(clampRightpaneWidth(window.innerWidth - ev.clientX));
    const onUp = (ev: PointerEvent) => {
      document.removeEventListener("pointermove", onMove);
      document.removeEventListener("pointerup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      setRightWidth(setRightpaneWidth(window.innerWidth - ev.clientX));
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    document.addEventListener("pointermove", onMove);
    document.addEventListener("pointerup", onUp);
  }, []);
  // Whether the right pane (detail / compose) holds unsaved input. Each pane reports it through onDirtyChange, and
  // it guards against data loss before an outside click or the cross closes the pane (a ref, so we read the latest value
  // without adding a subscription).
  const rightDirtyRef = useRef(false);
  const setRightDirty = useCallback((dirty: boolean) => { rightDirtyRef.current = dirty; }, []);

  // The shared gate that interposes a discard confirmation when there is unsaved input. Returns true (and clears dirty) on OK, or when it was already clean.
  const guardDirty = useCallback(async (): Promise<boolean> => {
    if (rightDirtyRef.current && !(await confirmDialog(t("pane.discardConfirm")))) return false;
    rightDirtyRef.current = false;
    return true;
  }, []);

  const selectTask = useCallback(async (id: number): Promise<boolean> => {
    if (id === selectedTaskId && compose === null) return true;
    if (!(await guardDirty())) return false;
    setCompose(null);
    go({ nav, sel: { type: "task", id } });
    return true;
  }, [selectedTaskId, compose, guardDirty, nav, go]);
  const [replyFocus, setReplyFocus] = useState<{ taskId: number; nonce: number } | null>(null);
  const replyToTask = useCallback(async (id: number) => {
    if (await selectTask(id)) setReplyFocus((prev) => ({ taskId: id, nonce: (prev?.nonce ?? 0) + 1 }));
  }, [selectTask]);
  const [editFocus, setEditFocus] = useState<{ taskId: number; commentId: number; nonce: number } | null>(null);
  const editCommentInTask = useCallback(async (taskId: number, commentId: number) => {
    if (await selectTask(taskId)) {
      setEditFocus((prev) => ({ taskId, commentId, nonce: (prev?.nonce ?? 0) + 1 }));
    }
  }, [selectTask]);
  // Reports whether the decision is now the selection, the way `selectTask` does: a refused discard is the one path
  // that leaves it where it was, and the callers below must not act on a move that did not happen.
  const selectDecision = useCallback(async (id: number | null): Promise<boolean> => {
    if (id === null && selectedDecisionId === null && compose === null) return true;
    if (id !== null && id === selectedDecisionId && compose === null) return true;
    if (!(await guardDirty())) return false;
    setCompose(null);
    go({ nav, sel: id === null ? NO_SELECTION : { type: "decision", id } });
    return true;
  }, [selectedDecisionId, compose, guardDirty, nav, go]);
  // The decision-side twins of replyToTask / editCommentInTask, for the activity feed's decision rows.
  const [decisionReplyFocus, setDecisionReplyFocus] = useState<{ decisionId: number; nonce: number } | null>(null);
  const replyToDecision = useCallback(async (id: number) => {
    if (await selectDecision(id)) setDecisionReplyFocus((prev) => ({ decisionId: id, nonce: (prev?.nonce ?? 0) + 1 }));
  }, [selectDecision]);
  const [decisionEditFocus, setDecisionEditFocus] =
    useState<{ decisionId: number; commentId: number; nonce: number } | null>(null);
  const editDecisionCommentIn = useCallback(async (decisionId: number, commentId: number) => {
    if (await selectDecision(decisionId)) {
      setDecisionEditFocus((prev) => ({ decisionId, commentId, nonce: (prev?.nonce ?? 0) + 1 }));
    }
  }, [selectDecision]);

  const openCompose = (target: ComposeTarget) => {
    setCompose(target);
  };
  // After a save, delete or create we simply close (nothing is unsaved). Clear dirty and push a Location with no selection.
  const closeRight = useCallback(() => {
    rightDirtyRef.current = false;
    setCompose(null);
    setReplyFocus(null);
    setDecisionReplyFocus(null);
    go({ nav, sel: NO_SELECTION });
  }, [go, nav]);
  const afterCreate = (newId: number | null) => {
    rightDirtyRef.current = false;
    setCompose(null);
    go({ nav, sel: newId !== null ? { type: "task", id: newId } : NO_SELECTION });
  };
  // Switching nav (project / view) does not carry the right-pane selection over: push a Location with no selection.
  const navTo = useCallback((n: Nav) => { go({ nav: n, sel: NO_SELECTION }); }, [go]);
  // The escape hatch for when a project leaves the list through archive or delete (the settings screen's onGone).
  // Go to the first project still in the refetched snapshot, or to onboarding if there is none.
  const goToFirstProject = useCallback(() => {
    const first = dataAdapter.listProjects()[0];
    navTo(first ? { type: "project", id: String(first.id) } : { type: "view", id: "onboarding" });
  }, [navTo]);
  const goBack = useCallback(async () => { if (await guardDirty()) back(); }, [back, guardDirty]);
  const goForward = useCallback(async () => { if (await guardDirty()) forward(); }, [forward, guardDirty]);
  // Closing via a click on blank space (outside a row or card), the cross, or Cancel. With unsaved input we interpose the discard confirmation and close only on OK.
  const requestCloseRight = useCallback(async () => {
    if (!(await guardDirty())) return;
    closeRight();
  }, [guardDirty, closeRight]);

  // Re-clamp the current widths on every resize, so shrinking the window cannot leave a pane over its cap (the right
  // pane at ~50%, the sidebar at ~40% of the window).
  useEffect(() => {
    const onResize = () => {
      setRightWidth((w) => clampRightpaneWidth(w));
      setSidebarWidthState((w) => clampSidebarWidth(w));
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      // Where a click on a toast lands: the inbox, which is the one thing a toast is ever about. The
      // host has already raised the window it is in.
      .then(({ listen }) => listen("notification-activated", () => navTo({ type: "view", id: "inbox" })))
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [navTo]);

  // A ref followed out of a pane — drawn in the terminal itself, or listed on the band under it
  // (`AMB-D-897`). The host has already brought this window forward and settled what was clicked
  // (`crate::windows::show_ref`); what is left is the move this shell alone knows how to make, and it
  // is the same one an in-body ref makes — down to the unsaved-input confirmation, which a ref
  // arriving from the other window has no more right to walk past than one clicked here.
  //
  // **And the ledger is put up, because the pane it came from may be a face of this window.** Split
  // out, the pane is in the other window and this one was already showing the ledger; in one window
  // the two are faces of the same window, and a selection made behind the workspace is a press
  // that opened nothing anybody can see. It is the move the file face beside the panes already makes
  // for the refs it draws (`../files/FilesPanel`, `AMB-D-747`) — and it is made only where the
  // selection actually happened, so a discard the reader refused does not move them off their pane.
  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) => listen<RefTargetDto>("ref-activated", ({ payload }) => {
        const selected = payload.kind === "task" ? selectTask(payload.id) : selectDecision(payload.id);
        void selected.then((went) => { if (went) setFace("tasks"); });
      }))
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [selectTask, selectDecision]);

  // The app menu's "check for updates" click arrives as a Tauri event (menu.rs → lib.rs). Run the fresh check and let
  // the outcome drive the feedback note; `available` clears the note because the UpdateBanner shows the offer instead.
  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen("menu://check-updates", () => {
          setUpdateCheck("checking");
          void checkForUpdatesFresh().then((r) => {
            setUpdateCheck(r === "available" ? null : r);
            if (r === "available") setUpdateRecheck((n) => n + 1); // lift any session dismissal for the surfaced offer
          });
        }),
      )
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // The app was asked to end while terminals were still running (`crate::quit`). The host has already decided
  // there is something to lose; what is said here is what that is — every terminal open in the process, and
  // nothing about what any of them was doing (`AMB-D-858`). The one thing it does name is the providers whose
  // panes will not be in their conversation on the next run, because the plain sentence promises they all
  // will be (`./openPanes`).
  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) =>
        listen("quit://asked", () => {
          void (async () => {
            if (!await confirmDialog(await endingConfirm("quit.confirm", "quit.confirmNotAll"))) return;
            await invoke("app_quit");
          })();
        }),
      )
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // The app is ending for certain now, and this window is asked for the sentence it has typed and
  // not yet written before the process goes (`crate::quit`). Every ordinary way out of the draft
  // page writes it already; `exit` is the one that unloads nothing (`../core/unwritten`).
  useEffect(() => {
    if (!inTauri()) return;
    return writesOn("quit://going", () => void invoke("quit_written").catch(() => {}));
  }, []);

  const isTaskScreen = nav.type === "project" || (nav.type === "view" && LIST_VIEWS.includes(nav.id));
  const isActivityScreen = nav.type === "view" && nav.id === "activity";
  // Search shows the pane for the same reason activity does: its rows name tasks and decisions both, and
  // the excerpt is a pointer — pressing it has to land somewhere that holds the whole of what it points at.
  const isSearchScreen = nav.type === "view" && nav.id === "search";
  const hasDetail = (isTaskScreen || isActivityScreen || isSearchScreen)
    && (selectedTaskId !== null || compose !== null || selectedDecisionId !== null);
  // A panel asking for the column wins it over a detail left open: it is what the reader just pressed.
  // The detail is hidden rather than taken down, so what was typed into it is there when the panel closes.
  const paneClaimed = paneClaims > 0;
  const showDetail = hasDetail && !paneClaimed;
  const showRight = paneClaimed || hasDetail;

  // A run's pane reads in the workspace and is followed on the ledger's automations, so both moves put the ledger up —
  // in one window the workspace is the face in front of it (`AMB-T-5539`).
  const arrivals = useRef(0);
  const openAutomation = useCallback((project: number, automation: number, placement: number | null) => {
    arrivals.current += 1;
    navTo({
      type: "view",
      id: "automations",
      pick: project,
      automation,
      automationIn: project,
      ...(placement === null ? {} : { placement }),
      nth: arrivals.current,
    });
    setFace("tasks");
  }, [navTo]);
  const openRuns = useCallback((project: number, tab: RunsTab) => {
    arrivals.current += 1;
    navTo({ type: "view", id: "automations", pick: project, tab, nth: arrivals.current });
    setFace("tasks");
  }, [navTo]);
  const openTriggers = useCallback((project: number | null) => {
    arrivals.current += 1;
    navTo({ type: "view", id: "automations", pick: project ?? undefined, tab: "triggers", nth: arrivals.current });
    setFace("tasks");
  }, [navTo]);
  const openWorkspace = useCallback(() => selectFace("workspace"), [selectFace]);
  // The other way: a record pressed on the workspace opens on the ledger. Held steady, since the
  // workspace's panes read the navigation built from it (`useLedgerNav`).
  const openLedger = useCallback(() => setFace("tasks"), []);
  // `nth` makes a second press on the same axis a new arrival, so the panel opens again after being closed.
  const openDimension = useCallback((project: number, dimension: number) => {
    arrivals.current += 1;
    navTo({ type: "project", id: String(project), dimension, nth: arrivals.current });
    setFace("tasks");
  }, [navTo]);
  // A move inside the automations screen, pushed like any other (`AMB-D-993`).
  const goInAutomations = useCallback(
    (place: AutoPlace) => navTo({ type: "view", id: "automations", ...place }),
    [navTo],
  );
  // The screen's own "back": ＜ where the place before is on this screen too, so the two walk one
  // trail; the list otherwise, since the press says it goes back to the list and not off the screen.
  const backInAutomations = useCallback(() => {
    if (prev?.nav.type === "view" && prev.nav.id === "automations") {
      void goBack();
      return;
    }
    navTo({ type: "view", id: "automations", pick: nav.pick, tab: nav.tab });
  }, [prev, goBack, navTo, nav.pick, nav.tab]);
  const refNav = useMemo(
    () => ({ selectTask, selectDecision, openAutomation, openRuns, openTriggers, openWorkspace, openDimension }),
    [selectTask, selectDecision, openAutomation, openRuns, openTriggers, openWorkspace, openDimension],
  );

  // A run's pane followed from the workspace's own window (`AMB-T-5539`). The host has brought this
  // window forward (`crate::windows::show_ledger`); which screen that is, is this shell's move, the
  // same one the pane makes where both are faces of one window.
  useEffect(() => {
    if (!inTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/event")
      .then(({ listen }) => listen<LedgerPlaceDto>("ledger-activated", ({ payload }) => {
        const project = payload.project ?? null;
        if (payload.triggers === true && payload.automation === undefined && payload.dimension === undefined) {
          openTriggers(project);
        } else if (project === null) {
          // Every other place is one project's, and one with none named is not a place.
        } else if (payload.dimension !== undefined) {
          openDimension(project, payload.dimension);
        } else if (payload.automation !== undefined) {
          openAutomation(project, payload.automation, payload.placement ?? null);
        } else {
          openRuns(project, payload.runs ?? "history");
        }
      }))
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [openAutomation, openRuns, openTriggers, openDimension]);

  // Only the detail closes on a blank-space click. A build panel sits beside a picture whose every box
  // and line is a press, and it closes with its own ×.
  useEffect(() => {
    if (!showDetail) return;
    const onDown = (e: PointerEvent) => {
      if (isBlankSpaceClose(e.target as Node | null, rightpaneRef.current)) {
        void requestCloseRight(); // A blank-space click closes the pane (confirming the discard if there is unsaved input)
      }
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [showDetail, requestCloseRight]);

  return (
    <RefNavProvider value={refNav}>
    <PaneSlotProvider value={paneSlot}>
    <div className="shell" key={lang}>
      <TopBar
        onBack={goBack}
        onForward={goForward}
        canBack={canBack}
        canForward={canForward}
        face={face}
        onSelectFace={selectFace}
      />
      {/* Every band the app can raise, stacked in one place. They share a row of the shell rather than
          claiming one each: the grid needs a definite row per child, and news does not arrive one item
          at a time — an update and a broken pointer can stand together, and each further band would
          otherwise have to be given a row of its own before it could be added. */}
      <div className="shell__banners">
        <UpdateBanner recheck={updateRecheck} />
        <UpdateCheckFeedback state={updateCheck} onDismiss={() => setUpdateCheck(null)} />
        <HealthBanner />
        <ManagedBlockBanner />
        <SetupAgainBanner onUpdate={() => setViewerUpdateOpen(true)} />
        <OrphanBindingBanner />
        {/* Ahead of the hooks warning: this one explains something that has already happened to the
            app the reader just opened, and reading it first is what makes the missing plugin screens
            make sense. */}
        <HandoverBanner />
        <HookSetupBanner asked={hooksAsked} />
        <TickBanner />
        {/* The open that is still out. It is a band rather than something on the workspace segment
            because the face has already come down by now — the shape changed as the press landed —
            so the only place left to say anything is the board the reader is looking at. */}
        {opening && (
          <div className="healthbanner" role="status">
            <Icon name="newWindow" size="lg" />
            <div className="healthbanner__body">
              <div className="healthbanner__title">{t("face.opening")}</div>
            </div>
          </div>
        )}
      </div>
      {/* The workspace, kept up from the moment it is first asked for. `hidden` is what the
          other face being up means here: taking this down would take the emulator with it, and the
          agent running in the pane would have nowhere to come back to (`AMB-D-753`). */}
      {hostsWorkspace && (
        <div className="shell__workspace" hidden={face !== "workspace"}>
          <VisibleProvider visible={face === "workspace"}>
            <WorkspaceFace
              onWindow={splitOutWorkspace}
              note={windowError}
              projectId={cameFromProject}
              onOpenLedger={openLedger}
              openIn={openIn}
            />
          </VisibleProvider>
        </div>
      )}
      <div
        className={`shell__body ${showRight ? "" : "shell__body--no-right"}`}
        hidden={face === "workspace"}
        // Compact is one width and not a width anybody dragged, so the column is handed that number
        // rather than the one the handle keeps: what was dragged is the named width, and it is still
        // there to come back to (`../core/sidebarWidth`).
        style={{
          "--rightpane-w": `${rightWidth}px`,
          "--sidebar-w": `${sidebarCompact ? SIDEBAR_COMPACT : sidebarWidth}px`,
        } as CSSProperties}
      >
        <div className="sidebar-wrap">
          <Sidebar nav={nav} onNav={navTo} compact={sidebarCompact} onCompact={onSidebarCompact} />
          {/* The handle is the named width's. Compact is not a width a drag can land on, so there is
              nothing here to take hold of while the column is folded. */}
          {!sidebarCompact && (
            <div
              className="sidebar__resizer"
              role="separator"
              aria-orientation="vertical"
              title={t("sidebar.resize")}
              onPointerDown={startSidebarResize}
            />
          )}
        </div>

        {/* The full-width slot for the project header (the board toolbar is portalled in here). */}
        <div className="shell__header" ref={setHeaderSlot} />

        <div className="main">
          {nav.type === "project" && (
            <BoardScreen
              projectId={Number(nav.id)}
              headerSlot={headerSlot}
              selectedTaskId={selectedTaskId}
              onSelectTask={selectTask}
              selectedDecisionId={selectedDecisionId}
              onSelectDecision={selectDecision}
              onComposeTask={openCompose}
              onOpenSettings={() => navTo({ type: "projectSettings", id: nav.id })}
              onStartTerminal={startTerminalIn}
              onOpenAutomations={() => navTo({ type: "view", id: "automations", pick: Number(nav.id) })}
              openDimensionAt={nav.dimension === undefined ? undefined : { dimension: nav.dimension, nth: nav.nth ?? 0 }}
            />
          )}
          {nav.type === "projectSettings" && (
            <ProjectSettingsScreen
              projectId={Number(nav.id)}
              onBack={() => navTo({ type: "project", id: nav.id })}
              onGone={goToFirstProject}
              onOpenMcp={() => navTo({ type: "view", id: "mcp" })}
            />
          )}
          {nav.type === "view" && LIST_VIEWS.includes(nav.id) && (
            <ListScreen viewId={nav.id} headerSlot={headerSlot} selectedTaskId={selectedTaskId} onSelectTask={selectTask} />
          )}
          {nav.type === "view" && nav.id === "activity" && (
            <ActivityFeed
              onOpenTask={selectTask}
              onOpenDecision={selectDecision}
              onReplyToTask={replyToTask}
              onReplyToDecision={replyToDecision}
              onEditComment={editCommentInTask}
              onEditDecisionComment={editDecisionCommentIn}
            />
          )}
          {nav.type === "view" && nav.id === "search" && (
            <SearchScreen onOpenTask={selectTask} onOpenDecision={selectDecision} />
          )}
          {nav.type === "view" && nav.id === "automations" && (
            <AutomationsScreen
              place={nav}
              onGo={goInAutomations}
              onBack={backInAutomations}
              workspaceOpen={workspaceOpen}
              onGoToRun={goToRun}
            />
          )}
          {nav.type === "view" && nav.id === "mcp" && <McpAppsScreen pick={nav.pick ?? null} />}
          {nav.type === "view" && nav.id === "settings" && (
            <SettingsScreen onOpenCredits={() => navTo({ type: "view", id: "credits" })} />
          )}
          {nav.type === "view" && nav.id === "credits" && (
            <CreditsScreen onBack={() => navTo({ type: "view", id: "settings" })} />
          )}
          {nav.type === "view" && nav.id === "onboarding" && <OnboardingScreen onNav={navTo} />}
          {nav.type === "view" && nav.id === "newProject" && (
            <NewProjectScreen
              onCreated={navTo}
              onCancel={goBack}
              onOpenMcp={(projectId) => navTo({ type: "view", id: "mcp", pick: projectId })}
              onStartTerminal={startTerminalIn}
            />
          )}
        </div>

        {showRight && (
          <div className="rightpane-wrap" ref={rightpaneRef}>
            <div
              className="rightpane__resizer"
              role="separator"
              aria-orientation="vertical"
              title={t("pane.resize")}
              onPointerDown={startResize}
            />
            {paneClaimed && <div className="rightpane" ref={setPaneSlotEl} />}
            {hasDetail && (
              <div className="rightpane" hidden={paneClaimed}>
                <PaneHeader onClose={() => void requestCloseRight()} />
                {compose ? (
                  <TaskComposePane
                    projectId={compose.projectId}
                    label={compose.label}
                    onCreated={afterCreate}
                    onCancel={() => void requestCloseRight()}
                    onDirtyChange={setRightDirty}
                  />
                ) : selectedTaskId ? (
                  <TaskDetailPane
                    taskId={selectedTaskId}
                    onDeleted={closeRight}
                    onDirtyChange={setRightDirty}
                    onSelectDecision={selectDecision}
                    onGoToPane={goToPane}
                    onGoToRun={goToRun}
                    focusCommentAt={replyFocus?.taskId === selectedTaskId ? replyFocus.nonce : undefined}
                    editCommentAt={editFocus?.taskId === selectedTaskId
                      ? { commentId: editFocus.commentId, nonce: editFocus.nonce }
                      : undefined}
                  />
                ) : selectedDecisionId ? (
                  <DecisionDetailPane
                    decisionId={selectedDecisionId}
                    onOpenTask={selectTask}
                    onOpenDecision={selectDecision}
                    onGoToPane={goToPane}
                    focusCommentAt={decisionReplyFocus?.decisionId === selectedDecisionId
                      ? decisionReplyFocus.nonce
                      : undefined}
                    editCommentAt={decisionEditFocus?.decisionId === selectedDecisionId
                      ? { commentId: decisionEditFocus.commentId, nonce: decisionEditFocus.nonce }
                      : undefined}
                  />
                ) : null}
              </div>
            )}
          </div>
        )}
      </div>

      {/* One question at a time, in this order: the hooks question, then a nudge. The second waits on the
          first by name rather than through a queue of questions — the two are not alike (a modal, and whatever
          a nudge's own view draws), so a queue would be a machine holding one member of each kind and deciding
          nothing. What it would centralise is the order, and the order is right here. Nothing precedes
          them: a first launch asks for no setup at all. */}
      <HookConsentModal onDone={onHooksAsked} />
      {/* A nudge is the less urgent of the two and goes last — it is raised on the strength of how much
          Amenbo has been used, which is exactly what someone still being asked the first question has not
          done yet. `hooksAsked` is that turn being over, the same latch the setup banner waits on. */}
      {hooksAsked && <NudgeHost />}
      {/* Opened only by the reader pressing the setup-again band, so it waits on no question above. */}
      {viewerUpdateOpen && <ViewerUpdate onClose={() => setViewerUpdateOpen(false)} />}
    </div>
    </PaneSlotProvider>
    </RefNavProvider>
  );
}


function PaneHeader({ onClose }: { onClose: () => void }) {
  return (
    <div style={{ display: "flex", justifyContent: "flex-end", padding: "4px 8px", borderBottom: "1px solid var(--c-rule)" }}>
      <button className="btn" onClick={onClose}><Icon name="close" /> {t("pane.close")}</button>
    </div>
  );
}
