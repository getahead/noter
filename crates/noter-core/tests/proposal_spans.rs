//! FEATURE cpt-noter-feature-core-evidence-proposals (E-1): a proposal over transcript segments
//! carries its span deltas ("Apply term “ostor” to 14 older transcripts · 21 spans").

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

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

fn call(id: &str) -> [Insert; 2] {
    [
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
        ),
        row(
            "speakers",
            &[
                ("id", json!(format!("{id}_spk"))),
                ("call_id", json!(id)),
                ("label", json!("spk_1")),
                ("n", json!(1)),
                ("name", json!("Speaker")),
                ("channel", json!("sys")),
                ("pass", json!("archive")),
            ],
        ),
    ]
}

/// A segment and the proposed change that rewrites its text, in batch `bat_term`.
fn span(call: &str, n: i64) -> [Insert; 2] {
    let seg = format!("seg_{call}_{n}");
    [
        row(
            "segments",
            &[
                ("id", json!(seg)),
                ("call_id", json!(call)),
                ("speaker_id", json!(format!("{call}_spk"))),
                ("channel", json!("sys")),
                ("t0_ms", json!(n * 10_000)),
                ("t1_ms", json!(n * 10_000 + 4_000)),
                ("text", json!(format!("o-store {n}"))),
                ("text_norm", json!(format!("o-store {n}"))),
                ("lang", json!("en")),
                ("pass", json!("archive")),
            ],
        ),
        row(
            "changes",
            &[
                ("id", json!(format!("chg_{seg}"))),
                ("ts", json!(NOW - 10_000 + n)),
                ("actor", json!("job:job_reconcile_terms")),
                ("entity_type", json!("segment")),
                ("entity_id", json!(seg)),
                ("field", json!("text")),
                ("before", json!(format!("o-store {n}"))),
                ("after", json!(format!("ostor {n}"))),
                ("summary", json!("Apply term “ostor”")),
                ("reason", json!("You corrected it 3 times")),
                ("status", json!("proposed")),
                ("batch_id", json!("bat_term")),
                ("proposal_kind", json!("apply_term")),
            ],
        ),
    ]
}

async fn list(core: &Core) -> Vec<ProposalRow> {
    core.proposals_list(
        &ctx(),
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

fn open(dir: &std::path::Path, spans: &[(&str, i64)]) -> Core {
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    let core = Core::open(dir, deps).unwrap();
    let mut calls: Vec<&str> = spans.iter().map(|(c, _)| *c).collect();
    calls.dedup();
    let mut rows: Vec<Insert> = calls.into_iter().flat_map(call).collect();
    rows.extend(spans.iter().flat_map(|(c, n)| span(c, *n)));
    core.store().insert_batch(rows).unwrap();
    core
}

#[tokio::test]
async fn a_term_proposal_lists_its_span_deltas_and_counts_the_transcripts_they_lie_in() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(
        dir.path(),
        &[
            ("cal_a", 2),
            ("cal_a", 1),
            ("cal_b", 1),
            ("cal_b", 2),
            ("cal_c", 1),
        ],
    );
    let proposals = list(&core).await;
    assert_eq!(proposals.len(), 1, "one proposal per batch");
    let p = &proposals[0];
    assert_eq!((p.spans_total, p.spans.len(), p.count), (5, 5, 3));
    // By call, then time: the first span is cal_a's earliest.
    let first = &p.spans[0];
    assert_eq!(first.call_id, CallId::new("cal_a"));
    assert_eq!(
        (first.t0_ms, first.t1_ms),
        (OffsetMs(10_000), OffsetMs(14_000))
    );
    assert_eq!(
        (first.before.as_str(), first.after.as_str()),
        ("o-store 1", "ostor 1")
    );
    let calls: Vec<_> = p.spans.iter().map(|s| s.call_id.as_str()).collect();
    assert_eq!(calls, ["cal_a", "cal_a", "cal_b", "cal_b", "cal_c"]);
}

#[tokio::test]
async fn the_span_list_is_capped_but_its_total_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let many: Vec<(&str, i64)> = (1..=30).map(|n| ("cal_a", n)).collect();
    let core = open(dir.path(), &many);
    let p = &list(&core).await[0];
    assert_eq!(p.spans.len(), SPAN_DELTAS_MAX);
    assert_eq!((p.spans_total, p.count), (30, 1));
}
