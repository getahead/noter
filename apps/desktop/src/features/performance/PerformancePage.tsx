// Performance (⌘8): PF-R2 tiles and PF-R3 bottlenecks over the core's overview. Stage timeline, quality, cost and the brief follow in F-1b..F-4.
import { useEffect } from "react";

import { useBridge } from "../../app/bridge/context";
import type { BottleneckCause, BudgetLevelState, TrendWord } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { locale, t } from "../../i18n/format";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Link } from "../../ui/primitives/link";
import { PushButton } from "../../ui/primitives/push-button";
import { navigate } from "../shell/navigate";
import { callRoute } from "./call-model";
import { clearStage, loadOverview, performanceState, pickMetric, pickStage, usePerformance } from "./actions";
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
export function PerformancePage() {
  const bridge = useBridge();
  const s = usePerformance();
  // @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  useEffect(() => void (performanceState().overview === null && loadOverview(bridge)), [bridge]);
  // @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-open
  const status = scopeStatus(s.overview, s.read, s.stage, s.metric);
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
  const rows = visibleBottlenecks(view.bottlenecks, s.stage, s.metric);
  return (
    <div data-component="cpt-noter-component-screen-performance" data-state={status.toLowerCase()}>
      <h2>{t("perf.targets")}</h2>
      {s.metric && (
        <p>
          {t("perf.filtered_to", { stage: view.tiles.find((x) => x.metric === s.metric)?.label ?? s.metric })} <PushButton label={t("perf.clear")} size="small" variant="quiet" onAction={clearStage} />
        </p>
      )}
      <ul aria-label={t("perf.targets")}>
        {view.tiles.map((tile) => {
          const { word, value, p50, trend, needed } = tileStatus(tile, s.period);
          return (
            <li key={tile.metric} data-component="cpt-noter-component-ui-metric-tile" data-state={word} data-selected={s.metric === tile.metric || undefined} onClick={() => pickMetric(tile.metric)}>
              {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-tile */}
              <button type="button" aria-pressed={s.metric === tile.metric} aria-label={t("perf.filter_metric", { metric: tile.label })}>{tile.label}</button>{" "}
              <strong>{value === null ? "–" : t("perf.value", { value: displayNumber(value, tile.unit), unit: tile.unit })}</strong> <span>{t(STATE[word])}</span>{" "}
              {tile.target !== null && <span>{t(tile.higher_is_better ? "perf.target_atleast" : "perf.target", { target: displayNumber(tile.target, tile.unit), unit: tile.unit })}</span>}{" "}
              {p50 !== null && <span>{t("perf.median", { value: displayNumber(p50, tile.unit), unit: tile.unit })}</span>}{" "}
              {trend && <span>{t(TREND[trend])}</span>}{" "}
              {needed > 0 && <span>{t("perf.calls_needed", { count: needed })}</span>}{" "}
              {tile.blocker && <span>{t("perf.blocker")}</span>}
              {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-tile */}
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
            <li key={`${b.stage}:${b.component}:${b.agent?.id ?? ""}`} data-component="cpt-noter-component-ui-bottleneck-row">
              <span>{t(b.over > 0 ? "perf.state.over" : "perf.state.near")}</span>{" "}
              <span>{b.cause ? t(CAUSE[b.cause]) : b.component}</span>
              {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-stage */}
              <button type="button" aria-pressed={s.stage === b.stage} onClick={() => pickStage(b.stage)}>{t("perf.bottleneck_line", { component: b.component, stage: stageLabelKey(b.stage) ? t(stageLabelKey(b.stage)!) : b.stage, over: b.over, near: b.near })}</button>
              {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-stage */}
              {/* @cpt-begin:cpt-noter-flow-ui-performance-bottleneck:p6:inst-example */}
              {b.example_calls.map((c) => (
                <Link key={c.id} label={c.title} onAction={() => navigate(callRoute(c.id))} />
              ))}
              {/* @cpt-end:cpt-noter-flow-ui-performance-bottleneck:p6:inst-example */}
            </li>
          ))}
        </ul>
      )}
      {view.stages && view.stages.length > 0 && (
        <>
          <h2>{t("perf.stages")}</h2>
          <StageTimeline stages={view.stages} selected={s.stage} onPick={pickStage} />
        </>
      )}
      {view.quality && view.quality.length > 0 && (
        <>
          <h2>{t("perf.quality")}</h2>
          <ul>
            {view.quality.map((q) => {
              const pct = rateText(q.rate);
              return <li key={q.metric}>{t("perf.rate_line", { metric: QUALITY[q.metric] ? t(QUALITY[q.metric]) : q.metric, rate: pct === null ? t("perf.no_ms") : t("perf.rate", { value: pct }), calls: q.calls })}</li>;
            })}
          </ul>
        </>
      )}
      {view.cost_usd != null && <p>{t("perf.cost", { value: new Intl.NumberFormat(locale(), { style: "currency", currency: "USD" }).format(view.cost_usd) })}</p>}
      {view.machine && <p>{t("perf.machine", { chip: view.machine.chip, memory: view.machine.memory_gb, os: view.machine.os_version })}</p>}
    </div>
  );
}
