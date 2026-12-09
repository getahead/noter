// The Agents page's pure rules: row state and text, grouping and filter, share validation, save order, reorder,
// council rows and the runtime choices. No core calls here (actions.ts), so every rule is unit-testable.
import type { AgentPatch, AgentView, AgentsView, CallTypeId, CouncilMode, RuntimeAvailability, RuntimeChoice, RuntimeUnavailableReason } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { locale, t } from "../../i18n/format";

export const COUNCIL = "council";

/** An agent's unsaved field values, kept apart from its confirmed record. */
export type Draft = Pick<AgentPatch, "name" | "runtime" | "model" | "effort" | "tools" | "call_types" | "budget_share">;
export type Drafts = Record<string, Draft>;
export type FieldError = { field: keyof Draft | "form"; text: string };
export type RowState = "enabled" | "disabled" | "runtime-unavailable" | "switched-itself-off";

// @cpt-state:cpt-noter-state-ui-agents-availability:p1
/** The displayed availability: the core's status wins over the enabled switch. */
export function rowState(a: AgentView): RowState {
  // The status is read fresh from every core answer: an enable that comes back paused shows the reason, and a restored runtime clears it.
  // @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-paused
  // @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-enable-unavailable
  if (a.status.type === "paused") return "runtime-unavailable";
  // @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-enable-unavailable
  // @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-paused
  // @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-auto-off
  if (a.status.type === "switched_off") return "switched-itself-off";
  // @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-auto-off
  // @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-disabled
  // @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-runtime-restored
  return a.enabled && a.status.type !== "disabled" ? "enabled" : "disabled";
  // @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-runtime-restored
  // @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-disabled
}

const percent = (share: number) => new Intl.NumberFormat(locale(), { style: "percent", maximumFractionDigits: 0 }).format(share);

export const hitText = (a: AgentView): string => (a.stats.cards_7d && a.stats.useful_share != null ? percent(a.stats.useful_share) : t("agents.no_data"));

const TOOL: Record<RuntimeChoice, "claude" | "codex" | "local"> = { claude_api_key: "claude", claude_account: "claude", codex_api_key: "codex", chatgpt_account: "codex", local: "local" };
const PROVIDER: Record<RuntimeChoice, MsgKey> = { claude_api_key: "agents.provider.anthropic", claude_account: "agents.provider.claude", codex_api_key: "agents.provider.codex", chatgpt_account: "agents.provider.chatgpt", local: "agents.tool_name.local" };
export const isAccount = (r: RuntimeChoice) => r === "claude_account" || r === "chatgpt_account";
export const toolName = (r: RuntimeChoice) => t(`agents.tool_name.${TOOL[r]}`);
export const runtimeLabel = (r: RuntimeChoice) => t(`agents.runtime.${r}`);
export const fixLabel = (r: RuntimeChoice) => t(`agents.fix.${r}`);

export const reasonText = (r: RuntimeChoice, reason: RuntimeUnavailableReason) => t(`agents.reason.${reason}`, { provider: t(PROVIDER[r]), tool: toolName(r) });

/** The row's second line: **Claude Code · haiku · low**, with **your account** for an account runtime. */
export function subtitle(a: AgentView, runtimes: RuntimeAvailability[]): string {
  const label = runtimes.find((r) => r.runtime === a.runtime)?.models.find((m) => m.id === a.model)?.label ?? a.model;
  const args = { runtime: toolName(a.runtime), model: label.toLowerCase(), effort: a.effort };
  return t(isAccount(a.runtime) ? "agents.sub_account" : "agents.sub", args);
}

// @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-list
/** Built-in and added rows in core order; a call-type filter keeps the agents that run on it. */
export function groups(agents: AgentView[], filter: CallTypeId | null): { built: AgentView[]; added: AgentView[] } {
  const shown = [...agents].sort((a, b) => a.order - b.order).filter((a) => !filter || a.call_types.includes(filter));
  return { built: shown.filter((a) => a.builtin), added: shown.filter((a) => !a.builtin) };
}
// @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-list

// @cpt-algo:cpt-noter-algo-ui-agents-save-fields:p1

/** The first broken field of an agent's draft, or null when it may be saved. */
// @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-total
export const sharesTotal = (agents: AgentView[], drafts: Drafts): number => agents.reduce((sum, a) => sum + (drafts[a.id]?.budget_share ?? a.budget_share), 0);
// @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-total

export function validate(a: AgentView, d: Draft, agents: AgentView[], drafts: Drafts, runtimes: RuntimeAvailability[]): FieldError | null {
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-validate
  if (d.name != null && !d.name.trim()) return { field: "name", text: t("agents.name_required") };
  const share = d.budget_share;
  if (share != null && !(Number.isFinite(share) && share >= 0 && share <= 100)) return { field: "budget_share", text: t("agents.share_range") };
  const rt = runtimes.find((r) => r.runtime === (d.runtime ?? a.runtime));
  if (d.runtime != null && !rt?.available) return { field: "runtime", text: reasonText(d.runtime, rt?.reason ?? "no_key") };
  const model = d.model ?? (d.runtime != null ? undefined : a.model);
  if ((d.model != null || d.runtime != null) && !rt?.models.some((m) => m.id === model)) return { field: "model", text: t("agents.invalid") };
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-validate
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-over
  const total = sharesTotal(agents, drafts);
  if (share != null && total > 100) return { field: "budget_share", text: t("agents.over_budget", { total }) };
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-over
  return null;
}

// @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-share-order
/** The agents with drafts, share decreases first, then increases, then the rest, so no save passes an invalid total.
 * The shares themselves go through one agents_set_shares (actions.ts); this order serves the other fields. */
export function saveOrder(agents: AgentView[], drafts: Drafts): string[] {
  const delta = (a: AgentView) => (drafts[a.id]?.budget_share ?? a.budget_share) - a.budget_share;
  const rank = (a: AgentView) => (delta(a) < 0 ? 0 : delta(a) > 0 ? 1 : 2);
  return agents.filter((a) => drafts[a.id]).sort((x, y) => rank(x) - rank(y)).map((a) => a.id);
}
// @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-share-order

// @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-full-order
/** The complete order with `id` moved by `delta`, or null when it cannot move that way. */
export function moved(order: string[], id: string, delta: -1 | 1): string[] | null {
  const i = order.indexOf(id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= order.length) return null;
  const next = [...order];
  [next[i], next[j]] = [next[j]!, next[i]!];
  return next;
}
// @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-full-order

export interface CouncilRow { call_type: CallTypeId; label: string; live: CouncilMode; post_call: CouncilMode }

// @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-council
/** One row per call type: the core's modes where it has them, else fused live and parallel after the call. */
export function councilRows(v: AgentsView, types: { id: string; label: string }[]): CouncilRow[] {
  const list = types.length ? types : v.council.map((r) => ({ id: r.call_type, label: r.call_type }));
  return list.map(({ id, label }) => {
    const row = v.council.find((r) => r.call_type === id);
    return { call_type: id, label, live: row?.live ?? "fused", post_call: row?.post_call ?? "parallel" };
  });
}
// @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-council

/** The agents column: up to three names, else a count. */
export function summary(type: CallTypeId, agents: AgentView[]): string {
  const on = agents.filter((a) => a.call_types.includes(type));
  if (!on.length) return t("agents.summary_none");
  return on.length <= 3 ? on.map((a) => a.name).join(", ") : t("agents.summary_many", { count: on.length });
}

const GROUPS: [MsgKey, RuntimeChoice[]][] = [
  ["agents.group.accounts", ["claude_account", "chatgpt_account"]],
  ["agents.group.keys", ["claude_api_key", "codex_api_key"]],
  ["agents.group.mac", ["local"]],
];

// @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-options
/** The five runtimes under **Your accounts**, **API keys** and **On this Mac**; unavailable ones stay visible, disabled. */
export function runtimeOptions(runtimes: RuntimeAvailability[]) {
  return GROUPS.flatMap(([group, list]) =>
    list.map((r) => {
      const available = runtimes.find((x) => x.runtime === r)?.available ?? false;
      return { value: r, label: available ? runtimeLabel(r) : t("agents.not_connected", { runtime: runtimeLabel(r) }), disabled: !available, group: t(group) };
    }),
  );
}
// @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-options

// @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-move
/** The complete order after dragging `id` onto `target`'s place, or null when nothing moves. */
export function dropped(order: string[], id: string, target: string): string[] | null {
  const from = order.indexOf(id);
  const to = order.indexOf(target);
  if (from < 0 || to < 0 || from === to) return null;
  const next = order.filter((x) => x !== id);
  next.splice(to, 0, id);
  return next;
}
// @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-move

export const money = (usd: number) => new Intl.NumberFormat(locale(), { style: "currency", currency: "USD" }).format(usd);
