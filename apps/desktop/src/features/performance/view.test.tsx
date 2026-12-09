import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import type { PerfOverview } from "../../core/bindings";
import { pageFor } from "../shell/pages";
import { resetPerformance } from "./actions";
import "./register";
import * as actions from "./actions";

const render = (overview: PerfOverview | null, read: "LOADING" | "READY" | "ERROR" = "READY", stage: string | null = null) => {
  resetPerformance();
  // the store is module-level: seed it through its own setter path
  Object.assign(actions.performanceState(), { overview, read, stage });
  const page = pageFor("performance")!;
  return renderToString(<BridgeProvider value={{} as Bridge}>{page.render({ type: "performance" } as never)}</BridgeProvider>);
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
});
