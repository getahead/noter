//! FEATURE cpt-noter-feature-core-history-undo (slice 1): `history_list`, `change_undo` and
//! `change_redo` over changes the M0/M1 write path logged, with the events that follow a commit.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::{Arc, Mutex};
use test_support::FixedClock;

use common_events::Events;
use noter_core::{Core, CoreDeps};
use noter_db::{ChangeMeta, Insert, Mutation};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{event_names, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
#[path = "common/row.rs"]
mod common_row;
use common_row::row;

const NOW: i64 = 1_792_137_600_000;

fn open(dir: &Path) -> (Core, Arc<Events>) {
    let events = Arc::new(Events::default());
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone());
    (Core::open(dir, deps).expect("core opens"), events)
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

fn call(id: &str) -> Insert {
    row(
        "calls",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("started_at", json!(NOW - 3_600_000)),
            ("ended_at", json!(NOW - 3_000_000)),
            ("title", json!(format!("Call {id}"))),
            ("call_type", json!("planning")),
            ("status", json!("ready")),
            ("mode_used", json!("cloud_redacted")),
        ],
    )
}

fn seed(core: &Core, ids: &[&str]) {
    core.store()
        .insert_batch(ids.iter().map(|id| call(id)).collect())
        .unwrap();
}

fn meta(summary: &str) -> ChangeMeta {
    ChangeMeta {
        actor: Actor::You,
        summary: summary.into(),
        reason: "test".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: true,
        surface: None,
    }
}

fn set_title(id: &str, title: &str) -> Mutation {
    Mutation {
        entity_type: "call",
        table: "calls",
        id: id.into(),
        base_rev: None,
        bump_rev: true,
        values: vec![("title", json!(title))],
    }
}

async fn rename(core: &Core, id: &str, rev: u32, title: &str) -> Result<CallMutation, CoreError> {
    core.call_update(
        &main_window(),
        CallUpdateArgs {
            call_id: CallId::new(id),
            rev: Rev(rev),
            title: Some(title.into()),
            call_type: None,
        },
    )
    .await
}

fn list_args(target: HistoryTarget) -> HistoryListArgs {
    HistoryListArgs {
        target,
        actor: ActorFilter::All,
        job_id: None,
        batch_id: None,
        proposal_decisions: false,
        from: None,
        to: None,
        page: PageRequest {
            cursor: None,
            limit: None,
        },
    }
}

async fn terms(core: &Core) -> usize {
    let list = core.glossary_list(&main_window(), NoArgs {}).await.unwrap();
    list.terms.len()
}

async fn history(core: &Core, args: HistoryListArgs) -> Page<ChangeRow> {
    core.history_list(&main_window(), args).await.unwrap()
}

fn target_change(id: &ChangeId) -> UndoTarget {
    UndoTarget::Change {
        change_id: id.clone(),
    }
}

async fn undo(core: &Core, target: UndoTarget) -> Result<UndoResult, CoreError> {
    core.change_undo(&main_window(), UndoArgs { target }).await
}

async fn redo(core: &Core, target: UndoTarget) -> Result<UndoResult, CoreError> {
    core.change_redo(&main_window(), RedoArgs { target }).await
}

fn title_of(core: &Core, id: &'static str) -> String {
    core.store()
        .read(move |c| c.query_row("SELECT title FROM calls WHERE id = ?1", [id], |r| r.get(0)))
        .unwrap()
}

fn rev_of(core: &Core, id: &'static str) -> u32 {
    core.store()
        .read(move |c| c.query_row("SELECT rev FROM calls WHERE id = ?1", [id], |r| r.get(0)))
        .unwrap()
}

#[tokio::test]
async fn history_lists_the_change_with_who_what_and_whether_it_can_be_reversed() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a"]);
    let done = rename(&core, "call_a", 1, "Planning").await.unwrap();

    let page = history(&core, list_args(HistoryTarget::All)).await;
    assert_eq!(page.rows.len(), 1);
    let change = &page.rows[0];
    assert_eq!(change.id, done.change_id);
    assert_eq!(change.actor, Actor::You);
    assert_eq!(change.entity.kind, EntityKind::Call);
    assert_eq!(change.entity.id, "call_a");
    assert_eq!(change.entity.label, "Planning");
    assert_eq!(change.field.as_deref(), Some("title"));
    assert_eq!(change.before.as_deref(), Some("Call call_a"));
    assert_eq!(change.after.as_deref(), Some("Planning"));
    assert_eq!(change.summary, "Changed call info");
    assert_eq!((change.batch_id.is_none(), change.batch_size), (true, 1));
    assert_eq!(change.status, ChangeStatus::Applied);
    assert!(change.undoable && !change.redoable);
    assert!(page.next_cursor.is_none());

    let other = HistoryTarget::Call {
        call_id: CallId::new("call_other"),
    };
    let none = history(&core, list_args(other)).await;
    assert!(none.rows.is_empty() && none.next_cursor.is_none());
    let mine = HistoryTarget::Call {
        call_id: CallId::new("call_a"),
    };
    assert_eq!(history(&core, list_args(mine)).await.rows.len(), 1);
}

#[tokio::test]
async fn history_pages_newest_first_and_filters_by_actor_job_and_period() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a"]);
    for (n, rev) in (1..=5).zip(1..) {
        rename(&core, "call_a", rev, &format!("T{n}"))
            .await
            .unwrap();
    }
    noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .unwrap()
        .execute(
            "INSERT INTO jobs (id, kind, trigger) VALUES ('job_1', 'post_call', 'after_call')",
            [],
        )
        .unwrap();
    let mut by_job = meta("Tidied");
    by_job.actor = Actor::Job {
        job_id: JobId::new("job_1"),
        name: "Tidy".into(),
    };
    by_job.reason = "nightly".into();
    core.store()
        .write(set_title("call_a", "By a job"), by_job)
        .unwrap();

    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let mut args = list_args(HistoryTarget::All);
        args.page = PageRequest {
            cursor: cursor.clone(),
            limit: Some(2),
        };
        let page = history(&core, args).await;
        assert!(page.rows.len() <= 2);
        seen.extend(page.rows.iter().map(|r| r.after.clone().unwrap()));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, ["By a job", "T5", "T4", "T3", "T2", "T1"]);

    let mut jobs = list_args(HistoryTarget::All);
    jobs.actor = ActorFilter::Jobs;
    let page = history(&core, jobs.clone()).await;
    assert_eq!(page.rows.len(), 1);
    assert!(
        matches!(&page.rows[0].actor, Actor::Job { job_id, name } if job_id.as_str() == "job_1" && name == "Post-call analysis")
    );
    assert_eq!(page.rows[0].reason.as_deref(), Some("nightly"));
    jobs.job_id = Some(JobId::new("job_2"));
    assert!(history(&core, jobs).await.rows.is_empty());
    let mut you = list_args(HistoryTarget::All);
    you.actor = ActorFilter::You;
    assert_eq!(history(&core, you).await.rows.len(), 5);
    let mut models = list_args(HistoryTarget::All);
    models.actor = ActorFilter::Models;
    assert!(history(&core, models).await.rows.is_empty());

    // Rows are stamped with the wall clock of the run: period bounds include an exact match.
    let mut you = list_args(HistoryTarget::All);
    you.actor = ActorFilter::You;
    let all_you = history(&core, you.clone()).await.rows;
    let latest = all_you[0].clone();
    let expected_at_boundary = all_you
        .iter()
        .filter(|row| row.at == latest.at)
        .map(|row| row.id.clone())
        .collect::<Vec<_>>();
    let mut boundary = list_args(HistoryTarget::All);
    boundary.actor = ActorFilter::You;
    boundary.from = Some(latest.at);
    boundary.to = Some(latest.at);
    assert_eq!(
        history(&core, boundary)
            .await
            .rows
            .iter()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>(),
        expected_at_boundary
    );
    let mut after = list_args(HistoryTarget::All);
    after.actor = ActorFilter::You;
    after.from = Some(TimestampMs(latest.at.0 + 1));
    assert!(!history(&core, after)
        .await
        .rows
        .iter()
        .any(|row| row.id == latest.id));
    let mut before = list_args(HistoryTarget::All);
    before.actor = ActorFilter::You;
    before.to = Some(TimestampMs(latest.at.0 - 1));
    assert!(!history(&core, before)
        .await
        .rows
        .iter()
        .any(|row| row.id == latest.id));
    let mut old = list_args(HistoryTarget::All);
    old.to = Some(TimestampMs(1));
    assert!(history(&core, old).await.rows.is_empty());
    let mut reversed = list_args(HistoryTarget::All);
    reversed.from = Some(TimestampMs(10));
    reversed.to = Some(TimestampMs(5));
    let err = core
        .history_list(&main_window(), reversed)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert_eq!(
        err.detail,
        Some(ErrorDetail::Validation {
            field: "to".into(),
            rule: ValidationRule::OutOfRange
        })
    );
}

#[tokio::test]
async fn undo_and_redo_much_later_with_the_same_handle_publish_the_whole_call() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    seed(&core, &["call_a"]);
    let done = rename(&core, "call_a", 1, "Renamed").await.unwrap();
    events.named(event_names::ENTITY_CHANGED);
    let handle = target_change(&done.change_id);

    let undone = undo(&core, handle.clone()).await.unwrap();
    assert_eq!(
        undone,
        UndoResult {
            undone: 1,
            skipped_edited_later: 0,
            skipped_change_ids: vec![]
        }
    );
    assert_eq!(title_of(&core, "call_a"), "Call call_a");
    assert_eq!(rev_of(&core, "call_a"), 3);
    let sent = events.named(event_names::ENTITY_CHANGED);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["call"]["title"], "Call call_a");
    assert_eq!(sent[0]["call"]["rev"], 3);

    let page = history(&core, list_args(HistoryTarget::All)).await;
    assert_eq!(page.rows[0].status, ChangeStatus::Undone);
    assert!(!page.rows[0].undoable && page.rows[0].redoable);

    // A client still holding the pre-undo revision is told the call changed.
    let stale = rename(&core, "call_a", 2, "Stale").await.unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);

    let redone = redo(&core, handle.clone()).await.unwrap();
    assert_eq!(redone.undone, 1);
    assert_eq!(title_of(&core, "call_a"), "Renamed");
    assert_eq!(rev_of(&core, "call_a"), 4);
    assert_eq!(events.named(event_names::ENTITY_CHANGED).len(), 1);
    let page = history(&core, list_args(HistoryTarget::All)).await;
    assert_eq!(page.rows.len(), 2, "the redo is a new row, the log stays");
    assert_eq!(page.rows[0].status, ChangeStatus::Applied);
    assert!(page.rows[0].undoable && !page.rows[0].redoable);
    assert!(!page.rows[1].redoable, "already redone");

    assert_eq!(
        redo(&core, handle).await.unwrap_err().code,
        ErrorCode::NotUndone
    );
}

// #1588: an undone row says when it was undone, on the core's clock; a row that is not undone
// (the change before its undo, and the applied redo row) says nothing.
#[tokio::test]
async fn an_undone_row_says_when_it_was_undone() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a"]);
    let done = rename(&core, "call_a", 1, "Renamed").await.unwrap();
    let handle = target_change(&done.change_id);
    let page = history(&core, list_args(HistoryTarget::All)).await;
    assert_eq!(page.rows[0].undone_at, None);

    undo(&core, handle.clone()).await.unwrap();
    let page = history(&core, list_args(HistoryTarget::All)).await;
    assert_eq!(page.rows[0].status, ChangeStatus::Undone);
    assert_eq!(page.rows[0].undone_at, Some(TimestampMs(NOW)));

    redo(&core, handle).await.unwrap();
    let page = history(&core, list_args(HistoryTarget::All)).await;
    for row in &page.rows {
        match row.status {
            ChangeStatus::Undone => assert_eq!(row.undone_at, Some(TimestampMs(NOW))),
            _ => assert_eq!(row.undone_at, None, "{}", row.id.as_str()),
        }
    }
}

#[tokio::test]
async fn a_batch_with_one_row_edited_later_reverses_two_and_counts_one() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    seed(&core, &["call_a", "call_b", "call_c"]);
    let written = core
        .store()
        .write_batch(
            ["call_a", "call_b", "call_c"]
                .iter()
                .map(|id| set_title(id, "Bulk"))
                .collect(),
            meta("Renamed three calls"),
        )
        .unwrap();
    let batch = UndoTarget::Batch {
        batch_id: written[0].batch_id.clone().unwrap(),
    };
    rename(&core, "call_b", 2, "Edited later").await.unwrap();
    events.named(event_names::ENTITY_CHANGED);

    let page = history(&core, list_args(HistoryTarget::All)).await;
    let members: Vec<_> = page.rows.iter().filter(|r| r.batch_id.is_some()).collect();
    assert_eq!(members.len(), 3);
    assert!(members.iter().all(|r| r.batch_size == 3));

    let done = undo(&core, batch.clone()).await.unwrap();
    assert_eq!(
        done,
        UndoResult {
            undone: 2,
            skipped_edited_later: 1,
            // The kept row is the batch's row on call_b, for Activity's "Show".
            skipped_change_ids: vec![written[1].change_id.clone()]
        }
    );
    assert_eq!(title_of(&core, "call_a"), "Call call_a");
    assert_eq!(title_of(&core, "call_b"), "Edited later");
    assert_eq!(title_of(&core, "call_c"), "Call call_c");
    assert_eq!(events.named(event_names::ENTITY_CHANGED).len(), 2);

    // Only the kept row is left, and it was edited later: every target skipped.
    assert_eq!(
        undo(&core, batch.clone()).await.unwrap_err().code,
        ErrorCode::EditedLater
    );
    assert_eq!(redo(&core, batch).await.unwrap().undone, 2);
    assert_eq!(title_of(&core, "call_a"), "Bulk");
}

#[tokio::test]
async fn every_wrong_state_returns_its_typed_error() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a", "call_b"]);
    let done = rename(&core, "call_a", 1, "Renamed").await.unwrap();
    let handle = target_change(&done.change_id);

    let missing = target_change(&ChangeId::new("chg_missing"));
    assert_eq!(
        undo(&core, missing.clone()).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        redo(&core, missing).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        redo(&core, handle.clone()).await.unwrap_err().code,
        ErrorCode::NotUndone
    );
    undo(&core, handle.clone()).await.unwrap();
    assert_eq!(
        undo(&core, handle.clone()).await.unwrap_err().code,
        ErrorCode::AlreadyUndone
    );
    // An edit after the undo blocks the redo and hides Redo.
    rename(&core, "call_a", 3, "Newer").await.unwrap();
    assert_eq!(
        redo(&core, handle).await.unwrap_err().code,
        ErrorCode::EditedLater
    );
    let page = history(&core, list_args(HistoryTarget::All)).await;
    let original = page.rows.iter().find(|r| r.id == done.change_id).unwrap();
    assert!(!original.redoable);

    // Deleting a call is irreversible and its log keeps no content.
    core.calls_delete(
        &main_window(),
        CallsDeleteArgs {
            call_ids: vec![CallId::new("call_a")],
        },
    )
    .await
    .unwrap();
    let page = history(&core, list_args(HistoryTarget::All)).await;
    let tombstone = &page.rows[0];
    assert!(!tombstone.undoable);
    assert_eq!(
        undo(&core, target_change(&tombstone.id))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotUndoable
    );
    assert!(
        page.rows
            .iter()
            .filter(|r| r.entity.id == "call_a")
            .all(|r| r.before.is_none() && r.after.is_none()),
        "no title of a deleted call comes back through History"
    );
}

#[tokio::test]
async fn a_log_the_core_cannot_read_is_change_log_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a"]);
    let raw = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    raw.execute(
        "INSERT INTO changes (id, ts, actor, entity_type, entity_id, summary, reason, status)
         VALUES ('chg_odd', 1, 'robot', 'call', 'call_a', 's', 'r', 'applied')",
        [],
    )
    .unwrap();
    let err = core
        .history_list(&main_window(), list_args(HistoryTarget::All))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ChangeLogUnreadable);
}

#[tokio::test]
async fn settings_and_glossary_changes_undo_and_publish_their_own_state() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    let ctx = main_window();
    let settings = core.settings_get(&ctx, NoArgs {}).await.unwrap();
    let mut general = settings.general.clone();
    general.launch_at_login = !general.launch_at_login;
    let updated = core
        .settings_update(
            &ctx,
            SettingsUpdateArgs {
                rev: settings.rev,
                section: SettingsSection::General(general.clone()),
            },
        )
        .await
        .unwrap();
    events.named(event_names::SETTINGS_CHANGED);
    let page = history(&core, list_args(HistoryTarget::All)).await;
    let change = page
        .rows
        .iter()
        .find(|r| r.entity.kind == EntityKind::Setting)
        .unwrap();
    assert!(
        change.undoable && change.before.is_none(),
        "JSON sections are not inline text"
    );

    undo(&core, target_change(&change.id)).await.unwrap();
    let back = core.settings_get(&ctx, NoArgs {}).await.unwrap();
    assert_eq!(back.general, settings.general);
    assert!(
        back.rev.0 > updated.rev.0,
        "the revision moves with the undo"
    );
    assert_eq!(events.named(event_names::SETTINGS_CHANGED).len(), 1);
    redo(&core, target_change(&change.id)).await.unwrap();
    assert_eq!(
        core.settings_get(&ctx, NoArgs {}).await.unwrap().general,
        general
    );

    core.glossary_upsert(
        &ctx,
        GlossaryUpsertArgs {
            id: None,
            rev: None,
            term: "Kubernetes".into(),
            variants_latin: vec![],
            variants_cyrillic: vec![],
            spoken_forms: vec![],
            lang: None,
            always_apply: false,
        },
    )
    .await
    .unwrap();
    let page = history(&core, list_args(HistoryTarget::All)).await;
    let added = page
        .rows
        .iter()
        .find(|r| r.entity.kind == EntityKind::Glossary)
        .unwrap();
    undo(&core, target_change(&added.id)).await.unwrap();
    assert_eq!(terms(&core).await, 0);
    redo(&core, target_change(&added.id)).await.unwrap();
    assert_eq!(terms(&core).await, 1);
}

#[tokio::test]
async fn a_transcript_change_refreshes_the_call_file_and_the_speakers() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    core.store()
        .insert_batch(vec![
            call("call_a"),
            row(
                "speakers",
                &[
                    ("id", json!("spk_1")),
                    ("call_id", json!("call_a")),
                    ("label", json!("spk_1")),
                    ("n", json!(1)),
                    ("channel", json!("sys")),
                    ("pass", json!("live")),
                ],
            ),
            row(
                "segments",
                &[
                    ("id", json!("seg_1")),
                    ("call_id", json!("call_a")),
                    ("speaker_id", json!("spk_1")),
                    ("channel", json!("sys")),
                    ("t0_ms", json!(0)),
                    ("t1_ms", json!(1000)),
                    ("text", json!("kubernets")),
                    ("text_norm", json!("kubernets")),
                    ("pass", json!("live")),
                ],
            ),
        ])
        .unwrap();
    let fixed = core
        .store()
        .write(
            Mutation {
                entity_type: "segment",
                table: "segments",
                id: "seg_1".into(),
                base_rev: None,
                bump_rev: false,
                values: vec![
                    ("text", json!("Kubernetes")),
                    ("text_norm", json!("kubernetes")),
                ],
            },
            meta("Fixed a term"),
        )
        .unwrap();
    let renamed = core
        .store()
        .write(
            Mutation {
                entity_type: "speaker",
                table: "speakers",
                id: "spk_1".into(),
                base_rev: None,
                bump_rev: false,
                values: vec![("label", json!("Dana"))],
            },
            meta("Named a speaker"),
        )
        .unwrap();

    undo(&core, target_change(&fixed.change_id)).await.unwrap();
    let file = dir.path().join("audio/call_a/transcript.jsonl");
    let lines = std::fs::read_to_string(&file).unwrap();
    assert!(lines.contains("kubernets") && !lines.contains("Kubernetes"));

    events.named(event_names::ENTITY_CHANGED);
    undo(&core, target_change(&renamed.change_id))
        .await
        .unwrap();
    let sent = events.named(event_names::ENTITY_CHANGED);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "speakers");
    assert_eq!(sent[0]["call_id"], "call_a");
    redo(&core, target_change(&fixed.change_id)).await.unwrap();
    assert!(std::fs::read_to_string(&file)
        .unwrap()
        .contains("Kubernetes"));
}

// ---- slice 2: history_export over the NativeOps save panel ----

/// A save panel that answers `answer` (None = the user cancelled) and remembers what it was asked.
struct Panel {
    answer: Option<std::path::PathBuf>,
    asked: Mutex<Vec<(String, noter_core::SaveKind)>>,
}

impl noter_core::NativeOps for Panel {
    fn save_panel<'a>(
        &'a self,
        suggested_name: &'a str,
        kind: noter_core::SaveKind,
    ) -> noter_core::BoxFuture<'a, Option<std::path::PathBuf>> {
        self.asked
            .lock()
            .unwrap()
            .push((suggested_name.into(), kind));
        Box::pin(async move { self.answer.clone() })
    }
}

fn open_with_panel(dir: &Path, answer: Option<std::path::PathBuf>) -> (Core, Arc<Panel>) {
    let panel = Arc::new(Panel {
        answer,
        asked: Mutex::default(),
    });
    let deps = CoreDeps {
        native_ops: panel.clone(),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    (Core::open(dir, deps).expect("core opens"), panel)
}

/// The change log stamps rows with the wall clock, and `changes` is append-only, so the export
/// tests append their rows at known moments of the fixed clock's day (NOW is 2026-10-16 08:00 UTC)
/// and assert dates exactly.
fn log_title(dir: &Path, id: &str, call: &str, (before, after): (&str, &str), at: i64) {
    let db = noter_db::rusqlite::Connection::open(dir.join("noter.db")).unwrap();
    db.execute(
        "INSERT INTO changes (id, ts, actor, entity_type, entity_id, field, before, after, summary, reason, status, undoable)
         VALUES (?1, ?2, 'you', 'call', ?3, 'title', ?4, ?5, 'Changed call info', 'test', 'applied', 1)",
        noter_db::rusqlite::params![id, at, call, before, after],
    )
    .unwrap();
}

const MIDNIGHT: i64 = NOW - 8 * 3_600_000; // 2026-10-16 00:00 UTC
const AFTERNOON: i64 = MIDNIGHT + 14 * 3_600_000 + 5 * 60_000; // 2026-10-16 14:05 UTC
const LATE_YESTERDAY: i64 = MIDNIGHT - 60_000; // 2026-10-15 23:59 UTC

async fn export(
    core: &Core,
    scope: LogScope,
    format: LogFormat,
) -> Result<ExportResult, CoreError> {
    core.history_export(&main_window(), HistoryExportArgs { scope, format })
        .await
}

fn call_scope(id: &str) -> LogScope {
    LogScope::Call {
        call_id: CallId::new(id),
    }
}

#[tokio::test]
async fn export_markdown_writes_one_plain_line_per_change_after_the_panel_answers() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.md");
    let (core, panel) = open_with_panel(dir.path(), Some(target.clone()));
    seed(&core, &["call_a", "call_b"]);
    log_title(
        dir.path(),
        "chg_a",
        "call_a",
        ("Call call_a", "Planning"),
        AFTERNOON,
    );
    log_title(
        dir.path(),
        "chg_b",
        "call_b",
        ("Call call_b", "Other"),
        AFTERNOON,
    );

    let done = export(&core, call_scope("call_a"), LogFormat::Markdown)
        .await
        .unwrap();
    assert_eq!(
        (done.path.as_str(), done.files),
        (target.to_str().unwrap(), 1)
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "# Noter history: call-call_a\n\n- 2026-10-16 14:05 · You · Changed call info: Call call_a (“Call call_a” → “Planning”)\n"
    );
    let asked = panel.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].0 == "noter-history-call-call_a.md"
            && asked[0].1 == noter_core::SaveKind::Markdown
    );
}

#[tokio::test]
async fn export_json_carries_every_field_of_the_rows_in_the_period() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.json");
    let (core, panel) = open_with_panel(dir.path(), Some(target.clone()));
    seed(&core, &["call_a"]);
    log_title(
        dir.path(),
        "chg_early",
        "call_a",
        ("Call call_a", "Early"),
        LATE_YESTERDAY,
    );
    log_title(
        dir.path(),
        "chg_noon",
        "call_a",
        ("Early", "Planning"),
        AFTERNOON,
    );

    let page = history(&core, list_args(HistoryTarget::All)).await.rows;
    let row = |id: &str| page.iter().find(|r| r.id.as_str() == id).unwrap().clone();
    let (early, noon) = (row("chg_early"), row("chg_noon"));
    assert_eq!(
        (early.at, noon.at),
        (TimestampMs(LATE_YESTERDAY), TimestampMs(AFTERNOON))
    );
    let day = |from: &str, to: &str| LogScope::Period {
        from: LocalDate(from.into()),
        to: LocalDate(to.into()),
    };
    // The export is the History rows, oldest first, every field verbatim.
    let exported = |scope| async {
        export(&core, scope, LogFormat::Json).await.unwrap();
        serde_json::from_str::<Vec<ChangeRow>>(&std::fs::read_to_string(&target).unwrap()).unwrap()
    };
    assert_eq!(
        exported(day("2026-10-16", "2026-10-16")).await,
        vec![noon.clone()]
    );
    assert_eq!(
        exported(day("2026-10-15", "2026-10-15")).await,
        vec![early.clone()]
    );
    assert_eq!(exported(day("2026-10-14", "2026-10-14")).await, vec![]);
    assert_eq!(exported(day("2026-10-17", "2026-10-18")).await, vec![]);
    assert_eq!(exported(LogScope::Today).await, vec![noon.clone()]);
    for scope in [LogScope::Last7Days, LogScope::Last30Days] {
        assert_eq!(exported(scope).await, vec![early.clone(), noon.clone()]);
    }
    let names: Vec<_> = panel
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.0.clone())
        .collect();
    assert_eq!(names[0], "noter-history-2026-10-16-to-2026-10-16.json");
    assert!(names.contains(&"noter-history-2026-10-16.json".to_string()));
    assert!(names.contains(&"noter-history-last-7-days.json".to_string()));
}

#[tokio::test]
async fn export_json_reads_and_writes_more_than_one_page() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.json");
    let (core, _) = open_with_panel(dir.path(), Some(target.clone()));
    seed(&core, &["call_a"]);
    let mut db = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    let tx = db.transaction().unwrap();
    for n in 0..501 {
        tx.execute(
            "INSERT INTO changes (id, ts, actor, entity_type, entity_id, field, before, after, summary, reason, status, undoable)
             VALUES (?1, ?2, 'you', 'call', 'call_a', 'title', 'before', 'after', 'Changed call info', 'test', 'applied', 1)",
            noter_db::rusqlite::params![format!("chg_{n}"), AFTERNOON + n],
        ).unwrap();
    }
    tx.commit().unwrap();

    export(&core, call_scope("call_a"), LogFormat::Json)
        .await
        .unwrap();
    let rows: Vec<ChangeRow> = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
    assert_eq!(rows.len(), 501);
}

#[tokio::test]
async fn a_cancelled_panel_is_cancelled_and_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with_panel(dir.path(), None);
    seed(&core, &["call_a"]);
    let err = export(&core, LogScope::Last7Days, LogFormat::Markdown)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Cancelled);
    assert!(!dir.path().join("out.md").exists());
}

#[tokio::test]
async fn a_bad_scope_is_invalid_input_before_the_panel_opens() {
    let dir = tempfile::tempdir().unwrap();
    let (core, panel) = open_with_panel(dir.path(), Some(dir.path().join("out.md")));
    let bad = |from: &str, to: &str| LogScope::Period {
        from: LocalDate(from.into()),
        to: LocalDate(to.into()),
    };
    for scope in [
        bad("2026-10-17", "2026-10-16"),
        bad("2026-13-01", "2026-13-02"),
        bad("yesterday", "today"),
    ] {
        let err = export(&core, scope, LogFormat::Markdown).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
    }
    let missing = export(&core, call_scope("call_nope"), LogFormat::Markdown)
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    assert!(panel.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_export_never_brings_back_what_an_irreversible_delete_removed() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.json");
    let (core, _) = open_with_panel(dir.path(), Some(target.clone()));
    seed(&core, &["call_a"]);
    rename(&core, "call_a", 1, "Secret title").await.unwrap();
    core.calls_delete(
        &main_window(),
        CallsDeleteArgs {
            call_ids: vec![CallId::new("call_a")],
        },
    )
    .await
    .unwrap();
    let (from, to): (String, String) = core
        .store()
        .read(|c| c.query_row(
            "SELECT date(min(ts) / 1000, 'unixepoch'), date(max(ts) / 1000, 'unixepoch') FROM changes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))
        .unwrap();
    let scope = LogScope::Period {
        from: LocalDate(from),
        to: LocalDate(to),
    };
    for format in [LogFormat::Json, LogFormat::Markdown] {
        export(&core, scope.clone(), format).await.unwrap();
        let text = std::fs::read_to_string(&target).unwrap();
        assert!(
            text.contains("Deleted call"),
            "expected the tombstone row: {text}"
        );
        assert!(!text.contains("Secret title"), "{text}");
        assert!(!text.contains("Call call_a"), "{text}");
    }
}

#[tokio::test]
async fn model_bookkeeping_rows_stay_out_of_history_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.md");
    let (core, _) = open_with_panel(dir.path(), Some(target.clone()));
    seed(&core, &["call_a"]);
    rename(&core, "call_a", 1, "Planning").await.unwrap();
    let run = LlmRunId::new("llm_one");
    let values = [
        ("adapter", "scripted"),
        ("runtime_choice", "local"),
        ("model", "m"),
        ("skill", "post-call"),
        ("skill_version", "1.0.0"),
        ("prompt_hash", "h"),
    ]
    .map(|(k, v)| (k, json!(v)))
    .to_vec();
    core.store()
        .write(
            Mutation {
                entity_type: "llm_run",
                table: "llm_runs",
                id: run.as_str().into(),
                base_rev: None,
                bump_rev: false,
                values,
            },
            ChangeMeta {
                actor: Actor::Model {
                    llm_run_id: run,
                    runtime: RuntimeChoice::Local,
                    model: "m".into(),
                },
                summary: "Model run started".into(),
                ..meta("")
            },
        )
        .unwrap();

    noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .unwrap()
        .execute(
            "INSERT INTO changes (id, ts, actor, entity_type, entity_id, field, before, after, summary, reason, status, undoable)
             VALUES ('staged_pin', ?1, 'llm_run:llm_one', 'call', 'call_a', 'title', 'a', 'b', 'Staged pin', 'mcp', 'proposed', 0)",
            [NOW],
        )
        .unwrap();
    let staged = history(&core, list_args(HistoryTarget::All))
        .await
        .rows
        .into_iter()
        .find(|row| row.summary == "Staged pin")
        .unwrap();
    assert!(
        matches!(staged.actor, Actor::Model { runtime: RuntimeChoice::Local, model, .. } if model == "m")
    );

    for actor in [ActorFilter::All, ActorFilter::Models] {
        let mut args = list_args(HistoryTarget::All);
        args.actor = actor;
        let page = history(&core, args).await;
        assert!(page.rows.iter().all(|r| r.summary != "Model run started"));
    }
    export(&core, call_scope("call_a"), LogFormat::Markdown)
        .await
        .unwrap();
    let text = std::fs::read_to_string(&target).unwrap();
    assert!(
        text.contains("Changed call info"),
        "export must contain the user row: {text}"
    );
    assert!(!text.contains("Model run"));
}

// #1065: a changed item is named by its text, never by its id
#[tokio::test]
async fn history_names_a_changed_item_by_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, &["call_a"]);
    core.store()
        .insert_batch(vec![row(
            "items",
            &[
                ("id", json!("itm_a")),
                ("rev", json!(1)),
                ("call_id", json!("call_a")),
                ("kind", json!("decision")),
                ("text", json!("Ship drawer events behind a flag")),
                ("lang", json!("en")),
                ("status", json!("open")),
                ("review_state", json!("suggested")),
                ("created_by", json!("llm")),
            ],
        )])
        .unwrap();
    let accept = Mutation {
        entity_type: "item",
        table: "items",
        id: "itm_a".into(),
        base_rev: None,
        bump_rev: true,
        values: vec![("review_state", json!("accepted"))],
    };
    core.store().write(accept, meta("Accepted")).unwrap();

    let page = history(&core, list_args(HistoryTarget::All)).await;
    let change = &page.rows[0];
    assert_eq!(change.entity.kind, EntityKind::Item);
    assert_eq!(change.entity.label, "Ship drawer events behind a flag");
}

// cpt-noter-seq-people-prepare-one-on-one — #1092: naming a speaker as a person is logged on the speaker; the person's History lists it too
#[tokio::test]
async fn a_person_history_lists_the_namings_of_its_speakers() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    core.store()
        .insert_batch(vec![
            call("call_a"),
            row(
                "people",
                &[
                    ("id", json!("per_d")),
                    ("rev", json!(1)),
                    ("display_name", json!("Dmitri Sokolov")),
                    ("short_name", json!("Dmitri S.")),
                ],
            ),
            row(
                "speakers",
                &[
                    ("id", json!("spk_3")),
                    ("call_id", json!("call_a")),
                    ("label", json!("spk_3")),
                    ("n", json!(3)),
                    ("channel", json!("sys")),
                    ("pass", json!("live")),
                ],
            ),
        ])
        .unwrap();
    let named = core
        .store()
        .write(
            Mutation {
                entity_type: "speaker",
                table: "speakers",
                id: "spk_3".into(),
                base_rev: None,
                bump_rev: false,
                values: vec![("person_id", json!("per_d")), ("n", json!(null))],
            },
            meta("Named a speaker"),
        )
        .unwrap();
    let page = history(
        &core,
        list_args(HistoryTarget::Person {
            person_id: PersonId::new("per_d"),
        }),
    )
    .await;
    assert!(
        page.rows
            .iter()
            .any(|r| r.id.as_str() == named.change_id.as_str()),
        "{:?}",
        page.rows
    );
}
