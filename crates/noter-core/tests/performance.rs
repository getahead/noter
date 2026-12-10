//! FEATURE cpt-noter-feature-core-metrics-performance, read half: the nightly roll-up, `perf_overview`,
//! `perf_call` and `perf_brief` over measurements seeded as the recorder writes them.

#[path = "common/events.rs"]
mod events;
#[path = "common/test_support.rs"]
mod test_support;

use std::sync::Arc;

use events::Events;
use noter_core::{testing, Core, CoreDeps};
use noter_db::{ChangeMeta, Insert, Mutation};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};
use test_support::FixedClock;

const NOW: i64 = 1_793_404_800_000;
const DAY: i64 = 86_400_000;

struct Rig {
    core: Arc<Core>,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    Rig { core, _dir: dir }
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

fn meta() -> ChangeMeta {
    ChangeMeta {
        actor: Actor::You,
        summary: "seed".into(),
        reason: "seed".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: true,
        surface: None,
    }
}

impl Rig {
    fn call(&self, id: &str, started_at: i64) {
        let row = Mutation {
            entity_type: "call",
            table: "calls",
            id: id.into(),
            base_rev: None,
            bump_rev: true,
            values: vec![
                ("started_at", json!(started_at)),
                ("ended_at", json!(started_at + 3_600_000)),
                ("title", json!(format!("Call {id}"))),
                ("call_type", json!("planning")),
                ("status", json!("ready")),
                ("mode_used", json!("cloud_redacted")),
            ],
        };
        self.core.store().write(row, meta()).unwrap();
    }

    fn metric(&self, call: &str, ts: i64, name: &str, stage: &str, value: f64, tick: Option<&str>) {
        let row = Insert {
            table: "metrics",
            values: vec![
                ("id", json!(format!("met_{}", ulid::Ulid::generate()))),
                ("ts", json!(ts)),
                ("call_id", json!(call)),
                ("name", json!(name)),
                ("stage", json!(stage)),
                ("component", json!("copilot")),
                ("value", json!(value)),
                ("unit", json!("ms")),
                ("tick_id", tick.map_or(Value::Null, |t| json!(t))),
            ],
        };
        self.core.store().insert_batch(vec![row]).unwrap();
    }

    async fn overview(&self, period: PerfPeriod) -> PerfOverview {
        let args = PerfOverviewArgs {
            period,
            call_type: None,
        };
        self.core.perf_overview(&main_window(), args).await.unwrap()
    }
}

fn tile<'a>(o: &'a PerfOverview, metric: &str) -> &'a MetricTile {
    o.tiles.iter().find(|t| t.metric == metric).unwrap()
}

#[tokio::test(start_paused = true)]
async fn an_empty_period_is_not_enough_data_never_a_healthy_zero() {
    let r = rig();
    let o = r.overview(PerfPeriod::Days7).await;
    assert_eq!(o.calls_measured, 0);
    assert_eq!(o.tiles.len(), 6);
    for t in &o.tiles {
        assert_eq!(t.state, BudgetLevelState::NotEnoughData, "{}", t.metric);
        assert_eq!(t.p95, None);
    }
    assert!(o.bottlenecks.is_empty());
    assert!(!o.roll_up_failed);
    let bad = PerfOverviewArgs {
        period: PerfPeriod::Days7,
        call_type: Some(CallTypeId("no_such_type".into())),
    };
    let err = r.core.perf_overview(&main_window(), bad).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[tokio::test(start_paused = true)]
async fn a_stage_is_over_above_105_percent_near_above_90_and_ranked_with_example_calls() {
    let r = rig();
    // first_token budget 1500 ms: 1576 over, 1575 (exactly 105%) near, 1351 near, 1350 (90%) ok.
    for (i, ms) in [1576.0, 1575.0, 1351.0, 1350.0].into_iter().enumerate() {
        let call = format!("call_{i}");
        r.call(&call, NOW - DAY * (i as i64 + 1));
        r.metric(
            &call,
            NOW - DAY * (i as i64 + 1),
            "tick_stage",
            "first_token",
            ms,
            Some("tick_a"),
        );
    }
    let o = r.overview(PerfPeriod::Days7).await;
    assert_eq!(o.calls_measured, 4);
    let stage = o.stages.iter().find(|s| s.stage == "first_token").unwrap();
    assert_eq!(stage.budget_ms, DurationMs(1500));
    assert_eq!(stage.state, BudgetLevelState::Over);
    let b = o
        .bottlenecks
        .iter()
        .find(|b| b.stage == "first_token")
        .unwrap();
    assert_eq!((b.over, b.near), (1, 2));
    assert_eq!(
        b.example_calls.first().map(|c| c.id.as_str()),
        Some("call_0")
    );
    assert_eq!(b.cause, Some(BottleneckCause::SlowFirstToken));
}

#[tokio::test(start_paused = true)]
async fn the_answer_card_tile_reads_p95_against_nine_seconds_and_a_dropout_is_a_blocker() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    // One tick: its stages plus its paint make 9.8 s.
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "signals",
        300.0,
        Some("tick_1"),
    );
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "first_token",
        1500.0,
        Some("tick_1"),
    );
    r.metric(
        "call_a",
        NOW - DAY,
        "card_shown",
        "shown",
        8_000.0,
        Some("tick_1"),
    );
    r.metric("call_a", NOW - DAY, "dropout", "capture", 3_000.0, None);
    let o = r.overview(PerfPeriod::Days7).await;
    let t = tile(&o, "answer_card");
    assert!((t.p95.unwrap() - 9.8).abs() < 1e-3, "{:?}", t.p95);
    assert_eq!(t.target, 9.0);
    assert_eq!(t.state, BudgetLevelState::Over);
    assert_eq!(t.calls_needed, 2);
    let d = tile(&o, "calls_without_dropouts");
    assert!(d.blocker && d.higher_is_better);
    assert_eq!(
        d.state,
        BudgetLevelState::Over,
        "0 of the calls without dropouts"
    );
}

#[tokio::test(start_paused = true)]
async fn a_period_and_last_call_choose_their_calls() {
    let r = rig();
    r.call("call_old", NOW - DAY * 20);
    r.call("call_new", NOW - DAY);
    r.metric("call_old", NOW - DAY * 20, "lag", "hypothesis", 500.0, None);
    r.metric("call_new", NOW - DAY, "lag", "hypothesis", 3_000.0, None);
    assert_eq!(r.overview(PerfPeriod::Days7).await.calls_measured, 1);
    assert_eq!(r.overview(PerfPeriod::Days30).await.calls_measured, 2);
    let last = r.overview(PerfPeriod::LastCall).await;
    assert_eq!(last.calls_measured, 1);
    assert_eq!(tile(&last, "hypothesis_lag").p95, Some(3.0));
    assert!(
        tile(&last, "hypothesis_lag").trend.is_empty(),
        "no multi-call trend for Last Call"
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_view_lists_every_tick_with_its_outcome_and_never_invents_one() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    r.call("call_old", NOW - DAY * 2);
    r.metric(
        "call_a",
        NOW - DAY + 5_000,
        "tick_stage",
        "signals",
        200.0,
        Some("tick_1"),
    );
    r.metric(
        "call_a",
        NOW - DAY + 5_000,
        "tick_outcome",
        "late",
        1.0,
        Some("tick_1"),
    );
    r.metric(
        "call_a",
        NOW - DAY + 9_000,
        "tick_stage",
        "signals",
        100.0,
        Some("tick_2"),
    );
    r.metric(
        "call_a",
        NOW - DAY + 9_000,
        "tick_outcome",
        "complete",
        1.0,
        Some("tick_2"),
    );
    r.metric("call_a", NOW - DAY, "dropout", "capture", 4_000.0, None);
    let perf = r
        .core
        .perf_call(
            &main_window(),
            CallIdArgs {
                call_id: CallId::new("call_a"),
            },
        )
        .await
        .unwrap();
    assert_eq!(perf.ticks.len(), 2);
    assert_eq!(perf.ticks[0].outcome, Some(TickOutcome::Late));
    assert!(perf.ticks[0].late);
    assert_eq!(perf.ticks[1].outcome, Some(TickOutcome::Shown));
    assert_eq!(perf.ticks[1].number, Some(2));
    assert_eq!(perf.dropout_ms, DurationMs(4_000));
    let old = r
        .core
        .perf_call(
            &main_window(),
            CallIdArgs {
                call_id: CallId::new("call_old"),
            },
        )
        .await
        .unwrap();
    assert!(
        old.ticks.is_empty(),
        "a call recorded before metrics has no ticks"
    );
    let missing = r
        .core
        .perf_call(
            &main_window(),
            CallIdArgs {
                call_id: CallId::new("call_nope"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
}

#[tokio::test(start_paused = true)]
async fn a_rollup_takes_quantiles_from_raw_rows_and_a_retry_does_not_double_count() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    // Day one has 4 observations, day two has 1: unequal sizes, quantiles from the raw rows.
    for ms in [100.0, 200.0, 300.0, 400.0] {
        r.metric(
            "call_a",
            NOW - DAY,
            "tick_stage",
            "signals",
            ms,
            Some("tick_1"),
        );
    }
    r.metric(
        "call_a",
        NOW - DAY * 2,
        "tick_stage",
        "signals",
        900.0,
        Some("tick_0"),
    );
    testing::roll_up(&r.core).unwrap();
    testing::roll_up(&r.core).unwrap();
    let rows: Vec<(String, f64, f64, i64)> = r
        .core
        .store()
        .read(|c| {
            let mut q = c.prepare(
                "SELECT day, p50, p95, count FROM metric_rollups WHERE stage = 'signals' ORDER BY day",
            )?;
            let rows = q.query_map([], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)))?;
            rows.collect()
        })
        .unwrap();
    assert_eq!(rows.len(), 2, "one row per day, not per run");
    assert_eq!((rows[1].1, rows[1].2, rows[1].3), (200.0, 400.0, 4));
    assert_eq!((rows[0].1, rows[0].2, rows[0].3), (900.0, 900.0, 1));
}

#[tokio::test(start_paused = true)]
async fn a_brief_previews_the_measured_misses_and_a_cancelled_save_writes_nothing() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "first_token",
        2_000.0,
        Some("tick_1"),
    );
    let preview = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    let result = r.core.perf_brief(&main_window(), preview).await.unwrap();
    let md = result.markdown.expect("a preview returns the Markdown");
    assert!(result.path.is_empty() && result.opened_with.is_none());
    assert!(md.contains("first_token") && md.contains("1 call"), "{md}");
    let save = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::SaveFile,
    };
    let err = r.core.perf_brief(&main_window(), save).await.unwrap_err();
    assert_eq!(
        err.code,
        ErrorCode::Cancelled,
        "the default save panel cancels"
    );
    let open = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::OpenIn {
            target: HandoffTarget::ClaudeCode,
        },
    };
    let err = r.core.perf_brief(&main_window(), open).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RepoNotMapped);
}
