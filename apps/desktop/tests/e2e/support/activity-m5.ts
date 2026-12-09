import type { CommandName, CoreError, Result } from "../../../src/core/bindings";
import { isLaterMilestone, milestoneOf } from "../../support/milestones";
import { ok, pending } from "../../support/results";
import { test } from "./fixtures";

export type ActivitySeed = "activity-proposals" | "activity-batch-37" | "activity-batch-37-edited" | "activity-failed-evidence" | "activity-failed-rollup";
export type M5Seed = ActivitySeed | "activity-job-held" | "performance-bottleneck";

/** Expected failures carry no story credit. The same missing prerequisite fails CI at M5. */
export function awaitingM5(reason: string): never {
  test.fail(isLaterMilestone("M5"), reason);
  throw new Error(reason);
}

export function answered<T>(command: CommandName, result: Result<T>): T {
  if (result.status === "error" && result.error.message === command && milestoneOf(command) === "M5" && pending(result)) {
    awaitingM5(`Waiting for ${command}`);
  }
  return ok(result);
}

export async function selectFixture(name: M5Seed, select: () => Promise<unknown>) {
  try {
    await select();
  } catch (error) {
    const e = error as Partial<CoreError>;
    if (e.code === "invalid_input" && (e.message === "no control harness.scenario" || e.message?.startsWith(`unknown scenario ${name}; known:`))) {
      awaitingM5(`Waiting for the X-4 fixture ${name}`);
    }
    const slices = e.message?.match(/^harness\.world_set: no M0 service owns (.+)$/)?.[1].split(", ");
    if (e.code === "not_implemented" && slices?.every(s => ["proposals", "app.proposals", "jobs", "changes", "performance"].includes(s))) {
      awaitingM5(`X-4 fixture ${name}: ${e.message}`);
    }
    throw error;
  }
}
