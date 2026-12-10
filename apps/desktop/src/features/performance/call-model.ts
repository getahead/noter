// Call performance's pure rules: the route, the Over budget only filter, the page state and the footnote count.
// Late, dropped and card outcomes are the core's; nothing is measured or guessed here.
import type { CallPerf, TickTiming } from "../../core/bindings";
import type { Route } from "../shell/history";

export type CallRead = "LOADING" | "READY" | "ERROR" | "NOT_FOUND";
export type CallStatus = "LOADING" | "READ_ERROR" | "NOT_FOUND" | "NO_LATE" | "READY";

export const callRoute = (id: string): Route => ({ section: "performance", key: `call:${id}` });
export const callIdOf = (key: string): string | null => (key.startsWith("call:") ? key.slice("call:".length) : null);

/** The full tick set in the core's order, or only the late ticks. */
// @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-filter
export const visibleTicks = (ticks: TickTiming[], lateOnly: boolean): TickTiming[] => (lateOnly ? ticks.filter((x) => x.late) : ticks);
// @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-filter

export function callStatus(read: CallRead, perf: CallPerf | null, lateOnly: boolean): CallStatus {
  // @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-error
  if (read === "NOT_FOUND") return "NOT_FOUND";
  if (read === "ERROR") return "READ_ERROR";
  // @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-error
  if (!perf || read === "LOADING") return "LOADING";
  // @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-empty
  if (lateOnly && perf.ticks.length > 0 && visibleTicks(perf.ticks, true).length === 0) return "NO_LATE";
  // @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-empty
  return "READY";
}

/** How many ticks have a card or were dropped. */
// @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-footnote
export const tickedCount = (p: CallPerf): number => {
  const withCard = new Set((p.cards ?? []).map((c) => c.tick_id));
  return p.ticks.filter((x) => x.dropped || withCard.has(x.tick_id)).length;
};
// @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-footnote
