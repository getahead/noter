// The Agents page's state and core calls: plain functions over one window-lifetime store, so the toolbar
// (Add Agent) and the page share them and every flow is unit-testable without a DOM.
import { useSyncExternalStore } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { AgentPatch, AgentTemplate, AgentView, AgentsView, CallTypeId, CallTypeInfo, CoreError, CouncilMode, Result } from "../../core/bindings";
import { t } from "../../i18n/format";
import { askAlert, type Ask } from "../../ui/dialogs/alerts";
import { holdUndo, runUndo } from "../history/undo";
import { loadSettings } from "../settings/actions";
import { COUNCIL, saveOrder, validate, type Draft, type Drafts, type FieldError, reasonText, runtimeLabel } from "./model";

export interface AgentsState {
  status: "LOADING" | "READY" | "ERROR";
  view: AgentsView | null;
  types: CallTypeInfo[];
  /** COUNCIL or an agent id. */
  selected: string;
  pane: "settings" | "skill";
  drafts: Drafts;
  errors: Record<string, FieldError>;
  filter: CallTypeId | null;
  /** A just-created agent whose Name field takes focus once. */
  focusName: string | null;
  /** The page-level refusal of the last action (create, toggle, reorder, remove, mode). */
  notice: string | null;
  /** **Turned on for 1:1 calls**, shown for 2.5 s after Turn On. */
  turnedOn: { id: string; type: CallTypeId } | null;
}

const initial = (): AgentsState => ({ status: "LOADING", view: null, types: [], selected: COUNCIL, pane: "settings", drafts: {}, errors: {}, filter: null, focusName: null, notice: null, turnedOn: null });
let state = initial();
const listeners = new Set<() => void>();
export const agentsState = () => state;
export const setAgents = (patch: Partial<AgentsState> | ((s: AgentsState) => Partial<AgentsState>)) => {
  state = { ...state, ...(typeof patch === "function" ? patch(state) : patch) };
  listeners.forEach((l) => l());
};
/** Tests start from nothing. */
let settingsAsked = false;
/** Budget per call shows Settings' cap, which the window holds only after `settings_get`: ask once, and again after a failed read. */
export function ensureSettings(bridge: Bridge, held: unknown): void {
  if (settingsAsked || held) return;
  settingsAsked = true;
  void loadSettings(bridge).then((res) => void (res.status !== "ok" && (settingsAsked = false)));
}
export const resetAgents = () => (cancelShareSave(), (state = initial()), (queue = Promise.resolve()), announced.clear(), (settingsAsked = false), listeners.forEach((l) => l()));
export const useAgents = (): AgentsState => useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => state, () => state);

const KEY = "agents";
const act = <T>(bridge: Bridge, cmd: Parameters<Bridge["act"]>[1], run: () => Promise<Result<T>>) => bridge.act(`${KEY}:${cmd}`, cmd, run, { screen: KEY });
/** A call type's display name (1:1), or its id before the list is read. */
export const callTypeLabel = (id: CallTypeId) => state.types.find((x) => x.id === id)?.label ?? id;

/** Write a returned agent by identity; an answer older than the held revision is dropped. */
export function applyAgent(a: AgentView) {
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-store
  setAgents((s) => {
    if (!s.view) return {};
    const held = s.view.agents.find((x) => x.id === a.id);
    if (held && held.rev > a.rev) return {};
    const agents = held ? s.view.agents.map((x) => (x.id === a.id ? a : x)) : [...s.view.agents, a];
    return { view: { ...s.view, agents } };
  });
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-store
}

// @cpt-flow:cpt-noter-flow-ui-agents-add-edit:p1
// @cpt-state:cpt-noter-state-ui-agents-editor:p1
export async function loadAgents(bridge: Bridge): Promise<void> {
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-open
  setAgents({ status: "LOADING" });
  const [res, types] = await Promise.all([act(bridge, "agents_get", () => bridge.core.agentsGet({})), act(bridge, "call_types_list", () => bridge.core.callTypesList({}))]);
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-open
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-read-error
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-failure
  if (res.status !== "ok") return setAgents({ status: "ERROR" });
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-failure
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-read-error
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-loaded
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-removed
  const view = res.data;
  setAgents((s) => ({
    status: "READY",
    view,
    types: types.status === "ok" ? types.data.call_types : s.types,
    selected: view.agents.some((a) => a.id === s.selected) ? s.selected : COUNCIL,
  }));
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-removed
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-loaded
}

// @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-select
// @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-select-council
/** Select a row; drafts stay by agent, so coming back finds them. */
export const select = (id: string) => setAgents((s) => ({ selected: id, pane: id === s.selected ? s.pane : "settings", notice: null }));
// @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-select-council
// @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-select

// @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-deep-link
/** The agent id of an `agent:<id>` route key, or null for the page itself. */
export const agentIdOf = (key: string) => (key.startsWith("agent:") ? key.slice("agent:".length) : null);

/** A deep link: open that agent's settings once the registry has it, else stay on Council. */
export function openAgent(id: string | null) {
  if (id && state.view?.agents.some((a) => a.id === id)) select(id);
}
// @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-deep-link

export async function createAgent(bridge: Bridge, template: AgentTemplate): Promise<void> {
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-create
  const res = await act(bridge, "agent_create", () => bridge.core.agentCreate({ template }));
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-create
  if (res.status !== "ok") return setAgents({ notice: t("agents.write_error") });
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-select-new
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-runtime-default
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-return-add
  applyAgent(res.data.agent);
  setAgents({ selected: res.data.agent.id, pane: "settings", focusName: res.data.agent.id, filter: null, notice: null });
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-return-add
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-runtime-default
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-select-new
}

const errorFor = (e: CoreError): FieldError => {
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-invalid
  if (e.code === "invalid_input" && e.detail?.type === "validation") return { field: (e.detail.field === "budget_share" || e.detail.field === "name" ? e.detail.field : "form") as FieldError["field"], text: t("agents.invalid") };
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-invalid
  if (e.code === "conflict") return { field: "form", text: t("agents.conflict") };
  return { field: "form", text: t("agents.write_error") };
};

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
let queue: Promise<unknown> = Promise.resolve();
/** Saves run one after another, so an earlier answer never overwrites a newer draft. */
const serial = <T>(f: () => Promise<T>): Promise<T> => {
  const next = queue.then(f);
  queue = next.catch(() => undefined);
  return next;
};

/** Save one agent's draft with its latest confirmed revision; true when the core accepted it. */
async function saveOne(bridge: Bridge, id: string): Promise<boolean> {
  const agent = state.view?.agents.find((a) => a.id === id);
  const draft = state.drafts[id];
  if (!agent || !draft) return true;
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-save
  const res = await act(bridge, "agent_update", () => bridge.core.agentUpdate({ agent_id: id, rev: agent.rev, patch: draft as AgentPatch }));
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-save
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-save-result
  if (res.status === "ok") {
    const a = res.data.agent;
    applyAgent(a);
    setAgents((s) => {
      // only the fields that still hold what was sent leave the draft; a newer edit stays
      const left = Object.fromEntries(Object.entries(s.drafts[id] ?? {}).filter(([k, v]) => !same(v, draft[k as keyof Draft])));
      const { [id]: _done, ...errors } = s.errors;
      const { [id]: _sent, ...drafts } = s.drafts;
      return { drafts: Object.keys(left).length ? { ...drafts, [id]: left } : drafts, errors };
    });
    // @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-return-runtime
    // @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-runtime-undo
    // @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-runtime-feedback
    if (draft.runtime && draft.runtime !== agent.runtime)
      holdUndo({ target: { type: "change", change_id: res.data.change_id }, message: t("agents.now_runs_on", { name: a.name, runtime: runtimeLabel(a.runtime) }), refresh: () => loadAgents(bridge) });
    // @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-runtime-feedback
    // @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-runtime-undo
    // @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-return-runtime
    return true;
  }
  const e = res.error;
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-unavailable
  if (e.code === "runtime_unavailable") {
    const { runtime: _r, model: _m, ...rest } = draft;
    const reason = e.detail?.type === "runtime" ? e.detail.reason : "no_key";
    setAgents((s) => ({ drafts: { ...s.drafts, [id]: rest }, errors: { ...s.errors, [id]: { field: "runtime", text: reasonText(draft.runtime ?? agent.runtime, reason) } } }));
    return false;
  }
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-unavailable
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-conflict
  setAgents((s) => ({ errors: { ...s.errors, [id]: errorFor(e) } }));
  return false;
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-conflict
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-save-result
}

/** Save the whole set of changed shares at once (all or nothing, one Undo batch); an invalid set stays as drafts with its error. */
async function saveShares(bridge: Bridge, say?: (text: string) => void): Promise<boolean> {
  const s = state;
  if (!s.view) return true;
  const changed = s.view.agents.filter((a) => s.drafts[a.id]?.budget_share != null && s.drafts[a.id]!.budget_share !== a.budget_share);
  if (!changed.length) return true;
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-share-order
  const errors = changed.flatMap((a) => {
    const e = validate(a, { budget_share: s.drafts[a.id]!.budget_share }, s.view!.agents, s.drafts, s.view!.runtimes);
    return e ? [[a.id, e] as const] : [];
  });
  if (errors.length) {
    setAgents((x) => ({ errors: { ...x.errors, ...Object.fromEntries(errors) } }));
    say?.(errors[0]![1].text);
    return true;
  }
  const sent = Object.fromEntries(changed.map((a) => [a.id, s.drafts[a.id]!.budget_share]));
  const res = await act(bridge, "agents_set_shares", () => bridge.core.agentsSetShares({ shares: changed.map((a) => ({ agent_id: a.id, rev: a.rev, budget_share: sent[a.id]! })) }));
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-share-order
  if (res.status !== "ok") {
    setAgents((x) => ({ errors: { ...x.errors, ...Object.fromEntries(changed.map((a) => [a.id, errorFor(res.error)])) } }));
    return false;
  }
  setAgents((x) => {
    const drafts = { ...x.drafts };
    const errors = { ...x.errors };
    for (const [id, share] of Object.entries(sent)) {
      const { budget_share, ...rest } = drafts[id] ?? {};
      if (budget_share === share) (delete errors[id], Object.keys(rest).length ? (drafts[id] = rest) : delete drafts[id]);
    }
    return { view: res.data.agents, drafts, errors };
  });
  holdUndo({ target: { type: "batch", batch_id: res.data.batch_id }, message: t("agents.shares_saved"), refresh: () => loadAgents(bridge) });
  return true;
}

/** Save every valid draft: the shares as one set first, then the other fields; stop at the first refusal. Invalid drafts stay with their error. */
export function saveDrafts(bridge: Bridge, say?: (text: string) => void): Promise<void> {
  return serial(async () => {
    // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-submit
    if (!(await saveShares(bridge, say))) return void (await loadAgents(bridge));
    // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-submit
    for (const id of saveOrder(state.view?.agents ?? [], state.drafts)) {
      const s = state;
      const agent = s.view?.agents.find((a) => a.id === id);
      const draft = s.drafts[id];
      if (!s.view || !agent || !draft) continue; // removed, or its draft went, while an earlier save ran
      const error = validate(agent, draft, s.view.agents, s.drafts, s.view.runtimes);
      if (error) {
        setAgents((x) => ({ errors: { ...x.errors, [id]: error } }));
        if (error.field === "budget_share") say?.(error.text);
        continue;
      }
      // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-return-save
      // a refusal part-way leaves earlier saves confirmed: reread so the list shows exactly what the core holds
      // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-submit
      if (!(await saveOne(bridge, id))) return void (await loadAgents(bridge));
      // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-submit
      // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-return-save
    }
  });
}

/** Change an agent's field values; `commit` false keeps typing local until the field is left. */
export function edit(bridge: Bridge, id: string, patch: Draft, commit = true, say?: (text: string) => void): Promise<void> {
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-edit
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-save-fields
  // @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-draft
  setAgents((s) => {
    const { [id]: _e, ...errors } = s.errors;
    return { drafts: { ...s.drafts, [id]: { ...s.drafts[id], ...patch } }, errors };
  });
  // @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-draft
  return commit ? saveDrafts(bridge, say) : Promise.resolve();
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-save-fields
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-edit
}

export const SHARE_SETTLE_MS = 400;
let shareTimer: ReturnType<typeof setTimeout> | null = null;
/** A share moves with the slider: keep each value as the draft and save once it settles, not once per step. */
export function editShare(bridge: Bridge, id: string, budget_share: number, say?: (text: string) => void): Promise<void> {
  void edit(bridge, id, { budget_share }, false);
  if (shareTimer) clearTimeout(shareTimer);
  return new Promise((done) => (shareTimer = setTimeout(() => ((shareTimer = null), void saveDrafts(bridge, say).then(done)), SHARE_SETTLE_MS)));
}
/** Leaving the page drops a pending share save; the draft stays. */
export const cancelShareSave = () => void (shareTimer && clearTimeout(shareTimer), (shareTimer = null));

/** One-field writes outside the drafts (the row switch, Turn On): the wanted value with the current revision. */
async function update(bridge: Bridge, a: AgentView, patch: AgentPatch): Promise<boolean> {
  const res = await act(bridge, "agent_update", () => bridge.core.agentUpdate({ agent_id: a.id, rev: a.rev, patch }));
  if (res.status === "ok") return (applyAgent(res.data.agent), setAgents({ notice: null }), true);
  setAgents({ notice: res.error.code === "conflict" ? t("agents.conflict") : t("agents.write_error") });
  if (res.error.code === "conflict" || res.error.code === "runtime_unavailable") await loadAgents(bridge);
  return false;
}

// @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-enable
// @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-enabled
// @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-user-disable
export const setEnabled = (bridge: Bridge, a: AgentView, enabled: boolean) => update(bridge, a, { enabled });
// @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-user-disable
// @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-enabled
// @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-enable

// @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-update-runtime
/** The row's one-click fix: switch to the runtime the core offered, with Undo. */
export async function applyFix(bridge: Bridge, a: AgentView, runtime: AgentView["runtime"]): Promise<void> {
  const model = state.view?.runtimes.find((r) => r.runtime === runtime)?.models[0]?.id;
  await edit(bridge, a.id, { runtime, ...(model ? { model } : {}) });
}
// @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-update-runtime

// @cpt-algo:cpt-noter-algo-ui-agents-auto-off-notice:p1
// @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-turn-on
// @cpt-begin:cpt-noter-state-ui-agents-availability:p1:inst-type-restored
/** Restore only the switched-off call type; enabled and the other memberships stay as they are. */
export async function turnOn(bridge: Bridge, a: AgentView, type: CallTypeId): Promise<void> {
  const ok = await update(bridge, a, { call_types: a.call_types.includes(type) ? a.call_types : [...a.call_types, type] });
  // @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-restored
  if (ok) setAgents({ turnedOn: { id: a.id, type } });
  // @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-restored
}
// @cpt-end:cpt-noter-state-ui-agents-availability:p1:inst-type-restored
// @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-turn-on

const announced = new Set<string>();
// @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-once
/** The switched-off agents the core has not marked acknowledged; each is also announced once per window until the ack lands. */
export function takeNotices(agents: AgentView[]): AgentView[] {
  const fresh = agents.filter((a) => a.status.type === "switched_off" && !a.status.acknowledged && !announced.has(`${a.id}/${a.status.call_type}`));
  fresh.forEach((a) => a.status.type === "switched_off" && announced.add(`${a.id}/${a.status.call_type}`));
  return fresh;
}

/** The notices to show now: only the new ones, each acknowledged to the core as it is first shown. */
export function announceSwitchedOff(bridge: Bridge, agents: AgentView[]): AgentView[] {
  const fresh = takeNotices(agents);
  fresh.forEach((a) => void ackNotice(bridge, a));
  return fresh;
}

/** AG-R0 showed the notice: tell the core so it is not announced again. Best effort; a failure only repeats the notice next visit. */
export async function ackNotice(bridge: Bridge, a: AgentView): Promise<void> {
  if (a.status.type === "switched_off") await bridge.core.agentSwitchedOffAck({ agent_id: a.id, call_type: a.status.call_type });
}
// @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-once

// @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-undo
/** Undo of the notice: History's undo of the core's own change, then a re-read; Turn On when History no longer has the change. */
export async function undoSwitchOff(bridge: Bridge, a: AgentView): Promise<void> {
  if (a.status.type !== "switched_off") return;
  // the notice holds a snapshot; Turn On needs the current rev and call types
  if (!a.status.change_id) return turnOn(bridge, state.view?.agents.find((x) => x.id === a.id) ?? a, a.status.call_type);
  holdUndo({ target: { type: "change", change_id: a.status.change_id }, message: t("agents.switched_off_notice", { name: a.name, type: callTypeLabel(a.status.call_type) }), refresh: () => loadAgents(bridge) });
  await runUndo(bridge);
}
// @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-undo

// @cpt-flow:cpt-noter-flow-ui-agents-order-remove:p1
export async function reorder(bridge: Bridge, order: string[], id: string, say?: (text: string) => void): Promise<boolean> {
  // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-reorder
  const res = await act(bridge, "agents_reorder", () => bridge.core.agentsReorder({ order }));
  if (res.status !== "ok") {
    // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove-error
    setAgents({ notice: t("agents.write_error") });
    await loadAgents(bridge);
    return false;
    // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove-error
  }
  setAgents({ view: res.data, notice: null });
  const sorted = [...res.data.agents].sort((a, b) => a.order - b.order);
  const pos = sorted.findIndex((a) => a.id === id);
  if (pos >= 0) say?.(t("agents.moved", { name: sorted[pos]!.name, pos: pos + 1, count: sorted.length }));
  return true;
  // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-reorder
}

export async function removeAgent(bridge: Bridge, a: AgentView, ask?: Ask): Promise<void> {
  if (a.builtin) return;
  // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove-alert
  // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-cancel-remove
  const spec = { title: t("agents.remove_title", { name: a.name }), message: t("agents.remove_message"), cancel: t("dialogs.cancel"), confirm: t("agents.remove_confirm"), destructive: true };
  if (!(await askAlert(spec, ask))) return;
  // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-cancel-remove
  // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove-alert
  // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove
  const res = await act(bridge, "agent_remove", () => bridge.core.agentRemove({ agent_id: a.id }));
  if (res.status !== "ok") return setAgents({ notice: t("agents.write_error") });
  setAgents((s) => {
    const { [a.id]: _d, ...drafts } = s.drafts;
    return { view: s.view && { ...s.view, agents: s.view.agents.filter((x) => x.id !== a.id) }, drafts, selected: COUNCIL, notice: null };
  });
  // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-remove
}

// @cpt-flow:cpt-noter-flow-ui-agents-council:p1
export async function setMode(bridge: Bridge, call_type: CallTypeId, live: CouncilMode, post_call: CouncilMode): Promise<void> {
  // @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-mode
  const res = await act(bridge, "council_set_mode", () => bridge.core.councilSetMode({ call_type, live, post_call }));
  // @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-mode
  // @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-mode-result
  // @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-return-council
  setAgents(res.status === "ok" ? { view: res.data, notice: null } : { notice: t("agents.write_error") });
  // @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-return-council
  // @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-mode-result
}

// @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-membership
/** Tick or clear one call type under **Runs on**: the full wanted list goes to the core. */
export function setRunsOn(bridge: Bridge, a: AgentView, type: CallTypeId, on: boolean): Promise<void> {
  const current = state.drafts[a.id]?.call_types ?? a.call_types;
  const call_types = on ? [...new Set([...current, type])] : current.filter((x) => x !== type);
  return edit(bridge, a.id, { call_types });
}
// @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-membership

// @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-filter
/** The council's agents summary toggles the list filter; Show All clears it. */
export const toggleFilter = (type: CallTypeId | null) => setAgents((s) => ({ filter: type && s.filter !== type ? type : null }));
// @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-filter
