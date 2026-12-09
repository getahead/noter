//! FEATURE cpt-noter-feature-core-items-today (slice 2): call tags, the carry-forward query and
//! Today. Calendar reads go through a scripted `NativeServices`.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use test_support::FixedClock;

use common_events::Events;
use noter_core::{
    BoxFuture, CalendarAttendee, CalendarEvent, Core, CoreDeps, EnvironmentReading, NativeServices,
};
use noter_db::Insert;
use noter_protocol::ipc::{event_names, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
#[path = "common/row.rs"]
mod common_row;
use common_row::row;

/// 2026-10-16 08:00 UTC.
const NOW: i64 = 1_792_137_600_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// A Mac whose calendar permission and events the test scripts.
struct Calendar {
    access: PermissionState,
    events: Result<Vec<CalendarEvent>, ()>,
    reads: Arc<AtomicUsize>,
}

impl NativeServices for Calendar {
    fn permission(&self, kind: PermissionKind) -> PermissionState {
        match kind {
            PermissionKind::Calendar => self.access,
            _ => PermissionState::Granted,
        }
    }
    fn request_permission(&self, _: PermissionKind) -> BoxFuture<'_, PermissionState> {
        panic!("Today never asks for a permission")
    }
    fn environment(&self) -> EnvironmentReading {
        EnvironmentReading::default()
    }
    fn set_login_item(&self, _: bool) -> Result<(), CoreError> {
        Ok(())
    }
    fn calendar_events(
        &self,
        _: TimestampMs,
        _: TimestampMs,
    ) -> Result<Vec<CalendarEvent>, CoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.events
            .clone()
            .map_err(|()| CoreError::new(ErrorCode::CalendarUnavailable, "EventKit failed"))
    }
}

fn open_with(dir: &Path, native: Option<Calendar>) -> (Core, Arc<Events>) {
    let events = Arc::new(Events::default());
    let mut deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone());
    if let Some(native) = native {
        deps.native = Arc::new(native);
    }
    (Core::open(dir, deps).expect("core opens"), events)
}

fn open(dir: &Path) -> (Core, Arc<Events>) {
    open_with(dir, None)
}

#[tokio::test]
async fn a_calendar_change_invalidates_today_even_when_environment_facts_stay_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    let before = core
        .app_snapshot(&ctx(), NoArgs {})
        .await
        .unwrap()
        .environment;
    core.calendar_changed();
    let changed = events.named(event_names::ENV_CHANGED);
    assert_eq!(changed.len(), 1);
    let mut after: EnvironmentState = serde_json::from_value(changed[0].clone()).unwrap();
    assert_eq!(after.version.0, before.version.0 + 1);
    after.version = before.version;
    assert_eq!(after, before);
}

fn window(label: WindowLabel) -> CommandCtx {
    CommandCtx {
        caller: Caller::Window { label },
    }
}

fn ctx() -> CommandCtx {
    window(WindowLabel::Main)
}

fn call(id: &str, started: i64, status: &str) -> Insert {
    row(
        "calls",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("started_at", json!(started)),
            ("ended_at", json!(started + 600_000)),
            ("title", json!(format!("Call {id}"))),
            ("call_type", json!("planning")),
            ("status", json!(status)),
            ("mode_used", json!("cloud_redacted")),
        ],
    )
}

fn speaker(id: &str, call_id: &str, label: &str, person: &str) -> Insert {
    let n = id.chars().rev().find(|c| c.is_ascii_digit()).unwrap_or('1');
    row(
        "speakers",
        &[
            ("id", json!(id)),
            ("call_id", json!(call_id)),
            ("label", json!(format!("spk_{n}"))),
            ("n", json!(n.to_digit(10).unwrap_or(1))),
            ("channel", json!("sys")),
            ("person_id", json!(person)),
            ("name", json!(label)),
            ("named_by", json!("you")),
            ("pass", json!("live")),
        ],
    )
}

fn item(id: &str, call_id: &str, kind: &str, status: &str, review: &str) -> Insert {
    row(
        "items",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("call_id", json!(call_id)),
            ("kind", json!(kind)),
            ("text", json!(format!("Text of {id}"))),
            ("lang", json!("en")),
            ("status", json!(status)),
            ("review_state", json!(review)),
            ("created_by", json!("llm")),
            ("is_engineering", json!(0)),
        ],
    )
}

fn insert(core: &Core, rows: Vec<Insert>) {
    core.store().insert_batch(rows).unwrap();
}

fn exec(dir: &Path, sql: &str) {
    noter_db::rusqlite::Connection::open(dir.join("noter.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

fn count(core: &Core, table: &'static str) -> u32 {
    core.store()
        .read(move |c| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}

fn ids(items: &[ItemView]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

fn id(call_id: &str) -> CallId {
    CallId::new(call_id)
}

async fn tags(
    core: &Core,
    calls: &[&str],
    add: &[&str],
    remove: &[&str],
) -> Result<TagsSetResult, CoreError> {
    core.call_tags_set(
        &ctx(),
        TagsSetArgs {
            call_ids: calls.iter().map(|c| id(c)).collect(),
            add: add.iter().map(ToString::to_string).collect(),
            remove: remove.iter().map(ToString::to_string).collect(),
        },
    )
    .await
}

async fn tag_list(core: &Core) -> Vec<(String, u32)> {
    core.tags_list(&ctx(), NoArgs {})
        .await
        .unwrap()
        .tags
        .into_iter()
        .map(|t| (t.tag, t.calls))
        .collect()
}

fn call_tags(call: &CallRow) -> Vec<&str> {
    call.tags.iter().map(String::as_str).collect()
}

fn target(change_id: ChangeId) -> UndoTarget {
    UndoTarget::Change { change_id }
}

// ---- call tags ------------------------------------------------------------------------------

#[tokio::test]
async fn tags_are_added_removed_and_listed_with_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    insert(
        &core,
        vec![
            call("c1", NOW - DAY, "ready"),
            call("c2", NOW - 2 * DAY, "ready"),
        ],
    );

    let set = tags(&core, &["c1", "c2"], &["Roadmap", "q4"], &[])
        .await
        .unwrap();
    assert_eq!(set.calls.len(), 2);
    assert_eq!(call_tags(&set.calls[0]), ["q4", "Roadmap"]);
    assert_eq!(set.calls[0].rev, Rev(2));
    let published = events.named(event_names::ENTITY_CHANGED);
    assert_eq!(published.len(), 2, "whole changed calls, one event each");

    tags(&core, &["c1"], &[], &["roadmap"]).await.unwrap();
    assert_eq!(
        tag_list(&core).await,
        [("q4".to_string(), 2), ("Roadmap".to_string(), 1)]
    );
}

#[tokio::test]
async fn tags_are_unique_ignoring_case_and_repeats_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);

    let first = tags(&core, &["c1"], &["Alpha", "alpha", " ALPHA "], &[])
        .await
        .unwrap();
    assert_eq!(call_tags(&first.calls[0]), ["Alpha"]);
    let rev = first.calls[0].rev;

    let again = tags(&core, &["c1"], &["aLpHa"], &["missing"])
        .await
        .unwrap();
    assert_eq!(again.calls[0].rev, rev, "nothing changed, no new revision");
    assert_eq!(again.change_id, first.change_id, "and no new change row");
    assert_eq!(tag_list(&core).await, [("Alpha".to_string(), 1)]);
}

// cpt-noter-flow-core-items-today-tags: reject contradictory normalized intents atomically.
#[tokio::test]
async fn overlapping_tag_add_and_remove_is_invalid_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);
    let first = tags(&core, &["c1"], &["Alpha"], &[]).await.unwrap();
    events.named(event_names::ENTITY_CHANGED);
    let changes = count(&core, "changes");

    for (add, remove) in [
        (vec!["Alpha"], "alpha"),
        (vec![" ALPHA "], "alpha"),
        (vec!["new"], "NEW"),
        (vec!["other", "Alpha"], "alpha"),
    ] {
        let error = tags(&core, &["c1"], &add, &[remove]).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidInput);
        assert_eq!(
            error.detail,
            Some(ErrorDetail::Validation {
                field: "add".into(),
                rule: noter_protocol::error::ValidationRule::Duplicate,
            })
        );
    }
    let current = tags(&core, &["c1"], &[], &[]).await.unwrap();
    assert_eq!(current.calls, first.calls);
    assert_eq!(current.change_id, first.change_id);
    assert_eq!(count(&core, "changes"), changes);
    assert!(events.named(event_names::ENTITY_CHANGED).is_empty());
}

// cpt-noter-flow-core-items-today-tags: exercise an empty write after a positive preflight.
#[tokio::test]
async fn tags_unchanged_inside_the_transaction_return_the_existing_result() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);
    let first = tags(&core, &["c1"], &["Alpha"], &[]).await.unwrap();
    events.named(event_names::ENTITY_CHANGED);
    let changes = count(&core, "changes");
    // Keep the tag in place while exercising the real writer's before/after comparison.
    exec(
        dir.path(),
        "CREATE TRIGGER retain_tag AFTER DELETE ON call_tags BEGIN
        INSERT INTO call_tags (call_id, tag, tag_norm) VALUES (OLD.call_id, OLD.tag, OLD.tag_norm);
        END;",
    );
    let unchanged = tags(&core, &["c1"], &[], &["Alpha"]).await.unwrap();
    assert_eq!(unchanged.calls, first.calls);
    assert_eq!(unchanged.change_id, first.change_id);
    assert_eq!(unchanged.batch_id, None);
    assert_eq!(count(&core, "changes"), changes);
    assert!(events.named(event_names::ENTITY_CHANGED).is_empty());
}

// cpt-noter-flow-core-items-today-tags: a failed write is not an unchanged result.
#[tokio::test]
async fn tag_write_errors_still_fail_and_roll_back() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);
    exec(
        dir.path(),
        "CREATE TRIGGER fail_tag BEFORE INSERT ON call_tags BEGIN
        SELECT RAISE(ABORT, 'tag write failed'); END;",
    );
    assert_eq!(
        tags(&core, &["c1"], &["Alpha"], &[])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Internal
    );
    assert!(tag_list(&core).await.is_empty());
    assert_eq!(count(&core, "changes"), 0);
    assert!(events.named(event_names::ENTITY_CHANGED).is_empty());
}

#[tokio::test]
async fn invalid_tags_and_missing_calls_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);

    for bad in ["", "   ", &"x".repeat(33)] {
        let err = tags(&core, &["c1"], &["fine", bad], &[]).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput, "{bad:?}");
    }
    let err = tags(&core, &["c1", "gone"], &["fine"], &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(tag_list(&core).await.is_empty());
    assert_eq!(count(&core, "changes"), 0, "no orphan change rows");
}

#[tokio::test]
async fn undo_restores_the_tags_and_redo_sets_them_again() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);
    tags(&core, &["c1"], &["keep"], &[]).await.unwrap();
    let set = tags(&core, &["c1"], &["new"], &["keep"]).await.unwrap();
    assert_eq!(call_tags(&set.calls[0]), ["new"]);
    events.named(event_names::ENTITY_CHANGED);

    let undone = core
        .change_undo(
            &ctx(),
            UndoArgs {
                target: target(set.change_id.clone()),
            },
        )
        .await
        .unwrap();
    assert_eq!(undone.undone, 1);
    assert_eq!(tag_list(&core).await, [("keep".to_string(), 1)]);
    assert_eq!(events.named(event_names::ENTITY_CHANGED).len(), 1);

    let redone = core
        .change_redo(
            &ctx(),
            RedoArgs {
                target: target(set.change_id),
            },
        )
        .await
        .unwrap();
    assert_eq!(redone.undone, 1);
    assert_eq!(tag_list(&core).await, [("new".to_string(), 1)]);
}

#[tokio::test]
async fn undo_after_a_later_tag_edit_keeps_the_later_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    insert(&core, vec![call("c1", NOW - DAY, "ready")]);
    let first = tags(&core, &["c1"], &["a"], &[]).await.unwrap();
    tags(&core, &["c1"], &["b"], &[]).await.unwrap();

    let err = core
        .change_undo(
            &ctx(),
            UndoArgs {
                target: target(first.change_id),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::EditedLater);
    assert_eq!(tag_list(&core).await.len(), 2);
}

// ---- Today ------------------------------------------------------------------------------------

fn event(id: &str, title: &str, starts: i64, attendees: &[&str]) -> CalendarEvent {
    CalendarEvent {
        event: CalendarEventRef {
            id: CalendarEventId(id.into()),
            title: title.into(),
            starts_at: TimestampMs(starts),
            ends_at: TimestampMs(starts + HOUR),
        },
        platform: Some("Zoom".into()),
        attendees: attendees
            .iter()
            .map(|n| CalendarAttendee {
                name: (*n).into(),
                email: None,
            })
            .collect(),
    }
}

fn granted(events: Vec<CalendarEvent>) -> Calendar {
    Calendar {
        access: PermissionState::Granted,
        events: Ok(events),
        reads: Arc::new(AtomicUsize::new(0)),
    }
}

async fn today(core: &Core) -> Result<TodayView, CoreError> {
    core.today_get(&ctx(), NoArgs {}).await
}

/// Anna on three earlier calls, Bob on one more; items spread across them.
fn people_world(core: &Core) {
    insert(
        core,
        vec![
            row(
                "people",
                &[
                    ("id", json!("per_anna")),
                    ("rev", json!(1)),
                    ("display_name", json!("Anna Koval")),
                    ("short_name", json!("Anna K.")),
                ],
            ),
            row(
                "people",
                &[
                    ("id", json!("per_bob")),
                    ("rev", json!(1)),
                    ("display_name", json!("Bob Ray")),
                    ("short_name", json!("Bob Ray")),
                ],
            ),
            call("old", NOW - 20 * DAY, "ready"),
            call("mid", NOW - 10 * DAY, "ready"),
            call("new", NOW - 3 * DAY, "ready"),
            call("bob", NOW - 2 * DAY, "ready"),
            speaker("s1", "old", "Anna Koval", "per_anna"),
            speaker("s2", "mid", "Anna Koval", "per_anna"),
            speaker("s3", "new", "Anna Koval", "per_anna"),
            speaker("s4", "bob", "Bob Ray", "per_bob"),
            item("i_old", "old", "action_item", "open", "accepted"),
            item("i_mid", "mid", "action_item", "open", "accepted"),
            item("i_new", "new", "action_item", "open", "accepted"),
            item("i_sugg", "new", "decision", "open", "suggested"),
            item("i_rej", "new", "risk", "open", "rejected"),
            item("i_done", "new", "action_item", "done", "accepted"),
            item("i_q", "new", "open_question", "open", "accepted"),
            item("i_hand", "mid", "action_item", "handed_off", "accepted"),
            item("i_bob", "bob", "action_item", "open", "accepted"),
        ],
    );
}

#[tokio::test]
async fn known_attendees_carry_open_work_from_the_last_two_calls() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e1",
            "1:1 Anna",
            NOW + HOUR,
            &["Anna Koval", "Stranger"],
        )])),
    );
    people_world(&core);

    let view = today(&core).await.unwrap();
    assert_eq!(view.calendar, CalendarAccess::Granted);
    let card = &view.today[0];
    assert_eq!(card.title, "1:1 Anna");
    assert_eq!(
        card.attendees[0].person.as_ref().unwrap().id.as_str(),
        "per_anna"
    );
    assert!(
        card.attendees[1].person.is_none(),
        "an unknown attendee stays a bare name"
    );
    // Open accepted and suggested items of `new` and `mid`; `old` is a third call, rejected and
    // done work stays out, the question and the handoff have their own collections.
    let mut carried = ids(&card.items);
    carried.sort();
    assert_eq!(carried, ["i_mid", "i_new", "i_sugg"]);
    assert_eq!(ids(&card.questions), ["i_q"]);
    assert_eq!(ids(&card.handed_off), ["i_hand"]);
    assert_eq!(card.open_count, 5);
    let from = card
        .items
        .iter()
        .find(|i| i.id.as_str() == "i_mid")
        .unwrap();
    assert_eq!(from.carried_from.as_ref().unwrap().id.as_str(), "mid");
}

#[tokio::test]
async fn today_shows_the_last_summary_for_a_known_attendee() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e1",
            "1:1 Anna",
            NOW + HOUR,
            &["Anna Koval"],
        )])),
    );
    people_world(&core);
    insert(
        &core,
        vec![
            row(
                "summaries",
                &[
                    ("id", json!("sum_new")),
                    ("rev", json!(1)),
                    ("call_id", json!("new")),
                    ("kind", json!("summary")),
                    ("current_version_id", json!("ver_new")),
                ],
            ),
            row(
                "summary_versions",
                &[
                    ("id", json!("ver_new")),
                    ("summary_id", json!("sum_new")),
                    ("n", json!(1)),
                    ("kind", json!("generated")),
                    (
                        "body_md",
                        json!("Agreed to ship the launch plan.\nMore detail follows."),
                    ),
                    ("lang", json!("en")),
                    ("from_pass", json!("live")),
                    ("created_at", json!(NOW - 3 * DAY)),
                ],
            ),
        ],
    );

    let card = today(&core).await.unwrap().today.remove(0);
    let last_time = card
        .last_time
        .expect("the previous call has a saved summary");
    assert_eq!(last_time.call.id.as_str(), "new");
    assert_eq!(last_time.line, "Agreed to ship the launch plan.");
}

#[tokio::test]
async fn attendee_alias_is_resolved_on_the_today_card_and_carry_query() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e_alias",
            "1:1 Anna",
            NOW + HOUR,
            &["Annie   K"],
        )])),
    );
    people_world(&core);
    core.store()
        .insert_batch(vec![row(
            "person_aliases",
            &[
                ("id", json!("alias_anna")),
                ("person_id", json!("per_anna")),
                ("alias", json!("Annie K")),
                ("alias_norm", json!("annie k")),
            ],
        )])
        .unwrap();

    let card = today(&core).await.unwrap().today.remove(0);
    assert_eq!(
        card.attendees[0].person.as_ref().unwrap().id.as_str(),
        "per_anna"
    );
    assert!(card.items.iter().any(|item| item.id.as_str() == "i_new"));
}

#[tokio::test]
async fn unknown_attendees_alone_carry_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e1",
            "Intro",
            NOW + HOUR,
            &["Stranger"],
        )])),
    );
    people_world(&core);

    let card = &today(&core).await.unwrap().today[0];
    assert!(card.items.is_empty() && card.questions.is_empty() && card.handed_off.is_empty());
    assert_eq!(card.open_count, 0);
}

#[tokio::test]
async fn an_item_on_two_matching_calls_appears_once() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e1",
            "Sync",
            NOW + HOUR,
            &["Anna Koval", "Bob Ray"],
        )])),
    );
    people_world(&core);
    // Anna and Bob both spoke on `new`: its rows match through two people.
    insert(&core, vec![speaker("s5", "new", "Bob Ray", "per_bob")]);
    exec(
        dir.path(),
        "UPDATE items SET due_date = '2026-10-17' WHERE id = 'i_new'",
    );

    let view = today(&core).await.unwrap();
    let card = &view.today[0];
    let n = ids(&card.items).iter().filter(|i| **i == "i_new").count();
    assert_eq!(n, 1);
    assert!(!ids(&view.due_without_call).contains(&"i_new"));
}

async fn rank(dir: &Path, ranking: TodayRanking) -> Vec<String> {
    let (core, _) = open_with(
        dir,
        Some(granted(vec![event(
            "e1",
            "1:1 Anna",
            NOW + HOUR,
            &["Anna Koval"],
        )])),
    );
    let mut settings = core.settings_get(&ctx(), NoArgs {}).await.unwrap().today;
    settings.ranking = ranking;
    core.settings_update(
        &window(WindowLabel::Settings),
        SettingsUpdateArgs {
            rev: Rev(1),
            section: SettingsSection::Today(settings),
        },
    )
    .await
    .unwrap();
    insert(
        &core,
        vec![
            row(
                "people",
                &[
                    ("id", json!("per_anna")),
                    ("rev", json!(1)),
                    ("display_name", json!("Anna Koval")),
                    ("short_name", json!("Anna K.")),
                ],
            ),
            call("c_old", NOW - 9 * DAY, "ready"),
            call("c_new", NOW - 2 * DAY, "ready"),
            speaker("a1", "c_old", "Anna Koval", "per_anna"),
            speaker("a2", "c_new", "Anna Koval", "per_anna"),
            item("plain_late", "c_new", "decision", "open", "accepted"),
            item("owed_late", "c_new", "action_item", "open", "accepted"),
            item("owed_soon", "c_old", "action_item", "open", "accepted"),
            item("plain_soon", "c_old", "decision", "open", "accepted"),
        ],
    );
    exec(
        dir,
        "UPDATE items SET owner_person_id = 'per_anna' WHERE id IN ('owed_late', 'owed_soon');
         UPDATE items SET due_date = '2026-10-20' WHERE id IN ('owed_soon', 'plain_soon');
         UPDATE items SET due_date = '2026-10-30' WHERE id IN ('owed_late', 'plain_late');",
    );
    let card = today(&core).await.unwrap().today.remove(0);
    card.items
        .into_iter()
        .map(|i| i.id.as_str().to_string())
        .collect()
}

#[tokio::test]
async fn ranking_owed_to_todays_people_then_due_then_age() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        rank(dir.path(), TodayRanking::OwedToTodaysPeople).await,
        ["owed_soon", "owed_late", "plain_soon", "plain_late"]
    );
}

#[tokio::test]
async fn ranking_due_date_then_owed_to_you() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        rank(dir.path(), TodayRanking::DueThenOwedToYou).await,
        ["owed_soon", "plain_soon", "owed_late", "plain_late"]
    );
}

#[tokio::test]
async fn calendar_not_asked_or_denied_keeps_the_item_sections() {
    for (access, shown) in [
        (PermissionState::NotAsked, CalendarAccess::NotAsked),
        (PermissionState::Denied, CalendarAccess::Denied),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let (core, _) = open_with(
            dir.path(),
            Some(Calendar {
                access,
                events: Ok(vec![event("e", "Hidden", NOW + HOUR, &[])]),
                reads: reads.clone(),
            }),
        );
        people_world(&core);
        exec(
            dir.path(),
            "UPDATE items SET due_date = '2026-10-17' WHERE id = 'i_new'",
        );

        let view = today(&core).await.unwrap();
        assert_eq!(view.calendar, shown);
        assert!(view.today.is_empty() && view.this_week.is_empty());
        assert_eq!(ids(&view.due_without_call), ["i_new"]);
        assert_eq!(
            reads.load(Ordering::SeqCst),
            0,
            "calendar is not read without access"
        );
    }
}

#[tokio::test]
async fn the_first_failed_calendar_read_keeps_local_today_sections() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(Calendar {
            access: PermissionState::Granted,
            events: Err(()),
            reads: Arc::new(AtomicUsize::new(0)),
        }),
    );
    people_world(&core);
    insert(&core, vec![call("live", NOW - HOUR, "recording")]);
    exec(
        dir.path(),
        "UPDATE items SET due_date = '2026-10-15' WHERE id = 'i_new';
         UPDATE items SET done_at = 1792137000000 WHERE id = 'i_done';",
    );

    let view = today(&core).await.unwrap();
    assert_eq!(view.calendar, CalendarAccess::ReadFailed);
    assert!(view.today.is_empty() && view.this_week.is_empty());
    assert_eq!(view.live_call.unwrap().id, id("live"));
    assert_eq!(ids(&view.due_without_call), ["i_new"]);
    assert_eq!(ids(&view.done_today), ["i_done"]);
    assert_eq!(view.review_waiting, 1);
    assert_eq!(view.review_calls[0].id, id("new"));
}

#[tokio::test]
async fn sections_for_due_done_review_live_call_and_events_by_day() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![
            event("e_today", "Standup", NOW + HOUR, &[]),
            event("e_week", "Review", NOW + 2 * DAY, &[]),
            event("e_far", "Beyond", NOW + 9 * DAY, &[]),
        ])),
    );
    people_world(&core);
    insert(&core, vec![call("live", NOW - HOUR, "recording")]);
    exec(
        dir.path(),
        "UPDATE items SET due_date = '2026-10-15' WHERE id = 'i_new';
         UPDATE items SET due_date = '2026-10-16' WHERE id = 'i_mid';
         UPDATE items SET due_date = '2026-10-17' WHERE id = 'i_old';
         UPDATE items SET due_date = '2026-10-18' WHERE id = 'i_q';
         UPDATE items SET due_date = '2026-10-19' WHERE id = 'i_bob';
         UPDATE items SET done_at = 1792137000000 WHERE id = 'i_done';
         UPDATE calls SET calendar_event_id = 'e_today', privacy_class = 'sensitive' WHERE id = 'bob';",
    );

    let view = today(&core).await.unwrap();
    assert_eq!(view.date.0, "2026-10-16");
    assert_eq!(view.live_call.as_ref().unwrap().id.as_str(), "live");
    assert_eq!(view.today.len(), 1);
    assert_eq!(view.today[0].call_id.as_ref().unwrap().as_str(), "bob");
    assert!(view.today[0].sensitive);
    assert_eq!(view.this_week[0].title, "Review");
    assert_eq!(view.this_week.len(), 1, "the horizon is a week");
    let mut due = ids(&view.due_without_call);
    due.sort();
    assert_eq!(
        due,
        ["i_mid", "i_new", "i_old", "i_q"],
        "open accepted items due through Sunday, including overdue items"
    );
    assert_eq!(ids(&view.done_today), ["i_done"]);
    assert_eq!(view.review_waiting, 1);
    assert!(!view.first_use);
    assert_eq!(view.ranking, TodayRanking::OwedToTodaysPeople);
}

#[tokio::test]
async fn an_empty_core_is_first_use_without_invented_work() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    let view = today(&core).await.unwrap();
    assert!(view.first_use && view.today.is_empty() && view.due_without_call.is_empty());
    assert_eq!(view.calendar, CalendarAccess::NotAsked);
    assert_eq!(view.review_waiting, 0);
}

#[tokio::test]
async fn reading_today_never_changes_an_item() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(
        dir.path(),
        Some(granted(vec![event(
            "e1",
            "1:1 Anna",
            NOW + HOUR,
            &["Anna Koval"],
        )])),
    );
    people_world(&core);
    let before = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT status || ':' || review_state FROM items WHERE id = 'i_new'",
                [],
                |row| row.get::<_, String>(0),
            )
        })
        .unwrap();
    today(&core).await.unwrap();
    assert_eq!(count(&core, "changes"), 0);
    let after = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT status || ':' || review_state FROM items WHERE id = 'i_new'",
                [],
                |row| row.get::<_, String>(0),
            )
        })
        .unwrap();
    assert_eq!(before, "open:accepted");
    assert_eq!(after, before);
}

#[tokio::test]
async fn tags_across_calls_return_their_batch_and_one_undo_reverses_them_all() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    insert(
        &core,
        vec![
            call("c1", NOW - DAY, "ready"),
            call("c2", NOW - 2 * DAY, "ready"),
        ],
    );
    let single = tags(&core, &["c1"], &["solo"], &[]).await.unwrap();
    assert_eq!(single.batch_id, None, "one changed call has no batch");

    let both = tags(&core, &["c1", "c2"], &["team"], &[]).await.unwrap();
    let batch = both.batch_id.clone().expect("several calls share a batch");
    let undone = core
        .change_undo(
            &ctx(),
            UndoArgs {
                target: UndoTarget::Batch { batch_id: batch },
            },
        )
        .await
        .unwrap();
    assert_eq!(undone.undone, 2);
    assert_eq!(tag_list(&core).await, [("solo".to_string(), 1)]);

    let nothing = tags(&core, &["c1", "c2"], &[], &["absent"]).await.unwrap();
    assert_eq!(
        nothing.batch_id, None,
        "a request that changed nothing has no batch"
    );
}

#[tokio::test]
async fn review_links_include_suggestions_and_only_visible_unnamed_speakers() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    people_world(&core);
    exec(
        dir.path(),
        "UPDATE speakers SET person_id = NULL, n = 1, named_by = NULL WHERE id = 's4';
        INSERT INTO speakers (id, call_id, label, n, channel, person_id, name, pass)
        VALUES ('archive_named', 'bob', 'spk_4', 4, 'sys', 'per_bob', 'Bob Ray', 'archive');
        UPDATE speakers SET person_id = NULL, n = 1, named_by = NULL WHERE id = 's2';",
    );
    let view = serde_json::to_value(today(&core).await.unwrap()).unwrap();
    assert_eq!(view["unnamed_speakers"], 1);
    let calls = view["review_calls"].as_array().unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["new", "mid"]
    );
    assert_eq!(view["review_waiting"], 1);
    exec(
        dir.path(),
        "UPDATE items SET review_state = 'accepted' WHERE id = 'i_sugg';
        UPDATE speakers SET person_id = 'per_anna', n = NULL WHERE id = 's2';",
    );
    let view = serde_json::to_value(today(&core).await.unwrap()).unwrap();
    assert_eq!(view["review_calls"], json!([]));
    assert_eq!(view["unnamed_speakers"], 0);
}

// cpt-noter-seq-call-page-review-suggested-items (#1038): the call page offers no review while recording
#[tokio::test]
async fn a_call_still_recording_is_not_offered_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    people_world(&core);
    for status in ["recording", "paused"] {
        exec(
            dir.path(),
            &format!("UPDATE calls SET status = '{status}' WHERE id = 'new';"),
        );
        let view = today(&core).await.unwrap();
        assert_eq!(
            view.review_waiting, 0,
            "{status}: its suggestions wait for its outputs"
        );
        assert!(
            view.review_calls.is_empty(),
            "{status}: no link to a page with nothing to review"
        );
    }
    exec(
        dir.path(),
        "UPDATE calls SET status = 'ready' WHERE id = 'new';",
    );
    let view = today(&core).await.unwrap();
    assert_eq!(view.review_waiting, 1);
    assert_eq!(view.review_calls[0].id.as_str(), "new");
}

// cpt-noter-seq-today-review-before-call: an address-only attendee is private on Today.
#[tokio::test]
async fn today_renders_an_email_only_guest_without_the_address() {
    let mut meeting = event("private", "Meeting", NOW + HOUR, &["hidden@example.test"]);
    meeting.attendees[0].email = Some("hidden@example.test".into());
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open_with(dir.path(), Some(granted(vec![meeting])));
    let card = today(&core).await.unwrap().today.remove(0);
    assert_eq!(card.attendees[0].name, "Guest");
    assert!(!serde_json::to_string(&card)
        .unwrap()
        .contains("hidden@example.test"));
}
