import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import type { CallPerf } from "../../core/bindings";
import { callState, loadCall, resetCall, setLateOnly } from "./call-actions";

const p = (id: string): CallPerf => ({ call: { id, title: id, started_at: 0, call_type: "planning" }, ticks: [], dropout_ms: 0, cost_usd: 0, tokens_in: 0, tokens_out: 0 });
const bridgeOf = (perfCall: ReturnType<typeof vi.fn>) => ({ act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfCall } }) as unknown as Bridge;
const deferred = <T,>() => { let resolve!: (v: T) => void; const promise = new Promise<T>((r) => (resolve = r)); return { promise, resolve }; };

beforeEach(resetCall);

describe("call performance reads (cpt-noter-flow-ui-performance-call)", () => {
  it("reads the call it was opened with and holds the answer", async () => {
    const perfCall = vi.fn(async () => ({ status: "ok", data: p("c1") }));
    await loadCall(bridgeOf(perfCall), "c1");
    expect(perfCall).toHaveBeenCalledWith({ call_id: "c1" });
    expect(callState()).toMatchObject({ id: "c1", read: "READY", perf: { call: { id: "c1" } } });
  });
  it("a deleted call is NOT_FOUND with no stale data; any other error keeps no data and does not retry", async () => {
    const perfCall = vi.fn().mockResolvedValueOnce({ status: "ok", data: p("c1") }).mockResolvedValueOnce({ status: "error", error: { code: "not_found" } }).mockResolvedValueOnce({ status: "error", error: { code: "internal" } });
    const bridge = bridgeOf(perfCall);
    await loadCall(bridge, "c1");
    await loadCall(bridge, "c2");
    expect(callState()).toMatchObject({ read: "NOT_FOUND", perf: null });
    await loadCall(bridge, "c3");
    expect(callState()).toMatchObject({ read: "ERROR", perf: null });
    expect(perfCall).toHaveBeenCalledTimes(3);
  });
  it("ignores an answer for a call that is no longer open, and a new call resets the filter", async () => {
    const first = deferred<unknown>();
    const perfCall = vi.fn().mockReturnValueOnce(first.promise).mockResolvedValueOnce({ status: "ok", data: p("c2") });
    const bridge = bridgeOf(perfCall);
    const stale = loadCall(bridge, "c1");
    setLateOnly(true);
    await loadCall(bridge, "c2");
    first.resolve({ status: "ok", data: p("c1") });
    await stale;
    expect(callState()).toMatchObject({ id: "c2", lateOnly: false, perf: { call: { id: "c2" } } });
  });
});
