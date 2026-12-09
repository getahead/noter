import { describe, expect, it } from "vitest";

import type { Bottleneck, MetricTile, PerfOverview } from "../../core/bindings";
import { overviewArgs, scopeStatus, tileStatus, toggleStage, visibleBottlenecks } from "./model";

const tile = (o: Partial<MetricTile> = {}): MetricTile => ({ metric: "answer_card", label: "Answer card", unit: "s", p95: 9.8, target: 9, blocker: true, state: "over", trend: [], ...o });
const bn = (stage: string, over = 1): Bottleneck => ({ stage, component: "c", agent: null, over, near: 0, example_calls: [] });
const ov = (o: Partial<PerfOverview> = {}): PerfOverview => ({ tiles: [tile()], bottlenecks: [bn("first_token"), bn("signals")], calls_measured: 12, roll_up_failed: false, ...o });

describe("performance scope (cpt-noter-state-ui-performance-scope)", () => {
  it("maps the toolbar to the exact read arguments; All calls is a null call type", () => {
    expect(overviewArgs({ period: "days7", callType: null })).toEqual({ period: "days7", call_type: null });
    expect(overviewArgs({ period: "last_call", callType: "planning" })).toEqual({ period: "last_call", call_type: "planning" });
  });
  it("derives the page state from the read and the filter", () => {
    expect(scopeStatus(null, "LOADING", null)).toBe("LOADING");
    expect(scopeStatus(null, "ERROR", null)).toBe("READ_ERROR");
    expect(scopeStatus(ov({ calls_measured: 0 }), "READY", null)).toBe("EMPTY");
    expect(scopeStatus(ov(), "READY", null)).toBe("READY");
    expect(scopeStatus(ov(), "READY", "retrieval")).toBe("FILTER_EMPTY");
    expect(scopeStatus(ov(), "READY", "signals")).toBe("READY");
    expect(scopeStatus(ov({ roll_up_failed: true }), "READY", null)).toBe("ROLLUP_FAILED");
    expect(scopeStatus(ov({ roll_up_failed: true }), "LOADING", null)).toBe("ROLLUP_FAILED");
  });
});

describe("filter bottlenecks (cpt-noter-algo-ui-performance-filter-bottlenecks)", () => {
  const rows = [bn("first_token", 5), bn("signals", 2)];
  it("keeps the core's ranking and counts, and filters by the selected stage only", () => {
    expect(visibleBottlenecks(rows, null)).toEqual(rows);
    expect(visibleBottlenecks(rows, "signals")).toEqual([rows[1]]);
    expect(visibleBottlenecks(rows, "merge")).toEqual([]);
  });
  it("a repeated stage click clears the stage", () => {
    expect(toggleStage(null, "signals")).toBe("signals");
    expect(toggleStage("signals", "signals")).toBeNull();
    expect(toggleStage("signals", "merge")).toBe("merge");
  });
});

describe("metric presentation (cpt-noter-algo-ui-performance-metric-presentation)", () => {
  it("uses the core's state and shows no value when there is not enough data", () => {
    expect(tileStatus(tile())).toEqual({ word: "over", value: 9.8 });
    expect(tileStatus(tile({ state: "not_enough_data", p95: null }))).toEqual({ word: "not_enough_data", value: null });
    expect(tileStatus(tile({ state: "ok", p95: null }))).toEqual({ word: "ok", value: null });
  });
});
