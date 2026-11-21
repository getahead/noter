// The real transport: Tauri 2 IPC. Hand-written, tiny, and the only file in the UI
// that imports @tauri-apps/api (DESIGN › Core bridge: only the bridge calls the core).
//
// Wire convention (DESIGN-core 3.3): every command takes one `args` object;
// subscribing commands also take a `channel` (a Tauri Channel). Errors reject
// with a serialized `CoreError`; Tauri's own plain-string rejections (capability
// denied, unreadable args) are mapped to `window_not_allowed` and `invalid_input`
// by `toCoreError` in the generated client, which also buffers Channel messages
// until the subscribing `invoke` resolves and sends `stream_ack`.

import { Channel, invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";

import type { CommandName, EventName, Transport } from "./bindings";

// @cpt-component:cpt-noter-component-app-core-bridge:p1
export const tauriTransport: Transport = {
  invoke(cmd: CommandName, args: unknown, onMessage?: (message: unknown) => void) {
    if (onMessage) {
      const channel = new Channel<unknown>();
      channel.onmessage = onMessage;
      return invoke(cmd, { args, channel });
    }
    return invoke(cmd, { args });
  },
  async listen(event: EventName, handler: (payload: unknown) => void) {
    return listen<unknown>(event, (e) => handler(e.payload));
  },
};

/** Native application menu selections that target the main-window shell (the menu is owned by macOS). */
export async function listenNativeMenuAction(handler: (key: string) => void): Promise<() => void> {
  if (typeof window === "undefined" || typeof (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== "object") {
    return () => {};
  }
  return listen<string>("shell:menu-action", (event) => handler(event.payload));
}

/** Calls page availability for context-sensitive native app menu items. */
let menuContextSent: Promise<unknown> = Promise.resolve();
export function updateNativeMenuContext(context: Partial<{ focused: boolean; exportEnabled: boolean; copySlackEnabled: boolean; copyJiraEnabled: boolean; copyMarkdownEnabled: boolean; deleteEnabled: boolean; acceptItemEnabled: boolean; acceptAllSuggestionsEnabled: boolean; rejectItemEnabled: boolean; sidebarVisible: boolean; selectAllCalls: boolean; /** A shortcut field records: the host releases the global hotkeys. */ recordingShortcut: boolean }>): Promise<void> {
  if (typeof window === "undefined" || typeof (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== "object") return Promise.resolve();
  // Tauri runs concurrent emits on separate threads, so an older context (the effect cleanup's all-disabled one)
  // could land after a newer one and leave the menu items disabled; one emit at a time keeps the host in call order.
  const sent = menuContextSent.then(() => emit("shell:menu-context", context));
  menuContextSent = sent.catch(() => {});
  return sent;
}

/** The dialog plugin's native alert (macOS draws it); resolves true when the OK button was chosen. The plugin has no
 * `ask` command: an ask is a two-button message. NSAlert makes the first button the default and gives Escape to the
 * one titled Cancel, so Cancel goes first and neither key confirms. */
export const nativeAsk = async (o: { title: string; message: string; kind: "info" | "warning"; okLabel: string; cancelLabel: string }): Promise<boolean> =>
  (await invoke<string>("plugin:dialog|message", { message: o.message, title: o.title, kind: o.kind, buttons: { OkCancelCustom: [o.cancelLabel, o.okLabel] } })) === o.okLabel;
