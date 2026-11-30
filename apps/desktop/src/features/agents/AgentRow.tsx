// AG-R2 agent row (prototype C.agentListRow): grip, switch, badge, hit rate, runtime line and the core's warning.
import type { DragEvent, KeyboardEvent } from "react";

import type { AgentView, RuntimeAvailability } from "../../core/bindings";
import { elementId } from "../../app/element-id";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { Link } from "../../ui/primitives/link";
import { Toggle } from "../../ui/primitives/toggle";
import { fixLabel, hitText, reasonText, rowState, subtitle } from "./model";

export interface AgentRowProps {
  agent: AgentView;
  runtimes: RuntimeAvailability[];
  selected: boolean;
  /** The row that takes Tab into the list: the selected one, else the first. */
  tabbable: boolean;
  /** The type's display name (1:1) for a switched-off warning. */
  typeLabel: (id: string) => string;
  onSelect: () => void;
  onToggle: (on: boolean) => void;
  onFix: (runtime: AgentView["runtime"]) => void;
  onOpenSettings: () => void;
  onTurnOn: (type: string) => void;
  onKey: (e: KeyboardEvent<HTMLDivElement>) => void;
  onDrop: (draggedId: string) => void;
}

export const rowId = (id: string) => elementId("ag-row", id);

// @cpt-component:cpt-noter-component-ui-agent-list-row:p1
export function AgentRow({ agent: a, runtimes, selected, tabbable, typeLabel, onSelect, onToggle, onFix, onOpenSettings, onTurnOn, onKey, onDrop }: AgentRowProps) {
  const st = rowState(a);
  const on = a.enabled && a.status.type !== "disabled";
  const hit = hitText(a);
  const sub = subtitle(a, runtimes);
  const status = a.status;
  const warning = status.type === "paused" ? reasonText(a.runtime, status.reason) : status.type === "switched_off" ? t("agents.switched_off", { type: typeLabel(status.call_type) }) : null;
  const label = [t("agents.row_label", { name: a.name, state: t(on ? "agents.state.on" : "agents.state.off"), hit, runtime: sub }), warning].filter(Boolean).join(", ");
  const variant = a.builtin ? "built-in" : a.stats.cards_7d ? "added" : "new";
  return (
    <div
      id={rowId(a.id)}
      role="option"
      aria-selected={selected}
      aria-label={label}
      tabIndex={tabbable ? 0 : -1}
      className={`e-agrow${selected ? " is-sel" : ""}${on ? "" : " is-off"}`}
      data-component="cpt-noter-component-ui-agent-list-row"
      data-variant={variant}
      data-state={`${selected ? "selected " : ""}${st}`}
      draggable
      onDragStart={(e: DragEvent) => e.dataTransfer.setData("text/plain", a.id)}
      onDragOver={(e: DragEvent) => e.preventDefault()}
      onDrop={(e: DragEvent) => (e.preventDefault(), onDrop(e.dataTransfer.getData("text/plain")))}
      onClick={onSelect}
      onKeyDown={onKey}
    >
      <span className="e-agrow__grip" title={t("agents.drag")} aria-hidden="true">
        <Icon name="grip" size={13} />
      </span>
      <span onClick={(e) => e.stopPropagation()}>
        <Toggle on={on} size="small" ariaLabel={t(on ? "agents.turn_off_agent" : "agents.turn_on_agent", { name: a.name })} onAction={onToggle} />
      </span>
      <div className="e-agrow__main">
        <div className="e-agrow__top">
          <span className="np-agent" title={a.name}>{a.name}</span>
          <span className="e-agrow__hit">{hit}</span>
        </div>
        <div className="e-agrow__sub">{sub}</div>
        {warning && (
          <div className="e-agrow__warn" onClick={(e) => e.stopPropagation()}>
            <Icon name="warning" size={12} />
            <span>{warning}</span>
            {/* @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-open-accounts */}
            {status.type === "paused" && (status.fix ? <Link label={fixLabel(status.fix)} onAction={() => onFix(status.fix!)} /> : <Link label={t("agents.open_settings")} onAction={onOpenSettings} />)}
            {/* @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-open-accounts */}
            {/* @cpt-begin:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-warning */}
            {status.type === "switched_off" && <Link label={t("agents.turn_on")} onAction={() => onTurnOn(status.call_type)} />}
            {/* @cpt-end:cpt-noter-algo-ui-agents-auto-off-notice:p1:inst-warning */}
          </div>
        )}
      </div>
    </div>
  );
}
