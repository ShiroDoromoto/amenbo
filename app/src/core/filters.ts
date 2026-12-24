// One dimensional model for filtering.
//
// A filter is defined once, as a dimension with a human-facing label, and the GUI's controls grow
// out of that definition. Dimensions, value sets and labels all live here, leaving the
// screens to lay out one labelled row of values per dimension and nothing more.
//
// Each dimension carries a `cliKey` that pairs it with the CLI's --filter grammar
// (crates/amenbo-core/src/query.rs), which is how a new dimension stays aligned across GUI and CLI.
// Nothing here judges a record: the selection is written in that grammar (`selectionFilter`) and core
// does the narrowing. Text search and AMB-T-NNN / AMB-D-NNN references are not dimensions; the search
// box resolves them (`parseRefQuery`). Dimensions the user defined are grown from the snapshot (see
// custom, below).
import type { DecisionStateDto, DimensionDto } from "../bindings/bindings";
import { parseRef } from "./idref";
import type { Priority } from "../mock/types";
import { priorityLabel, statusLabel, t } from "./i18n";
import { STATUS_ALL } from "./status";

/** One choice within a dimension. `value` matches the CLI's value; `label` is lazy so it follows the language. */
export type FilterOption = {
  value: string;
  label: () => string;
};

/** A single filter dimension (status, assignee, priority, and so on). */
export type FilterDimension = {
  id: string;
  label: () => string;
  /** The matching CLI --filter key; this is what keeps the two in step with query.rs. */
  cliKey: string;
  options: FilterOption[];
};

/**
 * The selection (dimension id to the values chosen on it). A missing key or an empty array means the
 * dimension does not filter, so choosing every value on an axis and choosing none of them narrow the
 * same way (`AMB-D-655`). No value names more than one state: a set is what the reader composes, and
 * a word standing for a group of states — "closed" for done-and-rejected — is what that replaces.
 */
export type FilterSelection = Record<string, string[]>;

const PRIORITIES: Priority[] = ["high", "medium", "low"];

/**
 * The axes the board filters on. The assignee options me / me-ai are decided by facet kind (in a
 * single local world the human facet is me, the ai facet is my AI). Pass userDims and the project's
 * user-defined dimensions join the filters too: the value set is each dimension's values.
 */
export function filterDimensions(userDims: DimensionDto[] = []): FilterDimension[] {
  const builtin: FilterDimension[] = [
    {
      id: "status",
      label: () => t("filter.dim.status"),
      cliKey: "status:",
      options: STATUS_ALL.map((s) => ({ value: s, label: () => statusLabel(s) })),
    },
    {
      id: "assignee",
      label: () => t("filter.dim.assignee"),
      cliKey: "assignee:",
      options: [
        { value: "none", label: () => t("filter.opt.assignee.none") },
        { value: "me", label: () => t("filter.opt.assignee.me") },
        { value: "me-ai", label: () => t("filter.opt.assignee.meAi") },
      ],
    },
    {
      id: "priority",
      label: () => t("filter.dim.priority"),
      cliKey: "priority:",
      options: PRIORITIES.map((p) => ({ value: p, label: () => priorityLabel(p) })),
    },
  ];
  return [...builtin, ...customDimensions(userDims)];
}

/**
 * The axes the decisions tab filters on: how far the decision has got, then the project's user-defined
 * axes — the same shape the board has, built from the same pieces, because narrowing a list of
 * decisions is the same act as narrowing a list of tasks and the two tabs should not ask for it
 * differently. The caller hands in the axes that classify decisions (`axesFor("decision", …)`,
 * `AMB-D-789`). Core narrows the list, by {@link selectionFilter} for the project's axes and
 * {@link chosenDecisionStates} for the status one.
 *
 * "Superseded" and the unfinished writing both ride on the status axis while keeping labels of their
 * own: one is an edge (`AMB-D-410`) and the other a flag (`AMB-D-918`), so each is offered where a
 * reader looks for it without the status namespace being made to hold something that is not one.
 */
export function decisionFilterDimensions(userDims: DimensionDto[] = []): FilterDimension[] {
  const status: FilterDimension = {
    id: "status",
    label: () => t("filter.dim.status"),
    cliKey: "status:",
    options: DECISION_STATES.map((s) => ({
      value: s,
      label: () => (s === "superseded" ? t("dec.filterSuperseded") : t(`dec.status.${s}`)),
    })),
  };
  return [status, ...customDimensions(userDims)];
}

const DECISION_STATES: DecisionStateDto[] = ["draft", "decided", "rejected", "superseded"];

/**
 * The states chosen on the decisions tab's status axis, as `decision_page` takes them: a decision in any
 * of them passes. They go beside the filter expression because `status:` names one status at a time there.
 */
export function chosenDecisionStates(sel: FilterSelection): DecisionStateDto[] {
  return DECISION_STATES.filter((s) => sel.status?.includes(s));
}

/**
 * The user-defined axes as filter dimensions, for whichever side is asking. An axis with no values
 * filters nothing, so it is left out. The CLI has the same dimension filter (`dim:axis=value` in
 * query.rs), which is what cliKey lines up with.
 *
 * **A closed value is offered like any other** (`AMB-D-829`). Closing retires a value from what a
 * record is newly filed under — which is the picker's business, and the board's — and leaves every
 * record already filed under it exactly where it was. Asking what carried a finished release is the
 * whole reason to close one rather than delete it, so this is the one face that draws no distinction.
 */
function customDimensions(userDims: DimensionDto[]): FilterDimension[] {
  return userDims
    .filter((dim) => dim.values.length > 0)
    .map((dim) => ({
      id: `dim:${dim.id}`,
      label: () => dim.name,
      cliKey: `dim:${dim.id}=`,
      // `FilterSelection` is one Record across all dimensions, so what it holds are strings; an integer key is carried in that form.
      options: dim.values.map((v) => ({ value: String(v.id), label: () => v.name })),
    }));
}

/**
 * The selection written as core's filter expression (query.rs): dimensions are ANDed, and the values within
 * one are ORed. A value that names no option — one left over from a dimension value since deleted — is
 * dropped, so an axis whose whole selection went stale narrows nothing instead of emptying the list. So is
 * every axis in `skip`, which the caller narrows by itself. A `dim:` token carries one value, so an axis
 * holding several is written once per value — the same axis twice ORs, as the comma does on the other keys.
 */
export function selectionFilter(dims: FilterDimension[], sel: FilterSelection, skip: string[] = []): string {
  return dims
    .filter((d) => !skip.includes(d.id))
    .flatMap((d) => {
      const chosen = d.options.filter((o) => sel[d.id]?.includes(o.value)).map((o) => o.value);
      if (chosen.length === 0) return [];
      return d.cliKey.endsWith("=") ? chosen.map((v) => `${d.cliKey}${v}`) : [`${d.cliKey}${chosen.join(",")}`];
    })
    .join(" ");
}

/**
 * Read a number out of the search box: when the query is a reference, take it as an intent to pin that
 * record. The grammar lives in `core/idref.ts` rather than here, so the box and body-text links cannot
 * drift apart. Anything unrecognised returns null.
 *
 * A pin is **added**, never a replacement — the box goes on matching words either way, so a number
 * someone wrote in their notes still reaches them below the record it names (`AMB-D-833`). `side` is the
 * one the box searches, which is what lets a number with no type code be read at all.
 */
export type RefQuery = { num: number; space: "task" | "decision" };
export function parseRefQuery(raw: string, side?: "task" | "decision"): RefQuery | null {
  return parseRef(raw, side);
}

/**
 * Serialise the selection into a stable key for pager/memo recomputation (dimensions narrowing
 * nothing are dropped). The values are sorted as well as the dimensions: the same set chosen in
 * another order is the same question, and a key that said otherwise would reset the pager on a
 * re-click that changed nothing.
 */
export function selectionKey(sel: FilterSelection): string {
  return Object.entries(sel)
    .filter(([, vs]) => vs.length > 0)
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([k, vs]) => `${k}=${[...vs].sort().join(",")}`)
    .join("&");
}
