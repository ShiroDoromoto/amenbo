// **The library, opened in the build screen's panel** — what the `+` on a line, and on a way out that
// says nothing yet, put in front of the reader (`AMB-T-5360`).
//
// **It is a panel and not a dialog**, because picking an action is done while looking at where it
// goes: a dialog over the picture would hide the very line it is about to be put on. The one thing
// that does open a dialog is making an action on the spot (`./AutomationActionMake`), which is a
// different act — the press after it leaves this screen for the new action's own.
//
// **Two lists, by reach.** This project's actions and the device's, each under its own head, since
// which of the two an action sits in says whether it is this project's own way of doing something or
// one every project shares. Both are searched by the one box over them, by name and by note, the way
// the library tab searches (`./AutomationActionsTab`).
//
// **The built-ins come third, under their own head** (`AMB-D-964`): Amenbo's own actions, listed from
// the code's definition, since a built-in's library action is only written the first time one is
// placed. Picking one is named by its key, and its library action is written on the way
// (`insertAutomationBuiltin`, `insertAutomationBuiltinAtExit`). The head is left out while the build
// carries none.
//
// **A row opens in place, with the button that places it.** What a reader weighs before placing is
// what the action takes in and how it leaves, and that is read right under the row pressed rather
// than at the foot of a list that may run long. **An action of one's own and a built-in open the same
// way**: the same two rows, what it receives and its ways out, the error one among them with its own
// mark — so the two kinds read as one list and not as two screens.
//
// **A group with nothing matching the search is not drawn at all**, head and all: one "nothing
// matches" per group said the same thing three times. What stays at the foot whatever was typed is
// the row that makes a new action, under the name typed — the reader who searched and did not find
// it goes on from where they are, without a sentence telling them they may.
//
// **The built-in that splits by an axis asks which axis before it is placed** (`AMB-D-973`): there is
// one of it per axis, and its ways out are that axis's values. Only an axis a task holds one value of is
// offered, since core refuses any other. The ways out it opens with are that axis's values, then the
// one for a task carrying none.
//
// **The built-in that splits by its input is made before it is placed** (`AMB-D-1234`): one of it is
// made per list of values, under a name of its own, in this project's library, and core refuses to
// place the definition itself. So its row asks for a name and makes one, and the action made opens in
// the project's list with the press that places it. Its values are written on its own screen
// (`./AutomationValueSplit`), and a fresh one leaves only by the way out for a value that matches none.
//
// **On a line, the pressed way out comes to point at the new placement** and the new placement goes
// on to where that way out used to (`insertAutomationAction`).
//
// **An action put straight after an entry that files a task brings the built-in that closes it**
// (`AMB-T-5797`): core puts it on after the action's done way out, and the placements it put on come
// back through `onPlaced` for the picture to mark.
//
// **A role started by a task is not given its start here** (`AMB-D-1123`): the built-in that takes a
// task is its only start, and the build screen puts it on with one press. **A role started by a trigger
// is** (`AMB-D-1127`): it takes no task, so whatever is picked here is put on and made its start
// (`startAutomationRoleAt`, `startAutomationRoleAtBuiltin`).
// **The built-in that takes a task is not offered here at all**: it stands nowhere but where a role that
// starts with a task starts, which the launch check holds to, so the built-ins listed leave out the one
// core marks as kept there (`startsARoleOnly`) — wherever the panel was opened, a role's start among
// them.
import { useEffect, useState } from "react";
import {
  addAutomationValueSplit,
  insertAutomationAction,
  insertAutomationActionAtExit,
  insertAutomationBuiltin,
  insertAutomationBuiltinAtExit,
  startAutomationRoleAt,
  startAutomationRoleAtBuiltin,
  useAutomationAction,
  useAutomationActions,
  useAutomationBuiltins,
} from "../core/automations";
import { asTyped } from "../core/keys";
import { ErrorNote } from "../components/ErrorNote";
import { errText, t, tf } from "../core/i18n";
import { ERROR_EXIT, SPLIT_BY_DIM, SPLIT_BY_VALUE } from "./automationLayout";
import { kindLabel } from "./automationPortKinds";
import { ExitMark, ReachChip, usedCount, WhereMark, type WhereTo } from "./automationParts";
import { SavedMark } from "./AutomationSaved";
import { builtinShown } from "../core/builtinWords";
import { getSnapshot } from "../core/snapshot";
import type {
  AutomationActionCardDto,
  AutomationBuiltinDto,
  AutomationPortDto,
  DimensionDto,
} from "../bindings/bindings";

/**
 * **Which axis the built-in that splits by one splits by** — a pulldown of the axes a task holds one
 * value of, or a line saying there is none to split by.
 */
function SplitAxis({
  axes,
  axis,
  onAxis,
}: {
  axes: readonly DimensionDto[];
  axis: number | null;
  onAxis: (axis: number | null) => void;
}) {
  if (axes.length === 0) return <div className="autolib__note">{t("auto.lib.splitNoAxis")}</div>;
  return (
    <label className="autolib__axis">
      <span>{t("auto.lib.splitAxis")}</span>
      <select
        aria-label={t("auto.lib.splitAxis")}
        value={axis ?? ""}
        onChange={(e) => onAxis(e.target.value === "" ? null : Number(e.target.value))}
      >
        <option value="">—</option>
        {axes.map((dim) => (
          <option key={dim.id} value={dim.id}>
            {dim.name}
          </option>
        ))}
      </select>
    </label>
  );
}

/**
 * Where the picked action goes: onto a line, after a way out that says nothing yet, or as the start of
 * a role started by a trigger that starts nowhere yet (`roleStart`, the role's id).
 */
export type PlaceTarget = { edgeId: number } | { fromId: number; exitName: string } | { roleStart: number };

/** One target as a key, so that a panel opened on another spot is another panel. */
export function placeKey(target: PlaceTarget): string {
  if ("edgeId" in target) return `e${target.edgeId}`;
  if ("roleStart" in target) return `r${target.roleStart}`;
  return `x${target.fromId}:${target.exitName}`;
}

/**
 * What an opened row declares, the same two rows for an action of one's own and a built-in: what it
 * receives, and its ways out. Every box is born with the error way out, so it is always drawn, last.
 */
function Declared({
  inputs,
  exits,
  builtin,
}: {
  inputs: readonly AutomationPortDto[];
  exits: readonly { name: string; outputs: readonly { name: string }[] }[];
  /** The built-in an action of one is made of — the split by its input — whose own way out is drawn in
   *  the screen's words. */
  builtin?: string;
}) {
  const named = exits.filter((one) => one.name !== ERROR_EXIT);
  return (
    <div className="actdecl__rows">
      <span className="actdecl__key">{t("auto.pic.actionIn")}</span>
      <span className="actdecl__chips">
        {inputs.length === 0 ? (
          <span className="actdecl__none">{t("auto.act.none")}</span>
        ) : (
          inputs.map((one) => (
            <span key={one.name} className={`actport actport--${one.kind}`}>
              {one.name}
              <span className="actport__kind">
                {kindLabel(one.kind)}
                {one.required && `・${t("auto.step.required")}`}
              </span>
            </span>
          ))
        )}
      </span>
      <span className="actdecl__key">{t("auto.step.exits")}</span>
      <span className="actdecl__chips">
        {named.map((one) => (
          <ExitMark
            key={one.name}
            name={one.name}
            builtin={builtin}
            outputs={one.outputs.map((out) => out.name)}
          />
        ))}
        <ExitMark name={ERROR_EXIT} />
      </span>
    </div>
  );
}

/**
 * **The name a new action of the split by its input is made under**, and the press that makes it in
 * this project's library. Nothing is made while the name is blank.
 */
function ValueSplitMake({ onMake }: { onMake: (name: string) => void }) {
  const [name, setName] = useState("");
  return (
    <div className="autolib__axis">
      <input
        {...asTyped}
        aria-label={t("auto.split.makeName")}
        placeholder={t("auto.split.makeName")}
        value={name}
        onChange={(e) => setName(e.target.value)}
      />
      <button
        type="button"
        className="btn btn--primary"
        disabled={name.trim() === ""}
        onClick={() => onMake(name.trim())}
      >
        {t("auto.split.make")}
      </button>
    </div>
  );
}

/** What an opened row shows: the action's note and declaration, and the press that places it. */
function Picked({ id, onPlace }: { id: number; onPlace: () => void }) {
  const action = useAutomationAction(id);
  return (
    <div className="autolib__picked">
      {action !== null && action.note.trim() !== "" && (
        <div className="autolib__note">{action.note}</div>
      )}
      {action !== null && (
        <Declared inputs={action.inputs} exits={action.exits} builtin={action.builtin} />
      )}
      <div>
        <button type="button" className="btn btn--primary" onClick={onPlace}>
          {t("auto.pic.placeDo")}
        </button>
      </div>
    </div>
  );
}

export function AutomationLibraryPanel({
  target,
  projectId,
  where,
  onPlaced,
  onMake,
}: {
  target: PlaceTarget;
  /** Whose library is reached — this project's own and the device's. */
  projectId: number | null;
  /** Where the placement will go: after which way out of which box. */
  where: WhereTo;
  /** The action is on the picture; the panel has nothing left to show. `placed` is what core put on
   *  beside it for the reader. */
  onPlaced: (placed: number[]) => void;
  /** Make an action here instead — the dialog, opened on this same target with the name typed. */
  onMake: (name: string) => void;
}) {
  const actions = useAutomationActions(projectId);
  const builtins = useAutomationBuiltins();
  const [words, setWords] = useState("");
  // An action's id, or a built-in's key: the two lists never share a row.
  const [picked, setPicked] = useState<number | string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  // The axis picked for the built-in that splits by one.
  const [axis, setAxis] = useState<number | null>(null);
  const axes = (getSnapshot().projects.find((p) => p.id === projectId)?.dimensions ?? []).filter(
    (dim) => dim.cardinality === "single" && dim.appliesTo !== "decision",
  );
  const splitAxis = axes.find((dim) => dim.id === axis);

  // Core refuses an action another project's library holds, and a line that went away underneath;
  // the sentence it writes is what the panel draws, over the list the reader picked from.
  const place = (actionId: number) => {
    setRefused(null);
    const write =
      "edgeId" in target
        ? insertAutomationAction(target.edgeId, actionId)
        : "roleStart" in target
          ? startAutomationRoleAt(target.roleStart, actionId).then((): number[] => [])
          : insertAutomationActionAtExit({ boxId: target.fromId, exitName: target.exitName }, actionId);
    void write.then((placed) => onPlaced(placed), (e: unknown) => setRefused(errText(e)));
  };
  const placeBuiltin = (key: string) => {
    setRefused(null);
    const on = key === SPLIT_BY_DIM ? (splitAxis?.id ?? null) : null;
    const write =
      "edgeId" in target
        ? insertAutomationBuiltin(target.edgeId, key, on)
        : "roleStart" in target
          ? startAutomationRoleAtBuiltin(target.roleStart, key, on)
          : insertAutomationBuiltinAtExit({ boxId: target.fromId, exitName: target.exitName }, key, on);
    void write.then(() => onPlaced([]), (e: unknown) => setRefused(errText(e)));
  };

  // **The action just made is the row the project's list did not hold before** — a write answers with
  // an ack, never a body — and it is opened, with the press that places it, once it is there.
  const [born, setBorn] = useState<ReadonlySet<number> | null>(null);
  useEffect(() => {
    if (born === null) return;
    const fresh = actions.find((one) => !born.has(one.id));
    if (fresh === undefined) return;
    setBorn(null);
    setWords("");
    setPicked(fresh.id);
  }, [actions, born]);
  const makeSplit = (name: string) => {
    if (projectId === null) return;
    setRefused(null);
    const before = new Set(actions.map((one) => one.id));
    void addAutomationValueSplit(name, projectId).then(
      () => setBorn(before),
      (e: unknown) => setRefused(errText(e)),
    );
  };

  const w = words.trim().toLowerCase();
  const own = (global: boolean) =>
    actions.filter(
      (one: AutomationActionCardDto) =>
        one.global === global && (w === "" || `${one.name} ${one.note}`.toLowerCase().includes(w)),
    );
  // Searched in the words the reader sees, which are the screen's language and not the store's.
  const shownBuiltins = builtins
    .filter((one: AutomationBuiltinDto) => !one.startsARoleOnly)
    .map(builtinShown)
    .filter((one: AutomationBuiltinDto) => w === "" || `${one.name} ${one.does}`.toLowerCase().includes(w));

  const rows = (found: AutomationActionCardDto[]) =>
    found.map((one) => (
      <div key={one.id}>
        <button
          type="button"
          className={picked === one.id ? "autolib__row autolib__row--on" : "autolib__row"}
          aria-expanded={picked === one.id}
          onClick={() => setPicked(picked === one.id ? null : one.id)}
        >
          <span className="autolib__name">
            {one.name}
            <SavedMark saved={one.saved} unsaved={one.unsaved} />
          </span>
          <span className="autolib__meta">
            {usedCount(one.usedBy)}
          </span>
        </button>
        {picked === one.id && <Picked id={one.id} onPlace={() => place(one.id)} />}
      </div>
    ));

  const builtinRows = () =>
    shownBuiltins.map((one) => (
      <div key={one.key}>
        <button
          type="button"
          className={picked === one.key ? "autolib__row autolib__row--on" : "autolib__row"}
          aria-expanded={picked === one.key}
          onClick={() => setPicked(picked === one.key ? null : one.key)}
        >
          <span className="autolib__name">{one.name}</span>
          <span className="autolib__meta">
            {usedCount(one.usedBy)}
          </span>
        </button>
        {picked === one.key && (
          <div className="autolib__picked">
            <div className="autolib__note">{one.does}</div>
            {one.key === SPLIT_BY_DIM && (
              <SplitAxis axes={axes} axis={splitAxis?.id ?? null} onAxis={setAxis} />
            )}
            <Declared
              inputs={one.inputs}
              exits={
                one.key === SPLIT_BY_DIM && splitAxis !== undefined
                  ? [...splitAxis.values.map((value) => ({ name: value.name, outputs: [] })), ...one.exits]
                  : one.exits
              }
            />
            {one.key === SPLIT_BY_VALUE ? (
              projectId !== null && <ValueSplitMake onMake={makeSplit} />
            ) : (
              <div>
                <button
                  type="button"
                  className="btn btn--primary"
                  disabled={one.key === SPLIT_BY_DIM && splitAxis === undefined}
                  onClick={() => placeBuiltin(one.key)}
                >
                  {t("auto.pic.placeDo")}
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    ));

  const mine = projectId === null ? [] : own(false);
  const shared = own(true);
  const typed = words.trim();

  return (
    <>
      {refused !== null && <ErrorNote tone="quiet">{refused}</ErrorNote>}
      <WhereMark where={where} />
      <input
        {...asTyped}
        type="search"
        aria-label={t("auto.actions.search")}
        placeholder={t("auto.actions.search")}
        value={words}
        onChange={(e) => setWords(e.target.value)}
      />
      {mine.length > 0 && (
        <div className="autolib__group">
          <div className="autolib__head">
            <ReachChip global={false} />
          </div>
          {rows(mine)}
        </div>
      )}
      {shared.length > 0 && (
        <div className="autolib__group">
          <div className="autolib__head">
            <ReachChip global />
          </div>
          {rows(shared)}
        </div>
      )}
      {shownBuiltins.length > 0 && (
        <div className="autolib__group">
          <div className="autolib__head">
            <ReachChip global builtin />
          </div>
          {builtinRows()}
        </div>
      )}
      <button type="button" className="autolib__make" onClick={() => onMake(typed)}>
        {typed === "" ? t("auto.lib.makeNew") : tf("auto.lib.makeNamed", { name: typed })}
      </button>
    </>
  );
}
