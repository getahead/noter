import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import type { PerfOverview } from "../../core/bindings";
import { chooseScope, loadOverview, performanceState, pickMetric, pickStage, resetPerformance } from "./actions";

const ov = (calls: number): PerfOverview => ({ tiles: [], bottlenecks: [], calls_measured: calls, roll_up_failed: false });
const deferred = <T,>() => { let resolve!: (v: T) => void; const promise = new Promise<T>((r) => (resolve = r)); return { promise, resolve }; };
const bridgeOf = (perfOverview: ReturnType<typeof vi.fn>) =>
  ({ act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfOverview, callTypesList: async () => ({ status: "ok", data: { call_types: [] } }) } }) as unknown as Bridge;

beforeEach(resetPerformance);

describe("performance reads (cpt-noter-flow-ui-performance-bottleneck)", () => {
  it("opens on 7 Days, All calls, and asks for exactly that pair", async () => {
    const perf = vi.fn(async () => ({ status: "ok", data: ov(3) }));
    await loadOverview(bridgeOf(perf));
    expect(perf).toHaveBeenCalledWith({ period: "days7", call_type: null });
    expect(performanceState()).toMatchObject({ read: "READY", overview: { calls_measured: 3 } });
  });
  it("a failed read keeps the scope, shows the error and does not retry", async () => {
    const perf = vi.fn(async () => ({ status: "error", error: { code: "internal" } }));
    await chooseScope(bridgeOf(perf), { period: "days30" });
    expect(perf).toHaveBeenCalledTimes(1);
    expect(performanceState()).toMatchObject({ read: "ERROR", period: "days30" });
  });
  it("ignores the answer for a scope that is no longer selected, and a scope change clears the stage", async () => {
    const first = deferred<unknown>();
    const perf = vi.fn().mockReturnValueOnce(first.promise).mockResolvedValueOnce({ status: "ok", data: ov(9) });
    const bridge = bridgeOf(perf);
    const stale = loadOverview(bridge);
    pickStage("signals");
    await chooseScope(bridge, { callType: "planning" });
    first.resolve({ status: "ok", data: ov(1) });
    await stale;
    expect(performanceState()).toMatchObject({ overview: { calls_measured: 9 }, stage: null, callType: "planning" });
  });
  it("choosing a metric clears the stage selection", () => {
    pickStage("signals");
    pickMetric("answer_card");
    expect(performanceState()).toMatchObject({ stage: null, metric: "answer_card" });
  });
  it("picks and clears a metric, and a scope change clears it", async () => {
    pickMetric("answer_card");
    expect(performanceState().metric).toBe("answer_card");
    pickMetric("answer_card");
    expect(performanceState().metric).toBeNull();
    pickMetric("answer_card");
    await chooseScope(bridgeOf(vi.fn(async () => ({ status: "ok", data: ov(1) }))), { period: "last_call" });
    expect(performanceState().metric).toBeNull();
  });
});
