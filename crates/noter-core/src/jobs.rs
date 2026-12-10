//! The job scheduler in the composition root: `noter-jobs` on the core's store, clock and event
//! emitter, with the capture guard the session manager feeds (TL-23).

use std::sync::{Arc, OnceLock, Weak};

use noter_jobs::{
    BoxFuture, CaptureGuardState, JobHandler, PowerSource, ProgressSink, RunCtx, Scheduler, Stop,
};
use noter_protocol::ipc::event_names;
use noter_protocol::model::{CliInfo, CliTool, JobKind, JobProgress, JobRunRow, JobRunStatus};
use noter_protocol::TimestampMs;
use serde_json::json;
use tokio::sync::watch;

use crate::{object, to_json, Clock, Core, CoreDeps, EventEmitter, EvidenceTool};

struct CoreClock(Arc<dyn Clock>);

impl noter_jobs::Clock for CoreClock {
    fn now(&self) -> TimestampMs {
        self.0.now()
    }
}

/// `jobs:progress`: one complete run row per committed step.
struct Sink(Arc<dyn EventEmitter>, Arc<OnceLock<Weak<Core>>>);

impl ProgressSink for Sink {
    fn publish(&self, run: &JobRunRow) {
        let progress = JobProgress { run: run.clone() };
        // @cpt-begin:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-progress
        self.0.emit(event_names::JOBS_PROGRESS, to_json(&progress));
        // @cpt-end:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-progress
        // A failed run adds a warning to Activity and a later success clears it.
        if matches!(run.status, JobRunStatus::Failed | JobRunStatus::Succeeded) {
            if let Some(core) = self.1.get().and_then(Weak::upgrade) {
                core.proposals_changed();
            }
        }
    }
}

/// Mains power until the host reads the battery (native services, M2).
pub struct AcPower;

impl PowerSource for AcPower {
    fn on_battery(&self) -> bool {
        false
    }
}

/// A job kind until its handler is registered at start (post-call, archive, regeneration and
/// downloads register theirs in `start_jobs`): its runs succeed at once.
struct NoOp;

impl JobHandler for NoOp {
    fn run<'a>(&'a self, _ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async { Ok(()) })
    }
}

/// The jobs that run in the nightly window by default (`noter_jobs` `default_def`).
const NIGHTLY: [JobKind; 6] = [
    JobKind::AppUpdate,
    JobKind::ModelUpdate,
    JobKind::IntegrityCheck,
    JobKind::Backup,
    JobKind::Retention,
    JobKind::MetricsRollUp,
];

pub(crate) fn build(
    store: Arc<noter_db::Store>,
    deps: &CoreDeps,
    core: Arc<OnceLock<Weak<Core>>>,
) -> (Scheduler, watch::Sender<CaptureGuardState>) {
    let (guard, rx) = watch::channel(CaptureGuardState::default());
    let scheduler = Scheduler::new(noter_jobs::Deps {
        store,
        clock: Arc::new(CoreClock(deps.clock.clone())),
        power: deps.power.clone(),
        sink: Arc::new(Sink(deps.events.clone(), core)),
        guard: rx,
    });
    for kind in [
        JobKind::PostCall,
        JobKind::ArchivePass,
        JobKind::Regeneration,
        JobKind::ModelDownload,
        JobKind::CliInstall,
        JobKind::StorageMove,
        // shortcut: the maintenance kinds succeed at once until their runners land (backup and
        // integrity M-3, updates M-5, retention M-6, evidence, roll-up and re-derive later).
        JobKind::AppUpdate,
        JobKind::ModelUpdate,
        JobKind::IntegrityCheck,
        JobKind::IndexRebuild,
        JobKind::ReDerive,
        JobKind::ReconcileTerms,
        JobKind::ReconcilePeople,
        JobKind::EvidenceCollection,
        JobKind::MetricsRollUp,
        JobKind::Backup,
        JobKind::Retention,
    ] {
        scheduler.register(kind, Arc::new(NoOp));
    }
    (scheduler, guard)
}

impl Core {
    /// The job scheduler: triggers and cancellation for the features that queue pipeline work.
    pub fn scheduler(&self) -> &Scheduler {
        &self.jobs
    }

    /// The Maintenance page's list, with the evidence tools found on this Mac (`acli`, `bkt` and
    /// `gh`): installed or not, with where they are and what they call themselves.
    // @cpt-begin:cpt-noter-flow-core-maintenance-list-update:p1:inst-list-read
    pub(crate) async fn job_list(
        &self,
    ) -> Result<noter_protocol::model::JobList, noter_protocol::CoreError> {
        let tools = crate::lock(&self.evidence_tools).clone();
        let mut evidence_tools = vec![];
        for (tool, cli) in [
            (EvidenceTool::Acli, CliTool::Acli),
            (EvidenceTool::Bkt, CliTool::Bkt),
            (EvidenceTool::Gh, CliTool::Gh),
        ] {
            let found = tools.detect(tool).await;
            evidence_tools.push(CliInfo {
                tool: cli,
                installed: found.is_some(),
                // shortcut: no tested range for these tools, so one that answers is supported.
                supported: found.is_some(),
                version: found.as_ref().and_then(|f| f.version.clone()),
                path: found.and_then(|f| f.path),
                untested: false,
                tested: None,
            });
        }
        Ok(noter_protocol::model::JobList {
            jobs: self.jobs.job_rows()?,
            evidence_tools,
        })
    }
    // @cpt-end:cpt-noter-flow-core-maintenance-list-update:p1:inst-list-read

    /// Points the scheduler's nightly window at Settings › Maintenance, in the user's civil time:
    /// the start hour rounds down and the end hour up (the scheduler reads whole hours).
    pub(crate) fn apply_nightly_window(&self) {
        let hour = |t: &str, up: bool| {
            let (h, m) = t.split_once(':').unwrap_or((t, "0"));
            let h: i64 = h.parse().unwrap_or(0);
            h + i64::from(up && m != "00")
        };
        let (start, end) = {
            let m = &crate::lock(&self.settings).maintenance;
            (hour(&m.window_start, false), hour(&m.window_end, true))
        };
        let native = self.deps.native.clone();
        self.jobs.set_window(
            start,
            end % 24,
            Arc::new(move |ms| i64::from(native.utc_offset_minutes(TimestampMs(ms)))),
        );
    }

    /// The one input the scheduler takes from capture: the session manager publishes whether a
    /// call is live and which call a live capture continues.
    pub fn capture_guard(&self) -> &watch::Sender<CaptureGuardState> {
        &self.capture_guard
    }

    /// Starts the scheduler on the runtime the host started the core on, before any command can
    /// queue work: the restart reconcile has finished when this returns.
    pub(crate) fn start_jobs(self: &Arc<Self>) {
        let Some(runtime) = self.runtime.get() else {
            return;
        };
        let _entered = runtime.enter();
        self.jobs.register(
            JobKind::ModelDownload,
            Arc::new(crate::models::DownloadJob(Arc::downgrade(self))),
        );
        crate::postcall::register(self);
        crate::credentials::register(self);
        crate::storage_move::register(self);
        crate::knowledge::register(self);
        crate::evidence_job::register(self);
        crate::retrieval::register(self);
        crate::retention::register(self);
        crate::reconcile::register(self);
        crate::maintenance::register(self);
        crate::performance::register(self);
        crate::updates::register(self);
        if let Err(e) = self.recover_archive_files() {
            self.log(object(json!({"level":"error", "module":"postcall", "code":"transcript_file", "message_len":e.message.len()})));
        }
        self.apply_nightly_window();
        // The nightly jobs need their rows before the first tick, or nothing would start them.
        for kind in NIGHTLY {
            if let Err(e) = self.jobs.define(kind) {
                self.log(object(json!({
                    "level": "error", "module": "jobs", "message": e.message
                })));
            }
        }
        if let Err(e) = self.jobs.start() {
            self.log(object(json!({
                "level": "error", "module": "jobs", "message": e.message
            })));
        }
        crate::knowledge::resume(self);
        self.start_rebuild();
    }
}
