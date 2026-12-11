import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import type { PerfOverview } from "../../core/bindings";
import { DialogsProvider } from "../../ui/dialogs/host";
import { pageFor } from "../shell/pages";
import { resetPerformance } from "./actions";
import "./register";
import * as actions from "./actions";

const render = (overview: PerfOverview | null, read: "LOADING" | "READY" | "ERROR" = "READY", stage: string | null = null) => {
  resetPerformance();
  // the store is module-level: seed it through its own setter path
  Object.assign(actions.performanceState(), { overview, read, stage });
  const page = pageFor("performance")!;
  return renderToString(<BridgeProvider value={{} as Bridge}><DialogsProvider>{page.render({ type: "performance" } as never)}</DialogsProvider></BridgeProvider>);
};
const ov = (o: Partial<PerfOverview> = {}): PerfOverview => ({
  tiles: [{ metric: "answer_card", label: "Answer card", unit: "s", p95: 9.8, target: 9, blocker: true, state: "over", trend: [] }, { metric: "hypothesis_lag", label: "Hypothesis lag", unit: "s", p95: null, target: 2, blocker: false, state: "not_enough_data", trend: [] }],
  bottlenecks: [{ stage: "first_token", component: "Claude", agent: null, over: 4, near: 1, example_calls: [] }],
  calls_measured: 7, roll_up_failed: false, ...o,
});

beforeEach(resetPerformance);

describe("Performance page (cpt-noter-component-screen-performance)", () => {
  it("shows the core's value, state word and target with an icon-free word, never a fixture fallback", () => {
    const html = render(ov());
    expect(html).toContain("9.8 s");
    expect(html).toContain("Over");
    expect(html).toContain("Target 9 s");
    expect(html).toContain("Release blocker");
    expect(html).toContain("Not enough data");
    expect(html).not.toContain("0 s");
  });
  it("a tile's state word is separated from its name, so assistive text reads 'Over Answer card'", () => {
    expect(render(ov())).toMatch(/Over<\/span> <button/);
  });
  it("an empty scope replaces the blocks with the first-call message", () => {
    const html = render(ov({ calls_measured: 0 }));
    expect(html).toContain("Performance appears after your first call.");
    expect(html).not.toContain("Bottlenecks");
  });
  it("a selected stage with no row says so and offers Show All", () => {
    const html = render(ov(), "READY", "merge");
    expect(html).toContain("No bottleneck for this filter.");
    expect(html).toContain("Show All");
  });
  it("renders the median, trend word, calls needed, cause, stages, quality, cost and machine only from what the core sent", () => {
    const o = ov();
    o.tiles[0] = { ...o.tiles[0], p50: 4.2, trend_word: "worse" };
    o.tiles[1] = { ...o.tiles[1], calls_needed: 3 };
    o.bottlenecks[0] = { ...o.bottlenecks[0], cause: "slow_first_token", metrics: ["answer_card"] };
    const html = render({
      ...o,
      stages: [{ stage: "signals", p50_ms: 180, p95_ms: null, budget_ms: 250, state: "ok" }],
      quality: [{ metric: "corrections", rate: 0.256, calls: 9 }, { metric: "reopened", rate: null, calls: 0 }],
      cost_usd: 0.31,
      machine: { chip: "M4", memory_gb: 16, os_version: "15.1" },
    });
    for (const text of ["Median 4.2 s", "Trend: worsening", "Needs 3 more calls", "Claude first token after session reset", "Corrections · 26% · 9 calls", "Reopened · – · 0 calls", "$0.31", "Measured on M4, 16 GB, 15.1"])
      expect(html.replace(/&#x27;|&#39;/g, "’")).toContain(text);
    expect(render(ov())).not.toContain("Stages");
  });
  it("a bottleneck row leads with its status word and the cause title, then the component and stage", () => {
    const o = ov();
    o.bottlenecks[0] = { ...o.bottlenecks[0], over: 3, near: 0, cause: "slow_first_token" };
    o.bottlenecks.push({ stage: "signals", component: "Signals", agent: null, over: 0, near: 2, example_calls: [], cause: "slow_signals" });
    const html = render(o);
    expect(html).toMatch(/Over<\/span>\s*<span[^>]*>Claude first token after session reset/);
    expect(html).toMatch(/Near<\/span>\s*<span[^>]*>Signals above budget/);
  });
  it("an example call is a link that names the call", () => {
    const o = ov();
    o.bottlenecks[0] = { ...o.bottlenecks[0], example_calls: [{ id: "c1", title: "Weekly sync", started_at: 0, call_type: "planning" }] };
    expect(render(o)).toContain("Weekly sync");
  });
  it("a selected metric narrows the rows to the ones that hold it back", () => {
    const o = ov({ bottlenecks: [{ stage: "signals", component: "S", agent: null, over: 1, near: 0, example_calls: [], metrics: ["hypothesis_lag"] }] });
    Object.assign(actions.performanceState(), { overview: o, read: "READY", stage: null, metric: "answer_card" });
    expect(renderToString(<BridgeProvider value={{} as Bridge}><DialogsProvider>{pageFor("performance")!.render({ type: "performance" } as never)}</DialogsProvider></BridgeProvider>)).toContain("No bottleneck for this filter.");
  });
  it("the stage timeline has one button per stage with p95 and budget, marks over-budget by state, and picks the stage", () => {
    const o = ov({ stages: [
      { stage: "first_token", p50_ms: 3000, p95_ms: 4400, budget_ms: 1500, state: "over" },
      { stage: "signals", p50_ms: 180, p95_ms: null, budget_ms: 250, state: "not_enough_data" },
    ] });
    const html = render(o);
    expect(html).toContain('data-variant="aggregate"');
    expect(html.match(/e-stl__fill/g)).toHaveLength(1);
    for (const text of ["Claude first token", "4.4 s", "1.5 s", "Signals", "250 ms", "Over"]) expect(html).toContain(text);
    expect(html).toMatch(/data-state="over"/);
  });
  it("a selected metric adds the filter note and Clear beside the Targets heading", () => {
    resetPerformance();
    Object.assign(actions.performanceState(), { overview: ov(), read: "READY", stage: null, metric: "answer_card" });
    const html = renderToString(<BridgeProvider value={{} as Bridge}><DialogsProvider>{pageFor("performance")!.render({ type: "performance" } as never)}</DialogsProvider></BridgeProvider>);
    expect(html).toContain("· filtered to Answer card");
    expect(html).toContain("Clear");
  });
  it("a rate tile reads as whole percents with a ≥ target, the median has one decimal and the parts are separated", () => {
    const o = ov();
    o.tiles = [
      { metric: "calls_without_dropouts", label: "Calls without dropouts", unit: "%", p95: 1, p50: 1, target: 0.99, blocker: true, state: "ok", trend: [], higher_is_better: true },
      { metric: "answer_card", label: "Answer card", unit: "s", p95: 9.8, p50: 2.83, target: 9, blocker: false, state: "over", trend: [] },
    ];
    const html = render(o);
    expect(html).toContain("100 %");
    expect(html).toContain("Target ≥ 99 %");
    expect(html).toContain("Median 2.8 s");
    expect(html).toMatch(/Target 9 s<\/span> <span[^>]*>Median/);
    expect(html).not.toContain("0.99");
  });
});
