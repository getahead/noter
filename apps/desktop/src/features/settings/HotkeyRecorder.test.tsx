import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { find, rendered } from "../../ui/testing";
import { HotkeyRecorder, hotkeyConflictDescription, hotkeyRecorderLabel, releaseHotkeysWhile } from "./HotkeyRecorder";

describe("HotkeyRecorder", () => {
  it("shows the chord as key caps on a field named with its row and chord", () => {
    const html = renderToString(<HotkeyRecorder id="hk-a" label="Catch me up" caps="⌃⌥⌘C" />);
    expect(html).toContain('aria-label="Catch me up: shortcut Control-Option-Command-C"');
    expect(html).toContain('data-state="idle"');
    expect(html).toContain("Clear shortcut");
  });

  it("describes the field's recording state and exposes a conflict as its description", () => {
    const html = renderToString(<HotkeyRecorder id="hk-a" label="Catch me up" caps="⌃⌥⌘C" conflict="Used by VoiceOver" />);
    expect(html).toContain('aria-label="Catch me up: shortcut Control-Option-Command-C"');
    expect(html).toContain('aria-describedby="hk-ac"');
    expect(html).toContain('id="hk-ac"');
  });

  it("announces the instructions while recording instead of the idle chord label", () => {
    expect(hotkeyRecorderLabel("Catch me up", "⌃⌥⌘C", true)).toBe("Catch me up: Recording shortcut, type a shortcut");
    expect(hotkeyConflictDescription("hk-a", "Used by VoiceOver", true)).toBeUndefined();
    expect(hotkeyConflictDescription("hk-a", "Used by VoiceOver", false)).toBe("hk-ac");
  });

  it("reads None and is cleared when the row has no chord", () => {
    const html = renderToString(<HotkeyRecorder id="hk-a" label="Catch me up" caps="" />);
    expect(html).toContain("None");
    expect(html).toContain('data-state="cleared"');
    expect(html).not.toContain("Clear shortcut");
  });

  it("is a read-only field for the derived variant and has no clear button for a modifier set", () => {
    expect(renderToString(<HotkeyRecorder id="hk-d" label="Dismiss a card" variant="derived" caps="⌃⌥⇧⌘" />)).toContain("hk-field is-ro");
    const set = renderToString(<HotkeyRecorder id="hk-p" label="Pin a card" variant="modifier-set" caps="⌃⌥⌘" />);
    expect(set).toContain("+ 1, 2 or 3");
    expect(set).not.toContain("Clear shortcut");
  });

  it("is disabled with the row dimmed", () => {
    const html = renderToString(<HotkeyRecorder id="hk-a" label="Pin a card" caps="⌃⌥⌘" disabled />);
    expect(html).toContain("hk-row is-disabled");
    expect(html).toContain("disabled");
  });

  it("focuses the field on click, because Safari does not", () => {
    const field = find(rendered(HotkeyRecorder, { id: "hk-a", label: "Catch me up", caps: "⌃⌥⌘C" }), (p, type) => type === "button");
    const focus = vi.fn();
    (field.props.onClick as (e: unknown) => void)({ currentTarget: { focus } });
    expect(focus).toHaveBeenCalled();
  });

  it("ignores keys until recording starts", () => {
    const field = find(rendered(HotkeyRecorder, { id: "hk-a", label: "Catch me up", caps: "⌃⌥⌘C" }), (p, type) => type === "button");
    const preventDefault = vi.fn();
    (field.props.onKeyDown as (e: unknown) => void)({ code: "KeyU", ctrlKey: true, altKey: true, metaKey: true, shiftKey: false, repeat: false, preventDefault, stopPropagation() {} });
    expect(preventDefault).not.toHaveBeenCalled();
  });

  it("blur and the clear button run their handlers", async () => {
    const cleared: string[] = [];
    const tree = rendered(HotkeyRecorder, { id: "hk-a", label: "Catch me up", caps: "⌃⌥⌘C", onClear: async () => (cleared.push("x"), { ok: true as const }) });
    (find(tree, (p, type) => type === "button" && typeof p.onBlur === "function").props.onBlur as () => void)();
    (find(tree, (p) => p.label === "Clear shortcut" && typeof p.onAction === "function").props.onAction as () => void)();
    await new Promise((r) => setTimeout(r));
    expect(cleared).toEqual(["x"]);
    const field = find(tree, (p, type) => type === "button" && typeof p.onKeyUp === "function");
    (field.props.onKeyUp as (e: unknown) => void)({ code: "ControlLeft", ctrlKey: false, altKey: false, metaKey: false, shiftKey: false });
  });
});

// A pressed app chord must reach the field, not run its action (it stopped a live recording):
// while a field records, the host releases the global shortcuts
describe("releaseHotkeysWhile", () => {
  it("asks the host to release the shortcuts while recording and to take them back after", () => {
    const send = vi.fn();
    expect(releaseHotkeysWhile(false, send)).toBeUndefined();
    expect(send).not.toHaveBeenCalled();
    const stop = releaseHotkeysWhile(true, send);
    expect(send).toHaveBeenLastCalledWith({ recordingShortcut: true });
    stop?.();
    expect(send).toHaveBeenLastCalledWith({ recordingShortcut: false });
  });
});
