//! FEATURE cpt-noter-feature-core-maintenance, nightly retention
//! (`cpt-noter-algo-core-maintenance-retention`): audio past the latest retention setting, the
//! live-segment copy seven days after a good archive pass, and metrics past their retention.
//! Recovery files stay; every deletion is a content-free change that cannot be undone.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{Core, CoreDeps, Request, Trigger};
use noter_db::Insert;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

const NOW: i64 = 1_792_137_600_000;
const DAY: i64 = 86_400_000;

fn settings() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

async fn open(dir: &Path) -> Arc<Core> {
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    let core = Arc::new(Core::open(dir, deps).expect("core opens"));
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(20)).await;
    core
}

fn call(id: &str, started: i64) -> Insert {
    Insert {
        table: "calls",
        values: vec![
            ("id", json!(id)),
            ("rev", json!(1)),
            ("started_at", json!(started)),
            ("ended_at", json!(started + 3_000_000)),
            ("title", json!(id)),
            ("call_type", json!("planning")),
            ("status", json!("ready")),
            ("archive_status", json!("done")),
            ("mode_used", json!("cloud_redacted")),
        ],
    }
}

fn files(dir: &Path, id: &str) {
    let folder = dir.join("audio").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["mic.m4a", "sys.m4a"] {
        std::fs::write(folder.join(name), [0u8; 64]).unwrap();
    }
    for name in ["transcript.jsonl", "items.json", "summary.md"] {
        std::fs::write(folder.join(name), "{}").unwrap();
    }
}

fn names(dir: &Path, id: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("audio").join(id))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

async fn set_retention(core: &Core, retention: AudioRetention) {
    let current = core.settings_get(&settings(), NoArgs {}).await.unwrap();
    let mut audio = current.audio;
    audio.retention = retention;
    core.settings_update(
        &settings(),
        SettingsUpdateArgs {
            rev: current.rev,
            section: SettingsSection::Audio(audio),
        },
    )
    .await
    .unwrap();
}

async fn run(core: &Core) -> JobRunRow {
    let id = core
        .scheduler()
        .trigger(Request::new(JobKind::Retention, Trigger::OnDemand))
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

fn deleted(core: &Core, id: &'static str) -> bool {
    core.store()
        .read(move |c| {
            c.query_row("SELECT audio_deleted FROM calls WHERE id = ?1", [id], |r| {
                r.get(0)
            })
        })
        .unwrap()
}

fn count(row: &JobRunRow, label: &str) -> u32 {
    row.counts
        .iter()
        .find(|c| c.label == label)
        .map_or(0, |c| c.n)
}

// @cpt-algo:cpt-noter-algo-core-maintenance-retention:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_goes_by_the_latest_setting_and_the_recovery_files_stay() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![
            call("old", NOW - 8 * DAY),
            call("fresh", NOW - 6 * DAY),
        ])
        .unwrap();
    files(dir.path(), "old");
    files(dir.path(), "fresh");
    // Thirty days (the default) keeps both; the next run after a change to seven days takes the old one.
    assert_eq!(count(&run(&core).await, "audio deleted"), 0);
    set_retention(&core, AudioRetention::Days7).await;
    let done = run(&core).await;
    assert_eq!(done.status, JobRunStatus::Succeeded);
    assert_eq!(count(&done, "audio deleted"), 1);
    assert!(deleted(&core, "old") && !deleted(&core, "fresh"));
    assert_eq!(
        names(dir.path(), "old"),
        ["items.json", "summary.md", "transcript.jsonl"]
    );
    assert_eq!(names(dir.path(), "fresh").len(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_boundary_is_the_retention_date_itself() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    set_retention(&core, AudioRetention::Days7).await;
    core.store()
        .insert_batch(vec![
            call("exact", NOW - 7 * DAY),
            call("past", NOW - 7 * DAY - 1),
        ])
        .unwrap();
    files(dir.path(), "exact");
    files(dir.path(), "past");
    run(&core).await;
    assert!(!deleted(&core, "exact"), "on the date it is still kept");
    assert!(deleted(&core, "past"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forever_and_never_store_delete_no_audio() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![call("ancient", NOW - 900 * DAY)])
        .unwrap();
    files(dir.path(), "ancient");
    for retention in [AudioRetention::Forever, AudioRetention::NeverStore] {
        set_retention(&core, retention).await;
        assert_eq!(count(&run(&core).await, "audio deleted"), 0);
    }
    assert!(!deleted(&core, "ancient"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_unlink_is_not_counted_and_the_next_run_retries_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    set_retention(&core, AudioRetention::Days7).await;
    core.store()
        .insert_batch(vec![
            call("stuck", NOW - 20 * DAY),
            call("other", NOW - 21 * DAY),
        ])
        .unwrap();
    files(dir.path(), "stuck");
    files(dir.path(), "other");
    // A directory where the audio file should be cannot be unlinked as a file.
    let blocker = dir.path().join("audio/stuck/mic.m4a");
    std::fs::remove_file(&blocker).unwrap();
    std::fs::create_dir_all(blocker.join("inner")).unwrap();
    let first = run(&core).await;
    assert_eq!(first.status, JobRunStatus::Failed, "visible, not silent");
    assert_eq!(
        count(&first, "audio deleted"),
        1,
        "only the other call was removed"
    );
    assert!(deleted(&core, "other") && !deleted(&core, "stuck"));
    std::fs::remove_dir_all(&blocker).unwrap();
    let second = run(&core).await;
    assert_eq!(second.status, JobRunStatus::Succeeded);
    assert_eq!(count(&second, "audio deleted"), 1);
    assert!(deleted(&core, "stuck"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retention_change_is_content_free_and_cannot_be_undone() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    set_retention(&core, AudioRetention::Days7).await;
    core.store()
        .insert_batch(vec![call("callx1", NOW - 9 * DAY)])
        .unwrap();
    files(dir.path(), "callx1");
    run(&core).await;
    let (undoable, summary): (bool, String) = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT undoable, summary FROM changes
                 WHERE entity_id = 'callx1' AND summary LIKE '%past its retention'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert!(!undoable);
    assert!(
        !summary.contains("old"),
        "the log names no call text: {summary}"
    );
}

fn segment(id: &str, call: &str, pass: &str) -> Insert {
    Insert {
        table: "segments",
        values: vec![
            ("id", json!(id)),
            ("call_id", json!(call)),
            ("channel", json!("mic")),
            ("t0_ms", json!(0)),
            ("t1_ms", json!(1000)),
            ("text", json!("hello")),
            ("text_norm", json!("hello")),
            ("pass", json!(pass)),
        ],
    }
}

fn archive_run(call: &str, finished: i64) -> Insert {
    Insert {
        table: "job_runs",
        values: vec![
            ("id", json!(format!("run_{call}"))),
            ("job_id", json!("job_archive_pass")),
            ("subject", json!(call)),
            ("started_at", json!(finished - 1000)),
            ("finished_at", json!(finished)),
            ("status", json!("succeeded")),
        ],
    }
}

fn segments(core: &Core, call: &'static str, pass: &'static str) -> i64 {
    core.store()
        .read(move |c| {
            c.query_row(
                "SELECT count(*) FROM segments WHERE call_id = ?1 AND pass = ?2",
                [call, pass],
                |r| r.get(0),
            )
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_copy_goes_seven_days_after_the_archive_pass_and_the_archive_stays() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![
            call("due", NOW - 2 * DAY),
            call("early", NOW - 2 * DAY),
            call("edge", NOW - 2 * DAY),
        ])
        .unwrap();
    core.store()
        .insert_batch(vec![Insert {
            table: "jobs",
            values: vec![
                ("id", json!("job_archive_pass")),
                ("kind", json!("archive_pass")),
                ("trigger", json!("on_demand")),
            ],
        }])
        .unwrap();
    core.store()
        .insert_batch(vec![
            archive_run("due", NOW - 7 * DAY - 1),
            archive_run("early", NOW - 6 * DAY),
            archive_run("edge", NOW - 7 * DAY),
        ])
        .unwrap();
    let mut rows = vec![];
    for c in ["due", "early", "edge"] {
        rows.push(segment(&format!("l_{c}"), c, "live"));
        rows.push(segment(&format!("a_{c}"), c, "archive"));
    }
    core.store().insert_batch(rows).unwrap();
    let done = run(&core).await;
    assert_eq!(done.status, JobRunStatus::Succeeded);
    assert_eq!(count(&done, "live copies deleted"), 1);
    assert_eq!(
        (
            segments(&core, "due", "live"),
            segments(&core, "due", "archive")
        ),
        (0, 1)
    );
    assert_eq!(segments(&core, "early", "live"), 1);
    assert_eq!(
        segments(&core, "edge", "live"),
        1,
        "exactly seven days is not yet seven days"
    );
}

fn metric(id: &str, ts: i64) -> Insert {
    Insert {
        table: "metrics",
        values: vec![
            ("id", json!(id)),
            ("ts", json!(ts)),
            ("name", json!("lag")),
            ("value", json!(1.0)),
            ("unit", json!("ms")),
        ],
    }
}

fn metrics(core: &Core) -> Vec<String> {
    core.store()
        .read(|c| {
            let mut s = c.prepare("SELECT id FROM metrics ORDER BY id")?;
            let rows = s.query_map([], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metrics_older_than_the_configured_retention_go_in_batches_of_200() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    let mut rows: Vec<Insert> = (0..450)
        .map(|i| metric(&format!("old{i:03}"), NOW - 400 * DAY))
        .collect();
    rows.push(metric("edge", NOW - 365 * DAY));
    rows.push(metric("keep", NOW - 364 * DAY));
    core.store().insert_batch(rows).unwrap();
    let done = run(&core).await;
    assert_eq!(done.status, JobRunStatus::Succeeded);
    assert_eq!(count(&done, "metrics deleted"), 450);
    assert_eq!(metrics(&core), ["edge", "keep"]);
}

fn count_of(core: &Core, sql: &'static str) -> i64 {
    core.store()
        .read(|c| c.query_row(sql, [], |r| r.get(0)))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retention_keeps_the_items_their_spans_and_the_evidence_of_the_calls_it_trims() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![call("old", NOW - 8 * DAY)])
        .unwrap();
    core.store()
        .insert_batch(vec![Insert {
            table: "jobs",
            values: vec![
                ("id", json!("job_archive_pass")),
                ("kind", json!("archive_pass")),
                ("trigger", json!("on_demand")),
            ],
        }])
        .unwrap();
    core.store()
        .insert_batch(vec![
            archive_run("old", NOW - 8 * DAY),
            segment("l_old", "old", "live"),
            segment("a_old", "old", "archive"),
            Insert {
                table: "items",
                values: vec![
                    ("id", json!("itm_1")),
                    ("rev", json!(1)),
                    ("call_id", json!("old")),
                    ("kind", json!("decision")),
                    ("text", json!("Ship Friday")),
                    ("lang", json!("en")),
                    ("status", json!("open")),
                    ("review_state", json!("accepted")),
                    ("created_by", json!("llm")),
                ],
            },
            Insert {
                table: "item_spans",
                values: vec![
                    ("item_id", json!("itm_1")),
                    ("call_id", json!("old")),
                    ("t0_ms", json!(0)),
                    ("t1_ms", json!(1000)),
                ],
            },
            Insert {
                table: "evidence",
                values: vec![
                    ("id", json!("evd_1")),
                    ("item_id", json!("itm_1")),
                    ("source", json!("jira")),
                    ("ref", json!("OST-1")),
                    ("summary", json!("Done")),
                    ("confidence", json!("high")),
                    ("dated_at", json!(NOW - DAY)),
                    ("collected_at", json!(NOW - DAY)),
                ],
            },
        ])
        .unwrap();
    files(dir.path(), "old");
    set_retention(&core, AudioRetention::Days7).await;
    let done = run(&core).await;
    assert_eq!(done.status, JobRunStatus::Succeeded);
    assert_eq!(count(&done, "audio deleted"), 1);
    assert_eq!(segments(&core, "old", "live"), 0, "the live copy went");
    // What the items and their evidence point at stays resolvable.
    assert_eq!(segments(&core, "old", "archive"), 1);
    assert_eq!(count_of(&core, "SELECT count(*) FROM items"), 1);
    assert_eq!(count_of(&core, "SELECT count(*) FROM item_spans"), 1);
    assert_eq!(count_of(&core, "SELECT count(*) FROM evidence"), 1);
}
