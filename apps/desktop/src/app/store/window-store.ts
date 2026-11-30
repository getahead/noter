// The window store (DESIGN › App layer — Window store): one in-memory Zustand store per WebView
// window, holding only what the core sent. Whole-state slices are kept by highest `version`,
// entities by identity, Channel messages are flushed in by the bridge every 100 ms. Nothing is
// persisted in the WebView. The reducers are pure so the bridge commits one update per change.

import { createStore } from "zustand/vanilla";

import type {
  AgentView,
  AppSnapshot,
  AskHandle,
  AskMsg,
  CallRow,
  CardMsg,
  CardsSnapshot,
  CardView,
  ChannelCommand,
  ChannelMessages,
  ErrorCode,
  EventName,
  EventPayloads,
  HandoffView,
  ItemView,
  JobRunRow,
  LevelsMsg,
  NavTarget,
  OutputSection,
  OutputsProgress,
  PersonRow,
  SelfTestMsg,
  SignInProgress,
  SourceRow,
  SegmentView,
  SpeakerView,
  StreamEndReason,
  SubscriptionHandle,
  TopicRow,
  TranscriptMsg,
  TranscriptSnapshot,
  WindowLabel,
} from "../../core/bindings";

/** Whole-state events (each payload carries a `version`) and the store slice each one fills. */
export const WHOLE_STATE = {
  "capture:state": "capture",
  "capture:detected": "detection",
  "copilot:status": "copilot",
  "degraded:changed": "degraded",
  "banners:changed": "banners",
  "proposals:counts": "proposals",
  "setup:changed": "setup",
  "env:changed": "environment",
  "settings:changed": "settings",
  "privacy:changed": "privacy",
  "accounts:changed": "accounts",
  "hotkeys:changed": "hotkeys",
  "playback:state": "playback",
  "window:call": "callWindow",
  "app:presenting": "presenting",
} as const satisfies Partial<Record<EventName, string>>;

type WholeEvent = keyof typeof WHOLE_STATE;
export type WholeSlices = {
  [E in WholeEvent as (typeof WHOLE_STATE)[E]]: EventPayloads[E];
};
export type WholeName = keyof WholeSlices;

/** The `app_snapshot` fields that are whole-state slices (named as the store names them). */
const SNAPSHOT_SLICES = [
  "setup",
  "capture",
  "detection",
  "copilot",
  "privacy",
  "presenting",
  "degraded",
  "accounts",
  "proposals",
  "banners",
  "environment",
] as const satisfies readonly (WholeName & keyof AppSnapshot)[];

export interface Entities {
  call: Record<string, CallRow>;
  item: Record<string, ItemView>;
  person: Record<string, PersonRow>;
  topic: Record<string, TopicRow>;
  agent: Record<string, AgentView>;
  source: Record<string, SourceRow>;
  /** Keyed by the item the handoff belongs to. */
  handoff: Record<string, HandoffView>;
  speaker: Record<string, SpeakerView>;
}

/** What each Channel's slice holds: its subscribing command's snapshot, kept current by the stream. */
export interface StreamData {
  transcript_subscribe: TranscriptSnapshot;
  levels_subscribe: SubscriptionHandle & { levels: LevelsMsg | null };
  cards_subscribe: CardsSnapshot & {
    feedback: { key: number; outcome: string; card_id: string | null } | null;
  };
  ask_start: AskHandle & { messages: AskMsg[] };
  self_test_run: SubscriptionHandle & { messages: SelfTestMsg[] };
}

/** A typed error mapped to the state a screen shows (`state: "section"` is the section-level error). */
export interface ErrorState {
  code: ErrorCode | null;
  state: string;
  tryAgain: boolean;
}

export interface Stream<K extends ChannelCommand> {
  data: StreamData[K] | null;
  slow: boolean;
  ended: StreamEndReason | null;
  error: ErrorState | null;
}

// @cpt-state:cpt-noter-state-ui-core-bridge-command:p1
export interface CommandState {
  state: "IDLE" | "WAITING" | "DONE" | "ERROR";
  error: ErrorState | null;
}

// @cpt-state:cpt-noter-state-ui-core-bridge-window-store:p1
export type WindowStatus =
  "EMPTY" | "LOADING" | "READY" | "RESYNCING" | "FAILED" | "CLOSED";

export interface WindowState {
  label: WindowLabel;
  status: WindowStatus;
  /** The snapshot has taken longer than 300 ms (screens show skeleton rows). */
  slow: boolean;
  error: ErrorState | null;
  /** The snapshot's plain parts. */
  app: Pick<
    AppSnapshot,
    "contract_version" | "app_version" | "window" | "features" | "prefs"
  > | null;
  whole: Partial<WholeSlices>;
  entities: Entities;
  /** Revisions of reads that embed person names or depend on speaker assignments. */
  identity: { revision: number; people: number; calls: Record<string, number> };
  /** `outputs:progress`, keyed `call_id/section`. */
  outputs: Record<string, OutputsProgress>;
  /** The sections the core sent whole with `entity:changed`, keyed `call_id/kind`. */
  sections: Record<string, OutputSection>;
  jobs: Record<string, JobRunRow>;
  /** Last output job to change status for each call (progress percentages need no reread). */
  outputJobChanges: Record<string, JobRunRow>;
  signin: Record<string, SignInProgress>;
  /** The core's last navigation request (`nav:request`). */
  nav: NavTarget | null;
  /** How many times the native Edit menu's Fix Term… was chosen (`menu:fix_term`). */
  fixTerm: number;
  streams: { [K in ChannelCommand]?: Stream<K> };
  /** Controls waiting for a response, by the key the screen chose. */
  commands: Record<string, CommandState>;
}

export type AnyEvent = {
  [E in EventName]: { event: E; payload: EventPayloads[E] };
}[EventName];

export function initialState(
  label: WindowLabel,
  status: WindowStatus = "EMPTY",
): WindowState {
  return {
    label,
    status,
    slow: false,
    error: null,
    app: null,
    whole: {},
    identity: { revision: 0, people: 0, calls: {} },
    entities: {
      call: {},
      item: {},
      person: {},
      topic: {},
      agent: {},
      source: {},
      handoff: {},
      speaker: {},
    },
    outputs: {},
    sections: {},
    jobs: {},
    outputJobChanges: {},
    signin: {},
    nav: null,
    fixTerm: 0,
    streams: {},
    commands: {},
  };
}

// @cpt-component:cpt-noter-component-app-window-store:p1
// @cpt-dod:cpt-noter-dod-ui-core-bridge-store:p1
export function createWindowStore(label: WindowLabel) {
  return createStore<WindowState>(() => initialState(label));
}

export type WindowStore = ReturnType<typeof createWindowStore>;

// @cpt-algo:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1
export function applyWhole<N extends WholeName>(
  s: WindowState,
  name: N,
  payload: WholeSlices[N] | null,
): WindowState {
  if (!payload) return s;
  // @cpt-begin:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-read-version
  const held = s.whole[name];
  // @cpt-end:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-read-version
  // @cpt-begin:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-if-older
  if (held && held.version >= payload.version) {
    // @cpt-begin:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-return-unchanged
    return s;
    // @cpt-end:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-return-unchanged
  }
  // @cpt-end:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-if-older
  // @cpt-begin:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-replace
  const whole = { ...s.whole, [name]: payload };
  // @cpt-end:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-replace
  // @cpt-begin:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-return-updated
  return { ...s, whole };
  // @cpt-end:cpt-noter-algo-ui-core-bridge-apply-whole-state:p1:inst-return-updated
}

export function applySnapshot(s: WindowState, snap: AppSnapshot): WindowState {
  const { contract_version, app_version, window, features, prefs } = snap;
  let next: WindowState = {
    ...s,
    app: { contract_version, app_version, window, features, prefs },
  };
  for (const name of SNAPSHOT_SLICES)
    next = applyWhole(next, name, snap[name] as never);
  return next;
}

function setEntity<K extends keyof Entities>(
  s: WindowState,
  kind: K,
  id: string,
  record: Entities[K][string],
): WindowState {
  return {
    ...s,
    entities: { ...s.entities, [kind]: { ...s.entities[kind], [id]: record } },
  };
}

/**
 * Write the record a command returned (`{<kind>: record, change_id}`, a bare record, or a
 * speakers list), keyed like its entity:changed event; an answer older than the held `rev` is dropped.
 */
export function applyRecord(
  s: WindowState,
  kind: keyof Entities,
  data: unknown,
): WindowState {
  const d = data as Record<string, unknown>;
  const records = (
    kind === "speaker" ? (d.speakers ?? [d]) : [d[kind] ?? d]
  ) as Array<{ id?: string; rev?: number | null; item?: { id: string } }>;
  const written = records.reduce((acc, r) => {
    const id = kind === "handoff" ? r.item!.id : r.id!;
    const held = acc.entities[kind][id] as { rev?: number | null } | undefined;
    if (held?.rev != null && r.rev != null && held.rev > r.rev) return acc;
    return setEntity(acc, kind, id, r as never);
  }, s);
  return kind === "speaker" ? withStreamSpeakers(written, records as unknown as SpeakerView[]) : written;
}

/** A rename's speakers also replace the transcript Channel's, which the lines read their labels from. */
export function withStreamSpeakers(s: WindowState, speakers: SpeakerView[]): WindowState {
  const stream = s.streams.transcript_subscribe;
  const data = stream?.data;
  if (!stream || !data || !speakers.some((x) => x.call_id === data.call_id)) return s;
  return { ...s, streams: { ...s.streams, transcript_subscribe: { ...stream, data: { ...data, speakers: upsert(data.speakers, speakers) } } } };
}

/** A fixed term's segment replaces the line in the transcript Channel, which the rows read their text from. */
export function withStreamSegment(s: WindowState, segment: SegmentView): WindowState {
  const stream = s.streams.transcript_subscribe;
  const data = stream?.data;
  if (!stream || !data || data.call_id !== segment.call_id) return s;
  return { ...s, streams: { ...s.streams, transcript_subscribe: { ...stream, data: { ...data, segments: upsert(data.segments, [segment]) } } } };
}

/** Apply one of the 20 events: whole state by version, records by identity, the rest as sent. */
export function applyEvent(s: WindowState, e: AnyEvent): WindowState {
  switch (e.event) {
    case "entity:changed": {
      const c = e.payload;
      // @cpt-flow:cpt-noter-flow-ui-speakers-live-name:p1
      // These events also invalidate snapshots that embed a name, a segment assignment or participation.
      if (c.type === "person" || c.type === "speakers" || (c.type === "removed" && c.kind === "person")) {
        const revision = s.identity.revision + 1;
        const identity = c.type === "speakers"
          ? { ...s.identity, revision, calls: { ...s.identity.calls, [c.call_id]: revision } }
          : { ...s.identity, revision, people: revision };
        s = { ...s, identity };
      }
      switch (c.type) {
        case "call":
          return setEntity(s, "call", c.call.id, c.call);
        case "item":
          return setEntity(s, "item", c.item.id, c.item);
        case "person":
          return setEntity(s, "person", c.person.id, c.person);
        case "topic":
          return setEntity(s, "topic", c.topic.id, c.topic);
        case "agent":
          return setEntity(s, "agent", c.agent.id, c.agent);
        case "source":
          return setEntity(s, "source", c.source.id, c.source);
        case "handoff":
          return setEntity(s, "handoff", c.handoff.item.id, c.handoff);
        case "speakers":
          return withStreamSpeakers(
            c.speakers.reduce((acc, sp) => setEntity(acc, "speaker", sp.id, sp), s),
            c.speakers,
          );
        case "section":
          return { ...s, sections: { ...s.sections, [`${c.call_id}/${c.section.kind}`]: c.section } };
        case "removed": {
          const slice = (
            s.entities as unknown as Record<string, Record<string, unknown>>
          )[c.kind];
          let entities = s.entities;
          if (slice && c.id in slice) {
            const { [c.id]: _gone, ...rest } = slice;
            entities = { ...entities, [c.kind]: rest };
          }
          if (c.kind === "call") {
            const prefix = `${c.id}/`;
            return {
              ...s,
              entities: {
                ...entities,
                speaker: Object.fromEntries(Object.entries(entities.speaker).filter(([, speaker]) => speaker.call_id !== c.id)),
                handoff: Object.fromEntries(Object.entries(entities.handoff).filter(([, handoff]) => handoff.item?.call?.id !== c.id)),
              },
              outputs: Object.fromEntries(Object.entries(s.outputs).filter(([key]) => !key.startsWith(prefix))),
              sections: Object.fromEntries(Object.entries(s.sections).filter(([key]) => !key.startsWith(prefix))),
            };
          }
          if (c.kind === "item") {
            const { [c.id]: _handoff, ...handoff } = entities.handoff;
            return { ...s, entities: { ...entities, handoff } };
          }
          return entities === s.entities ? s : { ...s, entities };
        }
        default: // a kind a same-major contract bump added: ignore it rather than fall into outputs:progress
          return s;
      }
    }
    // @cpt-begin:cpt-noter-algo-ui-call-page-outputs-project:p1:inst-progress
    case "outputs:progress":
      return {
        ...s,
        outputs: {
          ...s.outputs,
          [`${e.payload.call_id}/${e.payload.section}`]: e.payload,
        },
      };
    // @cpt-end:cpt-noter-algo-ui-call-page-outputs-project:p1:inst-progress
    // @cpt-begin:cpt-noter-flow-ui-call-page-frame-open:p1:inst-processing
    case "jobs:progress": {
      const run = e.payload.run;
      const changed = s.jobs[run.id]?.status !== run.status;
      return {
        ...s, jobs: { ...s.jobs, [run.id]: run },
        outputJobChanges: changed && run.call_id && run.kind !== "archive_pass" ? { ...s.outputJobChanges, [run.call_id]: run } : s.outputJobChanges,
      };
    }
    // @cpt-end:cpt-noter-flow-ui-call-page-frame-open:p1:inst-processing
    case "signin:progress":
      return {
        ...s,
        signin: { ...s.signin, [e.payload.session_id]: e.payload },
      };
    case "nav:request":
      return { ...s, nav: e.payload };
    case "menu:fix_term":
      return { ...s, fixTerm: s.fixTerm + 1 };
    default:
      return applyWhole(s, WHOLE_STATE[e.event], e.payload as never);
  }
}

/** Replace records by `id`, appending ones not held yet. */
function upsert<T extends { id: string }>(list: T[], records: T[]): T[] {
  const byId = new Map(records.map((r) => [r.id, r]));
  const next = list.map((r) => byId.get(r.id) ?? r);
  const held = new Set(list.map((r) => r.id));
  return next.concat(records.filter((r) => !held.has(r.id)));
}

/** Insert a row after every row at or before its time. */
function insertAt<T>(list: T[], row: T, at: (r: T) => number): T[] {
  const i = list.findIndex((r) => at(r) > at(row));
  return i < 0 ? [...list, row] : [...list.slice(0, i), row, ...list.slice(i)];
}

// @cpt-algo:cpt-noter-algo-ui-core-bridge-flush-buffer:p1
function flushTranscript(
  d: TranscriptSnapshot,
  msgs: TranscriptMsg[],
): TranscriptSnapshot {
  const t = { ...d };
  // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-for-each-tr
  for (const { event: e } of msgs) {
    // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-match-tr
    switch (e.type) {
      // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-confirmed
      case "confirmed":
        t.segments = [...t.segments, e.segment];
        t.hypotheses = t.hypotheses.filter(
          (h) => h.channel !== e.segment.channel,
        );
        t.confirmed_lag = e.lag ?? t.confirmed_lag;
        break;
      // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-confirmed
      // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-hypothesis
      case "hypothesis":
        t.hypotheses = [
          ...t.hypotheses.filter((h) => h.channel !== e.segment.channel),
          e.segment,
        ];
        t.hypothesis_lag = e.lag ?? t.hypothesis_lag;
        break;
      // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-hypothesis
      // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-updated
      case "segments_updated":
        t.segments = upsert(t.segments, e.segments);
        break;
      case "speakers_updated":
        t.speakers = upsert(t.speakers, e.speakers);
        break;
      // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-updated
      // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-gap-mark
      case "gap":
        t.gaps = insertAt(t.gaps, e.gap, (g) => g.t0_ms);
        break;
      case "mark":
        t.marks = insertAt(t.marks, e.mark, (m) => m.at_ms);
        break;
      // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-case-gap-mark
    }
    // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-match-tr
  }
  // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-for-each-tr
  return t;
}

// @cpt-algo:cpt-noter-algo-ui-copilot-card-stream:p1
function flushCards(
  d: StreamData["cards_subscribe"],
  msgs: CardMsg[],
): StreamData["cards_subscribe"] {
  let { visible, earlier, status, feedback } = d;
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-remove
  const toEarlier = (id: string, state: CardView["state"]) => {
    const card = visible.find((c) => c.id === id);
    // a pin on an Earlier card (D27): its row takes the new outcome
    if (!card) return void (earlier = earlier.map((c) => (c.id === id ? { ...c, state } : c)));
    visible = visible.filter((c) => c.id !== id);
    earlier = [{ ...card, state, number: null }, ...earlier];
  };
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-remove
  const patch = (id: string, f: (c: CardView) => CardView) => {
    visible = visible.map((c) => (c.id === id ? f(c) : c));
    earlier = earlier.map((c) => (c.id === id ? f(c) : c));
  };
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-message
  for (const { event: e } of msgs) {
    // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-upsert
    // a repeated add (Channel replay, undo) replaces the card by identity
    if (e.type === "added") {
      // unpin and undo stream the card back with a new number: one copy, on the stack
      visible = [e.card, ...visible.filter((c) => c.id !== e.card.id)];
      earlier = earlier.filter((c) => c.id !== e.card.id);
    }
    // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-upsert
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-undo
    // an undone dismiss comes back from Earlier cards to the stack; a pin does not (it is followed by removed{pinned})
    else if (e.type === "updated" && earlier.some((c) => c.id === e.card.id) && e.card.state !== "dismissed" && e.card.state !== "expired" && e.card.state !== "pinned") {
      earlier = earlier.filter((c) => c.id !== e.card.id);
      visible = [e.card, ...visible];
    }
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-undo
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-admit-partial
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-admit-complete
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-streamed
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-unpin
    else if (e.type === "updated") patch(e.card.id, () => e.card);
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-unpin
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-streamed
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-admit-complete
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-admit-partial
    // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-merge
    else if (e.type === "merged")
      patch(e.card_id, (c) => ({ ...c, merged_agents: e.merged_agents }));
    // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-merge
    else if (e.type === "removed") toEarlier(e.card_id, e.state);
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-expire
    else if (e.type === "expired") toEarlier(e.card_id, "expired");
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-expire
    else if (e.type === "key_feedback")
      feedback = { key: e.key, outcome: e.outcome, card_id: e.card_id };
    // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-other
    else if (e.type === "status" && e.status.version >= status.version) status = e.status;
    // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-other
    // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-late
    else if (e.type === "dropped_late") continue; // nothing to render or announce
    // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-late
  }
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-message
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-return-stream
  return { ...d, visible, earlier, status, feedback };
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-return-stream
}

/** Flush one Channel's buffered messages into its slice (one store update per flush, by the bridge). */
export function reduceStream<K extends ChannelCommand>(
  cmd: K,
  data: StreamData[K],
  msgs: ChannelMessages[K][],
): StreamData[K] {
  switch (cmd) {
    case "transcript_subscribe":
      return flushTranscript(
        data as TranscriptSnapshot,
        msgs as TranscriptMsg[],
      ) as StreamData[K];
    // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-levels-newest
    case "levels_subscribe":
      return {
        ...data,
        levels: (msgs as LevelsMsg[]).at(-1) ?? null,
      } as StreamData[K];
    // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-levels-newest
    // @cpt-begin:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-cards
    case "cards_subscribe":
      // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-reconcile
      return flushCards(
        data as StreamData["cards_subscribe"],
        msgs as CardMsg[],
      ) as StreamData[K];
      // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-reconcile
    // @cpt-end:cpt-noter-algo-ui-core-bridge-flush-buffer:p1:inst-cards
  }
  // ask_start and self_test_run: kept in order as sent; their screens read the events.
  const d = data as StreamData["self_test_run"];
  return {
    ...d,
    messages: [...d.messages, ...(msgs as SelfTestMsg[])],
  } as StreamData[K];
}
