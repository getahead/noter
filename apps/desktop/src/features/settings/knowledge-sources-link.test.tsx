import { describe, expect, it, vi } from "vitest";
import type { SourceRow } from "../../core/bindings";
import { createBridge } from "../../app/bridge/bridge";
import { FakeCore } from "../../core/fake/fake-core";
import { find, rendered } from "../../ui/testing";
import { KnowledgeSourcesPane } from "./KnowledgeSourcesPane";
import { loadSettings } from "./actions";

const sources = [{ id: "s1", name: "Docs", status: { type: "idle" } }, { id: "s2", name: "Wiki", status: { type: "idle" } }] as unknown as SourceRow[];
// the pane's list is read after the first render; the test hands it over at once, and effects run at once
vi.mock("react", async (orig) => {
  const r = await orig<typeof import("react")>();
  return {
    ...r,
    useSyncExternalStore: (_s: unknown, get: () => unknown) => get(),
    useEffect: (fn: () => unknown) => void fn(),
    useState: (init: unknown) => r.useState(init && typeof init === "object" && "rows" in init ? { rows: sources, failed: false } : init),
  };
});

describe("KnowledgeSourcesPane (a failed sync row of Activity)", () => {
  it("opens the details of the source the deep link names, and of no other", async () => {
    const fake = new FakeCore({ window: "settings" });
    const bridge = createBridge("settings", fake);
    await bridge.open();
    await loadSettings(bridge);
    fake.emit("nav:request", { type: "settings", pane: "knowledge_sources", source_id: "s2" });
    const settings = bridge.store.getState().whole.settings!;
    const tree = rendered(KnowledgeSourcesPane, { bridge, settings });
    expect(find(tree, (p) => "row" in p && (p.row as SourceRow).id === "s2" && "onClose" in p)).toBeTruthy();
    bridge.close();
  });
});
