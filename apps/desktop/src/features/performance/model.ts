// The Performance page's pure rules: scope arguments, page state, stage filter and tile status.
// The UI renders the core's values and states; nothing here measures, ranks or sets a target.
import type { MsgKey } from "../../i18n/en";
import type { Bottleneck, BudgetLevelState, CallTypeId, MetricTile, PerfOverview, PerfOverviewArgs, PerfPeriod, TrendWord } from "../../core/bindings";

export interface Scope {
  period: PerfPeriod;
  /** null is **All calls**. */
  callType: CallTypeId | null;
}
export type ReadStatus = "LOADING" | "READY" | "ERROR";
export type ScopeStatus = "LOADING" | "EMPTY" | "READY" | "FILTER_EMPTY" | "READ_ERROR" | "ROLLUP_FAILED";

/** The exact pair `perf_overview` is asked for. */
// @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-toolbar
export const overviewArgs = (s: Scope): PerfOverviewArgs => ({ period: s.period, call_type: s.callType });
// @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-toolbar

// @cpt-state:cpt-noter-state-ui-performance-scope:p6
/** The displayed state from the held read, the read's status and the selected stage. ROLLUP_RUNNING needs `job_run_now` (F-3). */
export function scopeStatus(overview: PerfOverview | null, read: ReadStatus, stage: string | null, metric: string | null = null): ScopeStatus {
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-rollup-failed
  if (overview?.roll_up_failed) return "ROLLUP_FAILED";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-rollup-failed
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-error
  if (read === "ERROR") return "READ_ERROR";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-error
  if (!overview || read === "LOADING") return "LOADING";
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-empty
  if (overview.calls_measured === 0) return "EMPTY";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-empty
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-filter-empty
  if (visibleBottlenecks(overview.bottlenecks, stage, metric).length === 0 && overview.bottlenecks.length > 0) return "FILTER_EMPTY";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-filter-empty
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-ready
  return "READY";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-ready
}

// @cpt-algo:cpt-noter-algo-ui-performance-filter-bottlenecks:p6
/** The core's ranked rows, narrowed to one stage; ranking and counts stay as returned. A selected metric keeps the rows whose `metrics` hold it. */
export function visibleBottlenecks(rows: Bottleneck[], stage: string | null, metric: string | null = null): Bottleneck[] {
  // @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-stage
  // @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-start
  const byStage = stage === null ? rows : rows.filter((b) => b.stage === stage);
  // @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-start
  // @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-stage
  // @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-metric
  // @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-return
  return metric === null ? byStage : byStage.filter((b) => b.metrics?.includes(metric));
  // @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-return
  // @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-metric
}

/** A repeated stage click clears the stage. */
// @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-clear
export const toggleStage = (current: string | null, picked: string): string | null => (current === picked ? null : picked);
// @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-clear

export const toggleMetric = (current: string | null, picked: string): string | null => toggleStage(current, picked);

// @cpt-algo:cpt-noter-algo-ui-performance-metric-presentation:p6
/** The core's state word, p95, median, trend word (none for Last Call: one call has no trend) and calls still needed; an absent value stays absent, never zero. */
export function tileStatus(tile: MetricTile, period: PerfPeriod | null = null): { word: BudgetLevelState; value: number | null; p50: number | null; trend: TrendWord | null; needed: number } {
  // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-no-data
  const none = tile.state === "not_enough_data";
  // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-return
  return { word: tile.state, value: none ? null : tile.p95, p50: none ? null : (tile.p50 ?? null), trend: none || period === "last_call" ? null : (tile.trend_word ?? null), needed: tile.calls_needed ?? 0 };
  // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-return
  // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-no-data
}

/** A 0..1 rate as a whole percent; `null` while there is nothing to divide by. */
export const rateText = (rate: number | null): string | null => (rate === null ? null : String(Math.round(rate * 100)));

const STAGE_LABEL: Record<string, MsgKey> = {
  confirmed_text: "settings.perf.stage.confirmed_text", signals: "settings.perf.stage.signals", retrieval: "settings.perf.stage.retrieval",
  first_token: "settings.perf.stage.first_token", full_card: "settings.perf.stage.full_card", merge: "settings.perf.stage.merge",
};
/** The Settings name of a stage, or null for a stage this build does not know (the page then shows the core's id). */
export const stageLabelKey = (stage: string): MsgKey | null => STAGE_LABEL[stage] ?? null;

/** The p95 against its budget as a whole percent, capped at the full bar; none without a p95 or a budget. */
export const barFill = (s: { p95_ms: number | null; budget_ms: number }): number | null =>
  s.p95_ms === null || s.budget_ms <= 0 ? null : Math.min(100, Math.round((s.p95_ms / s.budget_ms) * 100));

/** One decimal everywhere; a `%` unit's value is a 0..1 fraction and reads as a percent. */
// @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-values
export const displayNumber = (v: number, unit: string): number => Math.round((unit === "%" ? v * 100 : v) * 10) / 10;
// @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-values

const STAGE_ORDER = ["confirmed_text", "signals", "retrieval", "first_token", "full_card", "merge"];
/** Where a stage runs in the pipeline; a stage this build does not know comes last. */
export const stageRank = (stage: string): number => (STAGE_ORDER.includes(stage) ? STAGE_ORDER.indexOf(stage) : STAGE_ORDER.length);

const TRIGGER_LABEL: Record<string, MsgKey> = { question: "perf.call.trigger.question", topic_change: "perf.call.trigger.topic_change", tick: "perf.call.trigger.tick" };
export const triggerLabelKey = (trigger: string): MsgKey | null => TRIGGER_LABEL[trigger] ?? null;
