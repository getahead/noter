// Call performance's window-lifetime store and its one core read. A late answer for another call is ignored.
import { useSyncExternalStore } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { CallPerf } from "../../core/bindings";
import type { CallRead } from "./call-model";

export interface CallState {
  id: string | null;
  read: CallRead;
  perf: CallPerf | null;
  lateOnly: boolean;
}
const initial = (): CallState => ({ id: null, read: "LOADING", perf: null, lateOnly: false });
let state = initial();
let seq = 0;
const listeners = new Set<() => void>();
const set = (patch: Partial<CallState>) => ((state = { ...state, ...patch }), listeners.forEach((l) => l()));
export const callState = () => state;
export const resetCall = () => ((state = initial()), (seq = 0), listeners.forEach((l) => l()));
export const useCallPerf = (): CallState => useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => state, () => state);

// @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-read
/** Read one call's ticks; nothing from a previous call stays visible, and a failed read never retries by itself. */
export async function loadCall(bridge: Bridge, id: string): Promise<void> {
  const mine = ++seq;
  set({ id, read: "LOADING", perf: null, lateOnly: false });
  const res = await bridge.act("performance:perf_call", "perf_call", () => bridge.core.perfCall({ call_id: id }), { screen: "performance" });
  if (mine !== seq) return;
  if (res.status === "ok") return set({ read: "READY", perf: res.data });
  set({ read: res.error.code === "not_found" ? "NOT_FOUND" : "ERROR", perf: null });
}
// @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-read

export const setLateOnly = (lateOnly: boolean) => set({ lateOnly });
