import type { TickTiming } from "../../bindings";
import * as Core from "../fake-core";
import * as shared from "./shared";

const MIN_CALLS = 3; // a tile shows a value from the third measured call (PRD, core-metrics)

export function performanceHandlers(fake: Core.FakeCore): Core.Handlers {
  return {
  // ── Performance (draft) ──────────────────────────────────────────────
  // The period and call type scope the measured calls; a tile with too few says how many more it needs.
  perf_overview: (a, { world }) => {
    const all = world.performance.calls_measured;
    // The world says how many calls it measured; only Last Call narrows that to one.
    const inPeriod = a.period === "last_call" ? Math.min(1, all) : all;
    const typed = a.call_type ? world.calls.filter((c) => c.call_type === a.call_type).length : inPeriod;
    const measured = Math.min(inPeriod, typed);
    // The world's tiles are what a test seeded: they pass through unless the period or call type narrowed
    // the measured calls below the minimum, then each tile says how many more calls it needs.
    const narrowed = measured !== all && measured < MIN_CALLS && !(a.period === "last_call" && measured > 0);
    const tiles = world.performance.tiles.map((t) =>
      narrowed ? { ...t, p95: null, p50: null, state: "not_enough_data" as const, trend: [], calls_needed: MIN_CALLS - measured } : { ...t, calls_needed: t.calls_needed ?? 0 },
    );
    return { ...world.performance, calls_measured: measured, tiles };
  },
  perf_call: (a, { world }) => {
    const c = shared.call(world, a.call_id);
    // Over only above 105 % of the budget, near from 90 % (core-metrics budget states).
    const stage = (name: string, ms: number, budget: number) => ({ stage: name, ms, budget_ms: budget, state: ms > 1.05 * budget ? ("over" as const) : ms > 0.9 * budget ? ("near" as const) : ("ok" as const) });
    const tick = (n: number, base: Omit<TickTiming, "number" | "total_ms" | "outcome">): TickTiming => ({
      ...base,
      number: n,
      total_ms: base.stages.reduce((sum, st) => sum + st.ms, 0),
      outcome: base.dropped ? "dropped" : base.late ? "late" : "shown",
    });
    const ticks = [
      tick(1, { tick_id: "tick_1", llm_run_id: "llm_tick_1", at_ms: 61_000, trigger: "question", stages: [stage("signals", 180, 250), stage("first_token", 1900, 2000), stage("full_card", 7600, 9000)], late: false, dropped: false }),
      tick(2, { tick_id: "tick_2", llm_run_id: null, at_ms: 122_000, trigger: "topic_change", stages: [stage("signals", 240, 250)], late: false, dropped: true }),
    ];
    return {
      call: shared.callRef(c),
      duration_ms: 1_800_000,
      ticks,
      dropout_ms: 0,
      cost_usd: 0.31,
      tokens_in: 48_200,
      tokens_out: 3_100,
      cards: [{ tick_id: "tick_1", title: "Who signs off the scope?", agent: null, shown_after_ms: 8_100 }],
    };
  },
  // `preview` builds the Markdown for the scope and saves nothing; `save_file` and `open_in` return the path.
  perf_brief: (a, { world }) => {
    const markdown = `# Improvement brief\n\nPeriod: ${a.period === "last_call" ? "last call" : a.period === "days7" ? "last 7 days" : "last 30 days"}${a.call_type ? `\nCall type: ${a.call_type}` : ""}\n\nCalls measured: ${world.performance.calls_measured}\n`;
    if (a.action.type === "preview") return { path: "", markdown, opened_with: null };
    return { path: `~/Downloads/Noter improvement brief (${a.period}).md`, opened_with: a.action.type === "open_in" ? (a.action.target === "codex" ? "terminal" : "claude_cli_link") : null };
  },

  };
}
