import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createBridge, type Bridge } from "../../app/bridge/bridge";
import { FakeCore } from "../../core/fake/fake-core";
import { loadSettings } from "../settings/actions";
import { rendered } from "../../ui/testing";
import { MaintenancePane, type MaintenanceViewProps } from "./MaintenancePane";

// effects run at once and the store reads are synchronous: server rendering has neither
vi.mock("react", async (orig) => ({
  ...(await orig<typeof import("react")>()),
  useSyncExternalStore: (_s: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => unknown) => void fn(),
}));

let bridge: Bridge;
afterEach(() => bridge.close());

async function pane() {
  const fake = new FakeCore({ window: "settings" });
  bridge = createBridge("settings", fake);
  await bridge.open();
  await loadSettings(bridge);
  const tree = rendered(MaintenancePane, { bridge, settings: bridge.store.getState().whole.settings! });
  return { fake, p: tree.props as unknown as MaintenanceViewProps };
}
describe("MaintenancePane (cpt-noter-flow-ui-activity-maintenance)", () => {
  it("reads the jobs from the core and renders them", async () => {
    await pane();
    await vi.waitFor(() => expect(bridge.store.getState().commands["jobs:list"]?.state).toBe("DONE"));
    expect(renderToString(<MaintenancePane bridge={bridge} settings={bridge.store.getState().whole.settings!} />)).toContain("Schedule");
  });

  it("sends the wanted values through the commands the spec names", async () => {
    const { p } = await pane();
    await vi.waitFor(() => expect(bridge.store.getState().commands["jobs:list"]?.state).toBe("DONE"));
    const job = (await bridge.core.jobsList({}));
    const first = job.status === "ok" ? job.data.jobs[0]! : null;
    expect(first).not.toBeNull();
    p.onEnable(first!, false);
    p.onRun(first!);
    p.onCancel(first!);
    p.onCheck();
    p.onSave({ backups_kept: 9 });
    p.onEvidence("github", false);
    p.onShowActivity();
    await vi.waitFor(() => expect(bridge.store.getState().commands["jobs:cancel"]?.state).not.toBe("WAITING"));
    expect(["window:navigate", "jobs:run", "jobs:update"].every((k) => bridge.store.getState().commands[k] !== undefined)).toBe(true);
  });
});
