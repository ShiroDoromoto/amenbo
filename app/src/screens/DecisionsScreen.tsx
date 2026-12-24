import { useState } from "react";
import { getSnapshot, type Decision, type DecisionStatus } from "../core/snapshot";
import { addDecision } from "../core/mutations";
import { dataAdapter } from "../mock/adapter";
import { useDecisionSearchIds, useHeldDecisionPage } from "../core/reads";
import { axesFor } from "../core/appliesTo";
import { isTimeAxis } from "../core/timeAxis";
import { decisionStatusChip } from "../core/decisionStatus";
import { Pager, usePageOffset, usePageWindow } from "../components/Pager";
import { errText, formatDay, t, tf } from "../core/i18n";
import { decisionRef } from "../core/idref";
import {
  chosenDecisionStates, decisionFilterDimensions, parseRefQuery, selectionFilter, selectionKey,
  type FilterSelection,
} from "../core/filters";
import { asTyped } from "../core/keys";
import type { DecisionOrderDto } from "../bindings/bindings";
import { ErrorNote } from "../components/ErrorNote";
import { Icon } from "../components/Icon";

// The list of decision records. A decision is a first-class entity that keeps "why we went with X"
// (edited in place to refine, superseded to overturn), and it lives on a plane of its own, apart from
// tasks (which have a mailbox). The list is scoped to one project and embeds in the board as its decisions tab.
type DecisionSort = Exclude<DecisionOrderDto, "createdDesc">;
const SORTS: DecisionSort[] = ["numberDesc", "numberAsc", "decidedDesc", "decidedAsc"];

/**
 * The decision records of a single project, a page at a time. The filters, the sort and the page all go to
 * core, which answers with the decisions on the page and how many match, so the rest are never read.
 * "Superseded" is not a status and no badge says it — a decision holds its status and the edges its author
 * drew, and nothing else (`AMB-D-410`). It is a filter choice, and what it selects on is the edge itself:
 * rows another decision points at with `supersedes`.
 *
 * **Narrowing is the board's, not a second invention.** Status and the project's classification axes are
 * one filter panel of the same shape the board has, built from the same `core/filters` pieces: a row per
 * axis, values that pile up rather than replace, and a count on the toggle so a filter left in force out
 * of sight cannot pass for decisions that are simply gone. Only the axes that classify decisions are
 * offered (`AMB-D-789`).
 *
 * **The search is core's, not the client's.** It reaches title, body and any live comment body — the third
 * of those not being on the page payload at all. The typed text goes to `decision_search`, the same match
 * the CLI's `search` runs, and comes back as the ids to narrow the page by. A decision ref (`AMB-D-n`, `D-n`
 * or a bare number) also pins that decision ahead of what the words found (`AMB-D-833`).
 */
export function DecisionsScreen({ projectId, selectedDecisionId, onSelectDecision }: {
  projectId: number;
  selectedDecisionId?: number | null;
  onSelectDecision?: (id: number) => void;
}) {
  const [sel, setSel] = useState<FilterSelection>({});
  // Whether the filters are open. Closed is where the tab starts, for the reason the board's are
  // (`AMB-D-654`): the values of every axis do not fit on a line, and a reader narrowing nothing
  // should be given that room for the decisions themselves.
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [sort, setSort] = useState<DecisionSort>("numberDesc");
  const [search, setSearch] = useState("");
  const [composing, setComposing] = useState(false);

  // The decisions tab is the decision side, so an axis narrowed to tasks is not one of its axes at all
  // (`AMB-D-789`).
  const projectDims = axesFor("decision", dataAdapter.getProject(projectId)?.dimensions ?? []);
  const dims = decisionFilterDimensions(projectDims);
  // How many axes are actually narrowing, counted over the axes that exist: a selection left behind by a
  // deleted dimension narrows nothing and must not be counted as if it did.
  const narrowedAxes = dims.filter((d) => (sel[d.id]?.length ?? 0) > 0).length;
  const q = search.trim();
  // This box searches decisions, so a number with no type code on it is a decision ref (`AMB-D-833`) —
  // the side the board reads the other way.
  const ref = parseRefQuery(search, "decision");
  // The words are asked for whether or not the query is also a ref: the pin sits on top of what they
  // match, it does not stand in for it. `null` back from the hook is "nothing was asked", which is not the
  // same as "nothing matched".
  const { hits, error: searchError } = useDecisionSearchIds(projectId, q);
  // The pinned decision is let in whatever the words did, and comes ahead of them; the chosen sort orders
  // everything below it.
  const pin = ref?.space === "decision" ? ref.num : null;
  // Change the project, the filter, the search or the sort and the list returns to its first page.
  const at = usePageOffset(`${projectId}|${selectionKey(sel)}|${sort}|${q}`);
  const read = useHeldDecisionPage({
    projectId,
    filter: selectionFilter(dims, sel, ["status"]),
    states: chosenDecisionStates(sel),
    order: sort,
    limit: at.pageSize,
    offset: at.offset,
    ids: hits && [...hits],
    pin,
  });
  const pager = usePageWindow(at, read.totalMatched);
  // One value on one axis, turned on or off. Selecting is what composes the question (`AMB-D-655`), so
  // nothing here is exclusive: the values pile up within the axis, and an axis left empty narrows nothing.
  const toggleValue = (id: string, value: string) => setSel((prev) => {
    const chosen = prev[id] ?? [];
    return { ...prev, [id]: chosen.includes(value) ? chosen.filter((v) => v !== value) : [...chosen, value] };
  });

  return (
    <>
      <div className="filterbar">
        <span className="meta"><Icon name="gavel" /> {t("dec.title")}</span>
        <input
          {...asTyped}
          className="board__search"
          type="search"
          placeholder={t("dec.searchPh")}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          style={{ width: 180 }}
        />
        {/* A search that could not run narrows nothing, and narrowing nothing looks exactly like a word
            that matched everything. Say which it was, next to the box that asked. */}
        {searchError != null && (
          <ErrorNote tone="quiet">
            {t("dec.searchFailed")} — {errText(searchError)}
          </ErrorNote>
        )}
        {/* The one control the filters have while they are closed, so it says how many axes are
            narrowing: a filter still in force with its values out of sight looks like decisions that
            are simply gone. */}
        <button
          className={`filtertoggle ${filtersOpen ? "filtertoggle--active" : ""}`}
          aria-expanded={filtersOpen}
          onClick={() => setFiltersOpen((open) => !open)}
        >
          <Icon name="search" /> {t("board.filters")}
          {narrowedAxes > 0 && <span className="filtertoggle__count">{narrowedAxes}</span>}
        </button>
        <label className="ctllabel">
          {t("dec.sort")}{" "}
          <select value={sort} onChange={(e) => setSort(e.target.value as DecisionSort)}>
            {SORTS.map((s) => (
              <option key={s} value={s}>{t(`dec.sort.${s}`)}</option>
            ))}
          </select>
        </label>
        <span className="topbar__spacer" style={{ flex: 1 }} />
        <button className="btn" onClick={() => setComposing((v) => !v)}><Icon name="plus" /> {t("dec.new")}</button>
      </div>

      {/* The filters themselves, opened in place under the bar the toggle sits in. One line per axis,
          because a row of values does not fold onto the same line as the next axis's (`AMB-D-654`) —
          and closed, none of it takes room from the decisions. */}
      {filtersOpen && (
        <div className="filterpanel">
          {dims.map((d) => (
            <div key={d.id} className="filterpanel__axis">
              <span className="faint filterpanel__label">{d.label()}</span>
              <div className="filterpanel__values">
                {/* Each value is a switch: what a reader composes here is the set to narrow to (`AMB-D-655`). */}
                {d.options.map((o) => {
                  const on = sel[d.id]?.includes(o.value) ?? false;
                  return (
                    <button
                      key={o.value}
                      className={`filterchip ${on ? "filterchip--on" : ""}`}
                      aria-pressed={on}
                      onClick={() => toggleValue(d.id, o.value)}
                    >
                      {o.label()}
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      )}

      <div style={{ padding: 12, overflowY: "auto" }}>
        {composing && <DecisionCompose projectId={projectId} onDone={() => setComposing(false)} />}
        {read.totalMatched === 0 && !composing && (
          <div style={{ color: "var(--c-text-muted)", padding: 16 }}>{t("dec.empty")}</div>
        )}
        {read.decisions.map((d) => (
          <DecisionCard
            key={d.id}
            d={d}
            selected={d.id === selectedDecisionId}
            onSelect={onSelectDecision}
          />
        ))}
        <Pager {...pager} />
      </div>
    </>
  );
}

function statusWord(s: DecisionStatus, draft: boolean): string {
  return draft ? t("dec.status.draft") : t(`dec.status.${s}`);
}

// Format the decision date (decidedAt, else createdAt) as a calendar date, in the locale dates are
// written in (`dateLocale`). An invalid value formats as empty.
function decidedLabel(d: Decision): string {
  return formatDay(new Date(d.decidedAt ?? d.createdAt));
}

// The list is a compact overview: a row carries the ref, the title, the status and the decision date,
// and nothing else. The body, the supersession chain, the related tasks and accept/reject are the
// detail pane's business (DecisionDetailPane).
function DecisionCard({ d, selected, onSelect }: {
  d: Decision;
  selected?: boolean;
  onSelect?: (id: number) => void;
}) {
  const date = decidedLabel(d);
  return (
    <div
      onClick={onSelect ? () => onSelect(d.id) : undefined}
      data-pane-select
      style={{
        display: "flex", alignItems: "baseline", gap: 8,
        border: `1px solid ${selected ? "var(--c-accent)" : "var(--c-rule)"}`,
        background: selected ? "var(--c-accent-weak)" : undefined,
        borderRadius: 8, padding: "6px 10px", marginBottom: 6,
        cursor: onSelect ? "pointer" : undefined,
      }}
    >
      {d.ref && <span style={{ color: "var(--c-text-muted)", fontVariantNumeric: "tabular-nums" }}>{d.ref}</span>}
      <span style={{ fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{d.title}</span>
      <span className={`chip chip--status ${decisionStatusChip(d.status, d.draft)}`}>{statusWord(d.status, d.draft)}</span>
      {/* The edge, said in the row: which decision overturned this one. It sits beside the status rather
          than instead of it — a rejected decision that was later superseded is both, and a badge that
          picked one of the two would be hiding the other. */}
      {d.supersededBy.length > 0 && (
        <span className="meta" style={{ whiteSpace: "nowrap" }}>
          {tf("dec.supersededByRef", { by: d.supersededBy.map((r) => r.ref ?? decisionRef(r.id)).join(", ") })}
        </span>
      )}
      <span style={{ flex: 1 }} />
      {date && <span style={{ color: "var(--c-text-muted)", whiteSpace: "nowrap" }}>{date}</span>}
    </div>
  );
}

// Recording a decision, and the axes the form offers on the way. A required axis is read where the
// writing ends (`AMB-D-790`), and nothing is demanded at the record (`AMB-D-925`) — so the selects are
// here to save the writer a second trip through the detail pane, not to hold the record back. Leave one
// blank and the decision is filed all the same; `decision finish-writing` is where it is asked for.
//
// Only the **required** axes draw a select, and not the time axis among them: the store puts the era
// containing today on a decision as it is recorded (`AMB-D-147`), so asking first would cost a choice
// every time and land on the same value. The rest are the detail pane's, where they can be filled in
// at leisure; putting every axis here would turn recording a decision into a form to work through.
export function DecisionCompose({ projectId, onDone }: { projectId: number; onDone: () => void }) {
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [values, setValues] = useState<Record<number, number>>({});

  // The decision side alone (`AMB-D-789`): an axis narrowed to tasks demands nothing of a decision, so
  // a select for one would ask for a value no decision can carry. The time axis comes off for a
  // different reason — the create fills it, so the answer is already there before anyone could be
  // asked. A project with no era over today fills nothing and asks nothing.
  const project = getSnapshot().projects.find((p) => p.id === projectId);
  const demanded = axesFor("decision", project?.dimensions ?? [])
    .filter((d) => d.required && !isTimeAxis(d));

  async function submit() {
    if (!title.trim()) return;
    setBusy(true);
    try {
      // What was answered rides with the create, in the transaction the CLI's `--dim` writes in; what
      // was left blank simply does not go, and the decision is recorded without it.
      const answered = demanded
        .map((d) => values[d.id])
        .filter((id): id is number => id !== undefined);
      await addDecision(projectId, title.trim(), body, answered);
      onDone();
    } finally {
      setBusy(false);
    }
  }

  return (
    <div style={{ border: "1px solid var(--c-rule)", borderRadius: 8, padding: 12, marginBottom: 12 }}>
      <input
        {...asTyped}
        style={{ width: "100%", marginBottom: 8 }}
        aria-label={t("dec.newTitlePh")}
        placeholder={t("dec.newTitlePh")}
        value={title}
        onChange={(e) => setTitle(e.target.value)}
      />
      <textarea
        {...asTyped}
        style={{ width: "100%", minHeight: 80, marginBottom: 8 }}
        aria-label={t("dec.newBodyPh")}
        placeholder={t("dec.newBodyPh")}
        value={body}
        onChange={(e) => setBody(e.target.value)}
      />
      {demanded.map((dim) => (
        <div key={dim.id} style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 8 }}>
          <span className="detail__flabel" style={{ whiteSpace: "nowrap" }}>{dim.name}</span>
          <select
            className="inlineselect"
            value={values[dim.id] ?? ""}
            onChange={(e) => {
              const valueId = Number(e.target.value);
              setValues((m) => {
                const n = { ...m };
                if (valueId) n[dim.id] = valueId;
                else delete n[dim.id];
                return n;
              });
            }}
          >
            <option value="">{t("detail.none")}</option>
            {/* Nothing here is carried yet — this is the create — so a closed value is simply left out
                (`AMB-D-829`): it is exactly what a record may not be newly filed under, and core would
                refuse the create it rode in on. */}
            {dim.values.filter((v) => !v.closed).map((v) => (
              <option key={v.id} value={v.id}>{v.name}</option>
            ))}
          </select>
        </div>
      ))}
      <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
        <button
          className="btn btn--primary"
          disabled={busy || !title.trim()}
          onClick={() => void submit()}
        >
          {t("dec.add")}
        </button>
        <button className="btn" onClick={onDone}>{t("dec.cancel")}</button>
      </div>
    </div>
  );
}
