// Call performance (PF, pushed from a bottleneck example or Call page ⋯ › Show Performance): one call's tick table.
import { useEffect } from "react";

import { useBridge } from "../../app/bridge/context";
import type { BudgetLevelState, CallPerf } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { locale, t } from "../../i18n/format";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Checkbox } from "../../ui/primitives/checkbox";
import { PushButton } from "../../ui/primitives/push-button";
import { callState, loadCall, setLateOnly, useCallPerf } from "./call-actions";
import "./performance.css";
import { callStatus, tickedCount, visibleTicks } from "./call-model";
import { stageLabelKey, stageRank, triggerLabelKey } from "./model";

const STATE: Record<BudgetLevelState, MsgKey> = { ok: "perf.state.ok", near: "perf.state.near", over: "perf.state.over", not_enough_data: "perf.state.not_enough_data" };
const seconds = (ms: number) => String(Math.round(ms / 100) / 10);
const clock = (ms: number) => [Math.floor(ms / 60_000), String(Math.floor(ms / 1000) % 60).padStart(2, "0")].join(":");

/** "{call} · {date} · {length} · {n} ticks with a card or a drop": the length only when the core sent it. */
function footnote(perf: CallPerf): string {
  const date = new Intl.DateTimeFormat(locale(), { dateStyle: "medium" }).format(perf.call.started_at);
  const ticks = tickedCount(perf);
  if (perf.duration_ms == null) return t("perf.call.footnote_short", { call: perf.call.title, date, ticks });
  return t("perf.call.footnote", { call: perf.call.title, date, length: t("perf.call.minutes", { count: Math.max(1, Math.round(perf.duration_ms / 60_000)) }), ticks });
}

// @cpt-component:cpt-noter-component-screen-performance:p6
// @cpt-dod:cpt-noter-dod-ui-performance-call:p6
export function CallPerformancePage({ callId }: { callId: string }) {
  const bridge = useBridge();
  const s = useCallPerf();
  useEffect(() => void (callState().id !== callId && loadCall(bridge, callId)), [bridge, callId]);
  const status = callStatus(callState().id === callId ? s.read : "LOADING", callState().id === callId ? s.perf : null, s.lateOnly);
  const perf = s.perf;

  if (status === "NOT_FOUND") return <EmptyState variant="large" heading icon="wand" title={t("perf.call.not_found")} />;
  if (status === "READ_ERROR")
    return <InlineBanner banner={{ id: "pf-call", severity: "error", text: t("perf.call.read_error"), actions: [{ label: t("action.try_again"), onAction: () => void loadCall(bridge, callId) }] }} />;
  if (!perf || status === "LOADING") return <div data-component="cpt-noter-component-screen-performance" data-state="loading" aria-busy="true" />;

  const rows = visibleTicks(perf.ticks, s.lateOnly);
  const cardsOf = (id: string) => (perf.cards ?? []).filter((c) => c.tick_id === id);
  // @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-return
  return (
    <div className="pf-cp" data-component="cpt-noter-component-screen-performance" data-state={status.toLowerCase()}>
      <div className="pf-cp-head">
        <Checkbox label={t("perf.call.late_only")} checked={s.lateOnly} onAction={setLateOnly} />
      </div>
      {status === "NO_LATE" ? (
        <>
          <p>{t("perf.call.no_late")}</p>
          <PushButton label={t("perf.call.show_all")} onAction={() => setLateOnly(false)} />
        </>
      ) : (
        <table className="pf-ticks">
          <thead>
            <tr>
              <th scope="col">{t("perf.call.col.tick")}</th>
              <th scope="col">{t("perf.call.col.stages")}</th>
              <th scope="col">{t("perf.call.col.card")}</th>
            </tr>
          </thead>
          <tbody>
            {/* @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-ticks */}
            {rows.map((tick, i) => (
              <tr key={tick.tick_id} data-state={tick.late ? "over" : "ok"}>
                {/* @cpt-begin:cpt-noter-flow-ui-performance-call:p6:inst-row */}
                <td>
                  {t("perf.call.tick", { number: tick.number ?? i + 1, at: clock(tick.at_ms), trigger: triggerLabelKey(tick.trigger) ? t(triggerLabelKey(tick.trigger)!) : tick.trigger, total: tick.total_ms == null ? t("perf.call.no_total") : t("perf.call.seconds", { value: seconds(tick.total_ms) }) })}
                  {tick.late && <span className="pf-overword"> {t("perf.call.over")}</span>}
                </td>
                <td data-component="cpt-noter-component-ui-stage-timeline" data-variant="mini-per-tick">
                  {(() => {
                    const stages = [...tick.stages].sort((a, b) => stageRank(a.stage) - stageRank(b.stage));
                    return (
                      <>
                        {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-mini */}
                        <div className="e-mini" aria-hidden="true">
                          {stages.map((st) => <span key={st.stage} className="e-mini__seg" data-state={st.state} style={{ flex: `${Math.max(st.ms, 1)} 1 0` }} />)}
                        </div>
                        {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-mini */}
                        <ul className="pf-sr">
                          {stages.map((st) => (
                            <li key={st.stage} data-state={st.state}>{t("perf.call.stage", { stage: stageLabelKey(st.stage) ? t(stageLabelKey(st.stage)!) : st.stage, ms: Math.round(st.ms), budget: Math.round(st.budget_ms) })} <span>{t(STATE[st.state])}</span></li>
                          ))}
                        </ul>
                      </>
                    );
                  })()}
                </td>
                <td>{tick.dropped ? t("perf.call.dropped") : cardsOf(tick.tick_id).length > 0 ? t("perf.call.shown") : null}</td>
                {/* @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-row */}
              </tr>
            ))}
            {/* @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-ticks */}
          </tbody>
        </table>
      )}
      <p className="pf-line">{footnote(perf)}</p>
    </div>
  );
  // @cpt-end:cpt-noter-flow-ui-performance-call:p6:inst-return
}
