// The improvement brief sheet's window-lifetime store and its core calls. The Markdown is the core's; a late answer
// after the sheet closed or the scope changed is ignored, and no step retries by itself.
import { useSyncExternalStore } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { BriefAction, HandoffTarget } from "../../core/bindings";
import { readRepos } from "../handoff/mappings";
import { briefArgs, briefFailure, previewFor, type BriefPhase, type BriefScope, type BriefStep } from "./brief-model";

export interface BriefState {
  open: boolean;
  scope: BriefScope;
  phase: BriefPhase;
  markdown: string | null;
  /** The scope the held Markdown was generated for. */
  previewScope: BriefScope | null;
  mapped: boolean;
  failed: BriefStep | null;
  /** The tool of a failed Open. */
  tool: HandoffTarget | null;
}
const initial = (): BriefState => ({ open: false, scope: { period: "days7", callType: null }, phase: "PREPARING", markdown: null, previewScope: null, mapped: false, failed: null, tool: null });
let state = initial();
let seq = 0;
const listeners = new Set<() => void>();
const set = (patch: Partial<BriefState>) => ((state = { ...state, ...patch }), listeners.forEach((l) => l()));
export const briefState = () => state;
export const resetBrief = () => ((state = initial()), (seq = 0), listeners.forEach((l) => l()));
export const useBrief = (): BriefState => useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => state, () => state);

/** Noter's mapping is the one whose key is Noter, in any case. */
const isNoter = (key: string) => key.trim().toLowerCase() === "noter";

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-mapping
/** Reread whether Noter's repository is mapped, then let Open work again in the same sheet. */
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-mapped
export async function refreshMapping(bridge: Bridge): Promise<void> {
  const mine = seq;
  const res = await readRepos(bridge);
  if (mine !== seq || res.status !== "ok") return;
  const mapped = res.data.mappings.some((m) => isNoter(m.key));
  set({ mapped, phase: state.phase === "NO_MAPPING" && mapped ? "READY" : state.phase });
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-mapped
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-mapping

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-preview
/** Open the sheet for a scope and read the core's brief for exactly that scope. */
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-open
export async function openBrief(bridge: Bridge, scope: BriefScope): Promise<void> {
  const mine = ++seq;
  // @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-change
  set({ ...initial(), open: true, scope, phase: "PREPARING" });
  // @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-change
  const [res, repos] = await Promise.all([
    bridge.act("performance:perf_brief", "perf_brief", () => bridge.core.perfBrief(briefArgs(scope, { type: "preview" })), { screen: "performance" }),
    readRepos(bridge),
  ]);
  if (mine !== seq) return;
  const mapped = repos.status === "ok" && repos.data.mappings.some((m) => isNoter(m.key));
  const markdown = res.status === "ok" ? previewFor(res.data) : null;
  if (markdown === null) return set({ phase: "FAILED", failed: "preview", mapped });
  // @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-ready
  set({ markdown, previewScope: scope, mapped, phase: mapped ? "READY" : "NO_MAPPING" });
  // @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-ready
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-open
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-preview

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-return
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-close
export const closeBrief = () => ((seq += 1), set({ ...initial() }));
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-close
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-return

const settled = (): BriefPhase => (state.mapped ? "READY" : "NO_MAPPING");

// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-retry
async function run(bridge: Bridge, step: BriefStep, busy: BriefPhase, action: BriefAction, tool: HandoffTarget | null) {
  if (state.phase === "SAVING" || state.phase === "OPENING") return;
  const mine = seq;
  set({ phase: busy, failed: null, tool });
  const res = await bridge.act(`performance:perf_brief:${step}`, "perf_brief", () => bridge.core.perfBrief(briefArgs(state.scope, action)), { screen: "performance" });
  if (mine !== seq) return;
  // @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-saved
  // @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-opened
  if (res.status === "ok") return step === "open" ? closeBrief() : set({ phase: settled() });
  // @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-opened
  // @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-saved
  const f = briefFailure(step, res.error.code);
  set({ phase: f.phase === "READY" ? settled() : f.phase, failed: f.failed, mapped: f.phase === "NO_MAPPING" ? false : state.mapped });
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-retry

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-save
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-save
export const saveBrief = (bridge: Bridge) => run(bridge, "save", "SAVING", { type: "save_file" }, null);
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-save
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-save

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-launch
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-launch
export const openIn = (bridge: Bridge, target: HandoffTarget) => run(bridge, "open", "OPENING", { type: "open_in", target }, target);
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-launch
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-launch

export const endCopied = () => void (state.phase === "COPIED" && set({ phase: settled() }));

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-copy
/** COPIED only after the write succeeded; a failure keeps the sheet and the preview and allows another try. */
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-copy
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-fallback
export async function copyBrief(write: (text: string) => Promise<void>): Promise<void> {
  const text = state.markdown;
  if (text === null) return;
  const mine = seq;
  try {
    await write(text);
  } catch {
    if (mine === seq) set({ phase: "FAILED", failed: "copy" });
    return;
  }
  if (mine === seq) set({ phase: "COPIED", failed: null });
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-fallback
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-copy
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-copy

// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-copy-end
/** Copied lasts 2 s, then the sheet is back at its settled phase. Returns the cleanup. */
export function copiedTimer(phase: BriefPhase): (() => void) | undefined {
  if (phase !== "COPIED") return undefined;
  const id = setTimeout(endCopied, 2000);
  return () => clearTimeout(id);
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-copy-end

/** The mapping is added in the Settings window and repository commands have no change event: look again when the
 *  window gets focus, and every second while the sheet waits for a mapping. Returns the cleanup. */
export function mappingWatch(bridge: Bridge, phase: BriefPhase, target: EventTarget): () => void {
  const again = () => void refreshMapping(bridge);
  target.addEventListener("focus", again);
  const poll = phase === "NO_MAPPING" ? setInterval(again, 1000) : undefined;
  return () => (target.removeEventListener("focus", again), clearInterval(poll));
}

/** Copy, and tell VoiceOver politely only after the write succeeded. */
export async function copyAndAnnounce(write: (text: string) => Promise<void>, announce: () => void): Promise<void> {
  await copyBrief(write);
  if (briefState().phase === "COPIED") announce();
}

/** Settings on Repositories, with the Add Mapping dialog prefilled with Noter. */
export const openMappingSettings = (bridge: Bridge) =>
  void bridge.act("window:navigate", "window_navigate", () => bridge.core.windowNavigate({ target: { type: "settings", pane: "repositories", unmapped_key: "Noter" } }));

// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-open
/** Export Improvement Brief…: read the brief for the page's scope and open the sheet. */
export function exportBrief(bridge: Bridge, scope: BriefScope, sheets: { open: (id: string, props?: Record<string, unknown>) => unknown }): void {
  void openBrief(bridge, scope);
  sheets.open("performance-brief", { bridge, onAddMapping: () => openMappingSettings(bridge) });
}
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-open
