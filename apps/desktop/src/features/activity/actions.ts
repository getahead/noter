import type { Bridge } from "../../app/bridge/bridge";
import { actorOf, type ActivityFilter } from "./activity";

/** Reads today's Activity for a filter; one bridge key per filter so a superseded read is told apart. */
// @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-read
export const readActivity = (bridge: Bridge, filter: ActivityFilter) =>
  bridge.act(`activity:${filter}`, "activity_get", () => bridge.core.activityGet({ actor: actorOf(filter) }), { named: { change_log_unreadable: "log_unreadable" }, screen: "activity" });
// @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-read
