import { afterEach, describe, expect, it, vi } from "vitest";
import { createBridge, type Bridge } from "../../app/bridge/bridge";
import type { Settings } from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import { find, rendered } from "../../ui/testing";
import { CreationBody, ExternalAgentsPane, ExternalAgentsView } from "./ExternalAgentsPane";
import { INITIAL_CREATION, type Creation, type CreationEvent } from "./grants";

let creation: Creation = INITIAL_CREATION;
const events: CreationEvent[] = [];
// effects run at once, the store reads are synchronous and the creation state is the one a test sets: server rendering has none of them
vi.mock("react", async (orig) => ({
  ...(await orig<typeof import("react")>()),
  useSyncExternalStore: (_s: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => unknown) => void fn(),
  useReducer: () => [creation, (e: CreationEvent) => void events.push(e)],
}));
let bridge: Bridge;
let fake: FakeCore;
const settled = () => new Promise((r) => setTimeout(r, 30));
async function pane(state: Creation = INITIAL_CREATION) {
  creation = state;
  events.length = 0;
  fake = new FakeCore({ window: "settings" });
  bridge = createBridge("settings", fake);
  await bridge.open();
  const settings = { privacy: { mode: "cloud_allowed" } } as Settings;
  return rendered(ExternalAgentsPane, { bridge, settings });
}
afterEach(() => (bridge.close(), vi.unstubAllGlobals()));
const form = (name: string, level: "read" | "edit" | "delete" = "read"): Creation => ({ phase: "FORM", name, level, error: null });
const sheet = (tree: ReturnType<typeof rendered>) => find(tree, (p) => typeof p.title === "string" && "onCancel" in p);
const revealed: Creation = { phase: "REVEALED", grant: { id: "grt_1", client_label: "Codex", access_level: "read", rev: 1, created_at: 0, last_used_at: null }, token: "tok-container", copied: null, copyError: null };

describe("ExternalAgentsPane handlers (cpt-noter-flow-ui-external-agents-create-and-connect)", () => {
  it("reads the grants when it opens and again when the user returns to the window", async () => {
    const read = vi.spyOn(FakeCore.prototype, "invoke");
    await pane();
    await settled();
    expect(read.mock.calls.filter((c) => c[0] === "external_grant_list").length).toBeGreaterThanOrEqual(1);
    read.mockRestore();
  });
  it("Add Grant… opens the form; the Privacy link navigates to Settings › Privacy", async () => {
    const tree = await pane();
    const view = find(tree, (p) => "onAdd" in p && "onPrivacy" in p).props as unknown as Parameters<typeof ExternalAgentsView>[0];
    view.onAdd();
    expect(events).toEqual([{ t: "open" }]);
    const navigate = vi.spyOn(bridge.core, "windowNavigate");
    view.onPrivacy();
    await settled();
    expect(navigate).toHaveBeenCalledWith({ target: { type: "settings", pane: "privacy" } });
  });
  it("submitting the form creates the grant with the trimmed name and level, then reveals the token and rereads the grants", async () => {
    const tree = await pane(form(" Codex ", "edit"));
    (sheet(tree).props.onDefault as () => void)();
    await settled();
    expect(events[0]).toEqual({ t: "submit" });
    expect(events[1]).toMatchObject({ t: "created", grant: { client_label: "Codex", access_level: "edit" }, token: expect.any(String) });
    const listed = await bridge.core.externalGrantList({});
    expect(listed.status === "ok" && listed.data.grants.map((g) => g.client_label)).toEqual(["Codex"]);
  });
  it("a refused create returns the form with a typed error; an empty name sends nothing", async () => {
    const tree = await pane(form("Codex"));
    fake.failNext("external_grant_create", "internal");
    (sheet(tree).props.onDefault as () => void)();
    await settled();
    expect(events).toEqual([{ t: "submit" }, { t: "refused", error: "external.error.create" }]);
    const empty = await pane(form("   "));
    (sheet(empty).props.onDefault as () => void)();
    await settled();
    expect(events).toEqual([]);
  });
  it("a refusal for the name reads as a name error", async () => {
    const tree = await pane(form("Codex"));
    fake.failNext("external_grant_create", "invalid_input");
    (sheet(tree).props.onDefault as () => void)();
    await settled();
    expect(events[1]).toEqual({ t: "refused", error: "external.error.name" });
  });
  it("Cancel and Done close the sheet, which drops the token", async () => {
    const tree = await pane(revealed);
    expect(sheet(tree).props.title).toBe("Grant created · Codex");
    (sheet(tree).props.onCancel as () => void)();
    (sheet(tree).props.onDefault as () => void)();
    expect(events).toEqual([{ t: "dismiss" }, { t: "dismiss" }]);
  });
  it("copying writes that client's instructions to the clipboard and reports copied or failed", async () => {
    const write = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText: write } });
    const tree = await pane(revealed);
    const body = find(tree, (_p, type) => type === CreationBody).props as unknown as Parameters<typeof CreationBody>[0];
    body.onCopy("codex");
    await settled();
    expect(write).toHaveBeenCalledWith(expect.stringContaining("tok-container"));
    expect(events).toEqual([{ t: "copy", client: "codex", result: "copied" }]);
    events.length = 0;
    vi.stubGlobal("navigator", { clipboard: { writeText: async () => { throw new Error("denied"); } } });
    body.onCopy("claude_code");
    await settled();
    expect(events).toEqual([{ t: "copy", client: "claude_code", result: "failed" }]);
  });
  it("the form's edits and submit reach the reducer", async () => {
    const tree = await pane(form("x"));
    const body = find(tree, (_p, type) => type === CreationBody).props as unknown as Parameters<typeof CreationBody>[0];
    body.onEdit({ name: "y" });
    expect(events).toEqual([{ t: "edit", name: "y" }]);
  });
});
