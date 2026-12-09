// Performance (⌘8): PF-R2 tiles and PF-R3 bottlenecks over the core's overview. Stage timeline, quality, cost and the brief follow in F-1b..F-4.
import { useEffect } from "react";

import { useBridge } from "../../app/bridge/context";
import type { BudgetLevelState } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { clearStage, loadOverview, performanceState, usePerformance } from "./actions";
import { scopeStatus, tileStatus, visibleBottlenecks } from "./model";

const STATE: Record<BudgetLevelState, MsgKey> = { ok: "perf.state.ok", near: "perf.state.near", over: "perf.state.over", not_enough_data: "perf.state.not_enough_data" };

// @cpt-dod:cpt-noter-dod-ui-performance-overview:p6
// @cpt-component:cpt-noter-component-screen-performance:p6
export function PerformancePage() {
  const bridge = useBridge();
  const s = usePerformance();
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  useEffect(() => void (performanceState().overview === null && loadOverview(bridge)), [bridge]);
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  const status = scopeStatus(s.overview, s.read, s.stage);
  const view = s.overview;

  if (status === "READ_ERROR")
    return <InlineBanner banner={{ id: "pf-read", severity: "error", text: t("perf.read_error"), actions: [{ label: t("action.try_again"), onAction: () => void loadOverview(bridge) }] }} />;
  if (!view || status === "LOADING") return <div data-component="cpt-noter-component-screen-performance" data-state="loading" aria-busy="true" />;
  if (status === "EMPTY")
    return (
      <div data-component="cpt-noter-component-screen-performance" data-state="empty">
        <h2>{t("perf.empty_title")}</h2>
        <p>{t("perf.empty_body")}</p>
      </div>
    );
  const rows = visibleBottlenecks(view.bottlenecks, s.stage);
  return (
    <div data-component="cpt-noter-component-screen-performance" data-state={status.toLowerCase()}>
      <h2>{t("perf.targets")}</h2>
      <ul aria-label={t("perf.targets")}>
        {view.tiles.map((tile) => {
          const { word, value } = tileStatus(tile);
          return (
            <li key={tile.metric} data-component="cpt-noter-component-ui-metric-tile" data-state={word}>
              <span>{tile.label}</span> <strong>{value === null ? "–" : t("perf.value", { value, unit: tile.unit })}</strong> <span>{t(STATE[word])}</span> {tile.target !== null && <span>{t("perf.target", { target: tile.target, unit: tile.unit })}</span>}
              {tile.blocker && <span>{t("perf.blocker")}</span>}
            </li>
          );
        })}
      </ul>
      <h2>{t("perf.bottlenecks")}</h2>
      {s.stage && <PushButton label={t("perf.show_all")} onAction={clearStage} />}
      {rows.length === 0 ? (
        <p>{t("perf.no_bottleneck")}</p>
      ) : (
        <ul>
          {rows.map((b) => (
            <li key={`${b.stage}:${b.component}:${b.agent?.id ?? ""}`} data-component="cpt-noter-component-ui-bottleneck-row">{t("perf.bottleneck_line", { component: b.component, stage: b.stage, over: b.over, near: b.near })}</li>
          ))}
        </ul>
      )}
    </div>
  );
}
