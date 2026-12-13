// Default handlers of the fake core: one per command of the contract. They implement the
// contract's behaviour rules (rev checks, wanted-state commands, snapshot then stream, undo
// and redo by target, versions on whole-state events, the capture rules of the 17 Oct review)
// over the fixture world, so screens can be built against realistic responses. Stories
// override per test with `new FakeCore({ handlers: { … } })`, `failNext` or `setWorld`.

import type {
  AgentStatus,
  AgentView,
  RuntimeChoice,
  AskAnswer,
  CallRef,
  CallRow,
  CaptureState,
  CardEvent,
  CardView,
  ChangeId,
  ChangeRow,
  CopilotStatus,
  HandoffView,
  ItemView,
  JobRow,
  OutputSection,
  PersonRow,
  Rev,
  SegmentView,
  SourceRow,
  SpeakerLabel,
  SpeakerView,
  TimestampMs,
  TopicRow,
  UndoTarget,
  TodayView,
  UpcomingCall,
} from "../../bindings";
import { coreError, type FakeCore, type HandlerCtx, type World } from "../fake-core";

export const nextId = (fake: FakeCore, prefix: string) => `${prefix}_fake_${++fake.handlerState.counter}`;
export const now = (): TimestampMs => Date.now();
export const ack = {};
export const MIN = 60_000;

export function must<T extends { id: string }>(rows: readonly T[], id: string, kind: string): T {
  const row = rows.find((candidate) => candidate.id === id);
  if (!row) throw coreError("not_found", `${kind} ${id}`);
  return row;
}

export function personRef(person: Pick<PersonRow, "id" | "display_name" | "short_name" | "initials" | "is_you">) {
  return { id: person.id, display_name: person.display_name, short_name: person.short_name, initials: person.initials, is_you: person.is_you };
}

export function pageRows<T>(page: { cursor?: string | null; limit?: number | null } | undefined, rows: T[]) {
  const limit = Math.min(500, Math.max(1, page?.limit ?? 100));
  const start = page?.cursor == null ? 0 : Number(page.cursor);
  if (!Number.isSafeInteger(start) || start < 0) return { rows: [], next_cursor: null, total: rows.length };
  const slice = rows.slice(start, start + limit);
  return { rows: slice, next_cursor: start + limit < rows.length ? String(start + limit) : null, total: rows.length };
}

// ── helpers ──────────────────────────────────────────────────────────────

export const speakerName = (label: SpeakerLabel): string => label.type === "person" ? label.person.display_name : label.type === "you" ? "You" : label.type === "unnamed" ? `Speaker ${label.n}` : "Guest";

export function speakerLists(world: World, callId: string): SpeakerView[][] {
  return [
    world.transcripts.find((x) => x.call_id === callId)?.speakers,
    world.call_details.find((x) => x.call.id === callId)?.speakers,
  ].filter((list): list is SpeakerView[] => !!list);
}

// @cpt-algo:cpt-noter-algo-core-speakers-audio-correct:p1
export function namedSections(world: World, callId: string, names: [string, string][]): OutputSection[] {
  const replacements = new Map(names.filter(([old, name]) => old && old !== name).map(([old, name]) => [old.replaceAll("<", "&lt;"), name]));
  if (!replacements.size) return [];
  const escaped = [...replacements.keys()].map((name) => name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const pattern = new RegExp(`(?<![\\p{L}\\p{N}_])(?:${escaped.join("|")})(?![\\p{L}\\p{N}_])`, "gu");
  const changed: OutputSection[] = [];
  for (const section of world.outputs.find((o) => o.call_id === callId)?.sections ?? []) {
    if (!section.body_md || !section.writer || section.writer.generated_at > now()) continue;
    const body = section.body_md.replace(pattern, (old) => replacements.get(old)!.replaceAll("<", "&lt;"));
    if (body === section.body_md) continue;
    versionsOf(section).push({ body_md: body, kind: "user_edit" });
    section.body_md = body;
    section.names_updated = true;
    section.rev = (section.rev ?? 0) + 1;
    section.version_count += 1;
    changed.push(section);
  }
  return changed;
}

export function findItem(world: World, id: string): ItemView {
  return must(world.items, id, "item");
}

export function checkRev(current: Rev, sent: Rev): void {
  if (current !== sent) throw coreError("conflict", "rev is stale", { type: "conflict", current_rev: current });
}

export function blankItem(fake: FakeCore, call: CallRow, overrides: Partial<ItemView>): ItemView {
  return {
    id: nextId(fake, "itm"), rev: 1, call: callRef(call), kind: "action_item", text: "",
    lang: call.languages[0] ?? "en", owner: null, due: null, status: "open", review: "accepted",
    created_by: "user", topic: null, is_engineering: false, linked_issue: null, spans: [], handoff: null,
    closed_by: null, done_at: null, owed: "to_you", carried_from: null, edited: false, ...overrides,
  };
}

export type AskRun = { subscription: string; thread: string; question: string; scope: World["ask_threads"][number]["scope"]; text: string; citations: AskAnswer["citations"]; timers: ReturnType<typeof setTimeout>[] };
export const askRuns = new WeakMap<FakeCore, Map<string, AskRun>>();

export type ChangeInput = Pick<ChangeRow, "entity" | "summary"> & Partial<Pick<ChangeRow, "actor" | "field" | "before" | "after" | "reason" | "undoable" | "batch_id">>;

export function logChange(fake: FakeCore, world: World, row: ChangeInput): ChangeId {
  const id = nextId(fake, "chg");
  // A later edit of the same field blocks the redo of an undone change (`edited_later`).
  world.changes.forEach((c) => c.status === "undone" && c.entity.id === row.entity.id && c.field === (row.field ?? null) && (c.redoable = false));
  world.changes.unshift({
    actor: { type: "you" },
    field: null,
    before: null,
    after: null,
    reason: null,
    undoable: true,
    batch_id: null,
    ...row,
    id,
    // The world's clock, as the core stamps change rows on its own (#1663): a fixture day lists them.
    at: world.now,
    batch_size: 1,
    evidence: [],
    confidence: null,
    status: "applied",
    redoable: false,
  });
  return id;
}

export function bump(item: ItemView): ItemView {
  item.rev = item.rev + 1;
  return item;
}

/**
 * A redo row's original, as the core's `redo_of` (#1647): a redo appends an applied row and the original stays undone.
 * The contract does not carry the link, so the fake keeps it beside the rows.
 */
const redoOf = new WeakMap<ChangeRow, ChangeRow>();
export const rootOf = (row: ChangeRow): ChangeRow => redoOf.get(row) ?? row;
/** The newest row of a change's chain (`world.changes` is newest first): its status is the change's state. */
export const latestOf = (world: World, root: ChangeRow): ChangeRow => world.changes.find((c) => c === root || redoOf.get(c) === root) ?? root;

/** The chain roots a handle names: the change's own, or a batch's original rows. */
export function rootsOf(world: World, target: UndoTarget): ChangeRow[] {
  if (target.type === "batch") return world.changes.filter((c) => c.batch_id === target.batch_id && !redoOf.has(c));
  const row = world.changes.find((c) => c.id === target.change_id);
  return row ? [rootOf(row)] : [];
}

/** Redoes an undone row: a new applied row with its summary, actor and batch, linked to the chain's original. */
export function appendRedo(fake: FakeCore, world: World, row: ChangeRow): void {
  row.redoable = false;
  const { entity, summary, actor, reason, field, before, after, batch_id } = row;
  logChange(fake, world, { entity, summary, actor, reason, field, before, after, batch_id, undoable: true });
  const redo = world.changes[0]!;
  Object.assign(redo, { batch_size: row.batch_size, evidence: row.evidence, confidence: row.confidence });
  redoOf.set(redo, rootOf(row));
}

// @cpt-flow:cpt-noter-flow-core-history-undo-read:p1
export function historyRows(world: World, rows: ChangeRow[]): ChangeRow[] {
  return rows.map((r) => {
    // Every row of a chain reads whether the change can be redone from its newest row, as the core does.
    const latest = latestOf(world, rootOf(r));
    const row = latest === r ? r : { ...r, redoable: latest.status === "undone" && latest.redoable };
    // Fixture rows can already summarize a batch; new batches have one stored row per item, redo rows not counted.
    return row.batch_id ? { ...row, batch_size: Math.max(row.batch_size, world.changes.filter((c) => c.batch_id === row.batch_id && !redoOf.has(c)).length) } : row;
  });
}

export function namingState(world: World, callId: string) {
  const transcript = world.transcripts.find((t) => t.call_id === callId);
  const speakers = (transcript ?? world.call_details.find((d) => d.call.id === callId))?.speakers ?? [];
  const segments = transcript?.segments ?? [];
  const sections = (world.outputs.find((o) => o.call_id === callId)?.sections ?? []).map((section) => ({ section: { ...section, rev: null }, versions: versionsOf(section) }));
  return { callId, speakers, segments, sections };
}

/**
 * The call's naming state as it was stored in a change row (`before` or `after`), read now. Lines and speakers the
 * live capture added since are capture data without change rows, outside undo (core-history-undo.md), so only the
 * records the stored state holds are compared, as the core checks each logged row's own column (#1306).
 */
export function namingStateIs(world: World, stored: string): boolean {
  const held = JSON.parse(stored) as ReturnType<typeof namingState>;
  const now = namingState(world, held.callId);
  const only = <T extends { id: string }>(current: T[], kept: T[]) => current.filter((x) => kept.some((k) => k.id === x.id));
  return JSON.stringify({ ...now, speakers: only(now.speakers, held.speakers), segments: only(now.segments, held.segments) }) === stored;
}

/** The lines the capture confirmed after a naming row was logged: in neither of its states. */
function capturedSince(world: World, row: ChangeRow, callId: string): SegmentView[] {
  const logged = new Set([row.before, row.after].flatMap((s) => s ? (JSON.parse(s) as ReturnType<typeof namingState>).segments.map((x) => x.id) : []));
  return (world.transcripts.find((t) => t.call_id === callId)?.segments ?? []).filter((s) => !logged.has(s.id));
}

export function isSpeakerChange(row: ChangeRow): boolean {
  return row.reason === "segment_split" || row.entity.kind === "speaker" || row.field === "speakers" || (row.entity.kind === "call" && row.summary.startsWith("Named "));
}

// @cpt-algo:cpt-noter-algo-core-history-undo-replay:p1
export function replayChanges(world: World, rows: ChangeRow[], value: "before" | "after", emit: HandlerCtx<"change_undo">["emit"], fake: FakeCore): void {
  rows.forEach((r) => {
    const agent = r.entity.kind === "agent" && r.field === "runtime" ? world.agents.agents.find((a) => a.id === r.entity.id) : undefined;
    if (agent && r[value]) {
      agent.runtime = r[value] as AgentView["runtime"];
      agent.rev += 1;
      refreshAgents(world);
      emit("entity:changed", { type: "agent", agent });
    }
    const sharer = r.entity.kind === "agent" && r.field === "budget_share" ? world.agents.agents.find((a) => a.id === r.entity.id) : undefined;
    if (sharer && r[value]) {
      Object.assign(sharer, { budget_share: Number(r[value]), rev: sharer.rev + 1 });
      world.agents.budget_total_pct = world.agents.agents.reduce((n, a) => n + a.budget_share, 0);
      emit("entity:changed", { type: "agent", agent: sharer });
    }
    // A batch row holds the whole line; a single correction holds only its fragment and has its own undo.
    const segment = r.entity.kind === "segment" && r.batch_id ? world.transcripts.flatMap((t) => t.segments).find((x) => x.id === r.entity.id) : undefined;
    if (segment && r[value] != null) {
      segment.text = r[value]!;
      fake.push("transcript_subscribe", { event: { type: "segments_updated", segments: [segment] } });
    }
    const term = r.entity.kind === "glossary" && r.field === "always_apply" ? world.glossary.terms.find((t) => t.id === r.entity.id) : undefined;
    if (term && r[value] != null) Object.assign(term, { always_apply: r[value] === "true", rev: term.rev + 1 });
    const call = r.entity.kind === "call" && r.field === "title" ? world.calls.find((c) => c.id === r.entity.id) : undefined;
    if (call) {
      call.title = r[value] ?? "";
      call.rev += 1;
      emit("entity:changed", { type: "call", call });
    }
    const output = r.entity.kind === "summary" && r.field === "body" ? world.outputs.find((o) => o.sections.some((s) => s.summary_id === r.entity.id)) : undefined;
    const summary = output?.sections.find((s) => s.summary_id === r.entity.id);
    if (summary) {
      const body = r[value] ?? "";
      summary.body_md = body;
      summary.user_edited = versionsOf(summary).some((version) => version.body_md === body && version.kind === "user_edit");
      if (summary.rev !== null) summary.rev += 1;
      emit("entity:changed", { type: "section", call_id: output!.call_id, section: summary });
    }
    if (isSpeakerChange(r) && r[value]) {
      const state = JSON.parse(r[value]!) as ReturnType<typeof namingState>;
      const captured = capturedSince(world, r, state.callId);
      const logged = new Set([r.before, r.after].flatMap((s) => s ? (JSON.parse(s) as ReturnType<typeof namingState>).speakers.map((x) => x.id) : []));
      for (const speakers of [world.transcripts.find((t) => t.call_id === state.callId)?.speakers, world.call_details.find((d) => d.call.id === state.callId)?.speakers]) {
        if (!speakers) continue;
        for (let i = speakers.length - 1; i >= 0; i--) {
          // a speaker only the other state has goes (a split's new one); one the capture added since stays
          if (logged.has(speakers[i]!.id) && !state.speakers.some((restored) => restored.id === speakers[i]!.id)) speakers.splice(i, 1);
        }
        for (const restored of state.speakers) {
          const speaker = speakers?.find((s) => s.id === restored.id);
          if (speaker) Object.assign(speaker, restored);
          else speakers.push(structuredClone(restored));
        }
      }
      const transcript = world.transcripts.find((t) => t.call_id === state.callId);
      if (r.reason === "segment_split" && transcript) {
        transcript.segments = [...state.segments, ...captured]; // the lines the capture confirmed since stay
      } else {
        for (const restored of state.segments ?? []) {
          const segment = transcript?.segments.find((s) => s.id === restored.id);
          if (segment) segment.speaker = restored.speaker;
        }
      }
      emit("entity:changed", { type: "speakers", call_id: state.callId, speakers: state.speakers });
      for (const restored of state.sections) {
        const section = world.outputs.find((o) => o.call_id === state.callId)?.sections.find((s) => s.kind === restored.section.kind);
        if (section) {
          Object.assign(section, restored.section, { rev: section.rev === null ? null : section.rev + 1 });
          sectionVersions.set(section, restored.versions);
          emit("entity:changed", { type: "section", call_id: state.callId, section });
        }
      }
    }
    // shortcut: only the undo of a term fix restores its words (a redo keeps the line as it is); the core replays both
    const fixed = value === "before" && r.entity.kind === "segment" && r.field === "text" ? world.transcripts.flatMap((t) => t.segments).find((x) => x.id === r.entity.id) : undefined;
    const fix = fixed?.corrections.slice().reverse().find((c) => fixed.text.slice(c.range.start, c.range.end) === r.after);
    if (fixed && fix) {
      fixed.text = fixed.text.slice(0, fix.range.start) + (r.before ?? "") + fixed.text.slice(fix.range.end);
      const delta = (r.before ?? "").length - (fix.range.end - fix.range.start);
      fixed.corrections = fixed.corrections.filter((correction) => correction !== fix).map((correction) => correction.range.start >= fix.range.end
        ? { ...correction, range: { start: correction.range.start + delta, end: correction.range.end + delta } }
        : correction);
      fake.push("transcript_subscribe", { event: { type: "segments_updated", segments: [fixed] } }); // the stream carries the restored words
    }
    const tagged = r.entity.kind === "call" && r.field === "tags" ? world.calls.find((c) => c.id === r.entity.id) : undefined;
    if (tagged) {
      tagged.tags = JSON.parse(r[value] ?? "[]");
      tagged.rev += 1; // as the core's undo of a tags change: a new rev and an entity:changed
      emit("entity:changed", { type: "call", call: tagged });
    }
    const item = r.entity.kind === "item" && r.field ? world.items.find((i) => i.id === r.entity.id) : undefined;
    if (item) bump(Object.assign(item, r.field === "status" && r[value]?.startsWith("{")
      ? JSON.parse(r[value]!) : { [r.field === "review_state" ? "review" : r.field as string]: r[value] }));
  });
}

/** Redo speaker identity rows while leaving output sections edited since undo untouched. */
export function replaySpeakerChangeAroundEditedSections(
  world: World,
  row: ChangeRow,
  emit: HandlerCtx<"change_redo">["emit"],
): { undone: number; skipped: number } | null {
  if (!isSpeakerChange(row) || !row.before || !row.after) return null;
  const before = JSON.parse(row.before) as ReturnType<typeof namingState>;
  const after = JSON.parse(row.after) as ReturnType<typeof namingState>;
  const current = namingState(world, before.callId);
  if (!namingStateIs(world, JSON.stringify({ ...before, sections: current.sections }))) return null;

  const editedSections = new Set<string>();
  for (const previous of before.sections) {
    const live = current.sections.find((section) => section.section.summary_id === previous.section.summary_id);
    if (previous.section.summary_id && live?.section.user_edited && live.section.body_md !== previous.section.body_md) {
      editedSections.add(previous.section.summary_id);
    }
  }
  if (!editedSections.size) return null;

  for (const speakers of speakerLists(world, before.callId)) {
    for (const restored of after.speakers) {
      const speaker = speakers.find((candidate) => candidate.id === restored.id);
      if (speaker) Object.assign(speaker, restored);
      else speakers.push(structuredClone(restored));
    }
  }
  const transcript = world.transcripts.find((item) => item.call_id === before.callId);
  for (const restored of after.segments) {
    const segment = transcript?.segments.find((item) => item.id === restored.id);
    if (segment) segment.speaker = restored.speaker;
  }
  emit("entity:changed", { type: "speakers", call_id: before.callId, speakers: after.speakers });

  for (const restored of after.sections) {
    if (!restored.section.summary_id) continue;
    if (editedSections.has(restored.section.summary_id)) continue;
    const section = world.outputs.find((output) => output.call_id === before.callId)?.sections.find((item) => item.summary_id === restored.section.summary_id);
    if (!section) continue;
    Object.assign(section, restored.section, { rev: section.rev === null ? null : section.rev + 1 });
    sectionVersions.set(section, restored.versions);
    emit("entity:changed", { type: "section", call_id: before.callId, section });
  }

  const beforeSpeakers = new Map(before.speakers.map((speaker) => [speaker.id, JSON.stringify(speaker)]));
  const changedSpeakers = after.speakers.filter((speaker) => beforeSpeakers.get(speaker.id) !== JSON.stringify(speaker));
  const beforePeople = new Set(before.speakers.flatMap((speaker) => speaker.label.type === "person" ? [speaker.label.person.id] : []));
  const createdPeople = new Set(after.speakers.flatMap((speaker) => speaker.label.type === "person" && !beforePeople.has(speaker.label.person.id) ? [speaker.label.person.id] : []));
  // The real action batch has a separate speaker/person association row beside each
  // speaker row; keep its skipped count visible even though the fake stores one snapshot.
  // It also holds the participant row the naming added for a person not on the call yet (#1097).
  const onCall = new Set((world.call_details.find((d) => d.call.id === before.callId)?.call.participants ?? []).map((p) => p.id));
  const addedParticipants = [...createdPeople].filter((id) => !onCall.has(id)).length;
  return { undone: changedSpeakers.length + createdPeople.size + addedParticipants, skipped: editedSections.size + changedSpeakers.length };
}

/** A change whose field no longer holds its `after` was edited later, as the core's replay checks it (where the fake keeps the field). */
export function editedLater(world: World, r: ChangeRow): boolean {
  if (isSpeakerChange(r) && r.after) return !namingStateIs(world, r.after);
  const tagged = r.entity.kind === "call" && r.field === "tags" ? world.calls.find((c) => c.id === r.entity.id) : undefined;
  if (tagged) return JSON.stringify(tagged.tags) !== r.after;
  // A corrected segment whose words are no longer the correction was edited after it.
  if (r.entity.kind === "segment" && r.batch_id) {
    const segment = world.transcripts.flatMap((t) => t.segments).find((x) => x.id === r.entity.id);
    return !!segment && segment.text !== r.after;
  }
  const item = r.entity.kind === "item" && r.field ? world.items.find((i) => i.id === r.entity.id) : undefined;
  return !!item && (r.field === "status" && r.after?.startsWith("{")
    ? Object.entries(JSON.parse(r.after)).some(([key, value]) => item[key as keyof ItemView] !== value)
    : String((item as Record<string, unknown>)[r.field === "review_state" ? "review" : r.field as string] ?? "") !== (r.after ?? ""));
}

export function call(world: World, id: string): CallRow {
  return must(world.calls, id, "call");
}

export function callRef(c: CallRow): CallRef {
  return { id: c.id, title: c.title, started_at: c.started_at, call_type: c.call_type };
}

// @cpt-flow:cpt-noter-flow-core-speakers-audio-delete:p1
export function removeAudio(fake: FakeCore, world: World, calls: CallRow[], emit: HandlerCtx<"audio_delete">["emit"]): CallRow[] {
  const removed = [...new Set(calls)].filter((c) => !c.audio_deleted);
  removed.forEach((c) => {
    Object.assign(c, { audio_deleted: true, audio_deleted_at: now(), audio_kept_until: null, rev: c.rev + 1 });
    logChange(fake, world, { entity: { kind: "call", id: c.id, label: c.title }, summary: "Deleted the audio of a call", undoable: false });
    emit("entity:changed", { type: "call", call: c });
  });
  return removed;
}

export function itemStatus(item: ItemView, includeReview = false): string {
  return JSON.stringify({ status: item.status, done_at: item.done_at, ...(includeReview ? { review: item.review } : {}) });
}

export function todayNow(world: World): number {
  return Date.parse(world.today.date) + now() % 86_400_000;
}

export function itemChanged(fake: FakeCore, world: World, item: ItemView, emit: (e: "entity:changed", p: { type: "item"; item: ItemView }) => void, summary: string, field: string | null, before: string | null) {
  bump(item);
  emit("entity:changed", { type: "item", item });
  const value = field === "review_state" ? item.review : field ? (item as Record<string, unknown>)[field] : null;
  return { item, change_id: logChange(fake, world, { entity: { kind: "item", id: item.id, label: item.text }, field, before, after: field === "status" && before?.startsWith("{") ? itemStatus(item, "review" in JSON.parse(before)) : value == null ? null : String(value), summary }) };
}

// @cpt-flow:cpt-noter-flow-core-items-today-dashboard:p1
export function todayView(world: World): TodayView {
  const shown = new Set<string>();
  const open = (i: ItemView) => (["open", "carried"].includes(i.status) && i.review !== "rejected")
    || (i.status === "handed_off" && i.review === "accepted");
  const card = (c: UpcomingCall): UpcomingCall => {
    const rows = [...c.items, ...c.questions, ...c.handed_off]
      .map((i) => world.items.find((current) => current.id === i.id) ?? i).filter(open);
    rows.forEach((i) => shown.add(i.id));
    return { ...c, items: rows.filter((i) => i.status !== "handed_off" && i.kind !== "open_question"),
      questions: rows.filter((i) => i.status !== "handed_off" && i.kind === "open_question"),
      handed_off: rows.filter((i) => i.status === "handed_off"), open_count: rows.length };
  };
  const today = world.today.today.map(card);
  const this_week = world.today.this_week.map(card);
  const suggested = world.items.filter((i) => i.review === "suggested");
  const reviewIds = new Set(suggested.map((i) => i.call.id));
  let unnamed_speakers = 0;
  for (const c of world.calls) {
    const transcripts = world.transcripts.filter((t) => t.call_id === c.id);
    const speakers = (transcripts.find((t) => t.pass === "archive") ?? transcripts[0])?.speakers
      ?? world.call_details.find((d) => d.call.id === c.id)?.speakers ?? [];
    const count = speakers.filter((sp) => sp.label.type === "unnamed").length;
    unnamed_speakers += count;
    if (count) reviewIds.add(c.id);
  }
  const dayStart = Date.parse(world.today.date);
  const daysUntilSunday = (7 - new Date(dayStart).getUTCDay()) % 7;
  const dueThrough = new Date(dayStart + daysUntilSunday * 86_400_000).toISOString().slice(0, 10);
  return { ...world.today, ranking: world.settings.today.ranking, today, this_week,
    due_without_call: world.items.filter((i) => open(i) && i.status !== "handed_off" && i.review === "accepted"
      && i.due !== null && i.due <= dueThrough && !shown.has(i.id)),
    done_today: world.items.filter((i) => i.status === "done" && i.done_at !== null
      && i.done_at >= dayStart && i.done_at < dayStart + 86_400_000),
    review_waiting: suggested.length, unnamed_speakers,
    review_calls: world.calls.filter((c) => reviewIds.has(c.id))
      .sort((a, b) => b.started_at - a.started_at || a.id.localeCompare(b.id)).map(callRef),
  };
}

/** A capture is live: recording, paused or still starting. */
export function live(cap: CaptureState): boolean {
  return cap.phase === "recording" || cap.phase === "paused" || cap.phase === "starting" || cap.phase === "failed";
}

export function requireLive(cap: CaptureState, callId: string): void {
  if (cap.call_id !== callId || !live(cap)) throw coreError("not_recording", `no capture running for ${callId}`);
}

export function setCapture(fake: FakeCore, next: Partial<CaptureState>): CaptureState {
  fake.world.app.capture = { ...fake.world.app.capture, ...next };
  fake.publish("capture:state");
  return fake.world.app.capture;
}

export function createCaptureCall(world: World, id: string, title: string, started_at: number, sensitive: boolean): CallRow {
  const template = world.calls[0];
  const row: CallRow = template
    ? { ...template, id, rev: 1, title, started_at, duration_ms: 0, platform: null, invited_ids: [], invited_guests: [], participants: [], unnamed_speakers: 0, languages: [], tags: [], privacy: sensitive ? "sensitive" : "normal", status: "recording", outputs: "not_started", archive: "not_started", audio_kept_until: null, audio_deleted: false, audio_deleted_at: null, audio_retention_days: 30, open_items: 0, review_waiting: 0 }
    : { id, rev: 1, title, call_type: "one_on_one", started_at, duration_ms: 0, platform: null, participants: [], unnamed_speakers: 0, languages: [], tags: [], privacy: sensitive ? "sensitive" : "normal", status: "recording", outputs: "not_started", archive: "not_started", audio_kept_until: null, audio_deleted: false, audio_deleted_at: null, audio_retention_days: 30, open_items: 0, review_waiting: 0 };
  world.calls.unshift(row);
  world.transcripts.push({ subscription_id: null, call_id: id, live: true, pass: "live", archive: "not_started", segments: [], hypotheses: [], marks: [], gaps: [], speakers: [], last_seq: 0, audio_available: true });
  return row;
}

export function findCard(world: World, id: string): CardView {
  const card = world.cards.find((c) => c.id === id);
  if (!card) throw coreError("card_gone", `card ${id}`);
  return card;
}

/** Last card action, for `card_undo_last` (30-second window). */
export function cardAction(fake: FakeCore, card: CardView, item: ItemView | null) {
  fake.handlerState.lastCardAction = { card_id: card.id, state: card.state, number: card.number, item_id: item?.id ?? null, at: now() };
  return card;
}

/** Push on the newest card stream, if a call surface subscribed. */
export function pushCards(fake: FakeCore, body: { event: CardEvent }) {
  fake.push("cards_subscribe", body);
}

export function handoffView(fake: FakeCore, world: World, item: ItemView, state: HandoffView["state"] = { type: "ready" }): HandoffView {
  const repo = world.repos.mappings.find((m) => item.linked_issue?.startsWith(m.key)) ?? null;
  const own = item.owner?.is_you ?? false;
  const edited = fake.handlerState.handoffEdits.get(item.id);
  const target = fake.handlerState.handoffTargets.get(item.id) ?? repo?.default_tool ?? "claude_code";
  const generated = `## Goal\n${item.text}\n\n## Context\nSaid in “${item.call.title}”.\n\nAsk before touching anything outside this scope.`;
  return {
    item,
    state,
    rev: state.type === "ready" ? (fake.handlerState.handoffRevs.get(item.id) ?? 1) : null,
    prompt_md: state.type === "ready" ? (edited ?? generated) : null,
    generated_md: state.type === "ready" ? generated : null,
    edited: edited !== undefined,
    versions: [],
    target,
    repo,
    unmapped_key: repo ? null : (item.linked_issue?.split("-")[0] ?? null),
    launch: { path: !repo ? "none" : target === "codex" ? "terminal" : "claude_cli_link", needs_automation: false, automation_denied: false },
    default_action: item.owner && !own ? "copy_prompt" : "open",
    last: item.handoff,
  };
}
export function requireEngineering(item: ItemView): void {
  if (!item.is_engineering) throw coreError("invalid_input", "not an engineering item", { type: "validation", field: "item_id", rule: "invalid_format" });
}

export function section(world: World, summaryId: string): OutputSection {
  const s = world.outputs.flatMap((o) => o.sections).find((x) => x.summary_id === summaryId);
  if (!s) throw coreError("not_found", `summary ${summaryId}`);
  return s;
}

/** A section's versions, oldest first: the seeded ones carry its written text, as in the real core. */
export const sectionVersions = new WeakMap<OutputSection, { body_md: string; kind: "generated" | "user_edit" }[]>();
export function versionsOf(s: OutputSection): { body_md: string; kind: "generated" | "user_edit" }[] {
  let v = sectionVersions.get(s);
  // An edited section's current (last) version is the user's edit, as in the real core.
  const n = Math.max(1, s.version_count);
  if (!v) sectionVersions.set(s, (v = Array.from({ length: n }, (_, i) => ({ body_md: s.body_md ?? "", kind: s.user_edited && i === n - 1 ? ("user_edit" as const) : ("generated" as const) }))));
  return v;
}

export function topic(world: World, id: string): TopicRow {
  return must(world.topics, id, "topic");
}

export function person(world: World, id: string): PersonRow {
  return must(world.people, id, "person");
}

export function agent(world: World, id: string): AgentView {
  return must(world.agents.agents, id, "agent");
}

export function source(world: World, id: string): SourceRow {
  return must(world.sources.sources, id, "source");
}

export function job(world: World, id: string): JobRow {
  return must(world.jobs.jobs, id, "job");
}

export function copilot(fake: FakeCore, change: (c: CopilotStatus) => void): CopilotStatus {
  change(fake.world.copilot);
  fake.publish("copilot:status");
  return fake.world.copilot;
}

/** As the core derives them: each runtime's availability from the credentials, and each agent's pause from its runtime. */
export function refreshAgents(world: World): void {
  const { keys, accounts } = world.app.accounts;
  const key = (p: string) => keys.find((k) => k.provider === p)?.status.type === "configured";
  const account = (p: string) => accounts.find((a) => a.provider === p)?.status.type === "signed_in";
  const up = { claude_api_key: key("anthropic"), codex_api_key: key("codex"), claude_account: account("claude"), chatgpt_account: account("chatgpt"), local: null };
  for (const r of world.agents.runtimes) {
    const ok = up[r.runtime];
    if (ok) Object.assign(r, { available: true, reason: null });
    else if (ok === false && r.available) Object.assign(r, { available: false, reason: r.runtime.endsWith("_account") ? "account_signed_out" : "no_key" });
  }
  // The one-click fix is the signed-in account of the same tool.
  const fixes = { claude_api_key: "claude_account", codex_api_key: "chatgpt_account" } as const;
  for (const ag of world.agents.agents) {
    const fix = fixes[ag.runtime as keyof typeof fixes];
    settleAgent(world, ag, fix && up[fix] ? fix : null);
  }
}

/**
 * As the core derives them (#1424): every current reason the agent is not running, in order
 * Disabled, each switched-off call type, Paused for an unavailable runtime, and `status` the first
 * of them. Switch-offs are kept from `status` and `reasons`; `fix` is the one-click runtime fix,
 * kept from the last Paused when not given.
 */
export function settleAgent(world: World, ag: AgentView, fix?: RuntimeChoice | null): void {
  const before = [ag.status, ...(ag.reasons ?? [])];
  const offs = before.filter((r): r is Extract<AgentStatus, { type: "switched_off" }> => r.type === "switched_off").filter((r, i, all) => all.findIndex((x) => x.call_type === r.call_type) === i);
  const runtime = world.agents.runtimes.find((r) => r.runtime === ag.runtime);
  const lastFix = before.find((r): r is Extract<AgentStatus, { type: "paused" }> => r.type === "paused")?.fix ?? null;
  const paused: AgentStatus[] = runtime && !runtime.available ? [{ type: "paused", reason: runtime.reason ?? "no_key", fix: fix === undefined ? lastFix : fix }] : [];
  ag.reasons = [...(ag.enabled ? [] : [{ type: "disabled" } as const]), ...offs, ...paused];
  ag.status = ag.reasons[0] ?? { type: "ok" };
}

export const defaultSkill = (a: AgentView) => `---\nname: ${a.name}\n---\n\nYou are the ${a.name} of the council. Ask one question at a time; cite the call.`;

/** The call a scripted transcript event belongs to, if it names one. */
/** How many events of the live script each transcript snapshot has had streamed into it. */
export const scriptPlayed = new WeakMap<object, number>();
export const scriptRunning = new WeakSet<object>();

export function scriptCall(e: World["live_script"][number]): string | undefined {
  if ("segment" in e) return e.segment.call_id;
  if ("gap" in e) return e.gap.call_id;
  if ("mark" in e) return e.mark.call_id;
  if ("segments" in e) return e.segments[0]?.call_id;
  if ("speakers" in e) return e.speakers[0]?.call_id;
  return undefined;
}

/** The query's words as the core's keyword path sees them: folded (ё/е, ß/ss, case), one-letter words dropped. shortcut: no stemming, upgrade when a story needs a word's other forms. */
export const searchTerms = (query: string): string[] => [...new Set(query.toLowerCase().replace(/ё/g, "е").replace(/ß/g, "ss").split(/[^\p{L}\p{N}]+/u).filter((w) => w.length > 1))];
/** Any term at a word start, as the core's FTS query ORs them. */
export const matchesTerms = (text: string, terms: string[]): boolean => {
  const words = text.toLowerCase().replace(/ё/g, "е").replace(/ß/g, "ss").split(/[^\p{L}\p{N}]+/u);
  return terms.some((t) => words.some((w) => w.startsWith(t)));
};
