// The pure part of Activity (⌘6): which sections a filter shows and the page's read state.
import type { ActivityView, ActorFilter, ChangeRow, JobRunRow, ProposalRow } from "../../core/bindings";
import type { NavTarget } from "../../core/bindings";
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
export function sectionsOf(view: ActivityView, filter: ActivityFilter, decisions: ChangeRow[] = []): Sections {
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-sections
  const failures = filter === "all" || filter === "jobs" ? view.needs_attention : [];
  const proposals = filter === "all" || filter === "proposals" ? view.proposals : [];
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-sections
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-decisions
  // Proposals shows only the decisions the core lists (`history_list` with `proposal_decisions`), never a guess from summary text
  const changes = filter === "proposals" ? decisions : view.groups.flatMap((g) => g.changes);
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-decisions
  // @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-return
  return { failures, proposals, changes };
  // @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-return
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

/** Records drawn per action: the log starts with this many and grows by this many (`Show 50 More`). */
export const WINDOW = 50;

// @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-merge
/** Pages merge by the core's opaque id, never by parsing it; the first copy of a row wins. */
export function mergeRows(a: ChangeRow[], b: ChangeRow[]): ChangeRow[] {
  const seen = new Set(a.map((r) => r.id));
  return [...a, ...b.filter((r) => !seen.has(r.id))];
}
// @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-merge

/** The time before which earlier days are read: just before the oldest row shown, or null when none is shown yet. */
export const oldestBefore = (rows: ChangeRow[]): number | null => (rows.length ? Math.min(...rows.map((r) => r.at)) - 1 : null);

/** The filter and scroll of the last Activity page, so Back returns to them (kept for the window's life). */
export const remembered: { filter: ActivityFilter; scroll: number } = { filter: "all", scroll: 0 };

// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-open
/** The route key of a link to one proposal. */
export const proposalKey = (id: string): string => `proposal:${id}`;

/** The proposal a Today link names (`proposal:<id>` route key), or null for any other route. */
export const proposalOf = (key: string): string | null => (key.startsWith("proposal:") ? key.slice("proposal:".length) : null);
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-open

// @cpt-begin:cpt-noter-algo-ui-activity-sections:p6:inst-focus
/** Where focus goes when the focused row leaves: the next row, otherwise the one before it, otherwise nowhere. */
export function focusAfter(ids: string[], gone: string): string | null {
  const i = ids.indexOf(gone);
  return i < 0 ? null : (ids[i + 1] ?? ids[i - 1] ?? null);
}
// @cpt-end:cpt-noter-algo-ui-activity-sections:p6:inst-focus

// @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-enter
/** A failed source sync opens Knowledge Sources with its source selected; the other jobs open their Maintenance row. */
export const settingsTargetFor = (run: JobRunRow): NavTarget =>
  run.kind === "source_sync" ? { type: "settings", pane: "knowledge_sources", source_id: run.source_id ?? null } : { type: "settings", pane: "maintenance" };
// @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-enter

// @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-inspector
/** Where **Open** on a log row goes: an item to the Item inspector, a call to its page, a person to theirs; null for any other record. */
export function openOf(row: ChangeRow): "inspector" | NavTarget | null {
  const { kind, id } = row.entity;
  if (kind === "item") return "inspector";
  if (kind === "call") return { type: "call_page", call_id: id, tab: "summary" };
  return kind === "person" ? { type: "person", person_id: id } : null;
}
// @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-inspector
