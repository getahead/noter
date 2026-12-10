import { describe, expect, it } from "vitest";
import type { JobRow, JobRunRow } from "../../core/bindings";
import { backupsValid, jobState, latestRun, runDetail, timeValid } from "./maintenance";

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
  it("a job the core holds during a call reads Waiting, unless it is running", () => {
    expect(jobState(job({ blocked_by_call: true }), null)).toBe("WAITING");
    expect(jobState(job({ blocked_by_call: true, last_run: run("succeeded") }), run("succeeded"))).toBe("WAITING");
    expect(jobState(job({ blocked_by_call: true, running: true }), null)).toBe("RUNNING");
    expect(jobState(job({ blocked_by_call: true, enabled: false }), null)).toBe("OFF");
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

describe("runDetail", () => {
  const prefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" } as never;
  const full = (o: Partial<JobRunRow> = {}) => ({ ...run("succeeded"), started_at: Date.UTC(2026, 9, 14, 10, 50), finished_at: Date.UTC(2026, 9, 14, 10, 52), counts: [], error: null, ...o }) as JobRunRow;
  it("says when the last run ended, its counts and, for a failure, why", () => {
    expect(runDetail(full(), prefs)).toEqual(["Last run Oct 14, 10:52"]);
    expect(runDetail(full({ counts: [{ label: "files", n: 12 }, { label: "terms", n: 3 }] }), prefs)).toEqual(["Last run Oct 14, 10:52", "12 files, 3 terms"]);
    expect(runDetail(full({ status: "failed", error: "tracker_unreachable" }), prefs)).toEqual(["Last run Oct 14, 10:52", "Jira not reachable"]);
  });
  it("uses the start of a run that has not ended and says nothing for no run", () => {
    expect(runDetail(full({ finished_at: null }), prefs)).toEqual(["Last run Oct 14, 10:50"]);
    expect(runDetail(null, prefs)).toEqual([]);
  });
});
