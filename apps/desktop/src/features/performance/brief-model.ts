// The improvement brief's pure rules: the exact read arguments, where a failure leaves the sheet, and when Open is allowed.
// The Markdown is the core's; nothing here writes, ranks or shortens it.
import type { BriefAction, BriefArgs, BriefResult, CallTypeId, ErrorCode, PerfPeriod } from "../../core/bindings";

export interface BriefScope { period: PerfPeriod; callType: CallTypeId | null }
export type BriefPhase = "PREPARING" | "READY" | "NO_MAPPING" | "SAVING" | "OPENING" | "COPIED" | "FAILED";
export type BriefStep = "preview" | "save" | "open" | "copy";

export const briefArgs = (s: BriefScope, action: BriefAction): BriefArgs => ({ period: s.period, call_type: s.callType, action });

/** Where a failed step leaves the sheet; the preview and the scope are kept in every case. */
// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-map-error
// @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-failed
export function briefFailure(step: BriefStep, code: ErrorCode): { phase: BriefPhase; failed: BriefStep | null } {
  // @cpt-begin:cpt-noter-state-ui-performance-brief:p6:inst-no-map
  if (step === "open" && (code === "repo_not_mapped" || code === "repo_path_missing")) return { phase: "NO_MAPPING", failed: null };
  // @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-no-map
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-map-error
  if (code === "cancelled") return { phase: "READY", failed: null };
  // @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-launch-error
  return { phase: "FAILED", failed: step };
  // @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-launch-error
}
// @cpt-end:cpt-noter-state-ui-performance-brief:p6:inst-failed

const same = (a: BriefScope, b: BriefScope) => a.period === b.period && a.callType === b.callType;
const BUSY: BriefPhase[] = ["PREPARING", "SAVING", "OPENING"];

/** Open is never enabled without a matching preview and a valid mapping. */
// @cpt-begin:cpt-noter-flow-ui-performance-brief:p6:inst-selection
export const canOpen = (o: { phase: BriefPhase; mapped: boolean; previewScope: BriefScope | null; scope: BriefScope }): boolean =>
// @cpt-end:cpt-noter-flow-ui-performance-brief:p6:inst-selection
  o.mapped && o.phase !== "NO_MAPPING" && !BUSY.includes(o.phase) && o.previewScope !== null && same(o.previewScope, o.scope);

export const previewFor = (r: BriefResult): string | null => (r.markdown ? r.markdown : null);
