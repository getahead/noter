import type { ChangeRow, FakeWorld } from "../../../src/core/bindings";
import { idle, morePastCalls, PAST_CALL } from "../../support/world-presets";
import type { ActivitySeed } from "./activity-m5";

/** Every stored correction has a target. Two later edits must survive a partial batch undo. */
function shamanBatch(w: FakeWorld, edited: boolean) {
  const transcript = w.transcripts.find(t => t.call_id === PAST_CALL)!;
  const sample = transcript.segments[0]!;
  const batch = w.changes.find(c => c.batch_id === "bat_shaman")!;
  w.changes = [];
  for (let i = 0; i < 37; i++) {
    const id = `seg_shaman_${i}`;
    const before = `Restart shuman in span ${i}.`;
    const after = `Restart shaman in span ${i}.`;
    const kept = edited && (i === 5 || i === 17);
    const text = kept ? `Later edit to span ${i}.` : after;
    transcript.segments.push({ ...sample, id, text, t0_ms: 600_000 + i * 10_000, t1_ms: 608_000 + i * 10_000 });
    const row: ChangeRow = { ...batch, id: `chg_shaman_${i}`, batch_size: 1, before, after, entity: { kind: "segment", id, label: after } };
    w.changes.push(row);
    if (kept) w.changes.push({ ...row, id: `chg_later_${i}`, actor: { type: "you" }, batch_id: null, before: after, after: text, at: row.at + 60_000 });
  }
}

export function fakeActivityFixture(w: FakeWorld, name: ActivitySeed) {
  idle(w);
  if (name === "activity-proposals") {
    const term = w.proposals.find(p => p.term === "ostor")!;
    term.title = "Apply term “ostor” to 14 older transcripts · 21 spans";
    const calls = [PAST_CALL, ...morePastCalls(w, 13)];
    const transcript = w.transcripts.find(t => t.call_id === PAST_CALL)!;
    for (const call_id of calls.slice(1)) w.transcripts.push({ ...structuredClone(transcript), call_id, segments: [] });
    const spans = Array.from({ length: 21 }, (_, i) => {
      const call_id = calls[i % calls.length]!;
      const t0_ms = 250_000 + i * 10_000;
      const t1_ms = t0_ms + 4000;
      const before = `Check o-store on node ${i}.`;
      const after = `Check ostor on node ${i}.`;
      w.transcripts.find(t => t.call_id === call_id)!.segments.push({ ...transcript.segments[0]!, id: `seg_ostor_${i}`, call_id, t0_ms, t1_ms, text: before });
      return { call_id, t0_ms, t1_ms, before, after };
    });
    // X-3/C-1 adds these fields to the frozen ProposalRow.
    Object.assign(term, { spans, spans_total: spans.length });
    const original = w.proposals.find(p => p.kind === "close_item")!;
    const later = w.items.find(i => i.id === "itm_replay")!;
    const stale = { ...original, id: "chg_replay", target: { kind: "item" as const, id: later.id, label: later.text },
      title: `Close “${later.text}”`, editor: { type: "you" as const } };
    w.proposals.push(stale);
    later.rev++;
    later.text += " (edited later)";
    w.app.proposals.waiting = w.proposals.length;
    return;
  }
  w.proposals = [];
  w.app.proposals.waiting = 0;
  if (name === "activity-batch-37" || name === "activity-batch-37-edited") {
    const edited = name === "activity-batch-37-edited";
    shamanBatch(w, edited);
    if (edited) {
      const item = w.items.find(i => i.id === "itm_virt")!;
      const e = w.items.find(i => i.closed_by)?.closed_by!;
      const reason = { ...e, source: "bitbucket" as const, reference: "PR #448", summary: "PR #448 merged on 14 Oct" };
      item.status = "closed_by_evidence";
      item.closed_by = reason;
      w.changes.push({ ...w.changes[0]!, id: "chg_closed_448", batch_id: null, actor: { type: "job", job_id: "job_evidence", name: "Evidence collection" },
        entity: { kind: "item", id: item.id, label: item.text }, summary: `Closed “${item.text}”`, field: "status",
        before: "open", after: "closed_by_evidence", evidence: [reason], reason: reason.summary });
    }
    return;
  }
  const evidence = w.jobs.jobs.find(j => j.kind === "evidence_collection")!;
  const run = evidence.last_run!;
  if (name === "activity-failed-evidence") {
    evidence.last_run = { ...run, status: "failed", error: "tracker_unreachable" };
    w.app.proposals.needs_attention = 1;
    // X-3/C-14 adds the evidence CLIs to CliTool.
    Object.assign(w.jobs, { evidence_tools: [{ tool: "bkt", installed: false, supported: false, version: null, path: null }] });
  } else {
    const row = { ...evidence, id: "job_rollup", kind: "metrics_roll_up" as const, name: "Metrics roll-up" };
    row.last_run = { ...run, id: "run_rollup_failed", job_id: row.id, kind: row.kind, name: row.name, status: "failed", error: "internal" };
    w.jobs.jobs.push(row);
    w.performance.roll_up_failed = true;
  }
}
