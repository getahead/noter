//! Performance page (stability: draft).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::HandoffTarget;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PerfPeriod {
    LastCall,
    Days7,
    Days30,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BudgetLevelState {
    Ok,
    Near,
    Over,
    NotEnoughData,
}

/// Headline tiles from PRD › Success metrics (PM-52): the UI sets no target of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct MetricTile {
    /// "hypothesis_lag", "answer_card", "confirmed_lag", "outputs_ready_cloud",
    /// "calls_without_dropouts", "cloud_requests_logged".
    pub metric: String,
    pub label: String,
    pub unit: String,
    /// The p95 in `unit` for a latency; for a rate tile (`higher_is_better`) a fraction from 0 to 1
    /// (the UI shows whole percents).
    pub p95: Option<f32>,
    /// In the same unit as `p95`: seconds or minutes for a latency, a fraction from 0 to 1 for a rate.
    pub target: f32,
    /// Release blocker metric.
    pub blocker: bool,
    pub state: BudgetLevelState,
    /// Last 20 calls, oldest first.
    pub trend: Vec<f32>,
    /// The median, next to the p95.
    #[serde(default)]
    #[specta(optional)]
    pub p50: Option<f32>,
    /// A higher value is better (calls without dropouts); false for lags and costs.
    #[serde(default)]
    #[specta(optional)]
    pub higher_is_better: bool,
    /// How many more calls the tile needs before it shows a value (0 when it has enough).
    #[serde(default)]
    #[specta(optional)]
    pub calls_needed: u32,
    /// The trend as a word, when there are enough calls.
    #[serde(default)]
    #[specta(optional)]
    pub trend_word: Option<TrendWord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrendWord {
    Better,
    Steady,
    Worse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct Bottleneck {
    /// "signals", "retrieval", "first_token", "full_card", "merge", "confirmed_text", ...
    pub stage: String,
    pub component: String,
    pub agent: Option<AgentRef>,
    pub over: u32,
    pub near: u32,
    pub example_calls: Vec<CallRef>,
    /// The tiles (`MetricTile.metric`) this bottleneck holds back.
    #[serde(default)]
    #[specta(optional)]
    pub metrics: Vec<String>,
    /// The cause as a code; the UI writes the explanation and the suggestion.
    #[serde(default)]
    #[specta(optional)]
    pub cause: Option<BottleneckCause>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BottleneckCause {
    SlowSignals,
    SlowRetrieval,
    SlowFirstToken,
    SlowFullCard,
    SlowMerge,
    SlowConfirmedText,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct PerfOverviewArgs {
    pub period: PerfPeriod,
    #[serde(default)]
    pub call_type: Option<CallTypeId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct PerfOverview {
    pub tiles: Vec<MetricTile>,
    pub bottlenecks: Vec<Bottleneck>,
    pub calls_measured: u32,
    pub roll_up_failed: bool,
    /// p50 and p95 per stage against its budget.
    #[serde(default)]
    #[specta(optional)]
    pub stages: Vec<StageStat>,
    /// Quality and usage rates (corrections, citations, proposals accepted).
    #[serde(default)]
    #[specta(optional)]
    pub quality: Vec<QualityRate>,
    /// Cost of runs on API keys over the period; own-account runs are not priced.
    #[serde(default)]
    #[specta(optional)]
    pub cost_usd: Option<f32>,
    /// The machine the numbers were measured on.
    #[serde(default)]
    #[specta(optional)]
    pub machine: Option<MachineProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct StageStat {
    pub stage: String,
    pub p50_ms: Option<DurationMs>,
    pub p95_ms: Option<DurationMs>,
    pub budget_ms: DurationMs,
    pub state: BudgetLevelState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct QualityRate {
    /// "corrections", "reopened", "proposals_accepted", "citations_accepted", "prompt_use".
    pub metric: String,
    /// A fraction from 0 to 1 (the UI shows whole percents); `None` while there is nothing to
    /// divide by.
    pub rate: Option<f32>,
    pub calls: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct MachineProfile {
    pub chip: String,
    pub memory_gb: u32,
    pub os_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct StageTiming {
    pub stage: String,
    pub ms: DurationMs,
    pub budget_ms: DurationMs,
    pub state: BudgetLevelState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct TickTiming {
    pub tick_id: TickId,
    /// The LLM run of this tick, when one ran.
    pub llm_run_id: Option<LlmRunId>,
    pub at_ms: OffsetMs,
    pub trigger: String,
    pub stages: Vec<StageTiming>,
    pub late: bool,
    pub dropped: bool,
    /// The tick's number in the call (1-based), as the table shows it.
    #[serde(default)]
    #[specta(optional)]
    pub number: Option<u32>,
    /// All its stages together.
    #[serde(default)]
    #[specta(optional)]
    pub total_ms: Option<DurationMs>,
    #[serde(default)]
    #[specta(optional)]
    pub outcome: Option<TickOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TickOutcome {
    Shown,
    Late,
    Dropped,
    Failed,
}

/// One card of the call and when it reached the screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct CardPerf {
    pub tick_id: TickId,
    pub title: String,
    pub agent: Option<AgentRef>,
    /// From the trigger to the card painted; `None` when it was never shown.
    pub shown_after_ms: Option<DurationMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct CallPerf {
    pub call: CallRef,
    /// How long the call ran (the header of the call view).
    #[serde(default)]
    #[specta(optional)]
    pub duration_ms: Option<DurationMs>,
    pub ticks: Vec<TickTiming>,
    /// Total length of dropouts (gaps with reason `interrupted`, `engine_restart`,
    /// `device_changed` or `stalled` longer than 2 s).
    pub dropout_ms: DurationMs,
    /// Cost of runs on API keys only; runs on the user's own account are not priced.
    pub cost_usd: f32,
    pub tokens_in: u32,
    pub tokens_out: u32,
    /// The cards column of the tick table.
    #[serde(default)]
    #[specta(optional)]
    pub cards: Vec<CardPerf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BriefAction {
    SaveFile,
    OpenIn {
        target: HandoffTarget,
    },
    /// Build the brief and return it as Markdown in `BriefResult.markdown`; nothing is saved.
    Preview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BriefArgs {
    pub period: PerfPeriod,
    #[serde(default)]
    pub call_type: Option<CallTypeId>,
    pub action: BriefAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BriefResult {
    /// Empty for `Preview`.
    pub path: String,
    /// The brief as Markdown, for `Preview` (and Copy).
    #[serde(default)]
    #[specta(optional)]
    pub markdown: Option<String>,
    pub opened_with: Option<crate::model::LaunchPath>,
}
