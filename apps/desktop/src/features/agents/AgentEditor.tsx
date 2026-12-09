// AG-R3 Settings view (prototype C.agentEditor): the agent's fields over its draft, saved through the core.
import { useEffect, useId, type ReactNode } from "react";

import type { AgentView, AgentsView, CallTypeInfo, Effort } from "../../core/bindings";
import { elementId } from "../../app/element-id";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { Icon } from "../../ui/icons";
import { Checkbox } from "../../ui/primitives/checkbox";
import { Link } from "../../ui/primitives/link";
import { PushButton } from "../../ui/primitives/push-button";
import { PopupButton } from "../../ui/primitives/popup-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import { Slider } from "../../ui/primitives/slider";
import { TextField } from "../../ui/primitives/text-field";
import type { Draft, FieldError } from "./model";
import { fixLabel, isAccount, reasonText, runtimeOptions } from "./model";

const EFFORTS: [Effort, MsgKey][] = [["low", "agents.effort.low"], ["medium", "agents.effort.medium"], ["high", "agents.effort.high"], ["max", "agents.effort.max"]];

export interface AgentEditorProps {
  agent: AgentView;
  view: AgentsView;
  types: CallTypeInfo[];
  draft: Draft;
  error: FieldError | null;
  focusName: boolean;
  onFocused: () => void;
  /** A field changed; `commit` false while Name is being typed. */
  onEdit: (patch: Draft, commit?: boolean) => void;
  onRunsOn: (type: string, on: boolean) => void;
  /** Open Settings › Models & Runtimes, where keys and accounts are connected. */
  onOpenSettings: () => void;
  /** The core's one-click switch for a paused runtime. */
  onFix: (runtime: AgentView["runtime"]) => void;
}

const Row = ({ label, children }: { label: string; children: ReactNode }) => (
  <div className="e-form__row">
    <div className="e-form__label">{label}</div>
    <div className="e-form__ctl">{children}</div>
  </div>
);

export const nameId = (id: string) => elementId("ag-name", id);

// @cpt-component:cpt-noter-component-ui-agent-editor:p1
export function AgentEditor({ agent: a, view, types, draft, error, focusName, onFocused, onEdit, onRunsOn, onOpenSettings, onFix }: AgentEditorProps) {
  const errId = useId();
  const f = { ...a, ...Object.fromEntries(Object.entries(draft).filter(([, v]) => v != null)) } as AgentView;
  const rt = view.runtimes.find((r) => r.runtime === f.runtime);
  const err = (field: FieldError["field"]) => (error?.field === field ? error.text : null);
  // @cpt-begin:cpt-noter-flow-ui-agents-add-edit:p1:inst-select-new
  useEffect(() => {
    if (!focusName) return;
    globalThis.document?.getElementById(nameId(a.id))?.focus();
    onFocused();
  }, [focusName, a.id, onFocused]);
  // @cpt-end:cpt-noter-flow-ui-agents-add-edit:p1:inst-select-new
  const tools = [...new Set(view.agents.flatMap((x) => x.tools))];
  const toolLabel = (id: string) => (id === "mcp__noter__search_calls" ? t("agents.tool.mcp__noter__search_calls") : id);
  const paused = a.status.type === "paused" ? reasonText(a.runtime, a.status.reason) : null;
  const fix = a.status.type === "paused" ? a.status.fix : null;
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-invalid
  const invalid = error != null && error.field !== "form"; // a failed field or the share total; a conflict or write error is a form error
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-invalid
  const state = invalid ? "validation-error" : paused ? "runtime-unavailable" : view.live_call ? "live-call" : "default";
  const show = (text: string | null, id?: string) =>
    text && (
      <div className="e-form__err" id={id} role="status">
        <Icon name="error" size={12} />
        {text}
      </div>
    );
  return (
    <div className="e-form" data-component="cpt-noter-component-ui-agent-editor" data-variant={a.builtin ? "built-in-agent" : "added-agent"} data-state={state}>
      <Row label={t("agents.field.name")}>
        <span onBlur={() => draft.name != null && onEdit({}, true)}>
          <TextField id={nameId(a.id)} value={f.name} ariaLabel={t("agents.field.name")} invalid={!!err("name")} message={err("name") ?? undefined} onChange={(name) => onEdit({ name }, false)} onEnter={() => onEdit({}, true)} />
        </span>
      </Row>
      <Row label={t("agents.field.skill")}>
        <span className="np-mono e-form__path">{a.skill_path}</span>
      </Row>
      <Row label={t("agents.field.runtime")}>
        {/* @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-select-runtime */}
        <div className="e-form__inline">
          <PopupButton label={t("agents.field.runtime")} options={runtimeOptions(view.runtimes)} value={f.runtime} onAction={(v) => {
            const runtime = v as AgentView["runtime"];
            onEdit({ runtime, model: view.runtimes.find((r) => r.runtime === runtime)?.models[0]?.id ?? f.model });
          }} />
          {/* @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-models */}
          {rt?.models.length ? <PopupButton label={t("agents.field.model")} options={rt.models.map((m) => ({ value: m.id, label: m.label }))} value={f.model} onAction={(model) => onEdit({ model })} /> : null}
          {/* @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-models */}
        </div>
        {/* @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-select-runtime */}
        {paused && (
          <div className="e-form__warn">
            <Icon name="warning" size={12} />
            {paused}
            {/* @cpt-begin:cpt-noter-flow-ui-agents-runtime:p1:inst-open-accounts */}
            {fix ? <Link label={fixLabel(fix)} onAction={() => onFix(fix)} /> : <Link label={t("agents.open_settings")} onAction={onOpenSettings} />}
            {/* @cpt-end:cpt-noter-flow-ui-agents-runtime:p1:inst-open-accounts */}
          </div>
        )}
        {isAccount(f.runtime) && <div className="e-form__note">{t("agents.account_note")}</div>}
        {show(err("runtime") ?? err("model"))}
      </Row>
      <Row label={t("agents.field.effort")}>
        <SegmentedControl variant="option" label={t("agents.field.effort")} items={EFFORTS.map(([value, key]) => ({ value, label: t(key) }))} value={f.effort} onAction={(v) => onEdit({ effort: v as Effort })} />
      </Row>
      <Row label={t("agents.field.budget")}>
        <Slider id={elementId("ag-budget", a.id)} value={f.budget_share} min={0} max={100} unit="%" label={t("agents.field.budget")} valueText={t("progress.percent", { value: f.budget_share })} state={err("budget_share") ? "invalid" : undefined} describedBy={err("budget_share") ? errId : undefined} onAction={(budget_share) => onEdit({ budget_share })} />
        {show(err("budget_share"), errId)}
        {isAccount(f.runtime) && <div className="e-form__note">{t("agents.account_note")}</div>}
      </Row>
      {tools.length > 0 && (
        <Row label={t("agents.field.tools")}>
          <div className="e-form__checks">
            {tools.map((id) => (
              <Checkbox key={id} label={toolLabel(id)} checked={f.tools.includes(id)} onAction={(on) => onEdit({ tools: on ? [...f.tools, id] : f.tools.filter((x) => x !== id) })} />
            ))}
          </div>
          <div className="e-form__note">{t("agents.tools_note")}</div>
        </Row>
      )}
      <Row label={t("agents.field.runs_on")}>
        <div className="e-form__checks">
          {types.map((ct) => (
            <Checkbox key={ct.id} label={ct.label} checked={f.call_types.includes(ct.id)} onAction={(on) => onRunsOn(ct.id, on)} />
          ))}
        </div>
      </Row>
      {err("form") && (
        <div className="e-form__row">
          {show(err("form"))}
          {/* @cpt-begin:cpt-noter-algo-ui-agents-save-fields:p1:inst-conflict */}
          <PushButton label={t("agents.save_again")} size="small" onAction={() => onEdit({}, true)} />
          {/* @cpt-end:cpt-noter-algo-ui-agents-save-fields:p1:inst-conflict */}
        </div>
      )}
    </div>
  );
}
