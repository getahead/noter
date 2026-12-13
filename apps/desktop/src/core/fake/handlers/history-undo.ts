import { dayOf } from "../../../i18n/format";
import * as Core from "../fake-core";
import { coreError } from "../fake-core";
import * as shared from "./shared";
import type { ChangeRow, JobRunRow, ProposalDecision, ProposalRow, SegmentView, SpanDelta } from "../../bindings";
import type { World } from "../fake-core";

/** The change reason that marks a row as a proposal decision (`HistoryListArgs.proposal_decisions`). */
const DECISION_REASON = "proposal_decision";
const DECISION_FIELD = "proposal_decision";
const MAX_ACCEPTED_ROWS = 200;

type SavedWord = { call_id: string; t0_ms: number; text: string; segment_id?: string };

function spanSegments(world: World, span: SpanDelta) {
  return world.transcripts.find((t) => t.call_id === span.call_id)?.segments.filter((s) => s.t1_ms > span.t0_ms && s.t0_ms < span.t1_ms) ?? [];
}

function acceptedText(text: string, span: SpanDelta, index: number) {
  return text.includes(span.before) ? text.replace(span.before, span.after) : index === 0 ? `${span.after} ${text}` : text;
}

// Reconstruct the accepted text from the decision's snapshots, including older snapshots without segment IDs.
function savedRuleWords(world: World, proposal: ProposalRow, words: SavedWord[]): SavedWord[] {
  const segments = new Map<SegmentView, { before: string; after: string }>();
  let next = 0;
  for (const span of proposal.spans ?? []) {
    for (const [i, segment] of spanSegments(world, span).entries()) {
      const word = words[next++];
      if (!word || word.call_id !== span.call_id || word.t0_ms !== segment.t0_ms || (word.segment_id && word.segment_id !== segment.id)) throw coreError("edited_later");
      const previous = segments.get(segment);
      if (previous && previous.after !== word.text) throw coreError("edited_later");
      segments.set(segment, { before: previous?.before ?? word.text, after: acceptedText(word.text, span, i) });
    }
  }
  const changed = [...segments].filter(([, text]) => text.after !== text.before);
  if (next !== words.length || changed.some(([seg, text]) => seg.text !== text.after)) throw coreError("edited_later");
  return changed.map(([seg, text]) => ({ call_id: seg.call_id, segment_id: seg.id, t0_ms: seg.t0_ms, text: text.before }));
}

// @cpt-flow:cpt-noter-flow-core-evidence-proposals-undo:p1
function undoDecision(world: World, row: ChangeRow, emit: Core.HandlerCtx<"change_undo">["emit"], fake: Core.FakeCore, publish: Core.HandlerCtx<"change_undo">["publish"]) {
  const saved = JSON.parse(row.before ?? "{}") as Partial<ProposalRow> & { batch_id?: string; words?: SavedWord[]; rule_change_id?: string; proposal?: ProposalRow };
  let undone = 1;
  if (row.after === "rejected") {
    if (!world.proposals.some((p) => p.id === saved.id)) world.proposals.unshift(saved as ProposalRow);
    world.app.proposals.waiting = world.proposals.length;
    publish("proposals:counts");
  } else {
    let batch = world.changes.filter((c) => c.batch_id && c.batch_id === saved.batch_id && c.status !== "undone");
    const ruleRoot = world.changes.find((c) => c.id === saved.rule_change_id);
    const rule = ruleRoot && shared.latestOf(world, ruleRoot);
    let words = saved.words ?? [];
    if (saved.rule_change_id) {
      if (!ruleRoot || !rule || !saved.proposal) throw coreError("not_found");
      // Each Save writes its accepted rows between its rule and decision. Repeated saves reuse the batch ID.
      const roots = world.changes.slice(world.changes.indexOf(row) + 1, world.changes.indexOf(ruleRoot));
      if (roots.length !== Math.min(saved.proposal.count, MAX_ACCEPTED_ROWS) || roots.some((r) => r.batch_id !== saved.batch_id)) throw coreError("conflict");
      batch = roots.map((r) => shared.latestOf(world, r));
      if (rule.status === "undone" || batch.every((r) => r.status === "undone")) throw coreError("already_undone");
      if (batch.some((r) => r.status !== "applied")) throw coreError("conflict");
      words = savedRuleWords(world, saved.proposal, words);
      const term = world.glossary.terms.find((t) => t.id === rule.entity.id);
      if (!term || String(term.always_apply) !== rule.after || batch.some((r) => shared.editedLater(world, r))) throw coreError("edited_later");
    }
    batch.forEach((r) => Object.assign(r, { status: "undone", undoable: false, redoable: false, undone_at: world.now }));
    shared.replayChanges(world, batch, "before", emit, fake);
    undone = rule ? batch.length : 1 + batch.length;
    // The words the accept rewrote come back as they were.
    for (const w of words) {
      const seg = world.transcripts.find((t) => t.call_id === w.call_id)?.segments.find((x) => w.segment_id ? x.id === w.segment_id : x.t0_ms === w.t0_ms);
      if (seg) {
        seg.text = w.text;
        fake.push("transcript_subscribe", { event: { type: "segments_updated", segments: [seg] } });
      }
    }
    // #1645: Always for This Term returns to the state before it: its rule row goes back and the proposal waits again.
    if (rule && saved.proposal) {
      Object.assign(rule, { status: "undone", undoable: false, redoable: false, undone_at: world.now });
      shared.replayChanges(world, [rule], "before", emit, fake);
      if (!world.proposals.some((p) => p.id === saved.proposal!.id)) world.proposals.unshift(saved.proposal);
      world.app.proposals.waiting = world.proposals.length;
      publish("proposals:counts");
    }
  }
  Object.assign(row, { status: "undone", undoable: false, redoable: false, undone_at: world.now });
  return { undone, skipped_edited_later: 0, skipped_change_ids: [] };
}

function decideProposal(fake: Core.FakeCore, world: World, p: ProposalRow, decision: ProposalDecision, emit: Core.HandlerCtx<"proposal_decide">["emit"], rule?: string) {
  if (decision === "accept" && p.kind === "close_item") {
    // Guarded apply, all or nothing: a missing target or one edited since (its rev moved) refuses and keeps the proposal.
    const item = world.items.find((i) => i.id === p.target.id);
    if (!item) throw coreError("not_found", "the item is gone");
    if (item.rev !== p.rev) throw coreError("conflict", "the item changed since", { type: "conflict", current_rev: item.rev });
    Object.assign(shared.bump(item), { status: "closed_by_evidence", done_at: shared.now(), closed_by: p.evidence[0] ?? null });
    emit("entity:changed", { type: "item", item });
  }
  // Accepting writes the proposal's words into the transcript: each span's segments read `after` where they read `before`
  // (or read `after` alone when the old words are not there); the decision row keeps the old words for its undo.
  const words: SavedWord[] = [];
  if (decision === "accept") {
    for (const span of p.spans ?? []) {
      const segments = spanSegments(world, span);
      segments.forEach((s) => words.push({ call_id: span.call_id, t0_ms: s.t0_ms, text: s.text, ...(rule && { segment_id: s.id }) }));
      segments.forEach((s, i) => (s.text = acceptedText(s.text, span, i)));
      if (segments.length) fake.push("transcript_subscribe", { event: { type: "segments_updated", segments } });
    }
  }
  world.proposals = world.proposals.filter((x) => x.id !== p.id);
  world.app.proposals.waiting = world.proposals.length;
  // Accept writes one row per record, Reject and Dismiss one rejection row (the core stores a dismissal as a
  // rejection); the rows carry the decision marker the Proposals filter reads, never an English summary.
  const batch_id = p.batch_id ?? shared.nextId(fake, "bat");
  const accepted = decision === "accept";
  // The records an accept changed are its batch; the decision itself is one more row, undoable while applied: a rejection
  // keeps the proposal to put back, an acceptance the batch it wrote. It is not part of the batch and cannot be redone.
  if (accepted) for (let i = 0; i < Math.min(p.count, MAX_ACCEPTED_ROWS); i++) shared.logChange(fake, world, { entity: p.target, summary: p.title, reason: DECISION_REASON, undoable: true, batch_id });
  shared.logChange(fake, world, { entity: p.target, summary: `${accepted ? "Accepted" : "Rejected"}: ${p.title}`, reason: DECISION_REASON, field: DECISION_FIELD, before: JSON.stringify(accepted ? { batch_id, words, ...(rule ? { rule_change_id: rule, proposal: p } : {}) } : p), after: accepted ? "accepted" : "rejected", undoable: true });
  const rows = world.changes.filter((c) => c.batch_id === batch_id);
  rows.forEach((r) => (r.batch_size = rows.length));
  const status = accepted ? ("applied" as const) : ("rejected" as const);
  return { proposal: p, status, applied: decision === "accept" ? p.count : 0, batch_id };
}

export function historyHandlers(fake: Core.FakeCore): Core.Handlers {
  const newId = (prefix: string) => shared.nextId(fake, prefix);
  return {
  // ── History and undo ─────────────────────────────────────────────────
  history_list: (a, { world }) => {
    const t = a.target;
    const rows = world.changes.filter(
      (c) =>
        (t.type === "all" || (t.type === "item" && c.entity.id === t.item_id) || (t.type === "call" && c.entity.id === t.call_id) || (t.type === "person" && c.entity.id === t.person_id)) &&
        (a.actor === "all" || (a.actor === "you" && c.actor.type === "you") || (a.actor === "jobs" && c.actor.type === "job") || (a.actor === "models" && c.actor.type === "model")) &&
        (!a.job_id || (c.actor.type === "job" && c.actor.job_id === a.job_id)) &&
        (!a.batch_id || c.batch_id === a.batch_id) &&
        (!a.proposal_decisions || c.reason === DECISION_REASON),
    );
    return shared.pageRows(a.page, shared.historyRows(world, rows));
  },
  change_undo: (a, { world, emit, fake, publish }) => {
    // Each change of the handle acts through the newest row of its chain.
    const rows = shared.rootsOf(world, a.target).map((r) => shared.latestOf(world, r));
    if (!rows.length) throw coreError("not_found");
    const open = rows.filter((r) => r.status !== "undone");
    if (!open.length) throw coreError("already_undone");
    const decision = open.find((r) => r.field === DECISION_FIELD);
    if (decision) return undoDecision(world, decision, emit, fake, publish);
    if (open.some((r) => !r.undoable)) throw coreError("not_undoable");
    // Rows edited later keep their value and are counted; the rest are undone.
    const undo = open.filter((r) => !shared.editedLater(world, r));
    if (!undo.length) throw coreError("edited_later");
    undo.forEach((r) => Object.assign(r, { status: "undone", undoable: false, redoable: true, undone_at: world.now }));
    shared.replayChanges(world, undo, "before", emit, fake);
    const kept = open.filter((r) => !undo.includes(r));
    return { undone: undo.reduce((n, r) => n + r.batch_size, 0), skipped_edited_later: kept.length, skipped_change_ids: kept.map((r) => r.id) };
  },
  // Redo by target, at any time, while the rows were not edited later; appends new change rows and the undone
  // originals keep their undo time (#1647).
  change_redo: (a, { world, emit, fake }) => {
    const rows = shared.rootsOf(world, a.target).map((r) => shared.latestOf(world, r));
    if (!rows.length) throw coreError("not_found");
    if (rows.some((r) => r.field === DECISION_FIELD)) throw coreError("not_undoable", "a decision cannot be redone");
    // After a partial undo the rows edited later are still applied: redo the undone ones.
    const undone = rows.filter((r) => r.status === "undone");
    if (!undone.length) throw coreError("not_undone");
    const redoable = undone.filter((r) => r.redoable && (!shared.isSpeakerChange(r) || shared.namingStateIs(world, r.before!)));
    if (!redoable.length) {
      if (undone.every(shared.isSpeakerChange)) {
        const partial = undone.length === 1 ? shared.replaySpeakerChangeAroundEditedSections(world, undone[0]!, emit) : null;
        if (partial) {
          undone.forEach((r) => shared.appendRedo(fake, world, r));
          return { undone: partial.undone, skipped_edited_later: partial.skipped };
        }
        return { undone: 0, skipped_edited_later: undone.length };
      }
      throw coreError("edited_later");
    }
    shared.replayChanges(world, redoable, "after", emit, fake);
    redoable.forEach((r) => shared.appendRedo(fake, world, r));
    const kept = undone.filter((r) => !redoable.includes(r));
    return { undone: redoable.reduce((n, r) => n + r.batch_size, 0), skipped_edited_later: kept.length, skipped_change_ids: kept.map((r) => r.id) };
  },
  proposals_list: (a, { world }) => {
    const rows = world.proposals.filter((p) => !a.kinds.length || a.kinds.includes(p.kind));
    return shared.pageRows(a.page, rows);
  },
  // A decision removes the proposal from the list. Accept and Reject write History rows (one batch,
  // `count` rows for an accept so Activity can say "Show 14 changes"); Dismiss writes none.
  proposal_decide: (a, { world, publish, emit }) => {
    const p = world.proposals.find((x) => x.id === a.proposal_id);
    if (!p) throw coreError("not_found");
    shared.checkRev(p.rev, a.rev);
    const outcome = decideProposal(fake, world, p, a.decision, emit);
    publish("proposals:counts");
    return outcome;
  },
  // Saves the rule and accepts the proposal in one call (atomic): the term carries the outcome.
  proposal_always_for_term: (a, { world, publish, emit }) => {
    const p = world.proposals.find((x) => x.id === a.proposal_id);
    if (!p) throw coreError("not_found");
    if (!p.term) throw coreError("invalid_input", "not a term proposal", { type: "validation", field: "proposal_id", rule: "invalid_format" });
    let term = world.glossary.terms.find((t) => t.term === p.term);
    if (!term) {
      term = { id: newId("gls"), rev: 1, term: p.term, variants_latin: [], variants_cyrillic: [], spoken_forms: [], lang: null, always_apply: false, added_from: null };
      world.glossary.terms.push(term);
    }
    // The rule is its own change row, which undoing the decision replays (#1645).
    const rule = shared.logChange(fake, world, { entity: { kind: "glossary", id: term.id, label: term.term }, summary: "Saved the rule for the term", field: "always_apply", before: String(term.always_apply), after: String(a.always) });
    term.always_apply = a.always;
    term.rev += 1;
    const accepted = decideProposal(fake, world, p, "accept", emit, rule);
    publish("proposals:counts");
    return { ...term, accepted };
  },
  // The scope is checked before the (absent) save panel, as the core does; a cancelled panel is `failNext(…, "cancelled")`.
  history_export: (a, { world }) => {
    const s = a.scope;
    if (s.type === "call") shared.call(world, s.call_id);
    if (s.type === "period") {
      const day = (d: string, field: string) => {
        if (!/^\d{4}-\d{2}-\d{2}$/.test(d) || Number.isNaN(Date.parse(d))) throw coreError("invalid_input", field, { type: "validation", field, rule: "invalid_format" });
        return d;
      };
      if (day(s.from, "scope.from") > day(s.to, "scope.to")) throw coreError("invalid_input", "scope.to", { type: "validation", field: "scope.to", rule: "out_of_range" });
    }
    return { path: `~/Downloads/Noter log ${s.type}.${a.format === "json" ? "json" : "md"}`, files: 1 };
  },
  // The day asked (local, `null` = today), the actor filter as History has it, a group per job run.
  activity_get: (a, { world }) => {
    const day = a.day ?? dayOf(world.now, world.app.prefs);
    const kind = (c: ChangeRow) => (c.actor.type === "you" ? "you" : c.actor.type === "job" ? "jobs" : "models");
    const rows = world.changes.filter((c) => dayOf(c.at, world.app.prefs) === day && (a.actor === "all" || kind(c) === a.actor));
    const groups: { run: JobRunRow | null; changes: ChangeRow[]; total: number }[] = [];
    // One group per job, or per actor kind for people and models; a job the world has no run for still groups by its id.
    const byKey = new Map<string, (typeof groups)[number]>();
    for (const c of rows) {
      const jobId = c.actor.type === "job" ? c.actor.job_id : null;
      const key = jobId ? `job:${jobId}` : c.actor.type;
      const group = byKey.get(key);
      if (group) group.changes.push(c);
      else {
        const made = { run: jobId ? (world.jobs.jobs.find((j) => j.id === jobId)?.last_run ?? null) : null, changes: [c], total: 0 };
        byKey.set(key, made);
        groups.push(made);
      }
    }
    // A batch is one collapsed row that says how many changes it holds ("Show 43 changes").
    groups.forEach((g) => {
      g.total = g.changes.length;
      const seen = new Map<string, number>();
      g.changes.forEach((c) => c.batch_id && seen.set(c.batch_id, (seen.get(c.batch_id) ?? 0) + 1));
      g.changes = g.changes.filter((c, i) => !c.batch_id || g.changes.findIndex((o) => o.batch_id === c.batch_id) === i).map((c) => (c.batch_id ? { ...c, batch_size: Math.max(c.batch_size, seen.get(c.batch_id)!) } : c));
    });
    return {
      day,
      needs_attention: world.jobs.jobs.flatMap((j) => (j.last_run?.status === "failed" ? [{ ...j.last_run, source_id: j.kind === "source_sync" ? (world.sources.sources[0]?.id ?? null) : null }] : [])),
      proposals: world.proposals,
      groups,
    };
  },

  };
}
