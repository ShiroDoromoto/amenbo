// Whether what is drawn here is on the screen, for a part of the window that is kept mounted while it is
// not: a page of the workspace scrolled away from, and the workspace itself behind the ledger.
//
// Such a part cannot tell by itself, and what needs to know is deep in it, so whoever puts it away says so
// here. A read that goes by the answer waits while it is off the screen (`useQuery`'s `visible`).
// Outside any provider the answer is yes.
import { createContext, useContext, type ReactNode } from "react";

const VisibleContext = createContext(true);

/** Say whether `children` are on the screen. Inside a part that is off the screen, nothing is on it. */
export function VisibleProvider({ visible, children }: { visible: boolean; children: ReactNode }) {
  const outer = useVisible();
  return <VisibleContext.Provider value={outer && visible}>{children}</VisibleContext.Provider>;
}

export function useVisible(): boolean {
  return useContext(VisibleContext);
}
