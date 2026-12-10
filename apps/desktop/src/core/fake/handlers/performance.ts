import type { BottleneckCause, BriefArgs, MetricTile, PerfOverview, PerfOverviewArgs, TickTiming, TrendWord } from "../../bindings";
import * as Core from "../fake-core";
import type { World } from "../fake-core";
import * as shared from "./shared";

const MIN_CALLS = 3; // a tile shows a value from the third measured call (PRD, core-metrics)

function overviewOf(world: World, a: PerfOverviewArgs): PerfOverview {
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
  const none = narrowed;
  // What the seed leaves out is filled here as the core will report it; a seeded value always wins.
  const half = (t: MetricTile) => {
    const trend = t.trend.filter((x): x is number => x !== null);
    const h = Math.floor(trend.length / 2);
    const mean = (xs: number[]) => xs.reduce((a, b) => a + b, 0) / xs.length;
    return h === 0 ? 0 : (mean(trend.slice(h)) - mean(trend.slice(0, h))) / mean(trend.slice(0, h));
  };
  const word = (t: MetricTile): TrendWord | null => {
    if (none || t.trend.length < 3) return null;
    const change = half(t) * (t.higher_is_better ? -1 : 1);
    return change < -0.05 ? "better" : change > 0.05 ? "worse" : "steady";
  };
  const richTiles = tiles.map((t) => ({ ...t, p50: t.p50 ?? (t.p95 === null || none ? null : Math.round(t.p95 * 0.72 * 10) / 10), trend_word: t.trend_word ?? word(t) })).map((t) => (a.period === "last_call" ? { ...t, trend: [], trend_word: null } : t)); // one call has no trend
  const cause: Record<string, BottleneckCause> = { signals: "slow_signals", retrieval: "slow_retrieval", first_token: "slow_first_token", full_card: "slow_full_card", merge: "slow_merge", confirmed_text: "slow_confirmed_text" };
  const bottlenecks = world.performance.bottlenecks.map((b) => ({ ...b, cause: b.cause ?? cause[b.stage] ?? "other" }));
  // [stage, p50, p95, budget] in ms: p95 over budget only for the full card, as in the Performance story.
  const seededStages: [string, number, number, number][] = [["signals", 150, 230, 250], ["first_token", 1700, 4400, 1500], ["full_card", 6200, 9800, 9000], ["confirmed_text", 2100, 3600, 5000]];
  const stages = world.performance.stages?.length
    ? world.performance.stages
    : seededStages.map(([stage, p50, p95, budget]) => ({ stage, p50_ms: none ? null : p50, p95_ms: none ? null : p95, budget_ms: budget, state: none ? ("not_enough_data" as const) : p95 > 1.05 * budget ? ("over" as const) : p95 > 0.9 * budget ? ("near" as const) : ("ok" as const) }));
  // Rates are fractions from 0 to 1; null while no call gives anything to divide by.
  const rate = (metric: string, value: number) => ({ metric, rate: none ? null : value, calls: none ? 0 : measured });
  const quality = world.performance.quality?.length ? world.performance.quality : [rate("corrections", 0.06), rate("reopened", 0.02), rate("proposals_accepted", 0.74), rate("citations_accepted", 0.88)];
  return {
    ...world.performance,
    calls_measured: measured,
    tiles: richTiles,
    bottlenecks,
    stages,
    quality,
    cost_usd: world.performance.cost_usd ?? Math.round(measured * 31) / 100,
    machine: world.performance.machine ?? { chip: "Apple M4 Pro", memory_gb: 36, os_version: "macOS 26.1" },
  };
}

export function performanceHandlers(fake: Core.FakeCore): Core.Handlers {
  return {
  // ── Performance (draft) ──────────────────────────────────────────────
  // The period and call type scope the measured calls; a tile with too few says how many more it needs.
  perf_overview: (a, { world }) => overviewOf(world, a),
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
    // The on-budget 1:1 call has no late tick; every other call has one over budget on the first token (the overview's
    // p95 and budget for that stage) between two on-budget ticks and a dropped one.
    const onBudget = c.id === "call_1on1_anna";
    const late = (stages: ReturnType<typeof stage>[]) => stages.some((st) => st.state === "over");
    const tickOf = (n: number, at_ms: number, trigger: string, stages: ReturnType<typeof stage>[], dropped = false) =>
      tick(n, { tick_id: `tick_${n}`, llm_run_id: dropped ? null : `llm_tick_${n}`, at_ms, trigger, stages, late: late(stages), dropped });
    const ticks = [
      tickOf(1, 61_000, "question", [stage("signals", 180, 250), stage("first_token", 1300, 1500), stage("full_card", 7600, 9000)]),
      tickOf(2, 122_000, "topic_change", [stage("signals", 240, 250), stage("first_token", onBudget ? 1400 : 4400, 1500), stage("full_card", 8200, 9000)]),
      tickOf(3, 183_000, "question", [stage("signals", 200, 250), stage("first_token", 1200, 1500)]),
      tickOf(4, 244_000, "topic_change", [stage("signals", 240, 250)], true),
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
    const markdown = briefMarkdown(a, overviewOf(world, a));
    if (a.action.type === "preview") return { path: "", markdown, opened_with: null };
    return { path: `~/Downloads/Noter improvement brief (${a.period}).md`, opened_with: a.action.type === "open_in" ? (a.action.target === "codex" ? "terminal" : "claude_cli_link") : null };
  },

  };
}

// The cause line of a bottleneck, in the words of the UI's perf.cause.* strings so the brief and the page cannot drift.
const CAUSE_TEXT: Record<BottleneckCause, string> = {
  slow_signals: "Signals above budget",
  slow_retrieval: "Retrieval above budget",
  slow_first_token: "Claude first token after session reset",
  slow_full_card: "Full card streaming above budget",
  slow_merge: "Merge across agents above budget",
  slow_confirmed_text: "Confirmed text above budget",
  other: "Cause not classified",
};

// The core's brief (core-metrics, P-5): the scope, then a section per tile that is near or over its target and per stage
// that misses, each with its measured numbers; a proposed change is marked as not measured.
function briefMarkdown(a: BriefArgs, o: PerfOverview): string {
  const period = { last_call: "the last call", days7: "the last 7 days", days30: "the last 30 days" }[a.period];
  const n = o.calls_measured;
  let md = `# Noter performance brief\n\nPeriod: ${period}. Call type: ${a.call_type ?? "all call types"}. Measured: ${n} call${n === 1 ? "" : "s"}.\n\n`;
  if (o.roll_up_failed) md += "> The last nightly roll-up failed; the figures below are the last valid ones.\n\n";
  const off = o.tiles.filter((t) => t.state === "near" || t.state === "over");
  for (const t of off) {
    md += `## ${t.label} (${t.metric})\n\n- Target: ${t.target} ${t.unit}; actual p95: ${t.p95 ?? "n/a"} ${t.unit}; state: ${t.state}.\n`;
    if (t.trend_word) md += `- Trend: ${t.trend_word}.\n`;
    for (const b of o.bottlenecks.filter((x) => x.metrics?.includes(t.metric))) {
      md += `- Bottleneck: stage ${b.stage} (${b.component}), over budget ${b.over} time(s), near ${b.near}; example calls: ${b.example_calls.map((c) => c.id).join(", ") || "none"}.\n`;
      md += `- Cause: ${CAUSE_TEXT[b.cause ?? "other"]}\n`;
      md += `- Proposed change (not a measured result): reduce time in ${b.stage} so the p95 reaches the target.\n`;
    }
    md += "\n";
  }
  const judged = off.map((t) => t.metric);
  const stray = o.bottlenecks.filter((b) => !b.metrics?.some((m) => judged.includes(m)));
  for (const b of stray) md += `## Stage ${b.stage} (${b.component})\n\n- Over budget ${b.over} time(s), near ${b.near}.\n- Cause: ${CAUSE_TEXT[b.cause ?? "other"]}\n- Proposed change (not a measured result): reduce time in ${b.stage}.\n\n`;
  if (!off.length && !stray.length) md += `Nothing is off target in the ${n} measured call${n === 1 ? "" : "s"}.\n`;
  return md;
}
