//! FEATURE cpt-noter-feature-core-postcall, slice 2: chunks and embeddings of the transcript,
//! suggested items with their evidence, the merge regeneration, the archive pass and the
//! Summary-ready notification. The scripted runtime and the scripted engine answer; paused time.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/postcall.rs"]
mod postcall_common;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_support::FixedClock;

use noter_core::{
    Adapters, Core, CoreDeps, Notification, NotificationKind, Placement, Scripted, Surfaces,
    TrayModel,
};
use noter_engine_client::scripted::{Script, ScriptedEngine};
use noter_jobs::{Request, Trigger};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};

const NOW: i64 = 1_790_000_000_000;
const CALL: &str = "call_pc";

impl Events {
    fn entity(&self) -> Vec<Value> {
        self.snapshot()
            .into_iter()
            .filter(|(e, _)| *e == "entity:changed")
            .map(|(_, p)| p)
            .collect()
    }
}

/// The native layer: only what was posted matters here.
#[derive(Default)]
struct Posted(Mutex<Vec<Notification>>);

impl Surfaces for Posted {
    fn show_record_prompt(&self, _: &noter_core::Placement) {}
    fn close_record_prompt(&self) {}
    fn show_call_window(&self, _: &Placement) {}
    fn make_call_window_key(&self) {}
    fn place_call_window(&self, _: &Placement, _: bool) {}
    fn hide_call_window(&self) {}
    fn hide_all(&self) {}
    fn restore_all(&self) {}
    fn set_tray(&self, _: &TrayModel) {}
    fn announce(&self, _: &str, _: Politeness) {}
    fn open_external(&self, _: &ExternalTarget) {}
    fn show_window(&self, _: WindowLabel) {}
    fn call_surface_visible(&self) -> bool {
        false
    }
    fn post_notification(&self, n: &Notification) {
        self.0.lock().unwrap().push(n.clone());
    }
}

struct Rig {
    core: Arc<Core>,
    events: Arc<Events>,
    posted: Arc<Posted>,
    dir: tempfile::TempDir,
    engine: ScriptedEngine,
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

/// A core whose router answers from `script` and whose engine is scripted, with a data
/// container (`engine: true`) or without one.
async fn open(script: &str, engine: bool) -> Rig {
    open_with_offline_script(script, engine, None).await
}

async fn open_with_offline_script(
    script: &str,
    engine_enabled: bool,
    offline_script: Option<Script>,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let posted = Arc::new(Posted::default());
    let scripted = Scripted::parse(script).unwrap();
    let mut deps = CoreDeps {
        llm: Adapters::scripted(&scripted),
        surfaces: posted.clone(),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone())
    };
    let mut engine = ScriptedEngine::new();
    if let Some(offline_script) = offline_script {
        engine = engine.with_script(offline_script);
    }
    if engine_enabled {
        engine = engine.with_container(dir.path());
        deps.engine = Arc::new(engine.clone());
    }
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    Rig {
        core,
        events,
        posted,
        dir,
        engine,
    }
}

#[tokio::test(start_paused = true)]
async fn archive_install_keeps_speaker_and_term_edits_made_during_the_offline_pass() {
    use noter_protocol::engine::{EngineSegment, EngineSegmentState};

    let fixture = tempfile::tempdir().unwrap();
    let result_path = fixture.path().join("archive.json");
    let result = noter_protocol::engine::ArchiveResult {
        call_id: CallId::new(CALL),
        backend: noter_protocol::engine::AsrBackend::WhisperLargeV3,
        segments: vec![EngineSegment {
            id: "archive_0".into(),
            call_id: CallId::new(CALL),
            channel: AudioChannel::Sys,
            t0_ms: OffsetMs(0),
            t1_ms: OffsetMs(5_000),
            state: EngineSegmentState::Confirmed,
            lang: Lang::En,
            lang_p: 0.99,
            speaker_label: "spk_1".into(),
            text: "We agree on step 0.".into(),
            words_path: None,
            avg_logprob: -0.1,
            no_speech_p: 0.0,
            corrections: vec![],
            crosstalk_labels: vec![],
        }],
    };
    std::fs::write(&result_path, serde_json::to_vec(&result).unwrap()).unwrap();
    let script = serde_json::json!({
        "on": "offline_pass",
        "after_ms": 500,
        "event": {
            "type": "offline_done",
            "call_id": CALL,
            "result_path": result_path
        }
    })
    .to_string();
    let r = open_with_offline_script("", true, Some(Script::parse(&script).unwrap())).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::ArchivePass, CALL);
    for _ in 0..100 {
        if r.engine.commands().iter().any(|command| {
            matches!(
                command,
                noter_protocol::engine::EngineCommand::OfflinePass { .. }
            )
        }) {
            break;
        }
        tokio::task::yield_now().await;
    }
    r.core
        .transcript_rename_speaker(
            &main_window(),
            RenameSpeakerArgs {
                call_id: CallId::new(CALL),
                speaker_id: SpeakerId::new(format!("{CALL}_spk")),
                person: PersonRef::New {
                    display_name: "Grace Hopper".into(),
                    email: None,
                },
                scope: RenameScope::WholeCall,
            },
        )
        .await
        .unwrap();
    r.core
        .transcript_fix_term(
            &main_window(),
            FixTermArgs {
                call_id: CallId::new(CALL),
                release_token: None,
                segment_id: SegmentId::new(format!("{CALL}_seg_0")),
                range: TextRange { start: 3, end: 8 },
                replacement: "concur".into(),
                add_to_glossary: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    assert_eq!(
        rows(
            &r.core,
            &format!("SELECT name FROM speakers WHERE call_id = '{CALL}' AND pass = 'archive'")
        ),
        vec![vec![json!("Grace Hopper")]]
    );
    assert_eq!(
        rows(
            &r.core,
            &format!("SELECT text FROM segments WHERE call_id = '{CALL}' AND pass = 'archive'")
        ),
        vec![vec![json!("We concur on step 0.")]]
    );
    assert_eq!(
        rows(
            &r.core,
            &format!(
                "SELECT corrections FROM segments WHERE call_id = '{CALL}' AND pass = 'archive'"
            )
        ),
        vec![vec![json!(
            r#"[{"range":{"start":3,"end":9},"original":"agree"}]"#
        )]]
    );
}

/// A stopped planning call, still `processing`, with `segments` live segments of a speaker the
/// user named.
fn seed_call(core: &Core, id: &str, segments: i64) {
    postcall_common::seed_live_call(core, id, segments, NOW, Some("Anna Lee"));
}

fn trigger(core: &Core, kind: JobKind, id: &str) -> JobRunId {
    let on = if kind == JobKind::Regeneration {
        Trigger::OnDemand
    } else {
        Trigger::AfterCall
    };
    let req = Request::for_call(kind, on, &CallId::new(id));
    core.scheduler().trigger(req).unwrap().expect("queued")
}

async fn settle(core: &Core, run: &JobRunId) -> JobRunRow {
    for _ in 0..600 {
        let row = core
            .scheduler()
            .runs()
            .unwrap()
            .into_iter()
            .find(|r| &r.id == run)
            .unwrap();
        if matches!(
            row.status,
            JobRunStatus::Succeeded | JobRunStatus::Failed | JobRunStatus::Cancelled
        ) {
            return row;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("the run never ended");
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

fn rows(core: &Core, sql: &str) -> Vec<Vec<Value>> {
    use noter_db::rusqlite::types::ValueRef;
    let sql = sql.to_owned();
    core.store()
        .read(move |c| {
            let mut stmt = c.prepare(&sql)?;
            let n = stmt.column_count();
            let rows = stmt.query_map([], |r| {
                (0..n)
                    .map(|i| {
                        Ok(match r.get_ref(i)? {
                            ValueRef::Null => Value::Null,
                            ValueRef::Integer(v) => json!(v),
                            ValueRef::Real(v) => json!(v),
                            ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                            ValueRef::Blob(b) => json!(b.len()),
                        })
                    })
                    .collect()
            })?;
            rows.collect()
        })
        .unwrap()
}

/// A post-call output whose summary and extras are `summary` and `extras`, with no items.
fn output(summary: &str, extras: &str) -> String {
    json!({"on": "post-call", "output": {
        "lang": "en", "summary_md": summary, "decisions": [], "action_items": [],
        "open_questions": [], "risks": [], "per_participant": [], "extras_md": extras
    }})
    .to_string()
}

#[tokio::test(start_paused = true)]
async fn post_call_chunks_and_embeds_the_live_transcript_before_the_sections() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    let chunks = rows(
        &r.core,
        "SELECT call_id, t0_ms, t1_ms, text, token_count, embedding FROM chunks",
    );
    assert_eq!(chunks.len(), 1, "three short lines are one chunk");
    let c = &chunks[0];
    assert_eq!(c[..3], [json!(CALL), json!(0), json!(25_000)]);
    let text = c[3].as_str().unwrap();
    assert!(text.starts_with("Call: Planning · planning · "), "{text}");
    assert!(text.contains("\nAnna Lee: We agree on step 0.\n"), "{text}");
    assert!(c[4].as_i64().unwrap() > 0);
    assert_eq!(c[5], json!(1024 * 4), "one float32 vector of 1024 values");
    // The chunk write is one logged, non-undoable change of the job.
    let logged = rows(
        &r.core,
        "SELECT entity_type, field, undoable FROM changes WHERE field = 'chunks'",
    );
    assert_eq!(logged, vec![vec![json!("call"), json!("chunks"), json!(0)]]);
    // summary.md is written from the committed sections.
    let md =
        std::fs::read_to_string(r.dir.path().join(format!("audio/{CALL}/summary.md"))).unwrap();
    assert!(md.starts_with("## Summary\n\nScripted summary.\n"), "{md}");
    assert!(md.contains("## Decisions\n\n- Scripted decision"), "{md}");
}

#[tokio::test(start_paused = true)]
async fn without_embeddings_the_chunks_stay_and_the_outputs_are_still_written() {
    // No data folder: the engine refuses every embedding.
    let r = open("", false).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    let chunks = rows(&r.core, "SELECT embedding FROM chunks");
    assert_eq!(chunks, vec![vec![Value::Null]]);
    assert_eq!(outputs(&r.core, CALL).await.status, OutputsStatus::Ready);
}

#[tokio::test(start_paused = true)]
async fn suggested_items_carry_their_evidence_and_reviewed_ones_are_never_suggested_again() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    settle(&r.core, &run).await;
    let items = rows(
        &r.core,
        "SELECT id, kind, text, review_state, created_by FROM items ORDER BY kind",
    );
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0][1..],
        [
            json!("action_item"),
            json!("Scripted action item"),
            json!("suggested"),
            json!("llm")
        ]
    );
    assert_eq!(
        items[1][1..3],
        [json!("decision"), json!("Scripted decision")]
    );
    // Evidence spans preserve the exact time range and channel of the cited live segment.
    let spans = rows(
        &r.core,
        &format!(
            "SELECT channel, t0_ms, t1_ms FROM item_spans WHERE item_id = '{}' ORDER BY t0_ms",
            items[1][0].as_str().unwrap()
        ),
    );
    assert_eq!(spans, vec![vec![json!("sys"), json!(0), json!(5_000)]]);
    // A rerun replaces the still-suggested items: the same two, new ids.
    let regen = trigger(&r.core, JobKind::Regeneration, CALL);
    assert_eq!(
        settle(&r.core, &regen).await.status,
        JobRunStatus::Succeeded
    );
    let again = rows(&r.core, "SELECT id, kind FROM items ORDER BY kind");
    assert_eq!(again.len(), 2);
    assert_ne!(again[0][0], items[0][0]);
    // The user accepts the action item and rejects the decision.
    for (row, decision) in [
        (&again[0], ReviewDecision::Accept),
        (&again[1], ReviewDecision::Reject),
    ] {
        r.core
            .item_review(
                &main_window(),
                ItemReviewArgs {
                    item_id: ItemId::new(row[0].as_str().unwrap()),
                    rev: Rev(1),
                    decision,
                },
            )
            .await
            .unwrap();
    }
    // Regenerating again suggests neither: the accepted one stays, the rejected one stays out.
    let regen = trigger(&r.core, JobKind::Regeneration, CALL);
    settle(&r.core, &regen).await;
    let last = rows(&r.core, "SELECT id, review_state FROM items ORDER BY kind");
    assert_eq!(
        last,
        vec![
            vec![again[0][0].clone(), json!("accepted")],
            vec![again[1][0].clone(), json!("rejected")]
        ]
    );
    // Replaced suggestions went out as removed.
    let removed = r
        .events
        .entity()
        .into_iter()
        .filter(|e| e["type"] == "removed" && e["kind"] == "item")
        .count();
    assert_eq!(removed, 2);
}

#[tokio::test(start_paused = true)]
async fn regeneration_merges_new_text_into_the_users_edit_and_keeps_the_candidate() {
    let first = output("A.\nB.\nC.\nD.", "Old extras.");
    let second = output("A.\nB.\nC.\nD2.", "New extras.");
    let script = [vec![first; 7], vec![second; 2]].concat().join("\n");
    let r = open(&script, true).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    settle(&r.core, &run).await;
    let o = outputs(&r.core, CALL).await;
    let summary = o.sections[0].summary_id.clone().unwrap();
    // The user edits the first line of the summary.
    r.core
        .output_edit(
            &main_window(),
            OutputEditArgs {
                call_id: CallId::new(CALL),
                summary_id: summary.clone(),
                rev: Rev(1),
                body_md: "A!\nB.\nC.\nD.".into(),
            },
        )
        .await
        .unwrap();
    let accepted = r
        .core
        .outputs_regenerate(
            &main_window(),
            RegenerateArgs {
                run_now_on_battery: None,
                call_id: CallId::new(CALL),
                sections: vec![SectionKind::Summary, SectionKind::CallTypeExtras],
                runtime: None,
                model: None,
                skill: None,
                local: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        settle(&r.core, &accepted.job_run_id).await.status,
        JobRunStatus::Succeeded
    );
    let o = outputs(&r.core, CALL).await;
    // Edited: the user's line stays and the generator's change elsewhere lands.
    let s = &o.sections[0];
    assert_eq!(s.body_md.as_deref(), Some("A!\nB.\nC.\nD2."));
    assert!(s.user_edited && s.regenerated_with_edits);
    let versions = r
        .core
        .output_versions(
            &main_window(),
            SummaryIdArgs {
                summary_id: summary.clone(),
            },
        )
        .await
        .unwrap()
        .versions;
    let kinds: Vec<VersionKind> = versions.iter().map(|v| v.kind).collect();
    assert_eq!(
        kinds,
        [
            VersionKind::Generated,
            VersionKind::UserEdit,
            VersionKind::Generated,
            VersionKind::UserEdit
        ]
    );
    // The candidate stays readable for the diff.
    let candidate = r
        .core
        .output_version_get(
            &main_window(),
            VersionGetArgs {
                summary_id: summary,
                version_id: versions[2].id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(candidate.body_md, "A.\nB.\nC.\nD2.");
    // Unedited: replaced by the new text. Untouched sections keep their one version.
    let extras = o
        .sections
        .iter()
        .find(|s| s.kind == SectionKind::CallTypeExtras)
        .unwrap();
    assert_eq!(extras.body_md.as_deref(), Some("New extras."));
    assert!(!extras.regenerated_with_edits);
    assert_eq!(o.sections[1].version_count, 1);
    // The merged section went out whole.
    let sections: Vec<Value> = r
        .events
        .entity()
        .into_iter()
        .filter(|e| e["type"] == "section" && e["section"]["kind"] == "summary")
        .collect();
    assert_eq!(
        sections.last().unwrap()["section"]["body_md"],
        "A!\nB.\nC.\nD2."
    );
}

/// Issue 1355: a second writer inserts a section between a PostCall's read of it and its commit;
/// the unique index refuses the insert, which must read the row again and merge, not fail the run.
#[tokio::test(start_paused = true)]
async fn a_section_inserted_by_another_writer_first_is_merged_not_failed() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    let first = settle(&r.core, &trigger(&r.core, JobKind::PostCall, CALL)).await;
    assert_eq!(first.status, JobRunStatus::Succeeded);
    noter_core::testing::stale_section_read_once(&r.core);

    let again = settle(&r.core, &trigger(&r.core, JobKind::Regeneration, CALL)).await;

    assert_eq!(again.status, JobRunStatus::Succeeded, "{again:?}");
    let summaries = rows(
        &r.core,
        &format!("SELECT count(*) FROM summaries WHERE call_id = '{CALL}' AND kind = 'summary'"),
    );
    assert_eq!(summaries, vec![vec![json!(1)]]);
    // One lineage: every summary has a single first version, and no agent has two reviews.
    let twin_firsts = rows(
        &r.core,
        "SELECT summary_id FROM summary_versions WHERE n = 1 GROUP BY summary_id HAVING count(*) > 1",
    );
    assert!(twin_firsts.is_empty(), "{twin_firsts:?}");
    let twin_reviews = rows(
        &r.core,
        "SELECT agent_id FROM summaries WHERE kind = 'role_reviews' GROUP BY call_id, agent_id HAVING count(*) > 1",
    );
    assert!(twin_reviews.is_empty(), "{twin_reviews:?}");
}

/// Issue 1355: a PostCall and a Regeneration of one call never run together (one writer per call,
/// and no doubled model cost): the second starts when the first has ended.
#[tokio::test(start_paused = true)]
async fn a_regeneration_waits_while_the_post_call_of_the_same_call_runs() {
    let script = [
        vec![r#"{"on": "post-call", "after_ms": 10000}"#],
        vec![r#"{"on": "post-call"}"#; 20],
    ]
    .concat()
    .join("\n");
    let r = open(&script, true).await;
    seed_call(&r.core, CALL, 3);
    let post_call = trigger(&r.core, JobKind::PostCall, CALL);
    let regen = trigger(&r.core, JobKind::Regeneration, CALL);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let status = |run: &JobRunId| {
        let runs = r.core.scheduler().runs().unwrap();
        runs.into_iter().find(|x| &x.id == run).unwrap().status
    };
    assert_eq!(status(&post_call), JobRunStatus::Running);
    assert_eq!(status(&regen), JobRunStatus::Queued, "one writer per call");

    let regen = settle(&r.core, &regen).await;

    assert_eq!(status(&post_call), JobRunStatus::Succeeded);
    assert_eq!(regen.status, JobRunStatus::Succeeded, "{regen:?}");
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_regeneration_installs_nothing() {
    let slow = r#"{"on": "post-call", "after_ms": 30000}"#;
    let script = [vec![r#"{"on": "post-call"}"#; 7], vec![slow; 7]]
        .concat()
        .join("\n");
    let r = open(&script, true).await;
    seed_call(&r.core, CALL, 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    settle(&r.core, &run).await;
    let regen = trigger(&r.core, JobKind::Regeneration, CALL);
    tokio::time::sleep(Duration::from_secs(5)).await;
    r.core.scheduler().cancel(&regen).unwrap();
    assert_eq!(
        settle(&r.core, &regen).await.status,
        JobRunStatus::Cancelled
    );
    tokio::time::sleep(Duration::from_secs(60)).await;
    let o = outputs(&r.core, CALL).await;
    assert!(o.sections.iter().all(|s| s.version_count <= 1), "{o:?}");
}

#[tokio::test(start_paused = true)]
async fn the_summary_ready_notification_waits_for_the_live_call_and_names_the_call() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    // Another call is being recorded while this one's outputs are written (D2).
    let mut live = r
        .core
        .app_snapshot(&main_window(), NoArgs {})
        .await
        .unwrap()
        .capture;
    live.phase = CapturePhase::Recording;
    live.call_id = Some(CallId::new("call_live"));
    live.started_at = Some(TimestampMs(NOW - 60_000));
    noter_core::testing::seed_capture(&r.core, live.clone())
        .await
        .unwrap();
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    assert!(
        r.posted.0.lock().unwrap().is_empty(),
        "held during the live call"
    );
    live.phase = CapturePhase::Idle;
    live.call_id = None;
    noter_core::testing::seed_capture(&r.core, live)
        .await
        .unwrap();
    assert_eq!(
        *r.posted.0.lock().unwrap(),
        [Notification {
            call_id: CallId::new(CALL),
            kind: NotificationKind::SummaryReady
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn the_failed_notice_waits_for_the_live_call_like_the_ready_one() {
    let fail = r#"{"on": "post-call", "fail": "rate_limited"}"#;
    let r = open(&[fail; 14].join("\n"), true).await;
    seed_call(&r.core, CALL, 3);
    let mut live = r
        .core
        .app_snapshot(&main_window(), NoArgs {})
        .await
        .unwrap()
        .capture;
    live.phase = CapturePhase::Recording;
    live.call_id = Some(CallId::new("call_live"));
    live.started_at = Some(TimestampMs(NOW - 60_000));
    noter_core::testing::seed_capture(&r.core, live.clone())
        .await
        .unwrap();
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Failed);
    assert!(
        r.posted.0.lock().unwrap().is_empty(),
        "held during the live call"
    );
    live.phase = CapturePhase::Idle;
    live.call_id = None;
    noter_core::testing::seed_capture(&r.core, live)
        .await
        .unwrap();
    assert_eq!(
        *r.posted.0.lock().unwrap(),
        [Notification {
            call_id: CallId::new(CALL),
            kind: NotificationKind::SummaryFailed
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn open_last_summary_opens_the_summary_of_the_latest_call_with_ready_outputs() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    let navigate = || {
        let events = r.events.snapshot().len();
        let core = r.core.clone();
        async move {
            core.window_navigate(
                &main_window(),
                NavigateArgs {
                    target: Some(NavTarget::LastSummary),
                },
            )
            .await
            .unwrap();
            events
        }
    };
    let navs = |from: usize| -> Vec<Value> {
        r.events.snapshot()[from..]
            .iter()
            .filter(|(e, _)| *e == "nav:request")
            .map(|(_, p)| p.clone())
            .collect()
    };
    // No call has a summary yet: the menu item is absent and nothing navigates.
    let before = navigate().await;
    assert!(navs(before).is_empty());
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    let before = navigate().await;
    assert_eq!(
        navs(before),
        [json!({ "type": "call_page", "call_id": CALL, "tab": "summary", "span": null })]
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_sections_all_failed_gets_the_failed_notice_unless_its_page_is_open() {
    let fail = r#"{"on": "post-call", "fail": "rate_limited"}"#;
    let r = open(&[fail; 14].join("\n"), true).await;
    seed_call(&r.core, CALL, 3);
    seed_call(&r.core, "call_shown", 3);
    let run = trigger(&r.core, JobKind::PostCall, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Failed);
    // The main window shows the other call: its page shows the outcome, no notification.
    r.core.report_view(Some(CallId::new("call_shown")));
    let shown = trigger(&r.core, JobKind::PostCall, "call_shown");
    settle(&r.core, &shown).await;
    assert_eq!(
        *r.posted.0.lock().unwrap(),
        [Notification {
            call_id: CallId::new(CALL),
            kind: NotificationKind::SummaryFailed
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_archive_keeps_the_live_transcript_and_sends_the_users_names() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 3);
    r.core
        .transcript_fix_term(
            &main_window(),
            FixTermArgs {
                call_id: CallId::new(CALL),
                release_token: None,
                segment_id: SegmentId::new(format!("{CALL}_seg_0")),
                range: TextRange { start: 3, end: 8 },
                replacement: "concur".into(),
                add_to_glossary: true,
            },
        )
        .await
        .unwrap();
    let run = trigger(&r.core, JobKind::ArchivePass, CALL);
    settle(&r.core, &run).await;
    // The scripted engine's archive heard nothing: the live copy stays and the call says so.
    let call = rows(
        &r.core,
        &format!("SELECT archive_status FROM calls WHERE id = '{CALL}'"),
    );
    assert_eq!(call, vec![vec![json!("failed")]]);
    assert_eq!(
        rows(
            &r.core,
            "SELECT count(*) FROM segments WHERE pass = 'archive'"
        ),
        vec![vec![json!(0)]]
    );
    let constraints: Value = serde_json::from_slice(
        &std::fs::read(r.dir.path().join(format!("audio/{CALL}/constraints.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(constraints["speaker_names"], json!({"spk_1": "Anna Lee"}));
    assert_eq!(constraints["languages"], json!(["en"]));
    assert!(constraints["glossary"]
        .as_array()
        .unwrap()
        .iter()
        .any(|term| term["term"] == "concur"));
    assert_eq!(constraints["must_link"], json!([]));
    // No audio: failed without asking the engine.
    seed_call(&r.core, "call_mute", 1);
    r.core
        .store()
        .write(
            noter_db::Mutation {
                entity_type: "call",
                table: "calls",
                id: "call_mute".into(),
                base_rev: None,
                bump_rev: true,
                values: vec![("audio_deleted", json!(1))],
            },
            noter_db::ChangeMeta {
                actor: Actor::You,
                summary: "test".into(),
                reason: "test".into(),
                evidence_ids: vec![],
                batch_id: None,
                undoable: false,
                surface: None,
            },
        )
        .unwrap();
    let run = trigger(&r.core, JobKind::ArchivePass, "call_mute");
    settle(&r.core, &run).await;
    assert!(!r
        .dir
        .path()
        .join("audio/call_mute/constraints.json")
        .exists());
    assert_eq!(
        rows(
            &r.core,
            "SELECT archive_status FROM calls WHERE id = 'call_mute'"
        ),
        vec![vec![json!("failed")]]
    );
}

#[tokio::test(start_paused = true)]
async fn the_builtin_archive_installs_live_segments_through_the_core() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 2);
    let audio = r.dir.path().join(format!("audio/{CALL}"));
    std::fs::create_dir_all(&audio).unwrap();
    std::fs::write(audio.join("mic.wav"), b"audio").unwrap();
    let transcript = (0..2)
        .map(|n| {
            serde_json::to_string(&json!({
                "id": format!("{CALL}_seg_{n}"),
                "call_id": CALL,
                "channel": "sys",
                "speaker": {
                    "speaker_id": format!("{CALL}_spk"),
                    "label": { "type": "unnamed", "n": 1 }
                },
                "crosstalk_with": [],
                "t0_ms": n * 10_000,
                "t1_ms": n * 10_000 + 5_000,
                "text": format!("We agree on step {n}."),
                "lang": "en",
                "lang_p": 0.9,
                "confidence": 0.8,
                "state": "confirmed",
                "pass": "live",
                "corrections": []
            }))
            .unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(audio.join("transcript.jsonl"), transcript).unwrap();

    let run = trigger(&r.core, JobKind::ArchivePass, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    assert!(
        r.engine.commands().iter().any(|command| matches!(
            command,
            noter_protocol::engine::EngineCommand::OfflinePass {
                backend: noter_protocol::engine::AsrBackend::WhisperTurbo,
                ..
            }
        )),
        "without the optional large model the real archive job requests turbo"
    );
    assert_eq!(
        rows(
            &r.core,
            &format!(
                "SELECT text FROM segments WHERE call_id = '{CALL}' AND pass = 'archive' ORDER BY t0_ms"
            )
        ),
        vec![
            vec![json!("We agree on step 0.")],
            vec![json!("We agree on step 1.")]
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_page_name_speakers_rerun_preserves_archive_edits() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 2);
    let dir = r.dir.path().join(format!("audio/{CALL}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mic.wav"), b"audio").unwrap();
    let input = ["We agree on step 0.", "We agree on step 1."]
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            json!({
                "id": format!("input_{i}"), "call_id": CALL, "channel": "sys",
                "speaker": { "speaker_id": "input_spk", "label": { "type": "unnamed", "n": 1 } },
                "crosstalk_with": [], "t0_ms": i * 10_000, "t1_ms": i * 10_000 + 5_000,
                "text": text, "lang": "en", "lang_p": 0.9, "confidence": 0.8,
                "state": "confirmed", "pass": "live", "corrections": []
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(dir.join("transcript.jsonl"), &input).unwrap();
    let first = trigger(&r.core, JobKind::ArchivePass, CALL);
    assert_eq!(
        settle(&r.core, &first).await.status,
        JobRunStatus::Succeeded
    );
    let segment = rows(
        &r.core,
        "SELECT id, speaker_id FROM segments WHERE pass = 'archive' ORDER BY t0_ms",
    );
    let segment_id = SegmentId::new(segment[0][0].as_str().unwrap());
    let speaker_id = SpeakerId::new(segment[0][1].as_str().unwrap());
    r.core
        .transcript_rename_speaker(
            &main_window(),
            RenameSpeakerArgs {
                call_id: CallId::new(CALL),
                speaker_id: speaker_id.clone(),
                scope: RenameScope::WholeCall,
                person: PersonRef::New {
                    display_name: "Grace Hopper".into(),
                    email: None,
                },
            },
        )
        .await
        .unwrap();
    r.core
        .transcript_fix_term(
            &main_window(),
            FixTermArgs {
                call_id: CallId::new(CALL),
                release_token: None,
                segment_id: segment_id.clone(),
                range: TextRange { start: 3, end: 8 },
                replacement: "concur".into(),
                add_to_glossary: false,
            },
        )
        .await
        .unwrap();
    for run in r
        .core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|run| run.kind == JobKind::Regeneration)
    {
        settle(&r.core, &run.id).await;
    }
    let before = r.core.scheduler().runs().unwrap().len();
    let request = || ArchiveRerunArgs {
        call_id: CallId::new(CALL),
        expected_rev: Rev(rows(&r.core, "SELECT rev FROM calls")[0][0]
            .as_u64()
            .unwrap() as u32),
    };
    std::fs::write(
        dir.join("transcript.jsonl"),
        input.replace("step 1", "milestone 1"),
    )
    .unwrap();
    let run = r
        .core
        .archive_rerun(&main_window(), request())
        .await
        .unwrap();
    assert_eq!(
        settle(&r.core, &run.job_run_id).await.status,
        JobRunStatus::Succeeded
    );
    assert_eq!(r.core.scheduler().runs().unwrap().len(), before + 1);
    assert_eq!(
        rows(
            &r.core,
            "SELECT id, speaker_id, text FROM segments WHERE pass = 'archive' ORDER BY t0_ms"
        ),
        vec![
            vec![
                json!(segment_id),
                json!(speaker_id),
                json!("We concur on step 0.")
            ],
            vec![
                segment[1][0].clone(),
                json!(speaker_id),
                json!("We agree on milestone 1.")
            ],
        ]
    );
    assert_eq!(
        rows(
            &r.core,
            "SELECT name, named_by FROM speakers WHERE pass = 'archive'"
        ),
        vec![vec![json!("Grace Hopper"), json!("you")]]
    );
    assert_eq!(
        rows(
            &r.core,
            "SELECT count(*) FROM segments_fts WHERE segments_fts MATCH 'milestone'"
        ),
        vec![vec![json!(1)]]
    );

    let archive = rows(&r.core, "SELECT id, speaker_id, text, corrections FROM segments WHERE pass = 'archive' ORDER BY t0_ms");
    std::fs::write(
        dir.join("transcript.jsonl"),
        input.replace("agree on step 0", "said hello"),
    )
    .unwrap();
    let run = r
        .core
        .archive_rerun(&main_window(), request())
        .await
        .unwrap();
    let failed = settle(&r.core, &run.job_run_id).await;
    assert_eq!(failed.error, Some(ErrorCode::Conflict));
    assert_eq!(rows(&r.core, "SELECT id, speaker_id, text, corrections FROM segments WHERE pass = 'archive' ORDER BY t0_ms"), archive);
    assert_eq!(
        rows(&r.core, "SELECT archive_status FROM calls"),
        vec![vec![json!("done")]]
    );

    let index = rows(
        &r.core,
        "SELECT id, text, embedding FROM chunks ORDER BY id",
    );
    let current_rev = request().expected_rev;
    let meta = noter_db::ChangeMeta {
        actor: Actor::You,
        summary: "Install a test trigger".into(),
        reason: "test".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    };
    r.core
        .store()
        .write_with(meta, |tx| {
            tx.execute_batch(
                "CREATE TRIGGER fail_rerun BEFORE INSERT ON segments
            WHEN new.pass = 'archive' BEGIN SELECT RAISE(ABORT, 'injected insert failure'); END;",
            )
            .map_err(|e| CoreError::new(ErrorCode::Internal, e.to_string()))?;
            Ok((
                (),
                vec![noter_db::Logged {
                    entity_type: "call",
                    entity_id: CALL.into(),
                    field: None,
                    before: None,
                    after: None,
                    delta: None,
                }],
            ))
        })
        .unwrap();
    std::fs::write(dir.join("transcript.jsonl"), &input).unwrap();
    let run = r
        .core
        .archive_rerun(&main_window(), request())
        .await
        .unwrap();
    let failed = settle(&r.core, &run.job_run_id).await;
    assert_eq!(failed.error, Some(ErrorCode::Internal));
    assert_eq!(request().expected_rev, current_rev);
    assert_eq!(
        rows(
            &r.core,
            "SELECT id, text, embedding FROM chunks ORDER BY id"
        ),
        index
    );
    assert_eq!(rows(&r.core, "SELECT id, speaker_id, text, corrections FROM segments WHERE pass = 'archive' ORDER BY t0_ms"), archive);
    assert_eq!(
        rows(
            &r.core,
            "SELECT count(*) FROM segments_fts WHERE segments_fts MATCH 'milestone'"
        ),
        vec![vec![json!(1)]]
    );
}

/// Stages a correction of one segment's text as noter-mcp's `propose_correction` does, and
/// accepts it through `proposal_decide`.
async fn accept_correction(core: &Core, segment: &str, before: &str, after: &str) {
    let meta = noter_db::ChangeMeta {
        actor: Actor::You,
        summary: "Proposed a correction to a segment text".into(),
        reason: "Anna said Monday".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: true,
        surface: None,
    };
    let (segment_id, before_text, after_text) =
        (segment.to_owned(), before.to_owned(), after.to_owned());
    let staged = core
        .store()
        .write_proposed(meta, "correction", move |_| {
            Ok((
                (),
                vec![noter_db::Logged {
                    entity_type: "segment",
                    entity_id: segment_id,
                    field: Some("text".into()),
                    before: Some(before_text),
                    after: Some(after_text),
                    delta: None,
                }],
            ))
        })
        .unwrap();
    let outcome = core
        .proposal_decide(
            &main_window(),
            ProposalDecideArgs {
                proposal_id: staged.change_ids[0].clone(),
                rev: Rev(1),
                decision: ProposalDecision::Accept,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, ChangeStatus::Applied);
}

// #1552: a line the user approved through an accepted correction is protected from reruns, like
// a line with term corrections; once the acceptance is undone, a rerun takes the engine's words.
#[tokio::test(start_paused = true)]
async fn a_rerun_keeps_an_accepted_correction_until_its_acceptance_is_undone() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 2);
    let dir = r.dir.path().join(format!("audio/{CALL}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mic.wav"), b"audio").unwrap();
    let input = ["We agree on step 0.", "We ship on Friday."]
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            json!({
                "id": format!("input_{i}"), "call_id": CALL, "channel": "sys",
                "speaker": { "speaker_id": "input_spk", "label": { "type": "unnamed", "n": 1 } },
                "crosstalk_with": [], "t0_ms": i * 10_000, "t1_ms": i * 10_000 + 5_000,
                "text": text, "lang": "en", "lang_p": 0.9, "confidence": 0.8,
                "state": "confirmed", "pass": "live", "corrections": []
            })
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(dir.join("transcript.jsonl"), &input).unwrap();
    let first = trigger(&r.core, JobKind::ArchivePass, CALL);
    assert_eq!(
        settle(&r.core, &first).await.status,
        JobRunStatus::Succeeded
    );
    let archive = "SELECT id, text FROM segments WHERE pass = 'archive' ORDER BY t0_ms";
    let segment = rows(&r.core, archive)[1][0].as_str().unwrap().to_owned();
    accept_correction(
        &r.core,
        &segment,
        "We ship on Friday.",
        "We ship on Monday.",
    )
    .await;
    for run in r
        .core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|run| run.kind == JobKind::Regeneration)
    {
        settle(&r.core, &run.id).await;
    }
    let request = || ArchiveRerunArgs {
        call_id: CallId::new(CALL),
        expected_rev: Rev(rows(&r.core, "SELECT rev FROM calls")[0][0]
            .as_u64()
            .unwrap() as u32),
    };
    // The first line holds a saved term range that no longer fits its text (55..60 of 19).
    let first_line = rows(&r.core, archive)[0][0].as_str().unwrap().to_owned();
    seed_write(
        &r.core,
        format!(
            r#"UPDATE segments SET corrections = '[{{"range":{{"start":55,"end":60}},"original":"x"}}]'
               WHERE id = '{first_line}'"#
        ),
    );
    // The engine hears the line differently this time.
    std::fs::write(
        dir.join("transcript.jsonl"),
        input.replace("We ship on Friday.", "We shipped it Friday."),
    )
    .unwrap();
    let run = r
        .core
        .archive_rerun(&main_window(), request())
        .await
        .unwrap();
    assert_eq!(
        settle(&r.core, &run.job_run_id).await.status,
        JobRunStatus::Succeeded
    );
    assert_eq!(
        rows(&r.core, archive)[1],
        vec![json!(segment), json!("We ship on Monday.")],
        "the accepted correction keeps its line and its words"
    );
    // The stale range was skipped with a log line, not a conflict: the line keeps its words.
    assert_eq!(
        rows(
            &r.core,
            &format!("SELECT text, corrections FROM segments WHERE id = '{first_line}'")
        ),
        vec![vec![json!("We agree on step 0."), json!("[]")]]
    );
    let log = std::fs::read_to_string(r.dir.path().join("logs/noter.log")).unwrap();
    assert!(
        log.lines()
            .any(|l| l.contains("\"stale_term_range\"") && l.contains("\"count\":1")),
        "{log}"
    );

    // Undo the acceptance: the line is no longer protected.
    let decision = rows(
        &r.core,
        "SELECT id FROM changes WHERE reason = 'proposal_decision' AND summary LIKE 'Accepted%'",
    )[0][0]
        .as_str()
        .unwrap()
        .to_owned();
    r.core
        .change_undo(
            &main_window(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: ChangeId::new(decision),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(rows(&r.core, archive)[1][1], json!("We ship on Friday."));
    for run in r
        .core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|run| run.kind == JobKind::Regeneration)
    {
        settle(&r.core, &run.id).await;
    }
    std::fs::write(
        dir.join("transcript.jsonl"),
        input.replace("We ship on Friday.", "We shipped it Friday."),
    )
    .unwrap();
    let run = r
        .core
        .archive_rerun(&main_window(), request())
        .await
        .unwrap();
    let last = settle(&r.core, &run.job_run_id).await;
    assert_eq!(last.status, JobRunStatus::Succeeded);
    assert_eq!(rows(&r.core, archive)[1][1], json!("We shipped it Friday."));
}

#[tokio::test(start_paused = true)]
async fn an_archive_of_a_silent_call_is_done_and_queues_the_regeneration() {
    let r = open("", true).await;
    seed_call(&r.core, CALL, 0);
    let audio = r.dir.path().join(format!("audio/{CALL}"));
    std::fs::create_dir_all(&audio).unwrap();
    std::fs::write(audio.join("mic.wav"), b"silent audio").unwrap();
    let run = trigger(&r.core, JobKind::ArchivePass, CALL);
    assert_eq!(settle(&r.core, &run).await.status, JobRunStatus::Succeeded);
    assert_eq!(
        rows(
            &r.core,
            &format!("SELECT archive_status FROM calls WHERE id = '{CALL}'")
        ),
        vec![vec![json!("done")]]
    );
    let queued = r
        .core
        .scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|row| row.kind == JobKind::Regeneration)
        .count();
    assert_eq!(queued, 1);
    // Done is done: a second pass does nothing.
    let again = trigger(&r.core, JobKind::ArchivePass, CALL);
    assert_eq!(
        settle(&r.core, &again).await.status,
        JobRunStatus::Succeeded
    );
}

/// The scripted engine's offline pass reads its result from the call's `transcript.jsonl`: one
/// system-channel segment per `(voice, t0, t1, text)`.
fn engine_heard(dir: &std::path::Path, call: &str, voices: &[(&str, i64, i64)]) {
    let lines: Vec<String> = voices
        .iter()
        .enumerate()
        .map(|(i, (voice, t0, t1))| {
            json!({
                "id": format!("heard_{i}"), "call_id": call, "channel": "sys",
                "speaker": { "speaker_id": voice, "label": { "type": "unnamed", "n": 1 } },
                "crosstalk_with": [], "t0_ms": t0, "t1_ms": t1,
                "text": format!("We agree on step {i}."), "lang": "en", "lang_p": 0.9,
                "confidence": 0.8, "state": "confirmed", "pass": "live", "corrections": []
            })
            .to_string()
        })
        .collect();
    std::fs::write(dir.join("transcript.jsonl"), lines.join("\n")).unwrap();
}

/// A core on an existing data folder, as the app opens it on the next launch.
fn relaunch(dir: &std::path::Path) -> Arc<Core> {
    let deps = CoreDeps {
        engine: Arc::new(ScriptedEngine::new().with_container(dir)),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    let core = Arc::new(Core::open(dir, deps).unwrap());
    core.start_first_run();
    core
}

async fn quit(core: Arc<Core>) {
    core.shutdown().await;
    let gone = Arc::downgrade(&core);
    drop(core);
    for _ in 0..200 {
        if gone.upgrade().is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the core was never released");
}

fn archive_passes(core: &Core, call: &str) -> Vec<JobRunRow> {
    core.scheduler()
        .runs()
        .unwrap()
        .into_iter()
        .filter(|run| {
            run.kind == JobKind::ArchivePass
                && run.call_id.as_ref().map(|c| c.as_str()) == Some(call)
        })
        .collect()
}

fn speaker_at(core: &Core, call: &str, t0: i64) -> Value {
    rows(
        core,
        &format!(
            "SELECT speaker_id FROM segments WHERE call_id = '{call}' AND pass = 'archive' AND t0_ms = {t0}"
        ),
    )[0][0]
        .clone()
}

fn seed_write(core: &Core, sql: String) {
    let meta = noter_db::ChangeMeta {
        actor: Actor::You,
        summary: "Seed the state before the upgrade".into(),
        reason: "test".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    };
    core.store()
        .write_with(meta, move |tx| {
            tx.execute_batch(&sql)
                .map_err(|e| CoreError::new(ErrorCode::Internal, e.to_string()))?;
            Ok((
                (),
                vec![noter_db::Logged {
                    entity_type: "call",
                    entity_id: CALL.into(),
                    field: None,
                    before: None,
                    after: None,
                    delta: None,
                }],
            ))
        })
        .unwrap();
}

/// A call as the build before #1280 left it: its archive put three voices on one speaker,
/// and a fourth voice on another one, which a voice profile named Bob.
async fn processed_before_1280(core: &Core, root: &std::path::Path, call: &str) {
    seed_call(core, call, 4);
    let audio = root.join(format!("audio/{call}"));
    std::fs::create_dir_all(&audio).unwrap();
    std::fs::write(audio.join("mic.wav"), b"audio").unwrap();
    engine_heard(
        &audio,
        call,
        &[
            ("v1", 0, 6_000),
            ("v1", 10_000, 14_000),
            ("v1", 20_000, 25_000),
            ("v2", 30_000, 35_000),
        ],
    );
    let first = trigger(core, JobKind::ArchivePass, call);
    assert_eq!(settle(core, &first).await.status, JobRunStatus::Succeeded);
    let bob = speaker_at(core, call, 30_000);
    seed_write(
        core,
        format!(
            "UPDATE speakers SET name = 'Bob', named_by = 'voice_profile' WHERE id = '{}'",
            bob.as_str().unwrap()
        ),
    );
}

/// The engine now tells the three voices of the collapsed speaker apart.
fn engine_tells_the_voices_apart(root: &std::path::Path, call: &str) {
    engine_heard(
        &root.join(format!("audio/{call}")),
        call,
        &[
            ("a", 0, 6_000),
            ("b", 10_000, 14_000),
            ("c", 20_000, 25_000),
            ("d", 30_000, 35_000),
        ],
    );
}

fn archive_of(core: &Core, call: &str) -> Vec<Vec<Value>> {
    rows(
        core,
        &format!(
            "SELECT p.id, p.name, p.named_by, min(s.t0_ms) FROM speakers p
             JOIN segments s ON s.speaker_id = p.id AND s.pass = 'archive'
             WHERE p.call_id = '{call}' AND p.pass = 'archive' GROUP BY p.id ORDER BY min(s.t0_ms)"
        ),
    )
}

fn still_to_do(core: &Core) -> Vec<Vec<Value>> {
    rows(
        core,
        "SELECT value FROM settings WHERE key = 'archive_rediarize_v1'",
    )
}

/// #1282 (cpt-noter-seq-call-page-name-speakers): calls whose archive was installed before
/// #1280 kept their voices collapsed onto one speaker. The first launch of a build with the
/// one-time re-diarization runs their archive pass again, one call after the other: each voice
/// becomes its own speaker, the name the user gave stays with the voice that spoke most of the
/// collapsed speaker's time, a name the user never gave moves by overlap, a speaker the user
/// linked into one voice stays as it was, and the job never runs again.
#[tokio::test(start_paused = true)]
async fn calls_processed_before_1280_are_rediarized_once_keeping_the_users_names() {
    let r = open("", true).await;
    let root = r.dir.path().to_owned();
    // Call A: the user renamed the collapsed speaker for the whole call, which links its lines
    // into one voice.
    processed_before_1280(&r.core, &root, "call_a").await;
    let a_named = speaker_at(&r.core, "call_a", 0);
    r.core
        .transcript_rename_speaker(
            &main_window(),
            RenameSpeakerArgs {
                call_id: CallId::new("call_a"),
                speaker_id: SpeakerId::new(a_named.as_str().unwrap()),
                scope: RenameScope::WholeCall,
                person: PersonRef::New {
                    display_name: "Ada Lovelace".into(),
                    email: None,
                },
            },
        )
        .await
        .unwrap();
    // Call B: the user's name came without linking the lines.
    processed_before_1280(&r.core, &root, "call_b").await;
    let b_named = speaker_at(&r.core, "call_b", 0);
    let b_bob = speaker_at(&r.core, "call_b", 30_000);
    seed_write(
        &r.core,
        format!(
            "UPDATE speakers SET name = 'Grace Hopper', named_by = 'you' WHERE id = '{}';
             DELETE FROM settings WHERE key = 'archive_rediarize_v1';",
            b_named.as_str().unwrap()
        ),
    );
    // Call C: its audio is gone, so no pass can run again.
    processed_before_1280(&r.core, &root, "call_c").await;
    std::fs::remove_file(root.join("audio/call_c/mic.wav")).unwrap();
    let c_before = archive_of(&r.core, "call_c");
    let a_before = archive_of(&r.core, "call_a");
    let passes = |core: &Core| {
        (
            archive_passes(core, "call_a").len(),
            archive_passes(core, "call_b").len(),
            archive_passes(core, "call_c").len(),
        )
    };
    let before = passes(&r.core);
    quit(r.core).await;
    engine_tells_the_voices_apart(&root, "call_a");
    engine_tells_the_voices_apart(&root, "call_b");

    let core = relaunch(&root);
    assert_eq!(
        still_to_do(&core),
        vec![vec![json!("[\"call_a\",\"call_b\",\"call_c\"]")]],
        "the first launch lists the calls with an installed archive"
    );
    let a = archive_passes(&core, "call_a");
    assert_eq!(a.len(), before.0 + 1);
    let failed = settle(&core, &a.last().unwrap().id).await;
    assert_eq!(
        (failed.status, failed.error),
        (JobRunStatus::Failed, Some(ErrorCode::Conflict))
    );
    // The next call is queued when the pass of the previous one ends.
    let mut b = archive_passes(&core, "call_b");
    for _ in 0..50 {
        if b.len() > before.1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        b = archive_passes(&core, "call_b");
    }
    assert_eq!(b.len(), before.1 + 1);
    let done = settle(&core, &b.last().unwrap().id).await;
    assert_eq!((done.status, done.error), (JobRunStatus::Succeeded, None));

    assert_eq!(
        archive_of(&core, "call_a"),
        a_before,
        "the voice the user linked stays one speaker, with its name"
    );
    let b_after = archive_of(&core, "call_b");
    let named: Vec<_> = b_after.iter().map(|r| r[1..].to_vec()).collect();
    assert_eq!(
        named,
        vec![
            vec![json!("Grace Hopper"), json!("you"), json!(0)],
            vec![Value::Null, Value::Null, json!(10_000)],
            vec![Value::Null, Value::Null, json!(20_000)],
            vec![json!("Bob"), json!("voice_profile"), json!(30_000)],
        ],
        "each voice is its own speaker; the user's name stays, the other one carries by overlap"
    );
    assert_eq!(b_after[0][0], b_named, "the named speaker keeps its id");
    assert_eq!(b_after[3][0], b_bob);
    for _ in 0..50 {
        if still_to_do(&core) == vec![vec![json!("[]")]] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(still_to_do(&core), vec![vec![json!("[]")]]);
    assert_eq!(
        passes(&core).2,
        before.2,
        "a call without its audio leaves the list without a pass"
    );
    assert_eq!(archive_of(&core, "call_c"), c_before);
    assert_eq!(
        rows(
            &core,
            "SELECT value FROM settings WHERE key = 'archive_rediarize_v1_skipped'"
        ),
        vec![vec![json!(json!([
            {"call_id": "call_a", "reason": "conflict"},
            {"call_id": "call_c", "reason": "audio_deleted"},
        ])
        .to_string())]],
        "the calls left as they were are recorded with the reason"
    );

    // It ran once: the next launch queues nothing.
    let after = passes(&core);
    quit(core).await;
    let core = relaunch(&root);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(passes(&core), after);
}
