import { describe, expect, it } from "vitest";
import type { JobRow, JobRunRow } from "../../core/bindings";
import { backupsValid, jobState, latestRun, timeValid } from "./maintenance";

const run = (status: JobRunRow["status"], started_at = 1): JobRunRow => ({ id: `r${started_at}`, job_id: "j", status, started_at } as JobRunRow);
const job = (o: Partial<JobRow> = {}): JobRow => ({ id: "j", enabled: true, running: false, blocked_by_call: false, last_run: null, ...o }) as JobRow;

describe("jobState", () => {
  it("maps the last run and the switches to the maintenance run states", () => {
    expect(jobState(job(), null)).toBe("IDLE");
    expect(jobState(job({ enabled: false }), null)).toBe("OFF");
    expect(jobState(job(), run("failed"))).toBe("FAILED");
    expect(jobState(job(), run("succeeded"))).toBe("SUCCEEDED");
    expect(jobState(job(), run("cancelled"))).toBe("CANCELLED");
    expect(jobState(job(), run("running"))).toBe("RUNNING");
    expect(jobState(job(), run("paused"))).toBe("PAUSED");
    expect(jobState(job(), run("queued"))).toBe("WAITING");
  });
  it("switching a job off never pretends to cancel its running run", () => {
    expect(jobState(job({ enabled: false, running: true }), null)).toBe("RUNNING");
  });
});

describe("latestRun", () => {
  it("prefers the newest run of the job, from events or from jobs_list", () => {
    const j = job({ last_run: run("failed", 5) });
    expect(latestRun(j, { a: run("running", 9), b: { ...run("running", 99), job_id: "other" } })?.status).toBe("running");
    expect(latestRun(j, { a: run("running", 2) })?.status).toBe("failed");
    expect(latestRun(job(), {})).toBeNull();
  });
});

describe("validation", () => {
  it("accepts clock times and 1 to 30 backups only", () => {
    expect(["02:00", "23:59", "00:00"].every(timeValid)).toBe(true);
    expect(["24:00", "2:00", "02:60", ""].some(timeValid)).toBe(false);
    expect([1, 7, 30].every(backupsValid)).toBe(true);
    expect([0, 31, 2.5, NaN].some(backupsValid)).toBe(false);
  });
});
