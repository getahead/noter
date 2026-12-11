//! Performance read models (`cpt-noter-feature-core-metrics-performance`, read half): the nightly
//! roll-up, `perf_overview`, `perf_call` and the improvement brief. Everything is computed from the
//! local `metrics` rows the recorder wrote; nothing here sees transcript text.
//!
//! shortcut: the overview reads the raw rows of the matching calls (their p50/p95 are never an
//! average of daily percentiles); `metric_rollups` serves the roll-up job and, later, rows aged
//! past what the raw table keeps. Move the read onto it when a period holds too many rows.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use noter_db::Insert;
use noter_jobs::{BoxFuture, JobHandler, RunCtx, Stop};
use noter_protocol::ipc::CommandCtx;
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

use crate::native_ops::SaveKind;
use crate::Core;

/// A tile shows its value from the first observation and says how many more calls it wants.
const MIN_CALLS: u32 = 3;
const TREND_CALLS: usize = 20;
const DAY_MS: i64 = 86_400_000;
/// The Noter repository's key in the repository mappings.
const NOTER_REPO: &str = "noter";

/// Duration stages and their PRD budgets (ms), in display order. `validation` is the full-card stage.
const STAGES: [(&str, &str, f64); 6] = [
    ("confirmed_text", "confirmed_text", 2_500.0),
    ("signals", "signals", 300.0),
    ("retrieval", "retrieval", 100.0),
    ("first_token", "first_token", 1_500.0),
    ("validation", "full_card", 1_000.0),
    ("merge", "merge", 100.0),
];

/// Headline tiles: metric, label, unit, target, blocker, higher is better.
const TILES: [(&str, &str, &str, f64, bool, bool); 6] = [
    ("hypothesis_lag", "Hypothesis lag", "s", 2.0, false, false),
    ("answer_card", "Answer card", "s", 9.0, false, false),
    (
        "confirmed_lag",
        "Confirmed text lag",
        "s",
        4.0,
        false,
        false,
    ),
    (
        "outputs_ready_cloud",
        "Outputs ready, cloud",
        "min",
        2.0,
        false,
        false,
    ),
    (
        "calls_without_dropouts",
        "Calls without dropouts",
        "%",
        0.99,
        true,
        true,
    ),
    (
        "cloud_requests_logged",
        "Cloud requests logged",
        "%",
        1.0,
        true,
        true,
    ),
];

struct CallRow {
    id: String,
    title: String,
    started_at: i64,
    call_type: String,
}

impl CallRow {
    fn view(&self) -> CallRef {
        CallRef {
            id: CallId::new(self.id.clone()),
            title: self.title.clone(),
            started_at: TimestampMs(self.started_at),
            call_type: CallTypeId(self.call_type.clone()),
        }
    }
}

/// One stored measurement as the read model sees it.
struct Obs {
    name: String,
    stage: String,
    component: String,
    agent: String,
    call: String,
    tick: Option<String>,
    run: Option<String>,
    ts: i64,
    value: f64,
}

/// The nearest-rank quantile of an unsorted sample.
fn quantile(values: &[f64], q: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let rank = (q * v.len() as f64).ceil().max(1.0) as usize;
    Some(v[rank - 1])
}

/// Strictly above the thresholds, as the budget state requires (default 105 % and 90 %).
// @cpt-state:cpt-noter-state-core-metrics-performance-budget:p1
// @cpt-begin:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-ok
// @cpt-begin:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-near
// @cpt-begin:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-over
// @cpt-begin:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-recovered
// @cpt-begin:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-empty
fn level(value: Option<f64>, budget: f64, near_pct: f64, over_pct: f64) -> BudgetLevelState {
    let Some(v) = value else {
        return BudgetLevelState::NotEnoughData;
    };
    let ratio = v / budget;
    if ratio > over_pct / 100.0 {
        BudgetLevelState::Over
    } else if ratio > near_pct / 100.0 {
        BudgetLevelState::Near
    } else {
        BudgetLevelState::Ok
    }
}
// @cpt-end:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-empty
// @cpt-end:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-recovered
// @cpt-end:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-over
// @cpt-end:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-near
// @cpt-end:cpt-noter-state-core-metrics-performance-budget:p1:inst-state-ok

fn stage_name(stored: &str) -> &str {
    STAGES
        .iter()
        .find(|s| s.0 == stored)
        .map_or(stored, |s| s.1)
}

fn cause(stage: &str) -> BottleneckCause {
    match stage {
        "signals" => BottleneckCause::SlowSignals,
        "retrieval" => BottleneckCause::SlowRetrieval,
        "first_token" => BottleneckCause::SlowFirstToken,
        "full_card" => BottleneckCause::SlowFullCard,
        "merge" => BottleneckCause::SlowMerge,
        "confirmed_text" => BottleneckCause::SlowConfirmedText,
        _ => BottleneckCause::Other,
    }
}

/// The cause in the UI's words (`perf.cause.*` in `en.ts`), so the brief and the screen agree.
fn cause_text(c: BottleneckCause) -> &'static str {
    match c {
        BottleneckCause::SlowSignals => "Signals above budget",
        BottleneckCause::SlowRetrieval => "Retrieval above budget",
        BottleneckCause::SlowFirstToken => "Claude first token after session reset",
        BottleneckCause::SlowFullCard => "Full card streaming above budget",
        BottleneckCause::SlowMerge => "Merge across agents above budget",
        BottleneckCause::SlowConfirmedText => "Confirmed text above budget",
        BottleneckCause::Other => "Cause not classified",
    }
}

fn tile_of(stage: &str) -> &'static str {
    if stage == "confirmed_text" {
        "confirmed_lag"
    } else {
        "answer_card"
    }
}

/// The values of one latency tile, one per observation, with the call each belongs to.
fn latency_values(metric: &str, obs: &[Obs]) -> Vec<(String, f64)> {
    let by = |name: &str, stage: &str, scale: f64| -> Vec<(String, f64)> {
        obs.iter()
            .filter(|o| o.name == name && (stage.is_empty() || o.stage == stage))
            .map(|o| (o.call.clone(), o.value / scale))
            .collect()
    };
    match metric {
        "hypothesis_lag" => by("lag", "hypothesis", 1_000.0),
        "confirmed_lag" => by("lag", "confirmed", 1_000.0),
        "outputs_ready_cloud" => by("outputs_ready", "", 60_000.0),
        // A tick's answer: its stages and its paint, for ticks whose card reached the screen.
        _ => {
            let mut ticks: BTreeMap<&str, (&str, f64, bool)> = BTreeMap::new();
            for o in obs
                .iter()
                .filter(|o| o.name == "tick_stage" || o.name == "card_shown")
            {
                let Some(t) = o.tick.as_deref() else { continue };
                let e = ticks.entry(t).or_insert((&o.call, 0.0, false));
                e.1 += o.value;
                e.2 |= o.name == "card_shown";
            }
            ticks
                .into_values()
                .filter(|t| t.2)
                .map(|t| (t.0.to_string(), t.1 / 1_000.0))
                .collect()
        }
    }
}

/// Trend: the last twenty calls' own p95, oldest first; a single call has none.
fn trend(calls: &[CallRow], values: &[(String, f64)]) -> Vec<f32> {
    if calls.len() < 2 {
        return vec![];
    }
    let mut out: Vec<f32> = calls
        .iter()
        .filter_map(|c| {
            let own: Vec<f64> = values.iter().filter(|v| v.0 == c.id).map(|v| v.1).collect();
            quantile(&own, 0.95).map(|p| p as f32)
        })
        .take(TREND_CALLS)
        .collect();
    out.reverse();
    out
}

fn trend_word(trend: &[f32], higher_is_better: bool) -> Option<TrendWord> {
    if trend.len() < 4 {
        return None;
    }
    let half = trend.len() / 2;
    let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
    let (before, after) = (mean(&trend[..half]), mean(&trend[half..]));
    let change = (after - before) / before.abs().max(f32::EPSILON);
    Some(if change.abs() <= 0.05 {
        TrendWord::Steady
    } else if (change < 0.0) != higher_is_better {
        TrendWord::Better
    } else {
        TrendWord::Worse
    })
}

/// A bottleneck's key (stage, component, agent) and its hits (over, near, calls).
type Group = (String, String, String);
type Hits = (u32, u32, Vec<String>);

/// Everything `perf_overview` returns that comes from the observations alone.
struct Assembled {
    tiles: Vec<MetricTile>,
    stages: Vec<StageStat>,
    bottlenecks: Vec<Bottleneck>,
    measured: u32,
}

// @cpt-algo:cpt-noter-algo-core-metrics-performance-overview:p1
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-tiles
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-missing
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-budgets
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-classify
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-rank
// @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-trend
fn assemble(
    calls: &[CallRow],
    obs: &[Obs],
    cloud: (u32, u32),
    (near, over): (f64, f64),
    last_call: bool,
) -> Assembled {
    let mut measured: Vec<&str> = obs.iter().map(|o| o.call.as_str()).collect();
    measured.sort_unstable();
    measured.dedup();
    let mut tiles = Vec::new();
    for (metric, label, unit, target, blocker, higher) in TILES {
        let (values, p95, p50, state) = if higher {
            // A success fraction over the calls (or the logged runs): no tolerance for blockers.
            let share = if metric == "calls_without_dropouts" {
                let rows: Vec<&Obs> = obs.iter().filter(|o| o.name == "dropout").collect();
                (!rows.is_empty()).then(|| {
                    rows.iter().filter(|o| o.value <= 0.0).count() as f64 / rows.len() as f64
                })
            } else {
                (cloud.1 > 0).then(|| f64::from(cloud.0) / f64::from(cloud.1))
            };
            let state = match share {
                None => BudgetLevelState::NotEnoughData,
                Some(s) if s >= target => BudgetLevelState::Ok,
                Some(_) => BudgetLevelState::Over,
            };
            (vec![], share, None, state)
        } else {
            let values = latency_values(metric, obs);
            let all: Vec<f64> = values.iter().map(|v| v.1).collect();
            let p95 = quantile(&all, 0.95);
            (
                values,
                p95,
                quantile(&all, 0.5),
                level(p95, target, near, over),
            )
        };
        let seen = {
            let mut c: Vec<&String> = values.iter().map(|v| &v.0).collect();
            c.sort_unstable();
            c.dedup();
            c.len() as u32
        };
        let line = if last_call {
            vec![]
        } else {
            trend(calls, &values)
        };
        tiles.push(MetricTile {
            metric: metric.into(),
            label: label.into(),
            unit: unit.into(),
            p95: p95.map(|p| p as f32),
            target: target as f32,
            blocker,
            state,
            trend_word: trend_word(&line, higher),
            trend: line,
            p50: p50.map(|p| p as f32),
            higher_is_better: higher,
            calls_needed: if higher {
                0
            } else {
                MIN_CALLS.saturating_sub(seen)
            },
        });
    }
    let mut stages = Vec::new();
    let mut found: BTreeMap<Group, Hits> = BTreeMap::new();
    for (stored, shown, budget) in STAGES {
        let rows: Vec<&Obs> = obs
            .iter()
            .filter(|o| {
                if stored == "confirmed_text" {
                    o.name == "lag" && o.stage == "confirmed"
                } else {
                    o.name == "tick_stage" && o.stage == stored
                }
            })
            .collect();
        let values: Vec<f64> = rows.iter().map(|o| o.value).collect();
        let (p50, p95) = (quantile(&values, 0.5), quantile(&values, 0.95));
        stages.push(StageStat {
            stage: shown.into(),
            p50_ms: p50.map(|v| DurationMs(v as u32)),
            p95_ms: p95.map(|v| DurationMs(v as u32)),
            budget_ms: DurationMs(budget as u32),
            state: level(p95, budget, near, over),
        });
        for o in rows {
            let ratio = o.value / budget;
            let hit = ratio > near / 100.0;
            if !hit {
                continue;
            }
            let e = found
                .entry((shown.to_string(), o.component.clone(), o.agent.clone()))
                .or_default();
            if ratio > over / 100.0 {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
            if !e.2.contains(&o.call) {
                e.2.push(o.call.clone());
            }
        }
    }
    let order = |s: &str| STAGES.iter().position(|x| x.1 == s).unwrap_or(usize::MAX);
    let mut bottlenecks: Vec<Bottleneck> = found
        .into_iter()
        .map(
            |((stage, component, agent), (over_n, near_n, examples))| Bottleneck {
                metrics: vec![tile_of(&stage).into()],
                cause: Some(cause(&stage)),
                // The newest matching calls first, at most three.
                example_calls: calls
                    .iter()
                    .filter(|c| examples.contains(&c.id))
                    .take(3)
                    .map(CallRow::view)
                    .collect(),
                agent: (!agent.is_empty()).then(|| AgentRef {
                    id: AgentId::new(agent),
                    name: String::new(),
                    badge: String::new(),
                }),
                stage,
                component,
                over: over_n,
                near: near_n,
            },
        )
        .collect();
    // Over-budget occurrence, then near-budget, then the stage order: stable ties.
    bottlenecks.sort_by(|a, b| {
        (b.over, b.near, std::cmp::Reverse(order(&b.stage))).cmp(&(
            a.over,
            a.near,
            std::cmp::Reverse(order(&a.stage)),
        ))
    });
    Assembled {
        tiles,
        stages,
        bottlenecks,
        measured: measured.len() as u32,
    }
}
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-trend
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-rank
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-classify
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-budgets
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-missing
// @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-tiles

/// The metric rows the read model uses, one query for a set of calls.
const OBS_SQL: &str = "SELECT name, stage, component, COALESCE(agent_id, ''), call_id, tick_id, llm_run_id, ts, value \
    FROM metrics WHERE call_id IN (SELECT value FROM json_each(?1)) \
    AND name IN ('tick_stage', 'tick_outcome', 'card_shown', 'lag', 'dropout', 'outputs_ready') \
    ORDER BY ts, id";

fn observations(
    c: &noter_db::rusqlite::Connection,
    ids: &str,
) -> noter_db::rusqlite::Result<Vec<Obs>> {
    let mut q = c.prepare(OBS_SQL)?;
    let rows = q.query_map([ids], |r| {
        Ok(Obs {
            name: r.get(0)?,
            stage: r.get(1)?,
            component: r.get(2)?,
            agent: r.get(3)?,
            call: r.get(4)?,
            tick: r.get(5)?,
            run: r.get(6)?,
            ts: r.get(7)?,
            value: r.get(8)?,
        })
    })?;
    rows.collect()
}

// @cpt-dod:cpt-noter-dod-core-metrics-performance-read:p1
impl Core {
    /// The calls a filter selects: Last Call is the latest matching call; 7 and 30 days count back
    /// from the injected clock.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-scope
    // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-filter
    fn perf_calls(
        &self,
        period: PerfPeriod,
        call_type: Option<&CallTypeId>,
    ) -> Result<Vec<CallRow>, CoreError> {
        self.ready()?;
        if let Some(t) = call_type {
            if !self.call_types_now().call_types.iter().any(|k| k.id == *t) {
                return Err(invalid("call_type", error::ValidationRule::OutOfRange));
            }
        }
        let since = match period {
            PerfPeriod::LastCall => 0,
            PerfPeriod::Days7 => self.deps.clock.now().0 - 7 * DAY_MS,
            PerfPeriod::Days30 => self.deps.clock.now().0 - 30 * DAY_MS,
        };
        let limit: i64 = if period == PerfPeriod::LastCall {
            1
        } else {
            -1
        };
        let kind = call_type.map(|t| t.0.clone());
        self.store().read(move |c| {
            let mut q = c.prepare(
                "SELECT id, title, started_at, call_type FROM calls \
                 WHERE started_at >= ?1 AND (?2 IS NULL OR call_type = ?2) \
                 ORDER BY started_at DESC LIMIT ?3",
            )?;
            let rows = q.query_map(noter_db::rusqlite::params![since, kind, limit], |r| {
                Ok(CallRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    started_at: r.get(2)?,
                    call_type: r.get(3)?,
                })
            })?;
            rows.collect()
        })
    }
    // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-filter
    // @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-scope

    /// One consistent read of the overview and the observations behind it.
    fn overview_of(&self, args: &PerfOverviewArgs) -> Result<PerfOverview, CoreError> {
        let calls = self.perf_calls(args.period, args.call_type.as_ref())?;
        let ids = json!(calls.iter().map(|c| &c.id).collect::<Vec<_>>()).to_string();
        let (near, over) = {
            let s = crate::lock(&self.settings);
            (
                f64::from(s.performance.near_pct),
                f64::from(s.performance.over_pct),
            )
        };
        let n = calls.len() as u32;
        let since = calls.iter().map(|c| c.started_at).min().unwrap_or(i64::MAX);
        let now = self.deps.clock.now().0;
        let (obs, cloud, cost, failed, quality) = self.store().read_snapshot({
            let ids = ids.clone();
            move |c| {
                let obs = observations(c, &ids)?;
                // Cloud requests logged: runs that left the Mac, and those with an audit row.
                let cloud: (u32, u32) = c.query_row(
                    "SELECT COALESCE(SUM(EXISTS (SELECT 1 FROM audit_log a WHERE a.llm_run_id = r.id)), 0), COUNT(*) \
                     FROM llm_runs r WHERE r.call_id IN (SELECT value FROM json_each(?1)) \
                     AND r.runtime_choice NOT LIKE '%ollama%' AND r.runtime_choice NOT LIKE '%local%'",
                    [&ids],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let cost: Option<f64> = c.query_row(
                    &format!("SELECT SUM(cost_usd) FROM llm_runs WHERE call_id IN (SELECT value FROM json_each(?1)) \
                              AND runtime_choice IN {}", crate::quality::API_KEY_RUNTIMES),
                    [&ids],
                    |r| r.get(0),
                )?;
                // @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-return
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-failed
                let failed: bool = c
                    .query_row(
                        "SELECT r.status = 'failed' FROM job_runs r JOIN jobs j ON j.id = r.job_id \
                         WHERE j.kind = 'metrics_roll_up' ORDER BY r.started_at DESC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-failed
                // @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-return
                let quality = crate::quality::rates(c, &ids, n, since, now)?;
                Ok((obs, cloud, cost, failed, quality))
            }
        })?;
        let a = assemble(
            &calls,
            &obs,
            cloud,
            (near, over),
            args.period == PerfPeriod::LastCall,
        );
        Ok(PerfOverview {
            tiles: a.tiles,
            bottlenecks: a.bottlenecks,
            calls_measured: a.measured,
            roll_up_failed: failed,
            stages: a.stages,
            quality,
            cost_usd: cost.map(|c| c as f32),
            machine: self.deps.machine.clone(),
        })
    }

    // @cpt-flow:cpt-noter-flow-core-metrics-performance-overview:p1
    pub(crate) fn perf_overview_of(
        &self,
        args: PerfOverviewArgs,
    ) -> Result<PerfOverview, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-call
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-build
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-return
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-retry
        // The UI retries a failed roll-up through `job_run_now`; `job_blocked` is that command's.
        self.overview_of(&args)
        // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-retry
        // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-return
        // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-build
        // @cpt-end:cpt-noter-flow-core-metrics-performance-overview:p1:inst-overview-call
    }

    // @cpt-flow:cpt-noter-flow-core-metrics-performance-call:p1
    pub(crate) fn perf_call_of(&self, args: CallIdArgs) -> Result<CallPerf, CoreError> {
        self.ready()?;
        let id = args.call_id.as_str().to_string();
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-request
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-read
        let (call, obs, usage, cards) = self.store().read_snapshot(move |c| {
            let call = c
                .query_row(
                    "SELECT id, title, started_at, call_type, ended_at FROM calls WHERE id = ?1",
                    [&id],
                    |r| {
                        Ok((
                            CallRow { id: r.get(0)?, title: r.get(1)?, started_at: r.get(2)?, call_type: r.get(3)? },
                            r.get::<_, Option<i64>>(4)?,
                        ))
                    },
                )
                .ok();
            let ids = json!([id]).to_string();
            let obs = observations(c, &ids)?;
            let usage: (f64, i64, i64) = c.query_row(
                "SELECT COALESCE(SUM(cost_usd), 0), COALESCE(SUM(tokens_in), 0), COALESCE(SUM(tokens_out), 0) \
                 FROM llm_runs WHERE call_id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let mut q = c.prepare(
                "SELECT c.tick_id, c.title, c.agent_id, a.name, a.badge, c.shown_at - c.created_at \
                 FROM cards c LEFT JOIN agents a ON a.id = c.agent_id WHERE c.call_id = ?1 AND c.tick_id IS NOT NULL \
                 ORDER BY c.created_at",
            )?;
            let cards = q
                .query_map([&id], |r| {
                    Ok(CardPerf {
                        tick_id: TickId::new(r.get::<_, String>(0)?),
                        title: r.get(1)?,
                        agent: r.get::<_, Option<String>>(3)?.map(|name| AgentRef {
                            id: AgentId::new(r.get::<_, String>(2).unwrap_or_default()),
                            name,
                            badge: r.get::<_, Option<String>>(4).ok().flatten().unwrap_or_default(),
                        }),
                        shown_after_ms: r.get::<_, Option<i64>>(5)?.map(|ms| DurationMs(ms.max(0) as u32)),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((call, obs, usage, cards))
        })?;
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-read
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-request
        let Some((call, ended_at)) = call else {
            return Err(CoreError::new(ErrorCode::NotFound, "no such call"));
        };
        let (near, over) = {
            let s = crate::lock(&self.settings);
            (
                f64::from(s.performance.near_pct),
                f64::from(s.performance.over_pct),
            )
        };
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-ticks
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-stages
        let mut ticks: Vec<TickTiming> = Vec::new();
        let mut at: BTreeMap<&str, usize> = BTreeMap::new();
        for o in obs
            .iter()
            .filter(|o| o.name == "tick_stage" || o.name == "tick_outcome")
        {
            let Some(t) = o.tick.as_deref() else { continue };
            let i = *at.entry(t).or_insert_with(|| {
                ticks.push(TickTiming {
                    tick_id: TickId::new(t.to_string()),
                    llm_run_id: None,
                    at_ms: OffsetMs((o.ts - call.started_at).max(0) as u32),
                    trigger: "tick".into(),
                    stages: vec![],
                    late: false,
                    dropped: false,
                    number: Some(ticks.len() as u32 + 1),
                    total_ms: Some(DurationMs(0)),
                    outcome: None,
                });
                ticks.len() - 1
            });
            let tick = &mut ticks[i];
            if o.name == "tick_outcome" {
                tick.late = o.stage == "late";
                tick.dropped = o.stage == "dropped";
                tick.outcome = Some(match o.stage.as_str() {
                    "late" => TickOutcome::Late,
                    "dropped" => TickOutcome::Dropped,
                    "complete" => TickOutcome::Shown,
                    _ => TickOutcome::Failed,
                });
            } else {
                let budget = STAGES.iter().find(|s| s.0 == o.stage).map_or(0.0, |s| s.2);
                tick.llm_run_id = tick
                    .llm_run_id
                    .take()
                    .or_else(|| o.run.clone().map(LlmRunId::new));
                tick.stages.push(StageTiming {
                    stage: stage_name(&o.stage).into(),
                    ms: DurationMs(o.value as u32),
                    budget_ms: DurationMs(budget as u32),
                    state: if budget > 0.0 {
                        level(Some(o.value), budget, near, over)
                    } else {
                        BudgetLevelState::NotEnoughData
                    },
                });
                tick.total_ms = Some(DurationMs(
                    tick.total_ms.map_or(0, |d| d.0) + o.value as u32,
                ));
            }
        }
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-stages
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-ticks
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-usage
        let dropout = obs
            .iter()
            .rev()
            .find(|o| o.name == "dropout")
            .map_or(0, |o| o.value as u32);
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-usage
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-return
        Ok(CallPerf {
            duration_ms: ended_at.map(|e| DurationMs((e - call.started_at).max(0) as u32)),
            call: call.view(),
            ticks,
            dropout_ms: DurationMs(dropout),
            cost_usd: usage.0 as f32,
            tokens_in: usage.1 as u32,
            tokens_out: usage.2 as u32,
            cards,
        })
        // @cpt-end:cpt-noter-flow-core-metrics-performance-call:p1:inst-call-return
    }

    /// The nightly roll-up: p50 and p95 per day, stage, component and agent from the raw rows,
    /// replacing the affected days in one transaction (a retry of the same window adds nothing).
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-quantiles
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-write
    pub(crate) fn roll_up_metrics(&self) -> Result<u32, CoreError> {
        let keep = i64::from(crate::lock(&self.settings).performance.retention_days);
        let since = self.deps.clock.now().0 - keep * DAY_MS;
        let raw: Vec<(String, String, String, String, String, f64)> = self.store().read(move |c| {
            let mut q = c.prepare(
                "SELECT strftime('%Y-%m-%d', ts / 1000, 'unixepoch'), name, stage, component, COALESCE(agent_id, ''), value \
                 FROM metrics WHERE ts >= ?1 AND name IN ('tick_stage', 'lag', 'card_shown', 'outputs_ready', 'search_latency')",
            )?;
            let rows = q.query_map([since], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?;
            rows.collect()
        })?;
        let mut groups: BTreeMap<(String, String, String, String, String), Vec<f64>> =
            BTreeMap::new();
        for (day, name, stage, component, agent, v) in raw {
            groups
                .entry((day, name, stage, component, agent))
                .or_default()
                .push(v);
        }
        let days: Vec<String> = {
            let mut d: Vec<String> = groups.keys().map(|k| k.0.clone()).collect();
            d.dedup();
            d
        };
        let rows: Vec<Insert> = groups
            .iter()
            .map(|((day, name, stage, component, agent), v)| Insert {
                table: "metric_rollups",
                values: vec![
                    ("day", json!(day)),
                    ("name", json!(name)),
                    ("stage", json!(stage)),
                    ("component", json!(component)),
                    ("agent_id", json!(agent)),
                    ("p50", json!(quantile(v, 0.5))),
                    ("p95", json!(quantile(v, 0.95))),
                    ("count", json!(v.len())),
                ],
            })
            .collect();
        let n = rows.len() as u32;
        self.store().replace_rollups(days, rows)?;
        Ok(n)
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-write
    // @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-quantiles

    // @cpt-dod:cpt-noter-dod-core-metrics-performance-brief-tests:p1
    // @cpt-flow:cpt-noter-flow-core-metrics-performance-brief:p1
    pub(crate) async fn perf_brief_of(&self, args: BriefArgs) -> Result<BriefResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-call
        // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-build
        let overview = self.overview_of(&PerfOverviewArgs {
            period: args.period,
            call_type: args.call_type.clone(),
        })?;
        let mut markdown = brief_markdown(&args, &overview);
        let ids = json!(self
            .perf_calls(args.period, args.call_type.as_ref())?
            .iter()
            .map(|c| c.id.clone())
            .collect::<Vec<_>>())
        .to_string();
        let notes = self.store().read(move |c| crate::quality::notes(c, &ids))?;
        if !notes.is_empty() {
            markdown.push_str(&format!("\n## Quality and usage\n\n{notes}"));
        }
        // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-build
        // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-call
        match args.action {
            BriefAction::Preview => Ok(BriefResult {
                path: String::new(),
                markdown: Some(markdown),
                opened_with: None,
            }),
            // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-save
            BriefAction::SaveFile => {
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-panel
                let Some(path) = self
                    .deps
                    .native_ops
                    .save_panel("noter-performance-brief.md", SaveKind::Markdown)
                    .await
                else {
                    return Err(CoreError::new(
                        ErrorCode::Cancelled,
                        "the save panel was cancelled",
                    ));
                };
                // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-panel
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-file
                crate::util::write_private(&path, markdown.as_bytes())?;
                Ok(BriefResult {
                    path: path.to_string_lossy().into_owned(),
                    markdown: None,
                    opened_with: None,
                })
                // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-file
            }
            // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-save
            // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-open
            BriefAction::OpenIn { target } => {
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-repo
                let repo = self
                    .list_repos()?
                    .mappings
                    .into_iter()
                    .find(|m| m.key.eq_ignore_ascii_case(NOTER_REPO))
                    .ok_or_else(|| {
                        CoreError::new(ErrorCode::RepoNotMapped, "no Noter repository mapped")
                    })?;
                if !std::path::Path::new(&repo.local_path).is_dir() {
                    return Err(CoreError::new(
                        ErrorCode::RepoPathMissing,
                        "the mapped folder is gone",
                    ));
                }
                // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-repo
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-launch
                let file = self.data_dir.join("briefs").join("performance-brief.md");
                crate::util::write_private(&file, markdown.as_bytes())?;
                let plan = self.deps.native_ops.launch_plan(target);
                let req = crate::LaunchRequest {
                    target,
                    cwd: repo.local_path.clone().into(),
                    prompt_file: file.clone(),
                };
                let ops = &self.deps.native_ops;
                let used = noter_handoff::launch(&plan, |p| ops.launch(p, &req))
                    .await
                    .map_err(|code| CoreError::new(code, "the tool did not open"))?;
                // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-launch
                // @cpt-begin:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-return
                Ok(BriefResult {
                    path: file.to_string_lossy().into_owned(),
                    markdown: None,
                    opened_with: Some(used),
                })
                // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-return
            } // @cpt-end:cpt-noter-flow-core-metrics-performance-brief:p1:inst-brief-open
        }
    }
}

/// The improvement brief: a mini-PRD grounded in the measured misses, never a model run.
// @cpt-algo:cpt-noter-algo-core-metrics-performance-brief:p1
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-scope
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-metrics
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-values
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-evidence
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-proposal
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-none
// @cpt-begin:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-return
fn brief_markdown(args: &BriefArgs, o: &PerfOverview) -> String {
    let period = match args.period {
        PerfPeriod::LastCall => "the last call",
        PerfPeriod::Days7 => "the last 7 days",
        PerfPeriod::Days30 => "the last 30 days",
    };
    let kind = args
        .call_type
        .as_ref()
        .map_or("all call types".to_string(), |t| t.0.clone());
    let n = o.calls_measured;
    let mut md = format!(
        "# Noter performance brief\n\nPeriod: {period}. Call type: {kind}. Measured: {n} call{}.\n\n",
        if n == 1 { "" } else { "s" }
    );
    if o.roll_up_failed {
        md.push_str(
            "> The last nightly roll-up failed; the figures below are the last valid ones.\n\n",
        );
    }
    let mut off = false;
    for t in o
        .tiles
        .iter()
        .filter(|t| matches!(t.state, BudgetLevelState::Near | BudgetLevelState::Over))
    {
        off = true;
        md.push_str(&format!(
            "## {} ({})\n\n- Target: {} {}; actual p95: {} {}; state: {:?}.\n",
            t.label,
            t.metric,
            t.target,
            t.unit,
            t.p95.map_or("n/a".into(), |p| {
                // Seconds and minutes read with one decimal, percents as whole numbers (DESIGN 8082).
                if t.unit == "%" {
                    format!("{p:.0}")
                } else {
                    format!("{p:.1}")
                }
            }),
            t.unit,
            t.state
        ));
        if !t.trend.is_empty() {
            let direction = match t.trend_word {
                Some(TrendWord::Better) => "better",
                Some(TrendWord::Steady) => "steady",
                Some(TrendWord::Worse) => "worse",
                None => "no direction yet (needs 4 calls)",
            };
            let values: Vec<String> = t.trend.iter().map(|v| format!("{v:.1}")).collect();
            md.push_str(&format!(
                "- Trend: {direction}; p95 per call, oldest first: {} {}.\n",
                values.join(", "),
                t.unit
            ));
        }
        for b in o
            .bottlenecks
            .iter()
            .filter(|b| b.metrics.contains(&t.metric))
        {
            let calls: Vec<&str> = b.example_calls.iter().map(|c| c.id.as_str()).collect();
            md.push_str(&format!(
                "- Bottleneck: stage {} ({}), over budget {} time(s), near {}; example calls: {}.\n",
                b.stage,
                b.component,
                b.over,
                b.near,
                if calls.is_empty() { "none".into() } else { calls.join(", ") }
            ));
            if let Some(c) = b.cause {
                md.push_str(&format!("- Cause: {}\n", cause_text(c)));
            }
            md.push_str(&format!(
                "- Proposed change (not a measured result): reduce time in {} so the p95 reaches the target.\n",
                b.stage
            ));
        }
        md.push('\n');
    }
    // A stage over its budget is a miss even when its headline tile has too few calls to judge.
    let judged: Vec<&str> = o
        .tiles
        .iter()
        .filter(|t| matches!(t.state, BudgetLevelState::Near | BudgetLevelState::Over))
        .map(|t| t.metric.as_str())
        .collect();
    for b in o
        .bottlenecks
        .iter()
        .filter(|b| !b.metrics.iter().any(|m| judged.contains(&m.as_str())))
    {
        off = true;
        let cause = b
            .cause
            .map_or(String::new(), |c| format!("- Cause: {}\n", cause_text(c)));
        md.push_str(&format!(
            "## Stage {} ({})\n\n- Over budget {} time(s), near {}.\n{cause}- Proposed change (not a measured result): reduce time in {}.\n\n",
            b.stage, b.component, b.over, b.near, b.stage
        ));
    }
    if !off {
        md.push_str(&format!(
            "Nothing is off target in the {n} measured call{}.\n",
            if n == 1 { "" } else { "s" }
        ));
    }
    md
}
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-return
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-none
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-proposal
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-evidence
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-values
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-metrics
// @cpt-end:cpt-noter-algo-core-metrics-performance-brief:p1:inst-build-scope

struct RollUp(Weak<Core>);

impl JobHandler for RollUp {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            ctx.checkpoint().await?;
            // @cpt-begin:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-nightly
            let c = core.clone();
            let groups = tokio::task::spawn_blocking(move || c.roll_up_metrics())
                .await
                .map_err(|e| Stop::Failed(internal(e)))?
                .map_err(Stop::Failed)?;
            ctx.commit_batch(
                vec![],
                vec![CountEntry {
                    label: "groups rolled up".into(),
                    n: groups,
                }],
                Some(0.9),
            )
            .await
            // @cpt-end:cpt-noter-algo-core-metrics-performance-overview:p1:inst-overview-nightly
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::MetricsRollUp,
        Arc::new(RollUp(Arc::downgrade(core))),
    );
}

#[allow(dead_code)]
fn _ctx(_: &CommandCtx) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unclassified_cause_says_so() {
        assert_eq!(cause_text(BottleneckCause::Other), "Cause not classified");
    }
}
