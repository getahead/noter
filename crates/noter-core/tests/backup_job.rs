//! FEATURE cpt-noter-feature-core-maintenance: the Backup and IntegrityCheck jobs on the real
//! core: a verified snapshot under `backups/`, rotation to the configured count, counts on the
//! finished run.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{Core, CoreDeps};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;

fn settings() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

fn clock(ms: i64) -> Arc<FixedClock> {
    Arc::new(FixedClock::at(ms))
}

async fn open(dir: &std::path::Path, now: i64) -> Arc<Core> {
    let core =
        Arc::new(Core::open(dir, CoreDeps::new(clock(now), Arc::new(Events::default()))).unwrap());
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    core
}

async fn run(core: &Core, kind: JobKind) -> JobRunRow {
    core.scheduler()
        .trigger(noter_jobs::Request::new(
            kind,
            noter_jobs::Trigger::OnDemand,
        ))
        .unwrap()
        .expect("queued");
    tokio::time::sleep(Duration::from_millis(200)).await;
    core.scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .rfind(|r| r.kind == kind)
        .unwrap()
}

fn snapshots(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(dir.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[tokio::test(start_paused = true)]
async fn the_backup_job_writes_a_verified_snapshot_and_reports_its_counts() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), 5_000).await;
    let last = run(&core, JobKind::Backup).await;
    assert_eq!(last.status, JobRunStatus::Succeeded);
    assert_eq!(snapshots(dir.path()), ["noter-0000000000005000.db"]);
    assert!(last
        .counts
        .iter()
        .any(|c| c.label == "backups kept" && c.n == 1));
}

#[tokio::test(start_paused = true)]
async fn the_backup_job_keeps_the_configured_number_of_backups() {
    let dir = tempfile::tempdir().unwrap();
    for (i, now) in [1_000, 2_000, 3_000].into_iter().enumerate() {
        let core = open(dir.path(), now).await;
        if i == 0 {
            let mut m = core
                .settings_get(&settings(), NoArgs {})
                .await
                .unwrap()
                .maintenance;
            m.backups_kept = 2;
            core.settings_update(
                &settings(),
                SettingsUpdateArgs {
                    rev: core.settings_get(&settings(), NoArgs {}).await.unwrap().rev,
                    section: SettingsSection::Maintenance(m),
                },
            )
            .await
            .unwrap();
        }
        run(&core, JobKind::Backup).await;
        drop(core);
    }
    assert_eq!(
        snapshots(dir.path()),
        ["noter-0000000000002000.db", "noter-0000000000003000.db"]
    );
}

#[tokio::test(start_paused = true)]
async fn the_integrity_check_job_succeeds_on_a_healthy_database() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), 1_000).await;
    assert_eq!(
        run(&core, JobKind::IntegrityCheck).await.status,
        JobRunStatus::Succeeded
    );
}

fn kinds_run(core: &Core) -> Vec<JobKind> {
    let mut kinds: Vec<_> = core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .map(|r| r.kind)
        .collect();
    kinds.sort_by_key(|k| format!("{k:?}"));
    kinds.dedup();
    kinds
}

// @cpt-algo:cpt-noter-algo-core-maintenance-execute:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nightly_jobs_start_by_default_inside_the_window_only() {
    const HOUR: i64 = 3_600_000;
    let inside = tempfile::tempdir().unwrap();
    let core = open(inside.path(), 100 * 24 * HOUR + 3 * HOUR).await;
    core.scheduler().tick();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        kinds_run(&core),
        [
            JobKind::AppUpdate,
            JobKind::Backup,
            JobKind::IntegrityCheck,
            JobKind::MetricsRollUp,
            JobKind::ModelUpdate,
            JobKind::Retention
        ]
    );
    let outside = tempfile::tempdir().unwrap();
    let core = open(outside.path(), 100 * 24 * HOUR + 12 * HOUR).await;
    core.scheduler().tick();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(kinds_run(&core).is_empty());
}
