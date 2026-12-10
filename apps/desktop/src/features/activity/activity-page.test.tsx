import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createBridge, type Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import { FakeCore } from "../../core/fake/fake-core";
import { pageFor } from "../shell/pages";
import { ActivityPage } from "./ActivityPage";
import { remembered } from "./activity";
import "./register";

const open = vi.fn();
vi.mock("../../ui/dialogs/host", () => ({ useSheet: () => ({ open }) }));
// effects run at once and the store reads are synchronous: server rendering has neither
vi.mock("react", async (orig) => ({
  ...(await orig<typeof import("react")>()),
  useSyncExternalStore: (_s: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => unknown) => void fn(),
}));

let bridge: Bridge;
afterEach(() => bridge.close());

describe("ActivityPage (cpt-noter-flow-ui-activity-browse)", () => {
  it("reads today's activity when it opens and draws the page", async () => {
    const fake = new FakeCore({ window: "main" });
    bridge = createBridge("main", fake);
    await bridge.open();
    const setFilter = vi.fn();
    const html = renderToString(<BridgeProvider value={bridge}><ActivityPage filter="all" setFilter={setFilter} /></BridgeProvider>);
    await vi.waitFor(() => expect(bridge.store.getState().commands["activity:all"]?.state).toBe("DONE"));
    expect(html).toContain("Export Log…");
    expect(html).toContain('data-component="cpt-noter-component-screen-activity"');
  });

  it("opens a Today proposal even when the remembered Jobs filter hides proposals", async () => {
    bridge = createBridge("main", new FakeCore({ window: "main" }));
    await bridge.open();
    const previous = remembered.filter;
    remembered.filter = "jobs";
    try {
      const renderRoute = (key: string) => renderToString(
        <BridgeProvider value={bridge}>{pageFor("activity").render({ section: "activity", key })}</BridgeProvider>,
      );
      expect(renderRoute("proposal:p1")).toContain('aria-checked="true" tabindex="0">Proposals');
      expect(renderRoute("root")).toContain('aria-checked="true" tabindex="0">Jobs');
    } finally {
      remembered.filter = previous;
    }
  });

  it("registers itself as the Activity section's page", async () => {
    bridge = createBridge("main", new FakeCore({ window: "main" }));
    await bridge.open();
    const def = pageFor("activity");
    expect(def.title({ section: "activity", key: "root" })).toBe("Activity");
    expect(def.subtitle?.({ section: "activity", key: "root" })).toBe("What Noter changed, proposes and waits for");
    expect(renderToString(<BridgeProvider value={bridge}>{def.render({ section: "activity", key: "root" })}</BridgeProvider>)).toContain("Export Log…");
  });
});
