// The roll-up failure banner's pure rules: what it says follows the core's flag and the run the core reports.
// The banner leaves only when the overview is reread and the core no longer says the roll-up failed.
import type { JobRunRow } from "../../core/bindings";

export type RollupPhase = "IDLE" | "STARTING" | "FOLLOWING" | "BLOCKED" | "FAILED";
export interface RollupState { phase: RollupPhase; runId: string | null }
export type RollupKind = "failed" | "running" | "blocked" | "run_failed";
export interface RollupView { kind: RollupKind; busy: boolean; percent: number | null }

/** The run's progress as a whole percent; none while the core has not reported one. */
export const percentOf = (run: JobRunRow | undefined): number | null => (run?.progress == null ? null : Math.round(run.progress * 100));

// @cpt-begin:cpt-noter-flow-ui-performance-rollup:p6:inst-banner
export function rollupView(failed: boolean, st: RollupState, run: JobRunRow | undefined): RollupView | null {
  if (!failed) return null;
  if (st.phase === "STARTING") return { kind: "running", busy: true, percent: null };
  if (st.phase === "BLOCKED") return { kind: "blocked", busy: false, percent: null };
  if (st.phase === "FAILED" || (st.phase === "FOLLOWING" && run?.status === "failed")) return { kind: "run_failed", busy: false, percent: null };
  if (st.phase === "FOLLOWING") return { kind: "running", busy: true, percent: run?.status === "running" ? percentOf(run) : null };
  return { kind: "failed", busy: false, percent: null };
}
// @cpt-end:cpt-noter-flow-ui-performance-rollup:p6:inst-banner
