import type { Bridge } from "../../app/bridge/bridge";
import type { ActivityView } from "../../core/bindings";
import { actorOf, type ActivityFilter } from "./activity";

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
