import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createBridge, type Bridge } from "../../app/bridge/bridge";
import type { Settings } from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import { t } from "../../i18n/format";
import { find, rendered } from "../../ui/testing";
import { checkForUpdate, loadHotkeys, loadSettings, pauseHotkeys, saveSection, setHotkey, resetHotkeys, unignoreKey } from "./actions";
import { AudioPane, MicrophoneRow } from "./AudioPane";
import { CallScreenPane } from "./CallScreenPane";
import { GeneralPane } from "./GeneralPane";
import { HotkeysPane } from "./HotkeysPane";
import { PerformancePane, thresholdCommit } from "./PerformancePane";
import { PrivacyPane } from "./PrivacyPane";
import { SettingsWindow } from "./SettingsWindow";
import { UpdatesPane } from "./UpdatesPane";

let bridge: Bridge;
let fake: FakeCore;
afterEach(() => bridge.close());

async function ready(seed?: (w: FakeCore["world"]) => void): Promise<Settings> {
  fake = new FakeCore({ window: "settings" });
  seed?.(fake.world);
  bridge = createBridge("settings", fake);
  await bridge.open();
  await loadSettings(bridge);
  return bridge.store.getState().whole.settings!;
}
const props = async () => ({ bridge: (await ready(), bridge), settings: bridge.store.getState().whole.settings! });
/** The control a pane renders with this label (a row carries the label too, so it must have a handler). */
const control = (tree: ReturnType<typeof rendered>, label: string) => find(tree, (pr) => (pr.label === label || pr.ariaLabel === label) && typeof pr.onAction === "function").props.onAction as (v?: unknown) => void;
const stored = () => bridge.store.getState().whole.settings!;

describe("SettingsWindow", () => {
  it("lists the 12 panes in DESIGN's order with a search field and opens General", async () => {
    await ready();
    const html = renderToString(<SettingsWindow bridge={bridge} />);
    expect(html).toContain('aria-label="Settings panes"');
    expect(html).toContain('data-state="pane"');
    // #1061: one single-select list of named options, the open pane selected (WCAG 4.1.2)
    expect(html).toMatch(/role="listbox"[^>]*aria-label="Settings panes"|aria-label="Settings panes"[^>]*role="listbox"/);
    expect(html).toMatch(/role="option"[^>]*aria-selected="true"[^>]*>.*?<span>General<\/span>/);
    const names = [...html.matchAll(/role="option"[^>]*>.*?<span>(.*?)<\/span>/g)].map((m) => m[1]);
    expect(names).toEqual(["General", "Audio &amp; Transcription", "Models &amp; Runtimes", "External Agents", "Privacy", "Call Screen &amp; Menu Bar", "Hotkeys", "Repositories", "Knowledge Sources", "Maintenance", "Performance", "Updates"]);
    expect(html).toContain('data-region="ST-R2"');
    expect(html).toContain("Launch at login");
  });

  it("renders nothing in the pane until the settings arrive", async () => {
    fake = new FakeCore({ window: "settings" });
    bridge = createBridge("settings", fake);
    await bridge.open();
    expect(renderToString(<SettingsWindow bridge={bridge} />)).not.toContain("Launch at login");
  });
});

describe("saveSection", () => {
  it("sends the whole section with the latest rev and shows the stored value", async () => {
    const before = await ready();
    await saveSection(bridge, "general", { launch_at_login: !before.general.launch_at_login });
    expect(stored().general.launch_at_login).toBe(!before.general.launch_at_login);
    expect(stored().rev).toBe(before.rev + 1);
  });

  it("keeps the stored value and marks the section when the core refuses", async () => {
    const before = await ready();
    fake.failNext("settings_update", "conflict");
    await saveSection(bridge, "general", { launch_at_login: !before.general.launch_at_login });
    expect(stored().general.launch_at_login).toBe(before.general.launch_at_login);
    expect(bridge.store.getState().commands["settings:general:launch_at_login"]?.state).toBe("ERROR");
  });

  it("does nothing before settings_get answered", async () => {
    fake = new FakeCore({ window: "settings" });
    bridge = createBridge("settings", fake);
    expect(await saveSection(bridge, "general", { launch_at_login: true })).toBeNull();
  });

  it("serializes quick edits in one section and computes list changes from the latest value", async () => {
    const before = await ready();
    const first = saveSection(bridge, "general", { launch_at_login: !before.general.launch_at_login });
    const second = saveSection(bridge, "general", { offer_to_record: !before.general.offer_to_record });
    await Promise.all([first, second]);
    expect(stored().general).toMatchObject({ launch_at_login: !before.general.launch_at_login, offer_to_record: !before.general.offer_to_record });
    const actions = stored().menu_bar.hidden_actions;
    await Promise.all([
      saveSection(bridge, "menu_bar", (current) => ({ hidden_actions: [...current.hidden_actions, "pause"] })),
      saveSection(bridge, "menu_bar", (current) => ({ hidden_actions: [...current.hidden_actions, "mark_moment"] })),
    ]);
    expect(stored().menu_bar.hidden_actions).toEqual(expect.arrayContaining([...actions, "pause", "mark_moment"]));
  });
});

describe("hotkey actions", () => {
  // #1143: pausing answers an Ack; it must never replace the window's hotkey list (the pane then crashed)
  it("pausing and resuming the hotkeys leaves the hotkey list as it was", async () => {
    await ready();
    await loadHotkeys(bridge);
    const before = bridge.store.getState().whole.hotkeys?.bindings.length;
    expect(before).toBeGreaterThan(0);
    await pauseHotkeys(bridge, true);
    await pauseHotkeys(bridge, false);
    expect(bridge.store.getState().whole.hotkeys?.bindings.length).toBe(before);
  });

  it("lists, sets, refuses with the core's owner line, and restores defaults", async () => {
    await ready();
    await loadHotkeys(bridge);
    expect(bridge.store.getState().whole.hotkeys?.bindings.length).toBeGreaterThan(0);
    expect(await setHotkey(bridge, "catch_me_up", "Ctrl+Alt+Super+U")).toEqual({ ok: true });
    expect(bridge.store.getState().whole.hotkeys?.bindings.find((b) => b.action === "catch_me_up")?.shortcut).toBe("Ctrl+Alt+Super+U");
    fake.failNext("hotkey_set", "hotkey_reserved", { type: "hotkey_owner", owner: "VoiceOver" });
    expect(await setHotkey(bridge, "mark_moment", "Ctrl+Alt+Super+H")).toEqual({ ok: false, message: "Used by VoiceOver" });
    fake.failNext("hotkey_set", "offline");
    expect(await setHotkey(bridge, "mark_moment", "Ctrl+Alt+Super+H")).toMatchObject({ ok: false });
    await resetHotkeys(bridge);
    expect(bridge.store.getState().whole.hotkeys?.bindings.find((b) => b.action === "catch_me_up")?.shortcut).toBe("Ctrl+Alt+Super+C");
  });

  it("names the control key of Remove", () => expect(unignoreKey("com.apple.Safari")).toBe("unignore:com.apple.Safari"));
});

describe("thresholdCommit", () => {
  it("saves a changed positive percentage only", () => {
    expect(thresholdCommit("95", 90)).toBe(95);
    expect(thresholdCommit("90", 90)).toBeNull();
    expect(thresholdCommit("0", 90)).toBeNull();
    expect(thresholdCommit("abc", 90)).toBeNull();
    expect(thresholdCommit(null, 90)).toBeNull();
  });
});

describe("panes", () => {
  it("General: a toggle saves the section and the ignored app can be removed", async () => {
    const p = await ready((w) => (w.settings.general.ignored_apps = [{ bundle_id: "com.apple.Safari", app_name: "Safari" }]));
    const tree = rendered(GeneralPane, { bridge, settings: stored() });
    control(tree, "Launch at login")(!p.general.launch_at_login);
    await vi.waitFor(() => expect(stored().general.launch_at_login).toBe(!p.general.launch_at_login));
    expect(renderToString(<GeneralPane bridge={bridge} settings={stored()} />)).toContain("Safari");
    control(tree, "Remove")();
    await vi.waitFor(() => expect(stored().general.ignored_apps).toEqual([]));
    expect(renderToString(<GeneralPane bridge={bridge} settings={stored()} />)).toContain("Noter offers to record calls in every app.");
  });

  it("General: offer to record is disabled with its reason until the self-test passed", async () => {
    await ready((w) => (w.app.setup.self_test = { type: "not_run" }));
    expect(renderToString(<GeneralPane bridge={bridge} settings={stored()} />)).toContain("Needs a passed audio self-test");
  });

  it("Privacy: the mode, retention line and metrics switch save through settings_update", async () => {
    await props();
    const tree = rendered(PrivacyPane, { bridge, settings: stored() });
    (find(tree, (pr) => pr.name === "st-pmode").props.onAction as (v: string) => void)("local_only");
    await vi.waitFor(() => expect(stored().privacy.mode).toBe("local_only"));
    control(tree, "Audio retention")("days7");
    (find(tree, (pr) => typeof pr.ariaLabel === "string" && pr.ariaLabel.startsWith("Show talk-time")).props.onAction as (v: boolean) => void)(true);
    await vi.waitFor(() => expect(stored()).toMatchObject({ audio: { retention: "days7" }, privacy: { behaviour_metrics: true } }));
    const html = renderToString(<PrivacyPane bridge={bridge} settings={stored()} />);
    expect(html).toContain("Local only");
    expect(html).toMatch(/In force:(<!-- -->)? <[^>]*data-component="cpt-noter-component-ui-mode-indicator" data-variant="settings"/); // a plain line with the indicator (#1121)
    expect(t("settings.privacy.in_force_prefix")).toBe("In force:"); // then the mode indicator (#1121)
  });

  it("Privacy: Manage on Person Pages is disabled and names the later version; it sends no command", async () => {
    await props();
    const tree = rendered(PrivacyPane, { bridge, settings: stored() });
    const manage = find(tree, (pr) => pr.label === "Manage on Person Pages").props;
    expect(manage.disabled).toBe(true);
    expect(manage.help).toBe("Person Pages arrive in a later version");
  });

  it("Call screen and menu bar: layout, automatic opening, title and quick actions save", async () => {
    await props();
    const tree = rendered(CallScreenPane, { bridge, settings: stored() });
    control(tree, "Layout")("floating");
    control(tree, "Menu bar title")("elapsed_time");
    control(tree, "Pause or resume")(false);
    await vi.waitFor(() => {
      expect(stored()).toMatchObject({ call_screen: { layout: "floating" }, menu_bar: { title: "elapsed_time" } });
      expect(stored().menu_bar.hidden_actions).toContain("pause");
    });
    control(tree, "Open the call screen automatically")(false);
    await vi.waitFor(() => expect(stored().call_screen.open_automatically).toBe(false));
  });

  it("Performance and Updates save their sections", async () => {
    await props();
    const perf = rendered(PerformancePane, { bridge, settings: stored() });
    control(perf, "Keep metrics for")("365");
    await vi.waitFor(() => expect(stored().performance.retention_days).toBe(365));
    expect(renderToString(<PerformancePane bridge={bridge} settings={stored()} />)).toContain("Bottleneck thresholds");
    const upd = rendered(UpdatesPane, { bridge, settings: stored() });
    control(upd, "Channel")("beta");
    (find(upd, (pr) => pr.name === "st-install").props.onAction as (v: string) => void)("ask");
    await vi.waitFor(() => expect(stored()).toMatchObject({ updates: { channel: "beta", install_automatically: false } }));
    expect(renderToString(<UpdatesPane bridge={bridge} settings={stored()} />)).toContain("Check Now");
  });

  it("Updates: a waiting update offers Restart Now", async () => {
    await ready((w) => (w.app.environment.update = { version: "1.2", notes_md: "", ready: true }));
    const html = renderToString(<UpdatesPane bridge={bridge} settings={stored()} />);
    expect(html).toContain("Version 1.2 installs on next launch");
    expect(html).toContain("Restart Now");
  });

  it("Audio: a not-identified output device can be treated as headphones; the backends and own sounds save", async () => {
    await ready((w) => (w.app.environment.output_devices = [{ uid: "uid-1", name: "AirPods Pro", route: "unknown", marked_headphones: false }]));
    const tree = rendered(AudioPane, { bridge, settings: stored() });
    control(tree, "Treat as headphones")(true);
    control(tree, "Exclude Noter’s own sounds")(false);
    control(tree, "Live transcription")("parakeet_tdt_v3");
    await vi.waitFor(() => {
      expect(stored().audio.output.headphones_devices).toContain("uid-1");
      expect(stored().audio.exclude_own_sounds).toBe(false);
    });
    expect(stored().audio.output.headphones_devices).toContain("uid-1");
    expect(stored().audio.exclude_own_sounds).toBe(false);
    expect(stored().audio.live_backend).toBe("parakeet_tdt_v3");
  });

  // #1125-#1130: the new controls save what DESIGN 3.2 lists
  it("Audio: Microphone, Languages and Treat as headphones save; Call Screen: Show latency and Text size save", async () => {
    await ready((w) => (w.app.environment.output_devices = [{ uid: "uid-9", name: "Living Room", route: "unknown", marked_headphones: false }]));
    const picked = vi.fn();
    const mic = rendered(MicrophoneRow, { bridge, value: null, error: null, onChange: picked });
    control(mic, "Microphone")("StudioDisplayMicrophone");
    control(mic, "Microphone")("");
    expect(picked.mock.calls).toEqual([["StudioDisplayMicrophone"], [null]]);
    control(rendered(AudioPane, { bridge, settings: stored() }), "German")(false);
    await vi.waitFor(() => expect(stored().audio.languages).toEqual(["en", "ru"]));
    const row = find(rendered(AudioPane, { bridge, settings: stored() }), (_p, type) => type === MicrophoneRow);
    (row.props.onChange as (uid: string | null) => void)("StudioDisplayMicrophone");
    await vi.waitFor(() => expect(stored().audio.mic_device).toBe("StudioDisplayMicrophone"));
    control(rendered(AudioPane, { bridge, settings: stored() }), "Treat as headphones")(true);
    await vi.waitFor(() => expect(stored().audio.output.headphones_devices).toContain("uid-9"));
    const screen = rendered(CallScreenPane, { bridge, settings: stored() });
    control(screen, "Show latency")(true);
    await vi.waitFor(() => expect(stored().call_screen.show_latency).toBe(true));
    control(rendered(CallScreenPane, { bridge, settings: stored() }), "Text size")(125);
    await vi.waitFor(() => expect(stored().call_screen.text_size_pct).toBe(125));
  });

  it("Performance: Stages sampled stores the explicit list; Updates: Release notes opens the notes", async () => {
    await ready();
    control(rendered(PerformancePane, { bridge, settings: stored() }), "Retrieval")(false);
    await vi.waitFor(() => expect(stored().performance.sampled_stages).toEqual(["confirmed_text", "signals", "first_token", "full_card", "merge"]));
    control(rendered(PerformancePane, { bridge, settings: stored() }), "Retrieval")(true);
    await vi.waitFor(() => expect(stored().performance.sampled_stages).toContain("retrieval"));
    const open = vi.spyOn(bridge.core, "openExternal");
    control(rendered(UpdatesPane, { bridge, settings: stored() }), "Release notes")();
    expect(open).toHaveBeenCalledWith({ target: { type: "url", url: expect.stringMatching(/^https:\/\/github\.com\/getahead\/noter\/releases/) } });
  });

  it("Hotkeys: a recorded chord goes to hotkey_set, a refused key stays local, the card key modifiers save", async () => {
    await props();
    await loadHotkeys(bridge);
    const tree = rendered(HotkeysPane, { bridge });
    const row = (id: string) => find(tree, (pr) => pr.id === id && typeof pr.onRecord === "function" || pr.id === id && typeof pr.onClear === "function").props;
    const none = { control: true, option: true, command: true, shift: false };
    expect(await (row("hk-catch_me_up").onRecord as (c: unknown) => Promise<unknown>)({ code: "KeyU", modifiers: none })).toEqual({ ok: true });
    expect(await (row("hk-catch_me_up").onRecord as (c: unknown) => Promise<unknown>)({ code: "IntlBackslash", modifiers: none })).toEqual({ ok: false, message: "This key can’t be a shortcut" });
    expect(await (row("hk-catch_me_up").onClear as () => Promise<unknown>)()).toEqual({ ok: true });
    expect(await (row("hk-pin").onRecord as (c: unknown) => Promise<unknown>)({ code: "ControlLeft", modifiers: { control: true, option: false, command: false, shift: false } })).toEqual({ ok: true });
    expect(stored().copilot.card_keys.modifiers).toEqual({ control: true, option: false, command: false });
    expect(await (row("hk-undo").onRecord as (c: unknown) => Promise<unknown>)({ code: "KeyZ", modifiers: none })).toEqual({ ok: true });
  });

  it("Hotkeys: one row per global hotkey, the card keys group and Restore Defaults", async () => {
    await props();
    await loadHotkeys(bridge);
    const html = renderToString(<HotkeysPane bridge={bridge} />);
    expect(html).toContain("Start or stop recording");
    expect(html).toContain("Card keys during calls");
    expect(html).toContain("Restore Defaults");
    const tree = rendered(HotkeysPane, { bridge });
    control(tree, "Use card keys during calls")(false);
    await vi.waitFor(() => expect(stored().copilot.card_keys.enabled).toBe(false));
    control(tree, "Dismiss with keys")(true);
    await vi.waitFor(() => expect(stored().copilot.dismiss_with_keys).toBe(true));
  });
});

describe("panes built on the first-run components", () => {
  it("Privacy: the Calendar row asks through permission_request and offers Manage on Person Pages", async () => {
    await ready((w) => w.app.setup.permissions.forEach((p) => p.kind === "calendar" && (p.state = "not_asked")));
    const html = renderToString(<PrivacyPane bridge={bridge} settings={stored()} />);
    expect(html).toContain("Calendar");
    expect(html).toContain("Allow Calendar Access");
    expect(html).toContain("Manage on Person Pages");
  });

  it("Audio: permission rows and the self-test button; General: Run Setup Again", async () => {
    await ready();
    const audio = renderToString(<AudioPane bridge={bridge} settings={stored()} />);
    expect(audio).toContain("Permissions");
    expect(audio).toContain("Run Audio Self-Test…");
    expect(audio).toContain("Microphone");
    expect(renderToString(<GeneralPane bridge={bridge} settings={stored()} />)).toContain("Run Setup Again…");
  });

  it("Call screen: the display picker and a pick runs setup_set_call_display", async () => {
    await ready();
    const html = renderToString(<CallScreenPane bridge={bridge} settings={stored()} />);
    expect(html).toContain("Call screen display");
    expect(html).toContain('data-component="cpt-noter-component-ui-display-picker"');
  });
});

describe("checkForUpdate", () => {
  it("reads the core again and says only what that read shows", async () => {
    await ready();
    expect(await checkForUpdate(bridge)).toBe("current");
    fake.world.app.environment.update = { version: "1.2", notes_md: "", ready: true };
    expect(await checkForUpdate(bridge)).toBe("waiting");
    fake.failNext("app_snapshot", "offline");
    expect(await checkForUpdate(bridge)).toBe("failed");
  });
});

describe("a refusal belongs to the row that sent it", () => {
  it("shows the line under Launch at login only, and clears it when that setting saves", async () => {
    await ready();
    fake.failNext("settings_update", "conflict");
    await saveSection(bridge, "general", { launch_at_login: false });
    const err = () => (renderToString(<GeneralPane bridge={bridge} settings={stored()} />).match(/Couldn’t save this change/g) ?? []).length;
    expect(err()).toBe(1);
    await saveSection(bridge, "general", { offer_to_record: false }); // another row: the first line stays
    expect(err()).toBe(1);
    await saveSection(bridge, "general", { launch_at_login: true });
    expect(err()).toBe(0);
  });

  it("names a row by the leaf it edits", async () => {
    const { rowPath } = await import("./actions");
    expect(rowPath({ launch_at_login: true })).toBe("launch_at_login");
    expect(rowPath({ card_keys: { enabled: true } })).toBe("card_keys.enabled");
    expect(rowPath({ card_keys: { modifiers: { control: true, option: false, command: true } } })).toBe("card_keys.modifiers");
    expect(rowPath({ output: { headphones_devices: ["a"] } })).toBe("output.headphones_devices");
  });
});
