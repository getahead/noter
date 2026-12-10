import type { Bridge } from "../../app/bridge/bridge";
import type { ActivityView, ChangeRow, GlossaryTerm, ProposalDecision, ProposalOutcome, ProposalRow } from "../../core/bindings";
import { actorOf, WINDOW, type ActivityFilter } from "./activity";

/** Reads today's Activity for a filter; one bridge key per filter so a superseded read is told apart. */
// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-read
export const readActivity = (bridge: Bridge, filter: ActivityFilter) =>
  bridge.act(`activity:${filter}`, "activity_get", () => bridge.core.activityGet({ actor: actorOf(filter) }), { named: { change_log_unreadable: "log_unreadable" }, screen: "activity" });
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-read

/** One filter's read for the page: the view, `failed`, or null when a newer read superseded it. */
export async function loadActivity(bridge: Bridge, filter: ActivityFilter, current: () => boolean): Promise<{ view: ActivityView } | { failed: true } | null> {
  const res = await readActivity(bridge, filter);
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
  if (!current()) return null; // a newer filter's read supersedes this one
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
  return res.status === "ok" ? { view: res.data } : { failed: true };
}

export type Decided = { kind: "ok"; outcome: ProposalOutcome | null } | { kind: "stale" } | { kind: "failed" };

// @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-decide
/** One decision with the revision the row showed; a stale revision is `stale`, anything else `failed`. */
export async function decide(bridge: Bridge, row: ProposalRow, decision: ProposalDecision): Promise<Decided> {
  const res = await bridge.act("proposal:decide", "proposal_decide", () => bridge.core.proposalDecide({ proposal_id: row.id, rev: row.rev, decision }));
  if (res.status === "ok") return { kind: "ok", outcome: decision === "dismiss" ? null : res.data };
  return res.error.code === "conflict" ? { kind: "stale" } : { kind: "failed" };
}
// @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-decide

// @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-rule-save
/** Save Rule: the core saves the rule and accepts the proposal in one transaction and returns the outcome. */
export async function saveRule(bridge: Bridge, row: ProposalRow): Promise<Decided> {
  const res = await bridge.act("proposal:rule", "proposal_always_for_term", () => bridge.core.proposalAlwaysForTerm({ proposal_id: row.id, always: true }));
  return res.status === "ok" ? { kind: "ok", outcome: res.data.accepted ?? null } : res.error.code === "conflict" ? { kind: "stale" } : { kind: "failed" };
}
// @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-rule-save

/** The glossary term a term proposal is about, for the rule preview; null when the core has none. */
export async function readTerm(bridge: Bridge, term: string): Promise<GlossaryTerm | null> {
  const res = await bridge.act("glossary:list", "glossary_list", () => bridge.core.glossaryList({}));
  return res.status === "ok" ? (res.data.terms.find((x) => x.term === term) ?? null) : null;
}

// @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-conflict
/** The target's text now, shown beside the proposal when it is out of date; never sent back to accept the old proposal. */
export async function readCurrent(bridge: Bridge, row: ProposalRow): Promise<string | null> {
  if (row.target.kind !== "item") return null;
  const res = await bridge.act("item:current", "item_get", () => bridge.core.itemGet({ item_id: row.target.id }));
  return res.status === "ok" ? res.data.item.text : null;
}
// @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-conflict

// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-read
/** Earlier days of the log, one page: the same query continues with its cursor. */
export async function readEarlier(bridge: Bridge, filter: ActivityFilter, to: number, cursor?: string): Promise<{ rows: ChangeRow[]; next: string | null } | null> {
  const res = await bridge.act("activity:earlier", "history_list", () => bridge.core.historyList({ target: { type: "all" }, actor: actorOf(filter), to, page: { ...(cursor ? { cursor } : {}), limit: WINDOW } }));
  return res.status === "ok" ? { rows: res.data.rows, next: res.data.next_cursor } : null;
}
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-read

// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read
/** The log under the Proposals filter: only the decisions the core marks, newest first (`proposal_decisions`). */
export async function readDecisions(bridge: Bridge): Promise<ChangeRow[] | null> {
  const res = await bridge.act("activity:decisions", "history_list", () => bridge.core.historyList({ target: { type: "all" }, actor: "all", proposal_decisions: true, page: { limit: WINDOW } }));
  return res.status === "ok" ? res.data.rows : null;
}
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-filter-read
