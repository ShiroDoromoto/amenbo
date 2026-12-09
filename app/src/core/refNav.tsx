// The navigation seam for links inside body text.
//
// Clicking a reference detected in notes, comments or a decision body (`AMB-T-<n>` / `AMB-D-<n>`) switches the
// right pane to that task or decision. The switching itself (selectTask/selectDecision) is held by AppShell, so
// rather than passing props down the deep React tree where the Markdown is rendered, we supply it from one place
// via Context.
// Outside the provider (tests, previews) the default is `{}` and clicking a link is a no-op.
import { createContext, useContext, useMemo, type ReactNode } from "react";

/** The two tabs of a project's automations that list runs. */
export type RunsTab = "running" | "history";

export interface RefNav {
  selectTask?: (id: number) => void;
  selectDecision?: (id: number | null) => void;
  /** Open one automation's build screen, with the box a run stopped at already pressed where one is
   *  named (`AMB-T-5539`) — from a run's pane, which is the workspace's and not the ledger's. */
  openAutomation?: (project: number, automation: number, placement: number | null) => void;
  /** Open a project's automations on the tab a run is listed on — from a run's pane, once the run is
   *  over. That is "history", except for a failure nobody has acknowledged yet: it stays on "running"
   *  until somebody does (`AMB-D-955`). */
  openRuns?: (project: number, tab: RunsTab) => void;
  /** Open the automations on the "triggers" tab, with one project picked or every project where
   *  `project` is `null` — from the workspace sidebar's list of what starts on its own, and from the
   *  bar's chip of every project's, to see every trigger, the ones switched off too (`AMB-D-1275`). */
  openTriggers?: (project: number | null) => void;
  /** Bring the workspace forward — from a launch refused because it is closed (`AMB-T-5590`). The
   *  press lands wherever the workspace is: this window's face, or the window it was split out into. */
  openWorkspace?: () => void;
  /** Open one axis where its values are closed and opened — the board's classification panel, on the
   *  task's project — from a task waiting for a value ordered before its own (`AMB-D-990`). Closing
   *  the value is the only thing that lets such a task start, and it is done there. */
  openDimension?: (project: number, dimension: number) => void;
}

const RefNavContext = createContext<RefNav>({});

export function RefNavProvider({ value, children }: { value: RefNav; children: ReactNode }) {
  return <RefNavContext.Provider value={value}>{children}</RefNavContext.Provider>;
}

export function useRefNav(): RefNav {
  return useContext(RefNavContext);
}

/**
 * **The navigation for a face beside the ledger** — the workspace's panes and files. Following a record
 * from there means leaving it: what a record opens on is the ledger, and a press that selected it
 * behind this face would look like a link that did nothing (`AMB-D-747`). So a task or a decision is
 * selected with `onOpenLedger` bringing the ledger forward first; the other moves already go to the
 * ledger themselves and pass through as they are. With no `onOpenLedger` — the window the workspace was
 * split out into — the moves are the outer ones, which raise the other window (`crate::windows::show_ref`).
 */
export function useLedgerNav(onOpenLedger?: () => void): RefNav {
  const outer = useRefNav();
  return useMemo(() => ({
    ...outer,
    selectTask: (id: number) => { onOpenLedger?.(); outer.selectTask?.(id); },
    selectDecision: (id: number | null) => { onOpenLedger?.(); outer.selectDecision?.(id); },
  }), [outer, onOpenLedger]);
}
