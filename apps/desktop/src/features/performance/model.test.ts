import { describe, expect, it } from "vitest";

import type { Bottleneck, MetricTile, PerfOverview } from "../../core/bindings";
import { barFill, displayNumber, overviewArgs, rateText, stageLabelKey, stageRank, triggerLabelKey, scopeStatus, tileStatus, toggleMetric, toggleStage, visibleBottlenecks } from "./model";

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
    expect(tileStatus(tile())).toMatchObject({ word: "over", value: 9.8 });
    expect(tileStatus(tile({ state: "not_enough_data", p95: null }))).toMatchObject({ word: "not_enough_data", value: null });
    expect(tileStatus(tile({ state: "ok", p95: null }))).toMatchObject({ word: "ok", value: null });
  });
});

describe("metric filter and tile detail", () => {
  const rows = [{ ...bn("first_token", 5), metrics: ["answer_card"] }, { ...bn("signals", 2), metrics: ["hypothesis_lag"] }, bn("merge")];
  it("a selected metric keeps only the rows that hold it back; rows without the association never match", () => {
    expect(visibleBottlenecks(rows, null, "answer_card")).toEqual([rows[0]]);
    expect(visibleBottlenecks(rows, "signals", "answer_card")).toEqual([]);
    expect(visibleBottlenecks(rows, null, null)).toEqual(rows);
  });
  it("filtering to nothing is FILTER_EMPTY, and a repeated metric click clears it", () => {
    expect(scopeStatus(ov({ bottlenecks: rows }), "READY", null, "answer_card")).toBe("READY");
    expect(scopeStatus(ov({ bottlenecks: rows }), "READY", "signals", "answer_card")).toBe("FILTER_EMPTY");
    expect(toggleMetric("a", "a")).toBeNull();
    expect(toggleMetric(null, "a")).toBe("a");
  });
  it("shows the median and the needed calls only when the core sent them", () => {
    expect(tileStatus(tile({ p50: 4.2, trend_word: "worse" }))).toMatchObject({ p50: 4.2, trend: "worse", needed: 0 });
    expect(tileStatus(tile({ state: "not_enough_data", p95: null, p50: 1, calls_needed: 3 }))).toMatchObject({ value: null, p50: null, needed: 3 });
    expect(tileStatus(tile())).toMatchObject({ p50: null, trend: null });
    expect(tileStatus(tile({ trend_word: "worse" }), "last_call").trend).toBeNull();
    expect(tileStatus(tile({ trend_word: "worse" }), "days7").trend).toBe("worse");
  });
  it("a rate is a whole percent, and absent stays absent", () => {
    expect(rateText(0.256)).toBe("26");
    expect(rateText(null)).toBeNull();
  });
});

describe("stage timeline rules", () => {
  it("knows the settings stage names and leaves an unknown stage as the core sent it", () => {
    expect(stageLabelKey("first_token")).toBe("settings.perf.stage.first_token");
    expect(stageLabelKey("something_new")).toBeNull();
  });
  it("the bar is the p95 against its budget, capped at the full width, and absent without a p95", () => {
    expect(barFill({ p95_ms: 750, budget_ms: 1500 })).toBe(50);
    expect(barFill({ p95_ms: 4400, budget_ms: 1500 })).toBe(100);
    expect(barFill({ p95_ms: null, budget_ms: 1500 })).toBeNull();
    expect(barFill({ p95_ms: 100, budget_ms: 0 })).toBeNull();
  });
});

describe("number presentation (ET #1567, #1571)", () => {
  it("shows every value with one decimal, and a % unit's 0..1 fraction as a whole percent", () => {
    expect(displayNumber(9.8, "s")).toBe(9.8);
    expect(displayNumber(2.83, "s")).toBe(2.8);
    expect(displayNumber(9, "s")).toBe(9);
    expect(displayNumber(1, "%")).toBe(100);
    expect(displayNumber(0.99, "%")).toBe(99);
    expect(displayNumber(0.9956, "%")).toBe(99.6);
  });
  it("orders stages as the pipeline runs and unknown ones after, and names the known triggers", () => {
    expect(["merge", "first_token", "x", "signals"].sort((a, b) => stageRank(a) - stageRank(b))).toEqual(["signals", "first_token", "merge", "x"]);
    expect(triggerLabelKey("question")).toBe("perf.call.trigger.question");
    expect(triggerLabelKey("tick")).toBe("perf.call.trigger.tick");
    expect(triggerLabelKey("other")).toBeNull();
  });
});
