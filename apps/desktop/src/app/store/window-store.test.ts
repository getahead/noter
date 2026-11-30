import { describe, expect, it } from "vitest";

import type {
  AppSnapshot,
  CardView,
  EventPayloads,
  JobRunRow,
  SegmentView,
  TranscriptSnapshot,
} from "../../core/bindings";
import { FakeCore } from "../../core/fake/fake-core";
import {
  applyEvent,
  applyRecord,
  applySnapshot,
  applyWhole,
  createWindowStore,
  initialState,
  reduceStream,
  withStreamSegment,
} from "./window-store";

const world = new FakeCore({ window: "main" }).world;
const snapshot = (): AppSnapshot => ({
  contract_version: "2.0",
  app_version: "0.2.0",
  window: "main",
  setup: world.app.setup,
  capture: world.app.capture,
  detection: world.app.detection,
  copilot: null,
  privacy: world.app.privacy,
  presenting: world.app.presenting,
  degraded: world.app.degraded,
  accounts: world.app.accounts,
  features: world.app.features,
  prefs: world.app.prefs,
  proposals: world.app.proposals,
  banners: world.app.banners,
  environment: world.app.environment,
});

const seg = (
  id: string,
  channel: "mic" | "sys",
  t0: number,
  text = id,
): SegmentView =>
  ({
    id,
    call_id: "c1",
    channel,
    t0_ms: t0,
    t1_ms: t0 + 1000,
    text,
  }) as SegmentView;
const transcript = (): TranscriptSnapshot =>
  ({
    subscription_id: "s1",
    call_id: "c1",
    segments: [seg("a", "mic", 0)],
    hypotheses: [],
    marks: [],
    gaps: [],
    speakers: [],
    last_seq: 0,
  }) as unknown as TranscriptSnapshot;

describe("window store", () => {
  it("starts EMPTY with nothing from the core", () => {
    const s = createWindowStore("settings").getState();
    expect(s.status).toBe("EMPTY");
    expect(s.label).toBe("settings");
    expect(s.whole).toEqual({});
  });

  it("applies the snapshot's versioned slices and its plain parts", () => {
    const s = applySnapshot(initialState("main"), snapshot());
    expect(s.whole.capture?.version).toBe(world.app.capture.version);
    expect(s.whole.banners).toEqual(world.app.banners);
    expect(s.whole.copilot).toBeUndefined(); // null copilot is skipped
    expect(s.app?.features).toEqual(world.app.features);
  });

  it("keeps the whole-state slice with the highest version and replaces it whole", () => {
    let s = applyWhole(initialState("main"), "degraded", {
      version: 5,
      states: [{ type: "offline" } as never],
    });
    const late = applyWhole(s, "degraded", { version: 4, states: [] });
    expect(late).toBe(s); // a late payload is dropped
    expect(applyWhole(s, "degraded", { version: 5, states: [] })).toBe(s); // equal version too
    s = applyWhole(s, "degraded", { version: 6, states: [] });
    expect(s.whole.degraded).toEqual({ version: 6, states: [] }); // replaced, never merged
  });

  it("routes every whole-state event to its slice by version", () => {
    const s = applyEvent(initialState("main"), {
      event: "app:presenting",
      payload: { version: 3, hidden: true },
    });
    expect(s.whole.presenting).toEqual({ version: 3, hidden: true });
    const t = applyEvent(s, {
      event: "window:call",
      payload: { version: 1 } as EventPayloads["window:call"],
    });
    expect(t.whole.callWindow?.version).toBe(1);
  });

  it("leaves the state alone for an entity:changed type the bindings do not know", () => {
    const s = initialState("main");
    expect(applyEvent(s, { event: "entity:changed", payload: { type: "future" } as never })).toBe(s);
  });

  it("invalidates derived reads on speaker and person events without invalidating other calls on a speaker assignment", () => {
    let s = initialState("main");
    const change = (payload: EventPayloads["entity:changed"]) => {
      s = applyEvent(s, { event: "entity:changed", payload });
      return s.identity;
    };
    expect(change({ type: "speakers", call_id: "first", speakers: [] })).toEqual({ revision: 1, people: 0, calls: { first: 1 } });
    expect(change({ type: "speakers", call_id: "second", speakers: [] }).calls).toEqual({ first: 1, second: 2 });
    expect(change({ type: "person", person: world.people[1]! }).people).toBe(3);
    expect(change({ type: "removed", kind: "person", id: world.people[1]!.id }).people).toBe(4);
    expect(change({ type: "call", call: world.calls[0]! }).revision).toBe(4);
  });

  it("keys entities by identity and removes them", () => {
    const call = { id: "call_1", rev: 1, title: "A" };
    let s = applyEvent(initialState("main"), {
      event: "entity:changed",
      payload: { type: "call", call: call as never },
    });
    s = applyEvent(s, {
      event: "entity:changed",
      payload: {
        type: "call",
        call: { ...(call as object), title: "B" } as never,
      },
    });
    expect(s.entities.call.call_1?.title).toBe("B");
    s = applyEvent(s, {
      event: "entity:changed",
      payload: { type: "handoff", handoff: { item: { id: "i1" } } as never },
    });
    expect(s.entities.handoff.i1).toBeDefined();
    s = applyEvent(s, {
      event: "entity:changed",
      payload: {
        type: "speakers",
        call_id: "c",
        speakers: [{ id: "sp1" } as never],
      },
    });
    expect(s.entities.speaker.sp1).toBeDefined();
    for (const [kind, key, payload] of [
      ["item", "item", { id: "it1" }],
      ["person", "person", { id: "p1" }],
      ["topic", "topic", { id: "t1" }],
      ["agent", "agent", { id: "a1" }],
      ["source", "source", { id: "so1" }],
    ] as const) {
      s = applyEvent(s, {
        event: "entity:changed",
        payload: { type: kind, [key]: payload } as never,
      });
      expect(Object.keys(s.entities[kind])).toEqual([payload.id]);
    }
    s = applyEvent(s, {
      event: "entity:changed",
      payload: { type: "removed", kind: "call", id: "call_1" },
    });
    expect(s.entities.call.call_1).toBeUndefined();
    expect(
      applyEvent(s, {
        event: "entity:changed",
        payload: { type: "removed", kind: "glossary", id: "g" },
      }),
    ).toBe(s);
  });

  it("removing a call clears its progress, sections, speakers and related handoffs", () => {
    const call = { id: "call_1", rev: 1, title: "A" } as never;
    let s = applyEvent(initialState("main"), { event: "entity:changed", payload: { type: "call", call } });
    s = { ...s,
      outputs: { "call_1/summary": { call_id: "call_1", section: "summary", state: { type: "writing" } } as never, "call_10/summary": { call_id: "call_10", section: "summary", state: { type: "writing" } } as never },
      sections: { "call_1/summary": {} as never, "call_10/summary": {} as never },
      entities: { ...s.entities,
        speaker: { speaker_1: { id: "speaker_1", call_id: "call_1" } as never, speaker_10: { id: "speaker_10", call_id: "call_10" } as never },
        handoff: { item_1: { item: { id: "item_1", call: { id: "call_1" } } } as never, item_10: { item: { id: "item_10", call: { id: "call_10" } } } as never },
      },
    };
    s = applyEvent(s, { event: "entity:changed", payload: { type: "removed", kind: "call", id: "call_1" } });
    expect(s.outputs).toEqual({ "call_10/summary": expect.anything() });
    expect(s.sections).toEqual({ "call_10/summary": expect.anything() });
    expect(Object.keys(s.entities.speaker)).toEqual(["speaker_10"]);
    expect(Object.keys(s.entities.handoff)).toEqual(["item_10"]);
  });

  it("writes a command's returned record by identity, keeping the higher rev", () => {
    const item = { id: "it1", rev: 2, text: "A" };
    let s = applyRecord(initialState("main"), "item", {
      item,
      change_id: "ch1",
    }); // a *Mutation wraps its record
    expect(s.entities.item.it1).toEqual(item);
    expect(
      applyRecord(s, "item", {
        item: { ...item, rev: 1, text: "old" },
        change_id: "ch0",
      }),
    ).toBe(s); // stale answer
    s = applyRecord(s, "item", {
      item: { ...item, rev: 3, text: "B" },
      change_id: "ch2",
    });
    expect(s.entities.item.it1?.text).toBe("B");
    s = applyRecord(s, "source", { id: "so1", rev: 1 }); // a bare record
    expect(s.entities.source.so1).toBeDefined();
    s = applyRecord(s, "handoff", { item: { id: "i1", rev: 1 }, rev: null }); // keyed by its item
    expect(s.entities.handoff.i1).toBeDefined();
    s = applyRecord(s, "speaker", {
      speakers: [{ id: "sp1" }, { id: "sp2" }],
      change_id: "ch3",
    });
    expect(Object.keys(s.entities.speaker)).toEqual(["sp1", "sp2"]);
  });

  it("a rename's speakers replace the transcript Channel's, by identity, for that call only", () => {
    const spk = (id: string, call_id: string, n: number) => ({ id, call_id, label: { type: "unnamed", n } });
    const base = initialState("main");
    const open = {
      ...base,
      streams: { transcript_subscribe: { data: { call_id: "c1", speakers: [spk("a", "c1", 1), spk("b", "c1", 2)] }, error: null } },
    } as unknown as typeof base;
    const named = { id: "b", call_id: "c1", label: { type: "you" } };
    const s = applyRecord(open, "speaker", { speakers: [named], change_id: "ch" });
    expect(s.streams.transcript_subscribe?.data?.speakers.map((x) => x.label.type)).toEqual(["unnamed", "you"]);
    const other = applyRecord(open, "speaker", { speakers: [spk("z", "c2", 9)], change_id: "ch" });
    expect(other.streams.transcript_subscribe).toBe(open.streams.transcript_subscribe);
    const ev = applyEvent(open, { event: "entity:changed", payload: { type: "speakers", call_id: "c1", speakers: [named] } } as never);
    expect(ev.streams.transcript_subscribe?.data?.speakers[1].label.type).toBe("you");
  });

  it("keeps a section the core sent whole, by call and kind", () => {
    const section = { kind: "summary", state: { type: "ready" }, body_md: "x" } as never;
    const s = applyEvent(initialState("main"), { event: "entity:changed", payload: { type: "section", call_id: "c1", section } });
    expect(s.sections["c1/summary"]).toBe(section);
  });

  it("a fixed term's segment replaces that line in the transcript Channel, for that call only", () => {
    const seg = (id: string, call_id: string, text: string) => ({ id, call_id, text });
    const open = { ...initialState("main"), streams: { transcript_subscribe: { data: { call_id: "c1", segments: [seg("s1", "c1", "old")] }, error: null } } } as never;
    const fixed = withStreamSegment(open, seg("s1", "c1", "new") as never);
    expect(fixed.streams.transcript_subscribe?.data?.segments.map((x) => x.text)).toEqual(["new"]);
    expect(withStreamSegment(open, seg("s1", "c2", "x") as never)).toBe(open);
  });

  it("keeps outputs, jobs, sign-ins and the last navigation request", () => {
    let s = initialState("main");
    s = applyEvent(s, {
      event: "outputs:progress",
      payload: {
        call_id: "c1",
        status: "writing",
        section: "summary",
        state: { type: "writing" },
      },
    });
    s = applyEvent(s, {
      event: "jobs:progress",
      payload: { run: { id: "r1" } as never },
    });
    s = applyEvent(s, {
      event: "signin:progress",
      payload: { session_id: "x", provider: "claude" } as never,
    });
    s = applyEvent(s, { event: "nav:request", payload: { type: "today" } });
    expect(s.outputs["c1/summary"]?.status).toBe("writing");
    expect(s.jobs.r1).toBeDefined();
    expect(s.signin.x).toBeDefined();
    expect(s.nav).toEqual({ type: "today" });
  });

  it("cpt-noter-seq-call-page-review-outputs — rereads only for a transition of this call’s job", () => {
    const run: JobRunRow = { id: "run", job_id: "regen", name: "Regeneration", kind: "regeneration", call_id: "call", started_at: 0, finished_at: null, status: "queued", progress: null, counts: [], error: null };
    let s = applyEvent(initialState("main"), { event: "jobs:progress", payload: { run } });
    expect(s.outputJobChanges.call).toBe(run);
    const running: JobRunRow = { ...run, status: "running" };
    s = applyEvent(s, { event: "jobs:progress", payload: { run: running } });
    expect(s.outputJobChanges.call).toBe(running);
    s = applyEvent(s, { event: "jobs:progress", payload: { run: { ...running, progress: 0.5 } } });
    s = applyEvent(s, { event: "jobs:progress", payload: { run: { ...running, call_id: "other", id: "other-run" } } });
    expect(s.outputJobChanges.call).toBe(running);
    expect(s.jobs.run?.progress).toBe(0.5);
  });

  it("menu:fix_term counts each choice of the native Fix Term… item", () => {
    let s = initialState("main");
    expect(s.fixTerm).toBe(0);
    s = applyEvent(s, { event: "menu:fix_term", payload: {} });
    s = applyEvent(s, { event: "menu:fix_term", payload: {} });
    expect(s.fixTerm).toBe(2);
  });
});

describe("stream flush", () => {
  it("transcript: confirmed rows append, the hypothesis per channel is replaced, updates by id, gaps and marks at their time", () => {
    const out = reduceStream("transcript_subscribe", transcript(), [
      {
        seq: 1,
        event: { type: "hypothesis", segment: seg("h1", "mic", 1000, "hel") },
      },
      {
        seq: 2,
        event: { type: "hypothesis", segment: seg("h2", "mic", 1000, "hello") },
      },
      {
        seq: 3,
        event: { type: "hypothesis", segment: seg("h3", "sys", 1000, "hi") },
      },
      {
        seq: 4,
        event: { type: "confirmed", segment: seg("b", "mic", 1000, "hello") },
      },
      {
        seq: 5,
        event: {
          type: "segments_updated",
          segments: [seg("a", "mic", 0, "fixed")],
        },
      },
      {
        seq: 6,
        event: {
          type: "speakers_updated",
          speakers: [{ id: "sp1" } as never],
          relabelled_by_archive: false,
        },
      },
      {
        seq: 7,
        event: {
          type: "mark",
          mark: { id: "m2", call_id: "c1", at_ms: 5000, note: null },
        },
      },
      {
        seq: 8,
        event: {
          type: "mark",
          mark: { id: "m1", call_id: "c1", at_ms: 2000, note: null },
        },
      },
      {
        seq: 9,
        event: {
          type: "gap",
          gap: { call_id: "c1", t0_ms: 3000, t1_ms: 4000, reason: "paused" },
        },
      },
      { seq: 10, event: { type: "ended", reason: "call_stopped" } },
    ]);
    expect(out.segments.map((s) => [s.id, s.text])).toEqual([
      ["a", "fixed"],
      ["b", "hello"],
    ]);
    expect(out.hypotheses.map((h) => h.id)).toEqual(["h3"]); // the confirmed mic row removed its hypothesis
    expect(out.speakers.map((s) => s.id)).toEqual(["sp1"]);
    expect(out.marks.map((m) => m.id)).toEqual(["m1", "m2"]);
    expect(out.gaps).toHaveLength(1);
  });

  // cpt-noter-algo-ui-call-window-layout-content (#1162): the newest lag of each kind stays for the latency line.
  it("transcript: keeps the newest hypothesis and confirmed lag; a line without one keeps the last", () => {
    const lag = (ms: number, budget_ms: number) => ({ ms, budget_ms });
    const out = reduceStream("transcript_subscribe", transcript(), [
      { seq: 1, event: { type: "hypothesis", segment: seg("h1", "mic", 1000, "hel"), lag: lag(1400, 2000) } },
      { seq: 2, event: { type: "confirmed", segment: seg("b", "mic", 1000, "hello"), lag: lag(3100, 4000) } },
      { seq: 3, event: { type: "hypothesis", segment: seg("h2", "sys", 1000, "hi"), lag: null } },
      { seq: 4, event: { type: "confirmed", segment: seg("c", "sys", 2000, "hi there") } },
    ]);
    expect(out.hypothesis_lag).toEqual(lag(1400, 2000));
    expect(out.confirmed_lag).toEqual(lag(3100, 4000));
  });

  it("levels: keeps only the newest message", () => {
    const out = reduceStream(
      "levels_subscribe",
      { subscription_id: "s", last_seq: 0, levels: null },
      [
        { seq: 1, at_ms: 0, mic_db: -40, sys_db: null },
        { seq: 2, at_ms: 100, mic_db: -30, sys_db: -20 },
      ],
    );
    expect(out.levels?.seq).toBe(2);
  });

  it("cards: a repeated add or pin replaces by identity, a removed card frees its number, an older status loses", () => {
    const card = (id: string, number: number | null = 1, state = "shown") =>
      ({ id, number, state, merged_agents: [] }) as unknown as CardView;
    const start = {
      subscription_id: "s",
      call_id: "c1",
      visible: [card("x", 1)],
      earlier: [],
      pinned: [],
      status: { ...world.copilot, version: 5 },
      last_seq: 0,
      feedback: null,
    };
    const out = reduceStream("cards_subscribe", start, [
      { seq: 1, event: { type: "added", card: card("y", 2) } },
      { seq: 2, event: { type: "added", card: { ...card("y", 2), title: "again" } } },
      { seq: 3, event: { type: "updated", card: card("x", 1, "pinned") } },
      { seq: 4, event: { type: "removed", card_id: "y", state: "dismissed" } },
      { seq: 5, event: { type: "status", status: { ...world.copilot, version: 4, listening: true } } },
    ]);
    expect(out.visible.map((c) => [c.id, c.state])).toEqual([["x", "pinned"]]);
    expect(out.earlier.map((c) => [c.id, c.number, c.state, c.title])).toEqual([["y", null, "dismissed", "again"]]);
    expect(out.status.version).toBe(5);
    const late = reduceStream("cards_subscribe", out, [
      { seq: 6, event: { type: "dropped_late", agent: { id: "ag" } as never, trigger_at_ms: 0 } },
    ]);
    expect(late).toEqual(out);
    const undone = reduceStream("cards_subscribe", out, [{ seq: 6, event: { type: "updated", card: card("y", 2) } }]);
    expect(undone.visible.map((c) => [c.id, c.number])).toEqual([["y", 2], ["x", 1]]);
    expect(undone.earlier).toEqual([]);
  });

  it("cards: the real core's pin removes the card; unpin or undo adds it back once; a pin on an Earlier card marks it pinned there", () => {
    const card = (id: string, number: number | null = 1, state = "shown") =>
      ({ id, number, state, merged_agents: [] }) as unknown as CardView;
    const start = {
      subscription_id: "s",
      call_id: "c1",
      visible: [card("x", 1)],
      earlier: [card("old", null, "expired")],
      pinned: [],
      status: world.copilot,
      last_seq: 0,
      feedback: null,
    };
    const pinned = reduceStream("cards_subscribe", start, [{ seq: 1, event: { type: "removed", card_id: "x", state: "pinned" } }]);
    expect(pinned.visible).toEqual([]);
    expect(pinned.earlier.map((c) => [c.id, c.number, c.state])).toEqual([["x", null, "pinned"], ["old", null, "expired"]]);
    const back = reduceStream("cards_subscribe", pinned, [{ seq: 2, event: { type: "added", card: card("x", 2) } }]);
    expect(back.visible.map((c) => [c.id, c.number])).toEqual([["x", 2]]);
    expect(back.earlier.map((c) => c.id)).toEqual(["old"]);
    const earlierPin = reduceStream("cards_subscribe", back, [{ seq: 3, event: { type: "removed", card_id: "old", state: "pinned" } }]);
    expect(earlierPin.earlier.map((c) => [c.id, c.state])).toEqual([["old", "pinned"]]);
    expect(earlierPin.visible.map((c) => c.id)).toEqual(["x"]);
  });

  it("cards: a pin from Earlier cards (updated pinned, then removed pinned) never lifts the card into the stack", () => {
    const card = (id: string, number: number | null, state: string) =>
      ({ id, number, state, merged_agents: [] }) as unknown as CardView;
    const start = {
      subscription_id: "s", call_id: "c1", visible: [card("x", 1, "shown")], earlier: [card("old", null, "dismissed")],
      pinned: [], status: world.copilot, last_seq: 0, feedback: null,
    };
    const updated = reduceStream("cards_subscribe", start, [{ seq: 1, event: { type: "updated", card: card("old", null, "pinned") } }]);
    expect(updated.visible.map((c) => c.id)).toEqual(["x"]);
    expect(updated.earlier.map((c) => [c.id, c.state])).toEqual([["old", "pinned"]]);
    const removed = reduceStream("cards_subscribe", updated, [{ seq: 2, event: { type: "removed", card_id: "old", state: "pinned" } }]);
    expect(removed.visible.map((c) => c.id)).toEqual(["x"]);
    expect(removed.earlier.map((c) => [c.id, c.state])).toEqual([["old", "pinned"]]);
  });

  it("cards: applied as the core sent them", () => {
    const card = (id: string, state = "shown") =>
      ({ id, state, merged_agents: [] }) as unknown as CardView;
    const start = {
      subscription_id: "s",
      call_id: "c1",
      visible: [card("x")],
      earlier: [],
      pinned: [],
      status: world.copilot,
      last_seq: 0,
      feedback: null,
    };
    const out = reduceStream("cards_subscribe", start, [
      { seq: 1, event: { type: "added", card: card("y") } },
      {
        seq: 2,
        event: { type: "updated", card: { ...card("y"), title: "T" } },
      },
      {
        seq: 3,
        event: {
          type: "merged",
          card_id: "y",
          merged_agents: [{ id: "ag" } as never],
        },
      },
      { seq: 4, event: { type: "removed", card_id: "x", state: "dismissed" } },
      {
        seq: 5,
        event: {
          type: "key_feedback",
          key: 1,
          outcome: "pinned",
          card_id: "y",
        },
      },
      {
        seq: 6,
        event: { type: "expired", card_id: "y", reason: "timeout" } as never,
      },
      {
        seq: 7,
        event: {
          type: "status",
          status: { ...world.copilot, listening: false },
        },
      },
      {
        seq: 8,
        event: {
          type: "dropped_late",
          agent: { id: "ag" } as never,
          trigger_at_ms: 0,
        },
      },
    ]);
    expect(out.visible).toEqual([]);
    expect(out.earlier.map((c) => [c.id, c.state])).toEqual([
      ["y", "expired"],
      ["x", "dismissed"],
    ]);
    expect(out.earlier[0]?.title).toBe("T");
    expect(out.earlier[0]?.merged_agents).toHaveLength(1);
    expect(out.feedback).toEqual({ key: 1, outcome: "pinned", card_id: "y" });
    expect(out.status.listening).toBe(false);
  });

  it("ask and self-test: messages kept in order as sent", () => {
    const out = reduceStream(
      "self_test_run",
      { subscription_id: "s", last_seq: 0, messages: [] },
      [
        { seq: 1, event: { type: "levels", mic_db: -20, sys_db: null } },
        { seq: 2, event: { type: "passed" } as never },
      ],
    );
    expect(out.messages.map((m) => m.seq)).toEqual([1, 2]);
    const ask = reduceStream(
      "ask_start",
      { thread_id: "t", turn_id: "u", subscription_id: "s", messages: [] },
      [
        {
          seq: 1,
          event: { type: "started", runtime: "local", mode: "local_only" },
        },
      ],
    );
    expect(ask.messages).toHaveLength(1);
  });
});
