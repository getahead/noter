import * as Bindings from "../../bindings";
import * as Core from "../fake-core";
import { coreError } from "../fake-core";
import * as shared from "./shared";

export function copilotHandlers(fake: Core.FakeCore): Core.Handlers {
  const newId = (prefix: string) => shared.nextId(fake, prefix);
  // A shown card leaves the stack when its display time runs out; held and pinned cards stay.
  const expire = (card: Bindings.CardView) => {
    if (card.state !== "shown" || card.number === null || card.expires_at === null || card.expires_at > shared.now()) return;
    Object.assign(card, { state: "expired", number: null });
    shared.pushCards(fake, { event: { type: "expired", card_id: card.id, reason: "timeout" } });
  };
  // Back onto the stack with its old number when that is free, else the lowest free one.
  const streamIn = (world: Core.FakeCore["world"], card: Bindings.CardView, state: Bindings.CardState, wanted: number | null) => {
    const taken = new Set(world.cards.filter((c) => c.call_id === card.call_id && c !== card).map((c) => c.number));
    const number = [wanted, 1, 2, 3].find((n) => n !== null && !taken.has(n)) ?? null;
    Object.assign(card, { state, number });
    shared.pushCards(fake, { event: number === null ? { type: "updated", card } : { type: "added", card } });
  };
  /** Display time left of each held card, in ms. */
  const remaining = new Map<string, number>();
  // Only display times still ahead are watched: the fixture's cards are a picture of one moment.
  const watch = (card: Bindings.CardView) => {
    const left = (card.expires_at ?? 0) - shared.now();
    if (left > 0 && card.number !== null) fake.later(left, () => expire(card));
  };
  // Why no model run may start now, as the core's tick guard answers a solicited request.
  const guard = (world: Core.FakeCore["world"], callId: string) => {
    shared.requireLive(world.app.capture, callId);
    const { muted, council, budget } = world.copilot;
    const off = world.app.degraded.states.some((d) => d.type === "copilot_off" && d.call_id === callId);
    if (muted || council === "off" || off) throw coreError("copilot_off");
    if (budget.level === "paused") throw coreError("budget_paused");
  };
  return {
  // ── Copilot (draft) ──────────────────────────────────────────────────
  cards_subscribe: (a, { world, fake, send }) => {
    const isLive = world.app.capture.call_id === a.call_id && shared.live(world.app.capture);
    const sub = isLive ? newId("sub") : null;
    if (sub) fake.openChannel(sub, "cards_subscribe", send as (m: unknown) => void, 0);
    if (sub) world.cards.filter((c) => c.call_id === a.call_id).forEach(watch);
    return {
      subscription_id: sub,
      call_id: a.call_id,
      visible: world.cards.filter((c) => c.call_id === a.call_id && c.number !== null),
      earlier: world.cards.filter((c) => c.call_id === a.call_id && c.number === null),
      pinned: world.items.filter((i) => i.call.id === a.call_id && i.created_by === "pin"),
      status: world.copilot,
      last_seq: 0,
    };
  },
  // D27: an expired or dismissed card (Earlier cards) can still be pinned.
  card_pin: (a, { world, fake }) => {
    const card = shared.findCard(world, a.card_id);
    const c = shared.call(world, card.call_id);
    const item = shared.blankItem(fake, c, { lang: card.lang, kind: "action_item", text: card.title, created_by: "pin" });
    shared.cardAction(fake, card, item);
    // As the core: a pinned card leaves the stack (its item is the accepted pin) and frees its number.
    Object.assign(card, { state: "pinned", number: null, item_id: item.id });
    world.items.push(item);
    // `removed` names no item: the card goes out first with its `item_id`, so the pinned list can unpin it.
    shared.pushCards(fake, { event: { type: "updated", card } });
    shared.pushCards(fake, { event: { type: "removed", card_id: card.id, state: "pinned" } });
    return { card, item, change_id: shared.logChange(fake, world, { entity: { kind: "item", id: item.id, label: item.text }, summary: "Pinned a card" }) };
  },
  card_dismiss: (a, { world, fake }) => {
    const card = shared.findCard(world, a.card_id);
    if (card.state === "expired" || card.state === "dismissed") throw coreError("card_gone");
    shared.cardAction(fake, card, null);
    card.state = "dismissed";
    card.number = null;
    shared.pushCards(fake, { event: { type: "removed", card_id: card.id, state: "dismissed" } });
    return { card, item: null, change_id: null };
  },
  card_unpin: (a, { world, fake }) => {
    const card = shared.findCard(world, a.card_id);
    if (card.state !== "pinned") throw coreError("invalid_input", "card is not pinned", { type: "validation", field: "card_id", rule: "invalid_format" });
    const item = world.items.find((i) => i.id === card.item_id) ?? null;
    if (item) world.items = world.items.filter((i) => i !== item);
    card.item_id = null;
    streamIn(world, card, "shown", null);
    return { card, item: null, change_id: item ? shared.logChange(fake, world, { entity: { kind: "item", id: item.id, label: item.text }, summary: "Unpinned a card" }) : null };
  },
  card_undo_last: (a, { world, fake }) => {
    const last = fake.handlerState.lastCardAction;
    const card = last ? world.cards.find((c) => c.id === last.card_id && c.call_id === a.call_id) : undefined;
    if (!last || !card) throw coreError("not_found", "no card action to undo");
    if (shared.now() - last.at > 30_000) throw coreError("undo_expired", "card undo is 30 seconds");
    card.item_id = null;
    if (last.item_id) world.items = world.items.filter((i) => i.id !== last.item_id);
    fake.handlerState.lastCardAction = null;
    // A card that was on the stack streams back in; one from Earlier cards returns to its outcome.
    if (last.number !== null) streamIn(world, card, last.state, last.number);
    else {
      card.state = last.state;
      shared.pushCards(fake, { event: { type: "updated", card } });
    }
    return { card, item: null, change_id: null };
  },
  // As the core: a hold stops the card's display time, and release gives it what was left.
  card_set_held: (a, { world }) => {
    const card = shared.findCard(world, a.card_id);
    if (a.held && card.state === "shown") {
      card.state = "held";
      if (card.expires_at !== null) remaining.set(card.id, card.expires_at - shared.now());
    }
    if (!a.held && card.state === "held") {
      card.state = "shown";
      const left = remaining.get(card.id) ?? 0;
      remaining.delete(card.id);
      if (left > 0) {
        card.expires_at = shared.now() + left;
        watch(card);
      }
    }
    return shared.ack;
  },
  card_rate: (a, { world }) => {
    const card = shared.findCard(world, a.card_id);
    card.rating = a.rating ?? null;
    return { card, item: null, change_id: null };
  },
  card_shown: (a, { world }) => {
    shared.findCard(world, a.card_id);
    return shared.ack;
  },
  copilot_catch_up: (a, { world, fake }) => {
    guard(world, a.call_id);
    const card: Bindings.CardView = { ...world.cards[0], id: newId("card"), call_id: a.call_id, number: 1, kind: "catch_up", solicited: true, provenance: null, state: "streaming", title: "Last 5 minutes: drawer scope kept at 480 pt; reconnect owner still open.", created_at: shared.now(), used: false };
    fake.later(800, () => {
      world.cards.unshift(card);
      shared.pushCards(fake, { event: { type: "added", card } });
    });
    // The first line streams, then the card is completed (a solicited card is never dropped late).
    fake.later(2_000, () => {
      Object.assign(card, { state: "shown", body: "Marta asked who owns the reconnect path; nobody took it yet.", expires_at: shared.now() + 90_000 });
      shared.pushCards(fake, { event: { type: "updated", card } });
      watch(card);
    });
    return shared.ack;
  },
  copilot_ask_about_call: (a, { world, fake }) => {
    shared.requireLive(world.app.capture, a.call_id);
    if (!a.question.trim()) throw coreError("invalid_input", "question", { type: "validation", field: "question", rule: "required" });
    guard(world, a.call_id);
    const card: Bindings.CardView = { ...world.cards[0], id: newId("card"), call_id: a.call_id, number: 1, kind: "answer", solicited: true, state: "shown", title: "Dmitri S. owns the replay buffer (VSTOR-9912).", provenance: { type: "this_call", span: { call_id: a.call_id, channel: "sys", t0_ms: 1_361_000, t1_ms: 1_367_000 } }, created_at: shared.now(), used: false };
    fake.later(1200, () => {
      world.cards.unshift(card);
      shared.pushCards(fake, { event: { type: "added", card } });
    });
    return shared.ack;
  },
  copilot_mute: (a, { fake }) => {
    const set = (muted: Bindings.MuteState | null) =>
      shared.copilot(fake, (c) => {
        c.muted = muted;
        c.card_keys.registered = muted === null && shared.live(fake.world.app.capture) && !fake.world.app.presenting.hidden;
      });
    const until = a.scope.type === "for_minutes" ? shared.now() + a.scope.minutes * shared.MIN : null;
    const muted = a.scope.type === "off" ? null : { scope: a.scope, until };
    // A timed mute ends by itself, unless another mute replaced it meanwhile.
    if (until !== null) fake.later(until - shared.now(), () => fake.world.copilot.muted?.until === until && set(null));
    return set(muted);
  },
  copilot_mute_agent: (a, { fake }) =>
    shared.copilot(fake, (c) => {
      const row = c.agents.find((x) => x.agent.id === a.agent_id);
      if (!row) throw coreError("not_found", `agent ${a.agent_id}`);
      row.muted = a.muted;
    }),
  copilot_raise_budget: (a, { fake }) =>
    shared.copilot(fake, (c) => {
      const cap = a.cap_usd ?? 0;
      if (!(cap > (c.budget.cap_usd ?? 0))) throw coreError("invalid_input", "cap must go up", { type: "validation", field: "cap_usd", rule: "out_of_range" });
      c.budget.cap_usd = cap;
      c.budget.level = (c.budget.spent_usd ?? 0) > 0.9 * cap ? "near" : "ok";
    }),
  // Screen context chips are v1.x.
  context_chip_set: () => {
    throw coreError("feature_disabled", "screen context chips are v1.x");
  },

  };
}
