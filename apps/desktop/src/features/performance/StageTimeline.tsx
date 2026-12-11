// The aggregate stage timeline (PF-R3): p95 against the budget per stage; choosing a stage narrows the bottlenecks.
// Status is the state word and a hatched fill, never colour alone.
import type { BudgetLevelState, StageStat } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { barFill, stageLabelKey } from "./model";
import "./performance.css";

const STATE: Record<BudgetLevelState, MsgKey> = { ok: "perf.state.ok", near: "perf.state.near", over: "perf.state.over", not_enough_data: "perf.state.not_enough_data" };
const duration = (ms: number | null) => (ms === null ? t("perf.no_ms") : ms >= 1000 ? t("perf.call.seconds", { value: Math.round(ms / 100) / 10 }) : t("perf.ms", { value: Math.round(ms) }));

export function StageTimeline({ stages, selected, onPick }: { stages: StageStat[]; selected: string | null; onPick: (stage: string) => void }) {
  return (
    <div data-component="cpt-noter-component-ui-stage-timeline" data-variant="aggregate">
      {stages.map((st) => {
        // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-scale
        const fill = barFill(st);
        // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-scale
        // @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-each-stage
        const key = stageLabelKey(st.stage);
        // @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-each-stage
        return (
          <button key={st.stage} type="button" className="e-stl__row" data-state={st.state} aria-pressed={selected === st.stage} onClick={() => onPick(st.stage)}>
            <span className="e-stl__name">{key ? t(key) : st.stage}</span>
            {/* @cpt-begin:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-bar */}
            <span className="e-stl__track">{fill !== null && <span className="e-stl__fill" style={{ width: `${fill}%` }} />}</span>
            {/* @cpt-end:cpt-noter-algo-ui-performance-metric-presentation:p6:inst-bar */}
            <span className="e-stl__p95">{duration(st.p95_ms)}</span>
            <span className="e-stl__budget">{duration(st.budget_ms)}</span>
            <span className="e-stl__state">{t(STATE[st.state])}</span>
          </button>
        );
      })}
    </div>
  );
}
