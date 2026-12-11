// Activity (⌘6): Needs attention, Waiting for you and the day log (prototype screen('activity')). A-1 reads and
// renders; deciding a proposal, undoing a batch and Maintenance arrive with A-2 to A-4.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import { useBridge } from "../../app/bridge/context";
import { useWindow } from "../../app/use-window";
import { afterTimer } from "../../app/use-after";
import { useAnnounce } from "../../app/a11y/announce";
import type { ActivityView as View, ChangeRow as Change, GlossaryTerm, JobRunRow, ProposalRow as Proposal, UiPrefs } from "../../core/bindings";
import { t } from "../../i18n/format";
import { useSheet } from "../../ui/dialogs/host";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import { moveFocus } from "../../ui/primitives/roving";
import { ChangeRow } from "../history/ChangeRow";
import { slots as itemSlots } from "../items/slots";
import { groupByDay, sameTarget, undoTarget } from "../history/history";
import { holdUndo, runUndo, undoWorking, useUndo } from "../history/undo";
import "../history/history.css";
import { activityState, failureReason, focusAfter, mergeRows, oldestBefore, openOf, remembered, runningJobs, sectionsOf, settingsTargetFor, WINDOW, type ActivityFilter, type ActivityState } from "./activity";
import { decide, loadActivity, readCurrent, readDecisions, readEarlier, readTerm, saveRule } from "./actions";
import { INITIAL, ruleVariants, shownProposals, step, type Ev, type Op, type RowState } from "./proposal";
import { BatchRow } from "./BatchRow";
import { readKept } from "./batch";
import { ProposalRow } from "./ProposalRow";

const FILTERS: { value: ActivityFilter; label: "history.all" | "activity.proposals" | "history.jobs" | "history.models" | "history.you" }[] = [
  { value: "all", label: "history.all" },
  { value: "proposals", label: "activity.proposals" },
  { value: "jobs", label: "history.jobs" },
  { value: "models", label: "history.models" },
  { value: "you", label: "history.you" },
];

// @cpt-component:cpt-noter-component-screen-activity:p6
// @cpt-dod:cpt-noter-dod-ui-activity-proposals:p6
export function ActivityPage({ filter, setFilter, focusId = null }: { filter: ActivityFilter; setFilter: (f: ActivityFilter) => void; /** A proposal a Today link names: opened and focused once it is in the queue. */ focusId?: string | null }) {
  const bridge = useBridge();
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const strip = useUndo();
  const sheets = useSheet();
  const [data, setData] = useState<{ filter: ActivityFilter; view: View } | null>(null);
  const [failedFor, setFailedFor] = useState<ActivityFilter | null>(null);
  const [late, setLate] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const token = useRef(0);
  const announce = useAnnounce(bridge);
  const [rows, setRows] = useState<Record<string, RowState>>({});
  // decided rows stay visible, with their Undo, after the core's queue dropped them
  const [retained, setRetained] = useState<Record<string, Proposal>>({});
  const [current, setCurrent] = useState<Record<string, string | null>>({});
  const [terms, setTerms] = useState<Record<string, GlossaryTerm | null>>({});
  const [saved, setSaved] = useState<string | null>(null);
  const [kept, setKept] = useState<Change[] | null>(null);
  // earlier days read so far, for this filter; the log draws WINDOW rows and grows by WINDOW per action
  const [more, setMore] = useState<{ filter: ActivityFilter; rows: Change[]; to: number; next: string | null; done: boolean } | null>(null);
  const [moreFailed, setMoreFailed] = useState<ActivityFilter | null>(null);
  const [lim, setLim] = useState<{ filter: ActivityFilter; n: number }>({ filter, n: WINDOW });
  const limit = lim.filter === filter ? lim.n : WINDOW;
  const setLimit = (n: number) => setLim({ filter, n });
  const [decisions, setDecisions] = useState<{ filter: ActivityFilter; rows: Change[] } | null>(null);
  const [focusRow, setFocusRow] = useState<string | null>(null);
  const focused = useRef<string | null>(null);
  const [started, setStarted] = useState<ReadonlySet<string>>(new Set());
  // a failed run stays on its row while its retry runs, though the core no longer lists it as failed
  const [held, setHeld] = useState<Record<string, JobRunRow>>({});
  const runs = useWindow(bridge, (w) => w.jobs);
  const running = runningJobs(runs, started);
  const dispatch = useCallback((id: string, ev: Ev) => setRows((r) => ({ ...r, [id]: step(r[id] ?? INITIAL, ev) })), []);

  const load = useCallback(async () => {
    const mine = ++token.current;
    const res = await loadActivity(bridge, filter, () => mine === token.current);
    if (!res) return;
    if ("view" in res) (setFailedFor(null), setData({ filter, view: res.view }));
    else setFailedFor(filter);
  }, [bridge, filter]);
  const reload = useRef(load);
  reload.current = load;
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read
  // Proposals reads the decisions the core marks, again whenever the page rereads
  useEffect(() => {
    if (filter === "proposals") void readDecisions(bridge).then((rows) => rows && setDecisions({ filter, rows }));
  }, [bridge, filter, data]);
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-open
  // a Today link opens and focuses its proposal once the queue holds it, once
  useEffect(() => {
    if (!focusId || focused.current === focusId || !data?.view.proposals.some((p) => p.id === focusId)) return;
    focused.current = focusId;
    dispatch(focusId, { t: "toggle" });
    setFocusRow(focusId);
  }, [focusId, data, dispatch]);
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-open
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-finish
  // a terminal run event rereads Activity: a failure goes only when the core says it is resolved
  const terminal = Object.values(runs).filter((r) => r.status === "succeeded" || r.status === "failed" || r.status === "cancelled").length;
  useEffect(() => void (terminal && reload.current()), [terminal]);
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-finish
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-open
  useEffect(() => void load(), [load]);
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-open
  useEffect(() => () => void (reload.current = () => Promise.resolve()), []);

  // the core returned an undone decision to its queue: the row waits again
  useEffect(() => {
    for (const p of data?.view.proposals ?? []) dispatch(p.id, { t: "undone" });
  }, [data, dispatch]);

  const loaded = data?.filter === filter;
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-if-log-error
  const failed = failedFor === filter;
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-if-log-error
  useEffect(() => afterTimer(300, !loaded && !failed, setLate), [loaded, failed]);
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-sections
  const base = loaded ? sectionsOf(data.view, filter, decisions?.filter === filter ? decisions.rows : []) : { failures: [], proposals: [], changes: [] };
  const withProposals = filter === "all" || filter === "proposals" ? { ...base, proposals: shownProposals(base.proposals, rows, retained) } : base;
  const log = more?.filter === filter ? mergeRows(withProposals.changes, more.rows) : withProposals.changes;
  const hasMore = filter !== "proposals" && (limit < log.length || !(more?.filter === filter && more.done));
  const windowed = { ...withProposals, changes: [...log].sort((a, b) => b.at - a.at).slice(0, limit) };
  const retry = Object.values(held).filter((r) => running.has(r.job_id) && !withProposals.failures.some((f) => f.job_id === r.job_id));
  const sections = filter === "all" || filter === "jobs" ? { ...windowed, failures: [...withProposals.failures, ...retry] } : windowed;
  const state = activityState({ loaded, failed, sections, filtered: filter !== "all" });
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-sections

  const reverse = (row: Change, mode: "undo" | "redo") => {
    // @cpt-begin:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-select
    if (undoWorking()) return;
    const target = undoTarget(row);
    // @cpt-end:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-select
    // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-if-kept
    const onPartial = (skipped: string[]) => target.type === "batch" && void readKept(bridge, target.batch_id, skipped).then((edits) => setKept(edits ?? []));
    // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-if-kept
    // @cpt-begin:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-redo
    // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-redo-action
    // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-result
    holdUndo({ target, message: row.summary, mode, refresh: () => reload.current(), onPartial });
    // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-result
    // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-redo-action
    // @cpt-end:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-redo
    // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-undo
    void runUndo(bridge);
    // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-undo
  };
  // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-inspector
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-window
  const showMore = async () => {
    if (limit < log.length) return setLimit(limit + WINDOW);
    const to = more?.filter === filter ? more.to : (oldestBefore(log) ?? Date.now());
    const page = await readEarlier(bridge, filter, to, more?.filter === filter ? (more.next ?? undefined) : undefined);
    setMoreFailed(page ? null : filter);
    if (!page) return;
    setMore({ filter, rows: mergeRows(more?.filter === filter ? more.rows : [], page.rows), to, next: page.next, done: page.next === null });
    setLimit(limit + WINDOW);
  };
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-window
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
  // Back returns to the filter and scroll left: the scroll is saved on leaving and put back once the page has its rows
  const restored = useRef(false);
  useEffect(() => {
    const el = globalThis.document?.querySelector('[data-component="cpt-noter-component-screen-activity"]')?.closest(".np-content");
    if (el && loaded && !restored.current) (restored.current = true, (el.scrollTop = remembered.scroll));
    return () => void (el && restored.current && (remembered.scroll = el.scrollTop));
  }, [loaded]);
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-run
  const retryJob = async (run: JobRunRow) => {
    setHeld((x) => ({ ...x, [run.job_id]: run }));
    setStarted((x) => new Set(x).add(run.job_id));
    await bridge.act("jobs:run", "job_run_now", () => bridge.core.jobRunNow({ job_id: run.job_id }));
    setStarted((x) => new Set([...x].filter((id) => id !== run.job_id)));
    void load();
  };
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-run
  // @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-enter
  const openSettings = (run: JobRunRow) => void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: settingsTargetFor(run) }));
  // @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-enter
  const openRow = (row: Change) => {
    const to = openOf(row);
    // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-if-item
    if (to === "inspector") itemSlots.inspect?.(bridge, row.entity.id);
    // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-if-item
    else if (to) void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: to }));
  };
  // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-inspector
  // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-if-decision
  const run = async (row: Proposal, op: Op, retry = false) => {
    dispatch(row.id, retry ? { t: "retry" } : { t: "apply", op });
    const r = op === "rule" ? await saveRule(bridge, row) : await decide(bridge, row, op);
    if (r.kind === "ok") {
      // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-if-success
      // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-return
      dispatch(row.id, { t: "done", outcome: r.outcome });
      // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-return
      // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-if-success
      if (op !== "dismiss") {
        // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-outcome
        // the shared strip offers Undo for 10 s and ⌘Z acts on it: the decision's batch, else its own change
        const batch = r.outcome?.batch_id;
        // the core logs a decision as its own row (`proposal_decisions`): undoing that row reverses the decision
        const decided = (await readDecisions(bridge))?.find((c) => c.entity.id === row.target.id);
        holdUndo({ target: decided ? { type: "change", change_id: decided.id } : batch ? { type: "batch", batch_id: batch } : { type: "change", change_id: row.id }, message: t(op === "reject" ? "activity.decided_rejected" : "activity.decided_accepted", { title: row.title }), mode: "undo", refresh: () => reload.current() });
        // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-outcome
        setRetained((x) => ({ ...x, [row.id]: row }));
        void announce({ kind: "confirmation", text: op === "reject" ? t("activity.announce_rejected") : t("activity.announce_accepted", { count: r.outcome?.applied ?? row.count }), key: row.id });
      }
      // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-rule-feedback
      if (op === "rule") setSaved(row.term);
      // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-rule-feedback
      void load();
    // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-if-conflict
    } else if (r.kind === "stale") {
    // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-if-conflict
      dispatch(row.id, { t: "stale" });
      setCurrent((x) => ({ ...x, [row.id]: null }));
      void readCurrent(bridge, row).then((text) => setCurrent((x) => ({ ...x, [row.id]: text })));
    // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-else-failure
    } else dispatch(row.id, { t: "fail" });
    // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-else-failure
  };
  // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-if-decision
  // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-rule-preview
  const openRule = (row: Proposal) => {
    dispatch(row.id, { t: "rule" });
    if (row.term) void readTerm(bridge, row.term).then((term) => setTerms((x) => ({ ...x, [row.id]: term })));
  };
  // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-rule-preview
  // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-undo
  const undoDecision = (row: Proposal) => {
    if (undoWorking()) return;
    const batch = rows[row.id]?.batch_id;
    holdUndo({ target: batch ? { type: "batch", batch_id: batch } : { type: "change", change_id: row.id }, message: row.title, mode: "undo", refresh: () => reload.current() });
    void runUndo(bridge);
  };
  // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-undo
  // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-log-outcome
  // after an outcome expires the log shows its decision once, as Accepted: … or Rejected: …
  const leadOf = (row: Change) => {
    const logged = row.batch_id ? Object.values(rows).find((r) => r.phase === "LOGGED" && r.batch_id === row.batch_id) : undefined;
    return logged ? t(logged.op === "reject" ? "activity.rejected" : "activity.accepted") : undefined;
  };
  // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-log-outcome
  const renderProposal = (row: Proposal, tabIndex: number): ReactNode => {
    const state = rows[row.id] ?? INITIAL;
    return (
      <ProposalRow
        key={row.id}
        bridge={bridge}
        row={row}
        state={state}
        prefs={prefs}
        current={current[row.id] ?? null}
        variants={ruleVariants(terms[row.id] ?? undefined)}
        tabIndex={tabIndex}
        focus={focusRow === row.id}
        onToggle={() => dispatch(row.id, { t: "toggle" })}
        onDecide={(op) => void run(row, op)}
        // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-if-rule
        onRule={() => openRule(row)}
        // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-if-rule
        onSaveRule={() => void run(row, "rule")}
        // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-dismiss
        onDismiss={() => void run(row, "dismiss")}
        // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-dismiss
        // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-failure
        onRetry={() => void run(row, state.op ?? "accept", true)}
        // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-failure
        // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-if-undo
        onUndo={() => undoDecision(row)}
        // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-if-undo
        onLog={(hadFocus) => {
          // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-log-outcome
          dispatch(row.id, { t: "log" });
          // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-focus
          if (hadFocus) setFocusRow(focusAfter(sections.proposals.map((r) => r.id), row.id));
          // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-focus
          void load();
          // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-log-outcome
        }}
      />
    );
  };
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-export
  const exportLog = () => sheets.open("export-log", { bridge, onExported: setExported });
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-export
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-return
  if (!prefs) return null;
  return (
    <ActivityView
      state={state}
      late={late}
      sections={sections}
      prefs={prefs}
      filter={filter}
      exported={exported}
      saved={saved}
      lead={leadOf}
      waiting={base.proposals.length}
      today={loaded ? data.view.day : undefined}
      kept={kept}
      onCloseKept={() => setKept(null)}
      onOpen={openRow}
      running={running}
      hasMore={hasMore}
      moreFailed={moreFailed === filter}
      onMore={() => void showMore()}
      onRetryJob={(r) => void retryJob(r)}
      onOpenSettings={openSettings}
      bridge={bridge}
      renderProposal={renderProposal}
      busyTarget={strip?.phase === "WORKING" ? strip.target : null}
      // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-filter
      onFilter={(f) => setFilter(f as ActivityFilter)}
      // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-filter
      onExport={exportLog}
      // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-log-retry
      onRetry={() => void load()}
      // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-log-retry
      onReverse={reverse}
    />
  );
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-return
}

export interface ActivityViewProps {
  state: ActivityState;
  late: boolean;
  sections: ReturnType<typeof sectionsOf>;
  prefs: UiPrefs;
  filter: ActivityFilter;
  exported: string | null;
  /** The term whose glossary rule was just saved. */
  saved?: string | null;
  /** "Accepted" or "Rejected" for a log row the user just decided here. */
  lead?: (row: Change) => string | undefined;
  /** The core's own today (`activity_get`): the day group it labels Today. */
  today?: string;
  /** Proposals still waiting, for the header: a decided row kept for its Undo is not one. */
  waiting?: number;
  /** The user's later edits a partial undo kept, while the panel is open. */
  kept?: Change[] | null;
  onCloseKept?: () => void;
  /** Open on a row whose record has a page: an item, a call or a person. */
  onOpen?: (row: Change) => void;
  /** Jobs with a run in progress: their failed row shows it instead of Try Again. */
  running?: ReadonlySet<string>;
  /** More of the log can be shown: rows already read, or earlier days the core still has. */
  hasMore?: boolean;
  moreFailed?: boolean;
  onMore?: () => void;
  onRetryJob?: (run: JobRunRow) => void;
  onOpenSettings?: (run: JobRunRow) => void;
  bridge?: Bridge;
  renderProposal: (row: Proposal, tabIndex: number) => ReactNode;
  busyTarget: Parameters<typeof sameTarget>[0] | null;
  onFilter: (f: string) => void;
  onExport: () => void;
  onRetry: () => void;
  onReverse: (row: Change, mode: "undo" | "redo") => void;
  now?: number;
}

/** The page's markup for a read state; data and commands stay with `ActivityPage`. */
export function ActivityView(p: ActivityViewProps) {
  const { state, sections, prefs } = p;
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-days
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-day
  const groups = groupByDay(sections.changes, p.now ?? Date.now(), prefs, p.today);
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-day
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-days
  const filterName = t(FILTERS.find((f) => f.value === p.filter)!.label).toLowerCase();
  return (
    <section data-component="cpt-noter-component-screen-activity" data-state={state.toLowerCase()} className="pc-hist ac-page" aria-label={t("activity.title")}>
      <div className="pc-hist__filters">
        <SegmentedControl variant="option" label={t("activity.filter")} items={FILTERS.map((f) => ({ value: f.value, label: t(f.label) }))} value={p.filter} onAction={p.onFilter} />
        {p.exported && <span className="np-dim pc-hist__count" role="status">{t("history.exported", { path: p.exported })}</span>}
        <span className="np-tb__spacer" />
        <PushButton label={t("history.export")} size="small" onAction={p.onExport} />
      </div>
      {p.kept && (
        <section className="pc-hist__group" data-region="AC-R5" aria-label={t("activity.kept_title", { count: p.kept.length })}>
          <h3 className="pc-hist__day">{t("activity.kept_title", { count: p.kept.length })}</h3>
          <ul className="pc-hist__list">
            {p.kept.map((r) => (
              <li key={r.id} className="pc-chg"><span /><div className="pc-chg__main"><span className="pc-chg__what">{r.entity.label}</span><span className="pc-chg__meta">{r.after}</span></div></li>
            ))}
          </ul>
          <PushButton label={t("activity.close")} size="small" onAction={p.onCloseKept ?? (() => {})} />
        </section>
      )}
      {p.saved && <div role="status" className="np-dim">{t("activity.rule_saved", { term: p.saved })}</div>}
      {state === "ERROR" && <InlineBanner banner={{ id: "activity-error", severity: "error", text: t("activity.log_error"), actions: [{ label: t("action.try_again"), onAction: p.onRetry }] }} />}
      {state === "LOADING" && p.late && (
        <div className="pc-skel" role="status" aria-label={t("activity.loading")}>
          {[0, 1, 2].map((i) => <div key={i} className="pc-skel__line" style={{ width: "90%" }} />)}
        </div>
      )}
      {state === "EMPTY" && (p.filter === "all" || p.filter === "proposals") && (
        <div className="pc-hist__group" data-region="AC-R4">
          <h3 className="pc-hist__day">{t("activity.waiting", { count: 0 })}</h3>
          <div className="np-dim">{t("activity.nothing_waiting")}</div>
        </div>
      )}
      {state === "EMPTY" && <EmptyState variant="first-use" icon="inbox" title={t("activity.empty_log")} body={t("activity.empty_log_body")} />}
      {state === "FILTERED_EMPTY" && <EmptyState variant="filtered" title={p.filter === "models" ? t("activity.nothing_waiting_models") : t("activity.filter_empty", { filter: filterName })} />}
      {state === "READY" && (
        <div onKeyDown={(e) => moveFocus(e, ".pc-chg, .ac-prop", false)}>
          {sections.failures.length > 0 && (
            <div className="pc-hist__group" data-region="AC-R2">
              <h3 className="pc-hist__day">{t("activity.attention", { count: sections.failures.length })}</h3>
              <ul className="pc-hist__list">
                {sections.failures.map((r, i) => {
                  const going = p.running?.has(r.job_id);
                  return (
                    <li key={r.id} className="pc-chg ac-prop" tabIndex={i === 0 ? 0 : -1} data-state={going ? "running" : "failed"}>
                      <span />
                      <div className="pc-chg__main">
                        <span className="pc-chg__what">{t("activity.job_failed", { name: r.name, reason: t(failureReason(r.error)) })}</span>
                        {going && <span className="np-dim" role="status">{t("activity.job_running")}</span>}
                      </div>
                      <div className="pc-chg__actions">
                        {!going && p.onRetryJob && <PushButton label={t("action.try_again")} size="small" onAction={() => p.onRetryJob!(r)} />}
                        {p.onOpenSettings && <PushButton label={t("activity.open_settings")} size="small" variant="quiet" onAction={() => p.onOpenSettings!(r)} />}
                      </div>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
          {(p.filter === "all" || p.filter === "proposals") && (
            <div className="pc-hist__group" data-region="AC-R3">
              <h3 className="pc-hist__day">{t("activity.waiting", { count: p.waiting ?? sections.proposals.length })}{sections.proposals.length > 0 && <span className="np-dim ac-legend"> · {t("activity.legend")}</span>}</h3>
              {sections.proposals.length === 0 ? (
                <div className="np-dim">{t("activity.nothing_waiting")}</div>
              ) : (
                <ul className="pc-hist__list">{sections.proposals.map((r, i) => p.renderProposal(r, i === 0 && !sections.failures.length ? 0 : -1))}</ul>
              )}
            </div>
          )}
          {groups.map((g, gi) => (
            <div key={g.day} className="pc-hist__group" data-region="AC-R4">
              <h3 className="pc-hist__day">{g.day}</h3>
              <ul className="pc-hist__list">
                {g.rows.map((r, i) => {
                  const stop = gi === 0 && i === 0 && !sections.failures.length && !sections.proposals.length ? 0 : -1;
                  const busy = p.busyTarget !== null && sameTarget(p.busyTarget, undoTarget(r));
                  // a closure says why it closed, in the core's words
                  const note = [r.entity.kind === "item" && r.field === "status" && r.reason ? t("activity.closed_reason", { reason: r.reason }) : "", r.status === "undone" ? t("activity.undone_by_you") : ""].filter(Boolean).join(" · ") || undefined;
                  const open = openOf(r) !== null && p.onOpen ? <PushButton label={t("activity.open")} size="small" variant="quiet" onAction={() => p.onOpen!(r)} /> : undefined;
                  return r.batch_size > 1 && r.batch_id && p.bridge ? (
                    <BatchRow key={r.id} bridge={p.bridge} row={r} prefs={prefs} busy={busy} tabIndex={stop} note={note} lead={p.lead?.(r)} onReverse={p.onReverse} actionsExtra={open} />
                  ) : (
                    <ChangeRow key={r.id} row={r} prefs={prefs} tabIndex={stop} busy={busy} note={note} lead={p.lead?.(r)} diff={false} actionsExtra={open} onReverse={p.onReverse} />
                  );
                })}
              </ul>
            </div>
          ))}
          {p.moreFailed && <InlineBanner banner={{ id: "more-error", severity: "error", text: t("activity.log_error"), actions: [{ label: t("action.try_again"), onAction: p.onMore ?? (() => {}) }] }} />}
          {p.hasMore && p.onMore && <PushButton label={t("activity.show_more")} size="small" onAction={p.onMore} />}
        </div>
      )}
    </section>
  );
}
