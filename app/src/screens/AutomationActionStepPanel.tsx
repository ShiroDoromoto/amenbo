// What the pressed step holds, on the action build screen (`AMB-T-5315`).
//
// **It is the step's own panel, not a placement's.** A box inside an action is a step, and a step is
// one terminal: the prompt it runs on, what it is handed and how it runs are its own. Who carries it
// out is not — that is chosen where the action is placed, step by step (`./AutomationStepPanel`,
// `AMB-D-960`), since the same action may be run by different models on two pictures. What the action
// declares to the automations placing it is the other panel's (`./AutomationActionDeclaresPanel`), and nothing here writes on that layer.
//
// **What comes after a way out is written here too.** Inside an action the line and the box it
// leaves are read together — one way out decides one thing — so the way out's row carries the
// pulldown that says where the run goes next, rather than sending a reader to the picture to draw it.
//
// **A wire is picked from a list, not drawn** (`./automationWires`), the way it is on an automation,
// and what does not fit is not offered.
//
// **An input declared here is joined to the output of the same name before it** (`AMB-T-5799`) — the
// nearest step a run comes to first that hands one on. Naming them alike is how a builder says they
// are the same thing, so starting from "nothing reaches it" asked for a second pick that only
// repeated the name. The panel says what it joined, with a press that takes it back, and the
// pulldown picks another as it always did.
//
// **What each part is, is said by its shape, not by a sentence under it** (`AMB-T-5522`): the name is
// the panel's head (`./AutomationActionBuildScreen`), the entry is a switch, a declaration is a chip
// with its "⋯", and a way out is a card (`./automationDeclParts`).
//
// **A step is carried out by an AI or by a script** (`AMB-D-1016`), switched at the top of how it
// runs. A script step has no prompt to write and nothing to hand an AI, so those are drawn for an AI's
// step alone; its inputs, ways out and wires are the same either way, and stay through a switch.
//
// **A script step shows what its program is handed and what it writes back** (`AMB-D-1016`): an
// `input.json` built from the inputs declared, and an `output.json` for each way out, each with a
// press that copies it (`./automationScriptSample`). They follow the declarations, so a name changed
// above is the name the sample says.
//
// **An AI's step can be switched to a clean room**, where it works on its prompt and the files handed
// to it alone. Its agent cannot use Amenbo, so the task kinds leave the rows that declare an input or
// an output, and the four toggles of what it is handed stand off and pressed by nobody: core turns
// them all off when it runs, and keeps what they said for a step switched back. A step that already
// has a task port is refused by core, and the refusal lands at the top like any other.
//
// **What a clean room keeps out, and what it does not, is said under its switch**, whether it is on
// or off, since the reader decides on it before pressing: what the AI is not handed, that only
// Claude Code runs one for now, and that the email address of the account signed in still reaches
// it. It is worded as keeping the work from being pulled by what was not handed, never as a promise
// that other folders are kept from the AI (`AMB-D-1225`). An agent other than Claude Code is chosen
// where the action is placed, and core refuses it there.
//
// **A clean room step reads the files listed for it**, each a name, a path relative to the step's
// working folder and whether the step runs without it when it is missing. The list is drawn while
// the switch is on alone; a step switched back keeps its rows in core. What the agent is told about
// them is the sentence Amenbo writes after the prompt, so nothing here touches the prompt. A name or a
// path is written when the caret leaves its box, as the prompt is, and whether either is one core
// takes is core's to say.
//
// **A clean room step writes where its files go and which MCP servers it is handed.** Each file
// output takes the path it is copied to and the extension it is named with, under its way out's card;
// and the step takes a section of MCP servers, one to a row. Both are the definition alone: the lines
// the agent is handed are made from it by core (`AMB-D-1229`), so nothing here writes a sentence.
//
// **Every file the step has in its room says where it goes there** (`AMB-D-1240`): an input carrying
// a value or a file, a file output on a way out other than the error one, and each file it reads, each
// in a box of its own. Whoever builds the step names the path, since the room names nothing at random;
// whether it stays inside the room and runs into no other path of the step is core's to say.
//
// **A refusal is drawn, once, at the top**, for `./AutomationStepPanel`'s reason: every press here
// can be refused by core — a name already taken, the error way out, a line that leaves the picture —
// and the last refusal stands where the reader is looking.
import { useState, type KeyboardEvent } from "react";
import { useSingleFlight } from "../core/singleFlight";
import {
  type StepScript,
  addAutomationStepFile,
  clearAutomationWire,
  declareAutomationExit,
  declareAutomationInput,
  addAutomationStepMcp,
  editAutomationInput,
  editAutomationOutput,
  editAutomationStep,
  editAutomationStepFile,
  editAutomationStepMcp,
  removeAutomationInput,
  removeAutomationStep,
  removeAutomationStepFile,
  removeAutomationStepMcp,
  setAutomationActionEntry,
  setAutomationWire,
} from "../core/automations";
import { confirmDialog } from "../core/dialog";
import { errText, listLabel, t, tf } from "../core/i18n";
import { Icon } from "../components/Icon";
import { ErrorNote } from "../components/ErrorNote";
import { RunBy } from "./automationRunBy";
import { ACTION_BOUNDARY, actionGraph, ERROR_EXIT, fed, pictureOrder } from "./automationLayout";
import { DeclEdit, choicesOfKinds, exitLabel, NextRow, useDraft, type Run } from "./automationPanel";
import { DeclItem, DeclSec, ExitEdit, OutputPlus, PortChip, Sec, Switch } from "./automationDeclParts";
import { ExitMark } from "./automationParts";
import { choiceKey, sameNameBefore, wireChoices, wireInto } from "./automationWires";
import { AutomationOutputAdd } from "./AutomationOutputAdd";
import { CLEAN_ROOM_KINDS, PORT_KINDS } from "./automationPortKinds";
import { inputSample, outputSamples } from "./automationScriptSample";
import type {
  AutomationActionDetailDto,
  AutomationExitDto,
  AutomationPortDto,
  AutomationRewriteDto,
  AutomationStepDto,
  AutomationStepFileDto,
  AutomationStepMcpDto,
} from "../bindings/bindings";
import { asTyped, isEnterSubmit } from "../core/keys";

/**
 * One way out of a step, as a card: its mark, what leaving by it hands on with the "＋" that adds one
 * more, and where the run goes next.
 *
 * **The error way out has a card too**, with the pulldown alone: it is carried from birth and neither
 * renamed nor removed (core refuses both), while what follows it is exactly what a builder may want to
 * say — with nothing said, it stops the run and calls a person.
 *
 * **It shows the three outputs Amenbo fills when the step fails** (`AMB-D-1234`) — the kind, why and
 * the time, in that order — after any a person declared, under Amenbo's own mark and in Amenbo's
 * colour. They carry no "⋯": core refuses renaming or removing one. Any of them may be empty, which the
 * mark's tooltip says. They are wired from like any other output, through the pulldown of an input
 * further on.
 */
function ExitCard({
  action,
  step,
  exit,
  adding,
  onAddOutput,
  onAdded,
  run,
  onPutNext,
}: {
  action: AutomationActionDetailDto;
  step: AutomationStepDto;
  exit: AutomationExitDto;
  /** Whether the row that declares one more output stands open in this card. */
  adding: boolean;
  onAddOutput: () => void;
  onAdded: () => void;
  run: Run;
  onPutNext?: () => void;
}) {
  const isError = exit.name === ERROR_EXIT;
  const declared = exit.outputs.filter((port) => port.fills === undefined);
  const filled = byFill(exit.outputs);
  return (
    <DeclItem
      className={isError ? "autoexit autoexit--error" : "autoexit"}
      edit={isError ? undefined : <ExitEdit owner="step" ownerId={step.id} exit={exit} run={run} />}
      below={
        <>
          {adding && (
            <AutomationOutputAdd
              exit={exit}
              run={run}
              onClose={onAdded}
              kinds={step.cleanRoom ? CLEAN_ROOM_KINDS : undefined}
            />
          )}
          {step.cleanRoom &&
            declared
              .filter((port) => port.kind === "file")
              .map((port) => (
                <OutputFileFields key={port.name} step={step} exit={exit} port={port} inRoom={!isError} run={run} />
              ))}
          <NextRow
            graph={actionGraph(action)!}
            picture="action"
            boxId={step.id}
            exitName={exit.name}
            arrow
            run={run}
            onPlaceNext={onPutNext}
          />
        </>
      }
    >
      <ExitMark name={exit.name} />
      {declared.map((port) => (
        <PortChip key={port.name} port={port} />
      ))}
      {!isError && <OutputPlus onPress={onAddOutput} />}
      {filled.length > 0 && (
        <span className="autoexit__fills" title={t("auto.step.fillsNote")}>
          <span className="actscope actscope--builtin">
            <em aria-hidden="true" />
            {t("auto.step.fills")}
          </span>
          {filled.map((port) => (
            <PortChip key={port.name} port={port} />
          ))}
        </span>
      )}
    </DeclItem>
  );
}

/** The order an error way out lists what Amenbo fills in: the kind, why, then the time. */
const FILL_ORDER: NonNullable<AutomationPortDto["fills"]>[] = ["kind", "reason", "time"];

/** The outputs of a way out that Amenbo fills, in `FILL_ORDER`. */
function byFill(outputs: AutomationPortDto[]): AutomationPortDto[] {
  return FILL_ORDER.flatMap((fill) => outputs.filter((port) => port.fills === fill));
}

/**
 * Where a clean room step's file output is copied to, the extension it is named with and, on a way out
 * other than the error one, where it is written inside the room's temporary folder — each written when
 * the caret leaves its box. A box emptied takes what it held away; whether a path stays inside its
 * folder and an extension starts with its dot is core's to say.
 *
 * **On a way out other than the error one, it also picks the file of the room the output rewrites in
 * place** (`AMB-D-1245`): an input of the step carrying a file, or a file the step reads. An output
 * that rewrites one has no path of its own, so its box gives way to the path of the file it rewrites,
 * read only. Picking nothing brings the box back, empty.
 */
function OutputFileFields({
  step,
  exit,
  port,
  inRoom,
  run,
}: {
  step: AutomationStepDto;
  exit: AutomationExitDto;
  port: AutomationPortDto;
  /** Whether the output has a file in the room — not on the error way out, whose step wrote nothing. */
  inRoom: boolean;
  run: Run;
}) {
  const [placeAt, setPlaceAt] = useDraft(port.placeAt ?? "");
  const [ext, setExt] = useDraft(port.ext ?? "");
  const write = (field: "placeAt" | "ext", typed: string) => {
    const to = typed.trim() === "" ? null : typed.trim();
    if (to === (port[field] ?? null)) return;
    void run(editAutomationOutput(exit.id, port.name, field === "placeAt" ? { placeAt: to } : { ext: to }));
  };
  return (
    <div className="autostep__outfile">
      <PortChip port={port} />
      <label className="autostep__pair">
        <span className="autostep__label">{t("auto.step.placeAt")}</span>
        <input
          {...asTyped}
          className="autostep__mono"
          aria-label={tf("auto.step.placeAtOf", { name: port.name })}
          placeholder={t("auto.step.placeAtNone")}
          value={placeAt}
          onChange={(e) => setPlaceAt(e.target.value)}
          onBlur={() => write("placeAt", placeAt)}
        />
      </label>
      <label className="autostep__pair">
        <span className="autostep__label">{t("auto.step.ext")}</span>
        <input
          {...asTyped}
          className="autostep__mono"
          aria-label={tf("auto.step.extOf", { name: port.name })}
          placeholder=".md"
          value={ext}
          onChange={(e) => setExt(e.target.value)}
          onBlur={() => write("ext", ext)}
        />
      </label>
      {inRoom && (
        <RewritesField
          step={step}
          port={port}
          onPick={(to) => void run(editAutomationOutput(exit.id, port.name, { rewrites: to }))}
        />
      )}
      {inRoom && port.rewrites === undefined && (
        <RoomPathField
          held={port.roomPath}
          name={port.name}
          onWrite={(to) => void run(editAutomationOutput(exit.id, port.name, { roomPath: to }))}
        />
      )}
    </div>
  );
}

/** The key a file of the room is picked by: an input and a file the step reads may share a name. */
const rewriteKey = (rewrite: AutomationRewriteDto) => `${rewrite.kind}:${rewrite.name}`;

/**
 * **The file of the room a file output rewrites in place** (`AMB-D-1245`), picked from the step's
 * inputs carrying a file and the files it reads — a value is never rewritten. Under it, where a file is
 * picked, the path that file is put at inside the room, which the output is read from.
 */
function RewritesField({
  step,
  port,
  onPick,
}: {
  step: AutomationStepDto;
  port: AutomationPortDto;
  onPick: (to: AutomationRewriteDto | null) => void;
}) {
  const inputs = step.inputs.filter((input) => input.kind === "file");
  const choices: AutomationRewriteDto[] = [
    ...inputs.map((input) => ({ kind: "input" as const, name: input.name })),
    ...step.files.map((file) => ({ kind: "file" as const, name: file.name })),
  ];
  const picked = port.rewrites;
  const roomPath =
    picked === undefined
      ? undefined
      : picked.kind === "input"
        ? inputs.find((input) => input.name === picked.name)?.roomPath
        : step.files.find((file) => file.name === picked.name)?.roomPath;
  return (
    <>
      <label className="autostep__pair">
        <span className="autostep__label">{t("auto.step.rewrites")}</span>
        <select
          aria-label={tf("auto.step.rewritesOf", { name: port.name })}
          value={picked === undefined ? "" : rewriteKey(picked)}
          onChange={(e) => onPick(choices.find((one) => rewriteKey(one) === e.target.value) ?? null)}
        >
          <option value="">{t("auto.step.rewritesNone")}</option>
          {inputs.length > 0 && (
            <optgroup label={t("auto.decl.inputs")}>
              {inputs.map((input) => (
                <option key={input.name} value={rewriteKey({ kind: "input", name: input.name })}>
                  {input.name}
                </option>
              ))}
            </optgroup>
          )}
          {step.files.length > 0 && (
            <optgroup label={t("auto.step.files")}>
              {step.files.map((file) => (
                <option key={file.id} value={rewriteKey({ kind: "file", name: file.name })}>
                  {file.name}
                </option>
              ))}
            </optgroup>
          )}
        </select>
      </label>
      {picked !== undefined && (
        <div className="autostep__pair">
          <span className="autostep__label">{t("auto.step.roomPath")}</span>
          {roomPath === undefined ? (
            <span className="autostep__hint">{t("auto.step.rewritesPathNone")}</span>
          ) : (
            <span className="autostep__mono">{roomPath}</span>
          )}
        </div>
      )}
    </>
  );
}

/**
 * **Where a clean room step's file goes inside the room's temporary folder** (`AMB-D-1240`), written
 * when the caret leaves the box. Whoever builds the step names it, since the room names nothing at
 * random; a box emptied takes it away. Whether it is a path inside the folder that no other file of the
 * step already takes is core's to say.
 */
function RoomPathField({
  held,
  name,
  onWrite,
}: {
  held: string | undefined;
  /** The input, output or file the path is of, for the box's label. */
  name: string;
  onWrite: (to: string | null) => void;
}) {
  const [typed, setTyped] = useDraft(held ?? "");
  return (
    <label className="autostep__pair">
      <span className="autostep__label">{t("auto.step.roomPath")}</span>
      <input
        {...asTyped}
        className="autostep__mono"
        aria-label={tf("auto.step.roomPathOf", { name })}
        placeholder="src/score.abc"
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={() => {
          const to = typed.trim() === "" ? null : typed.trim();
          // The box shows the path as it is written, without the spaces around it.
          setTyped(to ?? "");
          if (to !== (held ?? null)) onWrite(to);
        }}
      />
    </label>
  );
}

/** The kinds of input a clean room step puts a file of in its room: a value or a file. */
const ROOM_INPUT_KINDS: AutomationPortDto["kind"][] = ["value", "file"];

/**
 * One thing a step takes in, read the way the automation's panel reads a way out: where it comes from,
 * an arrow, and what it is. On a clean room step, a value or a file says under it where it goes inside
 * the room.
 */
function InputRow({
  action,
  step,
  input,
  run,
}: {
  action: AutomationActionDetailDto;
  step: AutomationStepDto;
  input: AutomationPortDto;
  run: Run;
}) {
  const graph = actionGraph(action)!;
  const now = wireInto(graph, step.id, input.name);
  const choices = wireChoices(graph, step.id, input, t("auto.pic.actionSelf"));
  const picked = now === undefined ? "" : choiceKey(now.fromId, now.fromExitName, now.fromPortName);
  return (
    <DeclItem
      edit={
        <DeclEdit
          label={t("auto.decl.inputs")}
          name={input.name}
          kind={input.kind}
          kinds={choicesOfKinds(step.cleanRoom ? CLEAN_ROOM_KINDS : PORT_KINDS)}
          required={input.required}
          onRename={(to) => void run(editAutomationInput("step", step.id, input.name, { name: to }))}
          onKind={(to) =>
            void run(
              editAutomationInput("step", step.id, input.name, {
                kind: to as AutomationPortDto["kind"],
              }),
            )
          }
          onRequired={(to) =>
            void run(editAutomationInput("step", step.id, input.name, { required: to }))
          }
          onRemove={() => void run(removeAutomationInput("step", step.id, input.name))}
        />
      }
      below={
        step.cleanRoom && ROOM_INPUT_KINDS.includes(input.kind) ? (
          <div className="autostep__outfile">
            <RoomPathField
              held={input.roomPath}
              name={input.name}
              onWrite={(to) => void run(editAutomationInput("step", step.id, input.name, { roomPath: to }))}
            />
          </div>
        ) : undefined
      }
    >
      <select
        aria-label={input.name}
        value={picked}
        onChange={(e) => {
          const chosen = choices.find((one) => one.key === e.target.value);
          if (chosen === undefined) {
            if (now !== undefined) void run(clearAutomationWire(now.id));
            return;
          }
          void run(
            setAutomationWire(
              "action",
              { boxId: chosen.boxId, exitName: chosen.exitName, portName: chosen.portName },
              { boxId: step.id, portName: input.name },
            ),
          );
        }}
      >
        <option value="">{t("auto.step.unwired")}</option>
        {choices.map((one) => (
          <option key={one.key} value={one.key}>
            {/* What the action was handed comes in from the action itself, which leaves by no way
                out — so it is named without one. */}
            {one.boxId === ACTION_BOUNDARY || one.exitName === undefined
              ? `${one.boxName} · ${one.portName}`
              : `${one.boxName} · ${exitLabel(one.exitName)} · ${one.portName}`}
          </option>
        ))}
      </select>
      {input.required && !fed(graph, step.id, input.name) && (
        <span className="autostep__unfed">
          <Icon name="warning" />
          {tf("auto.pic.unfed", { names: input.name })}
        </span>
      )}
      <span className="autostep__arrow" aria-hidden="true">→</span>
      <PortChip port={input} />
    </DeclItem>
  );
}

/**
 * What a step is handed besides its prompt, as four toggles — each one a separate flag on the step.
 * Pressed is handed. A clean room step is handed none of them, so they stand off and take no press.
 */
function GiveToggles({ step, run }: { step: AutomationStepDto; run: Run }) {
  const toggles: { on: boolean; label: string; write: (to: boolean) => Parameters<typeof editAutomationStep>[1] }[] = [
    { on: step.showHistory, label: t("auto.give.history"), write: (to) => ({ history: to }) },
    { on: step.showNotes, label: t("auto.give.taskNotes"), write: (to) => ({ taskNotes: to }) },
    { on: step.showDecisions, label: t("auto.give.taskDecisions"), write: (to) => ({ taskDecisions: to }) },
    { on: step.showComments, label: t("auto.give.taskComments"), write: (to) => ({ taskComments: to }) },
  ];
  return (
    <div className="autogive">
      {toggles.map((one) => {
        const on = one.on && !step.cleanRoom;
        return (
          <button
            key={one.label}
            type="button"
            className={on ? "autogive__tog autogive__tog--on" : "autogive__tog"}
            aria-pressed={on}
            disabled={step.cleanRoom}
            onClick={() => void run(editAutomationStep(step.id, one.write(!one.on)))}
          >
            {one.label}
          </button>
        );
      })}
    </div>
  );
}

/**
 * One file a clean room step reads: its name, its path and where it goes inside the room, each written
 * when the caret leaves its box, whether it may be missing, and the press that takes it off the list.
 * An emptied name or path goes back to what it held — a file keeps both, and taking one away is the
 * press beside them. An emptied path inside the room takes it away.
 */
function FileRow({ file, run }: { file: AutomationStepFileDto; run: Run }) {
  const [name, setName] = useDraft(file.name);
  const [path, setPath] = useDraft(file.path);
  return (
    <div className="autostep__file">
      <input
        {...asTyped}
        className="autostep__declname"
        aria-label={t("auto.step.fileName")}
        placeholder={t("auto.step.fileName")}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onBlur={() => {
          const now = name.trim();
          if (now === "") setName(file.name);
          else if (now !== file.name) void run(editAutomationStepFile(file.id, { name: now }));
        }}
      />
      <input
        {...asTyped}
        className="autostep__declname autostep__mono"
        aria-label={t("auto.step.filePath")}
        placeholder={t("auto.step.filePath")}
        value={path}
        onChange={(e) => setPath(e.target.value)}
        onBlur={() => {
          const now = path.trim();
          if (now === "") setPath(file.path);
          else if (now !== file.path) void run(editAutomationStepFile(file.id, { path: now }));
        }}
      />
      <RoomPathField
        held={file.roomPath}
        name={file.name}
        onWrite={(to) => void run(editAutomationStepFile(file.id, { roomPath: to }))}
      />
      <button type="button" className="btn" onClick={() => void run(removeAutomationStepFile(file.id))}>
        {t("auto.step.remove")}
      </button>
    </div>
  );
}

/**
 * The row a file is added in, opened by the heading's "＋ add": a name and a path, both owed. What
 * was typed stays through a refusal, so it can be fixed in place.
 */
function FileAdd({
  stepId,
  run,
  onClose,
}: {
  stepId: number;
  run: Run;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const ready = name.trim() !== "" && path.trim() !== "";
  const add = async () => {
    if (!ready) return;
    if (await run(addAutomationStepFile(stepId, { name: name.trim(), path: path.trim() }))) {
      onClose();
    }
  };
  const keys = (e: KeyboardEvent<HTMLInputElement>) => {
    if (isEnterSubmit(e)) void add();
    if (e.key === "Escape") onClose();
  };
  return (
    <div className="autostep__file autostep__declare">
      <input
        {...asTyped}
        className="autostep__declname"
        aria-label={t("auto.step.fileName")}
        placeholder={t("auto.step.fileName")}
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={keys}
      />
      <input
        {...asTyped}
        className="autostep__declname autostep__mono"
        aria-label={t("auto.step.filePath")}
        placeholder={t("auto.step.filePath")}
        value={path}
        onChange={(e) => setPath(e.target.value)}
        onKeyDown={keys}
      />
      <button type="button" className="btn" disabled={!ready} onClick={() => void add()}>
        {t("auto.step.add")}
      </button>
    </div>
  );
}

/** The files a clean room step reads, in their order, with the heading's "＋ add" for one more. */
function StepFiles({ step, run }: { step: AutomationStepDto; run: Run }) {
  const [open, setOpen] = useState(false);
  return (
    <Sec title={t("auto.step.files")} onAdd={() => setOpen(!open)}>
      {step.files.map((file) => (
        <FileRow key={file.id} file={file} run={run} />
      ))}
      {open && <FileAdd stepId={step.id} run={run} onClose={() => setOpen(false)} />}
    </Sec>
  );
}

/** Arguments as the box holds them — one to a line, with the empty lines left out. */
function argLines(text: string): string[] {
  return text.split(/\r?\n/).filter((one) => one !== "");
}

/**
 * The program a script step runs, its arguments and its timeout, each written on the step when the
 * caret leaves its box.
 *
 * **A script is written whole**, so every box sends all three. Until a step has a script, a box left
 * with no command writes nothing: the switch to a script opens these boxes, and a script with no
 * program is not one core keeps. Whether the command is a full path and the timeout is in range is
 * core's to say, and its refusal is drawn at the top like any other.
 */
function ScriptFields({ step, run }: { step: AutomationStepDto; run: Run }) {
  const [program, setProgram] = useDraft(step.script?.program ?? "");
  const [args, setArgs] = useDraft((step.script?.args ?? []).join("\n"));
  const [minutes, setMinutes] = useDraft(step.script === undefined ? "" : String(step.script.timeoutMinutes));

  const write = () => {
    if (step.script === undefined && program.trim() === "") return;
    const script: StepScript = {
      program: program.trim(),
      args: argLines(args),
      timeoutMinutes: minutes.trim() === "" ? undefined : Number(minutes),
    };
    const now = step.script;
    if (
      now !== undefined &&
      now.program === script.program &&
      now.timeoutMinutes === script.timeoutMinutes &&
      now.args.join("\n") === script.args.join("\n")
    ) {
      return;
    }
    void run(editAutomationStep(step.id, { script }));
  };

  return (
    <>
      <div className="autostep__pair autostep__pair--top">
        <span className="autostep__label">{t("auto.step.program")}</span>
        <div className="autostep__field">
          <input
            {...asTyped}
            className="autostep__mono"
            aria-label={t("auto.step.program")}
            value={program}
            onChange={(e) => setProgram(e.target.value)}
            onBlur={write}
          />
          <span className="autostep__hint">{t("auto.step.programHint")}</span>
        </div>
      </div>
      <div className="autostep__pair autostep__pair--top">
        <span className="autostep__label">{t("auto.step.args")}</span>
        <div className="autostep__field">
          <textarea
            {...asTyped}
            className="autostep__mono"
            aria-label={t("auto.step.args")}
            rows={4}
            value={args}
            onChange={(e) => setArgs(e.target.value)}
            onBlur={write}
          />
          <span className="autostep__hint">{t("auto.step.argsHint")}</span>
        </div>
      </div>
      <div className="autostep__pair autostep__pair--top">
        <span className="autostep__label">{t("auto.step.timeout")}</span>
        <div className="autostep__field">
          <span className="autostep__limit">
            <input
              type="number"
              min={1}
              aria-label={t("auto.step.timeout")}
              value={minutes}
              onChange={(e) => setMinutes(e.target.value)}
              onBlur={write}
            />
            {t("auto.step.minutes")}
          </span>
          <span className="autostep__hint">{t("auto.step.timeoutHint")}</span>
        </div>
      </div>
    </>
  );
}

/**
 * What changes one MCP server, opened on its "⋯": its name, the program it is started as, that
 * program's arguments and the tools the agent is let use, each written when the caret leaves its box,
 * and the press that stops handing it. The arguments and the tools are written whole, one to a line.
 */
function McpEdit({ server, run }: { server: AutomationStepMcpDto; run: Run }) {
  const [name, setName] = useDraft(server.name);
  const [command, setCommand] = useDraft(server.command);
  const [args, setArgs] = useDraft(server.args.join("\n"));
  const [tools, setTools] = useDraft(server.tools.join("\n"));
  const writeLines = (field: "args" | "tools", typed: string) => {
    const lines = argLines(typed);
    if (lines.join("\n") !== server[field].join("\n")) {
      void run(editAutomationStepMcp(server.id, field === "args" ? { args: lines } : { tools: lines }));
    }
  };
  return (
    <div className="autostep__outfile">
      <label className="autostep__pair">
        <span className="autostep__label">{t("auto.step.mcpName")}</span>
        <input
          {...asTyped}
          className="autostep__mono"
          aria-label={t("auto.step.mcpName")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onBlur={() => {
            // A server keeps a name: emptied, it goes back to the one it had.
            const now = name.trim();
            if (now === "") setName(server.name);
            else if (now !== server.name) void run(editAutomationStepMcp(server.id, { name: now }));
          }}
        />
      </label>
      <label className="autostep__pair">
        <span className="autostep__label">{t("auto.step.program")}</span>
        <input
          {...asTyped}
          className="autostep__mono"
          aria-label={t("auto.step.program")}
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          onBlur={() => {
            const now = command.trim();
            if (now === "") setCommand(server.command);
            else if (now !== server.command) void run(editAutomationStepMcp(server.id, { command: now }));
          }}
        />
      </label>
      <div className="autostep__pair autostep__pair--top">
        <span className="autostep__label">{t("auto.step.args")}</span>
        <div className="autostep__field">
          <textarea
            {...asTyped}
            className="autostep__mono"
            aria-label={t("auto.step.args")}
            rows={3}
            value={args}
            onChange={(e) => setArgs(e.target.value)}
            onBlur={() => writeLines("args", args)}
          />
          <span className="autostep__hint">{t("auto.step.argsHint")}</span>
        </div>
      </div>
      <div className="autostep__pair autostep__pair--top">
        <span className="autostep__label">{t("auto.step.mcpTools")}</span>
        <div className="autostep__field">
          <textarea
            {...asTyped}
            className="autostep__mono"
            aria-label={t("auto.step.mcpTools")}
            rows={3}
            value={tools}
            onChange={(e) => setTools(e.target.value)}
            onBlur={() => writeLines("tools", tools)}
          />
          <span className="autostep__hint">{t("auto.step.mcpToolsHint")}</span>
        </div>
      </div>
      <div className="autostep__decl">
        <button type="button" className="btn" onClick={() => void run(removeAutomationStepMcp(server.id))}>
          {t("auto.step.remove")}
        </button>
      </div>
    </div>
  );
}

/**
 * The row the MCP section's "＋ add" opens: the name and the program, the two a server cannot go
 * without. Its arguments and tools are written afterwards on its "⋯".
 */
function McpAdd({ step, run, onClose }: { step: AutomationStepDto; run: Run; onClose: () => void }) {
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const { busy, run: once } = useSingleFlight();
  const ready = name.trim() !== "" && command.trim() !== "";
  const press = () =>
    once(() =>
      run(addAutomationStepMcp(step.id, { name: name.trim(), command: command.trim(), args: [], tools: [] })).then(
        (written) => {
          if (written) onClose();
        },
      ),
    );
  const keys = (e: KeyboardEvent) => {
    if (isEnterSubmit(e) && ready) press();
    if (e.key === "Escape") onClose();
  };
  return (
    <div className="autostep__declare">
      <input
        {...asTyped}
        className="autostep__declname"
        placeholder={t("auto.step.mcpName")}
        aria-label={t("auto.step.mcpName")}
        value={name}
        autoFocus
        onChange={(e) => setName(e.target.value)}
        onKeyDown={keys}
      />
      <input
        {...asTyped}
        className="autostep__declname autostep__mono"
        placeholder={t("auto.step.program")}
        aria-label={t("auto.step.program")}
        value={command}
        onChange={(e) => setCommand(e.target.value)}
        onKeyDown={keys}
      />
      <button type="button" className="btn" disabled={busy || !ready} onClick={press}>
        {t("auto.step.add")}
      </button>
    </div>
  );
}

/**
 * The MCP servers a clean room step is handed, one to a row: the name its tools are called by and the
 * program it is started as, with the rest behind "⋯". None declared hands none.
 */
function McpSec({ step, run }: { step: AutomationStepDto; run: Run }) {
  const [open, setOpen] = useState(false);
  return (
    <Sec title={t("auto.step.mcp")} onAdd={() => setOpen(!open)}>
      {step.mcp.map((server) => (
        <DeclItem key={server.id} edit={<McpEdit server={server} run={run} />}>
          <span className="autostep__mono">{server.name}</span>
          <span className="autostep__hint autostep__mono">{server.command}</span>
        </DeclItem>
      ))}
      {open && <McpAdd step={step} run={run} onClose={() => setOpen(false)} />}
    </Sec>
  );
}

/** One sample of JSON under the line that names it, with the press that copies it. */
function Sample({ caption, text }: { caption: string; text: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch { /* where the clipboard is unavailable, quietly skip */ }
  };
  return (
    <div className="autostep__sample">
      <div className="autostep__samplehead">
        <span>{caption}</span>
        <button type="button" className="btn" onClick={() => void copy()}>
          {copied ? t("auto.step.sampleCopied") : t("auto.step.sampleCopy")}
        </button>
      </div>
      <pre className="autostep__mono">{text}</pre>
    </div>
  );
}

/**
 * What the program is handed on its way in and writes on its way out, and when the step leaves by
 * the error way out instead.
 */
function ScriptHandoff({ step }: { step: AutomationStepDto }) {
  return (
    <Sec title={t("auto.step.handoff")}>
      <p className="autostep__said">{t("auto.step.handoffIn")}</p>
      <Sample caption="input.json" text={inputSample(step.inputs)} />
      <span className="autostep__hint">{t("auto.step.handoffInHint")}</span>
      <p className="autostep__said">{t("auto.step.handoffOut")}</p>
      {outputSamples(step.exits).map((one) => (
        <Sample
          key={one.exit}
          caption={
            one.required.length === 0
              ? tf("auto.step.handoffExit", { name: one.exit })
              : tf("auto.step.handoffExitRequired", { name: one.exit, names: listLabel(one.required) })
          }
          text={one.text}
        />
      ))}
      <span className="autostep__hint">{t("auto.step.handoffOutHint")}</span>
      <div className="autostep__said">
        {t("auto.step.handoffError")}
        <ul className="autostep__errs">
          <li>{t("auto.step.handoffErrStart")}</li>
          <li>{t("auto.step.handoffErrTimeout")}</li>
          <li>{t("auto.step.handoffErrCode")}</li>
          <li>{t("auto.step.handoffErrOutput")}</li>
          <li>{t("auto.step.handoffErrExit")}</li>
        </ul>
      </div>
    </Sec>
  );
}

export function AutomationActionStepPanel({
  action,
  stepId,
  onRemoved,
  onPutNext,
}: {
  action: AutomationActionDetailDto | null;
  /** The step the picture is showing as pressed, or nothing while none is. */
  stepId: number | null;
  /** The panel has nothing left to draw once its step is gone. */
  onRemoved: () => void;
  /** Open the dialog that puts a step on after one way out of this step that says nothing yet. */
  onPutNext?: (exitName: string) => void;
}) {
  const step = action?.steps.find((one) => one.id === stepId) ?? null;
  const [prompt, setPrompt] = useDraft(step?.prompt ?? "");
  // The way out whose card has the row open that declares one more thing it hands on.
  const [adding, setAdding] = useState<number | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  // The step switched to a script that has none written yet: its boxes stand open until the command
  // is, since core keeps no script without a program.
  const [scriptOpen, setScriptOpen] = useState<number | null>(null);
  // The input just joined to the output of the same name before it, said until the next write.
  const [joined, setJoined] = useState<{ input: string; no: number; step: string; port: string } | null>(null);

  const run: Run = (write) => {
    setRefused(null);
    setJoined(null);
    return Promise.resolve(write)
      .then(() => true)
      .catch((e: unknown) => {
        setRefused(errText(e));
        return false;
      });
  };

  if (action === null || step === null) {
    return <div className="auto__empty">{t("auto.act.stepNone")}</div>;
  }

  const isEntry = action.entryStepId === step.id;
  const byScript = step.script !== undefined || scriptOpen === step.id;
  // Back to an AI clears a script that was written; one only opened has nothing to clear.
  const runBy = (script: boolean) => {
    if (script === byScript) return;
    setScriptOpen(script ? step.id : null);
    if (!script && step.script !== undefined) void run(editAutomationStep(step.id, { script: null }));
  };
  // Where the working folder may be taken from: what the action is answered with where it is placed,
  // and what reaches this step from inside. A name, never a path — the answer is written on the
  // placement.
  const folderNames = [
    ...action.settings.filter((one) => one.kind === "folder").map((one) => one.name),
    ...action.inputs.filter((one) => one.kind === "file").map((one) => one.name),
    ...step.inputs.filter((one) => one.kind === "file").map((one) => one.name),
  ];

  // Physical, and it takes what the step declared and every line naming it, so the confirm comes
  // before the write.
  const remove = async () => {
    if (!(await confirmDialog(t("auto.act.stepRemoveConfirm")))) return;
    if (await run(removeAutomationStep(step.id))) onRemoved();
  };

  return (
    <div className="autostep">
      {refused !== null && <ErrorNote tone="quiet">{refused}</ErrorNote>}

      {/* An action opens at one step, so the switch is turned on at the step that is to take over and
          never off: the picture's entry mark moving is what says there is only one. */}
      <Switch
        boxed
        label={t("auto.act.entrySwitch")}
        checked={isEntry}
        disabled={isEntry}
        onChange={(to) => to && void run(setAutomationActionEntry(action.id, step.id))}
      />

      <Sec title={t("auto.step.howRuns")}>
        <RunBy script={byScript} onChange={runBy} />
        {byScript && <ScriptFields key={step.id} step={step} run={run} />}
        <label className="autostep__pair">
          <span className="autostep__label">{t("auto.step.folder")}</span>
          <select
            value={step.workDirRef ?? ""}
            onChange={(e) =>
              void run(
                editAutomationStep(step.id, {
                  workDir: e.target.value === "" ? null : e.target.value,
                }),
              )
            }
          >
            <option value="">{t("auto.step.folderNone")}</option>
            {step.workDirRef !== undefined && !folderNames.includes(step.workDirRef) && (
              <option value={step.workDirRef}>{step.workDirRef}</option>
            )}
            {folderNames.map((one) => (
              <option key={one} value={one}>
                {one}
              </option>
            ))}
          </select>
        </label>
        {!byScript && (
          <Switch
            label={t("auto.step.interactive")}
            checked={step.interactive}
            onChange={(to) => void run(editAutomationStep(step.id, { interactive: to }))}
          />
        )}
        {/* A script is no clean room — core refuses the two together — so the switch is an AI's. */}
        {!byScript && (
          <Switch
            label={t("auto.step.cleanRoom")}
            checked={step.cleanRoom}
            onChange={(to) => void run(editAutomationStep(step.id, { cleanRoom: to }))}
          />
        )}
        {!byScript && <span className="autostep__hint">{t("auto.step.cleanRoomHint")}</span>}
        {/* What a closed task gets instead is said where it happens — the run's history — rather
            than under this switch (`AMB-D-963`). */}
        <Switch
          label={t("auto.step.reportToTask")}
          checked={step.reportToTask}
          onChange={(to) => void run(editAutomationStep(step.id, { reportToTask: to }))}
        />
      </Sec>

      {!byScript && (
        <Sec title={t("auto.step.prompt")}>
          <textarea
            {...asTyped}
            className="autostep__prompt"
            aria-label={t("auto.step.prompt")}
            rows={6}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onBlur={() => prompt !== step.prompt && void run(editAutomationStep(step.id, { prompt }))}
          />
        </Sec>
      )}

      {!byScript && step.cleanRoom && <StepFiles key={`files-${step.id}`} step={step} run={run} />}

      <DeclSec
        title={t("auto.decl.inputs")}
        what={t("auto.decl.inputName")}
        kinds={choicesOfKinds(step.cleanRoom ? CLEAN_ROOM_KINDS : PORT_KINDS)}
        onAdd={async (declared, kind) => {
          const port = { name: declared, kind: kind as AutomationPortDto["kind"] };
          // Read off the picture before the write: the input does not have to exist to find an output
          // it could be joined to.
          const graph = actionGraph(action)!;
          const from = sameNameBefore(graph, step.id, port);
          if (!(await run(declareAutomationInput("step", step.id, port)))) return false;
          if (from === undefined) return true;
          const wired = await run(
            setAutomationWire(
              "action",
              { boxId: from.boxId, exitName: from.exitName, portName: from.portName },
              { boxId: step.id, portName: declared },
            ),
          );
          if (wired) {
            setJoined({
              input: declared,
              no: pictureOrder(graph).numberOf.get(from.boxId) ?? 0,
              step: from.boxName,
              port: from.portName,
            });
          }
          return true;
        }}
      >
        {step.inputs.map((input) => (
          <InputRow key={input.name} action={action} step={step} input={input} run={run} />
        ))}
        {joined !== null && (
          <div className="autostep__joined" role="status">
            <span>{tf("auto.step.joined", { no: joined.no, step: joined.step, name: joined.port })}</span>
            <button
              type="button"
              className="btn"
              onClick={() => {
                const now = wireInto(actionGraph(action)!, step.id, joined.input);
                if (now === undefined) setJoined(null);
                else void run(clearAutomationWire(now.id));
              }}
            >
              {t("auto.step.joinedUndo")}
            </button>
          </div>
        )}
      </DeclSec>

      <DeclSec
        title={t("auto.step.exits")}
        what={t("auto.step.exitName")}
        kinds={null}
        onAdd={(declared) => run(declareAutomationExit("step", step.id, declared))}
      >
        {/* The error way out last, as the action's own list has it: it is the one nobody named, and
            between two named ones it reads as one of them. */}
        {[...step.exits]
          .sort((a, b) => Number(a.name === ERROR_EXIT) - Number(b.name === ERROR_EXIT))
          .map((one) => (
            <ExitCard
              key={one.id}
              action={action}
              step={step}
              exit={one}
              adding={adding === one.id}
              onAddOutput={() => setAdding(one.id)}
              onAdded={() => setAdding(null)}
              run={run}
              onPutNext={onPutNext === undefined ? undefined : () => onPutNext(one.name)}
            />
          ))}
      </DeclSec>

      {byScript ? (
        <ScriptHandoff step={step} />
      ) : (
        <Sec title={t("auto.give.title")}>
          <GiveToggles step={step} run={run} />
        </Sec>
      )}

      {!byScript && step.cleanRoom && <McpSec key={`mcp-${step.id}`} step={step} run={run} />}

      <div className="actpanel__foot">
        <button type="button" className="btn btn--danger" onClick={() => void remove()}>
          {t("auto.act.stepRemove")}
        </button>
      </div>

    </div>
  );
}
