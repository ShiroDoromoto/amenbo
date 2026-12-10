// **The end of what a trigger's script printed before it gave no answer** — core keeps it on the
// trigger's refusal, under `fields.output_tail`. Drawn under when and why the start failed, in the
// build screen's list of triggers (`../screens/AutomationTrigger`) and in the triggers tab
// (`../screens/TriggersTab`). A refusal that kept none draws nothing.
//
// It is as tall as a few lines and scrolled past that, opened at its end, and its width never widens
// what it stands in. A press on it stays in it, so its text can be selected inside a row that opens.

import { useLayoutEffect, useRef } from "react";

export function OutputTail({ text }: { text: string | undefined }) {
  const box = useRef<HTMLPreElement>(null);
  // Scrolled here rather than by a reversed flex box: text standing straight in a flex box that
  // scrolls is selected as though it were not scrolled.
  useLayoutEffect(() => {
    if (box.current !== null) box.current.scrollTop = box.current.scrollHeight;
  }, [text]);
  if (text === undefined || text === "") return null;
  return (
    <pre ref={box} className="outputtail" dir="ltr" tabIndex={0} onClick={(e) => e.stopPropagation()}>
      {text}
    </pre>
  );
}
