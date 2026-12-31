import { useId, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { t, tf } from "../core/i18n";

/** What the question before a launch's pane goes was answered with: keep it, or stop it — and with it,
 *  where `triggers` is true, the triggers that lead to it. */
export type LaunchDropAnswer = { stop: false } | { stop: true; triggers: boolean };

/** The question open on a place: the launch it is about, how many triggers lead to it, and whether
 *  the box is ticked — kept with the question, so a pane built again does not lose the tick. */
export type LaunchDropOpen = { launch: number; triggers: number; ticked: boolean };

/**
 * **The open questions, by place, kept outside the pane** that asked them. A launch's pane is built
 * again each time a step of its launch arrives (it is keyed by the step, `./WorkspaceFace`), and a
 * question held in the pane went with it: it closed with nothing pressed, and the launch and its
 * triggers went on. Kept here, the pane built in its place draws the same question and answers it.
 */
const opened = new Map<string, LaunchDropOpen>();
const watchers = new Set<() => void>();
const told = () => { for (const one of watchers) one(); };
const watch = (changed: () => void) => { watchers.add(changed); return () => { watchers.delete(changed); }; };

/** Open the question on `frame`. */
export function openLaunchDrop(frame: string, open: LaunchDropOpen): void {
  opened.set(frame, open);
  told();
}

/** Tick or untick the box of the question open on `frame`. */
export function tickLaunchDrop(frame: string, ticked: boolean): void {
  const open = opened.get(frame);
  if (open === undefined) return;
  opened.set(frame, { ...open, ticked });
  told();
}

/** Close the question on `frame`, answered. */
export function closeLaunchDrop(frame: string): void {
  if (opened.delete(frame)) told();
}

/** Whether a question is open on `frame`: a press there while it is waits for the answer. */
export function launchDropIsOpen(frame: string): boolean {
  return opened.has(frame);
}

/** The question open on `frame`, if any, drawn again whenever it opens or closes. */
export function useLaunchDrop(frame: string): LaunchDropOpen | undefined {
  return useSyncExternalStore(watch, () => opened.get(frame));
}

/**
 * **The question a launch's pane asks before it goes** (`AMB-D-1154`, `AMB-D-1275`, `AMB-D-1308`).
 *
 * Taking the pane away stops the launch, and the question says so. It is drawn in the app rather than
 * by the system's dialog because it carries a checkbox: "Stop the triggers too (n)", unticked to
 * begin with: the triggers are stopped only where the person ticks it. A launch stopped with its pane
 * gone is opened again, with a new pane, by the next trigger of its automation; ticking the box is what
 * keeps that from happening, and the line under it says what leaving it unticked means.
 *
 * **The box is drawn only where there is a trigger to stop.** An automation with no enabled trigger
 * opens no new launch on its own, so the question is the plain one there.
 *
 * **The box takes effect on the answer, not on the tick**: "Keep it running" changes nothing, whatever
 * it says.
 */
export function LaunchDropAsk({ triggers, ticked, onTick, onAnswer }: {
  /** How many enabled triggers lead to the launch (`automation_launch_triggers`). */
  triggers: number;
  /** Whether the box is ticked ({@link LaunchDropOpen}). */
  ticked: boolean;
  onTick: (ticked: boolean) => void;
  onAnswer: (answer: LaunchDropAnswer) => void;
}) {
  // Each pane asks on its own: two places can be asking at once, so the title's id is the question's.
  const titleId = useId();
  const keep = () => onAnswer({ stop: false });
  const stop = () => onAnswer({ stop: true, triggers: triggers > 0 && ticked });

  return createPortal(
    <div
      className="modal__overlay modal__overlay--deep"
      onMouseDown={(e) => e.stopPropagation()}
      onClick={(e) => { e.stopPropagation(); if (e.target === e.currentTarget) keep(); }}
      onKeyDown={(e) => { if (e.key === "Escape") keep(); }}
    >
      <div className="launchdrop" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <h2 className="launchdrop__title" id={titleId}>{t("face.dropLaunchTitle")}</h2>
        <p className="launchdrop__body">{t("face.dropLaunchBody")}</p>
        {triggers > 0 && (
          <label className="launchdrop__triggers">
            <input
              type="checkbox"
              checked={ticked}
              onChange={(e) => onTick(e.target.checked)}
            />
            <span className="launchdrop__triggers-text">
              <b>{tf("face.dropLaunchTriggers", { n: triggers })}</b>
              <span className="launchdrop__triggers-note">{t("face.dropLaunchTriggersNote")}</span>
            </span>
          </label>
        )}
        <div className="launchdrop__actions">
          <button type="button" className="btn launchdrop__action" autoFocus onClick={keep}>
            {t("auto.run.keepRunning")}
          </button>
          <button type="button" className="btn launchdrop__action launchdrop__action--stop" onClick={stop}>
            {t("auto.launch.stop")}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
