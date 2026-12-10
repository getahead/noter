import { describe, expect, it } from "vitest";

import type { CallPerf, TickTiming } from "../../core/bindings";
import { callIdOf, callRoute, callStatus, tickedCount, visibleTicks } from "./call-model";

const tick = (id: string, o: Partial<TickTiming> = {}): TickTiming => ({ tick_id: id, llm_run_id: null, at_ms: 0, trigger: "question", stages: [], late: false, dropped: false, ...o });
const perf = (ticks: TickTiming[], o: Partial<CallPerf> = {}): CallPerf => ({ call: { id: "c1", title: "Sync", started_at: 0, call_type: "planning" }, ticks, dropout_ms: 0, cost_usd: 0, tokens_in: 0, tokens_out: 0, ...o });

describe("call performance (cpt-noter-flow-ui-performance-call)", () => {
  it("round-trips the call route and rejects other keys", () => {
    expect(callRoute("c1")).toEqual({ section: "performance", key: "call:c1" });
    expect(callIdOf("call:c1")).toBe("c1");
    expect(callIdOf("root")).toBeNull();
  });
  it("Over budget only keeps the late ticks in order and never changes the full set", () => {
    const all = [tick("a"), tick("b", { late: true }), tick("c", { late: true })];
    expect(visibleTicks(all, false)).toEqual(all);
    expect(visibleTicks(all, true).map((x) => x.tick_id)).toEqual(["b", "c"]);
    expect(all).toHaveLength(3);
  });
  it("derives the page state: error, deleted call, empty late filter, ready", () => {
    expect(callStatus("LOADING", null, false)).toBe("LOADING");
    expect(callStatus("ERROR", null, false)).toBe("READ_ERROR");
    expect(callStatus("NOT_FOUND", null, false)).toBe("NOT_FOUND");
    expect(callStatus("READY", perf([tick("a")]), true)).toBe("NO_LATE");
    expect(callStatus("READY", perf([tick("a", { late: true })]), true)).toBe("READY");
    expect(callStatus("READY", perf([]), false)).toBe("READY");
  });
  it("counts the ticks that have a card or a drop, without guessing", () => {
    const p = perf([tick("a"), tick("b", { dropped: true }), tick("c")], { cards: [{ tick_id: "c", title: "x", agent: null, shown_after_ms: 900 }, { tick_id: "c", title: "y", agent: null, shown_after_ms: null }] });
    expect(tickedCount(p)).toBe(2);
    expect(tickedCount(perf([tick("a")]))).toBe(0);
  });
});
