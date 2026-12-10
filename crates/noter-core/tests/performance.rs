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

// ---- P-2: quality and usage rates (cpt-noter-algo-core-metrics-performance-quality) ----

impl Rig {
    fn insert(&self, table: &'static str, values: Vec<(&'static str, Value)>) {
        self.core
            .store()
            .insert_batch(vec![Insert { table, values }])
            .unwrap();
    }

    fn segment(&self, id: &str, call: &str, corrected: bool) {
        self.insert(
            "segments",
            vec![
                ("id", json!(id)),
                ("call_id", json!(call)),
                ("channel", json!("sys")),
                ("t0_ms", json!(0)),
                ("t1_ms", json!(1000)),
                ("text", json!("t")),
                ("text_norm", json!("t")),
                ("pass", json!("live")),
                (
                    "corrections",
                    json!(if corrected {
                        r#"[{"from":"a","to":"b"}]"#
                    } else {
                        "[]"
                    }),
                ),
            ],
        );
    }

    fn item(&self, id: &str, call: &str, status: &str) {
        self.insert(
            "items",
            vec![
                ("id", json!(id)),
                ("rev", json!(1)),
                ("call_id", json!(call)),
                ("kind", json!("action_item")),
                ("text", json!("do it")),
                ("lang", json!("en")),
                ("status", json!(status)),
                ("review_state", json!("accepted")),
                ("created_by", json!("llm")),
            ],
        );
    }

    fn change(
        &self,
        (entity, id): (&str, &str),
        ts: i64,
        (reason, status): (&str, &str),
        (kind, batch): (Option<&str>, &str),
    ) {
        self.insert(
            "changes",
            vec![
                ("id", json!(format!("chg_{}", ulid::Ulid::generate()))),
                ("ts", json!(ts)),
                ("actor", json!("you")),
                ("entity_type", json!(entity)),
                ("entity_id", json!(id)),
                ("summary", json!("s")),
                ("reason", json!(reason)),
                ("status", json!(status)),
                ("proposal_kind", kind.map_or(Value::Null, |k| json!(k))),
                ("batch_id", json!(batch)),
            ],
        );
    }

    fn prompt(&self, id: &str, item: &str, n: u32, kind: &str) {
        self.insert(
            "prompt_versions",
            vec![
                ("id", json!(id)),
                ("item_id", json!(item)),
                ("n", json!(n)),
                ("kind", json!(kind)),
                ("body_md", json!("b")),
                ("file_path", json!(format!("{id}.md"))),
            ],
        );
    }

    fn thread(&self, id: &str) {
        self.insert(
            "ask_threads",
            vec![
                ("id", json!(id)),
                ("title", json!("t")),
                ("scope", json!("{}")),
                ("updated_at", json!(NOW - DAY)),
            ],
        );
    }

    fn turn(&self, id: &str, rating: Option<&str>, citations: &str) {
        self.insert(
            "ask_turns",
            vec![
                ("id", json!(id)),
                ("thread_id", json!("t1")),
                ("question", json!("q")),
                ("answer_md", json!("a")),
                ("citations", json!(citations)),
                ("found", json!(1)),
                ("asked_at", json!(NOW - DAY)),
                ("rating", rating.map_or(Value::Null, |x| json!(x))),
            ],
        );
    }

    fn run(&self, id: &str, call: &str, runtime: &str, cost: Option<f64>) {
        self.insert(
            "llm_runs",
            vec![
                ("id", json!(id)),
                ("adapter", json!("a")),
                ("runtime_choice", json!(runtime)),
                ("model", json!("m")),
                ("skill", json!("s")),
                ("skill_version", json!("1")),
                ("call_id", json!(call)),
                ("prompt_hash", json!("h")),
                ("cost_usd", cost.map_or(Value::Null, |c| json!(c))),
            ],
        );
    }
}

fn rate<'a>(o: &'a PerfOverview, metric: &str) -> &'a QualityRate {
    o.quality.iter().find(|q| q.metric == metric).unwrap()
}

#[tokio::test]
async fn without_data_every_rate_is_unavailable_not_zero() {
    let r = rig();
    r.call("c1", NOW - DAY);
    let o = r.overview(PerfPeriod::Days7).await;
    let names: Vec<&str> = o.quality.iter().map(|q| q.metric.as_str()).collect();
    assert_eq!(
        names,
        [
            "corrections",
            "reopened",
            "proposals_accepted",
            "citations_accepted",
            "prompt_use"
        ]
    );
    assert!(o.quality.iter().all(|q| q.rate.is_none() && q.calls == 0));
    assert!(o.cost_usd.is_none());
}

#[tokio::test]
async fn corrections_are_the_corrected_share_of_confirmed_segments() {
    let r = rig();
    r.call("c1", NOW - DAY);
    for (i, corrected) in [true, false, false, false].into_iter().enumerate() {
        r.segment(&format!("s{i}"), "c1", corrected);
    }
    let q = rate(&r.overview(PerfPeriod::Days7).await, "corrections").clone();
    assert_eq!((q.rate, q.calls), (Some(0.25), 1));
}

#[tokio::test]
async fn a_reopen_counts_only_inside_one_week_of_a_tick_and_only_after_the_window_closed() {
    let r = rig();
    r.call("c1", NOW - 20 * DAY);
    for id in ["a", "b", "c", "d"] {
        r.item(id, "c1", "open");
        r.change(
            ("item", id),
            NOW - 10 * DAY,
            ("item_set_done", "applied"),
            (None, &format!("t{id}")),
        );
    }
    // b reopened on day 2 (counts), c reopened on day 9 (past the week: a later change of mind).
    r.change(
        ("item", "b"),
        NOW - 8 * DAY,
        ("item_reopen", "applied"),
        (None, "rb"),
    );
    r.change(
        ("item", "c"),
        NOW - DAY,
        ("item_reopen", "applied"),
        (None, "rc"),
    );
    // d was ticked 6 days ago: still inside its observation window, so it is not in the rate.
    r.change(
        ("item", "d"),
        NOW - 6 * DAY,
        ("item_set_done", "applied"),
        (None, "td2"),
    );
    // d's first tick is the 10-day one; only the newest tick is judged.
    let q = rate(&r.overview(PerfPeriod::Days30).await, "reopened").clone();
    assert_eq!(
        q.rate,
        Some(1.0 / 3.0),
        "a, b, c are judged; d's latest tick is 6 days old"
    );
    assert_eq!(q.calls, 1);
}

#[tokio::test]
async fn proposals_and_prompt_use_count_decisions_and_unedited_versions() {
    let r = rig();
    r.call("c1", NOW - DAY);
    r.change(
        ("segment", "x"),
        NOW - DAY,
        ("p", "applied"),
        (Some("apply_term"), "p1"),
    );
    r.change(
        ("segment", "y"),
        NOW - DAY,
        ("p", "applied"),
        (Some("apply_term"), "p1"),
    ); // same batch: one
    r.change(
        ("segment", "z"),
        NOW - DAY,
        ("p", "rejected"),
        (Some("apply_term"), "p2"),
    );
    r.change(
        ("segment", "w"),
        NOW - DAY,
        ("p", "proposed"),
        (Some("apply_term"), "p3"),
    ); // undecided
    r.item("i1", "c1", "handed_off");
    r.item("i2", "c1", "handed_off");
    r.prompt("pv1", "i1", 1, "generated");
    r.prompt("pv2", "i2", 1, "generated");
    r.prompt("pv3", "i2", 2, "user_edit");
    let o = r.overview(PerfPeriod::Days7).await;
    assert_eq!(rate(&o, "proposals_accepted").rate, Some(0.5));
    assert_eq!(rate(&o, "prompt_use").rate, Some(0.5));
    assert_eq!(
        rate(&o, "citations_accepted").rate,
        None,
        "no rated answer yet"
    );
    r.thread("t1");
    for (id, rating, cites) in [
        ("a1", Some("helpful"), "[{}]"),
        ("a2", Some("not_helpful"), "[{}]"),
        ("a3", None, "[{}]"),
        ("a4", Some("helpful"), "[]"),
    ] {
        r.turn(id, rating, cites);
    }
    let o = r.overview(PerfPeriod::Days7).await;
    assert_eq!(
        rate(&o, "citations_accepted").rate,
        Some(0.5),
        "unrated and uncited answers are no decision"
    );
}

#[tokio::test]
async fn cost_prices_api_key_runs_only_and_the_machine_comes_from_the_host() {
    let r = rig();
    r.call("c1", NOW - DAY);
    r.run("r1", "c1", "claude_api_key", Some(0.5));
    r.run("r2", "c1", "claude_account", Some(9.0)); // never priced
    let o = r.overview(PerfPeriod::Days7).await;
    assert_eq!(o.cost_usd, Some(0.5));
    assert_eq!(o.machine, None, "no host set one");

    let dir = tempfile::tempdir().unwrap();
    let mut deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    deps.machine = Some(MachineProfile {
        chip: "Apple M3".into(),
        memory_gb: 16,
        os_version: "15.1".into(),
    });
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    let args = PerfOverviewArgs {
        period: PerfPeriod::Days7,
        call_type: None,
    };
    let o = core.perf_overview(&main_window(), args).await.unwrap();
    assert_eq!(o.machine.unwrap().memory_gb, 16);
}

#[tokio::test]
async fn the_brief_lists_usage_by_runtime_with_api_key_prices_only() {
    let r = rig();
    r.call("c1", NOW - DAY);
    r.run("r1", "c1", "claude_api_key", Some(0.5));
    r.run("r2", "c1", "claude_account", Some(9.0));
    r.item("i1", "c1", "open");
    for (id, state, rating) in [("k1", "shown", Some("up")), ("k2", "dismissed", None)] {
        r.insert(
            "cards",
            vec![
                ("id", json!(id)),
                ("call_id", json!("c1")),
                ("agent_id", json!("ag1")),
                ("agent", json!("Scribe")),
                ("kind", json!("ask")),
                ("title", json!("t")),
                ("state", json!(state)),
                ("lang", json!("en")),
                ("created_at", json!(NOW)),
                ("rating", rating.map_or(Value::Null, |x| json!(x))),
            ],
        );
    }
    let args = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    let md = r
        .core
        .perf_brief(&main_window(), args)
        .await
        .unwrap()
        .markdown
        .unwrap();
    assert!(
        md.contains("Runs on claude_api_key: 1 (1 failed)") && md.contains("$0.50"),
        "{md}"
    );
    assert!(
        md.contains("Runs on claude_account: 1") && !md.contains("9.00"),
        "{md}"
    );
}

#[tokio::test(start_paused = true)]
async fn the_brief_prints_seconds_with_one_decimal_as_the_tile_does() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    for (stage, ms) in [("signals", 300.0), ("first_token", 1500.0)] {
        r.metric("call_a", NOW - DAY, "tick_stage", stage, ms, Some("tick_1"));
    }
    r.metric(
        "call_a",
        NOW - DAY,
        "card_shown",
        "shown",
        8_000.0,
        Some("tick_1"),
    );
    let args = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    let md = r
        .core
        .perf_brief(&main_window(), args)
        .await
        .unwrap()
        .markdown
        .unwrap();
    assert!(md.contains("actual p95: 9.8 s"), "{md}");
}

#[tokio::test(start_paused = true)]
async fn the_brief_names_the_cause_of_each_bottleneck_in_the_ui_words() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "first_token",
        4_400.0,
        Some("tick_1"),
    );
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "signals",
        900.0,
        Some("tick_1"),
    );
    let args = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    let md = r
        .core
        .perf_brief(&main_window(), args)
        .await
        .unwrap()
        .markdown
        .unwrap();
    assert!(
        md.contains("- Cause: Claude first token after session reset\n- Proposed change"),
        "{md}"
    );
    assert!(
        md.contains("- Cause: Signals above budget\n- Proposed change"),
        "{md}"
    );
    // The other four measured stages read in the UI's words too.
    let r = rig();
    r.call("call_b", NOW - DAY);
    for (stage, ms) in [
        ("retrieval", 300.0),
        ("validation", 2_000.0),
        ("merge", 500.0),
    ] {
        r.metric("call_b", NOW - DAY, "tick_stage", stage, ms, Some("tick_1"));
    }
    // Confirmed text is a lag row, not a tick stage.
    r.metric("call_b", NOW - DAY, "lag", "confirmed", 5_000.0, None);
    let args = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    let md = r
        .core
        .perf_brief(&main_window(), args)
        .await
        .unwrap()
        .markdown
        .unwrap();
    for cause in [
        "Retrieval above budget",
        "Full card streaming above budget",
        "Merge across agents above budget",
        "Confirmed text above budget",
    ] {
        assert!(md.contains(&format!("- Cause: {cause}\n")), "{md}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_brief_carries_the_trend_of_an_over_budget_tile_with_or_without_a_direction() {
    // Answer card per call = 1.8 s of stages plus the card's paint (the paint is the varying part).
    let seed = |r: &Rig, paints: &[f64]| {
        for (i, paint) in paints.iter().enumerate() {
            let id = format!("c{i}");
            let tick = format!("tick_{i}");
            let at = NOW - (paints.len() - i) as i64 * DAY / 2;
            r.call(&id, at);
            r.metric(&id, at, "tick_stage", "signals", 300.0, Some(tick.as_str()));
            r.metric(
                &id,
                at,
                "tick_stage",
                "first_token",
                1_500.0,
                Some(tick.as_str()),
            );
            r.metric(&id, at, "card_shown", "shown", *paint, Some(tick.as_str()));
        }
    };
    let preview = BriefArgs {
        period: PerfPeriod::Days7,
        call_type: None,
        action: BriefAction::Preview,
    };
    // Three calls: a series, not yet a direction (it takes four).
    let r = rig();
    seed(&r, &[5_000.0, 7_000.0, 8_000.0]);
    let md = r
        .core
        .perf_brief(&main_window(), preview.clone())
        .await
        .unwrap()
        .markdown
        .unwrap();
    assert!(
        md.contains("- Trend: no direction yet (needs 4 calls); p95 per call, oldest first: 6.8, 8.8, 9.8 s."),
        "{md}"
    );
    // Four calls getting slower: the direction is named.
    let r = rig();
    seed(&r, &[3_000.0, 4_000.0, 7_000.0, 8_000.0]);
    let md = r
        .core
        .perf_brief(&main_window(), preview)
        .await
        .unwrap()
        .markdown
        .unwrap();
    assert!(
        md.contains("- Trend: worse; p95 per call, oldest first: 4.8, 5.8, 8.8, 9.8 s."),
        "{md}"
    );
}

// ---- Closing pass: the roll-up and trend criteria the earlier tests did not name ----

impl Rig {
    fn call_of(&self, id: &str, started_at: i64, call_type: &str) {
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
                ("call_type", json!(call_type)),
                ("status", json!("ready")),
                ("mode_used", json!("cloud_redacted")),
            ],
        };
        self.core.store().write(row, meta()).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_rollup_transaction_keeps_the_last_valid_rows() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "signals",
        200.0,
        Some("t1"),
    );
    testing::roll_up(&r.core).unwrap();
    let read = |r: &Rig| -> Vec<(String, f64)> {
        r.core
            .store()
            .read(|c| {
                let mut q = c.prepare("SELECT day, p95 FROM metric_rollups ORDER BY day")?;
                let rows = q.query_map([], |x| Ok((x.get(0)?, x.get(1)?)))?;
                rows.collect()
            })
            .unwrap()
    };
    let before = read(&r);
    assert_eq!(before.len(), 1);
    // The delete of the day and a bad insert are one transaction: the bad row undoes both.
    let bad = Insert {
        table: "metric_rollups",
        values: vec![("no_such_column", json!(1))],
    };
    let days = vec![before[0].0.clone()];
    assert!(r.core.store().replace_rollups(days, vec![bad]).is_err());
    assert_eq!(read(&r), before, "the last valid roll-up survives");
}

#[tokio::test(start_paused = true)]
async fn a_call_type_filter_isolates_its_calls_from_the_tiles() {
    let r = rig();
    r.call_of("slow", NOW - DAY, "planning");
    r.call_of("fast", NOW - DAY / 2, "one_on_one");
    r.metric("slow", NOW - DAY, "lag", "hypothesis", 3_000.0, None);
    r.metric("fast", NOW - DAY / 2, "lag", "hypothesis", 500.0, None);
    let args = PerfOverviewArgs {
        period: PerfPeriod::Days7,
        call_type: Some(CallTypeId("one_on_one".into())),
    };
    let o = r.core.perf_overview(&main_window(), args).await.unwrap();
    assert_eq!(o.calls_measured, 1);
    assert!((tile(&o, "hypothesis_lag").p95.unwrap() - 0.5).abs() < 1e-3);
}

#[tokio::test(start_paused = true)]
async fn a_trend_holds_the_last_twenty_measured_calls_oldest_first() {
    let r = rig();
    for i in 0..25i64 {
        let id = format!("c{i:02}");
        let at = NOW - (26 - i) * DAY / 2;
        r.call(&id, at);
        r.metric(&id, at, "lag", "hypothesis", (i + 1) as f64 * 100.0, None);
    }
    let o = r.overview(PerfPeriod::Days30).await;
    let trend = &tile(&o, "hypothesis_lag").trend;
    assert_eq!(trend.len(), 20);
    assert!(
        (trend[0] - 0.6).abs() < 1e-3 && (trend[19] - 2.5).abs() < 1e-3,
        "{trend:?}"
    );
    assert!(
        trend.windows(2).all(|w| w[0] < w[1]),
        "oldest first: {trend:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn no_talk_time_is_ever_derived_from_calls_recorded_without_behaviour_metrics() {
    let r = rig();
    r.call("call_a", NOW - DAY);
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "signals",
        100.0,
        Some("t1"),
    );
    testing::roll_up(&r.core).unwrap();
    let talk: i64 = r
        .core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT (SELECT COUNT(*) FROM metrics WHERE name LIKE '%talk%') + \
                        (SELECT COUNT(*) FROM metric_rollups WHERE name LIKE '%talk%')",
                [],
                |x| x.get(0),
            )
        })
        .unwrap();
    assert_eq!(talk, 0);
}

// ---- The brief's save and launch paths with the Mac scripted (cpt-noter-dod-…-brief-tests) ----

/// The save panel's answer, the launch outcome and what was launched.
struct Mac {
    save_to: std::sync::Mutex<Option<std::path::PathBuf>>,
    launch_fails: std::sync::Mutex<Option<ErrorCode>>,
    launched: std::sync::Mutex<Vec<(LaunchPath, noter_core::LaunchRequest)>>,
}

impl noter_core::NativeOps for Mac {
    fn save_panel<'a>(
        &'a self,
        _: &'a str,
        _: noter_core::SaveKind,
    ) -> noter_core::BoxFuture<'a, Option<std::path::PathBuf>> {
        Box::pin(async { self.save_to.lock().unwrap().clone() })
    }

    fn launch_plan(&self, target: HandoffTarget) -> LaunchPlan {
        let path = if target == HandoffTarget::Codex {
            LaunchPath::Terminal
        } else {
            LaunchPath::ClaudeCliLink
        };
        LaunchPlan {
            path,
            needs_automation: false,
            automation_denied: false,
        }
    }

    fn launch<'a>(
        &'a self,
        path: LaunchPath,
        req: &'a noter_core::LaunchRequest,
    ) -> noter_core::BoxFuture<'a, Result<(), ErrorCode>> {
        Box::pin(async move {
            if let Some(code) = *self.launch_fails.lock().unwrap() {
                return Err(code);
            }
            self.launched.lock().unwrap().push((path, req.clone()));
            Ok(())
        })
    }
}

fn mac_rig() -> (Rig, Arc<Mac>) {
    let mac = Arc::new(Mac {
        save_to: Default::default(),
        launch_fails: Default::default(),
        launched: Default::default(),
    });
    let dir = tempfile::tempdir().unwrap();
    let mut deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    deps.native_ops = mac.clone();
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    let r = Rig { core, _dir: dir };
    r.call("call_a", NOW - DAY);
    r.metric(
        "call_a",
        NOW - DAY,
        "tick_stage",
        "first_token",
        4_400.0,
        Some("t1"),
    );
    (r, mac)
}

impl Rig {
    async fn brief(&self, action: BriefAction) -> Result<BriefResult, CoreError> {
        let args = BriefArgs {
            period: PerfPeriod::Days7,
            call_type: None,
            action,
        };
        self.core.perf_brief(&main_window(), args).await
    }

    async fn map_noter(&self) -> std::path::PathBuf {
        let repo = self._dir.path().join("noter-repo");
        std::fs::create_dir_all(&repo).unwrap();
        self.core
            .repo_upsert(
                &main_window(),
                RepoUpsertArgs {
                    id: None,
                    key: "noter".into(),
                    local_path: Some(repo.to_string_lossy().into_owned()),
                    default_tool: HandoffTarget::ClaudeCode,
                },
            )
            .await
            .unwrap();
        repo
    }
}

#[tokio::test(start_paused = true)]
async fn saving_writes_the_unchanged_preview_and_a_write_failure_is_an_error() {
    let (r, mac) = mac_rig();
    let preview = r
        .brief(BriefAction::Preview)
        .await
        .unwrap()
        .markdown
        .unwrap();
    let target = r._dir.path().join("brief.md");
    *mac.save_to.lock().unwrap() = Some(target.clone());
    let saved = r.brief(BriefAction::SaveFile).await.unwrap();
    assert_eq!(saved.path, target.to_string_lossy());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), preview);
    // A path under a regular file cannot be written: an error, and the preview still works.
    *mac.save_to.lock().unwrap() = Some(target.join("nested.md"));
    assert!(r.brief(BriefAction::SaveFile).await.is_err());
    assert!(r
        .brief(BriefAction::Preview)
        .await
        .unwrap()
        .markdown
        .is_some());
}

#[tokio::test(start_paused = true)]
async fn opening_launches_each_target_in_the_mapped_repo_with_the_brief_file_and_never_sends_it() {
    let (r, mac) = mac_rig();
    let repo = r.map_noter().await;
    let preview = r
        .brief(BriefAction::Preview)
        .await
        .unwrap()
        .markdown
        .unwrap();
    for (target, path) in [
        (HandoffTarget::ClaudeCode, LaunchPath::ClaudeCliLink),
        (HandoffTarget::Codex, LaunchPath::Terminal),
    ] {
        let done = r.brief(BriefAction::OpenIn { target }).await.unwrap();
        assert_eq!(done.opened_with, Some(path));
        assert_eq!(std::fs::read_to_string(&done.path).unwrap(), preview);
    }
    let launched = mac.launched.lock().unwrap();
    assert_eq!(launched.len(), 2);
    assert!(launched
        .iter()
        .all(|(_, req)| req.cwd == repo && req.prompt_file.is_file()));
}

#[tokio::test(start_paused = true)]
async fn opening_reports_a_vanished_folder_and_a_launch_failure_without_losing_the_brief() {
    let (r, mac) = mac_rig();
    let repo = r.map_noter().await;
    let open = || BriefAction::OpenIn {
        target: HandoffTarget::ClaudeCode,
    };
    *mac.launch_fails.lock().unwrap() = Some(ErrorCode::NoLinkHandler);
    let err = r.brief(open()).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NoLinkHandler);
    assert!(mac.launched.lock().unwrap().is_empty());
    std::fs::remove_dir_all(&repo).unwrap();
    let err = r.brief(open()).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RepoPathMissing);
    assert!(r
        .brief(BriefAction::Preview)
        .await
        .unwrap()
        .markdown
        .is_some());
}

#[tokio::test(start_paused = true)]
async fn each_tick_reports_its_offset_from_the_call_start() {
    let r = rig();
    let start = NOW - DAY;
    r.call("call_a", start);
    for (tick, offset) in [("tick_1", 60_000), ("tick_2", 125_000)] {
        r.metric(
            "call_a",
            start + offset,
            "tick_stage",
            "signals",
            100.0,
            Some(tick),
        );
    }
    let detail = r
        .core
        .perf_call(
            &main_window(),
            CallIdArgs {
                call_id: CallId::new("call_a"),
            },
        )
        .await
        .unwrap();
    let at: Vec<u32> = detail.ticks.iter().map(|t| t.at_ms.0).collect();
    assert_eq!(at, [60_000, 125_000]);
}
