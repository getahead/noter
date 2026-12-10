// M5 command rules written ahead of their features (E-6, M-8, P-6): window scopes, paging and
// filters, typed errors and the omitted-switch rule of the Activity, jobs and Performance commands.
// The fake answers every step; the real core answers `not_implemented` for a later milestone's
// command and `pending()` then stops the test there, so the same file turns into the real check as
// E-1..E-5, M-1 and P-3..P-5 land (docs/features/core/core-evidence.md AC 5, core-maintenance AC 4,
// core-metrics AC 5).
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { CoreError } from "../../src/core/bindings";
import { exercised, isFake } from "../support/core";
import { ok, pending, refused } from "../support/results";
import { openScenario, type Scenario } from "../support/scenario";

let s: Scenario;
beforeEach(() => {
  s = openScenario({ alsoRecord: exercised });
});
afterEach(async () => {
  await s.dispose();
});

const page = { cursor: null, limit: null };
const code = (e: CoreError) => e.code;

describe("Activity and proposals (E-6)", () => {
  it("are Main only", async () => {
    for (const window of ["call-screen", "settings"] as const) {
      const core = s.core(window);
      const list = await core.proposalsList({ kinds: [], page });
      if (!pending(list)) expect(code(refused(list))).toBe("window_not_allowed");
      const activity = await core.activityGet({ day: null, actor: "all" });
      if (!pending(activity)) expect(code(refused(activity))).toBe("window_not_allowed");
    }
  });

  it("pages and filters the proposals", async () => {
    const main = s.core("main");
    const all = await main.proposalsList({ kinds: [], page });
    if (pending(all)) return;
    const rows = ok(all);
    expect(rows.total ?? rows.rows.length).toBeGreaterThanOrEqual(rows.rows.length);
    const one = ok(await main.proposalsList({ kinds: [], page: { cursor: null, limit: 1 } }));
    expect(one.rows.length).toBeLessThanOrEqual(1);
    if ((rows.total ?? 0) > 1) expect(one.next_cursor).not.toBeNull();
    const kind = rows.rows[0]?.kind;
    if (kind) expect(ok(await main.proposalsList({ kinds: [kind], page })).rows.every((p) => p.kind === kind)).toBe(true);
  });

  it("reads the day asked and refuses a decision on a stale or unknown proposal", async () => {
    const main = s.core("main");
    const activity = await main.activityGet({ day: "2020-01-01", actor: "all" });
    if (pending(activity)) return;
    expect(ok(activity).day).toBe("2020-01-01");
    const missing = await main.proposalDecide({ proposal_id: "chg_missing", rev: 1, decision: "accept" });
    if (pending(missing)) return;
    expect(code(refused(missing))).toBe("not_found");
    const first = ok(await main.proposalsList({ kinds: [], page })).rows[0];
    if (!first) return;
    const stale = refused(await main.proposalDecide({ proposal_id: first.id, rev: first.rev + 99, decision: "accept" }));
    expect(code(stale)).toBe("conflict");
  });

  it("Dismiss takes a proposal off the list and is recorded as a rejection", async () => {
    const main = s.core("main");
    const first = ok(await main.proposalsList({ kinds: [], page })).rows[0];
    if (!first) return;
    const decided = await main.proposalDecide({ proposal_id: first.id, rev: first.rev, decision: "dismiss" });
    if (pending(decided)) return;
    expect(ok(decided).status).toBe("rejected");
    expect(ok(await main.proposalsList({ kinds: [], page })).rows.map((p) => p.id)).not.toContain(first.id);
    const decisions = await main.historyList({ target: { type: "all" }, actor: "all", proposal_decisions: true, page });
    if (pending(decisions)) return;
    expect(ok(decisions).rows.length).toBeGreaterThan(0);
  });
});

describe("Correction proposals (#1441)", () => {
  // noter-mcp's `propose_correction` stages a change of kind `correction` on a segment's text.
  const stage = (w: Parameters<Parameters<Scenario["change"]>[0]>[0]) => {
    const transcript = w.transcripts.find((t) => t.segments.length > 0)!;
    const segment = transcript.segments[0]!;
    w.proposals.unshift({
      ...w.proposals[0]!,
      id: "chg_correction",
      batch_id: null,
      kind: "correction",
      title: "Proposed a correction to a segment text",
      reason: "Anna said Monday",
      target: { kind: "segment", id: segment.id, label: segment.text },
      count: 1,
      evidence: [],
      term: null,
      spans: [{ call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms, before: segment.text.split(" ")[0]!, after: "Monday" }],
      spans_total: 1,
    });
  };

  it("are listed under their kind and decided like any proposal", async () => {
    const main = s.core("main");
    // Every core takes the kind as a filter and answers only rows of it.
    const filtered = await main.proposalsList({ kinds: ["correction"], page });
    if (pending(filtered)) return;
    expect(ok(filtered).rows.every((p) => p.kind === "correction")).toBe(true);
    // The real core's harness refuses a proposals slice in world_set until #1462, and its list
    // skips this kind until the core follow-up #1486; the fake seeds, lists and decides it today.
    if (s.target !== "fake") return;
    await s.change(stage);
    const row = ok(await main.proposalsList({ kinds: ["correction"], page })).rows[0];
    expect(row).toMatchObject({ id: "chg_correction", kind: "correction" });
    expect(ok(await main.proposalsList({ kinds: ["close_item"], page })).rows.map((p) => p.id)).not.toContain(row!.id);
    const decided = ok(await main.proposalDecide({ proposal_id: row!.id, rev: row!.rev, decision: "reject" }));
    expect(decided.status).toBe("rejected");
    expect(ok(await main.proposalsList({ kinds: ["correction"], page })).rows).toEqual([]);
  });
});

describe("Maintenance jobs (M-8)", () => {
  it("are Settings and Main, and only Settings edits a job", async () => {
    for (const window of ["settings", "main"] as const) ok(await s.core(window).jobsList({}));
    const screen = s.core("call-screen");
    expect(code(refused(await screen.jobsList({})))).toBe("window_not_allowed");
    const job = ok(await s.core("settings").jobsList({})).jobs[0];
    expect(code(refused(await s.core("main").jobUpdate({ job_id: job.id })))).toBe("window_not_allowed");
  });

  it("keeps the switches a job update leaves out and refuses an unknown job", async () => {
    const settings = s.core("settings");
    const before = ok(await settings.jobsList({})).jobs[0];
    const after = ok(await settings.jobUpdate({ job_id: before.id, enabled: !before.enabled })).jobs.find((j) => j.id === before.id)!;
    expect(after.enabled).toBe(!before.enabled);
    expect(after.allow_on_battery).toBe(before.allow_on_battery);
    expect(code(refused(await settings.jobUpdate({ job_id: "job_missing" })))).toBe("not_found");
    expect(code(refused(await settings.jobRunNow({ job_id: "job_missing" })))).toBe("not_found");
  });

  // The fake world lists only some job kinds; this one is the real core's check.
  it.skipIf(isFake)("lists the nightly jobs of recovery, retention and updates and refuses to run one that is switched off", async () => {
    const settings = s.core("settings");
    const jobs = ok(await settings.jobsList({})).jobs;
    for (const kind of ["app_update", "model_update", "integrity_check", "backup", "retention"]) {
      expect(jobs.map((j) => j.kind)).toContain(kind);
    }
    const retention = jobs.find((j) => j.kind === "retention")!;
    const off = ok(await settings.jobUpdate({ job_id: retention.id, enabled: false })).jobs.find((j) => j.id === retention.id)!;
    expect(off.enabled).toBe(false);
    expect(code(refused(await settings.jobRunNow({ job_id: retention.id })))).toBe("job_blocked");
    // Nothing was queued by the refusal.
    expect(ok(await settings.jobsList({})).jobs.find((j) => j.id === retention.id)!.running).toBe(false);
  });
});

describe("Performance (P-6, still draft)", () => {
  it("is Main only and unknown calls are not_found", async () => {
    const screen = s.core("call-screen");
    const overview = await screen.perfOverview({ period: "days7" });
    if (!pending(overview)) expect(code(refused(overview))).toBe("window_not_allowed");
    const call = await screen.perfCall({ call_id: "call_missing" });
    if (!pending(call)) expect(code(refused(call))).toBe("window_not_allowed");
    const missing = await s.core("main").perfCall({ call_id: "call_missing" });
    if (pending(missing)) return;
    expect(code(refused(missing))).toBe("not_found");
  });

  it("answers each period and previews the brief without saving", async () => {
    const main = s.core("main");
    for (const period of ["last_call", "days7", "days30"] as const) {
      const overview = await main.perfOverview({ period });
      if (pending(overview)) return;
      expect(ok(overview).tiles.length).toBeGreaterThan(0);
    }
    const brief = await main.perfBrief({ period: "days7", action: { type: "preview" } });
    if (pending(brief)) return;
    expect(ok(brief).markdown?.length).toBeGreaterThan(0);
  });
});
