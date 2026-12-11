//! FEATURE cpt-noter-feature-core-evidence-proposals (inst-collect-speech, part 1): what the owner
//! said about an item in later calls on the same topic, and a call span kept as evidence.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/row.rs"]
mod common_row;
#[path = "common/test_support.rs"]
mod test_support;
use std::sync::Arc;

use common_events::Events;
use common_row::row;
use noter_core::{Core, CoreDeps};
use noter_db::Insert;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

const NOW: i64 = 1_792_137_600_000;
const HOUR: i64 = 3_600_000;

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

fn item(id: &str, call: &str, topic: &str, owner: &str) -> Insert {
    row(
        "items",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("call_id", json!(call)),
            ("kind", json!("action_item")),
            ("text", json!(format!("Item {id}"))),
            ("lang", json!("en")),
            ("status", json!("open")),
            ("review_state", json!("accepted")),
            ("created_by", json!("llm")),
            ("topic_id", json!(topic)),
            ("owner_person_id", json!(owner)),
        ],
    )
}

fn open(dir: &std::path::Path) -> Core {
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    Core::open(dir, deps).unwrap()
}

#[test]
fn the_owner_s_words_in_later_calls_on_the_same_topic_are_what_the_finder_returns() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    core.store()
        .insert_batch(vec![
            // The item's call, an earlier call on the topic, a later one, a later one on another topic.
            call("cal_item", NOW - 10 * HOUR),
            call("cal_before", NOW - 20 * HOUR),
            call("cal_later", NOW - 5 * HOUR),
            call("cal_other", NOW - 4 * HOUR),
            speaker("spk_item", "cal_item", "per_a"),
            speaker("spk_before", "cal_before", "per_a"),
            speaker("spk_a", "cal_later", "per_a"),
            speaker("spk_b", "cal_later", "per_b"),
            speaker("spk_other", "cal_other", "per_a"),
            item("itm_1", "cal_item", "top_1", "per_a"),
            item("itm_before", "cal_before", "top_1", "per_a"),
            item("itm_later", "cal_later", "top_1", "per_b"),
            item("itm_other", "cal_other", "top_2", "per_a"),
            segment(
                "seg_1",
                "cal_later",
                "spk_a",
                20_000,
                "I shipped the export yesterday.",
            ),
            segment("seg_0", "cal_later", "spk_a", 10_000, "About the export."),
            segment("seg_x", "cal_later", "spk_b", 30_000, "Not the owner."),
            segment(
                "seg_b4",
                "cal_before",
                "spk_before",
                1_000,
                "Earlier than the item.",
            ),
            segment("seg_o", "cal_other", "spk_other", 1_000, "Another topic."),
        ])
        .unwrap();
    let said = core.later_owner_speech("itm_1").unwrap();
    // Only the owner, only later calls, only the same topic; by call time then line time.
    let seen: Vec<_> = said
        .iter()
        .map(|u| (u.call_id.as_str(), u.t0_ms.0, u.t1_ms.0, u.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("cal_later", 10_000, 14_000, "About the export."),
            (
                "cal_later",
                20_000,
                24_000,
                "I shipped the export yesterday."
            ),
        ]
    );
    // An item with no topic or no owner has nobody to listen to.
    core.store()
        .insert_batch(vec![row(
            "items",
            &[
                ("id", json!("itm_none")),
                ("rev", json!(1)),
                ("call_id", json!("cal_item")),
                ("kind", json!("action_item")),
                ("text", json!("No topic")),
                ("lang", json!("en")),
                ("status", json!("open")),
                ("review_state", json!("accepted")),
                ("created_by", json!("llm")),
            ],
        )])
        .unwrap();
    assert!(core.later_owner_speech("itm_none").unwrap().is_empty());
}

#[tokio::test]
async fn a_call_span_kept_as_evidence_reads_back_as_the_cited_span() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    core.store()
        .insert_batch(vec![
            call("cal_item", NOW - 10 * HOUR),
            item("itm_1", "cal_item", "top_1", "per_a"),
            row(
                "evidence",
                &[
                    ("id", json!("evd_speech")),
                    ("item_id", json!("itm_1")),
                    ("source", json!("call")),
                    ("ref", json!("cal_later@20000-24000")),
                    ("summary", json!("“I shipped the export yesterday.”")),
                    ("confidence", json!("low")),
                    ("dated_at", json!(NOW - 5 * HOUR)),
                    ("collected_at", json!(NOW)),
                    ("closed_item", json!(0)),
                ],
            ),
        ])
        .unwrap();
    core.store()
        .insert_batch(vec![row(
            "changes",
            &[
                ("id", json!("chg_p")),
                ("ts", json!(NOW - 1_000)),
                ("actor", json!("job:job_evidence_collection")),
                ("entity_type", json!("item")),
                ("entity_id", json!("itm_1")),
                (
                    "delta",
                    json!(r#"{"status":["open","closed_by_evidence"],"closed_by_evidence_id":[null,"evd_speech"]}"#),
                ),
                ("summary", json!("Close")),
                ("reason", json!("The owner said it")),
                ("evidence_ids", json!(r#"["evd_speech"]"#)),
                ("status", json!("proposed")),
                ("proposal_kind", json!("close_item")),
            ],
        )])
        .unwrap();
    let ctx = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    };
    let rows = core
        .proposals_list(
            &ctx,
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
        .rows;
    let evidence = &rows[0].evidence[0];
    assert_eq!(evidence.source, EvidenceSource::Call);
    let span = evidence.span.as_ref().expect("the cited span");
    assert_eq!(span.call_id, CallId::new("cal_later"));
    assert_eq!(
        (span.t0_ms, span.t1_ms),
        (OffsetMs(20_000), OffsetMs(24_000))
    );
    assert!(evidence.url.is_none());
}
