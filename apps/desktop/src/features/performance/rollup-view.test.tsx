import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createBridge, type Bridge } from "../../app/bridge/bridge";
import { FakeCore } from "../../core/fake/fake-core";
import { resetPerformance, performanceState } from "./actions";
import { PerformanceBanners } from "./PerformanceBanners";
import { resetRollup, rollupState } from "./rollup-actions";

let bridge: Bridge;
beforeEach(async () => {
  resetPerformance();
  resetRollup();
  bridge = createBridge("main", new FakeCore({ window: "main" }));
  await bridge.open();
});
afterEach(() => bridge.close());
const draw = () => renderToString(<PerformanceBanners route={{ section: "performance", key: "root" }} bridge={bridge} appBanners={0} />);
const seed = (failed: boolean) => Object.assign(performanceState(), { overview: { tiles: [], bottlenecks: [], calls_measured: 3, roll_up_failed: failed } });

describe("Roll-up failure banner (cpt-noter-flow-ui-performance-rollup)", () => {
  it("is absent while the roll-up is fine", () => {
    seed(false);
    expect(draw()).not.toContain("roll-up");
  });
  it("says last night's roll-up failed and offers Run Now", () => {
    seed(true);
    const html = draw();
    expect(html).toContain("Last night’s roll-up failed");
    expect(html).toContain("Run Now");
  });
  it("shows the wait when a call blocks the job", () => {
    seed(true);
    Object.assign(rollupState(), { phase: "BLOCKED" });
    expect(draw()).toContain("Jobs wait until the call ends.");
  });
  it("its Run Now button asks the core to run the roll-up job, and a live call makes the banner wait", async () => {
    seed(true);
    const start = vi.spyOn(bridge.core, "jobRunNow");
    let tree: ReactNode;
    const Probe = () => ((tree = PerformanceBanners({ route: { section: "performance", key: "root" }, bridge, appBanners: 0 })), null);
    renderToString(<Probe />);
    const slot = tree as { props: { banners: { actions: { onAction: () => void }[] }[] } };
    slot.props.banners[0]!.actions[0]!.onAction();
    await vi.waitFor(() => expect(start).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(rollupState().phase).toBe("BLOCKED")); // the default world has a live call
    expect(draw()).toContain("Jobs wait until the call ends.");
  });
  it("while the run goes on the banner still says the roll-up failed, with the progress, until the core confirms", () => {
    seed(true);
    Object.assign(rollupState(), { phase: "STARTING" });
    const html = draw();
    expect(html).toContain("Last night’s roll-up failed");
    expect(html).toContain("running the roll-up");
  });
});
