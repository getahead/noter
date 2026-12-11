// The Performance page's window-lifetime store and its one core read. Late answers for an older scope are ignored.
import { useSyncExternalStore } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { CallTypeInfo, PerfOverview } from "../../core/bindings";
import { overviewArgs, toggleMetric, toggleStage, type ReadStatus, type Scope } from "./model";

export interface PerformanceState extends Scope {
  read: ReadStatus;
  overview: PerfOverview | null;
  types: CallTypeInfo[];
  stage: string | null;
  metric: string | null;
}

const initial = (): PerformanceState => ({ period: "days7", callType: null, read: "LOADING", overview: null, types: [], stage: null, metric: null });
let state = initial();
let seq = 0;
const listeners = new Set<() => void>();
const set = (patch: Partial<PerformanceState>) => ((state = { ...state, ...patch }), listeners.forEach((l) => l()));
export const performanceState = () => state;
export const resetPerformance = () => ((state = initial()), (seq = 0), listeners.forEach((l) => l()));
export const usePerformance = (): PerformanceState => useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => state, () => state);

// @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-read
/** Read the selected scope; never retries by itself, and an answer for a scope that is no longer selected is dropped. */
export async function loadOverview(bridge: Bridge): Promise<void> {
  const mine = ++seq;
  set({ read: "LOADING" });
  const [res, types] = await Promise.all([
    bridge.act("performance:perf_overview", "perf_overview", () => bridge.core.perfOverview(overviewArgs(state)), { screen: "performance" }),
    bridge.act("performance:call_types_list", "call_types_list", () => bridge.core.callTypesList({}), { screen: "performance" }),
  ]);
  if (mine !== seq) return;
  if (res.status !== "ok") return set({ read: "ERROR" });
  set({ read: "READY", overview: res.data, types: types.status === "ok" ? types.data.call_types : state.types });
}
// @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-read

// @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-scope
/** A new period or call type clears the stage selection and rereads that exact pair. */
// @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-scope
export function chooseScope(bridge: Bridge, scope: Partial<Scope>): Promise<void> {
  set({ ...scope, stage: null, metric: null });
  return loadOverview(bridge);
}
// @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-scope
// @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-scope

export const pickStage = (stage: string) => set({ stage: toggleStage(state.stage, stage) });
export const pickMetric = (metric: string) => set({ metric: toggleMetric(state.metric, metric), stage: null });
// @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-clear
export const clearStage = () => set({ stage: null, metric: null });
// @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-clear
