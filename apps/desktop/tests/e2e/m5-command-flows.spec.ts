import { readFile } from "node:fs/promises";
import type { JobKind } from "../../src/core/bindings";
import { ok } from "../support/results";
import type { Scenario } from "../support/scenario";
import { idle } from "../support/world-presets";
import { answered, selectFixture, type M5Seed } from "./support/activity-m5";
import { expect, given, test } from "./support/fixtures";

async function seed(s: Scenario, name: M5Seed) {
  if (s.realFixture) await selectFixture(name, () => s.realFixture!(name));
  else await given(s, idle);
}

async function termProposal(s: Scenario) {
  await seed(s, "activity-proposals");
  const rows = answered("proposals_list", await s.core("main").proposalsList({ kinds: ["apply_term"], page: {} })).rows;
  const term = rows.find(p => p.term === "ostor");
  expect(term, "waiting ostor term proposal").toBeDefined();
  return term!;
}

async function jobs(s: Scenario) {
  return answered("jobs_list", await s.core("settings").jobsList({})).jobs;
}

async function job(s: Scenario, kind: JobKind) {
  const row = (await jobs(s)).find(j => j.kind === kind);
  expect(row, `the ${kind} job`).toBeDefined();
  return row!;
}

test.describe("cpt-noter-seq-activity-review-proposals", () => {
  test("proposals_list returns the waiting term proposal", async ({ scenario }) => {
    expect(await termProposal(scenario)).toMatchObject({ kind: "apply_term", term: "ostor", count: 14 });
  });

  test("proposal_decide rejects the displayed revision and removes it from the queue", async ({ scenario }) => {
    const p = await termProposal(scenario);
    const main = scenario.core("main");
    const result = answered("proposal_decide", await main.proposalDecide({ proposal_id: p.id, rev: p.rev, decision: "reject" }));
    expect(result).toMatchObject({ status: "rejected", applied: 0, proposal: { id: p.id } });
    expect(ok(await main.proposalsList({ kinds: [], page: {} })).rows.map(row => row.id)).not.toContain(p.id);
  });

  test("proposal_always_for_term persists the rule in the glossary", async ({ scenario }) => {
    const p = await termProposal(scenario);
    const main = scenario.core("main");
    const rule = answered("proposal_always_for_term", await main.proposalAlwaysForTerm({ proposal_id: p.id, always: true }));
    expect(rule).toMatchObject({ term: p.term, always_apply: true });
    expect(ok(await main.glossaryList({})).terms).toContainEqual(expect.objectContaining({ id: rule.id, always_apply: true }));
  });

  test("jobs_list exposes the evidence collection job in Maintenance", async ({ scenario }) => {
    expect(await job(scenario, "evidence_collection")).toMatchObject({ id: expect.any(String), enabled: expect.any(Boolean) });
  });

  test("job_update changes the battery switch and preserves the enabled switch", async ({ scenario }) => {
    const before = await job(scenario, "backup");
    const wanted = { job_id: before.id, allow_on_battery: !before.allow_on_battery };
    const result = answered("job_update", await scenario.core("settings").jobUpdate(wanted));
    for (const list of [result.jobs, await jobs(scenario)]) {
      expect(list.find(j => j.id === before.id)).toMatchObject({ enabled: before.enabled, allow_on_battery: wanted.allow_on_battery });
    }
  });

  test("job_run_now starts the selected job and exposes its accepted run", async ({ scenario }) => {
    await given(scenario, idle);
    const row = await job(scenario, "backup");
    const accepted = answered("job_run_now", await scenario.core("settings").jobRunNow({ job_id: row.id }));
    expect(accepted.job_run_id).toBeTruthy();
    await expect.poll(async () => (await job(scenario, "backup")).last_run?.id).toBe(accepted.job_run_id);
  });

  test("job_cancel cancels the very run just started in Maintenance", async ({ scenario }) => {
    await seed(scenario, "activity-job-held");
    const row = await job(scenario, "backup");
    const controls = scenario.core("settings");
    const args = { job_id: row.id };
    const run = answered("job_run_now", await controls.jobRunNow(args));
    answered("job_cancel", await controls.jobCancel(args));
    await expect.poll(async () => (await job(scenario, "backup")).last_run).toMatchObject({ id: run.job_run_id, status: "cancelled" });
  });
});

test("cpt-noter-seq-activity-undo-batch — activity_get returns the reconciliation batch under Jobs", async ({ scenario }) => {
  await seed(scenario, "activity-batch-37");
  const view = answered("activity_get", await scenario.core("main").activityGet({ actor: "jobs" }));
  expect(view.groups.flatMap(g => g.changes)).toContainEqual(expect.objectContaining({
    actor: expect.objectContaining({ type: "job" }), summary: expect.stringMatching(/shaman/i),
  }));
});

test.describe("cpt-noter-seq-performance-find-bottleneck", () => {
  test("perf_overview returns measured calls and their bottleneck", async ({ scenario }) => {
    await seed(scenario, "performance-bottleneck");
    const view = answered("perf_overview", await scenario.core("main").perfOverview({ period: "days7" }));
    expect(view.calls_measured).toBeGreaterThan(0);
    expect(view.bottlenecks.flatMap(b => b.example_calls)).not.toHaveLength(0);
  });

  test("perf_call returns the selected bottleneck call and its measured ticks", async ({ scenario }) => {
    await seed(scenario, "performance-bottleneck");
    const core = scenario.core("main");
    const overview = answered("perf_overview", await core.perfOverview({ period: "days7" }));
    const example = overview.bottlenecks.flatMap(b => b.example_calls)[0];
    expect(example).toBeDefined();
    const result = answered("perf_call", await core.perfCall({ call_id: example!.id }));
    expect(result.call.id).toBe(example!.id);
    expect(result.ticks.some(tick => tick.stages.length > 0)).toBe(true);
  });
});

test("cpt-noter-seq-performance-export-brief — perf_brief saves a Markdown brief", async ({ scenario }) => {
  await seed(scenario, "performance-bottleneck");
  const result = answered("perf_brief", await scenario.core("main").perfBrief({ period: "days7", action: { type: "save_file" } }));
  expect(result.path).toMatch(/\.md$/i);
  if (scenario.target === "stdio") expect(await readFile(result.path, "utf8")).toMatch(/^#/m);
});
