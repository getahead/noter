// The roll-up retry: find the metrics roll-up job, start it, follow its run, then reread the overview.
// A job blocked by a live call waits for the call; nothing is queued or retried in the WebView.
import { useSyncExternalStore } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { JobRunRow } from "../../core/bindings";
import { loadOverview } from "./actions";
import type { RollupState } from "./rollup-model";

const initial = (): RollupState => ({ phase: "IDLE", runId: null });
let state = initial();
const listeners = new Set<() => void>();
const set = (next: RollupState) => ((state = next), listeners.forEach((l) => l()));
export const rollupState = () => state;
export const resetRollup = () => set(initial());
export const useRollup = (): RollupState => useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => state, () => state);

// @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-run
/** Run Now: resolve the job whose kind is `metrics_roll_up`, then ask the core to run exactly that job. */
// @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-rollup-start
export async function runRollup(bridge: Bridge): Promise<void> {
  if (state.phase === "STARTING" || state.phase === "FOLLOWING") return;
  set({ phase: "STARTING", runId: null });
  const list = await bridge.act("performance:jobs_list", "jobs_list", () => bridge.core.jobsList({}), { screen: "performance" });
  const job = list.status === "ok" ? list.data.jobs.find((j) => j.kind === "metrics_roll_up") : undefined;
  if (!job) return set({ phase: "FAILED", runId: null });
  const res = await bridge.act("performance:job_run_now", "job_run_now", () => bridge.core.jobRunNow({ job_id: job.id }), { screen: "performance" });
  if (res.status === "ok") return set({ phase: "FOLLOWING", runId: res.data.job_run_id });
  // @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-blocked
  set({ phase: res.error.code === "job_blocked" ? "BLOCKED" : "FAILED", runId: null });
  // @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-blocked
}
// @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-rollup-start
// @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-run

// @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-refresh
/** The run's reported status decides: success rereads the overview (the banner leaves only when the core confirms), failure keeps Run Now. */
export async function followRun(bridge: Bridge, run: JobRunRow | undefined): Promise<void> {
  if (state.phase !== "FOLLOWING" || !run) return;
  // @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-failure
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-rollup-error
  if (run.status === "failed" || run.status === "cancelled") return set({ phase: "FAILED", runId: null });
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-rollup-error
  // @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-failure
  if (run.status !== "succeeded") return;
  // @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-if-success
  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-rollup-done
  set(initial());
  await loadOverview(bridge);
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-rollup-done
  // @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-if-success
}
// @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-refresh
