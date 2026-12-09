// The council column of the call window (CS-R4 dedicated, FP-R2/FP-R4 floating, FP-C2 collapsed): the card
// Channel, card actions, Ask, mute and budget, as surface('call') of the prototype's src/js/20-b-surface.js draws
// them with the copilot flag on. One hook for the window, so a layout switch keeps the store and subscription.
import "./copilot.css";

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import type { AnnounceEvent } from "../../app/a11y/announce";
import type { Bridge } from "../../app/bridge/bridge";
import { useWindow } from "../../app/use-window";
import type { AgentRef, CardMutation, CardView, CopilotStatus, ErrorCode, ItemView, MuteScope, Rating, Result } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { Disclosure } from "../../ui/primitives/disclosure";
import { IconButton } from "../../ui/primitives/icon-button";
import { KeyCap } from "../../ui/primitives/key-cap";
import type { MenuItem } from "../../ui/primitives/menu";
import { Popover } from "../../ui/primitives/popover";
import { PushButton } from "../../ui/primitives/push-button";
import { TextField } from "../../ui/primitives/text-field";
import type { Feedback } from "../call-window/strip";
import { MoreMenu } from "../call-window/strip";
import { langAttr } from "../transcript/model";
import { CopilotCard, type CardHandlers } from "./CopilotCard";
import { admit, arrivalText, cardLegend, floatingCapacity, copilotBanner, copilotSurface, isLive, kindLabel, money, newest, offReason, raisedCap, retryAt, shortTitle, type Legend, type Surface } from "./model";

const ERR: Partial<Record<ErrorCode, MsgKey>> = {
  card_gone: "copilot.card_gone",
  undo_expired: "copilot.undo_expired",
  copilot_off: "copilot.off",
  not_recording: "copilot.not_recording",
};
const errText = (code: ErrorCode): string => t(ERR[code] ?? "window.error");

export type Copilot = ReturnType<typeof useCopilot>;

// @cpt-flow:cpt-noter-flow-ui-copilot-read-cards:p1
// @cpt-flow:cpt-noter-flow-ui-copilot-card-action:p1
// @cpt-flow:cpt-noter-flow-ui-copilot-catch-up-ask:p1
// @cpt-flow:cpt-noter-flow-ui-copilot-mute-status:p1
// @cpt-dod:cpt-noter-dod-ui-copilot-cards:p1
// @cpt-dod:cpt-noter-dod-ui-copilot-actions:p1
// @cpt-dod:cpt-noter-dod-ui-copilot-status:p1
// @cpt-algo:cpt-noter-algo-ui-copilot-card-stream:p1
export function useCopilot(bridge: Bridge, o: { callId: string | null; live: boolean; panelKey: boolean; presenting: boolean; feedback: (f: Feedback) => void; announce: (e: AnnounceEvent) => void }) {
  const { callId, feedback } = o;
  const app = useWindow(bridge, (s) => s.whole.copilot);
  const degraded = useWindow(bridge, (s) => s.whole.degraded?.states);
  const data = useWindow(bridge, (s) => s.streams.cards_subscribe?.data);
  const cards = data?.call_id === callId ? data : null;
  const status: CopilotStatus | null = newest(app, cards?.status);
  const flagOn = !!status?.flag_on;
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-subscribe
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-cleanup
  // with the flag on and a live call: snapshot then stream; a new call id or unmount ends it
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-ended
  const subscribed = flagOn && o.live && callId ? callId : null;
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-ended
  useEffect(() => {
    if (!subscribed) return;
    void bridge.subscribe("cards_subscribe", { call_id: subscribed });
    return () => void bridge.unsubscribe("cards_subscribe");
  }, [bridge, subscribed]);
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-cleanup
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-subscribe

  // the accepted items of this call's pins: the snapshot's, then each pin, unpin and undo result
  // the snapshot's, each pin result, and the items a key pin publishes on entity:changed; minus unpinned and undone
  const [pins, setPins] = useState<{ sub: string | null; added: ItemView[]; gone: ReadonlySet<string> }>({ sub: null, added: [], gone: new Set() });
  const sub = cards?.subscription_id ?? null;
  const local = pins.sub === sub ? pins : { sub, added: [], gone: new Set<string>() };
  const items = useWindow(bridge, (s) => s.entities.item);
  const pinnedItems = useMemo(() => {
    const byId = new Map<string, ItemView>();
    for (const i of [...(cards?.pinned ?? []), ...local.added, ...Object.values(items)])
      if (i.call.id === callId && i.created_by === "pin" && !local.gone.has(i.id)) byId.set(i.id, items[i.id] ?? i);
    return [...byId.values()];
  }, [cards?.pinned, local, items, callId]);
  const addPin = (item: ItemView) => setPins({ ...local, added: [...local.added.filter((i) => i.id !== item.id), item] });
  const dropPin = (id: string) => setPins({ ...local, gone: new Set(local.gone).add(id) });
  // the question each solicited Answer replies to (CardView carries none)
  const [asked, setAsked] = useState<{ q: string; at: number } | null>(null);
  const questions = useRef(new Map<string, string>());
  const visible = cards?.visible.filter(isLive) ?? [];
  const answer = asked && visible.find((c) => c.kind === "answer" && c.solicited && c.created_at >= asked.at && !questions.current.has(c.id));
  useEffect(() => {
    if (!answer || !asked) return;
    questions.current.set(answer.id, asked.q);
    setAsked(null);
  }, [answer, asked]);

  const off = offReason(degraded ?? [], callId);
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-status
  const surface: Surface = copilotSurface(status, off, visible.length);
  const legend = cardLegend(status, surface, o.panelKey, o.presenting);
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-status
  const id = { call_id: callId ?? "" };

  async function act<T>(cmd: Parameters<Bridge["act"]>[1], call: () => Promise<Result<T>>, slice = false): Promise<Result<T>> {
    const res = await bridge.act(cmd, cmd, call, slice ? { slice: "copilot" } : {});
    // @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-return-asked
    if (res.status === "error") feedback({ text: errText(res.error.code), variant: "notice" });
    // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-return-asked
    return res;
  }

  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-undo
  const undo = async () => {
    const res = await act("card_undo_last", () => bridge.core.cardUndoLast(id));
    if (res.status === "ok") {
      // the undone pin's item: the card named it before the undo
      const before = [...(cards?.visible ?? []), ...(cards?.earlier ?? [])].find((c) => c.id === res.data.card.id)?.item_id;
      if (before) dropPin(before);
      feedback({ text: t("copilot.undone"), variant: "blind" });
    }
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-undo
  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-feedback
  const actionFeedback = (text: string) => feedback({ text, variant: "blind", actionLabel: t("copilot.undo"), kbd: "⌃⌥⌘Z", onAction: () => void undo(), ms: 3000 });
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-feedback
  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-apply
  // one accepted item per pin, by identity, however often the Channel repeats the card
  const applyPin = (m: CardMutation) => m.item && addPin(m.item);
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-apply

  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-global
  // a global card key: the core resolved and ran it; the window only says what happened
  const fb = cards?.feedback;
  useEffect(() => {
    if (!fb) return;
    const card = [...(cards?.visible ?? []), ...(cards?.earlier ?? [])].find((c) => c.id === fb.card_id);
    // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-no-card
    if (fb.outcome === "no_card") feedback({ text: t("copilot.no_card", { n: fb.key }), variant: "notice", ms: 2000 });
    // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-no-card
    else {
      const text = fb.outcome === "pinned" ? t("copilot.pinned_card", { n: fb.key, title: shortTitle(card?.title ?? "") }) : t("copilot.dismissed_card", { n: fb.key });
      actionFeedback(text);
      // the panel is usually not key: the core speaks it (native announcement)
      o.announce({ kind: "card_key", text, key: String(fb.card_id) + ":" + fb.key + fb.outcome });
    }
    // once per key event
  }, [fb]);
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-global

  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-conflict-key
  // a chord another app holds: said once per capture, with Change… to Settings › Hotkeys
  const conflict = status?.card_keys.conflicts[0] ?? null;
  const told = useRef<string | null>(null);
  useEffect(() => {
    if (!conflict || told.current === `${callId}:${conflict}`) return;
    told.current = `${callId}:${conflict}`;
    feedback({ text: t("copilot.key_taken", { key: conflict }), variant: "notice", actionLabel: t("copilot.change_key"), onAction: () => void bridge.core.windowNavigate({ target: { type: "settings", pane: "hotkeys" } }) });
    // once per capture and chord
  }, [conflict, callId]);
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-conflict-key

  const handlers = (card: CardView): CardHandlers => ({
    // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-hold
    hold: (held) => void bridge.core.cardSetHeld({ card_id: card.id, held }),
    // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-hold
    // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-local
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-pin
    pin: async () => {
      const res = await act("card_pin", () => bridge.core.cardPin({ card_id: card.id }));
      if (res.status !== "ok") return;
      applyPin(res.data);
      actionFeedback(t("copilot.pinned_card", { n: card.number ?? "", title: shortTitle(card.title) }));
    },
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-pin
    // @cpt-begin:cpt-noter-state-ui-copilot-card:p1:inst-dismiss
    dismiss: async () => {
      const res = await act("card_dismiss", () => bridge.core.cardDismiss({ card_id: card.id }));
      if (res.status === "ok") actionFeedback(t("copilot.dismissed_card", { n: card.number ?? "" }));
    },
    // @cpt-end:cpt-noter-state-ui-copilot-card:p1:inst-dismiss
    // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-local
    // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-rate
    rate: async (rating: Rating | null) => {
      const res = await act("card_rate", () => bridge.core.cardRate({ card_id: card.id, rating }));
      if (res.status === "ok" && rating) feedback({ text: t(rating === "up" ? "copilot.marked_useful" : "copilot.marked_unhelpful"), variant: "blind", ms: 2000 });
    },
    // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-rate
    // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-copy-source
    copy: () => void navigator.clipboard?.writeText([card.title, card.body].filter(Boolean).join("\n\n")),
    // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-copy-source
    // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-carry
    // the item's own handoff-answer or reopen command; the status shows only after it succeeds
    carry: async (answer) => {
      const itemId = card.carry_forward?.item_id;
      if (!itemId) return;
      const got = await bridge.core.itemGet({ item_id: itemId });
      if (got.status !== "ok") return feedback({ text: errText(got.error.code), variant: "notice" });
      const { rev } = got.data.item;
      const res = answer === "reopen"
        ? await act("item_reopen", () => bridge.core.itemReopen({ item_id: itemId, rev }))
        : await act("item_answer_handoff_landed", () => bridge.core.itemAnswerHandoffLanded({ item_id: itemId, rev, answer }));
      if (res.status === "ok") feedback({ text: t(answer === "landed" ? "copilot.marked_landed" : answer === "keep_open" ? "copilot.kept_open" : "copilot.reopened"), variant: "blind" });
    },
    // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-carry
    // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-agent-menu
    muteAgent: (agent: AgentRef) => void muteAgent(agent, true),
    agentSettings: (agent: AgentRef) => void bridge.core.windowNavigate({ target: { type: "agents", agent_id: agent.id } }),
    // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-agent-menu
  });

  const muteAgent = async (agent: AgentRef, muted: boolean) => {
    const res = await act("copilot_mute_agent", () => bridge.core.copilotMuteAgent({ ...id, agent_id: agent.id, muted }), true);
    if (res.status === "ok") feedback({ text: t(muted ? "copilot.agent_muted" : "copilot.agent_unmuted", { name: agent.name }), variant: "blind" });
  };
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-mute
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-unmute
  const mute = async (scope: MuteScope) => {
    const res = await act("copilot_mute", () => bridge.core.copilotMute({ ...id, scope }), true);
    if (res.status === "ok" && scope.type !== "off") feedback({ text: t("copilot.muted_status"), variant: "blind" });
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-unmute
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-mute
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-cap-raised
  const raise = async () => {
    if (!status) return;
    const cap = raisedCap(status);
    const res = await act("copilot_raise_budget", () => bridge.core.copilotRaiseBudget({ ...id, cap_usd: cap }), true);
    if (res.status === "ok") feedback({ text: t("copilot.cap_raised", { cap: money(cap) }), variant: "blind" });
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-cap-raised
  // @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-catch-up
  const catchUp = () => void act("copilot_catch_up", () => bridge.core.copilotCatchUp(id));
  // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-catch-up
  // @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-ask-send
  /** A nonblank question; on failure the field keeps it (false) and nothing is sent again. */
  const ask = async (question: string): Promise<boolean> => {
    const q = question.trim();
    if (!q) return false;
    const at = Date.now();
    const res = await act("copilot_ask_about_call", () => bridge.core.copilotAskAboutCall({ ...id, question: q }));
    if (res.status === "ok") setAsked({ q, at });
    return res.status === "ok";
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-ask-send
  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-pinned
  const unpin = async (item: ItemView) => {
    const card = [...(cards?.visible ?? []), ...(cards?.earlier ?? [])].find((c) => c.item_id === item.id);
    if (!card) return;
    const res = await act("card_unpin", () => bridge.core.cardUnpin({ card_id: card.id }));
    if (res.status === "ok") dropPin(item.id);
  };
  const edit = (item: ItemView) => void bridge.core.windowNavigate({ target: { type: "item", item_id: item.id } });
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-pinned
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-painted
  const shown = (card: CardView) => void bridge.core.cardShown({ card_id: card.id, shown_at: Date.now() });
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-painted

  const banner = copilotBanner(surface, status, Date.now(), retryAt(degraded ?? [], callId));
  const muteItems: MenuItem[] = [
    status?.muted ? { label: t("copilot.unmute_copilot"), onSelect: () => void mute({ type: "off" }) } : { label: t("copilot.mute_10"), onSelect: () => void mute({ type: "for_minutes", minutes: 10 }) },
    { label: t("copilot.mute_call"), disabled: status?.muted?.scope.type === "this_call", onSelect: () => void mute({ type: "this_call" }) },
    ...(status && !status.single_agent && status.agents.length
      ? ([{ divider: true }, { header: t("copilot.agents") }, ...status.agents.map((a) => ({ label: a.agent.name, checked: !a.muted, onSelect: () => void muteAgent(a.agent, !a.muted) }))] satisfies MenuItem[])
      : []),
  ];
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-return-read
  // @cpt-begin:cpt-noter-flow-ui-copilot-card-action:p1:inst-return-action
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-return-status
  return {
    announce: o.announce,
    status,
    surface,
    legend,
    banner,
    visible,
    earlier: cards?.earlier ?? [],
    pinnedItems,
    questions: questions.current,
    handlers,
    shown,
    mute,
    muteItems,
    raise,
    catchUp,
    ask,
    unpin,
    edit,
    undo,
  };
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-return-status
  // @cpt-end:cpt-noter-flow-ui-copilot-card-action:p1:inst-return-action
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-return-read
}

// @cpt-algo:cpt-noter-algo-ui-copilot-status:p1
/** The copilot banner of CS-R4d / FP-R3 as an inline banner, with **Unmute** or **Raise Cap to $2**. */
export function bannerOf(c: Copilot) {
  const b = c.banner;
  if (!b || !c.status) return null;
  const actions = b.action === "unmute" ? [{ label: t("copilot.unmute"), onAction: () => void c.mute({ type: "off" }) }] : b.action === "raise" ? [{ label: t("copilot.raise_cap", { cap: money(raisedCap(c.status)) }), onAction: () => void c.raise() }] : [];
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-return-status-view
  return { id: b.id, severity: b.severity, text: b.text, actions, dismissible: false };
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-return-status-view
}

/** The key legend: **Pin** ⌃⌥⌘ + number [· **Dismiss** ⌃⌥⇧⌘ + number]. */
export function CardLegend({ legend, cls }: { legend: Legend | null; cls?: string }) {
  if (!legend) return null;
  return (
    <span className={cls ? `cw-legend ${cls}` : "cw-legend"} data-component="cpt-noter-component-ui-copilot-card-stack" data-variant="key-legend">
      <b>{t("copilot.legend_pin")}</b> <KeyCap keys={legend.pin} /> {t("copilot.legend", { numbers: legend.numbers })}
      {legend.dismiss && (
        <>
          {" · "}
          <b>{t("copilot.legend_dismiss")}</b> <KeyCap keys={legend.dismiss} /> {t("copilot.legend", { numbers: legend.numbers })}
        </>
      )}
    </span>
  );
}

// @cpt-component:cpt-noter-component-ui-copilot-card-stack:p1
export function CardStack({ bridge, c, variant, capacity, now, held: panelKey, announce }: {
  bridge: Bridge;
  c: Copilot;
  variant: "dedicated" | "compact";
  capacity: number;
  now: number;
  /** The panel is key: arrivals wait like under the pointer. */
  held: boolean;
  announce: (e: AnnounceEvent) => void;
}) {
  const [hover, setHover] = useState(false);
  const [kept, setKept] = useState<ReadonlySet<string> | null>(null);
  const [showAll, setShowAll] = useState(false);
  const single = !!c.status?.single_agent;
  const holding = hover || panelKey;
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-muted
  // muted or off: no cards (and, through the legend, no number badges)
  const live = c.surface === "ACTIVE" || c.surface === "LISTENING";
  const cards = live ? c.visible : [];
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-muted
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-queue
  // the cards on screen when the hold began stay; leaving the stack or the pill admits the waiting ones
  useEffect(() => setKept(holding ? new Set(cards.map((x) => x.id)) : null), [holding]);
  const { cards: admitted, waiting } = admit(cards, kept, holding);
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-queue
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-capacity
  const rendered = showAll ? admitted : admitted.slice(0, capacity);
  const more = admitted.length - rendered.length;
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-capacity

  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-painted
  // @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-announce
  // once per presentation: report the paint and announce the arrival (queued and compact-hidden cards are not shown)
  const painted = useRef(new Set<string>());
  const first = useRef(true);
  const ids = rendered.map((x) => x.id).join(" ");
  useEffect(() => {
    for (const card of rendered) {
      if (painted.current.has(card.id)) continue;
      painted.current.add(card.id);
      c.shown(card);
      if (!first.current) announce({ kind: "card_new", text: arrivalText(card), key: card.id });
    }
    first.current = false;
  }, [ids]);
  useEffect(() => {
    if (waiting) announce({ kind: "cards_held", text: t("copilot.held_announce", { count: waiting }), key: String(waiting) });
  }, [waiting]);
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-announce
  // @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-painted

  const state = c.surface === "MUTED" ? "muted" : c.surface === "SENSITIVE_OFF" || c.surface === "NO_RUNTIME" || c.surface === "BUDGET_PAUSED" ? "off" : !cards.length ? "listening" : waiting ? "held" : "active";
  return (
    <div
      className={`cw-stack cw-stack--${single ? "single-agent" : variant}`}
      data-component="cpt-noter-component-ui-copilot-card-stack"
      data-variant={single ? "single-agent" : variant}
      data-state={state}
      role="list"
      aria-label={t("copilot.cards")}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
    >
      {waiting > 0 && (
        <div className="cw-stack__held">
          <PushButton label={t("copilot.held", { count: waiting })} size="small" onAction={() => setKept(new Set(cards.map((x) => x.id)))} />
        </div>
      )}
      {c.surface === "SENSITIVE_OFF" || c.surface === "NO_RUNTIME" ? (
        <div className="cw-stack__listen np-muted">{c.banner?.text}</div>
      ) : (
        // a budget-paused copilot is not listening (its banner says so); a muted one keeps the line (inst-mute-view)
        !cards.length && c.surface !== "BUDGET_PAUSED" && (
          <div className="cw-stack__listen np-muted">
            <Icon name="wave" size={14} />
            <span>{t("copilot.listening")}</span>
          </div>
        )
      )}
      {rendered.map((card) => (
        <div role="listitem" key={card.id}>
          <CopilotCard
            bridge={bridge}
            card={card}
            variant={variant === "compact" ? "floating" : "call"}
            single={single}
            now={now}
            legend={c.legend}
            question={c.questions.get(card.id)}
            isNew={painted.current.has(card.id) ? undefined : true}
            on={c.handlers(card)}
          />
        </div>
      ))}
      {more > 0 && (
        <div className="cw-stack__more">
          <PushButton label={t("copilot.more", { count: more })} size="small" variant="quiet" onAction={() => setShowAll(true)} />
        </div>
      )}
    </div>
  );
}

/** CS-R4b / FP-R4's Ask field: focused when it opens; Return sends a nonblank question; Esc closes it. */
// @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-ask-field
export function AskField({ c, onClose, focusKey = 0 }: { c: Copilot; onClose: () => void; /** Changes when another request for the field arrives (`call_ask`): it takes focus again. */ focusKey?: number }) {
  const [q, setQ] = useState("");
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => ref.current?.querySelector("input")?.focus(), [focusKey]);
  return (
    <span
      ref={ref}
      onKeyDown={(e) => {
        // @cpt-begin:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-answer
        if (e.key === "Escape") onClose();
        // @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-answer
      }}
    >
      <TextField
        id="cw-ask"
        value={q}
        placeholder={t("copilot.ask_field")}
        ariaLabel={t("copilot.ask_field")}
        onChange={setQ}
        onEnter={() => void c.ask(q).then((ok) => ok && (setQ(""), onClose()))}
      />
    </span>
  );
}
// @cpt-end:cpt-noter-flow-ui-copilot-catch-up-ask:p1:inst-ask-field

/** **Earlier cards (N)**: read-only cards with their outcomes, and a separate **Pin** (owner decision D27). */
export function EarlierCards({ bridge, c, now }: { bridge: Bridge; c: Copilot; now: number }) {
  const [open, setOpen] = useState(false);
  if (!c.earlier.length) return null;
  // @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-earlier
  return (
    <div className="cs-earlier" data-component="cpt-noter-component-ui-copilot-card-stack" data-variant="earlier-cards" data-state={open ? "expanded" : "collapsed"}>
      <Disclosure label={t("copilot.earlier", { count: c.earlier.length })} open={open} onAction={() => setOpen(!open)} />
      {open && (
        <div className="cs-earlier__list">
          {c.earlier.map((card) => (
            <div className="cs-earlier__row" key={card.id}>
              <CopilotCard bridge={bridge} card={card} variant="read-only" single={!!c.status?.single_agent} now={now} legend={null} />
              {card.state !== "pinned" && <PushButton label={t("copilot.pin")} size="small" onAction={() => void c.handlers(card).pin()} />}
            </div>
          ))}
        </div>
      )}
    </div>
  );
  // @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-earlier
}

/** The strip's **2 Pinned** button and its popover: Edit, Unpin, and where pinned items go. */
export function PinnedButton({ c }: { c: Copilot }) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const ref = useRef<HTMLSpanElement>(null);
  const items = c.pinnedItems;
  const close = () => setAnchor(null);
  return (
    <span ref={ref}>
      <PushButton label={t("copilot.pinned", { count: items.length })} size="small" icon="pin" expanded={anchor !== null} onAction={() => setAnchor(anchor ? null : (ref.current?.querySelector("button") ?? null))} />
      {anchor && (
        <Popover variant="pinned" anchor={anchor} width={340} label={t("copilot.pinned_title", { count: items.length })} onClose={close}>
          <div className="np-pop__body">
            <div className="np-pop__title">
              <Icon name="pin" size={13} /> {t("copilot.pinned_title", { count: items.length })}
            </div>
            {items.length === 0 && <p className="np-muted">{t("copilot.pinned_empty")}</p>}
            {items.map((item) => (
              <div className="cw-pinrow" key={item.id}>
                <span className="cw-pinrow__text">{item.text}</span>
                <PushButton label={t("copilot.edit")} size="small" variant="quiet" onAction={() => c.edit(item)} />
                <PushButton label={t("copilot.unpin")} size="small" onAction={() => void c.unpin(item)} />
              </div>
            ))}
            <p className="np-dim">{t("copilot.pinned_note")}</p>
          </div>
        </Popover>
      )}
    </span>
  );
}

/** CS-R4: the dedicated layout's council column. */
export function CouncilColumn({ bridge, c, now, mode, banner, announce, askKey, askSeq = 0 }: { bridge: Bridge; c: Copilot; now: number; mode: ReactNode; banner: ReactNode; announce: (e: AnnounceEvent) => void; askKey?: string; askSeq?: number }) {
  const [asking, setAsking] = useState(false);
  // a `call_ask` request (menu bar, Ask About This Call) opens the field
  useEffect(() => { if (askSeq) setAsking(true); }, [askSeq]);
  const agents = c.status?.agents.length ?? 0;
  return (
    <div className="cs-right" data-region="CS-R4">
      {/* @cpt-begin:cpt-noter-flow-ui-copilot-read-cards:p1:inst-render */}
      <header className="cs-r4a" data-region="CS-R4a" aria-label={t("copilot.header")}>
        <div className="cs-r1__line">
          <h2 className="t-headline">{c.status?.single_agent ? t("copilot.single") : t("copilot.council", { count: agents })}</h2>
          <span className="np-tb__spacer" />
          {mode}
        </div>
        <div className="cs-r1__line">
          <CardLegend legend={c.legend} />
          <span className="np-tb__spacer" />
          <PushButton label={t("copilot.ask")} size="small" kbd={askKey || undefined} onAction={() => setAsking(true)} />
          <MoreMenu items={c.muteItems} text label={t("copilot.mute")} />
        </div>
      </header>
      {/* @cpt-end:cpt-noter-flow-ui-copilot-read-cards:p1:inst-render */}
      {asking && (
        <div className="cs-r4b" data-region="CS-R4b">
          <AskField c={c} onClose={() => setAsking(false)} focusKey={askSeq} />
        </div>
      )}
      {banner && (
        <div className="cs-r4d" data-region="CS-R4d">
          {banner}
        </div>
      )}
      <div className="cs-r4c" data-region="CS-R4c" aria-label={t("copilot.cards_region")}>
        <CardStack bridge={bridge} c={c} variant="dedicated" capacity={3} now={now} held={false} announce={announce} />
      </div>
      {c.earlier.length > 0 && (
        <div className="cs-r4e" data-region="CS-R4e">
          <EarlierCards bridge={bridge} c={c} now={now} />
        </div>
      )}
    </div>
  );
}

/** FP-R2: the floating layout's council line with Mute, then the legend. */
export function FloatingCouncilLine({ c, mode }: { c: Copilot; mode: ReactNode }) {
  return (
    <div className="fp-r2" data-region="FP-R2">
      <div className="fp-r2__line">
        <b>{c.status?.single_agent ? t("copilot.single") : t("copilot.council_short")}</b>
        {mode}
        <span className="np-tb__spacer" />
        <MoreMenu items={c.muteItems} icon="mute" label={t("copilot.mute")} size="inline" />
      </div>
      {c.legend && (
        <div className="fp-r2__legend">
          <CardLegend legend={c.legend} />
        </div>
      )}
    </div>
  );
}

/** FP-C2: the collapsed strip's card line: the newest card's peek, or **Copilot muted**. */
export function CollapsedCardLine({ c }: { c: Copilot }) {
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-muted-surfaces
  if (c.surface === "MUTED")
    return (
      <div className="cw-cstrip__card" data-region="FP-C2">
        <span className="np-muted">{t("copilot.muted_strip")}</span>
      </div>
    );
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-muted-surfaces
  const card = c.surface === "ACTIVE" ? c.visible[0] : undefined;
  if (!card) return null;
  return (
    <div className="cw-cstrip__card" data-region="FP-C2">
      <div className="cw-peek" data-component="cpt-noter-component-ui-copilot-card" data-variant="peek" title={card.title} lang={langAttr(card.lang)}>
        {c.legend && card.number !== null && <span className="cw-num">{card.number}</span>}
        <b className="cw-peek__kind">{kindLabel(card)}</b>
        <span className="cw-peek__text">{card.title}</span>
      </div>
      {card.kind !== "catch_up" && <IconButton icon="pin" label={t("copilot.pin")} size="inline" onAction={() => void c.handlers(card).pin()} />}
      <IconButton icon="x" label={t("copilot.dismiss")} size="inline" onAction={() => void c.handlers(card).dismiss()} />
    </div>
  );
}

/** FP-R4: the floating layout's cards (and the Ask field), as many as the panel's height fits; it never grows. */
export function FloatingCards({ bridge, c, asking, askSeq = 0, onAsked, now, held, announce }: { bridge: Bridge; c: Copilot; asking: boolean; askSeq?: number; onAsked: () => void; now: number; held: boolean; announce: (e: AnnounceEvent) => void }) {
  const [height, setHeight] = useState(() => globalThis.innerHeight ?? 800);
  useEffect(() => {
    const onResize = () => setHeight(globalThis.innerHeight);
    globalThis.addEventListener?.("resize", onResize);
    return () => globalThis.removeEventListener?.("resize", onResize);
  }, []);
  return (
    <div className="fp-r4" data-region="FP-R4" aria-label={t("copilot.cards_region")}>
      {asking && (
        <div className="fp-ask">
          <AskField c={c} onClose={onAsked} focusKey={askSeq} />
        </div>
      )}
      <CardStack bridge={bridge} c={c} variant="compact" capacity={floatingCapacity(height)} now={now} held={held} announce={announce} />
    </div>
  );
}
