import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import type { JobRunRow } from "../../core/bindings";
import { followRun, resetRollup, rollupState, runRollup } from "./rollup-actions";

const ok = (data: unknown) => ({ status: "ok", data });
const err = (code: string) => ({ status: "error", error: { code } });
const run = (o: Partial<JobRunRow> = {}): JobRunRow => ({ id: "r1", job_id: "j1", kind: "metrics_roll_up", name: "n", started_at: 0, finished_at: null, status: "running", counts: [], error: null, progress: null, ...o });
const jobs = ok({ jobs: [{ id: "j0", kind: "evidence_sync" }, { id: "j1", kind: "metrics_roll_up" }], evidence_tools: [] });
const bridgeOf = (o: { list?: unknown; start?: unknown; overview?: unknown } = {}) => {
  const jobsList = vi.fn(async () => o.list ?? jobs);
  const jobRunNow = vi.fn(async () => o.start ?? ok({ job_run_id: "r1" }));
  const perfOverview = vi.fn(async () => o.overview ?? ok({ tiles: [], bottlenecks: [], calls_measured: 3, roll_up_failed: false }));
  return { bridge: { act: (_k: string, _c: string, f: () => unknown) => f(), core: { jobsList, jobRunNow, perfOverview, callTypesList: async () => ok({ call_types: [] }) } } as unknown as Bridge, jobsList, jobRunNow, perfOverview };
};

beforeEach(resetRollup);

describe("roll-up retry (cpt-noter-flow-ui-performance-rollup)", () => {
  it("finds the metrics roll-up job, starts exactly that job and follows its run", async () => {
    const t = bridgeOf();
    const p = runRollup(t.bridge);
    expect(rollupState().phase).toBe("STARTING");
    await p;
    expect(t.jobRunNow).toHaveBeenCalledWith({ job_id: "j1" });
    expect(rollupState()).toEqual({ phase: "FOLLOWING", runId: "r1" });
  });
  it("a second press while one is starting or running does nothing", async () => {
    const t = bridgeOf();
    await runRollup(t.bridge);
    await runRollup(t.bridge);
    expect(t.jobRunNow).toHaveBeenCalledTimes(1);
  });
  it("blocked by a live call waits for the call; any other failure keeps an explicit retry; nothing retries by itself", async () => {
    const blocked = bridgeOf({ start: err("job_blocked") });
    await runRollup(blocked.bridge);
    expect(rollupState().phase).toBe("BLOCKED");
    expect(blocked.jobRunNow).toHaveBeenCalledTimes(1);
    resetRollup();
    await runRollup(bridgeOf({ start: err("internal") }).bridge);
    expect(rollupState().phase).toBe("FAILED");
    resetRollup();
    await runRollup(bridgeOf({ list: ok({ jobs: [{ id: "j0", kind: "evidence_sync" }], evidence_tools: [] }) }).bridge);
    expect(rollupState().phase).toBe("FAILED");
    resetRollup();
    await runRollup(bridgeOf({ list: err("internal") }).bridge);
    expect(rollupState().phase).toBe("FAILED");
  });
  it("a succeeded run rereads the overview and ends; a failed run keeps the banner and Run Now", async () => {
    const t = bridgeOf();
    await runRollup(t.bridge);
    await followRun(t.bridge, run({ status: "running" }));
    expect(t.perfOverview).not.toHaveBeenCalled();
    await followRun(t.bridge, run({ status: "succeeded" }));
    expect(t.perfOverview).toHaveBeenCalledTimes(1);
    expect(rollupState().phase).toBe("IDLE");
    await runRollup(t.bridge);
    await followRun(t.bridge, run({ status: "failed" }));
    expect(rollupState().phase).toBe("FAILED");
    await followRun(t.bridge, undefined);
    expect(rollupState().phase).toBe("FAILED");
  });
});
