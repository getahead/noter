// The pure part of Settings › Maintenance: a job's run state and the checks on the schedule fields.
import type { JobRow, JobRunRow, UiPrefs } from "../../core/bindings";
import { clock, shortDay, t } from "../../i18n/format";
import { failureReason } from "../activity/activity";

export type JobState = "IDLE" | "OFF" | "WAITING" | "RUNNING" | "PAUSED" | "SUCCEEDED" | "FAILED" | "CANCELLED";

/** The job's newest run: from `jobs:progress` events (by id) or the `last_run` of `jobs_list`. */
export const latestRun = (job: JobRow, runs: Record<string, JobRunRow>): JobRunRow | null =>
  Object.values(runs).concat(job.last_run ? [job.last_run] : []).filter((r) => r.job_id === job.id).sort((a, b) => b.started_at - a.started_at)[0] ?? null;

// @cpt-state:cpt-noter-state-ui-activity-job:p6
export function jobState(job: JobRow, run: JobRunRow | null): JobState {
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-pause
  if (run?.status === "paused") return "PAUSED";
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-pause
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-start
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-resume
  if (job.running || run?.status === "running") return "RUNNING"; // switching a job off never cancels its run
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-resume
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-start
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-wait
  if (run?.status === "queued" || (job.blocked_by_call && job.enabled)) return "WAITING"; // the core holds it during a call
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-wait
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-disable
  if (!job.enabled) return "OFF";
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-disable
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-finish
  if (run?.status === "succeeded") return "SUCCEEDED";
  if (run?.status === "failed") return "FAILED";
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-finish
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-cancel
  if (run?.status === "cancelled") return "CANCELLED";
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-cancel
  // @cpt-begin:cpt-noter-state-ui-activity-job:p6:inst-enable
  return "IDLE";
  // @cpt-end:cpt-noter-state-ui-activity-job:p6:inst-enable
}

// @cpt-begin:cpt-noter-flow-ui-activity-maintenance:p6:inst-settings
export const timeValid = (s: string) => /^([01]\d|2[0-3]):[0-5]\d$/.test(s);
export const backupsValid = (n: number) => Number.isInteger(n) && n >= 1 && n <= 30;
// @cpt-end:cpt-noter-flow-ui-activity-maintenance:p6:inst-settings

/** What a job row says about its last run: when it ended (or started), its counts and, for a failure, why. */
export function runDetail(run: JobRunRow | null, prefs: UiPrefs | undefined): string[] {
  if (!run) return [];
  const at = run.finished_at ?? run.started_at;
  return [
    t("maintenance.last_run", { when: [shortDay(at, prefs), clock(at, prefs)].join(", ") }),
    run.counts.map((c) => [c.n, c.label].join(" ")).join(", "),
    run.error ? t(failureReason(run.error)) : "",
  ].filter(Boolean);
}
