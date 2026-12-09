// Agents (⌘7): AG-R2 list with the pinned Council row and AG-R3 editor or council pane (prototype screen('agents')).
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import { useBridge } from "../../app/bridge/context";
import { useAnnounce } from "../../app/a11y/announce";
import { useWindow } from "../../app/use-window";
import type { AgentView } from "../../core/bindings";
import { elementId } from "../../app/element-id";
import { t } from "../../i18n/format";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { InlineStatus } from "../../ui/feedback/inline-status";
import { Icon } from "../../ui/icons";
import { Badge } from "../../ui/primitives/badge";
import { PushButton } from "../../ui/primitives/push-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import { announceSwitchedOff, openAgent, applyAgent, applyFix, callTypeLabel, cancelShareSave, edit, editShare, loadAgents, removeAgent, reorder, select, setAgents, setEnabled, setMode, setRunsOn, toggleFilter, turnOn, undoSwitchOff, useAgents } from "./actions";
import { AgentEditor } from "./AgentEditor";
import { AgentRow, rowId } from "./AgentRow";
import { CouncilPane } from "./CouncilPane";
import { COUNCIL, dropped, groups, moved } from "./model";
import { loadSettings } from "../settings/actions";
import { SkillView } from "./SkillView";
import "./agents.css";

const SLOW_MS = 300;

/** Rereads the registry when another surface changed it: agents added or removed, accounts, settings or capture. */
function useRefresh(bridge: Bridge) {
  const ids = useWindow(bridge, (s) => Object.keys(s.entities.agent).sort().join(","));
  const agents = useWindow(bridge, (s) => s.entities.agent);
  const accounts = useWindow(bridge, (s) => s.whole.accounts);
  const settings = useWindow(bridge, (s) => s.whole.settings);
  // only the phase: a recording's ticking counters must not reread the registry
  const capture = useWindow(bridge, (s) => s.whole.capture?.phase);
  // @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-availability
  useEffect(() => void loadAgents(bridge), [bridge, ids, accounts, settings, capture]);
  // @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-availability
  useEffect(() => Object.values(agents).forEach(applyAgent), [agents]);
  // Budget per call shows Settings' cap: the window holds it only after settings_get, which this page asks for once
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current || settings) return;
    asked.current = true;
    void loadSettings(bridge);
  }, [bridge, settings]);
}

// @cpt-component:cpt-noter-component-screen-agents:p1
export function AgentsPage({ agentId = null }: { agentId?: string | null } = {}) {
  const bridge = useBridge();
  const s = useAgents();
  const announce = useAnnounce(bridge);
  const say = useCallback((text: string) => void announce({ kind: "confirmation", text, key: String(Date.now()) }), [announce]);
  const cap = useWindow(bridge, (w) => w.whole.settings?.copilot.default_cap_usd ?? null);
  const [slow, setSlow] = useState(false);
  const [pushed, setPushed] = useState(false);
  const [notices, setNotices] = useState<AgentView[]>([]);
  useRefresh(bridge);
  useEffect(() => cancelShareSave, []);
  useEffect(() => {
    if (s.status !== "LOADING" || s.view) return setSlow(false);
    const timer = setTimeout(() => setSlow(true), SLOW_MS);
    return () => clearTimeout(timer);
  }, [s.status, s.view]);
  // @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-auto-notice
  useEffect(() => { const f = announceSwitchedOff(bridge, s.view?.agents ?? []); if (f.length) setNotices((n) => [...n, ...f]); }, [s.view, bridge]); // pure updater: StrictMode runs it twice
  // @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-auto-notice
  const linked = useRef<string | null>(null); // a link applies once; later refreshes must not pull the selection back
  useEffect(() => { if (s.view && linked.current !== agentId) openAgent((linked.current = agentId)); }, [agentId, s.view]);
  const onFocused = useCallback(() => setAgents({ focusName: null }), []);

  if (!s.view) {
    if (s.status === "ERROR") return <InlineBanner banner={{ id: "ag-read", severity: "error", text: t("agents.read_error"), actions: [{ label: t("action.try_again"), onAction: () => void loadAgents(bridge) }] }} />;
    // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-loaded
    return <div className="ag-split" data-component="cpt-noter-component-screen-agents" data-state="loading" aria-busy="true"><div className="ag-list">{slow && [1, 2, 3, 4, 5].map((i) => <div key={i} className="e-skel" />)}</div><div /></div>;
    // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-loaded
  }
  const view = s.view;
  const order = [...view.agents].sort((a, b) => a.order - b.order).map((a) => a.id);
  const { built, added } = groups(view.agents, s.filter);
  const visible = [...built, ...added];
  const sel = view.agents.find((a) => a.id === s.selected) ?? null;
  const pick = (id: string) => (select(id), setPushed(true));
  const focusRow = (id: string) => globalThis.document?.getElementById(rowId(id))?.focus();
  const move = async (a: AgentView, delta: -1 | 1) => {
    const next = moved(order, a.id, delta);
    // @cpt-begin:cpt-noter-flow-ui-agents-order-remove:p1:inst-return-order
    if (next && (await reorder(bridge, next, a.id, say))) focusRow(a.id);
    // @cpt-end:cpt-noter-flow-ui-agents-order-remove:p1:inst-return-order
  };
  const openSettings = () => void bridge.core.windowNavigate({ target: { type: "settings", pane: "models_and_runtimes" } });
  // ↑/↓ select, Space switches, ⌥⌘↑/↓ reorder
  const onKey = (a: AgentView) => (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return; // keys on the row's own switch or links stay theirs
    const up = e.key === "ArrowUp";
    if (!up && e.key !== "ArrowDown" && e.key !== " ") return;
    e.preventDefault();
    if (e.key === " ") return void setEnabled(bridge, a, !(a.enabled && a.status.type !== "disabled"));
    if (e.altKey && e.metaKey) return void move(a, up ? -1 : 1);
    const i = visible.findIndex((x) => x.id === a.id);
    const next = visible[i + (up ? -1 : 1)];
    if (next) (select(next.id), focusRow(next.id));
  };
  const row = (a: AgentView) => (
    <AgentRow
      key={a.id}
      agent={a}
      runtimes={view.runtimes}
      selected={a.id === s.selected}
      tabbable={a.id === (sel && visible.some((x) => x.id === sel.id) ? sel.id : visible[0]?.id)}
      typeLabel={callTypeLabel}
      onSelect={() => pick(a.id)}
      onToggle={(on) => void setEnabled(bridge, a, on)}
      onFix={(r) => void applyFix(bridge, a, r)}
      onOpenSettings={openSettings}
      onTurnOn={(type) => void turnOn(bridge, a, type)}
      onKey={onKey(a)}
      onDrop={(id) => {
        const next = dropped(order, id, a.id);
        if (next) void reorder(bridge, next, id, say);
      }}
    />
  );
  return (
    <div className="ag-page">
      {/* @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-return-notice */}
      <OffNotices notices={notices} onUndo={(a) => void undoSwitchOff(bridge, a)} onClose={(a) => setNotices((n) => n.filter((x) => x !== a))} />
      {/* @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-return-notice */}
      {s.notice && <InlineBanner banner={{ id: "ag-notice", severity: "error", text: s.notice }} onDismiss={() => setAgents({ notice: null })} />}
      {s.status === "ERROR" && <InlineBanner banner={{ id: "ag-read", severity: "error", text: t("agents.read_error"), actions: [{ label: t("action.try_again"), onAction: () => void loadAgents(bridge) }] }} />}
      <div className={`ag-split${pushed ? " is-pushed" : ""}`} data-component="cpt-noter-component-screen-agents" data-state={sel ? s.pane : "council"}>
        <div className="ag-list" data-region="AG-R2" aria-label={t("agents.list")} role="region">
          <button type="button" className={`ag-council${s.selected === COUNCIL ? " is-sel" : ""}`} aria-pressed={s.selected === COUNCIL} onClick={() => pick(COUNCIL)} onKeyDown={(e) => {
            // ↓ from Council enters the list
            if (e.key !== "ArrowDown" || !visible[0]) return;
            e.preventDefault();
            select(visible[0].id);
            focusRow(visible[0].id);
          }}>
            <Icon name="gear" size={15} />
            <span>{t("agents.council")}</span>
            <span className="np-dim">{t("agents.council_hint")}</span>
          </button>
          {s.filter && (
            <div className="ag-filter">
              {t("agents.filter", { type: callTypeLabel(s.filter) })}
              <PushButton label={t("agents.show_all")} size="small" variant="quiet" onAction={() => toggleFilter(null)} />
            </div>
          )}
          <div className="ag-group">
            <div className="ag-group__h">{t("agents.built_in")}</div>
            <div className="ag-group__cap">{t("agents.order_caption")}</div>
            <div role="listbox" aria-label={t("agents.built_in_list")}>{built.map(row)}</div>
          </div>
          {added.length > 0 && (
            <div className="ag-group">
              <div className="ag-group__h">{t("agents.added")}</div>
              <div role="listbox" aria-label={t("agents.added_list")}>{added.map(row)}</div>
            </div>
          )}
          {/* @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-turn-on-feedback */}
          {s.turnedOn && <InlineStatus key={`${s.turnedOn.id}/${s.turnedOn.type}`} text={t("agents.turned_on", { type: callTypeLabel(s.turnedOn.type) })} ms={2500} onExpire={() => setAgents({ turnedOn: null })} />}
          {/* @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-turn-on-feedback */}
          {/* @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-rule */}
          <div className="ag-foot">{t("agents.footnote")}</div>
          {/* @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-rule */}
        </div>
        <div className="ag-pane" data-region="AG-R3">
          <PushButton cls="ag-back" label={t("agents.back")} size="small" variant="quiet" icon="back" onAction={() => setPushed(false)} />
          {sel ? (
            <div className="ag-editor">
              <header className="ag-editor__head">
                <h2 className="t-title3" title={sel.name}>{sel.name}</h2>
                <Badge kind="kind" text={t(sel.builtin ? "agents.built_in" : "agents.added")} />
                <span className="ag-spacer" />
                <SegmentedControl label={t("agents.editor_view")} items={[{ value: "settings", label: t("agents.view.settings") }, { value: "skill", label: t("agents.view.skill") }]} value={s.pane} onAction={(v) => setAgents({ pane: v as "settings" | "skill" })} />
                <PushButton label={t("agents.move_up")} size="small" disabled={order[0] === sel.id} onAction={() => void move(sel, -1)} />
                <PushButton label={t("agents.move_down")} size="small" disabled={order.at(-1) === sel.id} onAction={() => void move(sel, 1)} />
                <PushButton label={t("agents.remove")} variant="secondary" disabled={sel.builtin} help={sel.builtin ? t("agents.remove_builtin") : undefined} onAction={() => void removeAgent(bridge, sel)} />
              </header>
              {/* @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-applied */}
              {view.live_call && <InlineBanner banner={{ id: "ag-live", severity: "info", text: t("agents.live"), dismissible: false }} />}
              {/* @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-applied */}
              {s.pane === "settings" ? (
                <AgentEditor
                  agent={sel}
                  view={view}
                  types={s.types}
                  draft={s.drafts[sel.id] ?? {}}
                  error={s.errors[sel.id] ?? null}
                  focusName={s.focusName === sel.id}
                  onFocused={onFocused}
                  onEdit={(patch, commit) => void (patch.budget_share != null ? editShare(bridge, sel.id, patch.budget_share, say) : edit(bridge, sel.id, patch, commit, say))}
                  onRunsOn={(type, on) => void setRunsOn(bridge, sel, type, on)}
                />
              ) : (
                <SkillView key={sel.id} bridge={bridge} agent={sel} />
              )}
            </div>
          ) : (
            <CouncilPane view={view} types={s.types} capUsd={cap} onMode={(type, live, post) => void setMode(bridge, type, live, post)} onFilter={toggleFilter} />
          )}
        </div>
      </div>
    </div>
  );
}

/** AG-R0's one-time notices of the agents the core switched off; Undo goes through the core's change (`undoSwitchOff`). */
export function OffNotices({ notices, onUndo, onClose }: { notices: AgentView[]; onUndo: (a: AgentView) => void; onClose: (a: AgentView) => void }) {
  return <>{notices.map((a) => a.status.type === "switched_off" && <OffNotice key={`${a.id}/${a.status.call_type}`} agent={a} type={a.status.call_type} after={a.status.after_calls} pct={a.status.dismissed_pct} onUndo={() => onUndo(a)} onClose={() => onClose(a)} />)}</>;
}

/** One notice. */
export function OffNotice({ agent, type, after, pct, onUndo, onClose }: { agent: AgentView; type: string; after: number; pct: number; onUndo: () => void; onClose: () => void }) {
  const title = t("agents.switched_off_notice", { name: agent.name, type: callTypeLabel(type) });
  const text = t("agents.switched_off_context", { pct, count: after, type: callTypeLabel(type) });
  return <InlineBanner banner={{ id: elementId("ag-off", agent.id), severity: "info", title, text, actions: [{ label: t("agents.undo"), onAction: () => (onClose(), onUndo()) }] }} onDismiss={onClose} />;
}
