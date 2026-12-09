//! `storage_move` (core-credentials-privacy storage flow): the media folders are copied and
//! verified, the path switches through the settings writer, the old copy goes, and a failed
//! copy keeps the old path.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{
    BoxFuture, BundleFile, BundleSpec, ChunkSink, Core, CoreDeps, EnvironmentReading, FetchError,
    ModelSource, NativeServices,
};
use noter_engine_client::scripted::ScriptedEngine;
use noter_engine_client::EngineLauncher;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;

struct World {
    core: Arc<Core>,
    engine: ScriptedEngine,
}

fn open(data: &Path, root: &Path) -> World {
    let engine = ScriptedEngine::new().with_container(root);
    let deps = CoreDeps {
        models_dir: Some(root.join("models")),
        engine: Arc::new(engine.clone()),
        ..CoreDeps::new(
            Arc::new(FixedClock::at(1_790_000_000_000)),
            Arc::new(Events::default()),
        )
    };
    let core = Arc::new(Core::open(data, deps).expect("core opens"));
    core.start_first_run();
    World { core, engine }
}

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let file = root.join(rel);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, bytes).unwrap();
}

async fn move_to(w: &World, path: &Path) -> Result<JobAccepted, CoreError> {
    let args = StorageMoveArgs {
        path: Some(path.display().to_string()),
    };
    w.core.storage_move(&ctx(), args).await
}

/// Waits for the run to finish (the copy runs on blocking threads, so time cannot be skipped).
async fn finished(w: &World, run: &JobRunId) -> JobRunStatus {
    for _ in 0..400 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let rows = w.core.scheduler().runs().unwrap();
        if let Some(r) = rows.iter().find(|r| r.id == *run) {
            if !matches!(r.status, JobRunStatus::Queued | JobRunStatus::Running) {
                return r.status;
            }
        }
    }
    panic!("the storage move never finished");
}

async fn stored_path(w: &World) -> String {
    let settings = w.core.settings_get(&ctx(), NoArgs {}).await.unwrap();
    settings.general.storage_path
}

#[tokio::test]
async fn a_move_copies_verifies_switches_the_root_and_removes_the_old_copy() {
    let data = tempfile::tempdir().unwrap();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(old.path(), "audio/call_1/mic.m4a", b"recording");
    put(old.path(), "models/bge-m3/weights.bin", b"weights");
    put(old.path(), "engine-io/req/result.json", b"{}");
    let w = open(data.path(), old.path());
    let target = new.path().join("Noter");

    let accepted = move_to(&w, &target).await.unwrap();

    assert_eq!(
        finished(&w, &accepted.job_run_id).await,
        JobRunStatus::Succeeded
    );
    let root = target.canonicalize().unwrap();
    assert_eq!(
        std::fs::read(root.join("audio/call_1/mic.m4a")).unwrap(),
        b"recording"
    );
    assert_eq!(
        std::fs::read(root.join("models/bge-m3/weights.bin")).unwrap(),
        b"weights"
    );
    assert!(root.join("engine-io/req/result.json").is_file());
    assert!(
        !old.path().join("audio").exists(),
        "the old copy is deleted"
    );
    assert_eq!(w.engine.container(), Some(root.clone()));
    assert_eq!(stored_path(&w).await, root.display().to_string());
}

#[tokio::test]
async fn a_core_opened_later_uses_the_stored_media_root() {
    let data = tempfile::tempdir().unwrap();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(old.path(), "audio/call_1/mic.m4a", b"recording");
    let w = open(data.path(), old.path());
    let accepted = move_to(&w, &new.path().join("Noter")).await.unwrap();
    assert_eq!(
        finished(&w, &accepted.job_run_id).await,
        JobRunStatus::Succeeded
    );
    w.core.shutdown().await;
    drop(w);

    let again = open(data.path(), old.path());

    let root = new.path().join("Noter").canonicalize().unwrap();
    assert_eq!(again.engine.container(), Some(root));
}

#[tokio::test]
async fn a_cloud_synced_destination_is_refused_before_anything_is_touched() {
    let data = tempfile::tempdir().unwrap();
    let old = tempfile::tempdir().unwrap();
    let w = open(data.path(), old.path());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    for cloud in [
        "Library/Mobile Documents/com~apple~CloudDocs/Noter",
        "Library/CloudStorage/OneDrive/Noter",
        "Dropbox/Noter",
    ] {
        let err = move_to(&w, &home.join(cloud)).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageInCloudFolder, "{cloud}");
    }
    assert!(!home.join("Dropbox/Noter").exists());
}

#[tokio::test]
async fn a_cancelled_panel_and_unusable_destinations_are_refused() {
    let data = tempfile::tempdir().unwrap();
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let w = open(data.path(), old.path());
    let cancelled = w
        .core
        .storage_move(&ctx(), StorageMoveArgs { path: None })
        .await;
    assert_eq!(cancelled.unwrap_err().code, ErrorCode::Cancelled);
    // The current root, a folder inside a moving folder and a folder that already holds media.
    for bad in [old.path().to_path_buf(), old.path().join("audio/inside")] {
        let err = move_to(&w, &bad).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput, "{}", bad.display());
    }
    put(new.path(), "audio/other/mic.m4a", b"theirs");
    assert_eq!(
        move_to(&w, new.path()).await.unwrap_err().code,
        ErrorCode::InvalidInput
    );
    assert_eq!(stored_path(&w).await, "~/Library/Application Support/Noter");
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_copy_keeps_the_old_path_and_removes_what_it_copied() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().unwrap();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(old.path(), "audio/call_1/mic.m4a", b"recording");
    put(old.path(), "audio/call_2/mic.m4a", b"unreadable");
    let locked = old.path().join("audio/call_2/mic.m4a");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let w = open(data.path(), old.path());
    let target = new.path().join("Noter");

    let accepted = move_to(&w, &target).await.unwrap();

    assert_eq!(
        finished(&w, &accepted.job_run_id).await,
        JobRunStatus::Failed
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        old.path().join("audio/call_1/mic.m4a").is_file(),
        "the source is intact"
    );
    assert!(
        !target.join("audio").exists(),
        "the partial copy is removed"
    );
    assert_eq!(w.engine.container(), Some(old.path().to_path_buf()));
    assert_eq!(stored_path(&w).await, "~/Library/Application Support/Noter");
}

/// A machine with plenty of free disk, so a download can start.
struct Roomy;

impl NativeServices for Roomy {
    fn permission(&self, _: PermissionKind) -> PermissionState {
        PermissionState::NotAsked
    }
    fn request_permission(&self, _: PermissionKind) -> BoxFuture<'_, PermissionState> {
        Box::pin(async { PermissionState::NotAsked })
    }
    fn environment(&self) -> EnvironmentReading {
        EnvironmentReading {
            disk_free_mb: 90_000,
            ..EnvironmentReading::default()
        }
    }
    fn set_login_item(&self, _: bool) -> Result<(), CoreError> {
        Ok(())
    }
}

/// A model source whose one fetch waits until `release` is set, so a download stays running.
struct Held {
    release: Arc<std::sync::atomic::AtomicBool>,
}

impl ModelSource for Held {
    fn manifest(&self) -> Vec<BundleSpec> {
        vec![BundleSpec {
            name: "whisper-turbo".into(),
            files: vec![BundleFile {
                path: "model.bin".into(),
                url: "https://huggingface.co/whisper-turbo/model.bin".into(),
                size_bytes: 8,
                sha256: "0".repeat(64),
            }],
            required_for_capture: true,
        }]
    }
    fn fetch<'a>(
        &'a self,
        _: &'a BundleFile,
        _: u64,
        _: ChunkSink<'a>,
    ) -> BoxFuture<'a, Result<(), FetchError>> {
        Box::pin(async move {
            while !self.release.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(FetchError::Offline)
        })
    }
}

/// What a refused switch must leave: the old copy and path, the engine at the old root, and
/// nothing at the destination.
async fn assert_move_undone(w: &World, old: &Path, target: &Path) {
    assert!(
        old.join("audio/call_1/mic.m4a").is_file(),
        "the source is intact"
    );
    assert!(!target.join("audio").exists(), "the copy is removed");
    assert_eq!(w.engine.container(), Some(old.to_path_buf()));
    assert_eq!(stored_path(w).await, "~/Library/Application Support/Noter");
}

#[tokio::test]
async fn a_refused_settings_write_puts_the_media_root_back_and_removes_the_copy() {
    let data = tempfile::tempdir().unwrap();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(old.path(), "audio/call_1/mic.m4a", b"recording");
    let w = open(data.path(), old.path());
    noter_db::rusqlite::Connection::open(data.path().join("noter.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_general BEFORE INSERT ON settings WHEN NEW.key = 'general' \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let target = new.path().join("Noter");

    let accepted = move_to(&w, &target).await.unwrap();

    assert_eq!(
        finished(&w, &accepted.job_run_id).await,
        JobRunStatus::Failed
    );
    assert_move_undone(&w, old.path(), &target).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_model_download_refuses_the_switch_and_the_move_is_undone() {
    let data = tempfile::tempdir().unwrap();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    put(old.path(), "audio/call_1/mic.m4a", b"recording");
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let engine = ScriptedEngine::new().with_container(old.path());
    let deps = CoreDeps {
        models_dir: Some(old.path().join("models")),
        native: Arc::new(Roomy),
        models: Arc::new(Held {
            release: release.clone(),
        }),
        engine: Arc::new(engine.clone()),
        ..CoreDeps::new(
            Arc::new(FixedClock::at(1_790_000_000_000)),
            Arc::new(Events::default()),
        )
    };
    let core = Arc::new(Core::open(data.path(), deps).expect("core opens"));
    core.start_first_run();
    let w = World { core, engine };
    let first_run = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::FirstRun,
        },
    };
    w.core
        .models_download(
            &first_run,
            ModelsDownloadArgs {
                action: DownloadAction::Start,
                bundles: None,
            },
        )
        .await
        .unwrap();
    let target = new.path().join("Noter");

    let accepted = move_to(&w, &target).await.unwrap();

    assert_eq!(
        finished(&w, &accepted.job_run_id).await,
        JobRunStatus::Failed
    );
    assert_move_undone(&w, old.path(), &target).await;
    release.store(true, std::sync::atomic::Ordering::SeqCst);
}
