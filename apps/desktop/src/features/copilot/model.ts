// Live copilot cards (docs/features/ui/copilot.md): the pure parts of the council column — which surface the
// status names, its banner, the key legend, the floating capacity, card age and the held-arrival queue.
import type { CardKind, CardView, CopilotOffReason, CopilotStatus, DegradedState } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { locale, t } from "../../i18n/format";
import { modifierCaps } from "../settings/accelerator";

export type Surface = "FLAG_OFF" | "LISTENING" | "ACTIVE" | "MUTED" | "BUDGET_PAUSED" | "SENSITIVE_OFF" | "NO_RUNTIME";

/** When the core tries the cloud runtime again after a local fallback for this call (or for no call in particular), from `degraded:changed`. */
export const retryAt = (degraded: readonly DegradedState[], callId: string | null): number | null => {
  const d = degraded.find((s) => s.type === "switched_to_local" && (s.call_id === callId || s.call_id === null));
  return d?.type === "switched_to_local" ? d.retry_at : null;
};

/** The core's `copilot_off` reason for this call, from `degraded:changed`. */
export const offReason = (degraded: readonly DegradedState[], callId: string | null): CopilotOffReason | null => {
  const d = degraded.find((s) => s.type === "copilot_off" && s.call_id === callId);
  return d?.type === "copilot_off" ? d.reason : null;
};

/** The newer of the app slice and the Channel's status (both carry `version`). */
export const newest = (a: CopilotStatus | null | undefined, b: CopilotStatus | null | undefined): CopilotStatus | null =>
  !a ? (b ?? null) : !b ? a : b.version >= a.version ? b : a;

// @cpt-state:cpt-noter-state-ui-copilot-surface:p1
// @cpt-algo:cpt-noter-algo-ui-copilot-status:p1
export function copilotSurface(s: CopilotStatus | null, off: CopilotOffReason | null, cards: number): Surface {
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-flag
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-disabled
  if (!s?.flag_on || off === "flag_off") return "FLAG_OFF";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-disabled
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-flag
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-mute-view
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-muted
  if (s.muted || off === "muted") return "MUTED";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-muted
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-mute-view
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-sensitive-off
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-local-missing
  if (off === "sensitive_no_local_model") return "SENSITIVE_OFF";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-local-missing
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-sensitive-off
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-no-runtime
  if (off === "no_runtime") return "NO_RUNTIME";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-no-runtime
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-cap-reached
  if (s.budget.level === "paused") return "BUDGET_PAUSED";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-cap-reached
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-running
  // leaving muted, budget, sensitive-off or no-runtime (or the flag coming on) lands here
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-enabled
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-unmuted
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-cap-resume
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-runtime-back
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-first-card
  // @cpt-begin:cpt-noter-state-ui-copilot-surface:p1:inst-empty
  return cards > 0 ? "ACTIVE" : "LISTENING";
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-empty
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-first-card
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-runtime-back
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-cap-resume
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-unmuted
  // @cpt-end:cpt-noter-state-ui-copilot-surface:p1:inst-enabled
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-running
}

// @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-budget
/** Spend and cap in the locale's currency; an account's usage limit is not a dollar charge. */
export const money = (usd: number): string => new Intl.NumberFormat(locale(), { style: "currency", currency: "USD" }).format(usd);
export function budgetText(s: CopilotStatus): { text: string; warn: boolean } | null {
  const { spent_usd, cap_usd, level, on_account } = s.budget;
  if (on_account || spent_usd === null || cap_usd === null) return null;
  return { text: t("copilot.budget", { spent: money(spent_usd), cap: money(cap_usd) }), warn: level !== "ok" };
}
/** The higher cap **Raise Cap to $2** offers. shortcut: doubles the current cap; take the core's next step when the contract names one. */
export const raisedCap = (s: CopilotStatus): number => Math.max(1, (s.budget.cap_usd ?? 0) * 2);
// @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-budget

export interface CopilotBanner {
  id: string;
  severity: "info" | "degraded" | "warning";
  text: string;
  action?: "unmute" | "raise";
}

/** CS-R4d / FP-R3: the one copilot banner for this status, if any. */
export function copilotBanner(surface: Surface, s: CopilotStatus | null, now: number, retry: number | null = null): CopilotBanner | null {
  if (!s) return null;
  if (surface === "MUTED" && s.muted) {
    const m = s.muted;
    const text =
      m.scope.type === "for_minutes" && m.until !== null
        ? t("copilot.muted_minutes", { count: Math.max(1, Math.ceil((m.until - now) / 60_000)) })
        : m.scope.type === "call_type"
          ? t("copilot.muted_call_type")
          : t("copilot.muted_call");
    return { id: "copilot-muted", severity: "info", text, action: "unmute" };
  }
  // @cpt-begin:cpt-noter-flow-ui-copilot-mute-status:p1:inst-cap
  if (surface === "BUDGET_PAUSED") return { id: "copilot-budget", severity: "degraded", text: t("copilot.budget_paused"), action: "raise" };
  // @cpt-end:cpt-noter-flow-ui-copilot-mute-status:p1:inst-cap
  if (surface === "SENSITIVE_OFF") return { id: "copilot-sensitive", severity: "warning", text: t("copilot.sensitive_off") };
  if (surface === "NO_RUNTIME") return { id: "copilot-runtime", severity: "warning", text: t("copilot.no_runtime") };
  if (s.mode === "switched_to_local") return { id: "copilot-local", severity: "degraded", text: retry === null ? t("copilot.switched_local") : t("copilot.switched_local_retry", { count: Math.max(1, Math.ceil((retry - now) / 60_000)) }) };
  return null;
}

export interface Legend {
  pin: string;
  dismiss: string | null;
  /** The working numbers: "number", or the ones left when another app holds a chord, such as "1–2". */
  numbers: string;
}

// @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-keys
/** The key legend from Settings: hidden (with the number badges) when the core holds no card keys. */
export function cardLegend(s: CopilotStatus | null, surface: Surface, panelKey: boolean, presenting: boolean): Legend | null {
  // @cpt-begin:cpt-noter-algo-ui-copilot-status:p1:inst-no-keys
  if (!s || !s.card_keys.registered || presenting || (surface !== "ACTIVE" && surface !== "LISTENING")) return null;
  // @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-no-keys
  // a conflict names its chord, such as ⌃⌥⌘3: its last character is the card number
  const taken = new Set(s.card_keys.conflicts.map((c) => c.slice(-1)));
  const free = ["1", "2", "3"].filter((n) => !taken.has(n));
  if (!free.length) return null;
  const numbers = free.length === 3 ? t("copilot.legend_number") : free.length === 1 ? free[0] : free.join(free.length === 2 && free[1] === String(+free[0] + 1) ? "–" : ", ");
  // panel-local chords use ⌘ and ⌘⇧ while the panel is key
  const { modifiers } = s.card_keys;
  const pin = panelKey ? "⌘" : modifierCaps(modifiers);
  const dismiss = panelKey ? "⇧⌘" : s.card_keys.dismiss_keys ? modifierCaps({ ...modifiers, shift: true }) : null;
  return { pin, dismiss, numbers };
}
// @cpt-end:cpt-noter-algo-ui-copilot-status:p1:inst-keys

// @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-capacity
/** Floating panel capacity by its height: 1 below 380 pt, 2 at 380–599 pt, 3 from 600 pt. */
export const floatingCapacity = (height: number): number => (height < 380 ? 1 : height < 600 ? 2 : 3);
// @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-capacity

// @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-age
/** **now**, **45 s**, **1 min**; the body turns secondary from 60 s. Expiry is the core's. */
export function cardAge(createdAt: number, now: number): { text: string; aged: boolean } {
  const s = Math.max(0, Math.floor((now - createdAt) / 1000));
  if (s < 15) return { text: t("copilot.age_now"), aged: false };
  if (s < 60) return { text: t("copilot.age_seconds", { count: s }), aged: false };
  return { text: t("copilot.age_minutes", { count: Math.floor(s / 60) }), aged: true };
}
// @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-age

/** A card the stack can show: not pinned away, dismissed or expired. */
export const isLive = (c: CardView): boolean => c.state === "shown" || c.state === "held" || c.state === "streaming" || c.state === "queued";

// @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-held-arrivals
/** While the stack is held, keep the cards on screen and queue unsolicited arrivals; solicited cards go on top at once. */
export function admit(live: readonly CardView[], shown: ReadonlySet<string> | null, held: boolean): { cards: CardView[]; waiting: number } {
  if (!held || shown === null) return { cards: [...live], waiting: 0 };
  const cards = live.filter((c) => shown.has(c.id) || c.solicited);
  return { cards, waiting: live.length - cards.length };
}
// @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-held-arrivals

/** The card's kind as the head shows it. */
const KIND: Record<CardKind, MsgKey> = {
  ask: "copilot.kind.ask",
  answer: "copilot.kind.answer",
  context: "copilot.kind.context",
  pin: "copilot.kind.pin",
  catch_up: "copilot.kind.catch_up",
  carry_forward: "copilot.kind.context",
};
export const kindLabel = (c: CardView): string => t(KIND[c.kind]);

/** VoiceOver: "Context from Architect, now: On 2 Oct you and Dmitri agreed…". */
export const cardLabel = (c: CardView, age: string): string => t("copilot.card_label", { kind: kindLabel(c), agent: c.agent.name, age, title: c.title });

// @cpt-begin:cpt-noter-algo-ui-copilot-card-stream:p1:inst-announce
/** The polite announcement of a new card: type, agent and first sentence up to 100 characters. */
export function arrivalText(c: CardView): string {
  const first = c.title.split(/(?<=[.!?])\s/)[0] ?? c.title;
  return t("copilot.card_new", { kind: kindLabel(c), agent: c.agent.name, text: first.length > 100 ? `${first.slice(0, 99)}…` : first });
}
// @cpt-end:cpt-noter-algo-ui-copilot-card-stream:p1:inst-announce

/** The pin feedback's card text, cut to a short line. */
export const shortTitle = (title: string): string => (title.length > 40 ? `${title.slice(0, 39).trimEnd()}…` : title);
