//! FEATURE cpt-noter-feature-core-maintenance, job controls: `jobs_list`, `job_update`,
//! `job_run_now` and `job_cancel` over the scheduler, with the guards the scheduler applies.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{Core, CoreDeps, EvidenceTool, EvidenceTools, Fact, ToolError, ToolFuture};
use noter_jobs::{BoxFuture, CaptureGuardState, JobHandler, RunCtx, Stop};
use noter_protocol::ipc::{dispatch_json, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

const NOW: i64 = 1_790_000_000_000;

struct Battery(AtomicBool);

impl noter_jobs::PowerSource for Battery {
    fn on_battery(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A job that works until it is cancelled, yielding at a safe boundary each round.
struct Slow;

impl JobHandler for Slow {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            loop {
                ctx.checkpoint().await?;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }
}

fn window(label: WindowLabel) -> CommandCtx {
    CommandCtx {
        caller: Caller::Window { label },
    }
}

fn settings() -> CommandCtx {
    window(WindowLabel::Settings)
}

async fn open(battery: bool) -> (Arc<Core>, Arc<Events>) {
    let dir = tempfile::tempdir().unwrap().keep();
    let events = Arc::new(Events::default());
    let core = Arc::new(
        Core::open(
            &dir,
            CoreDeps {
                power: Arc::new(Battery(AtomicBool::new(battery))),
                ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone())
            },
        )
        .unwrap(),
    );
    // The machine's own acli and gh must not decide these tests.
    core.set_evidence_tools(Arc::new(Detected));
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    (core, events)
}

fn id(kind: &str) -> JobId {
    JobId::new(format!("job_{kind}"))
}

fn row<'a>(list: &'a JobList, kind: &str) -> &'a JobRow {
    list.jobs.iter().find(|j| j.id == id(kind)).expect("listed")
}

fn progress(events: &Events) -> Vec<JobRunRow> {
    events
        .snapshot()
        .into_iter()
        .filter(|(e, _)| *e == "jobs:progress")
        .map(|(_, p)| serde_json::from_value::<JobProgress>(p).unwrap().run)
        .collect()
}

fn changes(core: &Core) -> i64 {
    core.store()
        .read(|c| c.query_row("SELECT count(*) FROM changes", [], |r| r.get(0)))
        .unwrap()
}

fn live(core: &Core) {
    core.capture_guard()
        .send(CaptureGuardState {
            live: true,
            resumed_call: None,
        })
        .unwrap();
}

fn update(kind: &str, enabled: Option<bool>, battery: Option<bool>) -> JobUpdateArgs {
    JobUpdateArgs {
        job_id: id(kind),
        enabled,
        allow_on_battery: battery,
    }
}

fn run(kind: &str) -> JobIdArgs {
    JobIdArgs { job_id: id(kind) }
}

#[tokio::test(start_paused = true)]
async fn jobs_list_shows_every_maintenance_job_without_writing_anything() {
    let (core, events) = open(false).await;
    let before = changes(&core);
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    for kind in [
        "app_update",
        "model_update",
        "integrity_check",
        "index_rebuild",
        "re_derive",
        "reconcile_terms",
        "reconcile_people",
        "evidence_collection",
        "source_sync",
        "metrics_roll_up",
        "backup",
        "retention",
        "post_call",
    ] {
        row(&list, kind);
    }
    let backup = row(&list, "backup");
    assert_eq!(
        (backup.name.as_str(), backup.trigger.as_str()),
        ("Backup", "Nightly")
    );
    assert!(backup.enabled && !backup.allow_on_battery && !backup.running);
    assert!(backup.last_run.is_none() && !backup.blocked_by_call);
    assert_eq!(changes(&core), before);
    assert!(progress(&events).is_empty());
}

#[tokio::test(start_paused = true)]
async fn job_update_keeps_the_switches_it_was_not_given_and_returns_the_list() {
    let (core, _) = open(false).await;
    let list = core
        .job_update(&settings(), update("backup", None, Some(true)))
        .await
        .unwrap();
    assert!(row(&list, "backup").enabled && row(&list, "backup").allow_on_battery);
    let list = core
        .job_update(&settings(), update("backup", Some(false), None))
        .await
        .unwrap();
    assert!(!row(&list, "backup").enabled && row(&list, "backup").allow_on_battery);
    assert!(
        row(&list, "retention").enabled,
        "other jobs keep their switches"
    );
    assert_eq!(list, core.jobs_list(&settings(), NoArgs {}).await.unwrap());
}

#[tokio::test(start_paused = true)]
async fn an_unknown_job_is_not_found_and_job_update_is_refused_from_main() {
    let (core, _) = open(false).await;
    let nf = |e: CoreError| e.code;
    assert_eq!(
        nf(core
            .job_update(&settings(), update("nope", Some(false), None))
            .await
            .unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(
        nf(core
            .job_run_now(&settings(), run("nope"))
            .await
            .unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(
        nf(core.job_cancel(&settings(), run("nope")).await.unwrap_err()),
        ErrorCode::NotFound
    );
    let main = window(WindowLabel::Main);
    let args = json!({"job_id": "job_backup", "enabled": false});
    let err = dispatch_json(&*core, &main, "job_update", args, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::WindowNotAllowed);
    // The main window may read and run.
    dispatch_json(&*core, &main, "jobs_list", json!({}), None)
        .await
        .unwrap();
    dispatch_json(
        &*core,
        &main,
        "job_run_now",
        json!({"job_id": "job_backup"}),
        None,
    )
    .await
    .unwrap();
}

// A kind without a runner of its own: the real backup runner reports progress of its own.
#[tokio::test(start_paused = true)]
async fn run_now_returns_the_run_the_progress_events_describe() {
    let (core, events) = open(true).await;
    core.job_update(&settings(), update("re_derive", None, Some(true)))
        .await
        .unwrap();
    let accepted = core
        .job_run_now(&settings(), run("re_derive"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let runs: Vec<_> = progress(&events)
        .into_iter()
        .filter(|r| r.id == accepted.job_run_id)
        .collect();
    let statuses: Vec<_> = runs.iter().map(|r| r.status).collect();
    assert_eq!(
        statuses,
        [
            JobRunStatus::Queued,
            JobRunStatus::Running,
            JobRunStatus::Succeeded
        ]
    );
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    let last = row(&list, "re_derive").last_run.clone().unwrap();
    assert_eq!(
        (last.id, last.status),
        (accepted.job_run_id, JobRunStatus::Succeeded)
    );
}

#[tokio::test(start_paused = true)]
async fn a_live_call_blocks_every_job_but_post_call_and_queues_nothing() {
    let (core, events) = open(false).await;
    live(&core);
    tokio::time::sleep(Duration::from_millis(10)).await;
    let blocked = core
        .job_run_now(&settings(), run("backup"))
        .await
        .unwrap_err();
    assert_eq!(blocked.code, ErrorCode::JobBlocked);
    assert!(core.scheduler().runs().unwrap().is_empty());
    assert!(progress(&events).is_empty());
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    assert!(row(&list, "backup").blocked_by_call && !row(&list, "post_call").blocked_by_call);
    let ok = core
        .job_run_now(&settings(), run("post_call"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(progress(&events).iter().any(|r| r.id == ok.job_run_id));
}

#[tokio::test(start_paused = true)]
async fn battery_policy_and_a_switched_off_job_refuse_run_now_without_queuing() {
    let (core, events) = open(true).await;
    let err = core
        .job_run_now(&settings(), run("backup"))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobBlocked);
    core.job_update(&settings(), update("backup", Some(false), Some(true)))
        .await
        .unwrap();
    let err = core
        .job_run_now(&settings(), run("backup"))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::JobBlocked);
    assert!(core.scheduler().runs().unwrap().is_empty());
    assert!(progress(&events).is_empty());
}

#[tokio::test(start_paused = true)]
async fn cancel_stops_an_active_run_at_its_next_boundary_and_never_restarts_a_finished_one() {
    let (core, events) = open(false).await;
    core.scheduler().register(JobKind::Backup, Arc::new(Slow));
    let accepted = core.job_run_now(&settings(), run("backup")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    assert!(row(&list, "backup").running);
    core.job_cancel(&settings(), run("backup")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let last = progress(&events)
        .into_iter()
        .rfind(|r| r.id == accepted.job_run_id)
        .unwrap();
    assert_eq!(last.status, JobRunStatus::Cancelled);
    assert!(last.finished_at.is_some());
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    assert!(!row(&list, "backup").running);
    let n = progress(&events).len();
    core.job_cancel(&settings(), run("backup")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(progress(&events).len(), n);
}

#[tokio::test(start_paused = true)]
async fn cancel_removes_a_queued_run_before_it_starts() {
    let (core, events) = open(false).await;
    live(&core);
    tokio::time::sleep(Duration::from_millis(10)).await;
    // A scheduler trigger is not guarded by run-now's check: it queues behind the live call.
    let queued = core
        .scheduler()
        .trigger(noter_jobs::Request::new(
            JobKind::Backup,
            noter_jobs::Trigger::OnDemand,
        ))
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    core.job_cancel(&settings(), run("backup")).await.unwrap();
    let last = progress(&events)
        .into_iter()
        .rfind(|r| r.id == queued)
        .unwrap();
    assert_eq!(last.status, JobRunStatus::Cancelled);
}

/// `acli` is installed, `bkt` and `gh` are missing.
struct Detected;

impl EvidenceTools for Detected {
    fn version(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<String>> {
        Box::pin(async move { (tool == EvidenceTool::Acli).then(|| "1.2.3".to_string()) })
    }
    fn lookup(&self, _: EvidenceTool, _: &str) -> ToolFuture<'_, Result<Vec<Fact>, ToolError>> {
        Box::pin(async { Ok(vec![]) })
    }
}

// @cpt-flow:cpt-noter-flow-core-maintenance-list-update:p1
#[tokio::test(start_paused = true)]
async fn the_job_list_reports_the_detected_evidence_tools() {
    let (core, _events) = open(false).await;
    let list = core.jobs_list(&settings(), NoArgs {}).await.unwrap();
    let seen: Vec<_> = list
        .evidence_tools
        .iter()
        .map(|t| (t.tool, t.installed, t.version.clone()))
        .collect();
    assert_eq!(
        seen,
        [
            (CliTool::Acli, true, Some("1.2.3".to_string())),
            (CliTool::Bkt, false, None),
            (CliTool::Gh, false, None)
        ]
    );
}
