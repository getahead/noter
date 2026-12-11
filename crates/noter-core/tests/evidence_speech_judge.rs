//! FEATURE cpt-noter-feature-core-evidence-proposals (inst-collect-speech, part 2): what the owner
//! said in later calls on the topic is judged by the local model; a match is only ever a proposal
//! that cites the span it was said in.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/row.rs"]
mod common_row;
#[path = "common/test_support.rs"]
mod test_support;
use std::sync::Arc;
use std::time::Duration;

use common_events::Events;
use common_row::row;
use noter_core::{
    Adapters, Core, CoreDeps, EvidenceTool, EvidenceTools, Fact, Scripted, ToolError, ToolFuture,
};
use noter_db::Insert;
use noter_jobs::{Request, Trigger};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

const NOW: i64 = 1_792_137_600_000;
const HOUR: i64 = 3_600_000;

/// Every tool installed and signed in, nothing found: only the owner's words can speak.
struct Quiet;

impl EvidenceTools for Quiet {
    fn version(&self, _: EvidenceTool) -> ToolFuture<'_, Option<String>> {
        Box::pin(async { Some("1.0.0".to_string()) })
    }
    fn lookup(&self, _: EvidenceTool, _: &str) -> ToolFuture<'_, Result<Vec<Fact>, ToolError>> {
        Box::pin(async { Ok(vec![]) })
    }
}

fn yes(segment: &str) -> String {
    json!({ "on": "reconcile", "output": {
        "judgement": "yes", "confidence": 0.9, "reason": "The owner says it shipped",
        "evidence_segment_ids": [segment]
    }})
    .to_string()
}

fn call(id: &str, started: i64) -> Insert {
    row(
        "calls",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("started_at", json!(started)),
            ("ended_at", json!(started + HOUR / 2)),
            ("title", json!(format!("Call {id}"))),
            ("call_type", json!("planning")),
            ("status", json!("ready")),
            ("mode_used", json!("cloud_redacted")),
        ],
    )
}

fn speaker(id: &str, call: &str, person: &str) -> Insert {
    row(
        "speakers",
        &[
            ("id", json!(id)),
            ("call_id", json!(call)),
            ("label", json!(id)),
            ("n", json!(id.len())),
            ("name", json!(person)),
            ("channel", json!("sys")),
            ("pass", json!("archive")),
            ("person_id", json!(person)),
        ],
    )
}

fn segment(id: &str, call: &str, speaker: &str, t0: i64, text: &str) -> Insert {
    row(
        "segments",
        &[
            ("id", json!(id)),
            ("call_id", json!(call)),
            ("speaker_id", json!(speaker)),
            ("channel", json!("sys")),
            ("t0_ms", json!(t0)),
            ("t1_ms", json!(t0 + 4_000)),
            ("text", json!(text)),
            ("text_norm", json!(text.to_lowercase())),
            ("lang", json!("en")),
            ("pass", json!("archive")),
        ],
    )
}

fn item(id: &str, call: &str, owner: &str) -> Insert {
    row(
        "items",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("call_id", json!(call)),
            ("kind", json!("action_item")),
            ("text", json!("Ship the export")),
            ("lang", json!("en")),
            ("status", json!("open")),
            ("review_state", json!("accepted")),
            ("created_by", json!("llm")),
            ("topic_id", json!("top_1")),
            ("owner_person_id", json!(owner)),
        ],
    )
}

/// An item with no linked issue, and a later call on its topic where its owner spoke.
fn world(script: &str, later_words: bool) -> (Arc<Core>, Scripted, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let llm = Scripted::parse(script).unwrap();
    let deps = CoreDeps {
        llm: Adapters::scripted(&llm),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    core.set_evidence_tools(Arc::new(Quiet));
    let mut rows = vec![
        call("cal_item", NOW - 10 * HOUR),
        item("itm_1", "cal_item", "per_a"),
    ];
    if later_words {
        rows.extend([
            call("cal_later", NOW - 5 * HOUR),
            speaker("spk_a", "cal_later", "per_a"),
            item("itm_later", "cal_later", "per_b"),
            segment("seg_0", "cal_later", "spk_a", 10_000, "About the export."),
            segment(
                "seg_1",
                "cal_later",
                "spk_a",
                20_000,
                "I shipped the export yesterday.",
            ),
        ]);
    }
    core.store().insert_batch(rows).unwrap();
    (core, llm, dir)
}

async fn collect(core: &Arc<Core>) -> JobRunRow {
    let id = core
        .scheduler()
        .trigger(Request::new(JobKind::EvidenceCollection, Trigger::OnDemand))
        .unwrap()
        .expect("a run is queued");
    for _ in 0..500 {
        if let Some(run) = core
            .scheduler()
            .runs()
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
        {
            if matches!(
                run.status,
                JobRunStatus::Succeeded | JobRunStatus::Failed | JobRunStatus::Cancelled
            ) {
                return run;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the run did not end");
}

async fn proposals(core: &Core) -> Vec<ProposalRow> {
    core.proposals_list(
        &CommandCtx {
            caller: Caller::Window {
                label: WindowLabel::Main,
            },
        },
        ProposalsListArgs {
            kinds: vec![],
            page: PageRequest {
                cursor: None,
                limit: None,
            },
        },
    )
    .await
    .unwrap()
    .rows
}

fn status(core: &Core) -> String {
    core.store()
        .read(|c| {
            c.query_row("SELECT status FROM items WHERE id = 'itm_1'", [], |r| {
                r.get(0)
            })
        })
        .unwrap()
}

#[tokio::test]
async fn a_yes_from_the_local_model_proposes_closing_the_item_with_the_cited_span_and_never_closes_it(
) {
    let (core, llm, _dir) = world(&yes("seg_1"), true);
    let run = collect(&core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    let rows = proposals(&core).await;
    assert_eq!(rows.len(), 1);
    let p = &rows[0];
    assert_eq!(
        (p.kind, p.target.id.as_str()),
        (ProposalKind::CloseItem, "itm_1")
    );
    assert_eq!(p.confidence, ConfidenceLevel::Low);
    let evidence = &p.evidence[0];
    assert_eq!(evidence.source, EvidenceSource::Call);
    let span = evidence.span.as_ref().expect("the cited span");
    assert_eq!(span.call_id, CallId::new("cal_later"));
    assert_eq!(
        (span.t0_ms, span.t1_ms),
        (OffsetMs(20_000), OffsetMs(24_000))
    );
    assert!(evidence.summary.contains("I shipped the export yesterday"));
    // A speech match is a proposal: the item itself is untouched.
    assert_eq!(status(&core), "open");
    // One run, on the local model, of the reconcile skill.
    let received = llm.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].skill, "reconcile");
    assert_eq!(received[0].runtime, RuntimeChoice::Local);
    assert!(run.counts.iter().any(|c| c.label == "proposed" && c.n == 1));
}

#[tokio::test]
async fn a_no_or_an_unsure_judgement_proposes_nothing() {
    for judgement in ["no", "unsure"] {
        let script = json!({ "on": "reconcile", "output": {
            "judgement": judgement, "confidence": 0.4, "reason": "Not said", "evidence_segment_ids": ["seg_0"]
        }})
        .to_string();
        let (core, llm, _dir) = world(&script, true);
        let run = collect(&core).await;
        assert_eq!(
            run.status,
            JobRunStatus::Succeeded,
            "{judgement}: {:?}",
            run.error
        );
        assert!(proposals(&core).await.is_empty(), "{judgement}");
        assert_eq!(llm.received().len(), 1, "{judgement}");
    }
}

#[tokio::test]
async fn a_model_that_cannot_answer_skips_the_item_and_the_run_still_succeeds() {
    let script = json!({ "on": "reconcile", "fail": "runtime_unavailable" }).to_string();
    let (core, _llm, _dir) = world(&script, true);
    let run = collect(&core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    assert!(proposals(&core).await.is_empty());
    assert!(
        run.counts
            .iter()
            .any(|c| c.label == "speech_skipped" && c.n == 1),
        "{:?}",
        run.counts
    );
}

#[tokio::test]
async fn an_item_nobody_spoke_about_later_makes_no_model_run() {
    let (core, llm, _dir) = world(&yes("seg_1"), false);
    let run = collect(&core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    assert!(llm.received().is_empty());
    assert!(proposals(&core).await.is_empty());
}
