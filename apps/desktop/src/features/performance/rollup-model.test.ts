import { describe, expect, it } from "vitest";

import type { JobRunRow } from "../../core/bindings";
import { percentOf, rollupView } from "./rollup-model";

const run = (o: Partial<JobRunRow> = {}): JobRunRow => ({ id: "r1", job_id: "j1", kind: "metrics_roll_up", name: "Metrics roll-up", started_at: 0, finished_at: null, status: "running", counts: [], error: null, progress: null, ...o });

describe("roll-up banner state (cpt-noter-flow-ui-performance-rollup)", () => {
  it("shows nothing unless the core says the roll-up failed", () => {
    expect(rollupView(false, { phase: "IDLE", runId: null }, undefined)).toBeNull();
  });
  it("a failed roll-up offers Run Now; starting and a running job show progress and no second start", () => {
    expect(rollupView(true, { phase: "IDLE", runId: null }, undefined)).toEqual({ kind: "failed", busy: false, percent: null });
    expect(rollupView(true, { phase: "STARTING", runId: null }, undefined)).toEqual({ kind: "running", busy: true, percent: null });
    expect(rollupView(true, { phase: "FOLLOWING", runId: "r1" }, run({ progress: 0.42 }))).toEqual({ kind: "running", busy: true, percent: 42 });
    expect(rollupView(true, { phase: "FOLLOWING", runId: "r1" }, run({ status: "queued" }))).toEqual({ kind: "running", busy: true, percent: null });
  });
  it("blocked by a call and a run that failed keep the banner with their own words", () => {
    expect(rollupView(true, { phase: "BLOCKED", runId: null }, undefined)).toEqual({ kind: "blocked", busy: false, percent: null });
    expect(rollupView(true, { phase: "FAILED", runId: null }, undefined)).toEqual({ kind: "run_failed", busy: false, percent: null });
    expect(rollupView(true, { phase: "FOLLOWING", runId: "r1" }, run({ status: "failed" }))).toEqual({ kind: "run_failed", busy: false, percent: null });
  });
  it("a succeeded run keeps the banner until the overview confirms; progress is a whole percent or none", () => {
    expect(rollupView(true, { phase: "FOLLOWING", runId: "r1" }, run({ status: "succeeded" }))).toEqual({ kind: "running", busy: true, percent: null });
    expect(percentOf(run({ progress: 0.256 }))).toBe(26);
    expect(percentOf(run({ progress: null }))).toBeNull();
    expect(percentOf(undefined)).toBeNull();
  });
});
