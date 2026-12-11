import { afterEach, describe, expect, it, vi } from "vitest";

import { FakeCore } from "./fake-core";
import { createCore, type AgentMutation, type AgentSharesMutation, type AgentSkill, type AgentSkillVersionBody, type AgentSkillVersions, type AgentView, type AgentsView, type AskMsg, type CardMsg, type RoleReview, type CardMutation, type CardsSnapshot, type CopilotStatus, type CaptureState, type ItemView, type LevelsMsg, type TranscriptMsg } from "../bindings";

const cores: FakeCore[] = [];
const core = (window: "main" | "call-screen" | "settings" | "first-run" = "call-screen") => {
  const fake = new FakeCore({ window });
  cores.push(fake);
  return fake;
};

afterEach(() => {
  cores.splice(0).forEach((fake) => fake.dispose());
  vi.useRealTimers();
});

describe("fake core stream and record parity", () => {
  // #1162, #1163: as the core does, Show latency and Text size reach the call window through window:call.
  it("puts Show latency and Text size into the call window state and republishes it", async () => {
    const fake = core("settings");
    const heard: { show_latency?: boolean; text_size_pct?: number }[] = [];
    await fake.listen("window:call", (payload) => void heard.push(payload as never));
    const { call_screen, rev } = fake.world.settings;
    await fake.invoke("settings_update", { rev, section: { section: "call_screen", value: { ...call_screen, show_latency: true, text_size_pct: 120 } } });
    expect(heard.at(-1)).toMatchObject({ show_latency: true, text_size_pct: 120 });
  });

  it("does not carry handoff edits into a fresh core with a fresh world", async () => {
    const first = core("main");
    await first.invoke("handoff_edit", { item_id: "itm_replay", rev: 1, prompt_md: "private edit" });

    const second = core("main");
    const handoff = await second.invoke("handoff_get", { item_id: "itm_replay" }) as { rev: number; edited: boolean; prompt_md: string };

    expect(handoff).toMatchObject({ rev: 1, edited: false });
    expect(handoff.prompt_md).not.toContain("private edit");
  });

  it("rebinds handler state when a core replaces its world", async () => {
    const first = core("main");
    await first.invoke("handoff_edit", { item_id: "itm_replay", rev: 1, prompt_md: "old world edit" });
    const fresh = core("main");

    first.setWorld(fresh.world);
    const handoff = await first.invoke("handoff_get", { item_id: "itm_replay" }) as { edited: boolean; prompt_md: string };
    expect(handoff).toMatchObject({ edited: false });
    expect(handoff.prompt_md).not.toContain("old world edit");
  });

  // #1306: lines the live capture confirms after a naming are capture data (no change rows), not a later edit of the naming
  it("undoes and redoes a live call's naming while the capture keeps confirming lines", async () => {
    vi.useFakeTimers();
    const fake = core("main");
    const api = createCore(fake);
    const callId = fake.world.app.capture.call_id!;
    const transcript = () => fake.world.transcripts.find((t) => t.call_id === callId)!;
    expect(fake.world.live_script.some((e) => e.type === "confirmed")).toBe(true);
    const lines = () => transcript().segments.length;
    const named = await api.transcriptNameSpeakers({ call_id: callId, assignments: [{ speaker_id: "spk_3", person: { type: "existing", person_id: "per_pavel" } }] });
    expect(named.status).toBe("ok");
    if (named.status !== "ok") return;
    const target = { type: "change" as const, change_id: named.data.change_id };
    const label = () => transcript().speakers.find((s) => s.id === "spk_3")!.label.type;

    const atNaming = lines();
    await fake.invoke("transcript_subscribe", { call_id: callId }, () => {});
    await vi.advanceTimersByTimeAsync(fake.world.live_script.length * fake.world.script_interval_ms);
    expect(lines()).toBeGreaterThan(atNaming);
    const captured = transcript().segments.slice(atNaming).map((s) => s.id);

    expect(await api.changeUndo({ target })).toMatchObject({ status: "ok", data: { undone: 1, skipped_edited_later: 0 } });
    expect(label()).toBe("unnamed");
    expect(transcript().segments.slice(atNaming).map((s) => s.id)).toEqual(captured);
    expect(await api.changeRedo({ target })).toMatchObject({ status: "ok", data: { skipped_edited_later: 0 } });
    expect(label()).toBe("person");
    expect(transcript().segments.slice(atNaming).map((s) => s.id)).toEqual(captured);
  });

  it("partially redoes speaker naming without replacing output text edited after undo", async () => {
    const fake = core("main");
    const api = createCore(fake);
    const call = await api.callGet({ call_id: "call_backend" });
    expect(call.status).toBe("ok");
    if (call.status !== "ok") return;
    const speaker = call.data.speakers.find((item) => item.label.type === "person");
    expect(speaker).toBeDefined();
    if (!speaker) return;
    const output = await api.outputsGet({ call_id: "call_backend" });
    expect(output.status).toBe("ok");
    if (output.status !== "ok") return;
    const summary = output.data.sections.find((item) => item.kind === "summary");
    expect(summary).toBeDefined();
    if (!summary?.rev || !summary.summary_id) return;
    const summaryId = summary.summary_id;

    expect((await api.outputEdit({ call_id: "call_backend", summary_id: summaryId, rev: summary.rev, body_md: `${speaker.label.type === "person" ? speaker.label.person.display_name : ""} owns this.` })).status).toBe("ok");
    const named = await api.transcriptNameSpeakers({ call_id: "call_backend", assignments: [{ speaker_id: speaker.id, person: { type: "new", display_name: "Renamed Person" } }] });
    expect(named.status).toBe("ok");
    if (named.status !== "ok") return;
    const target = { type: "change" as const, change_id: named.data.change_id };
    expect((await api.changeUndo({ target })).status).toBe("ok");
    const undoneOutput = await api.outputsGet({ call_id: "call_backend" });
    expect(undoneOutput.status).toBe("ok");
    if (undoneOutput.status !== "ok") return;
    const undoneSummary = undoneOutput.data.sections.find((item) => item.summary_id === summaryId);
    expect(undoneSummary).toBeDefined();
    if (!undoneSummary?.rev) return;
    expect((await api.outputEdit({ call_id: "call_backend", summary_id: summaryId, rev: undoneSummary.rev, body_md: "My later edit must survive." })).status).toBe("ok");

    // the naming's batch also holds the participant row it added (#1097)
    expect(await api.changeRedo({ target })).toEqual({ status: "ok", data: { undone: 3, skipped_edited_later: 2 } });
    const redoneCall = await api.callGet({ call_id: "call_backend" });
    expect(redoneCall.status).toBe("ok");
    if (redoneCall.status !== "ok") return;
    expect(redoneCall.data.speakers.find((item) => item.id === speaker.id)?.label).toMatchObject({ type: "person", person: { display_name: "Renamed Person" } });
    const finalOutput = await api.outputsGet({ call_id: "call_backend" });
    expect(finalOutput.status).toBe("ok");
    if (finalOutput.status !== "ok") return;
    expect(finalOutput.data.sections.find((item) => item.summary_id === summaryId)?.body_md).toBe("My later edit must survive.");
  });

  it("shares events only among cores for the same world and drops listeners on dispose", async () => {
    const first = core("main");
    const peer = new FakeCore({ window: "main", world: first.world });
    const unrelated = core("main");
    cores.push(peer);
    const heardByPeer = vi.fn();
    const heardByUnrelated = vi.fn();
    await peer.listen("entity:changed", heardByPeer);
    await unrelated.listen("entity:changed", heardByUnrelated);

    const event = { type: "removed", kind: "call", id: "call_fake" } as const;
    first.emit("entity:changed", event);
    expect(heardByPeer).toHaveBeenCalledTimes(1);
    expect(heardByUnrelated).not.toHaveBeenCalled();

    peer.dispose();
    first.emit("entity:changed", event);
    expect(heardByPeer).toHaveBeenCalledTimes(1);
  });

  it("clears an in-flight handoff when its owning core is disposed", async () => {
    const first = core("main");
    const world = first.world;
    const peer = new FakeCore({ window: "main", world });
    cores.push(peer);
    const started = await first.invoke("handoff_generate", { item_id: "itm_replay", regenerate: true }) as { state: { type: string } };
    expect(started.state).toEqual({ type: "generating" });

    first.dispose();
    const current = await peer.invoke("handoff_get", { item_id: "itm_replay" }) as { state: { type: string } };
    expect(current.state).toEqual({ type: "ready" });
  });

  it("cpt-noter-seq-call-screen-stop-at-call-end imports only the next invitation when splitting", async () => {
    const fake = core();
    const event = fake.world.today.today[0]!;
    event.attendees = [{ name: "hidden@example.test", person: null, email: "hidden@example.test" }];
    const current = fake.world.app.capture;
    current.notice = {
      type: "new_meeting", event: { id: event.event_id, title: event.title, starts_at: event.starts_at, ends_at: event.ends_at },
      app_name: "Zoom", detected_at: fake.world.now, expires_at: fake.world.now + 60_000, default_choice: "start_as_new_call",
    };
    const next = await fake.invoke("capture_answer_new_meeting", { call_id: current.call_id, choice: "start_as_new_call" }) as CaptureState;
    expect(fake.world.calls.find((c) => c.id === next.call_id)).toMatchObject({ participants: [], invited_guests: ["Guest"], title: event.title });
  });

  it("creates a call row and live transcript on capture start, then stops the row and transcript", async () => {
    const fake = core();
    const other = new FakeCore({ window: "main", world: fake.world });
    cores.push(other);
    fake.world.app.capture.phase = "idle";
    fake.world.app.capture.call_id = null;
    const capture = await fake.invoke("capture_start", { source: "menu_bar", sensitive: false }) as CaptureState;
    expect(fake.world.calls.find((c) => c.id === capture.call_id)?.status).toBe("recording");
    const messages: TranscriptMsg[] = [];
    await other.invoke("transcript_subscribe", { call_id: capture.call_id }, (m) => messages.push(m as TranscriptMsg));
    await fake.invoke("capture_stop", { call_id: capture.call_id });
    expect(fake.world.calls.find((c) => c.id === capture.call_id)?.status).not.toBe("recording");
    expect(messages.at(-1)?.event).toEqual({ type: "ended", reason: "call_stopped" });
  });

  it("discard removes the call's transcript, detail and items and emits removed", async () => {
    const fake = core();
    fake.world.app.capture.phase = "idle";
    fake.world.app.capture.call_id = null;
    const capture = await fake.invoke("capture_start", { source: "menu_bar", sensitive: false }) as CaptureState;
    const row = fake.world.calls.find((c) => c.id === capture.call_id)!;
    const detail = structuredClone(fake.world.call_details[0]!);
    detail.call = row;
    fake.world.call_details.push(detail);
    const item = structuredClone(fake.world.items[0]!);
    item.id = "discard-item";
    item.call.id = row.id;
    fake.world.items.push(item);
    const messages: TranscriptMsg[] = [];
    const subscription = await fake.invoke("transcript_subscribe", { call_id: row.id }, (m) => messages.push(m as TranscriptMsg)) as { subscription_id: string };
    const removed = vi.spyOn(fake, "emit");
    await fake.invoke("capture_discard", { call_id: row.id });
    expect(fake.world.calls.some((c) => c.id === row.id)).toBe(false);
    expect(fake.world.transcripts.some((t) => t.call_id === row.id)).toBe(false);
    expect(fake.world.call_details.some((d) => d.call.id === row.id)).toBe(false);
    expect(fake.world.items.some((i) => i.call.id === row.id)).toBe(false);
    expect(messages.at(-1)?.event).toEqual({ type: "ended", reason: "discarded" });
    expect(await fake.invoke("stream_unsubscribe", { subscription_id: subscription.subscription_id })).toEqual({});
    expect(removed).toHaveBeenCalledWith("entity:changed", { type: "removed", kind: "call", id: row.id });
  });

  it("creates blank items even with an empty fixture and pins a card without copying fixture fields", async () => {
    const fake = core("call-screen");
    fake.world.items = [];
    const made = await fake.invoke("item_create", { call_id: "call_backend", kind: "risk", text: "New risk" }) as { item: ItemView };
    expect(made.item).toMatchObject({ owner: null, due: null, topic: null, spans: [], carried_from: null });
    expect(made.item.lang).toBeTruthy();
    expect(made.item).not.toHaveProperty("undefined");
    const fixture = fake.world.items[0]!;
    fake.world.items.push({ ...fixture, id: "fixture", owner: { id: "per_anna", display_name: "Anna", short_name: "Anna", initials: "A", is_you: false }, due: "2026-10-17", spans: [{ call_id: "call_backend", t0_ms: 1, t1_ms: 2, channel: null }] } as never);
    const pinned = await fake.invoke("card_pin", { card_id: "card_1" }) as { item: ItemView };
    expect(pinned.item).toMatchObject({ owner: null, due: null, topic: null, spans: [], carried_from: null });
  });

  it("reports a hotkey conflict when another action owns the shortcut", async () => {
    const fake = core("settings");
    const target = fake.world.hotkeys.bindings.find((b) => b.action === "start_stop")!;
    const owner = fake.world.hotkeys.bindings.find((b) => b.action === "open_call_screen")!;
    await expect(fake.invoke("hotkey_set", { action: target!.action, shortcut: owner!.shortcut! })).rejects.toMatchObject({
      code: "hotkey_conflict",
      detail: { type: "hotkey_owner", owner: owner!.action },
    });
  });

  it("keeps levels flowing after thirty seconds and stops after unsubscribe", async () => {
    vi.useFakeTimers();
    const fake = core();
    const levels: LevelsMsg[] = [];
    const handle = await fake.invoke("levels_subscribe", {}, (m) => levels.push(m as LevelsMsg)) as { subscription_id: string };
    await vi.advanceTimersByTimeAsync(30_100);
    expect(levels.length).toBeGreaterThan(300);
    const count = levels.length;
    await fake.invoke("stream_unsubscribe", { subscription_id: handle.subscription_id });
    await vi.advanceTimersByTimeAsync(500);
    expect(levels).toHaveLength(count);
  });

  it("keeps one live script across windows while each transcript subscriber continues after its snapshot", async () => {
    vi.useFakeTimers();
    const fake = core();
    const other = new FakeCore({ window: "main", world: fake.world });
    cores.push(other);
    fake.world.live_script = ["s1", "s2", "s3"].map((id) => ({ type: "confirmed" as const, segment: { id, call_id: "call_live", channel: "mic", t0_ms: 1, t1_ms: 2, text: id } as never }));
    fake.world.script_interval_ms = 100;
    const firstMessages: TranscriptMsg[] = [];
    const secondMessages: TranscriptMsg[] = [];
    const first = await createCore(fake).transcriptSubscribe({ call_id: "call_live" }, (m) => firstMessages.push(m));
    const second = await createCore(other).transcriptSubscribe({ call_id: "call_live" }, (m) => secondMessages.push(m));
    expect(first.status).toBe("ok");
    expect(second.status).toBe("ok");
    if (first.status !== "ok" || second.status !== "ok") return;
    expect(second.data.last_seq).toBe(first.data.last_seq + 1);
    await vi.advanceTimersByTimeAsync(300);
    expect(firstMessages.map((m) => m.seq)).toEqual([first.data.last_seq + 1, first.data.last_seq + 2, first.data.last_seq + 3]);
    expect(secondMessages.map((m) => m.seq)).toEqual([second.data.last_seq + 1, second.data.last_seq + 2]);
    const ids = fake.world.transcripts.find((t) => t.call_id === "call_live")!.segments.map((s) => s.id);
    expect(ids.filter((id) => /^s\d$/.test(id))).toEqual(["s1", "s2", "s3"]);
  });

  it("does not let an earlier replay timer stop a replay after a seek", async () => {
    vi.useFakeTimers();
    const fake = core();
    fake.world.app.capture.phase = "idle";
    await fake.invoke("audio_play", { call_id: "call_backend", from_ms: 0 });
    await vi.advanceTimersByTimeAsync(2_500);
    await fake.invoke("audio_play", { call_id: "call_backend", from_ms: 2_500 });
    await vi.advanceTimersByTimeAsync(500);
    expect(fake.playback.playing).toBe(true);
  });

  it("prepare refuses a missing or unsupported CLI, as the real core does", async () => {
    const fake = core("settings");
    const claude = fake.world.app.accounts.accounts.find((a) => a.provider === "claude")!;
    claude.cli = { ...claude.cli, installed: false, path: null, version: null };
    await expect(fake.invoke("account_signin_prepare", { provider: "claude" })).rejects.toMatchObject({ code: "cli_missing" });
    claude.cli = { ...claude.cli, installed: true, supported: false };
    await expect(fake.invoke("account_signin_prepare", { provider: "claude" })).rejects.toMatchObject({ code: "cli_version_unsupported" });
  });

  it("installing Ollama leaves the local runtime installed and running", async () => {
    vi.useFakeTimers();
    const fake = core("settings");
    const local = fake.world.app.accounts.local;
    Object.assign(local, { running: false, cli: { ...local.cli, installed: false, path: null } });
    await fake.invoke("cli_install", { tool: "ollama" });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(fake.world.app.accounts.local).toMatchObject({ running: true, cli: { installed: true } });
  });

  it("a rename to a taken name is refused before the revision is looked at, as the real core does", async () => {
    const fake = core("main");
    const [a, b] = fake.world.topics;
    await expect(fake.invoke("topic_rename", { topic_id: a.id, rev: a.rev + 7, name: b.name })).rejects.toMatchObject({ code: "invalid_input", detail: { rule: "duplicate" } });
  });

  it("stopping Ask keeps the partial answer and cancels the remaining response", async () => {
    vi.useFakeTimers();
    const fake = core("main");
    const messages: AskMsg[] = [];
    const handle = await fake.invoke("ask_start", { question: "What did we agree about the websocket notifications?", scope: {} }, (m) => messages.push(m as AskMsg)) as { turn_id: string; thread_id: string };
    await vi.advanceTimersByTimeAsync(900);
    const partial = messages.flatMap((m) => m.event.type === "delta" ? [m.event.text] : []).join("");
    expect(partial.length).toBeGreaterThan(0);
    await fake.invoke("ask_stop", { turn_id: handle.turn_id });
    await vi.advanceTimersByTimeAsync(5_000);
    const thread = await fake.invoke("ask_thread_get", { thread_id: handle.thread_id }) as { turns: Array<{ answer_md: string; stopped: boolean; found: boolean }> };
    expect(thread.turns[0]).toMatchObject({ answer_md: partial, stopped: true, found: false });
    expect(thread.turns[0]?.answer_md).not.toContain("notification service");
  });

  it("an Ask question none of whose words is in scope answers not found, with no citations and no streamed text", async () => {
    vi.useFakeTimers();
    const fake = core("main");
    const messages: AskMsg[] = [];
    await fake.invoke("ask_start", { question: "Zzqx quuxplan frobnicate", scope: {} }, (m) => messages.push(m as AskMsg));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(messages.map((m) => m.event.type)).toEqual(["started", "done"]);
    expect(messages.at(-1)?.event).toMatchObject({ answer: { found: false, citations: [], answer_md: "I could not find this in your calls." } });
  });
});

describe("fake core held download", () => {
  // As harness.hold_next_download on the real core: the download waits at a percent until released.
  it("holds the next download at a percent until it is released", async () => {
    vi.useFakeTimers();
    const fake = core("first-run").holdNextDownload(62);
    for (const b of fake.world.app.setup.models.bundles) Object.assign(b, { state: "pending", done_mb: 0, selected: true });
    await fake.invoke("models_download", { action: "start", bundles: null });
    await vi.advanceTimersByTimeAsync(5_000);
    const { models } = fake.world.app.setup;
    expect(models.bundles.every((b) => b.state === "downloading")).toBe(true);
    expect(Math.round((100 * models.done_mb) / models.total_mb)).toBe(62);
    fake.releaseDownload();
    expect(models.bundles.every((b) => b.state === "ready")).toBe(true);
    expect(models.done_mb).toBe(models.total_mb);
  });
});

describe("fake core pinned cards and agent states", () => {
  it("unpins the card's own item, not another pin with the same title", async () => {
    const fake = core("call-screen");
    const [one, two] = fake.world.cards;
    two.title = one.title;
    const first = (await fake.invoke("card_pin", { card_id: one.id })) as CardMutation;
    const second = (await fake.invoke("card_pin", { card_id: two.id })) as CardMutation;
    await fake.invoke("card_unpin", { card_id: two.id });
    const left = fake.world.items.filter((i) => i.created_by === "pin").map((i) => i.id);
    expect(left).toContain(first.item?.id);
    expect(left).not.toContain(second.item?.id);
  });

  it("keeps a held card's remaining display time and expires it that long after release", async () => {
    vi.useFakeTimers();
    const fake = core("call-screen");
    const card = fake.world.cards[0];
    card.expires_at = Date.now() + 1_000;
    const events: CardMsg["event"][] = [];
    await fake.invoke("cards_subscribe", { call_id: "call_live" }, (m) => void events.push((m as CardMsg).event));
    await vi.advanceTimersByTimeAsync(400);
    await fake.invoke("card_set_held", { card_id: card.id, held: true });
    await vi.advanceTimersByTimeAsync(5_000); // well past the original deadline
    expect(card).toMatchObject({ state: "held", number: 1 });
    await fake.invoke("card_set_held", { card_id: card.id, held: false });
    expect(card.state).toBe("shown");
    await vi.advanceTimersByTimeAsync(500);
    expect(card.state).toBe("shown"); // 600 ms were left
    await vi.advanceTimersByTimeAsync(200);
    expect(card).toMatchObject({ state: "expired", number: null });
    expect(events).toContainEqual({ type: "expired", card_id: card.id, reason: "timeout" });
  });

  it("takes a pinned card off the stack, and unpin streams it back in", async () => {
    const fake = core("call-screen");
    const events: CardMsg["event"][] = [];
    await fake.invoke("cards_subscribe", { call_id: "call_live" }, (m) => void events.push((m as CardMsg).event));
    const pinned = (await fake.invoke("card_pin", { card_id: "card_2" })) as CardMutation;
    expect(pinned.card).toMatchObject({ state: "pinned", number: null });
    expect(events.at(-1)).toEqual({ type: "removed", card_id: "card_2", state: "pinned" });
    expect(fake.world.items.find((i) => i.id === pinned.item?.id)?.created_by).toBe("pin");
    const back = (await fake.invoke("card_unpin", { card_id: "card_2" })) as CardMutation;
    expect(back.card).toMatchObject({ state: "shown", number: 2 });
    expect(events.at(-1)).toMatchObject({ type: "added", card: { id: "card_2", number: 2 } });
  });

  it("recomputes an agent's status when it is switched on, and disabled wins when it is switched off", async () => {
    const fake = core("main");
    const { agent: added } = (await fake.invoke("agent_create", { template: "finance", name: null })) as AgentMutation;
    const on = (await fake.invoke("agent_update", { agent_id: added.id, rev: added.rev, patch: { enabled: true } })) as AgentMutation;
    expect(on.agent.status).toEqual({ type: "ok" });
    const designer = fake.world.agents.agents.find((a) => a.id === "agt_designer")!;
    const off = (await fake.invoke("agent_update", { agent_id: designer.id, rev: designer.rev, patch: { enabled: false } })) as AgentMutation;
    expect(off.agent.status).toEqual({ type: "disabled" });
    const again = (await fake.invoke("agent_update", { agent_id: designer.id, rev: off.agent.rev, patch: { enabled: true } })) as AgentMutation;
    expect(again.agent.status).toMatchObject({ type: "paused", reason: "no_key" });
  });

  it("restores every share when the batch of a share set is undone", async () => {
    const fake = core("main");
    const [pm, architect] = fake.world.agents.agents;
    const saved = (await fake.invoke("agents_set_shares", { shares: [{ agent_id: pm.id, rev: pm.rev, budget_share: 30 }, { agent_id: architect.id, rev: architect.rev, budget_share: 10 }] })) as AgentSharesMutation;
    await fake.invoke("change_undo", { target: { type: "batch", batch_id: saved.batch_id } });
    expect([pm.budget_share, architect.budget_share]).toEqual([20, 20]);
  });
});

describe("fake core copilot parity", () => {
  const cardStream = async (fake: FakeCore) => {
    const events: CardMsg["event"][] = [];
    await fake.invoke("cards_subscribe", { call_id: "call_live" }, (m) => void events.push((m as CardMsg).event));
    return events;
  };

  it("answers a card key as the core does: nothing while unregistered, then pin, dismiss and no_card", async () => {
    const fake = core("call-screen");
    const events = await cardStream(fake);
    fake.world.copilot.card_keys.registered = false;
    expect(fake.cardKey("call_live", 1, false)).toBeNull();
    fake.world.copilot.card_keys.registered = true;
    expect(fake.cardKey("call_live", 1, false)).toBe("pinned");
    expect(fake.world.cards.find((c) => c.id === "card_1")?.state).toBe("pinned");
    expect(fake.cardKey("call_live", 3, true)).toBeNull();
    fake.world.copilot.card_keys.dismiss_keys = true;
    fake.world.copilot.card_keys.conflicts = ["Ctrl+Alt+Shift+Super+3"];
    expect(fake.cardKey("call_live", 3, true)).toBeNull();
    fake.world.copilot.card_keys.conflicts = [];
    expect(fake.cardKey("call_live", 3, true)).toBe("dismissed");
    expect(fake.cardKey("call_live", 3, true)).toBe("no_card");
    expect(events.filter((e) => e.type === "key_feedback")).toEqual([
      { type: "key_feedback", key: 1, outcome: "pinned", card_id: "card_1" },
      { type: "key_feedback", key: 3, outcome: "dismissed", card_id: "card_3" },
      { type: "key_feedback", key: 3, outcome: "no_card", card_id: null },
    ]);
  });

  it("streams Catch-up: its first line, then the finished card", async () => {
    vi.useFakeTimers();
    const fake = core("call-screen");
    const events = await cardStream(fake);
    await fake.invoke("copilot_catch_up", { call_id: "call_live" });
    await vi.advanceTimersByTimeAsync(800);
    expect(events.at(-1)).toMatchObject({ type: "added", card: { kind: "catch_up", state: "streaming", body: null } });
    await vi.advanceTimersByTimeAsync(1_500);
    const done = events.at(-1);
    expect(done).toMatchObject({ type: "updated", card: { kind: "catch_up", state: "shown" } });
    expect(done?.type === "updated" && done.card.body).toBeTruthy();
  });

  it("expires a shown card when its display time runs out, but not a held one", async () => {
    vi.useFakeTimers();
    const fake = core("call-screen");
    const at = Date.now();
    const [one, two] = fake.world.cards;
    Object.assign(one, { expires_at: at + 1_000 });
    Object.assign(two, { expires_at: at + 1_000, state: "held" });
    const events = await cardStream(fake);
    await vi.advanceTimersByTimeAsync(1_100);
    expect(events).toContainEqual({ type: "expired", card_id: one.id, reason: "timeout" });
    expect(one).toMatchObject({ state: "expired", number: null });
    expect(two).toMatchObject({ state: "held", number: 2 });
  });

  it("refuses solicited help while the copilot cannot run", async () => {
    const fake = core("call-screen");
    const ask = () => fake.invoke("copilot_catch_up", { call_id: "call_live" });
    fake.world.app.degraded.states.push({ type: "copilot_off", call_id: "call_live", reason: "sensitive_no_local_model" });
    await expect(ask()).rejects.toMatchObject({ code: "copilot_off" });
    fake.world.app.degraded.states.pop();
    fake.world.copilot.council = "off";
    await expect(fake.invoke("copilot_ask_about_call", { call_id: "call_live", question: "Who owns it?" })).rejects.toMatchObject({ code: "copilot_off" });
    fake.world.copilot.council = "fused";
    fake.world.copilot.budget.level = "paused";
    await expect(ask()).rejects.toMatchObject({ code: "budget_paused" });
  });

  it("names the sensitive mode in the status when the live call is made sensitive", async () => {
    const fake = core("call-screen");
    const heard: CopilotStatus[] = [];
    await fake.listen("copilot:status", (p) => void heard.push(p as CopilotStatus));
    await fake.invoke("capture_set_sensitive", { call_id: "call_live", sensitive: true });
    expect(heard.at(-1)?.mode).toBe("sensitive_local");
  });

  it("ends a timed mute by itself", async () => {
    vi.useFakeTimers();
    const fake = core("call-screen");
    const heard: CopilotStatus[] = [];
    await fake.listen("copilot:status", (p) => void heard.push(p as CopilotStatus));
    await fake.invoke("copilot_mute", { call_id: "call_live", scope: { type: "for_minutes", minutes: 1 } });
    expect(heard.at(-1)?.muted).not.toBeNull();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(heard.at(-1)?.muted).toBeNull();
  });
});

describe("fake core agents and credentials", () => {
  const designer = (fake: FakeCore) => fake.world.agents.agents.find((a) => a.id === "agt_designer")!;

  it("takes a paused agent off pause when its key arrives", async () => {
    const fake = core("settings");
    await fake.invoke("api_key_set", { provider: "codex", key: "sk-codex-12345678" });
    expect(fake.world.agents.runtimes.find((r) => r.runtime === "codex_api_key")).toMatchObject({ available: true, reason: null });
    expect(designer(fake).status).toEqual({ type: "ok" });
  });

  it("offers the signed-in account of the same tool as the fix, and the fix can be undone", async () => {
    const fake = core("main");
    fake.world.app.accounts.accounts.find((a) => a.provider === "chatgpt")!.cli.installed = true;
    await fake.invoke("account_use_existing", { provider: "chatgpt", personal_use_confirmed: true });
    expect(fake.world.agents.runtimes.find((r) => r.runtime === "chatgpt_account")?.available).toBe(true);
    const agent = designer(fake);
    expect(agent.status).toMatchObject({ type: "paused", fix: "chatgpt_account" });
    const fixed = (await fake.invoke("agent_update", { agent_id: agent.id, rev: agent.rev, patch: { runtime: "chatgpt_account" } })) as AgentMutation;
    expect(fixed.agent).toMatchObject({ runtime: "chatgpt_account", status: { type: "ok" } });
    await fake.invoke("change_undo", { target: { type: "change", change_id: fixed.change_id } });
    expect(designer(fake)).toMatchObject({ runtime: "codex_api_key", status: { type: "paused", fix: "chatgpt_account" } });
  });

  it("creates a new agent on the account that was made the default for new agents", async () => {
    const fake = core("main");
    await fake.invoke("account_use_existing", { provider: "claude", personal_use_confirmed: true });
    await fake.invoke("account_bind_agents", { provider: "claude", agent_ids: [], default_for_new_agents: true });
    const { agent } = (await fake.invoke("agent_create", { template: "qa", name: null })) as AgentMutation;
    expect(agent.runtime).toBe("claude_account");
  });
});

describe("fake core council modes", () => {
  it("rates an agent's review, clears the rating, and refuses an id that is not a review", async () => {
    const fake = core("main");
    const section = fake.world.outputs[0].sections[0];
    const architect = fake.world.agents.agents[1];
    section.reviews.push({ agent: { id: architect.id, name: architect.name, badge: architect.badge }, summary_id: "sum_review", rev: 1, body_md: "Five sentences.", writer: fake.world.outputs.flatMap((o) => o.sections).find((s) => s.writer)!.writer!, user_edited: false });
    const up = (await fake.invoke("role_review_rate", { summary_id: "sum_review", rating: "up" })) as RoleReview;
    expect(up.rating).toBe("up");
    const cleared = (await fake.invoke("role_review_rate", { summary_id: "sum_review", rating: null })) as RoleReview;
    expect(cleared.rating).toBeNull();
    await expect(fake.invoke("role_review_rate", { summary_id: "sum_nope", rating: "down" })).rejects.toMatchObject({ code: "not_found" });
  });

  it("reads one council row per call type with the agents that run on it", async () => {
    const fake = core("main");
    fake.world.agents.agents[0].enabled = false;
    const view = (await fake.invoke("agents_get", {})) as AgentsView;
    expect(view.council.map((r) => r.call_type)).toEqual(fake.world.call_types.call_types.map((t) => t.id));
    expect(view.council.find((r) => r.call_type === "planning")?.agents).toEqual(view.agents.slice(1).map((a) => a.id));
    expect(view.council.find((r) => r.call_type === "standup")).toMatchObject({ live: "fused", post_call: "parallel", agents: [] });
  });

  it("refuses a share that takes the total over 100 % and saves a whole set of shares at once", async () => {
    const fake = core("main");
    const [pm, architect] = fake.world.agents.agents;
    const over = { code: "invalid_input", detail: { type: "validation", field: "budget_share", rule: "out_of_range" } };
    await expect(fake.invoke("agent_update", { agent_id: pm.id, rev: pm.rev, patch: { budget_share: 32 } })).rejects.toMatchObject(over);
    expect(pm.budget_share).toBe(20);
    const shares = (budget: number) => ({ shares: [{ agent_id: pm.id, rev: pm.rev, budget_share: budget }, { agent_id: architect.id, rev: architect.rev, budget_share: 8 }] });
    await expect(fake.invoke("agents_set_shares", shares(33))).rejects.toMatchObject(over);
    expect([pm.budget_share, architect.budget_share]).toEqual([20, 20]);
    const saved = (await fake.invoke("agents_set_shares", shares(32))) as AgentSharesMutation;
    expect(saved.agents.budget_total_pct).toBe(100);
    expect([pm.budget_share, architect.budget_share, pm.rev]).toEqual([32, 8, 2]);
    expect(fake.world.changes.filter((c) => c.batch_id === saved.batch_id)).toHaveLength(2);
    await expect(fake.invoke("agents_set_shares", { shares: [] })).rejects.toMatchObject({ code: "invalid_input", detail: { field: "shares", rule: "required" } });
    // A stale revision, an unknown agent and an agent named twice each refuse the whole set.
    const one = (agent_id: string, rev: number) => ({ agent_id, rev, budget_share: 5 });
    await expect(fake.invoke("agents_set_shares", { shares: [one(pm.id, 1)] })).rejects.toMatchObject({ code: "conflict" });
    await expect(fake.invoke("agents_set_shares", { shares: [one("agt_nobody", 1)] })).rejects.toMatchObject({ code: "not_found" });
    await expect(fake.invoke("agents_set_shares", { shares: [one(pm.id, pm.rev), one(pm.id, pm.rev)] })).rejects.toMatchObject({ code: "invalid_input", detail: { field: "shares", rule: "duplicate" } });
    expect(pm.budget_share).toBe(32);
  });

  it("acknowledges a switched-off notice once, and only for the switched-off call type", async () => {
    const fake = core("main");
    const agent = fake.world.agents.agents[0];
    agent.status = { type: "switched_off", call_type: "planning", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false };
    const heard: unknown[] = [];
    await fake.listen("entity:changed", (p) => void heard.push(p));
    await expect(fake.invoke("agent_switched_off_ack", { agent_id: agent.id, call_type: "standup" })).rejects.toMatchObject({ code: "not_found" });
    const args = { agent_id: agent.id, call_type: "planning" };
    expect(((await fake.invoke("agent_switched_off_ack", args)) as AgentView).status).toMatchObject({ acknowledged: true });
    expect(((await fake.invoke("agent_switched_off_ack", args)) as AgentView).status).toMatchObject({ acknowledged: true });
    expect(heard).toHaveLength(1);
  });

  it("keeps every skill version: edit, reset to built-in and import, each with a change for Undo", async () => {
    const fake = core("main");
    const agent_id = fake.world.agents.agents[0].id;
    const first = (await fake.invoke("agent_skill_get", { agent_id })) as AgentSkill;
    expect(first).toMatchObject({ rev: 1, is_default: true, missing: false, change_id: null });
    const edited = (await fake.invoke("agent_skill_save", { agent_id, rev: 1, body_md: "Mine" })) as AgentSkill;
    expect(edited).toMatchObject({ rev: 2, body_md: "Mine", is_default: false });
    expect(edited.change_id).toBeTruthy();
    fake.handlerState.missingSkills.add(agent_id);
    expect(((await fake.invoke("agent_skill_get", { agent_id })) as AgentSkill).missing).toBe(true);
    const reset = (await fake.invoke("agent_skill_reset", { agent_id })) as AgentSkill;
    expect(reset).toMatchObject({ rev: 3, body_md: first.body_md, is_default: true, missing: false });
    expect(reset.change_id).toBeTruthy();
    const imported = (await fake.invoke("agent_skill_import", { agent_id })) as AgentSkill;
    expect(imported).toMatchObject({ rev: 4, is_default: false });
    const { versions } = (await fake.invoke("agent_skill_versions", { agent_id })) as AgentSkillVersions;
    expect(versions.map((v) => [v.rev, v.kind, v.current])).toEqual([[4, "imported", true], [3, "built_in", false], [2, "user_edit", false], [1, "built_in", false]]);
    expect(((await fake.invoke("agent_skill_version_get", { agent_id, rev: 2 })) as AgentSkillVersionBody).body_md).toBe("Mine");
    await expect(fake.invoke("agent_skill_version_get", { agent_id, rev: 9 })).rejects.toMatchObject({ code: "not_found" });
  });

  it("creates an agent switched off, on no call type, as the core does", async () => {
    const { agent } = (await core("main").invoke("agent_create", { template: "qa", name: null })) as AgentMutation;
    expect(agent).toMatchObject({ enabled: false, tools: [], call_types: [], budget_share: 0, status: { type: "disabled" } });
    expect(agent.reasons?.[0]).toEqual({ type: "disabled" });
  });

  it("turns a self-switched-off agent back on when its call type is ticked again", async () => {
    const fake = core("main");
    const agent = fake.world.agents.agents[0];
    agent.status = { type: "switched_off", call_type: "planning", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false };
    const other = (await fake.invoke("agent_update", { agent_id: agent.id, rev: agent.rev, patch: { call_types: ["standup"] } })) as AgentMutation;
    expect(other.agent.status.type).toBe("switched_off");
    const on = (await fake.invoke("agent_update", { agent_id: agent.id, rev: other.agent.rev, patch: { call_types: ["standup", "planning"] } })) as AgentMutation;
    expect(on.agent.status).toEqual({ type: "ok" });
  });

  // #1424: `status` stays the one state the UI shows; `reasons` lists every current one, status first.
  it("lists every current reason beside the status: each switch-off and a paused runtime", async () => {
    const fake = core("main");
    const off = (call_type: string) => ({ type: "switched_off", call_type, after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false }) as const;
    const agent = fake.world.agents.agents.find((a) => a.status.type === "paused")!;
    agent.status = off("planning");
    agent.reasons = [off("planning"), off("cross_team")];
    const named = (a: AgentView) => (a.reasons ?? []).map((r) => (r.type === "switched_off" ? r.call_type : r.type));
    const seen = ((await fake.invoke("agents_get", {})) as AgentsView).agents.find((a) => a.id === agent.id)!;
    expect(named(seen)).toEqual(["planning", "cross_team", "paused"]);
    expect(seen.status).toEqual(seen.reasons![0]);
    expect(((await fake.invoke("agents_get", {})) as AgentsView).agents.filter((a) => a.status.type === "ok").every((a) => a.reasons?.length === 0)).toBe(true);

    // The second switch-off is acknowledged and turned on like the first.
    const acked = (await fake.invoke("agent_switched_off_ack", { agent_id: agent.id, call_type: "cross_team" })) as AgentView;
    expect(acked.reasons![1]).toMatchObject({ call_type: "cross_team", acknowledged: true });
    const on = (await fake.invoke("agent_update", { agent_id: agent.id, rev: agent.rev, patch: { call_types: ["planning", "cross_team"] } })) as AgentMutation;
    expect(named(on.agent)).toEqual(["paused"]);
    expect(on.agent.status.type).toBe("paused");

    const disabled = (await fake.invoke("agent_update", { agent_id: agent.id, rev: on.agent.rev, patch: { enabled: false } })) as AgentMutation;
    expect(named(disabled.agent)).toEqual(["disabled", "paused"]);
    expect(disabled.agent.status).toEqual({ type: "disabled" });
  });

  // As the core does (core-agents, Tune the council): a call type nobody defined is refused.
  it("sets the modes of a known call type and refuses an unknown one", async () => {
    const fake = core("main");
    const view = (await fake.invoke("council_set_mode", { call_type: "planning", live: "parallel", post_call: "off" })) as AgentsView;
    expect(view.council.find((r) => r.call_type === "planning")).toMatchObject({ live: "parallel", post_call: "off" });
    await expect(fake.invoke("council_set_mode", { call_type: "nope", live: "fused", post_call: "fused" })).rejects.toMatchObject({
      code: "invalid_input",
      detail: { type: "validation", field: "call_type", rule: "invalid_format" },
    });
  });
});

describe("fake core cards", () => {
  it("asks the call screen to focus Ask with the call_ask navigation target", async () => {
    const fake = core("call-screen");
    const heard: unknown[] = [];
    await fake.listen("nav:request", (p) => void heard.push(p));
    await fake.invoke("window_navigate", { target: { type: "call_ask" } });
    expect(heard).toEqual([{ type: "call_ask" }]);
  });

  it("carries the card-key modifiers in the copilot status when the setting changes", async () => {
    const fake = core("settings");
    const heard: CopilotStatus[] = [];
    await fake.listen("copilot:status", (p) => void heard.push(p as CopilotStatus));
    const { copilot, rev } = fake.world.settings;
    const modifiers = { control: true, option: false, command: false };
    await fake.invoke("settings_update", { rev, section: { section: "copilot", value: { ...copilot, dismiss_with_keys: true, card_keys: { ...copilot.card_keys, modifiers } } } });
    expect(heard.at(-1)?.card_keys).toMatchObject({ modifiers, dismiss_keys: true });
  });

  // DESIGN D27: Pin still works on Earlier cards; the 30-second undo puts the card back there.
  it("pins an expired card from Earlier cards and undoes it back to expired", async () => {
    const fake = core("call-screen");
    const pinned = (await fake.invoke("card_pin", { card_id: "card_0" })) as CardMutation;
    expect(pinned.card).toMatchObject({ state: "pinned", number: null, item_id: pinned.item?.id });
    expect(pinned.item?.created_by).toBe("pin");
    const undone = (await fake.invoke("card_undo_last", { call_id: "call_live" })) as CardMutation;
    expect(undone.card).toMatchObject({ state: "expired", number: null, item_id: null });
    expect(fake.world.items.some((i) => i.id === pinned.item?.id)).toBe(false);
  });

  it("gives the main window a call's stored cards, and the live stream for the live call", async () => {
    const fake = core("main");
    const stored = (await fake.invoke("cards_subscribe", { call_id: "call_backend" }, () => {})) as CardsSnapshot;
    expect(stored.subscription_id).toBeNull();
    const live = (await fake.invoke("cards_subscribe", { call_id: "call_live" }, () => {})) as CardsSnapshot;
    expect(live.subscription_id).not.toBeNull();
    expect(live.earlier.map((c) => c.id)).toEqual(["card_0"]);
  });
});

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

describe("fake external MCP contract", () => {
  it("isolates grants by world and rejects malformed arguments", async () => {
    const first = core("settings");
    await expect(first.invoke("external_grant_create", { client_label: " " })).rejects.toMatchObject({ code: "invalid_input" });
    await expect(first.invoke("external_grant_create", { client_label: "Editor", access_level: "never" })).rejects.toMatchObject({ code: "invalid_input" });
    await expect(first.invoke("external_grant_set_level", { grant_id: "missing", access_level: "edit", rev: 1 })).rejects.toMatchObject({ code: "not_found" });
    await expect(first.invoke("external_grant_revoke", {})).rejects.toMatchObject({ code: "invalid_input" });

    const api = createCore(first);
    const created = await api.externalGrantCreate({ client_label: " Editor ", access_level: "read" });
    expect(created).toMatchObject({ status: "ok", data: { grant: { client_label: "Editor", rev: 1 } } });
    if (created.status !== "ok") return;
    const { grant } = created.data;
    const otherWindow = new FakeCore({ window: "settings", world: first.world });
    cores.push(otherWindow);
    const otherApi = createCore(otherWindow);
    expect(await otherApi.externalGrantList({})).toEqual({ status: "ok", data: { grants: [grant] } });
    expect(await createCore(core("settings")).externalGrantList({})).toEqual({ status: "ok", data: { grants: [] } });
    expect(await otherApi.externalGrantSetLevel({ grant_id: grant.id, access_level: "edit", rev: grant.rev })).toMatchObject({
      status: "ok", data: { access_level: "edit", rev: 2 },
    });
    expect(await api.externalGrantRevoke({ grant_id: grant.id })).toEqual({ status: "ok", data: {} });
    expect(await otherApi.externalGrantList({})).toEqual({ status: "ok", data: { grants: [] } });
  });

  it("reads a live transcript without starting the fake Channel script", async () => {
    vi.useFakeTimers();
    const fake = core("main");
    const api = createCore(fake);
    const callId = fake.world.app.capture.call_id!;
    const stored = fake.world.transcripts.find((snapshot) => snapshot.call_id === callId)!;
    const before = structuredClone(stored.segments);
    expect(await api.transcriptSnapshot({ call_id: callId })).toMatchObject({
      status: "ok", data: { subscription_id: null, segments: before },
    });
    await vi.runAllTimersAsync();
    expect(stored.segments).toEqual(before);

    fake.world.transcripts = [];
    expect(await api.transcriptSnapshot({ call_id: callId })).toMatchObject({
      status: "ok", data: { subscription_id: null, segments: [] },
    });
  });
});
