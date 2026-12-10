//! FEATURE cpt-noter-feature-core-maintenance, recovery at startup
//! (`cpt-noter-seq-core-db-recovery`): a corrupt database is replaced by the newest backup that
//! passes, and with none that passes the core does not start and the files stay as they are.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{BootError, Core, CoreDeps};
use noter_db::OpenError;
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

fn open(dir: &Path, now: i64) -> Result<Arc<Core>, BootError> {
    let deps = CoreDeps::new(Arc::new(FixedClock::at(now)), Arc::new(Events::default()));
    Core::open(dir, deps).map(Arc::new)
}

async fn corrupt(dir: &Path) {
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.join(format!("noter.db{ext}")));
    }
    std::fs::write(dir.join("noter.db"), vec![0x5a; 8192]).unwrap();
}

async fn backed_up_with_three_kept(dir: &Path) {
    let core = open(dir, 5_000).unwrap();
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let mut m = core
        .settings_get(&settings(), NoArgs {})
        .await
        .unwrap()
        .maintenance;
    m.backups_kept = 3;
    core.settings_update(
        &settings(),
        SettingsUpdateArgs {
            rev: core.settings_get(&settings(), NoArgs {}).await.unwrap().rev,
            section: SettingsSection::Maintenance(m),
        },
    )
    .await
    .unwrap();
    core.scheduler()
        .trigger(noter_jobs::Request::new(
            JobKind::Backup,
            noter_jobs::Trigger::OnDemand,
        ))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
}

// @cpt-algo:cpt-noter-algo-core-maintenance-recover:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_corrupt_database_starts_on_the_newest_passing_backup() {
    let dir = tempfile::tempdir().unwrap();
    backed_up_with_three_kept(dir.path()).await;
    corrupt(dir.path()).await;
    let core = open(dir.path(), 9_000).expect("recovers");
    let kept = core
        .settings_get(&settings(), NoArgs {})
        .await
        .unwrap()
        .maintenance
        .backups_kept;
    assert_eq!(kept, 3, "the setting saved before the backup is back");
    assert!(
        dir.path()
            .join("noter.db.corrupt-0000000000009000")
            .exists(),
        "the corrupt file is kept for repair"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_passing_backup_the_core_does_not_start_and_nothing_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    corrupt(dir.path()).await;
    let err = open(dir.path(), 9_000).err().expect("refuses");
    assert!(matches!(err, BootError::Store(OpenError::Corrupt(_))));
    assert_eq!(
        std::fs::read(dir.path().join("noter.db")).unwrap(),
        vec![0x5a; 8192]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_nightly_check_restores_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    backed_up_with_three_kept(dir.path()).await;
    // The nightly check left its flag; the database itself still opens.
    std::fs::write(dir.path().join("integrity-failed"), b"").unwrap();
    let core = open(dir.path(), 9_000).expect("starts");
    drop(core);
    assert!(dir
        .path()
        .join("noter.db.corrupt-0000000000009000")
        .exists());
    assert!(!dir.path().join("integrity-failed").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_check_without_a_passing_backup_keeps_the_database_running() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path(), 1_000).unwrap());
    std::fs::write(dir.path().join("integrity-failed"), b"").unwrap();
    open(dir.path(), 9_000).expect("keeps running");
    assert!(
        dir.path().join("integrity-failed").exists(),
        "stays visible"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_newer_than_the_backup_comes_back_from_its_files_once() {
    let dir = tempfile::tempdir().unwrap();
    backed_up_with_three_kept(dir.path()).await;
    let call = dir.path().join("audio/call_lost1");
    std::fs::create_dir_all(&call).unwrap();
    std::fs::write(
        call.join("transcript.jsonl"),
        r#"{"id":"seg_1","call_id":"call_lost1","channel":"mic","t0_ms":0,"t1_ms":1500,"text":"We ship Friday","lang":"en","lang_p":0.9,"confidence":0.9,"state":"confirmed","pass":"live","corrections":[]}
"#,
    )
    .unwrap();
    std::fs::write(
        call.join("items.json"),
        r#"[{"id":"itm_1","rev":1,"call":{"id":"call_lost1","title":"Planning","started_at":1000,"call_type":"general"},"kind":"decision","text":"Ship Friday","lang":"en","status":"open","review":"accepted","created_by":"llm","is_engineering":false,"spans":[{"call_id":"call_lost1","channel":null,"t0_ms":0,"t1_ms":1500}]}]"#,
    )
    .unwrap();
    corrupt(dir.path()).await;
    let core = open(dir.path(), 9_000).expect("recovers");
    let list = |core: Arc<Core>| async move {
        core.items_list(
            &settings(),
            ItemsListArgs {
                filter: ItemFilter {
                    call_id: Some(CallId::new("call_lost1")),
                    ..Default::default()
                },
                page: PageRequest::default(),
            },
        )
        .await
        .unwrap()
        .rows
    };
    let rows = list(core.clone()).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "Ship Friday");
    assert_eq!(rows[0].call.title, "Planning");
    drop(core);
    // A second restore from the same files adds nothing.
    corrupt(dir.path()).await;
    let core = open(dir.path(), 9_500).expect("recovers again");
    assert_eq!(list(core).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_restore_search_is_keyword_only_while_the_indexes_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    backed_up_with_three_kept(dir.path()).await;
    let call = dir.path().join("audio/call_lost2");
    std::fs::create_dir_all(&call).unwrap();
    std::fs::write(
        call.join("items.json"),
        r#"[{"id":"itm_2","rev":1,"call":{"id":"call_lost2","title":"Planning","started_at":1000,"call_type":"general"},"kind":"decision","text":"Ship Friday","lang":"en","status":"open","review":"accepted","created_by":"llm","is_engineering":false,"spans":[]}]"#,
    )
    .unwrap();
    corrupt(dir.path()).await;
    let events = Arc::new(Events::default());
    let deps = CoreDeps::new(Arc::new(FixedClock::at(9_000)), events.clone());
    let core = Core::open(dir.path(), deps)
        .map(Arc::new)
        .expect("recovers");
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sets = events.named("degraded:changed");
    assert!(
        sets.iter().any(|s| s.to_string().contains("keyword_only")),
        "keyword-only search is published while the rebuild runs: {sets:?}"
    );
    let runs = core.scheduler().runs().unwrap();
    // The scripted engine cannot embed, so the rebuild fails: search stays keyword-only (the
    // last published set still names it) and the failed run is the retryable record.
    let rebuild = runs
        .iter()
        .find(|r| r.kind == JobKind::IndexRebuild)
        .expect("rebuild ran");
    assert_eq!(rebuild.status, JobRunStatus::Failed);
    assert!(sets.last().unwrap().to_string().contains("keyword_only"));
}
