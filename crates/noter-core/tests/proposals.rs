//! FEATURE cpt-noter-feature-core-evidence-proposals (E-1): `proposals_list` over the `changes`
//! rows with status `proposed`, and the real `proposals:counts` (app snapshot and event).

#[path = "common/events.rs"]
mod common_events;
#[path = "common/row.rs"]
mod common_row;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::Arc;

use common_events::Events;
use common_row::row;
use noter_core::{Core, CoreDeps};
use noter_db::Insert;
use noter_protocol::ipc::{event_names, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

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

/// A change row; `n` orders them (later rows are newer).
fn change(
    n: i64,
    id: &str,
    status: &str,
    kind: Option<&str>,
    entity: (&str, &str),
    batch: Option<&str>,
) -> Insert {
    row(
        "changes",
        &[
            ("id", json!(id)),
            ("ts", json!(NOW - 10_000 + n)),
            ("actor", json!("you")),
            ("entity_type", json!(entity.0)),
            ("entity_id", json!(entity.1)),
            ("summary", json!(format!("Summary of {id}"))),
            ("reason", json!(format!("Reason of {id}"))),
            ("confidence", json!("high")),
            (
                "evidence_ids",
                json!(if id == "chg_a_close" {
                    r#"["evd_1"]"#
                } else {
                    "[]"
                }),
            ),
            ("status", json!(status)),
            ("batch_id", json!(batch)),
            ("proposal_kind", json!(kind)),
        ],
    )
}

fn seed(core: &Core) {
    core.store()
        .insert_batch(vec![
            row(
                "calls",
                &[
                    ("id", json!("cal_1")),
                    ("rev", json!(1)),
                    ("started_at", json!(NOW - 3_600_000)),
                    ("ended_at", json!(NOW - 3_000_000)),
                    ("title", json!("Call one")),
                    ("call_type", json!("planning")),
                    ("status", json!("ready")),
                    ("mode_used", json!("cloud_redacted")),
                ],
            ),
            row(
                "items",
                &[
                    ("id", json!("itm_1")),
                    ("rev", json!(4)),
                    ("call_id", json!("cal_1")),
                    ("kind", json!("action_item")),
                    ("text", json!("Ship the export")),
                    ("lang", json!("en")),
                    ("status", json!("open")),
                    ("review_state", json!("accepted")),
                    ("created_by", json!("llm")),
                ],
            ),
            row(
                "evidence",
                &[
                    ("id", json!("evd_1")),
                    ("item_id", json!("itm_1")),
                    ("source", json!("github")),
                    ("ref", json!("https://example.test/pr/448")),
                    ("summary", json!("PR #448 merged")),
                    ("confidence", json!("medium")),
                    ("dated_at", json!(NOW - 5_000)),
                    ("collected_at", json!(NOW - 4_000)),
                ],
            ),
            row(
                "glossary",
                &[
                    ("id", json!("gls_ostor")),
                    ("term", json!("ostor")),
                    ("variants_latin", json!("[]")),
                    ("variants_cyrillic", json!("[]")),
                    ("spoken_forms", json!("[]")),
                    ("always_apply", json!(0)),
                    ("rev", json!(1)),
                ],
            ),
        ])
        .unwrap();
    let item = ("item", "itm_1");
    let term = ("glossary", "gls_ostor");
    core.store()
        .insert_batch(vec![
            change(1, "chg_a_close", "proposed", Some("close_item"), item, None),
            change(
                2,
                "chg_b_term1",
                "proposed",
                Some("apply_term"),
                term,
                Some("bat_ostor"),
            ),
            change(
                3,
                "chg_b_term2",
                "proposed",
                Some("apply_term"),
                term,
                Some("bat_ostor"),
            ),
            change(
                4,
                "chg_b_term3",
                "proposed",
                Some("apply_term"),
                term,
                Some("bat_ostor"),
            ),
            change(5, "chg_c_applied", "applied", None, item, None),
            change(
                6,
                "chg_d_rejected",
                "rejected",
                Some("close_item"),
                item,
                None,
            ),
            // A kind `ProposalKind` does not name (a newer writer's): neither listed nor counted.
            // noter-mcp's `correction` is named and listed (proposal_decide.rs).
            change(
                7,
                "chg_e_unnamed",
                "proposed",
                Some("rewrite_summary"),
                item,
                None,
            ),
        ])
        .unwrap();
}

async fn list(
    core: &Core,
    kinds: Vec<ProposalKind>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<ProposalRow>, CoreError> {
    core.proposals_list(
        &main_window(),
        ProposalsListArgs {
            kinds,
            page: PageRequest {
                cursor: cursor.map(|c| Cursor(c.to_string())),
                limit,
            },
        },
    )
    .await
}

#[tokio::test]
async fn lists_one_row_per_proposal_newest_first_with_batch_count() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let page = list(&core, vec![], None, None).await.unwrap();
    let ids: Vec<_> = page
        .rows
        .iter()
        .map(|p| p.id.as_str().to_string())
        .collect();
    assert_eq!(ids, ["chg_b_term1", "chg_a_close"]);
    assert_eq!(page.total, Some(2));
    let term = &page.rows[0];
    assert_eq!(term.kind, ProposalKind::ApplyTerm);
    assert_eq!(term.count, 3);
    assert_eq!(term.term.as_deref(), Some("ostor"));
    assert_eq!(
        term.batch_id.as_ref().map(BatchId::as_str),
        Some("bat_ostor")
    );
    assert_eq!(term.target.label, "ostor");
    assert_eq!(term.confidence, ConfidenceLevel::High);
    let close = &page.rows[1];
    assert_eq!(close.kind, ProposalKind::CloseItem);
    assert_eq!(close.count, 1);
    assert_eq!(
        close.rev,
        Rev(4),
        "the target's current revision, sent back to decide"
    );
    assert_eq!(close.target.label, "Ship the export");
    assert_eq!(close.title, "Summary of chg_a_close");
    assert_eq!(close.reason, "Reason of chg_a_close");
    assert!(close.term.is_none());
    let evidence = &close.evidence[0];
    assert_eq!(evidence.source, EvidenceSource::Github);
    assert_eq!(evidence.url.as_deref(), Some("https://example.test/pr/448"));
    assert!(!evidence.closed_item);
    assert!(term.evidence.is_empty());
}

#[tokio::test]
async fn filters_by_kind_and_pages_with_a_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let only = list(&core, vec![ProposalKind::CloseItem], None, None)
        .await
        .unwrap();
    assert_eq!(only.rows.len(), 1);
    assert_eq!(only.total, Some(1));
    let first = list(&core, vec![], None, Some(1)).await.unwrap();
    assert_eq!(first.rows[0].id.as_str(), "chg_b_term1");
    let cursor = first.next_cursor.expect("a second page");
    let second = list(&core, vec![], Some(&cursor.0), Some(1)).await.unwrap();
    assert_eq!(second.rows[0].id.as_str(), "chg_a_close");
    assert!(second.next_cursor.is_none());
}

#[tokio::test]
async fn a_bad_cursor_is_invalid_input_and_an_empty_queue_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    let err = list(&core, vec![], Some("not-a-number"), None)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    let page = list(&core, vec![], None, None).await.unwrap();
    assert!(page.rows.is_empty() && page.next_cursor.is_none());
    assert_eq!(page.total, Some(0));
}

async fn counts(core: &Core) -> ProposalCounts {
    core.app_snapshot(&main_window(), NoArgs {})
        .await
        .unwrap()
        .proposals
}

#[tokio::test]
async fn counts_match_the_list_and_the_version_grows_with_each_change() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    let before = counts(&core).await;
    assert_eq!((before.waiting, before.needs_attention), (0, 0));

    seed(&core);
    core.proposals_changed();
    let after = counts(&core).await;
    assert_eq!(after.waiting, 2, "one per proposal, not per change row");
    assert!(after.version.0 > before.version.0);
    let sent = events.named(event_names::PROPOSALS_COUNTS);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["waiting"], 2);
    assert_eq!(sent[0]["version"], after.version.0);

    // Nothing moved: no new version, no event.
    core.proposals_changed();
    assert_eq!(counts(&core).await.version, after.version);
    assert!(events.named(event_names::PROPOSALS_COUNTS).is_empty());
}

#[tokio::test]
async fn a_failed_run_needs_attention_until_a_later_run_of_the_job_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    let run = |id: &str, started: i64, status: &str| {
        row(
            "job_runs",
            &[
                ("id", json!(id)),
                ("job_id", json!("job_evidence_collection")),
                ("started_at", json!(started)),
                ("status", json!(status)),
                (
                    "error_code",
                    json!((status == "failed").then_some("tracker_unreachable")),
                ),
            ],
        )
    };
    core.store()
        .insert_batch(vec![row(
            "jobs",
            &[
                ("id", json!("job_evidence_collection")),
                ("kind", json!("evidence_collection")),
                ("trigger", json!("hourly")),
            ],
        )])
        .unwrap();
    core.store()
        .insert_batch(vec![run("run_1", NOW - 2_000, "failed")])
        .unwrap();
    core.proposals_changed();
    assert_eq!(counts(&core).await.needs_attention, 1);

    core.store()
        .insert_batch(vec![run("run_2", NOW - 1_000, "succeeded")])
        .unwrap();
    core.proposals_changed();
    assert_eq!(counts(&core).await.needs_attention, 0);
}

#[tokio::test]
async fn the_counts_are_real_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (core, _) = open(dir.path());
        seed(&core);
    }
    let (core, _) = open(dir.path());
    assert_eq!(counts(&core).await.waiting, 2);
}
