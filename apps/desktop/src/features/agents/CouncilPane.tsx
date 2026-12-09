// AG-R3 Council pane (prototype councilPane + C.councilModeTable): live and post-call modes per call type, the
// membership summary that filters the list, and the per-call cap.
import type { AgentsView, CallTypeInfo, CouncilMode } from "../../core/bindings";
import { t } from "../../i18n/format";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Badge } from "../../ui/primitives/badge";
import { Link } from "../../ui/primitives/link";
import { PopupButton } from "../../ui/primitives/popup-button";
import { Table, Th } from "../../ui/primitives/table";
import { TextField } from "../../ui/primitives/text-field";
import { councilRows, money, summary } from "./model";

export interface CouncilPaneProps {
  view: AgentsView;
  types: CallTypeInfo[];
  /** The per-call cap from Settings (`copilot.default_cap_usd`), shown as the field's starting value. */
  capUsd: number | null;
  onMode: (type: string, live: CouncilMode, post: CouncilMode) => void;
  onFilter: (type: string) => void;
}

// @cpt-dod:cpt-noter-dod-ui-agents-council:p1
// @cpt-component:cpt-noter-component-ui-council-mode-table:p1
export function CouncilPane({ view, types, capUsd, onMode, onFilter }: CouncilPaneProps) {
  const rows = councilRows(view, types);
  const live = [{ value: "fused", label: t("agents.mode.fused") }, { value: "parallel", label: t("agents.mode.parallel_opt_in") }];
  const after = [{ value: "fused", label: t("agents.mode.fused") }, { value: "parallel", label: t("agents.mode.parallel") }];
  return (
    <div className="ag-editor">
      <header className="ag-editor__head">
        <h2 className="t-title3">{t("agents.council")}</h2>
        <span className="np-dim">{t("agents.council_sub")}</span>
      </header>
      {/* @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-live */}
      {view.live_call && <InlineBanner banner={{ id: "ag-live", severity: "info", text: t("agents.live"), dismissible: false }} />}
      {/* @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-live */}
      <div className="e-council" data-component="cpt-noter-component-ui-council-mode-table" data-variant="wide" data-state={rows.some((r) => r.live === "parallel") ? "parallel-live-chosen" : "default"}>
        <Table label={t("agents.council_table")}>
          <thead>
            <tr>
              <Th label={t("agents.col.type")} />
              <Th label={t("agents.col.live")} />
              <Th label={t("agents.col.after")} />
              <Th label={t("agents.col.agents")} />
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.call_type}>
                <th scope="row">{r.label}</th>
                <td>
                  <span className="e-council__cell">
                    <PopupButton label={t("agents.live_for", { type: r.label })} options={live} value={r.live} onAction={(v) => onMode(r.call_type, v as CouncilMode, r.post_call)} />
                    {r.live === "parallel" && <Badge text={t("agents.opt_in")} tone="info" />}
                  </span>
                </td>
                <td>
                  <PopupButton label={t("agents.after_for", { type: r.label })} options={after} value={r.post_call} onAction={(v) => onMode(r.call_type, r.live, v as CouncilMode)} />
                </td>
                <td>
                  <Link label={summary(r.call_type, view.agents)} onAction={() => onFilter(r.call_type)} />
                </td>
              </tr>
            ))}
          </tbody>
        </Table>
      </div>
      <div className="e-form">
        <div className="e-form__row">
          <div className="e-form__label">{t("agents.budget_call")}</div>
          <div className="e-form__ctl">
            {/* @cpt-begin:cpt-noter-flow-ui-agents-council:p1:inst-budget */}
            {/* the field is uncontrolled, so the key gives a cap that arrives after the first draw a fresh field */}
            {/* shortcut: read-only — main may not call settings_update (spec §7); the cap becomes editable in Settings in the follow-up */}
            <TextField key={capUsd ?? "unset"} cls="ag-money" value={capUsd == null ? t("agents.cap_unset") : money(capUsd)} ariaLabel={t("agents.budget_call")} readonly />
            {/* @cpt-end:cpt-noter-flow-ui-agents-council:p1:inst-budget */}
            <div className="e-form__note">{t("agents.budget_call_note")}</div>
          </div>
        </div>
      </div>
      <p className="ag-note">{t("agents.slow_note")}</p>
    </div>
  );
}
