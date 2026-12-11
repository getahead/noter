//! FEATURE cpt-noter-feature-core-knowledge: folder sources through the five commands, the native
//! folder panel, the `source_sync` job on the scheduler and the scripted engine's bge-m3 vectors
//! (slice 1); indexed and live MCP sources over the scripted `McpSource`, Keychain token
//! references and revocation (slice 2); the real streamable-HTTP transport against a local
//! server (slice 3).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use noter_core::{
    BoxFuture, Clock, Core, CoreDeps, EventEmitter, HttpMcp, Listing, McpAudit, McpError, McpPage,
    McpRemote, McpSource, MemorySecrets, NativeOps, SaveKind, ScriptedMcp, ScriptedPage,
    ScriptedServer, SecretStore,
};
use noter_engine_client::scripted::ScriptedEngine;
use noter_llm::mcp_stub::{StubRequest, StubResponse, StubServer};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::Value;

const T0: i64 = 1_790_000_000_000;

struct StepClock(AtomicI64);

impl Clock for StepClock {
    fn now(&self) -> TimestampMs {
        TimestampMs(self.0.load(Ordering::SeqCst))
    }
}

#[derive(Default)]
struct Events {
    recorded: Mutex<Vec<(&'static str, Value)>>,
    pause: Mutex<Option<EventPause>>,
}

type PausePredicate = dyn FnMut(&str, &Value) -> bool + Send;

struct EventPause {
    matches: Box<PausePredicate>,
    reached: Arc<tokio::sync::Notify>,
    release: std::sync::mpsc::Receiver<()>,
}

impl EventEmitter for Events {
    fn emit(&self, event: &'static str, payload: Value) {
        let pause = {
            let mut slot = self.pause.lock().unwrap();
            if slot.as_mut().is_some_and(|p| (p.matches)(event, &payload)) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            pause.reached.notify_one();
            let _ = pause.release.recv();
        }
        self.recorded.lock().unwrap().push((event, payload));
    }
}

impl Events {
    fn pause_source_status(
        &self,
        status: &'static str,
    ) -> (Arc<tokio::sync::Notify>, std::sync::mpsc::Sender<()>) {
        self.pause_on(move |event, payload| {
            event == "entity:changed"
                && payload["source"]["status"]["type"] == status
                && payload["source"]["last_sync_at"].is_number()
        })
    }

    fn pause_on(
        &self,
        matches: impl FnMut(&str, &Value) -> bool + Send + 'static,
    ) -> (Arc<tokio::sync::Notify>, std::sync::mpsc::Sender<()>) {
        let reached = Arc::new(tokio::sync::Notify::new());
        let (release, wait) = std::sync::mpsc::channel();
        *self.pause.lock().unwrap() = Some(EventPause {
            matches: Box::new(matches),
            reached: reached.clone(),
            release: wait,
        });
        (reached, release)
    }

    fn named(&self, name: &str) -> Vec<Value> {
        let all = self.recorded.lock().unwrap();
        all.iter()
            .filter(|(e, _)| *e == name)
            .map(|(_, p)| p.clone())
            .collect()
    }
}

/// The open panel: answers the folder, or is closed.
struct Panel {
    folder: PathBuf,
    cancel: AtomicBool,
}

impl NativeOps for Panel {
    fn save_panel<'a>(&'a self, _: &'a str, kind: SaveKind) -> BoxFuture<'a, Option<PathBuf>> {
        assert_eq!(kind, SaveKind::Folder);
        let answer = (!self.cancel.load(Ordering::SeqCst)).then(|| self.folder.clone());
        Box::pin(async move { answer })
    }
}

struct Rig {
    core: Arc<Core>,
    events: Arc<Events>,
    clock: Arc<StepClock>,
    panel: Arc<Panel>,
    folder: PathBuf,
    mcp: Arc<ScriptedMcp>,
    secrets: Arc<MemorySecrets>,
    _dir: tempfile::TempDir,
}

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

/// A core with a scripted engine, and a folder holding the six fixture formats plus files the
/// index leaves out (hidden, unsupported).
async fn open() -> Rig {
    open_over(None).await
}

/// [`open`] with `transport` in place of the scripted MCP servers.
async fn open_over(transport: Option<Arc<dyn McpSource>>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Specs");
    std::fs::create_dir(&folder).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../noter-knowledge/tests/fixtures");
    for f in std::fs::read_dir(fixtures).unwrap() {
        let f = f.unwrap().path();
        std::fs::copy(&f, folder.join(f.file_name().unwrap())).unwrap();
    }
    std::fs::create_dir(folder.join(".git")).unwrap();
    std::fs::write(folder.join(".git/notes.md"), "# hidden").unwrap();
    std::fs::write(folder.join("photo.png"), "not text").unwrap();
    let data = dir.path().join("data");
    let events = Arc::new(Events::default());
    let clock = Arc::new(StepClock(AtomicI64::new(T0)));
    let panel = Arc::new(Panel {
        folder: folder.clone(),
        cancel: AtomicBool::new(false),
    });
    let now = clock.clone();
    let mcp = Arc::new(ScriptedMcp::new(Arc::new(move || now.now())));
    let secrets = Arc::new(MemorySecrets::default());
    let deps = CoreDeps {
        engine: Arc::new(ScriptedEngine::new().with_container(&data)),
        native_ops: panel.clone(),
        mcp_source: transport.unwrap_or_else(|| mcp.clone()),
        secrets: secrets.clone(),
        ..CoreDeps::new(clock.clone(), events.clone())
    };
    let core = Arc::new(Core::open(&data, deps).unwrap());
    core.start_first_run();
    Rig {
        core,
        events,
        clock,
        panel,
        folder,
        mcp,
        secrets,
        _dir: dir,
    }
}

type Conn = noter_db::rusqlite::Connection;

fn read<T: Send + 'static>(
    core: &Core,
    f: impl FnOnce(&Conn) -> noter_db::rusqlite::Result<T> + Send + 'static,
) -> T {
    core.store().read(f).unwrap()
}

fn count(core: &Core, sql: &'static str) -> i64 {
    read(core, move |c| c.query_row(sql, [], |r| r.get(0)))
}

/// Each document's file name with its chunk ids.
fn chunk_ids(core: &Core) -> BTreeMap<String, Vec<String>> {
    read(core, |c| {
        let mut st = c.prepare(
            "SELECT d.uri, ch.id FROM documents d JOIN doc_chunks ch ON ch.document_id = d.id
             ORDER BY ch.rowid",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (uri, id) = row?;
            let name = Path::new(&uri)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            out.entry(name).or_default().push(id);
        }
        Ok(out)
    })
}

fn folder_args() -> SourceAddFolderArgs {
    SourceAddFolderArgs {
        path: None,
        privacy: PrivacyClass::Normal,
        scope: SourceScope::AllCalls,
    }
}

impl Rig {
    async fn source(&self) -> Option<SourceRow> {
        let list = self.core.sources_list(&ctx(), NoArgs {}).await.unwrap();
        list.sources.into_iter().next()
    }

    /// Waits until the source satisfies `done`.
    async fn until(&self, done: impl Fn(&SourceRow) -> bool) -> SourceRow {
        self.until_within(15_000, done).await
    }

    /// `until` with its own bound in milliseconds.
    async fn until_within(&self, ms: u64, done: impl Fn(&SourceRow) -> bool) -> SourceRow {
        for _ in 0..ms / 10 {
            if let Some(row) = self.source().await.filter(|r| done(r)) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "the source never settled: {:?}; scheduler runs: {:?}",
            self.source().await,
            self.core.scheduler().runs()
        );
    }

    /// Waits for a successful sync at `at` and its scheduler run to finish before reindexing.
    async fn synced_at(&self, at: i64) -> SourceRow {
        self.until(|r| {
            if r.status != SourceStatus::Idle || r.last_sync_at != Some(TimestampMs(at)) {
                return false;
            }
            // Idle is committed before the handler returns; reindexing then can resend work.
            let id = r.id.clone();
            read(&self.core, move |c| {
                c.query_row(
                    "SELECT NOT EXISTS (
                        SELECT 1 FROM job_runs r JOIN jobs j ON j.id = r.job_id
                        WHERE j.kind = 'source_sync' AND r.subject = ?1
                          AND r.finished_at IS NULL
                    )",
                    [id.as_str()],
                    |r| r.get(0),
                )
            })
        })
        .await
    }

    async fn add(&self) -> SourceRow {
        let row = self
            .core
            .source_add_folder(&ctx(), folder_args())
            .await
            .unwrap();
        self.synced_at(T0).await;
        row
    }

    async fn reindex(&self, at: i64, id: &SourceId) {
        self.clock.0.store(at, Ordering::SeqCst);
        let args = SourceIdArgs {
            source_id: id.clone(),
        };
        self.core.source_reindex(&ctx(), args).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_folder_is_indexed_in_six_formats_with_progress_count_and_last_sync() {
    let rig = open().await;
    let row = rig
        .core
        .source_add_folder(&ctx(), folder_args())
        .await
        .unwrap();
    assert_eq!(
        (row.status.clone(), row.last_sync_at, row.name.as_str()),
        (SourceStatus::Idle, None, "Specs")
    );
    let done = rig.synced_at(T0).await;
    assert_eq!(done.documents, 6);

    // Every format, with its title and headings in front of the text.
    let titles: Vec<String> = read(&rig.core, |c| {
        let mut st = c.prepare("SELECT title FROM documents ORDER BY title")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    });
    assert_eq!(
        titles,
        [
            "Design Spec",
            "Install Guide",
            "Release Notes",
            "notes",
            "report",
            "retry"
        ]
    );
    let heading: String = read(&rig.core, |c| {
        c.query_row(
            "SELECT text FROM doc_chunks WHERE heading_path = '[\"Setup\",\"macOS\"]'",
            [],
            |r| r.get(0),
        )
    });
    assert!(
        heading.starts_with("Install Guide › Setup › macOS\n\n"),
        "{heading}"
    );
    assert_eq!(
        count(
            &rig.core,
            "SELECT COUNT(*) FROM doc_chunks WHERE embedding IS NULL"
        ),
        0
    );
    assert_eq!(
        count(&rig.core, "SELECT COUNT(*) FROM doc_vec"),
        count(&rig.core, "SELECT COUNT(*) FROM doc_chunks")
    );
    let run: (i64, i64, i64, Option<String>) = read(&rig.core, |c| {
        c.query_row(
            "SELECT added, changed, removed, error FROM sync_runs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
    });
    assert_eq!(run, (6, 0, 0, None));

    // Settings heard the indexing progress and the job its run; neither carries file text.
    let sources = rig.events.named("entity:changed");
    assert!(sources.iter().any(
        |e| e["source"]["status"]["type"] == "indexing" && e["source"]["status"]["total"] == 6
    ));
    let progress = rig.events.named("jobs:progress");
    assert!(progress
        .iter()
        .any(|p| p["run"]["kind"] == "source_sync" && p["run"]["counts"][0]["label"] == "added"));
    let all = format!("{sources:?}{progress:?}");
    let file_text = ["websockets", "Quarterly", "backoff", "system extension"];
    assert!(
        file_text.iter().all(|phrase| !all.contains(phrase)),
        "file text leaked into an event"
    );
    let logged: Vec<String> = read(&rig.core, |c| {
        let mut st = c.prepare(
            "SELECT summary || coalesce(after, '') FROM changes WHERE entity_type = 'source'",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    });
    assert!(logged.len() >= 8, "{logged:?}");
    assert!(logged
        .iter()
        .all(|l| !l.contains("websockets") && !l.contains("Install Guide")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changing_one_file_re_embeds_only_that_file_and_same_content_adds_nothing() {
    let rig = open().await;
    let row = rig.add().await;
    let before = chunk_ids(&rig.core);
    assert_eq!(before.len(), 6);

    std::fs::write(
        rig.folder.join("guide.md"),
        "# Install Guide\n\nNew single section.\n",
    )
    .unwrap();
    // Same bytes under a new modification time: hashed again and found unchanged.
    let later = SystemTime::now() + Duration::from_secs(60);
    let expected_modified = later.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    for name in ["guide.md", "notes.txt"] {
        std::fs::File::options()
            .write(true)
            .open(rig.folder.join(name))
            .unwrap()
            .set_modified(later)
            .unwrap();
    }
    std::fs::remove_file(rig.folder.join("retry.rs")).unwrap();
    rig.reindex(T0 + 1_000, &row.id).await;
    let after = rig.synced_at(T0 + 1_000).await;
    let stored_modified: i64 = read(&rig.core, |c| {
        c.query_row(
            "SELECT modified_at FROM documents WHERE uri LIKE '%/notes.txt'",
            [],
            |r| r.get(0),
        )
    });
    assert_eq!(stored_modified, expected_modified);
    assert_eq!(after.documents, 5);

    let now = chunk_ids(&rig.core);
    assert_ne!(now["guide.md"], before["guide.md"]);
    assert_eq!(now["guide.md"].len(), 1);
    for name in ["notes.txt", "page.html", "report.pdf", "spec.docx"] {
        assert_eq!(now[name], before[name], "{name} was re-embedded");
    }
    assert!(!now.contains_key("retry.rs"));
    // Over every run since the first (the watcher may have run one of its own): one changed
    // document, one removed, nothing added.
    let runs: (i64, i64, i64) = read(&rig.core, |c| {
        c.query_row(
            "SELECT SUM(added), SUM(changed), SUM(removed) FROM sync_runs
             WHERE rowid > (SELECT MIN(rowid) FROM sync_runs)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    });
    assert_eq!(runs, (0, 1, 1));
    assert_eq!(
        count(&rig.core, "SELECT COUNT(*) FROM doc_vec"),
        count(&rig.core, "SELECT COUNT(*) FROM doc_chunks")
    );
}

// cpt-noter-algo-core-knowledge-sync-v2: one bad file must not starve later files or pruning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_files_are_counted_and_skipped_without_stopping_folder_sync() {
    let rig = open().await;
    for (name, bytes) in [
        ("00-malformed.pdf", b"not a PDF".as_slice()),
        ("01-empty.docx", b"".as_slice()),
        ("~$report.docx", b"Word lock file".as_slice()),
    ] {
        std::fs::write(rig.folder.join(name), bytes).unwrap();
    }
    std::fs::write(
        rig.folder.join("~z-valid.md"),
        "# Later document\n\nStill indexed.",
    )
    .unwrap();
    let row = rig
        .core
        .source_add_folder(&ctx(), folder_args())
        .await
        .unwrap();
    let settled = rig
        .until(|r| r.last_sync_at.is_some() || matches!(r.status, SourceStatus::Failed { .. }))
        .await;
    assert_eq!(settled.status, SourceStatus::Idle);
    assert_eq!(settled.last_sync_at, Some(TimestampMs(T0)));
    assert_eq!(settled.documents, 7);
    let before = chunk_ids(&rig.core);
    assert!(before.contains_key("~z-valid.md"));
    assert_eq!(before.len(), 7);

    // A previously indexed file becomes unreadable, another vanishes, and a later file arrives.
    std::fs::write(rig.folder.join("spec.docx"), b"broken Word document").unwrap();
    std::fs::File::options()
        .write(true)
        .open(rig.folder.join("spec.docx"))
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(60))
        .unwrap();
    std::fs::remove_file(rig.folder.join("retry.rs")).unwrap();
    std::fs::write(
        rig.folder.join("~zz-new.md"),
        "# New document\n\nAfter the lock file.",
    )
    .unwrap();
    for at in [T0 + 1_000, T0 + 2_000] {
        rig.reindex(at, &row.id).await;
        let settled = rig
            .until(|r| {
                (r.status == SourceStatus::Idle && r.last_sync_at == Some(TimestampMs(at)))
                    || matches!(r.status, SourceStatus::Failed { .. })
            })
            .await;
        assert_eq!(settled.status, SourceStatus::Idle);
        assert_eq!(settled.last_sync_at, Some(TimestampMs(at)));
        assert_eq!(settled.documents, 7);
    }
    let after = chunk_ids(&rig.core);
    assert_eq!(after["spec.docx"], before["spec.docx"]);
    assert!(!after.contains_key("retry.rs"));
    assert!(after.contains_key("~zz-new.md"));
    assert_eq!(after.len(), 7);
    assert_eq!(
        count(
            &rig.core,
            "SELECT COUNT(*) FROM sync_runs WHERE error IS NOT NULL"
        ),
        0
    );
    let progress = rig.events.named("jobs:progress");
    assert!(progress.iter().any(|p| p["run"]["status"] == "succeeded"
        && p["run"]["counts"].as_array().is_some_and(|counts| {
            counts
                .iter()
                .any(|c| c["label"] == "skipped" && c["n"].as_u64().is_some_and(|n| n >= 4))
        })));
    assert!(!format!("{progress:?}").contains("Word lock file"));

    // A skipped file is retried after repair; failure never stores a successful hash.
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../noter-knowledge/tests/fixtures/spec.docx"),
        rig.folder.join("01-empty.docx"),
    )
    .unwrap();
    rig.reindex(T0 + 3_000, &row.id).await;
    assert_eq!(rig.synced_at(T0 + 3_000).await.documents, 8);
    assert!(chunk_ids(&rig.core).contains_key("01-empty.docx"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_indexed_file_is_skipped_and_keeps_its_previous_document() {
    let rig = open().await;
    let row = rig.add().await;
    let before = chunk_ids(&rig.core);
    let pdf = rig.folder.join("report.pdf");
    let original = std::fs::read(&pdf).unwrap();
    std::fs::write(&pdf, b"not a readable PDF").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&pdf)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(60))
        .unwrap();

    rig.reindex(T0 + 1, &row.id).await;
    let done = rig.synced_at(T0 + 1).await;

    assert_eq!(done.documents, 6);
    assert_eq!(chunk_ids(&rig.core)["report.pdf"], before["report.pdf"]);
    assert_eq!(last_run(&rig.core), (0, 0, 0, None));

    std::fs::write(&pdf, original).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_picker_writes_nothing() {
    let rig = open().await;
    rig.panel.cancel.store(true, Ordering::SeqCst);
    let changes = count(&rig.core, "SELECT COUNT(*) FROM changes");
    let e = rig
        .core
        .source_add_folder(&ctx(), folder_args())
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled);
    assert!(rig.source().await.is_none());
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM changes"), changes);
    assert!(rig.events.named("entity:changed").is_empty());

    // A limited scope names known call types only; nothing is asked or written otherwise.
    let unknown = SourceAddFolderArgs {
        scope: SourceScope::Limited {
            call_types: vec![CallTypeId("no_such_type".into())],
            people: vec![],
        },
        ..folder_args()
    };
    let e = rig
        .core
        .source_add_folder(&ctx(), unknown)
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidInput);
    assert!(rig.source().await.is_none());

    // A supplied path is checked, never taken as a grant.
    let missing = SourceAddFolderArgs {
        path: Some("/no/such/folder".into()),
        ..folder_args()
    };
    let e = rig
        .core
        .source_add_folder(&ctx(), missing)
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    assert!(rig.source().await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_folder_fails_with_its_code_and_keeps_the_last_sync_until_retry() {
    let rig = open().await;
    let row = rig.add().await;
    let moved = rig.folder.with_file_name("Moved");
    std::fs::rename(&rig.folder, &moved).unwrap();
    rig.reindex(T0 + 5_000, &row.id).await;
    let failed = rig
        .until(|r| matches!(r.status, SourceStatus::Failed { .. }))
        .await;
    assert_eq!(
        failed.status,
        SourceStatus::Failed {
            code: ErrorCode::SourceSyncFailed,
            at: TimestampMs(T0 + 5_000)
        }
    );
    // The previous successful sync and its documents stay: a failed listing deletes nothing.
    assert_eq!(
        (failed.last_sync_at, failed.documents),
        (Some(TimestampMs(T0)), 6)
    );
    // A watcher may start another run after Failed was read, before its error is checked.
    let (reached, release) = rig.events.pause_source_status("indexing");
    rig.reindex(T0 + 5_000, &row.id).await;
    tokio::time::timeout(Duration::from_secs(15), reached.notified())
        .await
        .expect("the next sync never started");
    let id = row.id.clone();
    let error: Option<String> = read(&rig.core, move |c| {
        c.query_row(
            "SELECT error FROM sync_runs WHERE source_id = ?1 AND finished_at IS NOT NULL
             ORDER BY rowid DESC LIMIT 1",
            [id.as_str()],
            |r| r.get(0),
        )
    });
    drop(release);
    assert_eq!(error.as_deref(), Some("source_sync_failed"));

    // The drive is back: retry goes through indexing to idle.
    std::fs::rename(&moved, &rig.folder).unwrap();
    rig.reindex(T0 + 9_000, &row.id).await;
    let back = rig.synced_at(T0 + 9_000).await;
    assert_eq!(back.documents, 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_update_is_a_conflict_without_a_write_or_event() {
    let rig = open().await;
    let row = rig.add().await;
    let heard = rig.events.named("entity:changed").len();
    let edit = |rev: Rev| SourceUpdateArgs {
        source_id: row.id.clone(),
        rev,
        name: None,
        schedule: None,
        privacy: Some(PrivacyClass::Sensitive),
        scope: Some(SourceScope::Limited {
            call_types: vec![CallTypeId("planning".into())],
            people: vec![],
        }),
    };
    let current = rig.source().await.unwrap();
    let stale = rig
        .core
        .source_update(&ctx(), edit(Rev(current.rev.0 + 5)))
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    assert_eq!(
        stale.detail,
        Some(ErrorDetail::Conflict {
            current_rev: current.rev
        })
    );
    // A watcher sync may write its own status rows meanwhile; the edit wrote nothing.
    assert_eq!(
        count(
            &rig.core,
            "SELECT COUNT(*) FROM changes WHERE reason = 'source_update'"
        ),
        0
    );
    let heard: Vec<Value> = rig.events.named("entity:changed")[heard..].to_vec();
    assert!(heard
        .iter()
        .all(|e| e["source"]["rev"] == current.rev.0 && e["source"]["privacy"] == "normal"));

    let updated = rig
        .core
        .source_update(&ctx(), edit(current.rev))
        .await
        .unwrap();
    assert_eq!(
        (updated.privacy, updated.rev),
        (PrivacyClass::Sensitive, Rev(current.rev.0 + 1))
    );
    let last = rig.events.named("entity:changed").pop().unwrap();
    assert_eq!(last["source"]["privacy"], "sensitive");
    assert_eq!(
        count(
            &rig.core,
            "SELECT COUNT(*) FROM doc_vec WHERE privacy_class = 'sensitive'"
        ),
        count(&rig.core, "SELECT COUNT(*) FROM doc_chunks")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_deletes_the_index_stops_the_source_and_leaves_the_files() {
    let rig = open().await;
    let row = rig.add().await;
    let args = SourceIdArgs {
        source_id: row.id.clone(),
    };
    let removed = rig.core.source_remove(&ctx(), args.clone()).await.unwrap();
    assert_eq!(removed, DeleteResult { deleted: 7 });
    assert!(rig.source().await.is_none());
    for table in [
        "SELECT COUNT(*) FROM documents",
        "SELECT COUNT(*) FROM doc_chunks",
        "SELECT COUNT(*) FROM doc_vec",
        "SELECT COUNT(*) FROM sync_runs",
    ] {
        assert_eq!(count(&rig.core, table), 0, "{table}");
    }
    let last = rig.events.named("entity:changed").pop().unwrap();
    assert_eq!(
        (&last["type"], &last["kind"]),
        (&"removed".into(), &"source".into())
    );
    assert!(rig.folder.join("guide.md").exists());
    for e in [
        rig.core
            .source_reindex(&ctx(), args.clone())
            .await
            .unwrap_err(),
        rig.core.source_remove(&ctx(), args).await.unwrap_err(),
    ] {
        assert_eq!(e.code, ErrorCode::NotFound);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_source_cleanup_stays_excluded_and_can_resume() {
    let rig = open().await;
    let row = rig.add().await;
    let meta = noter_db::ChangeMeta {
        actor: Actor::You,
        summary: "install cleanup failure fixture".into(),
        reason: "test".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    };
    rig.core
        .store()
        .write_with(meta.clone(), |tx| {
            let (document, heading, text, normalized, tokens, embedding): (
                String,
                String,
                String,
                String,
                i64,
                Vec<u8>,
            ) = tx
                .query_row(
                    "SELECT document_id, heading_path, text, text_norm, token_count, embedding
                     FROM doc_chunks LIMIT 1",
                    [],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .map_err(|error| CoreError::new(ErrorCode::Internal, error.to_string()))?;
            for index in 0..600 {
                tx.execute(
                    "INSERT INTO doc_chunks (id, document_id, heading_path, text, text_norm,
                         token_count, embedding) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    noter_db::rusqlite::params![
                        format!("chk_cleanup_fixture_{index}"),
                        document,
                        heading,
                        text,
                        normalized,
                        tokens,
                        embedding,
                    ],
                )
                .map_err(|error| CoreError::new(ErrorCode::Internal, error.to_string()))?;
            }
            tx.execute_batch(
                "CREATE TABLE fail_chunk_delete_counter (remaining INTEGER NOT NULL);
                 INSERT INTO fail_chunk_delete_counter VALUES (513);
                 CREATE TRIGGER fail_chunk_delete BEFORE DELETE ON doc_chunks BEGIN
                   UPDATE fail_chunk_delete_counter SET remaining = remaining - 1;
                   SELECT CASE WHEN (SELECT remaining FROM fail_chunk_delete_counter) = 0
                     THEN RAISE(ABORT, 'test cleanup failure') END;
                 END;",
            )
            .map_err(|error| CoreError::new(ErrorCode::Internal, error.to_string()))?;
            Ok((
                (),
                vec![noter_db::Logged {
                    entity_type: "test",
                    entity_id: "cleanup-fixture".into(),
                    field: Some("trigger".into()),
                    before: None,
                    after: Some("installed".into()),
                    delta: None,
                }],
            ))
        })
        .unwrap();

    let args = SourceIdArgs {
        source_id: row.id.clone(),
    };
    assert!(rig.core.source_remove(&ctx(), args.clone()).await.is_err());
    assert_eq!(count(&rig.core, "SELECT removing FROM sources"), 1);
    assert!(rig.source().await.is_some());
    assert!(count(&rig.core, "SELECT COUNT(*) FROM doc_chunks") < 606);
    assert!(count(&rig.core, "SELECT COUNT(*) FROM doc_chunks") > 0);
    let candidate: ChunkId = read(&rig.core, |c| {
        c.query_row("SELECT id FROM doc_chunks LIMIT 1", [], |r| {
            r.get::<_, String>(0).map(ChunkId::new)
        })
    });
    let permitted = rig
        .core
        .store()
        .read(|conn| {
            noter_knowledge::permitted_chunks(
                conn,
                &[candidate],
                &AskScope {
                    include_documents: true,
                    ..AskScope::default()
                },
                false,
            )
        })
        .unwrap();
    assert!(permitted.is_empty());

    rig.core
        .store()
        .write_with(meta, |tx| {
            tx.execute_batch(
                "DROP TRIGGER fail_chunk_delete; DROP TABLE fail_chunk_delete_counter",
            )
            .map_err(|error| CoreError::new(ErrorCode::Internal, error.to_string()))?;
            Ok((
                (),
                vec![noter_db::Logged {
                    entity_type: "test",
                    entity_id: "cleanup-fixture".into(),
                    field: Some("trigger".into()),
                    before: Some("installed".into()),
                    after: Some("removed".into()),
                    delta: None,
                }],
            ))
        })
        .unwrap();
    let db_path = rig._dir.path().join("data/noter.db");
    let db_size_before = std::fs::metadata(&db_path).unwrap().len();
    rig.core.source_remove(&ctx(), args).await.unwrap();
    assert!(rig.source().await.is_none());
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM doc_chunks"), 0);
    assert!(
        std::fs::metadata(&db_path).unwrap().len() < db_size_before,
        "incremental vacuum should shrink the database file after the large deletion"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_in_the_watched_folder_is_indexed_on_its_own() {
    let rig = open().await;
    rig.add().await;
    std::fs::write(
        rig.folder.join("later.md"),
        "# Later\n\nAdded after the first sync.\n",
    )
    .unwrap();
    // The bound is FSEvents delivery under load (about 2 s on a healthy machine).
    let row = rig
        .until_within(90_000, |r| {
            r.documents == 7 && r.status == SourceStatus::Idle
        })
        .await;
    assert_eq!(row.documents, 7);
    assert!(chunk_ids(&rig.core).contains_key("later.md"));
}

/// Holds the sync worker on the published row that reaches `documents`.
fn pause_at_documents(
    rig: &Rig,
    documents: i64,
) -> (Arc<tokio::sync::Notify>, std::sync::mpsc::Sender<()>) {
    rig.events.pause_on(move |event, payload| {
        event == "entity:changed" && payload["source"]["documents"] == documents
    })
}

// A request during the run's last pass is not consumed by its last look: another run follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_during_the_last_pass_gets_another_run() {
    let rig = open().await;
    // Each pass is held on its last document while the folder changes and a sync is requested;
    // the third request comes during the last of the three passes one run makes.
    let steps: [(i64, Option<&str>); 3] = [(6, Some("a.md")), (7, Some("b.md")), (8, None)];
    let mut pause = Some(pause_at_documents(&rig, steps[0].0));
    let row = rig
        .core
        .source_add_folder(&ctx(), folder_args())
        .await
        .unwrap();
    for (i, (_, file)) in steps.iter().enumerate() {
        let (reached, release) = pause.take().unwrap();
        tokio::time::timeout(Duration::from_secs(15), reached.notified())
            .await
            .unwrap_or_else(|_| panic!("pass {} never published its last document", i + 1));
        if let Some(name) = file {
            std::fs::write(
                rig.folder.join(name),
                format!("# {name}\n\nAdded mid-sync.\n"),
            )
            .unwrap();
        }
        rig.reindex(T0, &row.id).await;
        pause = steps
            .get(i + 1)
            .map(|(next, _)| pause_at_documents(&rig, *next));
        drop(release);
    }
    // Another run followed the last pass, and nothing is left queued or running. A request that
    // comes during a run's last pass queues one run, and the run's close can queue one more that
    // finds nothing to do: two or three finished syncs are both right, a loop would not stop.
    let row = rig
        .until(|r| {
            r.status == SourceStatus::Idle
                && count(
                    &rig.core,
                    "SELECT COUNT(*) FROM sync_runs WHERE finished_at IS NOT NULL",
                ) >= 2
                && count(
                    &rig.core,
                    "SELECT COUNT(*) FROM job_runs r JOIN jobs j ON j.id = r.job_id
                     WHERE j.kind = 'source_sync' AND r.finished_at IS NULL",
                ) == 0
        })
        .await;
    let finished = count(
        &rig.core,
        "SELECT COUNT(*) FROM sync_runs WHERE finished_at IS NOT NULL",
    );
    assert!(
        (2..=3).contains(&finished),
        "{finished} finished syncs for {row:?}"
    );
}

// ── slice 2: MCP sources ─────────────────────────────────────

fn page(n: u32, hash: &str) -> ScriptedPage {
    ScriptedPage {
        uri: format!("notion://page/{n}"),
        title: format!("Page {n}"),
        hash: Some(hash.into()),
        text: format!("# Page {n}\n\n## Rollout\n\nThe rollout for page {n} ships on Friday.\n"),
        mime: Some("text/markdown".into()),
    }
}

fn server(pages: Vec<ScriptedPage>) -> ScriptedServer {
    ScriptedServer {
        pages,
        ..ScriptedServer::default()
    }
}

fn mcp_args(mode: SourceMode) -> SourceAddMcpArgs {
    SourceAddMcpArgs {
        server: "notion".into(),
        mode,
        schedule: None,
        privacy: PrivacyClass::Normal,
        scope: SourceScope::AllCalls,
    }
}

fn lookups(core: &Core) -> i64 {
    count(core, "SELECT COUNT(*) FROM audit_log WHERE kind = 'lookup'")
}

/// The last sync run's added, changed and removed counts and error code.
fn last_run(core: &Core) -> (i64, i64, i64, Option<String>) {
    read(core, |c| {
        c.query_row(
            "SELECT added, changed, removed, error FROM sync_runs
             ORDER BY started_at DESC, rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
    })
}

impl Rig {
    /// An indexed `notion` source with two pages, synced at `T0`.
    async fn add_mcp(&self) -> SourceRow {
        self.mcp
            .set("notion", server(vec![page(1, "h1"), page(2, "h2")]));
        let row = self
            .core
            .source_add_mcp(&ctx(), mcp_args(SourceMode::Indexed))
            .await
            .unwrap();
        self.synced_at(T0).await;
        row
    }

    fn token(&self, id: &SourceId) -> Option<Secret> {
        self.secrets
            .get(&format!("source:{}", id.as_str()))
            .unwrap()
    }
}

use noter_core::Secret;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexed_mcp_source_signs_in_keeps_only_a_token_reference_and_indexes_its_pages() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    assert_eq!(
        (
            row.kind,
            row.mode,
            row.location.as_str(),
            row.schedule.as_deref(),
            row.has_token
        ),
        (
            SourceKind::Mcp,
            SourceMode::Indexed,
            "notion",
            Some("daily"),
            true
        )
    );
    assert_eq!(rig.source().await.unwrap().documents, 2);
    let token = rig.token(&row.id).expect("the token is in the Keychain");
    let token_ref: Option<String> = read(&rig.core, |c| {
        c.query_row("SELECT token_ref FROM sources", [], |r| r.get(0))
    });
    assert_eq!(token_ref, Some(format!("source:{}", row.id.as_str())));

    // One audited lookup per request, before it left: the listing and each page.
    let audit: Vec<(String, String, Option<String>)> = read(&rig.core, |c| {
        let mut st = c.prepare(
            "SELECT what, destination, runtime_choice FROM audit_log WHERE kind = 'lookup'",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    });
    assert_eq!(audit.len(), 3);
    assert!(audit
        .iter()
        .all(|a| *a == ("live_mcp_query".into(), "notion".into(), None)));

    // The heading arrives as document evidence.
    let heading: String = read(&rig.core, |c| {
        c.query_row(
            "SELECT text FROM doc_chunks WHERE heading_path = '[\"Rollout\"]' LIMIT 1",
            [],
            |r| r.get(0),
        )
    });
    assert!(heading.starts_with("Page "), "{heading}");

    // The token is nowhere but the Keychain: not in the change log, the audit or an event.
    let secret = token.expose().to_string();
    let leaked: i64 = read(&rig.core, move |c| {
        c.query_row(
            "SELECT (SELECT COUNT(*) FROM changes WHERE instr(COALESCE(before, '') ||
                 COALESCE(after, '') || COALESCE(CAST(delta AS TEXT), '') || summary, ?1) > 0)
             + (SELECT COUNT(*) FROM sources WHERE instr(COALESCE(token_ref, ''), ?1) > 0)",
            [secret],
            |r| r.get(0),
        )
    });
    assert_eq!(leaked, 0);
    let events = format!("{:?}", rig.events.recorded.lock().unwrap());
    assert!(!events.contains(token.expose()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_or_offline_sign_in_an_unknown_server_or_a_locked_keychain_writes_nothing() {
    let rig = open().await;
    let add = |server: &str| {
        let mut args = mcp_args(SourceMode::Indexed);
        args.server = server.into();
        let core = rig.core.clone();
        async move { core.source_add_mcp(&ctx(), args).await }
    };
    for (name, oauth) in [
        ("cancelled", noter_core::ScriptedOauth::Cancelled),
        ("offline", noter_core::ScriptedOauth::Offline),
    ] {
        rig.mcp.set(
            name,
            ScriptedServer {
                oauth,
                ..server(vec![page(1, "h1")])
            },
        );
    }
    rig.mcp.set("locked", server(vec![page(1, "h1")]));
    assert_eq!(
        add("cancelled").await.unwrap_err().code,
        ErrorCode::SignInCancelled
    );
    assert_eq!(add("offline").await.unwrap_err().code, ErrorCode::Offline);
    assert_eq!(
        add("unknown").await.unwrap_err().code,
        ErrorCode::InvalidInput
    );
    rig.secrets.set_locked(true);
    assert_eq!(
        add("locked").await.unwrap_err().code,
        ErrorCode::KeychainLocked
    );
    rig.secrets.set_locked(false);
    // No row, no sync, no lookup, no event.
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM sources"), 0);
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM sync_runs"), 0);
    assert_eq!(lookups(&rig.core), 0);
    assert!(rig.events.named("entity:changed").is_empty());
    // An empty server name is refused before any sign-in.
    assert_eq!(add("  ").await.unwrap_err().code, ErrorCode::InvalidInput);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_source_is_stored_without_a_token_and_never_indexed() {
    let rig = open().await;
    let row = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Live))
        .await
        .unwrap();
    assert_eq!(
        (row.mode, row.has_token, row.schedule.clone(), row.documents),
        (SourceMode::Live, false, None, 0)
    );
    assert_eq!(rig.events.named("entity:changed").len(), 1);
    // Not scheduled, not reindexed, never signed in to.
    let mut scheduled = mcp_args(SourceMode::Live);
    scheduled.schedule = Some("daily".into());
    assert_eq!(
        rig.core
            .source_add_mcp(&ctx(), scheduled)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );
    let args = SourceIdArgs {
        source_id: row.id.clone(),
    };
    assert_eq!(
        rig.core
            .source_reindex(&ctx(), args)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM sync_runs"), 0);
    assert_eq!(lookups(&rig.core), 0);
    assert!(rig.token(&row.id).is_none());
    // The same server twice is one source.
    assert_eq!(
        rig.core
            .source_add_mcp(&ctx(), mcp_args(SourceMode::Live))
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexed_source_needs_a_known_schedule() {
    let rig = open().await;
    rig.mcp.set("notion", server(vec![]));
    let mut args = mcp_args(SourceMode::Indexed);
    args.schedule = Some("every full moon".into());
    let err = rig.core.source_add_mcp(&ctx(), args).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    let mut args = mcp_args(SourceMode::Indexed);
    args.schedule = Some("hourly".into());
    let row = rig.core.source_add_mcp(&ctx(), args).await.unwrap();
    assert_eq!(row.schedule.as_deref(), Some("hourly"));
    let update = SourceUpdateArgs {
        source_id: row.id.clone(),
        rev: row.rev,
        name: None,
        schedule: Some("sometimes".into()),
        privacy: None,
        scope: None,
    };
    let err = rig.core.source_update(&ctx(), update).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

// cpt-noter-algo-core-knowledge-sync / inst-sync-return: Idle precedes job completion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synced_at_waits_for_the_source_job_after_idle_is_published() {
    let rig = open().await;
    let (reached, release) = rig.events.pause_source_status("idle");
    rig.mcp
        .set("notion", server(vec![page(1, "h1"), page(2, "h2")]));
    let row = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Indexed))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), reached.notified())
        .await
        .expect("the source sync did not publish successful Idle");
    let idle = rig.source().await.unwrap();
    assert_eq!(idle.status, SourceStatus::Idle);
    assert_eq!(idle.last_sync_at, Some(TimestampMs(T0)));
    assert!(rig
        .core
        .scheduler()
        .runs()
        .unwrap()
        .iter()
        .any(|run| { run.kind == JobKind::SourceSync && run.status == JobRunStatus::Running }));

    let mut synced = std::pin::pin!(rig.synced_at(T0));
    let first_poll = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(synced.as_mut(), cx))
    })
    .await;
    assert!(
        first_poll.is_pending(),
        "sync returned before its job closed: {first_poll:?}"
    );
    // Dropping this sender also releases the worker if an assertion above fails.
    drop(release);
    let done = synced.await;
    assert_eq!(done.id, row.id);
    assert_eq!(done.documents, 2);
    assert_eq!(last_run(&rig.core), (2, 0, 0, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_hashes_skip_and_a_partial_listing_deletes_nothing() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    let before = lookups(&rig.core);
    // Same hashes: the listing only, no page read, nothing written.
    rig.reindex(T0 + 1, &row.id).await;
    rig.synced_at(T0 + 1).await;
    assert_eq!(last_run(&rig.core), (0, 0, 0, None));
    assert_eq!(lookups(&rig.core), before + 1);
    // An incomplete listing that misses page 2 keeps it.
    rig.mcp.set(
        "notion",
        ScriptedServer {
            listing: noter_core::ScriptedListing::Partial,
            ..server(vec![page(1, "h1")])
        },
    );
    rig.reindex(T0 + 2, &row.id).await;
    let done = rig.synced_at(T0 + 2).await;
    assert_eq!((done.documents, last_run(&rig.core)), (2, (0, 0, 0, None)));
    // A complete one deletes it, and a changed hash re-reads only that page.
    rig.mcp.set("notion", server(vec![page(1, "h1-new")]));
    rig.reindex(T0 + 3, &row.id).await;
    let done = rig.synced_at(T0 + 3).await;
    assert_eq!((done.documents, last_run(&rig.core)), (1, (0, 1, 1, None)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_without_resources_is_crawled_by_seed_query_and_never_pruned() {
    let rig = open().await;
    rig.mcp.set(
        "notion",
        ScriptedServer {
            listing: noter_core::ScriptedListing::None,
            ..server(vec![page(1, "h1"), page(2, "h2")])
        },
    );
    let row = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Indexed))
        .await
        .unwrap();
    let done = rig.synced_at(T0).await;
    assert_eq!(done.documents, 2);
    rig.mcp.set(
        "notion",
        ScriptedServer {
            listing: noter_core::ScriptedListing::None,
            ..server(vec![page(1, "h1")])
        },
    );
    rig.reindex(T0 + 1, &row.id).await;
    let done = rig.synced_at(T0 + 1).await;
    assert_eq!(done.documents, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_token_makes_the_source_sign_in_expired_and_keeps_its_last_sync() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    rig.mcp.set(
        "notion",
        ScriptedServer {
            expires_at: Some(TimestampMs(T0 + 5)),
            ..server(vec![page(1, "h1"), page(2, "h2-new")])
        },
    );
    rig.reindex(T0 + 10, &row.id).await;
    let done = rig.until(|r| r.status == SourceStatus::SignInExpired).await;
    assert_eq!(
        (done.last_sync_at, done.documents),
        (Some(TimestampMs(T0)), 2)
    );
    assert_eq!(
        last_run(&rig.core).3.as_deref(),
        Some("source_sign_in_expired")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offline_server_fails_the_sync_and_a_retry_succeeds() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    rig.mcp.set(
        "notion",
        ScriptedServer {
            offline: true,
            ..server(vec![page(1, "h1")])
        },
    );
    rig.reindex(T0 + 1, &row.id).await;
    let failed = rig
        .until(|r| matches!(r.status, SourceStatus::Failed { .. }))
        .await;
    assert_eq!(
        (failed.status, failed.last_sync_at),
        (
            SourceStatus::Failed {
                code: ErrorCode::Offline,
                at: TimestampMs(T0 + 1)
            },
            Some(TimestampMs(T0))
        )
    );
    rig.mcp
        .set("notion", server(vec![page(1, "h1"), page(2, "h2-new")]));
    rig.reindex(T0 + 2, &row.id).await;
    rig.synced_at(T0 + 2).await;
    assert_eq!(last_run(&rig.core), (0, 1, 0, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_deletes_the_token_stops_sync_and_marks_the_source_sign_in_expired() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    // The sync commits Idle before publishing it; wait for that event before counting revoke's.
    rig.until(|source| {
        rig.events.named("entity:changed").iter().any(|event| {
            event["source"]["id"] == source.id.as_str()
                && event["source"]["status"]["type"] == "idle"
                && event["source"]["last_sync_at"] == T0
        })
    })
    .await;
    let args = || SourceIdArgs {
        source_id: row.id.clone(),
    };
    // A locked Keychain keeps the token and says so.
    rig.secrets.set_locked(true);
    let err = rig
        .core
        .source_revoke_token(&ctx(), args())
        .await
        .unwrap_err();
    rig.secrets.set_locked(false);
    assert_eq!(err.code, ErrorCode::KeychainLocked);
    assert!(rig.token(&row.id).is_some());
    assert!(rig.source().await.unwrap().has_token);

    let events = rig.events.named("entity:changed").len();
    let revoked = rig.core.source_revoke_token(&ctx(), args()).await.unwrap();
    assert_eq!(
        (revoked.has_token, revoked.status.clone(), revoked.documents),
        (false, SourceStatus::SignInExpired, 2)
    );
    assert!(rig.token(&row.id).is_none());
    assert_eq!(rig.events.named("entity:changed").len(), events + 1);
    // No authenticated work after it: a retry ends sign-in-expired without a lookup.
    let before = lookups(&rig.core);
    rig.reindex(T0 + 1, &row.id).await;
    let after = rig.until(|r| r.status == SourceStatus::SignInExpired).await;
    assert_eq!(after.last_sync_at, Some(TimestampMs(T0)));
    assert_eq!(lookups(&rig.core), before);
    // A folder holds no token to revoke.
    let folder = rig
        .core
        .source_add_folder(&ctx(), folder_args())
        .await
        .unwrap();
    let err = rig
        .core
        .source_revoke_token(
            &ctx(),
            SourceIdArgs {
                source_id: folder.id,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_mcp_source_removes_its_token_and_index() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    let args = || SourceIdArgs {
        source_id: row.id.clone(),
    };
    rig.secrets.set_locked(true);
    let err = rig.core.source_remove(&ctx(), args()).await.unwrap_err();
    rig.secrets.set_locked(false);
    assert_eq!(err.code, ErrorCode::KeychainLocked);
    assert_eq!(rig.source().await.unwrap().documents, 2);

    rig.core.source_remove(&ctx(), args()).await.unwrap();
    assert!(rig.token(&row.id).is_none());
    assert_eq!(count(&rig.core, "SELECT COUNT(*) FROM doc_chunks"), 0);
    assert!(rig.source().await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hourly_pass_syncs_an_indexed_source_once_its_schedule_has_passed() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    // A day on, the pass queues the daily source. Whether a source is due is `due()`'s, tested
    // without a scheduler in noter-knowledge; counting runs here would race the scheduler's own
    // ticks, which may sync once more while the first sync is still open.
    let later = T0 + 25 * 3_600_000;
    rig.clock.0.store(later, Ordering::SeqCst);
    noter_core::testing::jobs_tick(&rig.core);
    let done = rig.synced_at(later).await;
    assert_eq!(done.id, row.id);
}

/// The scripted servers with the listing held while `held` is set.
struct Held {
    inner: Arc<ScriptedMcp>,
    held: Arc<AtomicBool>,
    listed: Arc<AtomicBool>,
}

impl McpSource for Held {
    fn oauth<'a>(
        &'a self,
        server: &'a str,
        audit: McpAudit<'a>,
    ) -> BoxFuture<'a, Result<String, McpError>> {
        self.inner.oauth(server, audit)
    }

    fn list_resources<'a>(
        &'a self,
        remote: &'a McpRemote<'a>,
    ) -> BoxFuture<'a, Result<Option<Listing>, McpError>> {
        Box::pin(async move {
            self.listed.store(true, Ordering::SeqCst);
            while self.held.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            self.inner.list_resources(remote).await
        })
    }

    fn read_resource<'a>(
        &'a self,
        remote: &'a McpRemote<'a>,
        uri: &'a str,
    ) -> BoxFuture<'a, Result<McpPage, McpError>> {
        self.inner.read_resource(remote, uri)
    }

    fn seed_query<'a>(
        &'a self,
        remote: &'a McpRemote<'a>,
        query: &'a str,
    ) -> BoxFuture<'a, Result<Listing, McpError>> {
        self.inner.seed_query(remote, query)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hourly_pass_does_not_queue_a_source_whose_first_sync_is_still_open() {
    let inner = Arc::new(ScriptedMcp::new(Arc::new(|| TimestampMs(T0))));
    inner.set("notion", server(vec![page(1, "h1"), page(2, "h2")]));
    let (held, listed) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
    );
    let rig = open_over(Some(Arc::new(Held {
        inner,
        held: held.clone(),
        listed: listed.clone(),
    })))
    .await;
    let row = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Indexed))
        .await
        .unwrap();
    while !listed.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The sync is open and the source has never synced, so the pass finds it due: that is the
    // same work, not a request for another run after this one.
    let later = T0 + 2 * 3_600_000;
    rig.clock.0.store(later, Ordering::SeqCst);
    noter_core::testing::jobs_tick(&rig.core);
    let pass = "SELECT COUNT(*) FROM job_runs WHERE subject IS NULL AND started_at = ";
    for _ in 0..1500 {
        if count(
            &rig.core,
            format!("{pass}{later} AND status = 'succeeded'").leak(),
        ) == 1
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    held.store(false, Ordering::SeqCst);
    rig.until(|r| r.status == SourceStatus::Idle && r.last_sync_at.is_some())
        .await;
    // A second run would be queued once the first has closed.
    let runs = format!(
        "SELECT COUNT(*) FROM job_runs WHERE subject = '{}'",
        row.id.as_str()
    );
    assert_eq!(count(&rig.core, runs.leak()), 1);
    assert_eq!(lookups(&rig.core), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hourly_pass_does_not_queue_a_source_that_just_finished_syncing() {
    async fn wait_until(message: &str, ready: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(15), async {
            while !ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect(message);
    }

    let inner = Arc::new(ScriptedMcp::default());
    inner.set("alpha", server(vec![]));
    inner.set("notion", server(vec![page(1, "h1")]));
    let held = Arc::new(AtomicBool::new(false));
    let listed = Arc::new(AtomicBool::new(false));
    let rig = open_over(Some(Arc::new(Held {
        inner,
        held: held.clone(),
        listed: listed.clone(),
    })))
    .await;
    rig.core
        .source_add_mcp(
            &ctx(),
            SourceAddMcpArgs {
                server: "alpha".into(),
                ..mcp_args(SourceMode::Indexed)
            },
        )
        .await
        .unwrap();
    rig.synced_at(T0).await;

    held.store(true, Ordering::SeqCst);
    listed.store(false, Ordering::SeqCst);
    let notion = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Indexed))
        .await
        .unwrap();
    wait_until("Notion's initial listing did not start", || {
        listed.load(Ordering::SeqCst)
    })
    .await;

    let later = T0 + 25 * 3_600_000;
    let mut queued = 0;
    // Watch before the clock moves: the scheduler's own timer may open the pass as soon as the
    // hour has passed, and the trigger below then joins that pass instead of queuing one.
    let (reached, release) = rig.events.pause_on(move |event, payload| {
        if event == "jobs:progress"
            && payload["run"]["kind"] == "source_sync"
            && payload["run"]["status"] == "queued"
            && payload["run"]["started_at"] == later
        {
            queued += 1;
        }
        // The first queued run is the hourly pass itself. The second is Alpha, ordered first.
        queued == 2
    });
    rig.clock.0.store(later, Ordering::SeqCst);
    let pass = rig
        .core
        .scheduler()
        .trigger(noter_jobs::Request {
            kind: JobKind::SourceSync,
            trigger: noter_jobs::Trigger::Hourly,
            subject: None,
        })
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), reached.notified())
        .await
        .expect("the hourly pass did not reach its first source");

    let id = notion.id;
    held.store(false, Ordering::SeqCst);
    wait_until("Notion's initial sync did not finish", || {
        let id = id.clone();
        read(&rig.core, move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM job_runs WHERE subject = ?1 AND status = 'succeeded')",
                [id.as_str()],
                |r| r.get::<_, bool>(0),
            )
        })
    })
    .await;
    drop(release);

    wait_until("the hourly pass did not finish", || {
        rig.core
            .scheduler()
            .runs()
            .unwrap()
            .iter()
            .any(|run| run.id == pass && run.status == JobRunStatus::Succeeded)
    })
    .await;
    let runs = read(&rig.core, move |c| {
        c.query_row(
            "SELECT COUNT(*) FROM job_runs WHERE subject = ?1",
            [id.as_str()],
            |r| r.get::<_, u32>(0),
        )
    });
    assert_eq!(
        runs, 1,
        "the pass must leave Notion's successful sync alone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_source_is_removed_even_with_the_keychain_locked() {
    let rig = open().await;
    let row = rig
        .core
        .source_add_mcp(&ctx(), mcp_args(SourceMode::Live))
        .await
        .unwrap();
    rig.secrets.set_locked(true);
    let args = SourceIdArgs { source_id: row.id };
    rig.core.source_remove(&ctx(), args).await.unwrap();
    assert!(rig.source().await.is_none());
}

// ── document hits in search (`permitted_chunks` behind retrieval's document seam) ──

fn search_args(query: &str, call_types: Vec<CallTypeId>) -> SearchArgs {
    SearchArgs {
        query: query.into(),
        filter: CallFilter {
            call_types,
            ..CallFilter::default()
        },
        limit: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexed_heading_is_document_evidence_in_search_until_the_source_goes() {
    let rig = open().await;
    let row = rig.add_mcp().await;
    let main = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    };
    // A stem at a word start finds "ships"; the hit names its source, title and section.
    let found = rig
        .core
        .search(&main, search_args("shipping", vec![]))
        .await
        .unwrap();
    assert!(!found.documents.is_empty(), "{found:?}");
    let first = &found.documents[0];
    assert_eq!(first.strength, MatchStrength::Strong);
    assert!(
        first.snippet.starts_with("The rollout for page"),
        "{}",
        first.snippet
    );
    assert!(matches!(first.target, HitTarget::Document { .. }));
    let Provenance::Document {
        source_id,
        title,
        section,
        source_name,
        ..
    } = &first.provenance
    else {
        panic!("{:?}", first.provenance);
    };
    assert_eq!(
        (
            source_id,
            title.starts_with("Page "),
            section.as_deref(),
            source_name.as_str()
        ),
        (&row.id, true, Some("Rollout"), "notion")
    );
    // A source limited to other call types is not evidence for a request about one type.
    let limited = SourceUpdateArgs {
        source_id: row.id.clone(),
        rev: rig.source().await.unwrap().rev,
        name: None,
        schedule: None,
        privacy: None,
        scope: Some(SourceScope::Limited {
            call_types: vec![],
            people: vec![PersonId::new("per_nobody")],
        }),
    };
    rig.core.source_update(&ctx(), limited).await.unwrap();
    let types = rig.core.call_types_list(&main, NoArgs {}).await.unwrap();
    let one = vec![types.call_types[0].id.clone()];
    let scoped = rig
        .core
        .search(&main, search_args("rollout", one))
        .await
        .unwrap();
    assert!(scoped.documents.is_empty());
    // Removed: no hits.
    let args = SourceIdArgs { source_id: row.id };
    rig.core.source_remove(&ctx(), args).await.unwrap();
    let gone = rig
        .core
        .search(&main, search_args("rollout", vec![]))
        .await
        .unwrap();
    assert!(gone.documents.is_empty());
}

// ── slice 3: the real transport ──────────────────────────────

/// An MCP server on this Mac that needs no sign-in and lists two Markdown pages; once
/// `reject_after` requests have arrived it answers 401 to everything.
fn http_server(reject_after: usize) -> StubServer {
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    StubServer::start(move |r: &StubRequest| {
        if seen.fetch_add(1, Ordering::SeqCst) >= reject_after {
            return StubResponse::status(401);
        }
        let body = r.json();
        let id = body["id"].clone();
        let result = match body["method"].as_str().unwrap_or_default() {
            "notifications/initialized" => return StubResponse::status(202),
            "initialize" => serde_json::json!({"protocolVersion": "2025-06-18",
                "capabilities": {"resources": {}}, "serverInfo": {"name": "wiki"}}),
            "resources/list" => serde_json::json!({"resources": [
                {"uri": "wiki://1", "name": "One", "annotations": {"lastModified": "v1"}},
                {"uri": "wiki://2", "name": "Two", "annotations": {"lastModified": "v1"}}]}),
            "resources/read" => {
                let uri = body["params"]["uri"].as_str().unwrap_or_default();
                serde_json::json!({"contents": [{"uri": uri, "mimeType": "text/markdown",
                    "text": format!("# {uri}\n\n## Rollout\n\nThe rollout ships on Friday.\n")}]})
            }
            _ => return StubResponse::status(400),
        };
        StubResponse::json(
            200,
            serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}),
        )
    })
}

fn http_args(stub: &StubServer) -> SourceAddMcpArgs {
    SourceAddMcpArgs {
        server: stub.url("/mcp"),
        ..mcp_args(SourceMode::Indexed)
    }
}

fn http_transport() -> Option<Arc<dyn McpSource>> {
    Some(Arc::new(HttpMcp::new(Arc::new(|_: &str| {}))))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_indexed_server_over_http_is_signed_in_read_and_audited_per_request() {
    let stub = http_server(usize::MAX);
    let rig = open_over(http_transport()).await;
    let row = rig
        .core
        .source_add_mcp(&ctx(), http_args(&stub))
        .await
        .unwrap();
    assert!(row.has_token);
    let done = rig.synced_at(T0).await;
    assert_eq!(done.documents, 2);
    // Every request that reached the server had its own lookup row, to its host.
    let destinations: Vec<String> = read(&rig.core, |c| {
        let mut st = c.prepare("SELECT destination FROM audit_log WHERE kind = 'lookup'")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    });
    assert_eq!(destinations.len(), stub.requests().len());
    assert!(destinations.iter().all(|d| d == "127.0.0.1"));
    let titles: Vec<String> = read(&rig.core, |c| {
        let mut st = c.prepare("SELECT title FROM documents ORDER BY title")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    });
    assert_eq!(titles, ["One", "Two"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_rejects_the_token_over_http_ends_the_sync_sign_in_expired() {
    // The sign-in probe is answered; everything after it is refused.
    let stub = http_server(1);
    let rig = open_over(http_transport()).await;
    rig.core
        .source_add_mcp(&ctx(), http_args(&stub))
        .await
        .unwrap();
    let done = rig.until(|r| r.status == SourceStatus::SignInExpired).await;
    assert_eq!(done.documents, 0);
    assert_eq!(
        last_run(&rig.core).3.as_deref(),
        Some("source_sign_in_expired")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_records_its_latency_and_never_its_query() {
    let rig = open().await;
    rig.add_mcp().await;
    let main = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    };
    rig.core
        .search(&main, search_args("shipping", vec![]))
        .await
        .unwrap();
    let (n, text): (i64, Option<String>) = rig
        .core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT count(*), group_concat(name || stage || component || unit) FROM metrics \
                 WHERE name = 'search_latency'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert_eq!(n, 1);
    assert!(!text.unwrap_or_default().contains("shipping"));
}
