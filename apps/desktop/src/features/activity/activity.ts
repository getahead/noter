// The pure part of Activity (⌘6): which sections a filter shows and the page's read state.
import type { ActivityView, ActorFilter, ChangeRow, JobRunRow, ProposalRow } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";

export type ActivityFilter = "all" | "proposals" | "jobs" | "models" | "you";
export type ActivityState = "LOADING" | "READY" | "EMPTY" | "FILTERED_EMPTY" | "ERROR";
export interface Sections {
  failures: JobRunRow[];
  proposals: ProposalRow[];
  changes: ChangeRow[];
}

// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read
/** Proposals is a view filter over actor `all`, not a new ActorFilter value. */
export const actorOf = (f: ActivityFilter): ActorFilter => (f === "proposals" ? "all" : f);
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read

// @cpt-algo:cpt-noter-algo-ui-activity-sections:p6
export function sectionsOf(view: ActivityView, filter: ActivityFilter): Sections {
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-sections
  const failures = filter === "all" || filter === "jobs" ? view.needs_attention : [];
  const proposals = filter === "all" || filter === "proposals" ? view.proposals : [];
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-sections
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-decisions
  // shortcut: no decision discriminator in the contract (C-4), so Proposals shows no day log; upgrade with X-3
  const changes = filter === "proposals" ? [] : view.groups.flatMap((g) => g.changes);
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-decisions
  return { failures, proposals, changes };
}

// @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-empty
export function activityState(r: { loaded: boolean; failed: boolean; sections: Sections; filtered: boolean }): ActivityState {
  if (r.failed) return "ERROR";
  if (!r.loaded) return "LOADING";
  const { failures, proposals, changes } = r.sections;
  if (failures.length + proposals.length + changes.length) return "READY";
  return r.filtered ? "FILTERED_EMPTY" : "EMPTY";
}
// @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-empty

/** A failed run's reason in words: only the codes the core names for it; anything else stays general. */
export const failureReason = (error: JobRunRow["error"]): MsgKey => (error === "tracker_unreachable" ? "activity.reason.tracker_unreachable" : "activity.reason.other");

/** Job ids with a run the core has not finished: from the store's `jobs:progress` runs, or one just started here. */
export const runningJobs = (runs: Record<string, JobRunRow>, started: ReadonlySet<string>): Set<string> =>
  new Set([...started, ...Object.values(runs).filter((r) => r.status === "running" || r.status === "queued" || r.status === "paused").map((r) => r.job_id)]);
