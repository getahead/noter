//! Local measurements (`cpt-noter-feature-core-metrics-performance`, record half): stage timings
//! per tick, lag, shown stamps, dropout totals and the ten-second footprint sample. Rows hold ids,
//! stage names and numbers only: never transcript text, prompt bodies, credentials or audio.
//! A failed write is logged and dropped; it never reaches the tick or the capture.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_db::Insert;
use noter_protocol::model::{CapturePhase, CaptureState, Lag};
use noter_protocol::{CallId, CoreError};
use serde_json::{json, Value};

use crate::{lock, Core};

/// A gap longer than this, of a dropout reason, is a dropout (DESIGN-core 3.7 › gaps).
const DROPOUT_OVER_MS: i64 = 2_000;
/// The footprint sampler's period during capture.
const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// Lag rows wait in memory until a confirmed line commits and this many are held.
const LAG_FLUSH_AT: usize = 50;

/// One reading of the machine's footprint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootprintSample {
    pub memory_mb: f64,
    pub cpu_percent: f64,
    /// macOS thermal state: 0 nominal, 1 fair, 2 serious, 3 critical.
    pub thermal: u8,
}

/// Where memory, CPU and thermal state come from (the engine and native adapters in the app).
/// `None` means unavailable: nothing is recorded, never a zero.
pub trait Footprint: Send + Sync {
    fn sample(&self) -> Option<FootprintSample>;
}

/// The default source: nothing is measured until the host sets one.
pub(crate) struct NoFootprint;

impl Footprint for NoFootprint {
    fn sample(&self) -> Option<FootprintSample> {
        None
    }
}

#[derive(Default)]
// @cpt-dod:cpt-noter-dod-core-metrics-performance-measure:p1
pub(crate) struct Metrics {
    /// Lag observations not written yet: a hypothesis never touches the database.
    lags: Mutex<Vec<Row>>,
    /// Capture is live, so a sampler runs.
    sampling: AtomicBool,
    running: AtomicUsize,
}

/// One measurement before it is stored.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    ts: i64,
    name: &'static str,
    stage: String,
    component: &'static str,
    value: f64,
    unit: &'static str,
    call_id: Option<CallId>,
    agent_id: Option<String>,
    tick_id: Option<String>,
    llm_run_id: Option<String>,
    dropout_ms: Option<i64>,
}

impl Row {
    fn new(
        ts: i64,
        name: &'static str,
        stage: &str,
        component: &'static str,
        value: f64,
        unit: &'static str,
    ) -> Self {
        Self {
            ts,
            name,
            stage: stage.into(),
            component,
            value,
            unit,
            call_id: None,
            agent_id: None,
            tick_id: None,
            llm_run_id: None,
            dropout_ms: None,
        }
    }

    fn insert(&self) -> Insert {
        let text = |v: &Option<String>| v.as_ref().map_or(Value::Null, |s| json!(s));
        Insert {
            table: "metrics",
            values: vec![
                ("id", json!(format!("met_{}", ulid::Ulid::generate()))),
                ("ts", json!(self.ts)),
                (
                    "call_id",
                    self.call_id
                        .as_ref()
                        .map_or(Value::Null, |c| json!(c.as_str())),
                ),
                ("name", json!(self.name)),
                ("stage", json!(self.stage)),
                ("component", json!(self.component)),
                ("value", json!(self.value)),
                ("unit", json!(self.unit)),
                ("agent_id", text(&self.agent_id)),
                ("tick_id", text(&self.tick_id)),
                ("llm_run_id", text(&self.llm_run_id)),
                (
                    "dropout_ms",
                    self.dropout_ms.map_or(Value::Null, |d| json!(d)),
                ),
            ],
        }
    }
}

/// One copilot tick's stage rows. They are written once, when the tick ends by any path (the
/// guard drops): a failed, skipped, late or dropped tick keeps the stages that ran, and a stage
/// that never ran has no row.
// @cpt-algo:cpt-noter-algo-core-metrics-performance-record:p1
pub(crate) struct TickTrace<'a> {
    core: &'a Core,
    call_id: CallId,
    tick_id: String,
    rows: Vec<Row>,
    outcome: &'static str,
}

impl<'a> TickTrace<'a> {
    pub(crate) fn new(core: &'a Core, call_id: CallId, tick_id: &str) -> Self {
        Self {
            core,
            call_id,
            tick_id: tick_id.into(),
            rows: Vec::new(),
            outcome: "dropped",
        }
    }

    pub(crate) fn now(&self) -> i64 {
        self.core.deps.clock.now().0
    }

    /// A stage that ran from `since` until now.
    pub(crate) fn stage_since(&mut self, stage: &str, since: i64) {
        let ms = (self.now() - since).max(0);
        self.stage(stage, ms as f64, None, None);
    }

    /// A stage with its measured length, and the run and agent it belongs to when it has one.
    pub(crate) fn stage(
        &mut self,
        stage: &str,
        ms: f64,
        llm_run_id: Option<&str>,
        agent_id: Option<&str>,
    ) {
        let mut row = Row::new(self.now(), "tick_stage", stage, "copilot", ms, "ms");
        row.call_id = Some(self.call_id.clone());
        row.tick_id = Some(self.tick_id.clone());
        row.llm_run_id = llm_run_id.map(Into::into);
        row.agent_id = agent_id.map(Into::into);
        self.rows.push(row);
    }

    /// How the tick ended: `complete`, `late`, `skipped`, `cancelled`, `failed` or `dropped`.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-outcome
    pub(crate) fn outcome(&mut self, outcome: &'static str) {
        self.outcome = outcome;
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-outcome
}

impl Drop for TickTrace<'_> {
    fn drop(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        let mut end = Row::new(
            self.now(),
            "tick_outcome",
            self.outcome,
            "copilot",
            1.0,
            "count",
        );
        end.call_id = Some(self.call_id.clone());
        end.tick_id = Some(self.tick_id.clone());
        rows.push(end);
        // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-return
        // The rows are the persisted observations; a tick without a stage row shows its gap.
        self.core.record_metrics(rows);
        // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-return
    }
}

impl Core {
    /// Writes `rows` in one batch. A failure is logged by code and dropped: capture and the tick
    /// carry on, and a missing measurement stays missing.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-persist
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-fail
    pub(crate) fn record_metrics(&self, rows: Vec<Row>) {
        if rows.is_empty() {
            return;
        }
        let inserts = rows.iter().map(Row::insert).collect();
        if let Err(e) = self.store().insert_batch(inserts) {
            self.metrics_failed("write", &e);
        }
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-fail
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-persist

    fn metrics_failed(&self, what: &str, e: &CoreError) {
        self.log(crate::object(json!({
            "level": "error", "module": "metrics", "code": what, "error": e.code,
        })));
    }

    /// A card's first paint, once: the card half tells the hook only for the first shown time, so
    /// the window's report and the core's own stamp are one display. The value is the time from
    /// the card's admission to that paint.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-shown
    pub(crate) fn metrics_card_shown(&self, call_id: &CallId, card: &str, at: i64) {
        let id = card.to_string();
        let found = self.store().read(move |c| {
            c.query_row(
                "SELECT tick_id, agent_id, created_at FROM cards WHERE id = ?1",
                [&id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
        });
        let (tick, agent, created) = match found {
            Ok(found) => found,
            Err(e) => return self.metrics_failed("shown", &e),
        };
        let mut row = Row::new(
            self.deps.clock.now().0,
            "card_shown",
            "shown",
            "copilot",
            (at - created).max(0) as f64,
            "ms",
        );
        row.call_id = Some(call_id.clone());
        row.agent_id = Some(agent);
        row.tick_id = tick;
        self.record_metrics(vec![row]);
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-shown

    /// Retrieval/search latency and outputs-ready latency: elapsed time, with the call when there
    /// is one. Job durations, usage, tokens and API-key cost stay in `job_runs` and `llm_runs`,
    /// where their correlations already are.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-other
    pub(crate) fn metrics_elapsed(
        &self,
        name: &'static str,
        component: &'static str,
        ms: f64,
        call_id: Option<&CallId>,
    ) {
        let mut row = Row::new(self.deps.clock.now().0, name, "", component, ms, "ms");
        row.call_id = call_id.cloned();
        self.record_metrics(vec![row]);
    }

    /// The call's outputs became ready: the time since the call ended.
    pub(crate) fn metrics_outputs_ready(&self, call_id: &CallId) {
        let id = call_id.as_str().to_string();
        let ended = self.store().read(move |c| {
            c.query_row("SELECT ended_at FROM calls WHERE id = ?1", [&id], |r| {
                r.get::<_, Option<i64>>(0)
            })
        });
        if let Ok(Some(ended)) = ended {
            let ms = (self.deps.clock.now().0 - ended).max(0) as f64;
            self.metrics_elapsed("outputs_ready", "postcall", ms, Some(call_id));
        }
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-other

    /// A hypothesis or confirmed-text lag, measured from engine timestamps. It waits in memory;
    /// `flush` is false on the hypothesis path, which never touches the database.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-lag
    pub(crate) fn metrics_lag(
        &self,
        call_id: &CallId,
        kind: &'static str,
        lag: Option<Lag>,
        flush: bool,
    ) {
        let mut held = lock(&self.metrics.lags);
        if let Some(lag) = lag {
            let mut row = Row::new(
                self.deps.clock.now().0,
                "lag",
                kind,
                "transcript",
                f64::from(lag.ms),
                "ms",
            );
            row.call_id = Some(call_id.clone());
            held.push(row);
        }
        if flush && held.len() >= LAG_FLUSH_AT {
            let rows = std::mem::take(&mut *held);
            drop(held);
            self.record_metrics(rows);
        }
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-lag

    /// The call ended: its held lags are written and its dropout total replaces any earlier one.
    pub(crate) fn metrics_call_ended(&self, call_id: &CallId) {
        let rows = std::mem::take(&mut *lock(&self.metrics.lags));
        self.record_metrics(rows);
        if let Err(e) = self.record_dropouts(call_id) {
            self.metrics_failed("dropouts", &e);
        }
    }

    /// The call's dropout total: gaps of reason interrupted, engine_restart, device_changed or
    /// stalled strictly longer than two seconds, summed once. Written by replacement, so a call
    /// that was resumed and ended again holds one row.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-dropouts
    pub(crate) fn record_dropouts(&self, call_id: &CallId) -> Result<(), CoreError> {
        let id = call_id.as_str().to_string();
        let total: i64 = self.store().read(move |c| {
            c.query_row(
                "SELECT COALESCE(SUM(t1_ms - t0_ms), 0) FROM gaps WHERE call_id = ?1 \
                 AND reason IN ('interrupted', 'engine_restart', 'device_changed', 'stalled') \
                 AND t1_ms - t0_ms > ?2",
                noter_db::rusqlite::params![id, DROPOUT_OVER_MS],
                |r| r.get(0),
            )
        })?;
        let mut row = Row::new(
            self.deps.clock.now().0,
            "dropout",
            "capture",
            "engine",
            total as f64,
            "ms",
        );
        row.call_id = Some(call_id.clone());
        row.dropout_ms = Some(total);
        self.store().replace_call_metric(
            call_id.as_str().to_string(),
            "dropout",
            vec![row.insert()],
        )
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-dropouts

    /// Follows the capture state: a sampler runs from the call's start until capture ends.
    // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-footprint
    pub(crate) fn metrics_follow(&self, state: &CaptureState) {
        let live = !matches!(state.phase, CapturePhase::Idle | CapturePhase::Stopped);
        // One sampler per capture: it starts on the change to live, and ends on the change back.
        if self.metrics.sampling.swap(live, Ordering::SeqCst) == live || !live {
            return;
        }
        let Some(core) = self.this() else { return };
        self.metrics.running.fetch_add(1, Ordering::SeqCst);
        let call_id = state.call_id.clone();
        let mut phase = self.capture_phase.subscribe();
        self.spawn(async move {
            let _ended = Running(core.clone());
            loop {
                let over = |p: &CapturePhase| matches!(p, CapturePhase::Idle | CapturePhase::Stopped);
                tokio::select! {
                    () = tokio::time::sleep(SAMPLE_EVERY) => core.sample_footprint(call_id.as_ref()),
                    _ = phase.wait_for(over) => return,
                }
            }
        });
    }
    // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-footprint

    fn sample_footprint(&self, call_id: Option<&CallId>) {
        let Some(s) = self.deps.footprint.sample() else {
            return;
        };
        let now = self.deps.clock.now().0;
        let rows = [
            ("memory_mb", s.memory_mb, "mb"),
            ("cpu_percent", s.cpu_percent, "percent"),
            ("thermal", f64::from(s.thermal), "state"),
        ]
        .into_iter()
        .map(|(stage, value, unit)| {
            let mut row = Row::new(now, "footprint", stage, "machine", value, unit);
            row.call_id = call_id.cloned();
            row
        })
        .collect();
        self.record_metrics(rows);
    }

    /// Test support: samplers still alive.
    #[cfg(feature = "harness")]
    pub(crate) fn samplers_running(&self) -> usize {
        self.metrics.running.load(Ordering::SeqCst)
    }
}

/// Counts a sampler out when its task ends, however it ends.
struct Running(Arc<Core>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.metrics.running.fetch_sub(1, Ordering::SeqCst);
    }
}
