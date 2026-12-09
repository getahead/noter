import { isLaterMilestone } from "../../support/milestones";
import { test } from "./fixtures";

/** Call only for a recognized missing prerequisite. A passing early return would earn story credit. */
export function pending(reason: string, milestone: string): never {
  if (isLaterMilestone(milestone)) test.fail(true, `${milestone}: ${reason}`);
  throw new Error(reason);
}
