// core-copilot on the real core (G-8): the cards stream is a snapshot and then ordered messages,
// the status is one whole, versioned state, the fourteen commands answer from the right windows
// with typed errors, and screen context is `feature_disabled` in v1. The live call, its council
// and the Catch-up placeholder exist only in the real core, so the file runs on NOTER_CORE=stdio.
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { CardEvent, CardMsg, CardMutation, CardView, CardsSnapshot, CopilotStatus, WindowLabel } from "../../src/core/bindings";
import { isFake } from "../support/core";
import { until } from "../support/results";
import { StdioCore } from "../support/stdio-transport";

const LIVE = "call_live";

describe.skipIf(isFake)("copilot on the real core (core-copilot)", () => {
  let core: StdioCore;
  const call = <T>(window: WindowLabel, cmd: string, args: unknown = {}) => core.invoke(window, cmd as never, args as never) as Promise<T>;
  const events: CardEvent[] = [];
  const seqs: number[] = [];
  const subscribe = async (window: WindowLabel = "call-screen") =>
    (await core.invoke(window, "cards_subscribe" as never, { call_id: LIVE } as never, ((m: CardMsg) => {
      seqs.push(m.seq);
      events.push(m.event);
    }) as never)) as CardsSnapshot;
  /** A Catch-up placeholder card: the first card the live call shows on demand. */
  const aCard = async (): Promise<CardView> => {
    await call("call-screen", "copilot_catch_up", { call_id: LIVE });
    const added = await until(() => events.find((e): e is Extract<CardEvent, { type: "added" }> => e.type === "added"), "a card");
    return added.card;
  };
  beforeEach(() => {
    events.length = 0;
    seqs.length = 0;
    core = new StdioCore({ command: `${process.env.NOTER_CORE_CMD}` });
  });
  afterEach(() => core.close());

  it("cards_subscribe answers Call screen and Main with a snapshot, refuses Settings and an unknown call", async () => {
    const snap = await subscribe();
    expect(snap).toMatchObject({ call_id: LIVE, earlier: [], pinned: [], subscription_id: expect.any(String), last_seq: expect.any(Number) });
    expect(snap.visible.length).toBeLessThanOrEqual(3);
    expect(snap.status).toMatchObject({ call_id: LIVE, flag_on: true, version: expect.any(Number), muted: null, listening: expect.any(Boolean) });
    expect(await subscribe("main")).toMatchObject({ call_id: LIVE });
    await expect(subscribe("settings")).rejects.toMatchObject({ code: "window_not_allowed" });
    await expect(core.invoke("call-screen", "cards_subscribe" as never, { call_id: "call_nope" } as never, (() => undefined) as never)).rejects.toMatchObject({ code: "not_found" });
  });

  it("the stream continues from last_seq with no gap and no duplicate", async () => {
    const snap = await subscribe();
    await aCard();
    await until(() => seqs.length >= 2, "two stream messages");
    seqs.forEach((seq, i) => expect(seq).toBe(snap.last_seq + i + 1));
  });

  it("the status is one whole state whose version only grows with each change", async () => {
    const snap = await subscribe();
    const muted = await call<CopilotStatus>("call-screen", "copilot_mute", { call_id: LIVE, scope: { type: "this_call" } });
    expect(muted.muted).toMatchObject({ scope: { type: "this_call" } });
    expect(muted.version).toBeGreaterThan(snap.status.version);
    const agent = await call<CopilotStatus>("call-screen", "copilot_mute_agent", { call_id: LIVE, agent_id: "agt_pm", muted: true });
    expect(agent.version).toBeGreaterThan(muted.version);
    expect(agent.agents.find((a) => a.agent.id === "agt_pm")?.muted).toBe(true);
    expect(agent.muted).toEqual(muted.muted);
    const off = await call<CopilotStatus>("main", "copilot_mute", { call_id: LIVE, scope: { type: "off" } });
    expect(off.muted).toBeNull();
    expect(off.version).toBeGreaterThan(agent.version);
    const streamed = events.flatMap((e) => (e.type === "status" ? [e.status.version] : []));
    expect(streamed.length).toBeGreaterThan(0);
    streamed.forEach((v, i) => i > 0 && expect(v).toBeGreaterThan(streamed[i - 1]));
  });

  it("mute, mute_agent and raise_budget refuse what they cannot do with a typed error", async () => {
    await expect(call("call-screen", "copilot_mute", { call_id: LIVE, scope: { type: "for_minutes", minutes: 0 } })).rejects.toMatchObject({ code: "invalid_input" });
    await expect(call("call-screen", "copilot_mute_agent", { call_id: LIVE, agent_id: "agt_nope", muted: true })).rejects.toMatchObject({ code: "not_found" });
    await expect(call("main", "copilot_mute_agent", { call_id: LIVE, agent_id: "agt_pm", muted: true })).rejects.toMatchObject({ code: "window_not_allowed" });
    await expect(call("call-screen", "copilot_raise_budget", { call_id: LIVE, cap_usd: -1 })).rejects.toMatchObject({ code: "invalid_input" });
    await expect(call("main", "copilot_raise_budget", { call_id: LIVE, cap_usd: 5 })).rejects.toMatchObject({ code: "window_not_allowed" });
    const raised = await call<CopilotStatus>("call-screen", "copilot_raise_budget", { call_id: LIVE, cap_usd: 5 });
    expect(raised).toMatchObject({ call_id: LIVE, flag_on: true });
  });

  it("Catch-up and Ask are Call screen only and need a live call and a question", async () => {
    await expect(call("main", "copilot_catch_up", { call_id: LIVE })).rejects.toMatchObject({ code: "window_not_allowed" });
    await expect(call("main", "copilot_ask_about_call", { call_id: LIVE, question: "What was decided?" })).rejects.toMatchObject({ code: "window_not_allowed" });
    await expect(call("call-screen", "copilot_catch_up", { call_id: "call_nope" })).rejects.toMatchObject({ code: "not_recording" });
    await expect(call("call-screen", "copilot_ask_about_call", { call_id: LIVE, question: "" })).rejects.toMatchObject({ code: "invalid_input" });
    expect(await call("call-screen", "copilot_ask_about_call", { call_id: LIVE, question: "What was decided?" })).toEqual({});
  });

  it("a Catch-up streams a placeholder card in as Added, and the card commands act on it", async () => {
    await subscribe();
    const card = await aCard();
    expect(card).toMatchObject({ call_id: LIVE, id: expect.stringMatching(/^card_/), number: expect.any(Number) });
    expect(await call("call-screen", "card_shown", { card_id: card.id, shown_at: 1_790_000_000_000 })).toEqual({});
    const rated = await call<CardMutation>("main", "card_rate", { card_id: card.id, rating: "up" });
    expect(rated.card).toMatchObject({ id: card.id });
    expect((await call<CardMutation>("call-screen", "card_rate", { card_id: card.id, rating: null })).card.id).toBe(card.id);
    expect(await call("call-screen", "card_set_held", { card_id: card.id, held: true })).toEqual({});
    const dismissed = await call<CardMutation>("call-screen", "card_dismiss", { card_id: card.id });
    expect(dismissed.card.state).toBe("dismissed");
    expect(dismissed).toHaveProperty("change_id");
    const undone = await call<CardMutation>("call-screen", "card_undo_last", { call_id: LIVE });
    expect(undone.card.id).toBe(card.id);
    expect(undone.card.state).not.toBe("dismissed");
    const pinned = await call<CardMutation>("call-screen", "card_pin", { card_id: card.id });
    expect(pinned.card.state).toBe("pinned");
    expect((await call<CardMutation>("call-screen", "card_unpin", { card_id: card.id })).card.state).not.toBe("pinned");
  });

  it("card commands name the card they cannot find and answer only the windows they are for", async () => {
    const missing = { card_id: "card_nope" };
    for (const cmd of ["card_pin", "card_dismiss", "card_unpin"]) await expect(call("call-screen", cmd, missing), cmd).rejects.toMatchObject({ code: "not_found" });
    await expect(call("call-screen", "card_set_held", { ...missing, held: true })).rejects.toMatchObject({ code: "not_found" });
    await expect(call("call-screen", "card_undo_last", { call_id: LIVE })).rejects.toMatchObject({ code: "not_found" });
    for (const cmd of ["card_pin", "card_dismiss", "card_unpin"]) await expect(call("main", cmd, missing), cmd).rejects.toMatchObject({ code: "window_not_allowed" });
    await expect(call("settings", "card_rate", { ...missing, rating: "up" })).rejects.toMatchObject({ code: "window_not_allowed" });
  });

  it("context_chip_set is feature_disabled in v1", async () => {
    await expect(call("call-screen", "context_chip_set", { context_item_id: "ctx_1", action: "pin" })).rejects.toMatchObject({ code: "feature_disabled" });
  });
});
