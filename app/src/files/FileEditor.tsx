// The file panel's editor: what a file's text is drawn in, where it is not drawn as Markdown.
//
// **It is an editor before it can save**, and that order was deliberate. What the panel showed was
// a `<pre>`: no line numbers, no caret, nothing to select a line by. An editor answers all of that
// while reading, and the door that writes landed on top of it rather than beside it (`AMB-D-769`).
//
// **A file it could never save is read-only from the start** — one cut at the read cap, and one
// whose bytes and text do not round-trip, which is a file in an encoding nothing writes back
// (`AMB-D-773`). Telling somebody after they have typed is worse than not letting them.
//
// **The text stays in the editor.** Pulling every keystroke up into React state would replace the
// editor's own document on the way back down and take the caret with it. So the panel is told
// *that* something was typed, and asks for the text only at the moments it cannot do without it —
// when it saves, and when it is about to take this editor off the page with a person's text still
// in it (`./FilesPanel`).
//
// The editor arrives asynchronously, so the head of the raw text is drawn until it does. Nothing is
// lost if it never does: a `<pre>` is what the panel showed before, and a failure falls back to the
// whole text in one — which is also why saving is offered only once the editor is up.

import { useEffect, useRef, useState } from "react";
import { mountEditor, type Mounted } from "./editorLoad";

/**
 * How much of the text is drawn while the editor is still on its way.
 *
 * **Only the head, because the `<pre>` wraps and draws every line it is given.** A file cut at the
 * read cap is five megabytes, and laying all of it out wrapped held the window for seconds before
 * the editor — which draws only the lines on screen — could take its place. The head is more than a
 * screen holds, and it is gone as soon as the editor is up.
 */
const WAITING_CAP = 20_000;

/** One file's text, in an editor once one has loaded. */
export function FileEditor({
  text, editable, name, onEdit, hold, findWanted, onFound, goTo, onWent,
}: {
  text: string;
  editable: boolean;
  name: string;
  /** Told when the reader changes the text — not when this component replaces it. */
  onEdit?: () => void;
  /** Handed the way to read the text back, and handed nothing when the editor goes away. */
  hold?: (read: (() => string) | null) => void;
  /**
   * That the column wants this file's find panel open as soon as there is an editor to open it in.
   *
   * **It is asked for here rather than pressed**, because the press happened where there was no
   * editor: a Markdown file is drawn rather than edited, and `Mod-f` on the drawing reaches nothing.
   * The column turns the file to its text and says so here; the editor loads asynchronously, so the
   * ask has to wait for it (`./FilesPanel`).
   */
  findWanted?: boolean;
  /** Told once the panel is open, so the column can put the ask down. */
  onFound?: () => void;
  /** The line to put the caret on as soon as there is an editor, or nothing (`./SearchPanel`). */
  goTo?: number | null;
  /** Told once it has been taken there, so the column can put that ask down too. */
  onWent?: () => void;
}) {
  const host = useRef<HTMLDivElement | null>(null);
  const mounted = useRef<Mounted | null>(null);
  const [drawn, setDrawn] = useState(false);
  // That the editor is not coming: the text is then drawn whole, since nothing will replace it.
  const [failed, setFailed] = useState(false);
  // The callbacks as they are now, so the effect below does not take them as reasons to build
  // another editor: a panel that re-renders on every keystroke would otherwise rebuild it on every
  // keystroke.
  const told = useRef({ onEdit, hold, onFound, onWent });
  told.current = { onEdit, hold, onFound, onWent };

  useEffect(() => {
    // A file that changed which file it is takes a new editor: read-only-ness and the language its
    // colour comes from are both fixed at mount, and the text is replaced only where the editor
    // already stands.
    if (mounted.current !== null) {
      mounted.current.show(text);
      return;
    }
    let alive = true;
    const parent = host.current;
    if (parent === null) return;
    void mountEditor(parent, text, editable, name, () => told.current.onEdit?.()).then(
      (one) => {
        if (!alive) {
          one.close();
          return;
        }
        mounted.current = one;
        told.current.hold?.(() => one.text());
        setDrawn(true);
      },
      // An editor that never arrives leaves the text where it already is, drawn whole from here on.
      // Nothing is lost: that is exactly what this panel showed before there was an editor at all.
      () => { if (alive) setFailed(true); },
    );
    return () => { alive = false; };
  }, [text, editable, name]);

  // The column's ask, answered once there is an editor to answer it with. `drawn` is what says
  // there is: the editor arrives asynchronously, and an ask made before it does would reach nothing.
  useEffect(() => {
    if (findWanted !== true || !drawn) return;
    mounted.current?.find();
    told.current.onFound?.();
  }, [findWanted, drawn]);

  // The same shape as the ask above, and for the same reason: the editor arrives asynchronously, so
  // a line asked for before it does would be asked of nothing.
  useEffect(() => {
    if (goTo === null || goTo === undefined || !drawn) return;
    mounted.current?.goTo(goTo);
    told.current.onWent?.();
  }, [goTo, drawn]);

  // Taking the editor down is its own effect, run when this leaves the page rather than whenever
  // the text changes — the one above replaces the text in the editor that already stands.
  useEffect(() => () => {
    mounted.current?.close();
    mounted.current = null;
    told.current.hold?.(null);
  }, []);

  return (
    <>
      <div className="files__editor" ref={host} />
      {!drawn && (
        <pre className="files__text">{failed ? text : text.slice(0, WAITING_CAP)}</pre>
      )}
    </>
  );
}
