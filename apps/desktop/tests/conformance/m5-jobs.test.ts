// M5 job controls against the fake and the real core: the four commands' window scopes, optional
// switches, `not_found`, the accepted run and the `jobs:progress` payload
// (docs/features/core/core-maintenance.md, acceptance criterion 4). Every step is ahead of its
// milestone: it waits while the real core answers `not_implemented` (`ahead`).
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { ahead, ok, refused, until } from "../support/results";
import { openScenario, type Scenario } from "../support/scenario";
import * as W from "../support/world-presets";

let s: Scenario;
beforeEach(async () => {
  s = openScenario();
  await s.change(W.idle);
});
afterEach(async () => {
  await s.dispose();
});

describe("job controls", () => {
  it("answer from the windows the contract names and refuse the others", async () => {
    const list = ahead(await s.core("settings").jobsList({}));
    if (!list) return;
    const job_id = list.jobs[0].id;
    expect(refused(await s.core("call-screen").jobsList({})).code).toBe("window_not_allowed");
    expect(refused(await s.core("main").jobUpdate({ job_id, enabled: false })).code).toBe("window_not_allowed");
    ok(await s.core("main").jobsList({}));
    expect(ok(await s.core("main").jobCancel({ job_id })).jobs.length).toBe(list.jobs.length);
  });

  it("job_update keeps the switches it was not given and returns the fresh list", async () => {
    const settings = s.core("settings");
    const first = ahead(await settings.jobsList({}));
    if (!first) return;
    const before = first.jobs[0];
    const afterEnabled = ok(await settings.jobUpdate({ job_id: before.id, enabled: !before.enabled })).jobs.find((j) => j.id === before.id)!;
    expect(afterEnabled).toMatchObject({ enabled: !before.enabled, allow_on_battery: before.allow_on_battery });
    const afterBattery = ok(await settings.jobUpdate({ job_id: before.id, allow_on_battery: !before.allow_on_battery })).jobs.find((j) => j.id === before.id)!;
    expect(afterBattery).toMatchObject({ enabled: !before.enabled, allow_on_battery: !before.allow_on_battery });
    expect(ok(await settings.jobsList({})).jobs.find((j) => j.id === before.id)).toEqual(afterBattery);
  });

  it("jobs_list names the evidence tools acli, bkt and gh, one row each", async () => {
    const list = ahead(await s.core("settings").jobsList({}));
    if (!list) return;
    expect(list.evidence_tools.map((t) => t.tool).sort()).toEqual(["acli", "bkt", "gh"]);
    for (const t of list.evidence_tools) expect(t.installed || (t.path === null && t.version === null)).toBe(true);
  });

  it("an unknown job is not_found for update, run and cancel", async () => {
    if (!ahead(await s.core("settings").jobsList({}))) return;
    expect(refused(await s.core("settings").jobUpdate({ job_id: "job_nope", enabled: false })).code).toBe("not_found");
    expect(refused(await s.core("main").jobRunNow({ job_id: "job_nope" })).code).toBe("not_found");
    expect(refused(await s.core("main").jobCancel({ job_id: "job_nope" })).code).toBe("not_found");
  });

  it("run now returns the run that jobs:progress then describes, and cancel leaves a finished run alone", async () => {
    const list = ahead(await s.core("settings").jobsList({}));
    if (!list) return;
    const job = list.jobs.find((j) => j.enabled && !j.blocked_by_call && j.kind !== "post_call" && j.allow_on_battery) ?? list.jobs[0];
    const settings = s.core("settings");
    ok(await settings.jobUpdate({ job_id: job.id, enabled: true, allow_on_battery: true }));
    const progress = await s.events("jobs:progress");
    const accepted = ok(await s.core("main").jobRunNow({ job_id: job.id }));
    const done = await until(() => progress.all.find((p) => p.run.id === accepted.job_run_id && p.run.status === "succeeded"), "the run to succeed");
    expect(done.run).toMatchObject({ job_id: job.id, kind: job.kind, error: null });
    expect(Array.isArray(done.run.counts)).toBe(true);
    const seen = progress.all.length;
    const after = ok(await s.core("main").jobCancel({ job_id: job.id }));
    expect(after.jobs.find((j) => j.id === job.id)?.last_run?.status).toBe("succeeded");
    expect(progress.all.length).toBe(seen);
  });
});
