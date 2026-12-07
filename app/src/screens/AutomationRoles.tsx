// The roles of one automation, on its build screen's two tabs (`./AutomationBuildScreen`).
//
// **The "Roles" tab is one role at a time** (`AMB-D-1265`): the roles down the left, each with how
// many it has, and the press that adds one under them; beside them, the head of the role picked — its
// icon, its name and the "⋯" that redraws the icon or removes the role — then three cards side by side:
// how its round starts, how many it has, and the agent and model its steps fall back to where a step
// chose none (`AMB-D-960`). Under the cards, the triggers aimed at the role, and under those the picture
// of how it works, which the build screen draws.
//
// **The "Whole" tab lists the roles as a table** (`AutomationRoleTable`): how each starts, how many it
// has and how many triggers are aimed at it. A press on a row picks that role on the "Roles" tab.
//
// **How a role starts is two presses side by side** (`AMB-D-1127`): by a task of the role turning up,
// or by a trigger aimed at it. A role just added starts by a task. Pressing the other takes away where
// its round starts (`AMB-D-1142`) and leaves what is placed on the picture; a role failed rounds are
// filed to is not made to start by a trigger, and core's sentence says so under the card.
//
// **The triggers aimed at a role are listed whatever it starts by**: one that files a task for a role
// started by a task is aimed at it as much as one that starts the round. Each opens its card, and
// "+ Add a trigger" opens a new one already aimed at the role.
//
// **How many a role has is a number held before it is written** (`AMB-D-1189`): it is stepped on its
// card, and the build screen writes it once the reader stops (`useHeldNumbers`). The list and the table
// show the number held, so the three never disagree.
//
// **Every write here goes to the draft** (`AMB-D-1005`): a role is in the version the next save makes,
// and "Discard changes" takes it back the way it takes back a box.
//
// **The agent and model are written out whole on the card**, and a press on them opens the two
// pulldowns. **They are chosen the way a step's are** (`./AutomationStepPanel`): the agents this
// project could start, one not on this machine named but not pickable, and the models the agent's own
// CLI lists (`AMB-D-865`). A new agent puts the model back to the agent's own default. Under them, how
// many steps of the round chose for themselves, which opens the table of every step's
// (`./AutomationRoleCarriers`).
import { useRef, useState } from "react";
import {
  addAutomationRole,
  editAutomationRole,
  moveAutomationRole,
  removeAutomationRole,
} from "../core/automations";
import { confirmDialog } from "../core/dialog";
import { errText, t, tf } from "../core/i18n";
import { asTyped } from "../core/keys";
import { Icon } from "../components/Icon";
import { Identicon } from "../components/identicon";
import { Menu, MenuItem } from "../components/Menu";
import { Stepper } from "../components/Stepper";
import { useAgents, useDraft, useModels } from "./automationPanel";
import { AutomationRoleCarriers, roleCarrierRows } from "./AutomationRoleCarriers";
import { MIN_HEADCOUNT, type HeldNumbers } from "./AutomationSettings";
import { triggerLabel } from "./AutomationTrigger";
import type { PicGraph } from "./automationLayout";
import type { AutomationDetailDto, AutomationRoleDto, AutomationTriggerDto } from "../bindings/bindings";

/** The two ways a role's round starts, in the order they are offered in. */
const STARTS_BY: { id: AutomationRoleDto["startsBy"]; label: () => string }[] = [
  { id: "task", label: () => t("auto.build.roleStartsTask") },
  { id: "trigger", label: () => t("auto.build.roleStartsTrigger") },
];

/** The triggers aimed at a role, in the automation's order. */
function aimedAt(automation: AutomationDetailDto, roleId: number): AutomationTriggerDto[] {
  return automation.triggers.filter((one) => one.roleId === roleId);
}

/** A role's picture, drawn from its icon seed, or from what the role is called until one is written.
 *  It takes any shape that carries the two, so a task's role is drawn by the same rule. */
export function RoleIcon({ role, size }: { role: { icon?: string | null; name: string }; size: number }) {
  return <Identicon seed={role.icon ?? role.name} size={size} />;
}

/** The roles down the left, each with how many it has, the picked one marked, and the press that adds
 *  one under them. */
export function AutomationRoleList({
  automation,
  held,
  pickedId,
  onPick,
  onAdded,
}: {
  automation: AutomationDetailDto;
  /** The headcounts stepped and not yet written, so the row shows what the card does. */
  held: Pick<HeldNumbers, "headcount">;
  pickedId: number | null;
  onPick: (roleId: number) => void;
  /** Called once the new role is written, with how many roles there were at the press: the new one
   *  goes after them. */
  onAdded: (before: number) => void;
}) {
  const [refused, setRefused] = useState<string | null>(null);
  const add = () => {
    setRefused(null);
    const before = automation.roles.length;
    addAutomationRole(automation.id, tf("auto.build.roleNew", { n: before + 1 }))
      .then(() => onAdded(before))
      .catch((e: unknown) => setRefused(errText(e)));
  };
  return (
    <div className="autoroles">
      {automation.roles.length > 0 && (
        <ul className="autoroles__list">
          {automation.roles.map((role) => (
            <li key={role.id}>
              <button
                type="button"
                className="autoroles__row"
                aria-current={role.id === pickedId ? "true" : undefined}
                onClick={() => onPick(role.id)}
              >
                <RoleIcon role={role} size={14} />
                <span className="autoroles__name">{role.name}</span>
                <span className="autoroles__count">
                  {tf("auto.side.headcountValue", { n: held.headcount(role.id, role.headcount) })}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <button type="button" className="autoroles__add" onClick={add}>
        {t("auto.build.roleAdd")}
      </button>
      {refused !== null && <span className="actpanel__refused" role="alert">{refused}</span>}
    </div>
  );
}

/**
 * The picked role's head: its icon and name, where it stands in the list, and the "⋯" that redraws
 * the icon or removes the role.
 */
export function AutomationRoleHead({
  automation,
  role,
  onRemoved,
}: {
  automation: AutomationDetailDto;
  role: AutomationRoleDto;
  onRemoved: () => void;
}) {
  const [name, setName] = useDraft(role.name);
  const [refused, setRefused] = useState<string | null>(null);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const more = useRef<HTMLButtonElement | null>(null);
  const run = (write: Promise<void>) => {
    setRefused(null);
    write.catch((e: unknown) => setRefused(errText(e)));
  };
  const rename = () => {
    if (name.trim() === "" || name === role.name) {
      setName(role.name);
      return;
    }
    setRefused(null);
    editAutomationRole(role.id, { name }).catch((e: unknown) => {
      setName(role.name);
      setRefused(errText(e));
    });
  };
  const at = automation.roles.findIndex((one) => one.id === role.id);
  const before = automation.roles[at - 1];
  const after = automation.roles[at + 1];
  const remove = async () => {
    if (!(await confirmDialog(tf("auto.build.roleRemoveConfirm", { name: role.name })))) return;
    try {
      setRefused(null);
      await removeAutomationRole(role.id);
      onRemoved();
    } catch (e) {
      setRefused(errText(e));
    }
  };
  return (
    <div className="autorole">
      <div className="autorole__head">
        <RoleIcon role={role} size={34} />
        <input
          {...asTyped}
          className="autorole__name"
          aria-label={t("auto.build.roleName")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onBlur={rename}
        />
        <button
          type="button"
          className="btn"
          disabled={before === undefined}
          onClick={() => before !== undefined && run(moveAutomationRole(role.id, "before", before.id))}
        >
          {t("auto.build.roleUp")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={after === undefined}
          onClick={() => after !== undefined && run(moveAutomationRole(role.id, "after", after.id))}
        >
          {t("auto.build.roleDown")}
        </button>
        <button
          ref={more}
          type="button"
          className="btn autorole__more"
          title={t("auto.build.roleMore")}
          aria-label={t("auto.build.roleMore")}
          aria-haspopup="menu"
          aria-expanded={menuAt !== null}
          onClick={(e) => {
            if (menuAt !== null) {
              setMenuAt(null);
              return;
            }
            // Under the button's right end, not at the pointer: a press from the keyboard has none.
            const box = e.currentTarget.getBoundingClientRect();
            setMenuAt({ x: box.right, y: box.bottom + 6 });
          }}
        >
          <Icon name="more" />
        </button>
        {menuAt !== null && (
          <Menu at={menuAt} align="end" from={more} label={t("auto.build.roleMore")} onClose={() => setMenuAt(null)}>
            <MenuItem
              onClick={() => {
                setMenuAt(null);
                run(editAutomationRole(role.id, { icon: crypto.randomUUID() }));
              }}
            >
              {t("auto.build.roleIconRedo")}
            </MenuItem>
            <MenuItem
              apart
              onClick={() => {
                setMenuAt(null);
                void remove();
              }}
            >
              {t("auto.build.roleRemove")}
            </MenuItem>
          </Menu>
        )}
      </div>
      {refused !== null && <span className="actpanel__refused" role="alert">{refused}</span>}
    </div>
  );
}

/** The card of how the role's round starts: the two ways side by side. */
function StartsCard({ role }: { role: AutomationRoleDto }) {
  const [refused, setRefused] = useState<string | null>(null);
  const write = (startsBy: AutomationRoleDto["startsBy"]) => {
    setRefused(null);
    editAutomationRole(role.id, { startsBy }).catch((e: unknown) => setRefused(errText(e)));
  };
  return (
    <div className="autocard">
      <span className="autocard__label">{t("auto.build.roleStartsBy")}</span>
      <span className="autorole__seg" role="group" aria-label={t("auto.build.roleStartsBy")}>
        {STARTS_BY.map((one) => (
          <button
            key={one.id}
            type="button"
            aria-pressed={role.startsBy === one.id}
            onClick={() => role.startsBy !== one.id && write(one.id)}
          >
            {one.label()}
          </button>
        ))}
      </span>
      {refused !== null && <span className="actpanel__refused" role="alert">{refused}</span>}
    </div>
  );
}

/** The card of how many the role has, stepped from 1 to the cap core sets (`AMB-D-1124`). */
function HeadcountCard({
  automation,
  role,
  held,
}: {
  automation: AutomationDetailDto;
  role: AutomationRoleDto;
  held: HeldNumbers;
}) {
  return (
    <div className="autocard">
      <span className="autocard__label">{t("auto.side.headcount")}</span>
      <Stepper
        value={held.headcount(role.id, role.headcount)}
        min={MIN_HEADCOUNT}
        max={automation.maxHeadcount}
        label={tf("auto.side.headcountOf", { role: role.name })}
        valueTemplate={t("auto.side.headcountValue")}
        lessLabel={t("auto.side.headcountLess")}
        moreLabel={t("auto.side.headcountMore")}
        onStep={(next) => held.hold(`role:${role.id}`, next)}
        onRefused={(no) => held.refuse(`role:${role.id}`, no)}
      />
      {held.failed !== null && <span className="actpanel__refused" role="alert">{held.failed}</span>}
    </div>
  );
}

/**
 * The card of the role's default agent and model, written out whole — the press that opens the two
 * pulldowns that change them — and under it how many steps of the round chose for themselves, the
 * press that opens the table of every step's.
 */
export function AutomationRoleWho({
  automation,
  role,
  overrides,
  open,
  onToggle,
}: {
  automation: AutomationDetailDto;
  role: AutomationRoleDto;
  /** How many steps of the round chose their own agent or model. */
  overrides: number;
  /** Whether the table of every step's agent and model is open. */
  open: boolean;
  onToggle: () => void;
}) {
  const [refused, setRefused] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const agents = useAgents(automation.projectId);
  const models = useModels(role.agent ?? "");
  const run = (write: Promise<void>) => {
    setRefused(null);
    write.catch((e: unknown) => setRefused(errText(e)));
  };
  const agentName =
    role.agent === undefined
      ? t("auto.place.agentNone")
      : (agents.find((one) => one.id === role.agent)?.label ?? role.agent);
  const modelName =
    role.model === undefined
      ? t("auto.step.modelDefault")
      : ((models?.models ?? []).find((one) => one.id === role.model)?.label ?? role.model);
  return (
    <div className="autocard">
      <span className="autocard__label">{t("auto.build.roleWho")}</span>
      <button type="button" className="autorole__whonow" aria-expanded={choosing} onClick={() => setChoosing((now) => !now)}>
        {`${agentName} ／ ${modelName}`}
      </button>
      {choosing && (
        <span className="autorole__who">
          <select
            id={`role-agent-${role.id}`}
            aria-label={t("auto.build.roleAgent")}
            value={role.agent ?? ""}
            onChange={(e) =>
              run(editAutomationRole(role.id, e.target.value === "" ? { agent: null } : { agent: e.target.value, model: null }))
            }
          >
            <option value="">{t("auto.place.agentNone")}</option>
            {role.agent !== undefined && agents.every((one) => one.id !== role.agent) && (
              <option value={role.agent}>{role.agent}</option>
            )}
            {agents.map((one) => (
              <option key={one.id} value={one.id} disabled={!one.installed}>
                {one.installed ? one.label : tf("auto.step.notHere", { agent: one.label })}
              </option>
            ))}
          </select>
          <select
            id={`role-model-${role.id}`}
            aria-label={t("auto.build.roleModel")}
            value={role.model ?? ""}
            disabled={role.agent === undefined}
            onChange={(e) => run(editAutomationRole(role.id, { model: e.target.value === "" ? null : e.target.value }))}
          >
            <option value="">{t("auto.step.modelDefault")}</option>
            {role.model !== undefined && (models?.models ?? []).every((one) => one.id !== role.model) && (
              <option value={role.model}>{role.model}</option>
            )}
            {(models?.models ?? []).map((one) => (
              <option key={one.id} value={one.id}>
                {one.label}
              </option>
            ))}
          </select>
        </span>
      )}
      <button type="button" className="autocard__more" aria-expanded={open} onClick={onToggle}>
        {tf("auto.build.roleOverrides", { n: overrides })}
        <span aria-hidden="true">{" ›"}</span>
      </button>
      {refused !== null && <span className="actpanel__refused" role="alert">{refused}</span>}
    </div>
  );
}

/**
 * **The three cards under the picked role's head** — how it starts, how many it has, and its agent and
 * model — side by side, and the table of every step's agent and model under them while it is open.
 */
export function AutomationRoleCards({
  automation,
  role,
  held,
  graph,
}: {
  automation: AutomationDetailDto;
  role: AutomationRoleDto;
  held: HeldNumbers;
  /** The role's round, as the picture draws it: the steps it reaches are the table's rows. */
  graph: PicGraph | null;
}) {
  const [carriers, setCarriers] = useState(false);
  const overrides = roleCarrierRows(automation, graph).filter(
    (row) => row.carrier.agentByStep || row.carrier.modelByStep,
  ).length;
  return (
    <>
      <div className="autocards">
        <StartsCard role={role} />
        <HeadcountCard automation={automation} role={role} held={held} />
        <AutomationRoleWho
          automation={automation}
          role={role}
          overrides={overrides}
          open={carriers}
          onToggle={() => setCarriers((now) => !now)}
        />
      </div>
      {carriers && <AutomationRoleCarriers automation={automation} graph={graph} />}
    </>
  );
}

/** The card of the triggers aimed at the role, each opening its card, and the press that adds one
 *  aimed at it. */
export function AutomationRoleTriggers({
  automation,
  role,
  onOpen,
  onAdd,
}: {
  automation: AutomationDetailDto;
  role: AutomationRoleDto;
  onOpen: (trigger: AutomationTriggerDto) => void;
  /** Open a new trigger's card, aimed at this role. */
  onAdd: () => void;
}) {
  return (
    <div className="autocard autocard--wrap">
      <span className="autocard__label autocard__label--line">{t("auto.side.trigger")}</span>
      {aimedAt(automation, role.id).map((one) => (
        <button key={one.id} type="button" className="autorole__trigger" onClick={() => onOpen(one)}>
          {triggerLabel(one, automation.roles)}
        </button>
      ))}
      <button type="button" className="autorole__triggeradd" onClick={onAdd}>
        {t("auto.side.triggerAdd")}
      </button>
    </div>
  );
}

/** What a role table's trigger column says where none is aimed at the role. */
const NO_TRIGGER = "—";

/**
 * **The roles as a table, on the "Whole" tab**: each role's name, how it starts, how many it has and
 * how many triggers are aimed at it. A press on a row asks for that role on the "Roles" tab.
 */
export function AutomationRoleTable({
  automation,
  held,
  onOpen,
}: {
  automation: AutomationDetailDto;
  held: Pick<HeldNumbers, "headcount">;
  onOpen: (roleId: number) => void;
}) {
  return (
    <div className="autotable">
      <div className="autotable__row autotable__row--head">
        <span>{t("auto.build.roles")}</span>
        <span>{t("auto.build.roleStartsBy")}</span>
        <span>{t("auto.side.headcount")}</span>
        <span>{t("auto.side.trigger")}</span>
      </div>
      {automation.roles.map((role) => {
        const triggers = aimedAt(automation, role.id).length;
        return (
          <button key={role.id} type="button" className="autotable__row" onClick={() => onOpen(role.id)}>
            <span className="autotable__name">
              <RoleIcon role={role} size={14} />
              <span>{role.name}</span>
            </span>
            <span className="autotable__muted">
              {(STARTS_BY.find((one) => one.id === role.startsBy) ?? STARTS_BY[0]).label()}
            </span>
            <span>{tf("auto.side.headcountValue", { n: held.headcount(role.id, role.headcount) })}</span>
            <span className="autotable__muted">
              {triggers === 0 ? NO_TRIGGER : tf("auto.build.roleTriggerCount", { n: triggers })}
            </span>
          </button>
        );
      })}
    </div>
  );
}
