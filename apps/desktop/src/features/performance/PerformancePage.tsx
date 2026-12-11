// Performance (⌘8): PF-R2 tiles and PF-R3 bottlenecks over the core's overview. Stage timeline, quality, cost and the brief follow in F-1b..F-4.
import { useEffect } from "react";
import { useSheet } from "../../ui/dialogs/host";
import { exportBrief } from "./brief-actions";

import { useBridge } from "../../app/bridge/context";
import type { BottleneckCause, BudgetLevelState, TrendWord } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { locale, t } from "../../i18n/format";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Link } from "../../ui/primitives/link";
import { PushButton } from "../../ui/primitives/push-button";
import { navigate } from "../shell/navigate";
import { callRoute } from "./call-model";
import { clearStage, loadOverview, performanceState, pickMetric, pickStage, usePerformance } from "./actions";
import "./performance.css";
import { StageTimeline } from "./StageTimeline";
import { displayNumber, rateText, stageLabelKey, scopeStatus, tileStatus, visibleBottlenecks } from "./model";

const STATE: Record<BudgetLevelState, MsgKey> = { ok: "perf.state.ok", near: "perf.state.near", over: "perf.state.over", not_enough_data: "perf.state.not_enough_data" };

const TREND: Record<TrendWord, MsgKey> = { better: "perf.trend.better", steady: "perf.trend.steady", worse: "perf.trend.worse" };
const CAUSE: Record<BottleneckCause, MsgKey> = {
  slow_signals: "perf.cause.slow_signals", slow_retrieval: "perf.cause.slow_retrieval", slow_first_token: "perf.cause.slow_first_token", slow_full_card: "perf.cause.slow_full_card",
  slow_merge: "perf.cause.slow_merge", slow_confirmed_text: "perf.cause.slow_confirmed_text", other: "perf.cause.other",
};
const QUALITY: Record<string, MsgKey> = {
  corrections: "perf.quality.corrections", reopened: "perf.quality.reopened", proposals_accepted: "perf.quality.proposals_accepted",
  citations_accepted: "perf.quality.citations_accepted", prompt_use: "perf.quality.prompt_use",
};

// @cpt-component:cpt-noter-component-screen-performance:p6
// @cpt-dod:cpt-noter-dod-ui-performance-overview:p6
export function PerformancePage() {
  const bridge = useBridge();
  const sheets = useSheet();
  const s = usePerformance();
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  useEffect(() => void (performanceState().overview === null && loadOverview(bridge)), [bridge]);
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  const status = scopeStatus(s.overview, s.read, s.stage, s.metric);
  const view = s.overview;

  // @cpt-begin:cpt-noter-state-ui-performance-scope:p6:inst-retry
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-loading-error
  if (status === "READ_ERROR")
    return <InlineBanner banner={{ id: "pf-read", severity: "error", text: t("perf.read_error"), actions: [{ label: t("action.try_again"), onAction: () => void loadOverview(bridge) }] }} />;
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-loading-error
  // @cpt-end:cpt-noter-state-ui-performance-scope:p6:inst-retry
  if (!view || status === "LOADING") return <div data-component="cpt-noter-component-screen-performance" data-state="loading" aria-busy="true" />;
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-if-empty
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-empty
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-return-empty
  if (status === "EMPTY")
    // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-return
    return (
      <div data-component="cpt-noter-component-screen-performance" data-state="empty">
        <EmptyState variant="large" heading icon="gauge" title={t("perf.empty_title")} body={t("perf.empty_body")} />
      </div>
    );
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-return-empty
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-empty
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-if-empty
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-render
  const rows = visibleBottlenecks(view.bottlenecks, s.stage, s.metric);
  const money = view.cost_usd != null ? new Intl.NumberFormat(locale(), { style: "currency", currency: "USD" }).format(view.cost_usd) : null;
  const machine = view.machine;
  return (
    <div className="pf-wrap" data-component="cpt-noter-component-screen-performance" data-state={status.toLowerCase()}>
      <section className="pf-sec" data-region="PF-R2" aria-label={t("perf.targets")}>
        <h2 className="np-section-h">{t("perf.targets")}</h2>
        <ul className="pf-tiles" aria-label={t("perf.targets")}>
          {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-tiles */}
          {view.tiles.map((tile) => {
            // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-each-tile
            const { word, value, p50, trend, needed } = tileStatus(tile, s.period);
            // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-each-tile
            return (
              <li key={tile.metric} className={`e-tile e-tile--${word}`} data-component="cpt-noter-component-ui-metric-tile" data-state={word} data-selected={s.metric === tile.metric || undefined} onClick={() => pickMetric(tile.metric)}>
                {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-tile */}
                {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-status */}
                <span className="e-tile__status">{t(STATE[word])}</span>{" "}
                {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-status */}
                <button type="button" className="e-tile__name" aria-pressed={s.metric === tile.metric} aria-label={t("perf.filter_metric", { metric: tile.label })}>{tile.label}</button>{" "}
                <strong className="e-tile__value">{value === null ? "–" : t("perf.value", { value: displayNumber(value, tile.unit), unit: tile.unit })}</strong>{" "}
                {tile.target !== null && <span className="e-tile__target">{t(tile.higher_is_better ? "perf.target_atleast" : "perf.target", { target: displayNumber(tile.target, tile.unit), unit: tile.unit })}</span>}{" "}
                {p50 !== null && <span className="e-tile__target">{t("perf.median", { value: displayNumber(p50, tile.unit), unit: tile.unit })}</span>}{" "}
                {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-trend */}
                {trend && <span className="e-tile__trend">{t(TREND[trend])}</span>}{" "}
                {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-trend */}
                {needed > 0 && <span className="e-tile__need">{t("perf.calls_needed", { count: needed })}</span>}{" "}
                {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-blocker */}
                {tile.blocker && <span className="e-tile__blocker">{t("perf.blocker")}</span>}
                {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-blocker */}
                {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-tile */}
              </li>
            );
          })}
          {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-tiles */}
        </ul>
      </section>
      <div className="pf-mid">
        {view.stages && view.stages.length > 0 && (
          <section className="pf-sec pf-card" data-region="PF-R3" aria-label={t("perf.stages")}>
            <h2 className="np-section-h">{t("perf.stages")}</h2>
            {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-stages */}
            <StageTimeline stages={view.stages} selected={s.stage} onPick={pickStage} />
            {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-stages */}
          </section>
        )}
        <section className="pf-sec pf-card" data-region="PF-R4" aria-label={t("perf.bottlenecks")}>
          <h2 className="np-section-h">{t("perf.bottlenecks")}</h2>
          {s.metric && (
            <p className="pf-line">
              {t("perf.filtered_to", { stage: view.tiles.find((x) => x.metric === s.metric)?.label ?? s.metric })} <PushButton label={t("perf.clear")} size="small" variant="quiet" onAction={clearStage} />
          </p>
        )}
          {s.stage && <PushButton label={t("perf.show_all")} size="small" onAction={clearStage} />}
          {rows.length === 0 ? (
            <p className="pf-line">
              {/* @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-empty */}
              {t("perf.no_bottleneck")}
              {/* @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-empty */}
            </p>
          ) : (
            <ul className="e-list">
              {rows.map((b) => (
                <li key={`${b.stage}:${b.component}:${b.agent?.id ?? ""}`} className={`e-bn e-bn--${b.over > 0 ? "over" : "near"}`} data-component="cpt-noter-component-ui-bottleneck-row">
                  {/* @cpt-begin:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-rows */}
                  <div className="e-bn__main">
                    <div className="e-bn__title">
                      <span className="e-bn__word">{t(b.over > 0 ? "perf.state.over" : "perf.state.near")}</span> <span>{b.cause ? t(CAUSE[b.cause]) : b.component}</span>
                    </div>
                    {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-stage */}
                    <button type="button" className="e-bn__meta" aria-pressed={s.stage === b.stage} onClick={() => pickStage(b.stage)}>{t("perf.bottleneck_line", { component: b.component, stage: stageLabelKey(b.stage) ? t(stageLabelKey(b.stage)!) : b.stage, over: b.over, near: b.near })}</button>
                    {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-stage */}
                    {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-example */}
                    <div className="e-bn__ex">
                      {b.example_calls.map((c) => (
                        <Link key={c.id} label={c.title} onAction={() => navigate(callRoute(c.id))} />
                      ))}
                    </div>
                    {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-example */}
                  </div>
                  {/* @cpt-end:cpt-noter-algo-ui-performance-filter-bottlenecks:p6:inst-rows */}
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
      <div className="pf-bottom" data-region="PF-R5">
        {view.quality && view.quality.length > 0 && (
          <section className="pf-card" aria-label={t("perf.quality")}>
            <h2 className="np-section-h">{t("perf.quality")}</h2>
            <ul className="pf-kv">
              {view.quality.map((q) => {
                const pct = rateText(q.rate);
                return <li key={q.metric}>{t("perf.rate_line", { metric: QUALITY[q.metric] ? t(QUALITY[q.metric]) : q.metric, rate: pct === null ? t("perf.no_ms") : t("perf.rate", { value: pct }), calls: q.calls })}</li>;
              })}
            </ul>
          </section>
        )}
        {(money !== null || machine) && (
          <section className="pf-card" aria-label={t("perf.cost_title")}>
            <h2 className="np-section-h">{t("perf.cost_title")}</h2>
            {money !== null && <p>{t("perf.cost", { value: money })}</p>}
            {machine && <p className="pf-line">{t("perf.machine", { chip: machine.chip, memory: machine.memory_gb, os: machine.os_version })}</p>}
          </section>
        )}
        <section className="pf-card pf-brief" aria-label={t("perf.brief.card")}>
          <h2 className="np-section-h">{t("perf.brief.card")}</h2>
          <p>{t("perf.brief.card_body")}</p>
          <div className="pf-brief__actions">
            <PushButton label={t("perf.brief.preview")} onAction={() => exportBrief(bridge, { period: s.period, callType: s.callType }, sheets)} />
          </div>
        </section>
      </div>
    </div>
  );
    // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-return
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-render
}
