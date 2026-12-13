import { afterEach, describe, expect, it, vi } from "vitest";

import { dayOf } from "../../i18n/format";
import type { ChangeRow, JobList, ProposalRow } from "../bindings";
import { FakeCore } from "./fake-core";

const cores: FakeCore[] = [];
const core = () => {
  const fake = new FakeCore({ window: "main" });
  cores.push(fake);
  return fake;
};

afterEach(() => {
  cores.splice(0).forEach((fake) => fake.dispose());
  vi.useRealTimers();
});

const page = { cursor: null, limit: null };
type Activity = { day: string; needs_attention: { source_id?: string | null }[]; groups: { run: { job_id: string } | null; changes: ChangeRow[]; total: number }[] };

// X-1: the fake answers Activity, proposals and jobs as the real core will (core-evidence, core-maintenance).
describe("fake core Activity and proposals parity", () => {
  it("reads the day asked and keeps jobs and models apart", async () => {
    const fake = core();
    const anyChange = fake.world.changes[0]!;
    const day = dayOf(anyChange.at, fake.world.app.prefs);
    const model = { ...anyChange, id: "chg_model_1", actor: { type: "model", llm_run_id: "run_m", runtime: "claude_account", model: "m" } } as unknown as ChangeRow;
    fake.world.changes.unshift(model);

    const today = (await fake.invoke("activity_get", { day, actor: "all" })) as Activity;
    const other = (await fake.invoke("activity_get", { day: "2020-01-01", actor: "all" })) as Activity;
    const models = (await fake.invoke("activity_get", { day, actor: "models" })) as Activity;

    expect(today.day).toBe(day);
    expect(today.groups.flatMap((g) => g.changes).map((c) => c.id)).toContain("chg_model_1");
    expect(other.day).toBe("2020-01-01");
    expect(other.groups.flatMap((g) => g.changes)).toEqual([]);
    expect(models.groups.flatMap((g) => g.changes).every((c) => c.actor.type === "model")).toBe(true);
  });

  it("writes a History batch for an accepted proposal, records Dismiss as a rejection, and filters History by batch and by decision", async () => {
    const fake = core();
    const [first, second] = fake.world.proposals as ProposalRow[];

    const dismissed = (await fake.invoke("proposal_decide", { proposal_id: first!.id, rev: first!.rev, decision: "dismiss" })) as { applied: number; status: string };
    expect(dismissed).toMatchObject({ applied: 0, status: "rejected" });

    const accepted = (await fake.invoke("proposal_decide", { proposal_id: second!.id, rev: second!.rev, decision: "accept" })) as { applied: number; batch_id: string | null };
    expect(accepted.batch_id).not.toBeNull();
    const batch = (await fake.invoke("history_list", { target: { type: "all" }, actor: "all", batch_id: accepted.batch_id, page })) as { rows: ChangeRow[] };
    expect(batch.rows.length).toBe(second!.count);
    expect(batch.rows.every((c) => c.batch_id === accepted.batch_id)).toBe(true);
    expect(fake.world.proposals).toEqual([]);

    const decisions = (await fake.invoke("history_list", { target: { type: "all" }, actor: "all", proposal_decisions: true, page })) as { rows: ChangeRow[]; total: number | null };
    const everything = (await fake.invoke("history_list", { target: { type: "all" }, actor: "all", page })) as { total: number | null };
    expect(decisions.rows.length).toBe(second!.count + 2); // the rejection, the accepted records and their Accepted row
    expect(decisions.rows.length).toBeLessThan(everything.total ?? 0);
  });

  it("accepts the proposal with the rule in one call and answers the outcome", async () => {
    const fake = core();
    const term = fake.world.proposals.find((p) => p.term) as ProposalRow;

    const saved = (await fake.invoke("proposal_always_for_term", { proposal_id: term.id, always: true })) as { always_apply: boolean; accepted?: { applied: number; status: string } };

    expect(saved.always_apply).toBe(true);
    expect(saved.accepted).toMatchObject({ status: "applied", applied: term.count });
    expect(fake.world.proposals.find((p) => p.id === term.id)).toBeUndefined();
  });

  it("names the kept changes of a partial undo", async () => {
    const fake = core();
    const item = fake.world.items[0]!;
    const batch = "bat_partial";
    const row = (id: string, after: string) => ({ ...fake.world.changes[0]!, id, batch_id: batch, batch_size: 2, status: "applied", undoable: true, redoable: false, entity: { kind: "item", id: item.id, label: "x" }, field: "text", before: "old", after }) as unknown as ChangeRow;
    fake.world.changes.unshift(row("chg_kept", "edited by hand"), row("chg_undone", item.text));

    const undone = (await fake.invoke("change_undo", { target: { type: "batch", batch_id: batch } })) as { skipped_edited_later: number; skipped_change_ids?: string[] };

    expect(undone.skipped_edited_later).toBe(1);
    expect(undone.skipped_change_ids).toEqual(["chg_kept"]);
  });
});

describe("fake core jobs parity", () => {
  it("lists every job kind the core lists, with its default trigger and battery setting", async () => {
    const fake = core();

    const jobs = ((await fake.invoke("jobs_list", {})) as JobList).jobs;

    const kinds = ["app_update", "model_update", "integrity_check", "index_rebuild", "re_derive", "reconcile_terms", "reconcile_people", "evidence_collection", "source_sync", "metrics_roll_up", "backup", "retention", "post_call"];
    for (const kind of kinds) expect(jobs.map((j) => j.kind)).toContain(kind);
    const row = (kind: string) => jobs.find((j) => j.kind === kind)!;
    expect(row("app_update")).toMatchObject({ trigger: "Startup, then daily", enabled: true, allow_on_battery: false, running: false });
    expect(row("model_update")).toMatchObject({ trigger: "Weekly", enabled: true });
    expect(new Set(jobs.map((j) => j.id)).size).toBe(jobs.length);
  });

  it("refuses to run a job that is switched off and queues nothing", async () => {
    const fake = new FakeCore({ window: "settings" });
    cores.push(fake);
    const retention = ((await fake.invoke("jobs_list", {})) as JobList).jobs.find((j) => j.kind === "retention")!;
    await fake.invoke("job_update", { job_id: retention.id, enabled: false });

    await expect(fake.invoke("job_run_now", { job_id: retention.id })).rejects.toMatchObject({ code: "job_blocked" });

    expect(((await fake.invoke("jobs_list", {})) as JobList).jobs.find((j) => j.id === retention.id)!.running).toBe(false);
  });

  it("pauses a running job while a call is live and goes on when it ends", async () => {
    vi.useFakeTimers();
    const fake = core();
    const jobs = (await fake.invoke("jobs_list", {})) as JobList;
    const job = jobs.jobs.find((j) => j.kind !== "post_call")!;
    fake.world.app.capture.phase = "idle" as never;
    const run = (await fake.invoke("job_run_now", { job_id: job.id })) as { job_run_id: string };
    const status = () => fake.world.jobs.jobs.find((j) => j.id === job.id)!.last_run!;

    await vi.advanceTimersByTimeAsync(300);
    expect(status().status).toBe("running");
    expect(status().progress ?? 0).toBeGreaterThan(0);
    fake.world.app.capture.phase = "recording" as never;
    await vi.advanceTimersByTimeAsync(2000);
    expect(status().status).toBe("paused");
    fake.world.app.capture.phase = "idle" as never;
    await vi.advanceTimersByTimeAsync(2000);

    expect(status().id).toBe(run.job_run_id);
    expect(status().status).toBe("succeeded");
  });
});

// A-3: a batch of one job collapses to one row even when the job has no run in the world (the shaman story).
describe("fake core Activity batches", () => {
  it("collapses the 37 changes of a batch to one row with its size", async () => {
    const fake = core();
    const batch = fake.world.changes.find((c) => c.batch_id === "bat_shaman")!;
    fake.world.changes = Array.from({ length: 37 }, (_, i) => ({ ...batch, id: `chg_s${i}`, batch_size: 1, entity: { ...batch.entity, id: `seg_${i}` } }));

    const day = (await fake.invoke("activity_get", { actor: "jobs", day: null })) as Activity;

    const rows = day.groups.flatMap((g) => g.changes).filter((c) => c.batch_id === "bat_shaman");
    expect(rows).toHaveLength(1);
    expect(rows[0]!.batch_size).toBe(37);
    expect(day.groups).toHaveLength(1);
  });

  it("logs a reopen as the core does: several columns change, so the row carries no before or after text", async () => {
    const fake = core();
    const item = fake.world.items[0]!;
    Object.assign(item, { status: "done", done_at: fake.world.now });

    await fake.invoke("item_reopen", { item_id: item.id, rev: item.rev });

    const row = fake.world.changes.find((c) => c.entity.id === item.id && c.summary.startsWith("Reopened"))!;
    expect(row.after ?? null).toBeNull();
    expect(row.field ?? null).toBeNull();
  });
});

// A-3: undoing a batch of corrected segments restores their words and keeps the ones edited later.
describe("fake core undo of a segment batch", () => {
  it("restores the words, keeps the two edited later and names them", async () => {
    const fake = core();
    const transcript = fake.world.transcripts[0]!;
    const batch = fake.world.changes.find((c) => c.batch_id === "bat_shaman")!;
    fake.world.changes = [];
    for (let i = 0; i < 37; i++) {
      const kept = i === 5 || i === 17;
      const after = `Restart shaman in span ${i}.`;
      transcript.segments.push({ ...transcript.segments[0]!, id: `seg_s${i}`, text: kept ? `Later edit ${i}.` : after, t0_ms: 600_000 + i * 10_000, t1_ms: 608_000 + i * 10_000 });
      const row = { ...batch, id: `chg_s${i}`, batch_size: 1, field: "text", before: `Restart shuman in span ${i}.`, after, entity: { kind: "segment", id: `seg_s${i}`, label: after } } as ChangeRow;
      fake.world.changes.push(row);
      if (kept) fake.world.changes.push({ ...row, id: `chg_later_${i}`, actor: { type: "you" }, batch_id: null, before: after, after: `Later edit ${i}.`, at: row.at + 60_000 } as ChangeRow);
    }

    const r = (await fake.invoke("change_undo", { target: { type: "batch", batch_id: "bat_shaman" } })) as { undone: number; skipped_edited_later: number; skipped_change_ids?: string[] };

    expect(r).toMatchObject({ undone: 35, skipped_edited_later: 2, skipped_change_ids: ["chg_s5", "chg_s17"] });
    const text = (i: number) => transcript.segments.find((s) => s.id === `seg_s${i}`)!.text;
    expect(text(0)).toBe("Restart shuman in span 0.");
    expect(text(5)).toBe("Later edit 5.");
  });
});

// X-2: Performance answers its arguments (core-metrics).
type PerfOverview = import("../bindings").PerfOverview;
type Overview = { calls_measured: number; roll_up_failed: boolean; tiles: { state: string; p95: number | null; calls_needed?: number }[] };
type Tick = { stages: { stage: string; ms: number; budget_ms: number; state: string }[]; number?: number | null; total_ms?: number | null; outcome?: string | null };

describe("fake core Performance parity", () => {
  it("measures the period and scope asked and says how many more calls a tile needs", async () => {
    const fake = core();

    const last = (await fake.invoke("perf_overview", { period: "last_call" })) as Overview;
    const month = (await fake.invoke("perf_overview", { period: "days30" })) as Overview;
    const scoped = (await fake.invoke("perf_overview", { period: "days30", call_type: "planning" })) as Overview;

    expect(last.calls_measured).toBe(1);
    expect(month.calls_measured).toBeGreaterThan(last.calls_measured);
    expect(scoped.calls_measured).toBeLessThanOrEqual(month.calls_measured);
    const thin = (await fake.invoke("perf_overview", { period: "days7", call_type: "no_such_type" })) as Overview;
    expect(thin.calls_measured).toBe(0);
    expect(thin.tiles.every((t) => t.state === "not_enough_data" && t.p95 === null && (t.calls_needed ?? 0) > 0)).toBe(true);
  });

  it("emits the median, trend word, causes, stage p50/p95, 0..1 quality rates, API-key cost and the machine", async () => {
    const fake = core();

    const o = (await fake.invoke("perf_overview", { period: "days30" })) as PerfOverview;

    const tile = o.tiles[0]!;
    expect(tile.p50).toBeGreaterThan(0);
    expect(tile.p50!).toBeLessThan(tile.p95!);
    expect(["better", "steady", "worse"]).toContain(tile.trend_word);
    expect(o.bottlenecks.every((b) => !!b.cause)).toBe(true);
    expect(o.stages!.length).toBeGreaterThan(2);
    expect(o.stages!.every((s) => s.p50_ms! <= s.p95_ms! && s.budget_ms > 0)).toBe(true);
    expect(o.quality!.length).toBeGreaterThan(0);
    expect(o.quality!.every((q) => q.rate === null || (q.rate >= 0 && q.rate <= 1))).toBe(true);
    expect(o.cost_usd).toBeGreaterThan(0);
    expect(o.machine!.chip).not.toBe("");

    const last = (await fake.invoke("perf_overview", { period: "last_call" })) as PerfOverview;
    expect(last.tiles.every((t) => t.trend.length === 0 && t.trend_word == null)).toBe(true);

    const thin = (await fake.invoke("perf_overview", { period: "days7", call_type: "no_such_type" })) as PerfOverview;
    expect(thin.tiles.every((t) => t.p50 == null && t.trend_word == null)).toBe(true);
    expect(thin.stages!.every((s) => s.p95_ms === null)).toBe(true);
    expect(thin.quality!.every((q) => q.rate === null)).toBe(true);
  });

  it("prints the cause of each bottleneck in the brief, in the words of the UI's cause strings", async () => {
    const fake = core();
    Object.assign(fake.world.performance.tiles[0]!, { metric: "answer_card", state: "over", p95: 9.8, target: 9 });
    fake.world.performance.bottlenecks[0] = { ...fake.world.performance.bottlenecks[0]!, stage: "first_token", metrics: ["answer_card"], cause: "slow_first_token" };
    fake.world.performance.bottlenecks.push({ ...fake.world.performance.bottlenecks[0]!, stage: "merge", metrics: [], cause: "slow_merge" });

    const brief = (await fake.invoke("perf_brief", { period: "days7", call_type: null, action: { type: "preview" } })) as { markdown: string };

    expect(brief.markdown).toContain("- Cause: Claude first token after session reset");
    expect(brief.markdown).toContain("- Cause: Merge across agents above budget");
  });

  it("writes a brief preview with the measured sections of the core's brief", async () => {
    const fake = core();
    Object.assign(fake.world.performance.tiles[0]!, { label: "Answer card", p95: 9.8, target: 9, unit: "s", state: "over", trend: [8, 8.5, 9, 9.5, 9.8] });

    const brief = (await fake.invoke("perf_brief", { period: "days7", call_type: null, action: { type: "preview" } })) as { markdown: string; path: string };

    expect(brief.path).toBe("");
    expect(brief.markdown).toMatch(/^# Noter performance brief/m);
    expect(brief.markdown).toContain("## Answer card");
    expect(brief.markdown).toMatch(/Target: 9 s; actual p95: 9\.8 s; state: over/);
    expect(brief.markdown).toMatch(/Trend: worse/);
    expect(brief.markdown).toMatch(/## Stage confirmed_text/);
  });

  it("makes some but not all ticks late for a call over budget and none for the on-budget 1:1 call", async () => {
    const fake = core();
    const over = fake.world.calls[0]!;
    fake.world.calls.push({ ...over, id: "call_1on1_anna" });

    const slow = (await fake.invoke("perf_call", { call_id: over.id })) as { ticks: (Tick & { late: boolean })[] };
    const fine = (await fake.invoke("perf_call", { call_id: "call_1on1_anna" })) as { ticks: (Tick & { late: boolean })[] };

    const late = slow.ticks.filter((t) => t.late);
    expect(late.length).toBeGreaterThan(0);
    expect(late.length).toBeLessThan(slow.ticks.length);
    // A tick is late when one of its stages is over budget; the same first-token numbers as the overview's stage row.
    expect(slow.ticks.every((t) => t.late === t.stages.some((s) => s.state === "over"))).toBe(true);
    expect(fine.ticks.length).toBeGreaterThan(0);
    expect(fine.ticks.some((t) => t.late)).toBe(false);
    const row = ((await fake.invoke("perf_overview", { period: "days7" })) as PerfOverview).stages!.find((s) => s.stage === "first_token")!;
    expect(late[0]!.stages.find((s) => s.stage === "first_token")!.ms).toBe(row.p95_ms);
  });

  it("calls a stage over only above 105 % of its budget and numbers the ticks", async () => {
    const fake = core();
    const call = fake.world.calls[0]!;

    const perf = (await fake.invoke("perf_call", { call_id: call.id })) as { ticks: Tick[] };

    for (const tick of perf.ticks) {
      for (const s of tick.stages) expect(s.state).toBe(s.ms > 1.05 * s.budget_ms ? "over" : s.ms > 0.9 * s.budget_ms ? "near" : "ok");
    }
    expect(perf.ticks.map((t) => t.number)).toEqual(perf.ticks.map((_, i) => i + 1));
    expect(perf.ticks.every((t) => t.total_ms != null && t.outcome != null)).toBe(true);
  });

  it("clears a failed roll-up when the roll-up job succeeds", async () => {
    vi.useFakeTimers();
    const fake = core();
    fake.world.performance.roll_up_failed = true;
    fake.world.app.capture.phase = "idle" as never;
    const job = { ...fake.world.jobs.jobs[0]!, id: "job_metrics", kind: "metrics_roll_up" as const, running: false, last_run: null };
    fake.world.jobs.jobs.push(job);

    await fake.invoke("job_run_now", { job_id: job.id });
    await vi.advanceTimersByTimeAsync(2000);

    expect(((await fake.invoke("perf_overview", { period: "days7" })) as Overview).roll_up_failed).toBe(false);
  });

  it("previews the brief as Markdown for the scope asked and saves only on request", async () => {
    const fake = core();

    const preview = (await fake.invoke("perf_brief", { period: "days7", call_type: "planning", action: { type: "preview" } })) as { path: string; markdown?: string | null };
    const saved = (await fake.invoke("perf_brief", { period: "days7", action: { type: "save_file" } })) as { path: string; markdown?: string | null };

    expect(preview.path).toBe("");
    expect(preview.markdown).toContain("planning");
    expect(preview.markdown).toContain("7");
    expect(saved.path).toContain("Noter improvement brief");
    expect(saved.markdown ?? null).toBeNull();
  });
});

// A-2 asks: a close proposal closes its item as closed_by_evidence, a moved target is a conflict, and the
// glossary the page reads holds the term a proposal is about.
describe("fake core close proposals", () => {
  const closeProposal = (fake: FakeCore) => fake.world.proposals.find((p) => p.kind === "close_item") as ProposalRow;

  it("closes the item by evidence when the proposal is accepted, and refuses when the target is gone", async () => {
    const fake = core();
    const p = closeProposal(fake);
    const item = fake.world.items.find((i) => i.id === p.target.id)!;

    await fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "accept" });

    expect(item.status).toBe("closed_by_evidence");
    expect(item.closed_by).not.toBeNull();
    const second = core();
    const q = closeProposal(second);
    second.world.items = second.world.items.filter((i) => i.id !== q.target.id);
    await expect(second.invoke("proposal_decide", { proposal_id: q.id, rev: q.rev, decision: "accept" })).rejects.toMatchObject({ code: "not_found" });
    expect(second.world.proposals.find((x) => x.id === q.id)).toBeDefined();
  });

  it("answers conflict when the target item moved since the proposal", async () => {
    const fake = core();
    const p = closeProposal(fake);
    const item = fake.world.items.find((i) => i.id === p.target.id)!;
    item.rev += 1;

    await expect(fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "accept" })).rejects.toMatchObject({ code: "conflict" });
    expect(fake.world.proposals.find((x) => x.id === p.id)).toBeDefined();
    expect(item.status).not.toBe("closed_by_evidence");
  });

  it("keeps the term of a term proposal in the glossary with its spoken variants", async () => {
    const fake = core();
    const glossary = (await fake.invoke("glossary_list", {})) as { terms: { term: string; variants_latin: string[] }[] };

    expect(glossary.terms.find((t) => t.term === "ostor")?.variants_latin).toEqual(["o-store", "o store"]);
  });
});

// A-2/A-3 asks: a batch is one collapsed row in Activity, and the counts follow a job retry.
describe("fake core Activity rows and counts", () => {
  it("shows a batch as one row that says how many changes it holds", async () => {
    const fake = core();
    const base = fake.world.changes[0]!;
    const row = (id: string) => ({ ...base, id, batch_id: "bat_collapse", batch_size: 1, actor: { type: "you" } }) as unknown as ChangeRow;
    fake.world.changes.unshift(row("chg_b1"), row("chg_b2"), row("chg_b3"));
    const day = dayOf(base.at, fake.world.app.prefs);

    const activity = (await fake.invoke("activity_get", { day, actor: "all" })) as Activity;

    const rows = activity.groups.flatMap((g) => g.changes).filter((c) => c.batch_id === "bat_collapse");
    expect(rows.length).toBe(1);
    expect(rows[0]!.batch_size).toBe(3);
  });

  it("updates the needs-attention count and publishes it when a failed job is retried", async () => {
    vi.useFakeTimers();
    const fake = core();
    fake.world.app.capture.phase = "idle" as never;
    const job = fake.world.jobs.jobs.find((j) => j.kind !== "post_call")!;
    job.last_run = { ...(job.last_run ?? ({ id: "run_failed", job_id: job.id, kind: job.kind, name: job.name, started_at: 1, counts: [], progress: null } as never)), status: "failed", error: "internal", finished_at: 2 } as never;
    const counts: { needs_attention: number }[] = [];
    await fake.listen("proposals:counts", (p) => void counts.push(p as never));
    fake.world.app.proposals.needs_attention = fake.world.jobs.jobs.filter((j) => j.last_run?.status === "failed").length;
    const before = fake.world.app.proposals.needs_attention;

    await fake.invoke("job_run_now", { job_id: job.id });
    await vi.advanceTimersByTimeAsync(2000);

    expect(before).toBeGreaterThan(0);
    expect(fake.world.app.proposals.needs_attention).toBe(before - 1);
    expect(counts.at(-1)?.needs_attention).toBe(before - 1);
  });
});

// A-2: accepting a term proposal rewrites the transcript words of every span it lists.
describe("fake core accepted term proposals", () => {
  it("rewrites the spans of an accepted proposal to their after text", async () => {
    const fake = core();
    const transcript = fake.world.transcripts.find((t) => t.segments.some((s) => s.pass === "live"))!;
    const segment = transcript.segments.find((s) => s.pass === "live")!;
    const before = segment.text.split(" ")[0]!;
    const proposal = fake.world.proposals.find((p) => p.term) as ProposalRow;
    (proposal as unknown as { spans: unknown[] }).spans = [{ call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms, before, after: "OSTOR" }];
    const read = async () => ((await fake.invoke("transcript_span", { span: { call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms } })) as { segments: { text: string }[] }).segments.map((s) => s.text).join(" ");
    expect(await read()).not.toContain("OSTOR");

    await fake.invoke("proposal_decide", { proposal_id: proposal.id, rev: proposal.rev, decision: "accept" });

    expect(await read()).toContain("OSTOR");
  });

  it("puts the old words back when the acceptance is undone", async () => {
    const fake = core();
    const transcript = fake.world.transcripts.find((t) => t.segments.some((s) => s.pass === "live"))!;
    const segment = transcript.segments.find((s) => s.pass === "live")!;
    const text = segment.text;
    const proposal = fake.world.proposals.find((p) => p.term) as ProposalRow;
    (proposal as unknown as { spans: unknown[] }).spans = [{ call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms, before: text.split(" ")[0], after: "OSTOR" }];
    await fake.invoke("proposal_decide", { proposal_id: proposal.id, rev: proposal.rev, decision: "accept" });
    expect(segment.text).not.toBe(text);
    const row = fake.world.changes.find((c) => c.field === "proposal_decision")!;

    await fake.invoke("change_undo", { target: { type: "change", change_id: row.id } });

    expect(segment.text).toBe(text);
  });

  it("leaves the transcript alone when the proposal is rejected", async () => {
    const fake = core();
    const transcript = fake.world.transcripts.find((t) => t.segments.some((s) => s.pass === "live"))!;
    const segment = transcript.segments.find((s) => s.pass === "live")!;
    const text = segment.text;
    const proposal = fake.world.proposals.find((p) => p.term) as ProposalRow;
    (proposal as unknown as { spans: unknown[] }).spans = [{ call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms, before: text.split(" ")[0], after: "OSTOR" }];

    await fake.invoke("proposal_decide", { proposal_id: proposal.id, rev: proposal.rev, decision: "reject" });

    expect(segment.text).toBe(text);
  });
});

// #1441: noter-mcp's `propose_correction` stages a proposal of kind `correction`; Activity and Today list it
// and the user decides it like any other proposal.
describe("fake core correction proposals", () => {
  const staged = (fake: FakeCore) => {
    const transcript = fake.world.transcripts.find((t) => t.segments.some((s) => s.pass === "live"))!;
    const segment = transcript.segments.find((s) => s.pass === "live")!;
    const before = segment.text.split(" ")[0]!;
    const proposal: ProposalRow = {
      ...fake.world.proposals[0]!,
      id: "chg_correction",
      batch_id: null,
      kind: "correction",
      title: "Proposed a correction to a segment text",
      reason: "Anna said Monday",
      target: { kind: "segment", id: segment.id, label: segment.text },
      count: 1,
      evidence: [],
      term: null,
      spans: [{ call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms, before, after: "Monday" }],
      spans_total: 1,
    };
    fake.world.proposals.unshift(proposal);
    fake.world.app.proposals.waiting = fake.world.proposals.length;
    return { proposal, segment };
  };

  it("lists a correction and filters by its kind", async () => {
    const fake = core();
    const { proposal } = staged(fake);
    const only = (await fake.invoke("proposals_list", { kinds: ["correction"], page })) as { rows: ProposalRow[] };
    expect(only.rows.map((p) => p.id)).toEqual([proposal.id]);
    const others = (await fake.invoke("proposals_list", { kinds: ["close_item"], page })) as { rows: ProposalRow[] };
    expect(others.rows.map((p) => p.id)).not.toContain(proposal.id);
  });

  it("applies an accepted correction to its span and logs the decision; a rejection changes nothing", async () => {
    const fake = core();
    const { proposal, segment } = staged(fake);
    const accepted = (await fake.invoke("proposal_decide", { proposal_id: proposal.id, rev: proposal.rev, decision: "accept" })) as { status: string; applied: number };
    expect(accepted).toMatchObject({ status: "applied", applied: 1 });
    expect(segment.text).toContain("Monday");
    expect(fake.world.proposals.map((p) => p.id)).not.toContain(proposal.id);

    const again = core();
    const second = staged(again);
    const text = second.segment.text;
    const rejected = (await again.invoke("proposal_decide", { proposal_id: second.proposal.id, rev: second.proposal.rev, decision: "reject" })) as { status: string };
    expect(rejected.status).toBe("rejected");
    expect(second.segment.text).toBe(text);
  });
});

// #1588: an undone row says when it was undone ("Undone by you at 10:53"); redo clears it.
// #1588, #1647: change rows are stamped on the world's clock, as the core stamps them on its own (#1663), so a fixture
// day lists them. A redo appends applied rows and the undone originals keep their undo time.
describe("fake core undone-at time", () => {
  it("stamps the change and its undo on the world clock and keeps the undo time through a redo", async () => {
    const fake = core();
    const p = fake.world.proposals.find((x) => x.term) as ProposalRow;
    const outcome = (await fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "accept" })) as { batch_id: string };
    const batch = () => fake.world.changes.filter((c) => c.batch_id === outcome.batch_id);
    const originals = batch();
    expect(originals.every((c) => c.at === fake.world.now && c.undone_at == null)).toBe(true);

    await fake.invoke("change_undo", { target: { type: "batch", batch_id: outcome.batch_id } });
    expect(originals.every((c) => c.status === "undone" && c.undone_at === fake.world.now)).toBe(true);
    const listed = (await fake.invoke("history_list", { target: { type: "all" }, actor: "all", batch_id: outcome.batch_id, page })) as { rows: ChangeRow[] };
    expect(listed.rows.every((c) => c.undone_at === fake.world.now)).toBe(true);

    await fake.invoke("change_redo", { target: { type: "batch", batch_id: outcome.batch_id } });
    expect(originals.every((c) => c.status === "undone" && c.undone_at === fake.world.now)).toBe(true);
    const redone = batch().filter((c) => !originals.includes(c));
    expect(redone).toHaveLength(originals.length);
    expect(redone.every((c) => c.status === "applied" && c.at === fake.world.now && c.undone_at == null)).toBe(true);
  });

  it("stamps an undone decision row on the world clock too", async () => {
    const fake = core();
    const p = fake.world.proposals[0]!;
    await fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "reject" });
    const row = fake.world.changes.find((c) => c.field === "proposal_decision")!;
    await fake.invoke("change_undo", { target: { type: "change", change_id: row.id } });
    expect(row).toMatchObject({ status: "undone", undone_at: fake.world.now });
  });
});

// #1476: decision rows are undoable while applied; undoing a rejection puts the proposal back, undoing an
// acceptance undoes its batch, a second undo says already_undone and a decision cannot be redone.
describe("fake core undo of decision rows", () => {
  const decisionRow = (fake: FakeCore, summary: string) => fake.world.changes.find((c) => c.field === "proposal_decision" && c.summary.startsWith(summary))!;

  it("puts a rejected proposal back, refreshes the counts, and refuses a second undo and a redo", async () => {
    const fake = core();
    const p = fake.world.proposals[0]!;
    const waiting = fake.world.proposals.length;
    const counts: { waiting: number }[] = [];
    await fake.listen("proposals:counts", (c) => void counts.push(c as never));
    await fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "reject" });
    const row = decisionRow(fake, "Rejected");
    expect(row.undoable).toBe(true);
    expect(fake.world.proposals.length).toBe(waiting - 1);

    const undone = (await fake.invoke("change_undo", { target: { type: "change", change_id: row.id } })) as { undone: number };

    expect(undone.undone).toBe(1);
    expect(fake.world.proposals.map((x) => x.id)).toContain(p.id);
    expect(fake.world.app.proposals.waiting).toBe(waiting);
    expect(counts.at(-1)?.waiting).toBe(waiting);
    expect(row.status).toBe("undone");
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: row.id } })).rejects.toMatchObject({ code: "already_undone" });
    await expect(fake.invoke("change_redo", { target: { type: "change", change_id: row.id } })).rejects.toMatchObject({ code: "not_undoable" });
  });

  it("undoes the batch of an accepted proposal from its Accepted row", async () => {
    const fake = core();
    const p = fake.world.proposals.find((x) => x.term) as ProposalRow;
    const outcome = (await fake.invoke("proposal_decide", { proposal_id: p.id, rev: p.rev, decision: "accept" })) as { batch_id: string };
    const row = decisionRow(fake, "Accepted");
    expect(row.undoable).toBe(true);

    await fake.invoke("change_undo", { target: { type: "change", change_id: row.id } })

    expect(fake.world.changes.filter((c) => c.batch_id === outcome.batch_id).every((c) => c.status === "undone")).toBe(true);
    expect(row.status).toBe("undone");
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: row.id } })).rejects.toMatchObject({ code: "already_undone" });
  });

  // #1645: undoing Always for This Term returns to the state before it; deciding again re-applies both.
  it("keeps the saved rule when History already undid the accepted batch", async () => {
    const fake = core();
    const proposal = fake.world.proposals.find((p) => p.term)!;
    const saved = await fake.invoke("proposal_always_for_term", { proposal_id: proposal.id, always: true }) as { accepted: { batch_id: string } };
    const decision = decisionRow(fake, "Accepted");
    await fake.invoke("change_undo", { target: { type: "batch", batch_id: saved.accepted.batch_id } });
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: decision.id } })).rejects.toMatchObject({ code: "already_undone" });
    expect(fake.world.glossary.terms.find((term) => term.term === proposal.term)?.always_apply).toBe(true);
    expect(decision.status).toBe("applied");
  });

  it("reopens a Save Rule batch after a separate History undo and redo", async () => {
    const fake = core();
    const proposal = fake.world.proposals.find((p) => p.term)!;
    const save = () => fake.invoke("proposal_always_for_term", { proposal_id: proposal.id, always: true });
    const batch = { type: "batch" as const, batch_id: proposal.batch_id! };
    await save();
    const decision = decisionRow(fake, "Accepted");
    const first = fake.world.changes.find((row) => row.batch_id === batch.batch_id)!;
    await fake.invoke("change_undo", { target: { type: "change", change_id: first.id } });
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: decision.id } }))
      .rejects.toMatchObject({ code: "conflict" });
    expect(decision.status).toBe("applied");
    await fake.invoke("change_undo", { target: batch });
    await fake.invoke("change_redo", { target: batch });
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: decision.id } }))
      .resolves.toMatchObject({ undone: proposal.count });
    await expect(save()).resolves.toMatchObject({ always_apply: true });
  });

  it("preserves a later transcript edit and restores overlapping Save Rule spans on retry", async () => {
    const fake = core();
    const proposal = fake.world.proposals.find((p) => p.term)!;
    const transcript = fake.world.transcripts[0]!;
    const segment = transcript.segments[0]!;
    segment.text = "Check o-store.";
    const span = { call_id: transcript.call_id, t0_ms: segment.t0_ms, t1_ms: segment.t1_ms };
    Object.assign(proposal, { spans: [
      { ...span, before: "o-store", after: "ostor" },
      { ...span, before: "Check", after: "Verify" },
    ] });
    await fake.invoke("proposal_always_for_term", { proposal_id: proposal.id, always: true });
    expect(segment.text).toBe("Verify ostor.");
    const decision = decisionRow(fake, "Accepted");
    const undo = () => fake.invoke("change_undo", { target: { type: "change", change_id: decision.id } });
    const replaceVerb = (replacement: string) => fake.invoke("transcript_fix_term", {
      call_id: transcript.call_id, segment_id: segment.id, range: { start: 0, end: 6 }, replacement, add_to_glossary: false,
    });
    await replaceVerb("Review");
    await expect(undo()).rejects.toMatchObject({ code: "edited_later" });
    expect(segment.text).toBe("Review ostor.");
    expect(fake.world.glossary.terms.find((term) => term.term === proposal.term)?.always_apply).toBe(true);
    expect(decision.status).toBe("applied");
    await replaceVerb("Verify");
    await undo();
    expect(segment.text).toBe("Check o-store.");
  });

  it("undoes Always for This Term: the rule goes back and the proposal waits again", async () => {
    const fake = core();
    const p = fake.world.proposals.find((x) => x.term) as ProposalRow;
    const term = () => fake.world.glossary.terms.find((t) => t.term === p.term);
    const before = term()?.always_apply ?? false;
    const waiting = fake.world.proposals.length;
    const counts: { waiting: number }[] = [];
    await fake.listen("proposals:counts", (c) => void counts.push(c as never));
    await fake.invoke("proposal_always_for_term", { proposal_id: p.id, always: true });
    const row = decisionRow(fake, "Accepted");

    const undone = await fake.invoke("change_undo", { target: { type: "change", change_id: row.id } });
    expect.soft(undone).toEqual({ undone: p.count, skipped_edited_later: 0, skipped_change_ids: [] });

    expect(term()?.always_apply ?? false).toBe(before);
    expect(fake.world.proposals.map((x) => x.id)).toContain(p.id);
    expect(counts.at(-1)?.waiting).toBe(waiting);
    expect(row.status).toBe("undone");
    const rule = fake.world.changes.find((change) => change.field === "always_apply");
    expect(rule?.undone_at).toBe(fake.world.now);
    const again = (await fake.invoke("proposal_always_for_term", { proposal_id: p.id, always: true })) as { always_apply: boolean };
    expect(again.always_apply).toBe(true);
    expect(fake.world.proposals.map((x) => x.id)).not.toContain(p.id);
    const second = decisionRow(fake, "Accepted");
    await expect(fake.invoke("change_undo", { target: { type: "change", change_id: second.id } }))
      .resolves.toEqual({ undone: p.count, skipped_edited_later: 0, skipped_change_ids: [] });
    expect(term()?.always_apply).toBe(before);
    expect(counts.at(-1)?.waiting).toBe(waiting);
  });
});

// F-4: Add Mapping… opens Settings on Repositories with the key to prefill.
describe("fake core Settings navigation", () => {
  it("passes the key to prefill with the Settings target", async () => {
    const fake = core();
    const heard: unknown[] = [];
    await fake.listen("nav:request", (p) => void heard.push(p));

    await fake.invoke("window_navigate", { target: { type: "settings", pane: "repositories", unmapped_key: "Noter" } });

    expect(heard).toEqual([{ type: "settings", pane: "repositories", unmapped_key: "Noter" }]);
  });

  it("passes the failed source to select with the Settings target", async () => {
    const fake = core();
    const heard: unknown[] = [];
    await fake.listen("nav:request", (p) => void heard.push(p));

    await fake.invoke("window_navigate", { target: { type: "settings", pane: "knowledge_sources", source_id: "src_1" } });

    expect(heard).toEqual([{ type: "settings", pane: "knowledge_sources", source_id: "src_1" }]);
  });
});
