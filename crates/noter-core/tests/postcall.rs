//! FEATURE cpt-noter-feature-core-postcall, slice 1: the PostCall job writes the outputs from the
//! live transcript section by section through the router (the scripted runtime here), and the
//! outputs commands read, edit, compare and undo them. Paused tokio time throughout.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/postcall.rs"]
mod postcall_common;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::sync::Arc;
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{Adapters, Core, CoreDeps, Scripted};
use noter_db::Insert;
use noter_jobs::{CaptureGuardState, Request, Trigger};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::{
    ActorFilter, AgentStatus, CallIdArgs, CallOutputs, EntityKind, HistoryListArgs, HistoryTarget,
    ItemFilter, ItemKind, ItemReviewArgs, ItemsListArgs, JobKind, JobRunStatus, OutputEditArgs,
    OutputMutation, OutputsProgress, OutputsStatus, RegenerateArgs, ReviewDecision, ReviewState,
    SectionKind, SectionState, SummaryIdArgs, UndoArgs, UndoTarget, VersionGetArgs, VersionKind,
    WindowLabel,
};
use noter_protocol::{
    CallId, CoreError, ErrorCode, ErrorDetail, JobRunId, PageRequest, Rev, RuntimeChoice,
    SummaryId, TimestampMs,
};
use serde_json::{json, Value};

const NOW: i64 = 1_790_000_000_000;
const CALL: &str = "call_pc";

impl Events {
    fn all(&self) -> Vec<(&'static str, Value)> {
        self.snapshot()
    }

    fn progress(&self) -> Vec<OutputsProgress> {
        self.all()
            .into_iter()
            .filter(|(e, _)| *e == "outputs:progress")
            .map(|(_, p)| serde_json::from_value(p).unwrap())
            .collect()
    }
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

/// A core on a temp dir whose router answers from `script`, with the scheduler started.
async fn open(script: &str) -> (Arc<Core>, Arc<Events>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let scripted = Scripted::parse(script).unwrap();
    let deps = CoreDeps {
        llm: Adapters::scripted(&scripted),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone())
    };
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    (core, events, dir)
}

// cpt-noter-algo-core-llm-gate-egress: inst-egress-recheck, through section generation.
#[tokio::test(start_paused = true)]
async fn privacy_changed_during_postcall_applies_to_every_later_section() {
    for (regenerate, sensitive) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut lines = if regenerate {
            vec![r#"{"on":"post-call"}"#; 7]
        } else {
            vec![]
        };
        lines.push(r#"{"on":"post-call","after_ms":10000}"#);
        let (core, _, _dir) = open(&lines.join("\n")).await;
        seed_call(&core, CALL, 3);
        let mut run = post_call(&core, CALL);
        if regenerate {
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
            run = core
                .outputs_regenerate(
                    &main_window(),
                    RegenerateArgs {
                        run_now_on_battery: None,
                        call_id: CallId::new(CALL),
                        sections: vec![],
                        runtime: None,
                        model: None,
                        skill: None,
                        local: false,
                    },
                )
                .await
                .unwrap()
                .job_run_id;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let cloud_rows = || {
            core.store()
                .read(|c| {
                    c.query_row(
                        "SELECT count(*) FROM audit_log WHERE kind = 'run'",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .unwrap()
        };
        let before = if regenerate { 8 } else { 1 };
        assert_eq!(cloud_rows(), before, "first section is in flight");
        if sensitive {
            core.capture_set_sensitive(
                &main_window(),
                noter_protocol::model::SensitiveArgs {
                    call_id: CallId::new(CALL),
                    sensitive: true,
                },
            )
            .await
            .unwrap();
        } else {
            let ctx = CommandCtx {
                caller: Caller::Window {
                    label: WindowLabel::Settings,
                },
            };
            let mut settings = core
                .settings_get(&ctx, noter_protocol::NoArgs {})
                .await
                .unwrap();
            settings.privacy.mode = noter_protocol::PrivacyMode::LocalOnly;
            core.settings_update(
                &ctx,
                noter_protocol::model::SettingsUpdateArgs {
                    rev: settings.rev,
                    section: noter_protocol::model::SettingsSection::Privacy(settings.privacy),
                },
            )
            .await
            .unwrap();
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
        assert_eq!(
            cloud_rows(),
            before,
            "no later transcript release after tightening privacy"
        );
        let out = outputs(&core, CALL).await;
        for section in &out.sections[1..] {
            assert_eq!(
                section.writer.as_ref().unwrap().runtime,
                RuntimeChoice::Local
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn postcall_applies_the_enabled_name_pseudonym_policy_to_its_cloud_packet() {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let scripted = Scripted::parse("").unwrap();
    let deps = CoreDeps {
        llm: Adapters::scripted(&scripted),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone())
    };
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    let ctx = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    };
    let mut settings = core
        .settings_get(&ctx, noter_protocol::NoArgs {})
        .await
        .unwrap();
    settings.privacy.pseudonymise_names = true;
    core.settings_update(
        &ctx,
        noter_protocol::model::SettingsUpdateArgs {
            rev: settings.rev,
            section: noter_protocol::model::SettingsSection::Privacy(settings.privacy),
        },
    )
    .await
    .unwrap();
    seed_call(&core, CALL, 1);
    core.store()
        .insert_batch(vec![ins(
            "people",
            vec![
                ("id", json!("per_named")),
                ("rev", json!(1)),
                ("display_name", json!("Anna Example")),
                ("short_name", json!("Anna")),
            ],
        )])
        .unwrap();
    noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .unwrap()
        .execute("UPDATE speakers SET person_id = 'per_named', name = 'Anna Example' WHERE call_id = 'call_pc'", [])
        .unwrap();
    post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let sent = scripted.received();
    assert!(!sent.is_empty());
    let packet = String::from_utf8_lossy(&sent[0].bytes);
    assert!(
        !packet.contains("Anna Example"),
        "name leaked in outgoing post-call bytes: {packet}"
    );
}

fn ins(table: &'static str, values: Vec<(&'static str, Value)>) -> Insert {
    Insert { table, values }
}

/// A stopped planning call, still `processing`, with `segments` live segments.
fn seed_call(core: &Core, id: &str, segments: i64) {
    postcall_common::seed_live_call(core, id, segments, NOW, None);
}

fn post_call(core: &Core, id: &str) -> JobRunId {
    let req = Request::for_call(JobKind::PostCall, Trigger::AfterCall, &CallId::new(id));
    core.scheduler().trigger(req).unwrap().expect("queued")
}

async fn outputs(core: &Core, id: &str) -> CallOutputs {
    core.outputs_get(
        &main_window(),
        CallIdArgs {
            call_id: CallId::new(id),
        },
    )
    .await
    .unwrap()
}

fn run_status(core: &Core, id: &JobRunId) -> (JobRunStatus, Option<ErrorCode>) {
    let run = core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .find(|r| &r.id == id)
        .unwrap();
    (run.status, run.error)
}

fn call_status(core: &Core, id: &str) -> (String, String) {
    let id = id.to_owned();
    core.store()
        .read(move |c| {
            c.query_row(
                "SELECT status, outputs_status FROM calls WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap()
}

fn count(core: &Core, table: &str) -> i64 {
    let sql = format!("SELECT count(*) FROM {table}");
    core.store()
        .read(move |c| c.query_row(&sql, [], |r| r.get(0)))
        .unwrap()
}

const ORDER: [SectionKind; 7] = [
    SectionKind::Summary,
    SectionKind::Decisions,
    SectionKind::ActionItems,
    SectionKind::OpenQuestions,
    SectionKind::PerParticipant,
    SectionKind::Risks,
    SectionKind::CallTypeExtras,
];

// @cpt-dod:cpt-noter-dod-core-postcall-tests:p1
#[tokio::test(start_paused = true)]
async fn sections_land_in_order_within_two_minutes_and_the_call_is_ready_after_the_first() {
    // Every section answers after 10 s: seven sections in order are well inside two minutes.
    let line = r#"{"on": "post-call", "after_ms": 10000}"#;
    let script = [line; 7].join("\n");
    let (core, events, _dir) = open(&script).await;
    seed_call(&core, CALL, 3);
    let started = tokio::time::Instant::now();
    let run = post_call(&core, CALL);
    while run_status(&core, &run).0 != JobRunStatus::Succeeded {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "outputs within two minutes"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let o = outputs(&core, CALL).await;
    let kinds: Vec<SectionKind> = o.sections.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, ORDER);
    assert_eq!(o.status, OutputsStatus::Ready);
    assert_eq!(o.sections[0].state, SectionState::Ready);
    assert_eq!(o.sections[0].body_md.as_deref(), Some("Scripted summary."));
    let decisions = o.sections[1].body_md.as_deref().unwrap();
    assert!(decisions.contains("Scripted decision"), "{decisions}");
    assert_eq!(o.sections[2].state, SectionState::Ready);
    // A valid section with nothing in it is empty, not an error.
    for empty in &o.sections[3..] {
        assert_eq!(empty.state, SectionState::Empty, "{:?}", empty.kind);
    }
    let writer = o.sections[0].writer.clone().expect("provenance");
    assert_eq!(writer.skill, "planning");
    assert_eq!(writer.generated_at, TimestampMs(NOW));
    assert_ne!(writer.runtime, RuntimeChoice::Local);
    assert!(!o.written_locally);
    assert_eq!(o.sections[0].version_count, 1);
    assert_eq!(o.sections[0].rev, Some(Rev(1)));
    assert_eq!(call_status(&core, CALL), ("ready".into(), "ready".into()));
    // Progress: writing, then the committed state, section by section, in the stated order.
    let progress = events.progress();
    let steps: Vec<(SectionKind, SectionState)> = progress
        .iter()
        .map(|p| (p.section, p.state.clone()))
        .collect();
    let mut wanted = vec![];
    for (n, kind) in ORDER.iter().enumerate() {
        wanted.push((*kind, SectionState::Writing));
        let done = if n < 3 {
            SectionState::Ready
        } else {
            SectionState::Empty
        };
        wanted.push((*kind, done));
    }
    assert_eq!(steps, wanted);
    assert_eq!(progress.last().unwrap().status, OutputsStatus::Ready);
    // The call row is ready, and published, as soon as the first section committed.
    let all = events.all();
    let at = |ok: &dyn Fn(&str, &Value) -> bool| all.iter().position(|(e, p)| ok(e, p));
    let first_ready = at(&|e, p| e == "outputs:progress" && p["state"]["type"] == "ready");
    let call_ready = at(&|e, p| e == "entity:changed" && p["call"]["status"] == "ready");
    let decisions = at(&|e, p| e == "outputs:progress" && p["section"] == "decisions");
    assert!(
        first_ready < call_ready && call_ready < decisions,
        "{all:?}"
    );
}

/// One shown card of `agent` in `call`, dismissed or not.
fn seed_card(core: &Core, n: usize, call: &str, agent: &str, dismissed: bool) {
    let state = if dismissed { "dismissed" } else { "pinned" };
    let badge = json!({ "id": agent, "name": "Agent", "badge": "A" }).to_string();
    core.store()
        .insert_batch(vec![ins(
            "cards",
            vec![
                ("id", json!(format!("{call}_card_{n}"))),
                ("call_id", json!(call)),
                ("agent_id", json!(agent)),
                ("agent", json!(badge)),
                ("kind", json!("ask")),
                ("title", json!("Who owns this?")),
                ("state", json!(state)),
                ("lang", json!("en")),
                ("created_at", json!(NOW - 3_000_000)),
                ("shown_at", json!(NOW - 3_000_000)),
                ("outcome", json!(state)),
            ],
        )])
        .unwrap();
}

// cpt-noter-algo-core-postcall-notify (inst-notify-no-backfill) with the D4 rule of
// cpt-noter-algo-core-agents-effective: an agent whose cards were mostly dismissed over the last
// ten calls of a type is switched off for that type after the call's outputs are written.
#[tokio::test(start_paused = true)]
async fn an_agent_with_mostly_dismissed_cards_over_ten_calls_switches_off_after_the_call() {
    let line = r#"{"on": "post-call", "after_ms": 10}"#;
    let (core, _events, _dir) = open(&[line; 7].join("\n")).await;
    let agents = core
        .agents_get(&main_window(), noter_protocol::NoArgs {})
        .await
        .unwrap();
    let planning = noter_protocol::CallTypeId("planning".into());
    let agent = agents
        .agents
        .iter()
        .find(|a| a.enabled && a.call_types.contains(&planning))
        .expect("an agent runs on planning")
        .id
        .as_str()
        .to_owned();
    // Ten calls of the type, each with five shown cards of the agent, four dismissed.
    let calls: Vec<String> = (0..9).map(|n| format!("call_old_{n}")).collect();
    for call in calls.iter().map(String::as_str).chain([CALL]) {
        seed_call(&core, call, 1);
        for n in 0..5 {
            seed_card(&core, n, call, &agent, n < 4);
        }
    }
    let run = post_call(&core, CALL);
    while run_status(&core, &run).0 != JobRunStatus::Succeeded {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let agents = core
        .agents_get(&main_window(), noter_protocol::NoArgs {})
        .await
        .unwrap();
    let status = agents
        .agents
        .into_iter()
        .find(|a| a.id.as_str() == agent)
        .unwrap()
        .status;
    let AgentStatus::SwitchedOff {
        call_type,
        after_calls,
        dismissed_pct,
        ..
    } = status
    else {
        panic!("{status:?}")
    };
    assert_eq!((call_type, after_calls, dismissed_pct), (planning, 10, 80));
}

#[tokio::test(start_paused = true)]
async fn a_failed_section_keeps_the_earlier_ones_and_the_later_ones_still_run() {
    let script = [
        r#"{"on": "post-call"}"#,
        r#"{"on": "post-call", "fail": "rate_limited"}"#,
    ]
    .join("\n");
    let (core, _events, _dir) = open(&script).await;
    seed_call(&core, CALL, 3);
    let run = post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let o = outputs(&core, CALL).await;
    assert_eq!(o.sections[0].state, SectionState::Ready);
    assert_eq!(
        o.sections[1].state,
        SectionState::Failed {
            code: ErrorCode::RuntimeUnavailable,
            local_fallback_available: true,
        }
    );
    assert_eq!(o.sections[1].summary_id, None);
    assert_eq!(o.sections[2].state, SectionState::Ready);
    assert_eq!(o.status, OutputsStatus::PartiallyFailed);
    assert_eq!(
        call_status(&core, CALL),
        ("ready".into(), "partially_failed".into())
    );
    // The run ends with the typed failure of its failed section.
    assert_eq!(
        run_status(&core, &run),
        (JobRunStatus::Failed, Some(ErrorCode::RuntimeUnavailable))
    );
}

#[tokio::test(start_paused = true)]
async fn try_again_on_the_failed_section_makes_the_call_ready() {
    let script = [
        r#"{"on": "post-call"}"#,
        r#"{"on": "post-call", "fail": "rate_limited"}"#,
    ]
    .join("\n");
    let (core, _events, _dir) = open(&script).await;
    seed_call(&core, CALL, 3);
    post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        outputs(&core, CALL).await.status,
        OutputsStatus::PartiallyFailed
    );
    let again = core
        .outputs_regenerate(
            &main_window(),
            RegenerateArgs {
                run_now_on_battery: None,
                call_id: CallId::new(CALL),
                sections: vec![SectionKind::Decisions],
                runtime: None,
                model: None,
                skill: None,
                local: false,
            },
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        run_status(&core, &again.job_run_id),
        (JobRunStatus::Succeeded, None)
    );
    let o = outputs(&core, CALL).await;
    assert_eq!(o.sections[1].state, SectionState::Ready);
    assert_eq!(o.status, OutputsStatus::Ready);
    assert_eq!(call_status(&core, CALL), ("ready".into(), "ready".into()));
}

#[tokio::test(start_paused = true)]
async fn when_no_section_is_written_the_call_fails_with_the_typed_reason() {
    let fail = r#"{"on": "post-call", "fail": "rate_limited"}"#;
    let (core, events, _dir) = open(&[fail; 7].join("\n")).await;
    seed_call(&core, CALL, 3);
    let run = post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(call_status(&core, CALL), ("failed".into(), "failed".into()));
    assert_eq!(
        run_status(&core, &run),
        (JobRunStatus::Failed, Some(ErrorCode::RuntimeUnavailable))
    );
    let o = outputs(&core, CALL).await;
    assert_eq!(o.status, OutputsStatus::Failed);
    assert!(o
        .sections
        .iter()
        .all(|s| matches!(s.state, SectionState::Failed { .. })));
    let published = events
        .all()
        .into_iter()
        .any(|(e, p)| e == "entity:changed" && p["call"]["status"] == "failed");
    assert!(published, "the failed call row is published");
}

#[tokio::test(start_paused = true)]
async fn continue_recording_between_sections_writes_nothing_further() {
    let script = [
        r#"{"on": "post-call"}"#,
        r#"{"on": "post-call", "after_ms": 5000}"#,
    ]
    .join("\n");
    let (core, _events, _dir) = open(&script).await;
    seed_call(&core, CALL, 3);
    let run = post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Continue Recording: the scheduler cancels the call's pipeline.
    core.capture_guard()
        .send(CaptureGuardState {
            live: true,
            resumed_call: Some(CallId::new(CALL)),
        })
        .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(run_status(&core, &run).0, JobRunStatus::Cancelled);
    assert_eq!(
        count(&core, "summaries"),
        1,
        "only the summary committed before the cancel"
    );
    let o = outputs(&core, CALL).await;
    assert_eq!(o.sections[0].state, SectionState::Ready);
    assert_eq!(o.sections[1].state, SectionState::Pending);
}

#[tokio::test(start_paused = true)]
async fn a_call_without_speech_has_empty_outputs_and_no_model_run() {
    let (core, _events, _dir) = open("").await;
    seed_call(&core, CALL, 0);
    let run = post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
    let o = outputs(&core, CALL).await;
    assert!(o.sections.iter().all(|s| s.state == SectionState::Empty));
    assert_eq!(count(&core, "llm_runs"), 0);
    assert_eq!(call_status(&core, CALL), ("ready".into(), "ready".into()));
}

#[tokio::test(start_paused = true)]
async fn a_deleted_call_ends_its_post_call_run_quietly() {
    let (core, _events, _dir) = open("").await;
    let run = post_call(&core, "call_gone");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
    let missing = core
        .outputs_get(
            &main_window(),
            CallIdArgs {
                call_id: CallId::new("call_gone"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
}

/// A ready call: the outputs the built-in scripted answers write.
async fn written() -> (Arc<Core>, Arc<Events>, tempfile::TempDir, CallOutputs) {
    let (core, events, dir) = open("").await;
    seed_call(&core, CALL, 3);
    post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let o = outputs(&core, CALL).await;
    assert_eq!(o.status, OutputsStatus::Ready);
    (core, events, dir, o)
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_page_review_outputs_reads_the_summary_run_and_its_recorded_price() {
    let (core, _, dir, out) = written().await;
    let summary_id = out.sections[0].summary_id.clone().unwrap();
    let db = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    for (runtime, cost, expected) in [
        ("claude_api_key", Some(0.31), Some(0.31)),
        ("codex_api_key", None, None),
        ("local", Some(0.31), None),
    ] {
        let changed = db
            .execute(
                "UPDATE llm_runs SET runtime_choice = ?1, cost_usd = ?2 WHERE id =
             (SELECT llm_run_id FROM summary_versions WHERE summary_id = ?3 AND n = 1)",
                noter_db::rusqlite::params![runtime, cost, summary_id.as_str()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let outputs = outputs(&core, CALL).await;
        let run = outputs.processing_run.unwrap();
        assert_eq!(run.kind, JobKind::PostCall);
        assert_eq!(run.call_id, Some(CallId::new(CALL)));
        assert_eq!(run.status, JobRunStatus::Succeeded);
        assert_eq!(
            outputs.sections[0].writer.as_ref().unwrap().cost_usd,
            expected
        );
        let list = core
            .output_versions(
                &main_window(),
                SummaryIdArgs {
                    summary_id: summary_id.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(list.versions[0].writer.as_ref().unwrap().cost_usd, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn item_sections_list_their_items_and_suggested_ones_wait_for_review() {
    let (core, _events, _dir, o) = written().await;
    let items = core
        .items_list(
            &main_window(),
            ItemsListArgs {
                filter: ItemFilter {
                    call_id: Some(CallId::new(CALL)),
                    ..ItemFilter::default()
                },
                page: PageRequest {
                    cursor: None,
                    limit: None,
                },
            },
        )
        .await
        .unwrap()
        .rows;
    assert!(!items.is_empty(), "the scripted run suggests items");
    for (section, kind) in [
        (SectionKind::Decisions, ItemKind::Decision),
        (SectionKind::ActionItems, ItemKind::ActionItem),
    ] {
        let listed = &o.sections.iter().find(|s| s.kind == section).unwrap().items;
        let want: Vec<_> = items.iter().filter(|i| i.kind == kind).collect();
        assert_eq!(listed.iter().collect::<Vec<_>>(), want, "{section:?}");
    }
    let suggested = items
        .iter()
        .filter(|i| i.review == ReviewState::Suggested)
        .count();
    assert!(suggested > 0);
    assert_eq!(o.review_waiting as usize, suggested);
    // A rejected suggestion is gone from its section and no longer waits (D75).
    let gone = items
        .iter()
        .find(|i| i.review == ReviewState::Suggested)
        .unwrap();
    core.item_review(
        &main_window(),
        ItemReviewArgs {
            item_id: gone.id.clone(),
            rev: gone.rev,
            decision: ReviewDecision::Reject,
        },
    )
    .await
    .unwrap();
    let after = outputs(&core, CALL).await;
    assert!(after
        .sections
        .iter()
        .all(|s| s.items.iter().all(|i| i.id != gone.id)));
    assert_eq!(after.review_waiting as usize, suggested - 1);
    // It counts as suppressed in its own section only: a regeneration does not suggest it again.
    let home = after
        .sections
        .iter()
        .filter(|s| s.suppressed_count > 0)
        .map(|s| (s.kind, s.suppressed_count))
        .collect::<Vec<_>>();
    let kind = match gone.kind {
        ItemKind::Decision => SectionKind::Decisions,
        _ => SectionKind::ActionItems,
    };
    assert_eq!(home, vec![(kind, 1)]);
}

async fn edit(
    core: &Core,
    call: &str,
    summary: &str,
    rev: u32,
    body: &str,
) -> Result<OutputMutation, CoreError> {
    core.output_edit(
        &main_window(),
        OutputEditArgs {
            call_id: CallId::new(call),
            summary_id: SummaryId::new(summary),
            rev: Rev(rev),
            body_md: body.into(),
        },
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn an_edit_adds_a_version_and_every_version_stays_readable() {
    let (core, events, _dir, o) = written().await;
    let summary = o.sections[0].summary_id.clone().unwrap();
    let edited = edit(&core, CALL, summary.as_str(), 1, "My **own** summary.")
        .await
        .unwrap();
    assert_eq!(
        edited.section.body_md.as_deref(),
        Some("My **own** summary.")
    );
    assert!(edited.section.user_edited);
    assert_eq!(edited.section.rev, Some(Rev(2)));
    assert_eq!(edited.section.version_count, 2);
    assert_eq!(edited.section.state, SectionState::Ready);
    // The edited section is published.
    let last = events.progress().pop().unwrap();
    assert_eq!(
        (last.section, last.state),
        (SectionKind::Summary, SectionState::Ready)
    );
    // A stale revision is a conflict that names the current one.
    let stale = edit(&core, CALL, summary.as_str(), 1, "Late")
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    assert_eq!(
        stale.detail,
        Some(ErrorDetail::Conflict {
            current_rev: Rev(2)
        })
    );
    // Raw HTML, another call's section, an unknown section, an unknown call.
    let html = edit(&core, CALL, summary.as_str(), 2, "<b>no</b>")
        .await
        .unwrap_err();
    assert_eq!(html.code, ErrorCode::InvalidInput);
    seed_call(&core, "call_other", 1);
    let wrong = edit(&core, "call_other", summary.as_str(), 2, "x")
        .await
        .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::InvalidInput);
    let unknown = edit(&core, CALL, "sum_nope", 1, "x").await.unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    let no_call = edit(&core, "call_gone", summary.as_str(), 2, "x")
        .await
        .unwrap_err();
    assert_eq!(no_call.code, ErrorCode::NotFound);
    // Both versions, in order, each readable whole for the UI's diff.
    let list = core
        .output_versions(
            &main_window(),
            SummaryIdArgs {
                summary_id: summary.clone(),
            },
        )
        .await
        .unwrap();
    let ns: Vec<(u32, VersionKind)> = list.versions.iter().map(|v| (v.n, v.kind)).collect();
    assert_eq!(
        ns,
        [(1, VersionKind::Generated), (2, VersionKind::UserEdit)]
    );
    assert!(list.versions[0].writer.is_some());
    assert!(list.versions[1].writer.is_none());
    let first = core
        .output_version_get(
            &main_window(),
            VersionGetArgs {
                summary_id: summary.clone(),
                version_id: list.versions[0].id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(first.body_md, "Scripted summary.");
    assert_eq!(first.meta, list.versions[0]);
    let elsewhere = core
        .output_version_get(
            &main_window(),
            VersionGetArgs {
                summary_id: o.sections[1].summary_id.clone().unwrap(),
                version_id: list.versions[0].id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(elsewhere.code, ErrorCode::NotFound);
    let none = core
        .output_versions(
            &main_window(),
            SummaryIdArgs {
                summary_id: SummaryId::new("sum_nope"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(none.code, ErrorCode::NotFound);
}

#[tokio::test(start_paused = true)]
async fn undoing_an_edit_brings_back_the_generated_version() {
    let (core, events, _dir, o) = written().await;
    let summary = o.sections[0].summary_id.clone().unwrap();
    let edited = edit(&core, CALL, summary.as_str(), 1, "Mine.")
        .await
        .unwrap();
    let before = events.progress().len();
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: UndoTarget::Change {
                change_id: edited.change_id,
            },
        },
    )
    .await
    .unwrap();
    let back = outputs(&core, CALL).await;
    assert_eq!(
        back.sections[0].body_md.as_deref(),
        Some("Scripted summary.")
    );
    assert!(!back.sections[0].user_edited);
    // The edit stays readable as a version of its own, as every version does.
    assert_eq!(back.sections[0].version_count, 2);
    // The section is published again after the undo.
    let progress = events.progress();
    assert!(progress.len() > before);
    assert_eq!(progress.last().unwrap().section, SectionKind::Summary);
}

#[tokio::test(start_paused = true)]
async fn an_edit_is_in_the_history_of_everything_and_of_its_call_with_the_items() {
    let (core, _events, _dir, o) = written().await;
    let summary = o.sections[0].summary_id.clone().unwrap();
    let edited = edit(&core, CALL, summary.as_str(), 1, "Mine.")
        .await
        .unwrap();
    for target in [
        HistoryTarget::All,
        HistoryTarget::Call {
            call_id: CallId::new(CALL),
        },
    ] {
        let page = core
            .history_list(
                &main_window(),
                HistoryListArgs {
                    target: target.clone(),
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
                },
            )
            .await
            .unwrap_or_else(|e| panic!("{target:?}: {e:?}"));
        let edit = page.rows.iter().find(|r| r.id == edited.change_id);
        assert_eq!(
            edit.map(|r| r.entity.kind),
            Some(EntityKind::Summary),
            "{target:?}"
        );
        // A section's versions are its bookkeeping: the section is the change.
        assert!(page.rows.iter().all(|r| !r.entity.id.starts_with("ver_")));
        assert!(
            page.rows.iter().any(|r| r.entity.kind == EntityKind::Item),
            "{target:?}: the call's items"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_page_review_outputs_restores_the_selected_local_run_after_restart() {
    check_local_regeneration_after_restart(true).await;
    check_local_regeneration_after_restart(false).await;
}

async fn check_local_regeneration_after_restart(local_available: bool) {
    use noter_protocol::model::{ApiKeySetArgs, KeyProvider};

    struct Power(bool);
    impl noter_core::PowerSource for Power {
        fn on_battery(&self) -> bool {
            self.0
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let scripted = Scripted::new();
    let cli = noter_core::ScriptedAccountCli::default();
    scripted.follow(&cli);
    let secrets = Arc::new(noter_core::MemorySecrets::default());
    let open_core = |battery| {
        let deps = CoreDeps {
            power: Arc::new(Power(battery)),
            llm: Adapters::scripted(&scripted),
            secrets: secrets.clone(),
            ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
        };
        let core = Arc::new(Core::open(dir.path(), deps).unwrap());
        core.start_first_run();
        core
    };
    let core = open_core(true);
    core.accounts_read_at_launch().await;
    core.api_key_set(
        &CommandCtx {
            caller: Caller::Window {
                label: WindowLabel::Settings,
            },
        },
        ApiKeySetArgs {
            provider: KeyProvider::Anthropic,
            key: "test-stand-in-value-0001".into(),
        },
    )
    .await
    .unwrap();
    seed_call(&core, CALL, 3);
    let args = RegenerateArgs {
        call_id: CallId::new(CALL),
        sections: vec![SectionKind::Decisions],
        local: true,
        runtime: None,
        model: Some("selected-local-model".into()),
        skill: Some(noter_protocol::CallTypeId("one_on_one".into())),
        run_now_on_battery: None,
    };
    let setup_packets = scripted.received().len();
    let initial = RegenerateArgs {
        sections: vec![SectionKind::Summary],
        local: false,
        ..args.clone()
    };
    let run = core
        .outputs_regenerate(&main_window(), initial)
        .await
        .unwrap()
        .job_run_id;
    let updated = core
        .outputs_regenerate(&main_window(), args)
        .await
        .unwrap()
        .job_run_id;
    assert_eq!(updated, run);
    // The archive's automatic default regeneration must not overwrite the user's pending choices.
    let archive = Request::for_call(JobKind::Regeneration, Trigger::OnDemand, &CallId::new(CALL));
    assert_eq!(
        core.scheduler().trigger(archive).unwrap(),
        Some(run.clone())
    );
    assert_eq!(
        outputs(&core, CALL).await.waiting_for_power,
        Some(run.clone())
    );
    assert_eq!(scripted.received().len(), setup_packets);
    // stop the core's background jobs first: under load one can still hold the core when it is dropped (issue 1285)
    core.shutdown().await;
    let first = Arc::downgrade(&core);
    drop(core);
    // A background task may still hold the core for a moment after the drop (#1285): it must let go, soon.
    for _ in 0..200 {
        if first.upgrade().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(first.upgrade().is_none());

    if !local_available {
        cli.set(serde_json::from_value(json!({"tool":"ollama", "installed":false})).unwrap());
    }
    let restored = open_core(false);
    tokio::time::sleep(Duration::from_secs(30)).await;
    let received = &scripted.received()[setup_packets..];
    if !local_available {
        assert!(
            received.is_empty(),
            "local-only regeneration fell back to cloud"
        );
        assert_eq!(
            run_status(&restored, &run),
            (JobRunStatus::Failed, Some(ErrorCode::RuntimeUnavailable))
        );
        return;
    }
    assert_eq!(run_status(&restored, &run).0, JobRunStatus::Succeeded);
    assert!(!received.is_empty());
    assert!(
        received.iter().all(|r| r.runtime == RuntimeChoice::Local),
        "restored run sent a cloud request"
    );
    assert!(received.iter().all(|r| r.model == "selected-local-model"));
    assert!(received
        .iter()
        .all(|r| String::from_utf8_lossy(&r.bytes).contains("one_on_one")));
    let out = outputs(&restored, CALL).await;
    let latest = out.processing_run.as_ref().unwrap();
    assert_eq!(latest.id, run);
    assert_eq!(latest.status, JobRunStatus::Succeeded);
    assert_eq!(latest.call_id, Some(CallId::new(CALL)));
    assert_eq!(
        out.sections
            .iter()
            .filter(|s| s.writer.is_some())
            .map(|s| s.kind)
            .collect::<Vec<_>>(),
        [SectionKind::Decisions]
    );
}

#[tokio::test(start_paused = true)]
async fn a_power_held_regeneration_checks_the_assistant_again_before_running_on_battery() {
    struct Battery;
    impl noter_core::PowerSource for Battery {
        fn on_battery(&self) -> bool {
            true
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let tools = noter_core::ScriptedAccountCli::default();
    let scripted = Scripted::new();
    scripted.follow(&tools);
    let deps = CoreDeps {
        power: Arc::new(Battery),
        llm: Adapters::scripted(&scripted),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    core.accounts_read_at_launch().await;
    seed_call(&core, CALL, 3);
    let mut args = RegenerateArgs {
        call_id: CallId::new(CALL),
        sections: vec![SectionKind::Decisions],
        local: true,
        model: None,
        runtime: None,
        skill: None,
        run_now_on_battery: None,
    };
    let run = core
        .outputs_regenerate(&main_window(), args.clone())
        .await
        .unwrap()
        .job_run_id;
    assert_eq!(
        outputs(&core, CALL).await.waiting_for_power.as_ref(),
        Some(&run)
    );
    args.run_now_on_battery = Some(run.clone());
    args.sections.clear();
    args.local = false;
    tools.set(serde_json::from_value(json!({"tool":"ollama", "installed":false})).unwrap());
    assert_eq!(
        core.outputs_regenerate(&main_window(), args.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::RuntimeUnavailable
    );
    assert_eq!(
        outputs(&core, CALL).await.waiting_for_power.as_ref(),
        Some(&run)
    );
    let log = std::fs::read_to_string(dir.path().join("logs/noter.log")).unwrap();
    for code in ["waiting_for_power", "runtime_unavailable"] {
        assert!(log
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .any(|r| r["command"] == "outputs_regenerate" && r["code"] == code));
    }
    tools.set(serde_json::from_value(json!({"tool":"ollama", "installed":true})).unwrap());
    assert_eq!(
        core.outputs_regenerate(&main_window(), args)
            .await
            .unwrap()
            .job_run_id,
        run
    );
    tokio::time::sleep(Duration::from_secs(30)).await;
    let out = outputs(&core, CALL).await;
    assert!(out.waiting_for_power.is_none());
    assert_eq!(
        out.sections
            .iter()
            .filter(|s| s.writer.is_some())
            .map(|s| s.kind)
            .collect::<Vec<_>>(),
        [SectionKind::Decisions]
    );
    assert!(out.written_locally);
}

#[tokio::test(start_paused = true)]
async fn regenerate_queues_a_regeneration_run_and_refuses_during_capture() {
    let (core, _events, _dir, _o) = written().await;
    let args = |call: &str| RegenerateArgs {
        run_now_on_battery: None,
        call_id: CallId::new(call),
        sections: vec![SectionKind::Summary],
        runtime: None,
        model: None,
        skill: None,
        local: false,
    };
    let accepted = core
        .outputs_regenerate(&main_window(), args(CALL))
        .await
        .unwrap();
    let run = core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .find(|r| r.id == accepted.job_run_id)
        .expect("a queued run");
    assert_eq!(run.kind, JobKind::Regeneration);
    let missing = core
        .outputs_regenerate(&main_window(), args("call_gone"))
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    core.capture_guard()
        .send(CaptureGuardState {
            live: true,
            resumed_call: None,
        })
        .unwrap();
    let blocked = core
        .outputs_regenerate(&main_window(), args(CALL))
        .await
        .unwrap_err();
    assert_eq!(blocked.code, ErrorCode::JobBlocked);
}

#[tokio::test(start_paused = true)]
async fn a_second_run_adds_versions_and_keeps_an_edit_made_while_the_model_ran() {
    let mut lines = vec![r#"{"on": "post-call"}"#; 7];
    lines.push(r#"{"on": "post-call", "after_ms": 5000}"#);
    let (core, _events, _dir) = open(&lines.join("\n")).await;
    seed_call(&core, CALL, 3);
    post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let summary = outputs(&core, CALL).await.sections[0]
        .summary_id
        .clone()
        .unwrap();
    // Continue Recording and a later stop queue a new generation; the summary is edited while
    // the model writes it.
    let run = post_call(&core, CALL);
    tokio::time::sleep(Duration::from_secs(1)).await;
    edit(&core, CALL, summary.as_str(), 1, "Mine.")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
    let again = outputs(&core, CALL).await;
    assert_eq!(again.sections[0].body_md.as_deref(), Some("Mine."));
    assert_eq!(again.sections[0].state, SectionState::Ready);
    assert_eq!(
        again.sections[0].version_count, 2,
        "the late generation is not kept over the edit"
    );
    assert_eq!(again.sections[1].version_count, 2);
    assert_eq!(again.sections[1].rev, Some(Rev(2)));
    assert_eq!(again.status, OutputsStatus::Ready);
}

#[tokio::test(start_paused = true)]
async fn regenerate_refuses_a_section_the_call_type_does_not_have() {
    let (core, _events, _dir) = open("").await;
    core.store()
        .insert_batch(vec![ins(
            "calls",
            vec![
                ("id", json!("call_1on1")),
                ("rev", json!(1)),
                ("started_at", json!(NOW - 3_600_000)),
                ("ended_at", json!(NOW - 60_000)),
                ("title", json!("1:1")),
                ("call_type", json!("one_on_one")),
                ("status", json!("ready")),
                ("mode_used", json!("cloud")),
            ],
        )])
        .unwrap();
    let args = |sections: Vec<SectionKind>| RegenerateArgs {
        run_now_on_battery: None,
        call_id: CallId::new("call_1on1"),
        sections,
        runtime: None,
        model: None,
        skill: None,
        local: false,
    };
    let extras = core
        .outputs_regenerate(&main_window(), args(vec![SectionKind::CallTypeExtras]))
        .await
        .unwrap_err();
    assert_eq!(extras.code, ErrorCode::InvalidInput);
    // No sections means all sections allowed for this call type.
    let accepted = core
        .outputs_regenerate(&main_window(), args(vec![]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        run_status(&core, &accepted.job_run_id).0,
        JobRunStatus::Succeeded
    );
    let output = outputs(&core, "call_1on1").await;
    assert_eq!(
        output
            .sections
            .iter()
            .map(|section| section.kind)
            .collect::<Vec<_>>(),
        [
            SectionKind::Summary,
            SectionKind::Decisions,
            SectionKind::ActionItems,
            SectionKind::OpenQuestions,
            SectionKind::PerParticipant,
            SectionKind::Risks,
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn speaker_naming_substitutes_labels_preserving_edits_and_publishes_the_section() {
    use noter_protocol::model::{RenameScope, RenameSpeakerArgs};
    use noter_protocol::PersonRef;
    let (core, events, _dir, out) = written().await;
    let summary = out
        .sections
        .iter()
        .find(|s| s.kind == SectionKind::Summary)
        .unwrap();
    let id = summary.summary_id.as_ref().unwrap();
    edit(
        &core,
        CALL,
        id.as_str(),
        summary.rev.unwrap().0,
        "Speaker 1 owns this. Speaker 10 stays. My own note.",
    )
    .await
    .unwrap();
    let named = core
        .transcript_rename_speaker(
            &main_window(),
            RenameSpeakerArgs {
                call_id: CallId::new(CALL),
                speaker_id: noter_protocol::SpeakerId::new(format!("{CALL}_spk")),
                person: PersonRef::New {
                    display_name: "Anna".into(),
                    email: None,
                },
                scope: RenameScope::WholeCall,
            },
        )
        .await
        .unwrap();
    let out = outputs(&core, CALL).await;
    let section = out
        .sections
        .iter()
        .find(|s| s.kind == SectionKind::Summary)
        .unwrap();
    assert_eq!(
        section.body_md.as_deref(),
        Some("Anna owns this. Speaker 10 stays. My own note.")
    );
    assert!(section.user_edited);
    assert_eq!(
        serde_json::to_value(section).unwrap()["names_updated"],
        true
    );
    assert!(events
        .all()
        .iter()
        .any(|(event, p)| *event == "entity:changed"
            && p["type"] == "section"
            && p["section"]["names_updated"] == true));
    let undo_args = UndoArgs {
        target: UndoTarget::Change {
            change_id: named.change_id.clone(),
        },
    };
    core.change_undo(&main_window(), undo_args.clone())
        .await
        .unwrap();
    let undone = outputs(&core, CALL).await;
    let undone = undone
        .sections
        .iter()
        .find(|s| s.kind == SectionKind::Summary)
        .unwrap();
    assert!(!undone.names_updated);
    assert_eq!(
        undone.body_md.as_deref(),
        Some("Speaker 1 owns this. Speaker 10 stays. My own note.")
    );
    core.change_redo(
        &main_window(),
        noter_protocol::model::RedoArgs {
            target: undo_args.target,
        },
    )
    .await
    .unwrap();
    assert!(
        outputs(&core, CALL)
            .await
            .sections
            .iter()
            .find(|s| s.kind == SectionKind::Summary)
            .unwrap()
            .names_updated
    );
    core.outputs_regenerate(
        &main_window(),
        RegenerateArgs {
            run_now_on_battery: None,
            call_id: CallId::new(CALL),
            sections: vec![SectionKind::Summary],
            runtime: None,
            model: None,
            skill: None,
            local: false,
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(
        !outputs(&core, CALL)
            .await
            .sections
            .iter()
            .find(|s| s.kind == SectionKind::Summary)
            .unwrap()
            .names_updated
    );
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_page_review_outputs_names_only_automatically_untitled_calls() {
    let script = json!({"on": "post-call", "after_ms": 1000, "output": {
        "title": "Release timing", "lang": "en", "summary_md": "Next week's release.",
        "decisions": [], "action_items": [], "open_questions": [], "risks": [], "per_participant": []
    }});
    for manual in [false, true] {
        let (core, _, dir) = open(&script.to_string()).await;
        seed_call(&core, CALL, 2);
        let db = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
        db.execute(
            "UPDATE calls SET title = 'Untitled call', title_pending = 1",
            [],
        )
        .unwrap();
        let run = post_call(&core, CALL);
        tokio::time::sleep(Duration::from_millis(500)).await;
        if manual {
            core.call_update(
                &main_window(),
                noter_protocol::model::CallUpdateArgs {
                    call_id: CallId::new(CALL),
                    rev: Rev(1),
                    title: Some("Untitled call".into()),
                    call_type: None,
                },
            )
            .await
            .unwrap();
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
        let title: String = db
            .query_row("SELECT title FROM calls", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            title,
            if manual {
                "Untitled call"
            } else {
                "Release timing"
            }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_core_call_end_outputs_model_types_only_unclassified_calls_never_user_set() {
    let script = |kind: Value| {
        json!({"on": "post-call", "after_ms": 1000, "output": {
            "call_type": kind, "lang": "en", "summary_md": "What the demo showed and the feedback.",
            "decisions": [], "action_items": [], "open_questions": [], "risks": [], "per_participant": []
        }})
        .to_string()
    };
    let undo = |core: &Arc<Core>, change: &str| {
        let core = core.clone();
        let change_id = noter_protocol::ChangeId::new(change);
        async move {
            core.change_undo(
                &main_window(),
                UndoArgs {
                    target: UndoTarget::Change { change_id },
                },
            )
            .await
            .unwrap();
        }
    };
    // (suggestion, the user picked a type and undid it) -> the type after a run and a retry.
    for (kind, user_undid, want) in [
        (json!("presentation_demo"), false, "presentation_demo"),
        (json!(null), false, "unclassified"),
        (json!("presentation_demo"), true, "unclassified"),
    ] {
        let (core, _, dir) = open(&script(kind)).await;
        seed_call(&core, CALL, 2);
        let db = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
        db.execute("UPDATE calls SET call_type = 'unclassified'", [])
            .unwrap();
        if user_undid {
            let set = core
                .call_update(
                    &main_window(),
                    noter_protocol::model::CallUpdateArgs {
                        call_id: CallId::new(CALL),
                        rev: Rev(1),
                        title: None,
                        call_type: Some(noter_protocol::CallTypeId("planning".into())),
                    },
                )
                .await
                .unwrap();
            undo(&core, set.change_id.as_str()).await;
        }
        let run = post_call(&core, CALL);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(run_status(&core, &run).0, JobRunStatus::Succeeded);
        let kind = || -> String {
            db.query_row("SELECT call_type FROM calls", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(kind(), want);
        if want == "presentation_demo" {
            // Automatic, undoable History entry; the undone suggestion is not reapplied on retry.
            let change: String = db
                .query_row(
                    "SELECT id FROM changes WHERE entity_id = ?1 AND actor LIKE 'job:%'
                     AND reason = 'automatic_call_type' AND undoable = 1",
                    [CALL],
                    |r| r.get(0),
                )
                .unwrap();
            undo(&core, &change).await;
            assert_eq!(kind(), "unclassified");
            let retry = post_call(&core, CALL);
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert_eq!(run_status(&core, &retry).0, JobRunStatus::Succeeded);
            assert_eq!(kind(), "unclassified");
        }
    }
}
