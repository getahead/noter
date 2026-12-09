//! FEATURE cpt-noter-feature-core-maintenance, update verification
//! (`cpt-noter-algo-core-maintenance-verify`, app and model steps): a failed checksum, smoke
//! test or signature check keeps the working version, and a good update replaces it.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{
    BoxFuture, BundleFile, BundleSpec, ChunkSink, Core, CoreDeps, FetchError, ModelSource, Request,
    Trigger, Updater,
};
use noter_protocol::model::*;
use noter_protocol::*;
use sha2::{Digest, Sha256};

const OLD: &[u8] = b"old weights";
const NEW: &[u8] = b"new weights";

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One bundle whose manifest pins `NEW`; the fetch serves `served`; the smoke test passes or not.
struct Source {
    name: &'static str,
    served: Vec<u8>,
    smoke_ok: bool,
    fetches: AtomicUsize,
}

impl Source {
    fn new(name: &'static str, served: &[u8], smoke_ok: bool) -> Arc<Self> {
        Arc::new(Self {
            name,
            served: served.to_vec(),
            smoke_ok,
            fetches: AtomicUsize::new(0),
        })
    }
}

impl ModelSource for Source {
    fn manifest(&self) -> Vec<BundleSpec> {
        vec![BundleSpec {
            name: self.name.into(),
            files: vec![BundleFile {
                path: "model.bin".into(),
                url: format!("https://huggingface.co/{}/model.bin", self.name),
                size_bytes: NEW.len() as u64,
                sha256: hex(NEW),
            }],
            required_for_capture: false,
        }]
    }
    fn fetch<'a>(
        &'a self,
        _: &'a BundleFile,
        _: u64,
        mut chunk: ChunkSink<'a>,
    ) -> BoxFuture<'a, Result<(), FetchError>> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            chunk(&self.served);
            Ok(())
        })
    }
    fn smoke_test<'a>(
        &'a self,
        _: &'a BundleSpec,
        staged: &'a Path,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        // The staged copy is what is tested, never the live bundle.
        assert!(staged.join("model.bin").is_file());
        let ok = self.smoke_ok;
        Box::pin(async move {
            if ok {
                Ok(())
            } else {
                Err(CoreError::new(ErrorCode::Internal, "smoke test failed"))
            }
        })
    }
}

struct Checked {
    fail: bool,
    installed: AtomicBool,
    checks: AtomicUsize,
}

impl Checked {
    fn new(fail: bool) -> Arc<Self> {
        Arc::new(Self {
            fail,
            installed: AtomicBool::new(false),
            checks: AtomicUsize::new(0),
        })
    }
}

impl Updater for Checked {
    fn ready(&self) -> Option<UpdateInfo> {
        None
    }
    fn install(&self) -> BoxFuture<'_, Result<(), CoreError>> {
        self.installed.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn check(&self) -> BoxFuture<'_, Result<Option<UpdateInfo>, CoreError>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        let fail = self.fail;
        Box::pin(async move {
            if fail {
                Err(CoreError::new(
                    ErrorCode::ChecksumFailed,
                    "signature mismatch",
                ))
            } else {
                Ok(None)
            }
        })
    }
}

fn open(dir: &Path, models: Arc<dyn ModelSource>, updater: Arc<dyn Updater>) -> Arc<Core> {
    let deps = CoreDeps {
        models,
        updater,
        ..CoreDeps::new(
            Arc::new(FixedClock::at(1_790_000_000_000)),
            Arc::new(Events::default()),
        )
    };
    let core = Arc::new(Core::open(dir, deps).expect("core opens"));
    core.start_first_run();
    core
}

fn install(dir: &Path, name: &str, bytes: &[u8]) {
    let live = dir.join("models").join(name);
    std::fs::create_dir_all(&live).unwrap();
    std::fs::write(live.join("model.bin"), bytes).unwrap();
}

async fn run(core: &Core, kind: JobKind) -> JobRunRow {
    let id = core
        .scheduler()
        .trigger(Request::new(kind, Trigger::OnDemand))
        .unwrap()
        .expect("queued");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = core
                .scheduler()
                .runs()
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap();
            if !matches!(row.status, JobRunStatus::Running | JobRunStatus::Queued) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends")
}

fn live_bytes(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join("models").join(name).join("model.bin")).unwrap()
}

fn nothing_left_beside(dir: &Path) {
    let names: Vec<String> = std::fs::read_dir(dir.join("models"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| !n.ends_with(".update") && !n.ends_with(".prev")),
        "staging left behind: {names:?}"
    );
}

// @cpt-algo:cpt-noter-algo-core-maintenance-verify:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checksum_failure_keeps_the_working_bundle() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", OLD);
    let source = Source::new("whisper-turbo", b"corrupt", true);
    let core = open(dir.path(), source, Checked::new(false));
    let row = run(&core, JobKind::ModelUpdate).await;
    assert_eq!(row.status, JobRunStatus::Failed);
    assert_eq!(row.error, Some(ErrorCode::ChecksumFailed));
    assert_eq!(live_bytes(dir.path(), "whisper-turbo"), OLD);
    nothing_left_beside(dir.path());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_smoke_test_keeps_the_working_bundle() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", OLD);
    let core = open(
        dir.path(),
        Source::new("whisper-turbo", NEW, false),
        Checked::new(false),
    );
    let row = run(&core, JobKind::ModelUpdate).await;
    assert_eq!(row.status, JobRunStatus::Failed);
    assert_eq!(live_bytes(dir.path(), "whisper-turbo"), OLD);
    nothing_left_beside(dir.path());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verified_bundle_replaces_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", OLD);
    let core = open(
        dir.path(),
        Source::new("whisper-turbo", NEW, true),
        Checked::new(false),
    );
    let row = run(&core, JobKind::ModelUpdate).await;
    assert_eq!(row.status, JobRunStatus::Succeeded);
    assert_eq!(live_bytes(dir.path(), "whisper-turbo"), NEW);
    nothing_left_beside(dir.path());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_current_bundle_is_not_fetched() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", NEW);
    let source = Source::new("whisper-turbo", NEW, true);
    let core = open(dir.path(), source.clone(), Checked::new(false));
    assert_eq!(
        run(&core, JobKind::ModelUpdate).await.status,
        JobRunStatus::Succeeded
    );
    assert_eq!(source.fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bundle_that_was_never_downloaded_is_left_to_first_run() {
    let dir = tempfile::tempdir().unwrap();
    let source = Source::new("whisper-turbo", NEW, true);
    let core = open(dir.path(), source.clone(), Checked::new(false));
    assert_eq!(
        run(&core, JobKind::ModelUpdate).await.status,
        JobRunStatus::Succeeded
    );
    assert_eq!(source.fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_embedding_model_queues_the_index_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "bge-m3", OLD);
    let core = open(
        dir.path(),
        Source::new("bge-m3", NEW, true),
        Checked::new(false),
    );
    assert_eq!(
        run(&core, JobKind::ModelUpdate).await.status,
        JobRunStatus::Succeeded
    );
    let rebuilds = core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == JobKind::IndexRebuild)
        .count();
    assert_eq!(rebuilds, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_app_update_check_fails_the_run_and_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let updater = Checked::new(true);
    let core = open(
        dir.path(),
        Source::new("whisper-turbo", NEW, true),
        updater.clone(),
    );
    let row = run(&core, JobKind::AppUpdate).await;
    assert_eq!(row.status, JobRunStatus::Failed);
    assert_eq!(row.error, Some(ErrorCode::ChecksumFailed));
    assert_eq!(updater.checks.load(Ordering::SeqCst), 1);
    assert!(!updater.installed.load(Ordering::SeqCst));
}

/// A source and updater that keep every default (no smoke test, no app check).
struct Plain(&'static str);

impl ModelSource for Plain {
    fn manifest(&self) -> Vec<BundleSpec> {
        vec![BundleSpec {
            name: "whisper-turbo".into(),
            files: vec![BundleFile {
                path: "model.bin".into(),
                url: self.0.into(),
                size_bytes: NEW.len() as u64,
                sha256: hex(NEW),
            }],
            required_for_capture: false,
        }]
    }
    fn fetch<'a>(
        &'a self,
        _: &'a BundleFile,
        _: u64,
        mut chunk: ChunkSink<'a>,
    ) -> BoxFuture<'a, Result<(), FetchError>> {
        Box::pin(async move {
            chunk(NEW);
            Ok(())
        })
    }
}

impl Updater for Plain {
    fn ready(&self) -> Option<UpdateInfo> {
        None
    }
    fn install(&self) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_off_the_allow_list_is_refused_and_leaves_the_working_bundle() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", OLD);
    let core = open(
        dir.path(),
        Arc::new(Plain("https://example.com/model.bin")),
        Arc::new(Plain("")),
    );
    let row = run(&core, JobKind::ModelUpdate).await;
    assert_eq!(row.status, JobRunStatus::Failed);
    assert_eq!(live_bytes(dir.path(), "whisper-turbo"), OLD);
    nothing_left_beside(dir.path());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_smoke_test_and_app_check_pass() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "whisper-turbo", OLD);
    let core = open(
        dir.path(),
        Arc::new(Plain("https://huggingface.co/whisper-turbo/model.bin")),
        Arc::new(Plain("")),
    );
    assert_eq!(
        run(&core, JobKind::ModelUpdate).await.status,
        JobRunStatus::Succeeded
    );
    assert_eq!(live_bytes(dir.path(), "whisper-turbo"), NEW);
    assert_eq!(
        run(&core, JobKind::AppUpdate).await.status,
        JobRunStatus::Succeeded
    );
}
