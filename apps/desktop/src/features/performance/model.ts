// The Performance page's pure rules: scope arguments, page state, stage filter and tile status.
// The UI renders the core's values and states; nothing here measures, ranks or sets a target.
import type { Bottleneck, BudgetLevelState, CallTypeId, MetricTile, PerfOverview, PerfOverviewArgs, PerfPeriod } from "../../core/bindings";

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
export function scopeStatus(overview: PerfOverview | null, read: ReadStatus, stage: string | null): ScopeStatus {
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
  if (visibleBottlenecks(overview.bottlenecks, stage).length === 0 && overview.bottlenecks.length > 0) return "FILTER_EMPTY";
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-filter-empty
  return "READY";
}

// @cpt-algo:cpt-noter-algo-ui-performance-filter-bottlenecks:p6
/** The core's ranked rows, narrowed to one stage; ranking and counts stay as returned. The metric filter needs the metric association (C-9). */
export function visibleBottlenecks(rows: Bottleneck[], stage: string | null): Bottleneck[] {
  // @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-stage
  return stage === null ? rows : rows.filter((b) => b.stage === stage);
  // @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-stage
}

/** A repeated stage click clears the stage. */
// @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-clear
export const toggleStage = (current: string | null, picked: string): string | null => (current === picked ? null : picked);
// @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-clear

// @cpt-algo:cpt-noter-algo-ui-performance-metric-presentation:p6
/** The core's state word and p95; an absent value stays absent, never zero. */
export function tileStatus(tile: MetricTile): { word: BudgetLevelState; value: number | null } {
  // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-no-data
  return { word: tile.state, value: tile.state === "not_enough_data" ? null : tile.p95 };
  // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-no-data
}
