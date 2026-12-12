//! FEATURE cpt-noter-feature-core-evidence-proposals (E-3): the close rule. Only a linked Jira Done
//! or a linked default-branch merged pull request, dated strictly after the item, closes an
//! accepted item; everything weaker is a proposal; evidence, closure and change commit together.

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
use noter_core::{CloseOutcome, Completion, Core, CoreDeps, Fact, RunMeta, Skip};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

const NOW: i64 = 1_792_137_600_000;
/// The item's call ended here: the item is no older than this.
const ENDED: i64 = NOW - 3_000_000;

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

fn seed(core: &Core, review: &str, status: &str) {
    core.store()
        .insert_batch(vec![
            row(
                "calls",
                &[
                    ("id", json!("cal_1")),
                    ("rev", json!(1)),
                    ("started_at", json!(ENDED - 600_000)),
                    ("ended_at", json!(ENDED)),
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
                    ("rev", json!(3)),
                    ("call_id", json!("cal_1")),
                    ("kind", json!("action_item")),
                    ("text", json!("Ship the export")),
                    ("lang", json!("en")),
                    ("status", json!(status)),
                    ("review_state", json!(review)),
                    ("created_by", json!("llm")),
                    ("linked_issue_key", json!("VSTOR-1")),
                ],
            ),
        ])
        .unwrap();
}

fn run() -> RunMeta {
    RunMeta {
        actor: Actor::Job {
            job_id: JobId::new("job_evidence_collection"),
            name: "Evidence".into(),
        },
        batch_id: Some(BatchId::new("bat_run_1")),
    }
}

fn jira_done(dated: i64) -> Fact {
    Fact {
        source: EvidenceSource::Jira,
        reference: "VSTOR-1".into(),
        summary: "VSTOR-1 moved to Done".into(),
        dated_at: TimestampMs(dated),
        confidence: ConfidenceLevel::High,
        completion: Completion::JiraDone,
        key: Some("VSTOR-1".into()),
    }
}

fn merged_pr(dated: i64, default_branch: bool, key: Option<&str>) -> Fact {
    Fact {
        source: EvidenceSource::Github,
        reference: "https://example.test/pr/448".into(),
        summary: "PR #448 merged".into(),
        dated_at: TimestampMs(dated),
        confidence: ConfidenceLevel::High,
        completion: Completion::MergedPr { default_branch },
        key: key.map(Into::into),
    }
}

fn weak(completion: Completion, dated: i64) -> Fact {
    Fact {
        source: EvidenceSource::Github,
        reference: "abc123".into(),
        summary: "a possible completion".into(),
        dated_at: TimestampMs(dated),
        confidence: ConfidenceLevel::Medium,
        completion,
        key: Some("VSTOR-1".into()),
    }
}

fn count(core: &Core, sql: &'static str) -> i64 {
    core.store()
        .read(move |c| c.query_row(sql, [], |r| r.get(0)))
        .unwrap()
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
async fn a_linked_jira_done_after_the_item_closes_it_with_evidence_and_an_undoable_change() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let out = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1_000), run())
        .unwrap();
    let CloseOutcome::Closed {
        change_id,
        evidence_id,
    } = out
    else {
        panic!("closes: {out:?}");
    };
    assert_eq!(status(&core), "closed_by_evidence");
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM evidence WHERE closed_item = 1 AND item_id = 'itm_1'"
        ),
        1
    );
    let (pointer, review): (String, String) = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT closed_by_evidence_id, review_state FROM items WHERE id = 'itm_1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    assert_eq!(pointer, evidence_id.as_str());
    assert_eq!(review, "accepted", "review stays accepted");
    let (applied, ids, batch): (String, String, String) = core
        .store()
        .read(move |c| {
            c.query_row(
                "SELECT status, evidence_ids, batch_id FROM changes WHERE id = ?",
                [change_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })
        .unwrap();
    assert_eq!(applied, "applied");
    assert!(ids.contains(evidence_id.as_str()));
    assert_eq!(batch, "bat_run_1");

    // The closure is one undoable change: undo reopens the item.
    let undone = core
        .change_undo(
            &main_window(),
            UndoArgs {
                target: UndoTarget::Batch {
                    batch_id: BatchId::new("bat_run_1"),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(undone.undone, 1);
    assert_eq!(status(&core), "open");
}

#[test]
fn a_linked_default_branch_merged_pr_closes_too() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "handed_off");
    let out = core
        .close_on_evidence(
            "itm_1",
            Rev(3),
            merged_pr(NOW - 1, true, Some("VSTOR-1")),
            run(),
        )
        .unwrap();
    assert!(matches!(out, CloseOutcome::Closed { .. }), "{out:?}");
}

#[test]
fn everything_weaker_is_only_a_proposal_and_changes_nothing() {
    let weaker = [
        ("older", jira_done(ENDED - 1)),
        ("equal-time", jira_done(ENDED)),
        ("unlinked key", merged_pr(NOW - 1, true, Some("VSTOR-999"))),
        ("no key", merged_pr(NOW - 1, true, None)),
        (
            "not the default branch",
            merged_pr(NOW - 1, false, Some("VSTOR-1")),
        ),
        ("commit", weak(Completion::Commit, NOW - 1)),
        ("keyword", weak(Completion::Keyword, NOW - 1)),
        ("speech", weak(Completion::Speech, NOW - 1)),
    ];
    for (name, fact) in weaker {
        let dir = tempfile::tempdir().unwrap();
        let (core, events) = open(dir.path());
        seed(&core, "accepted", "open");
        let out = core
            .close_on_evidence("itm_1", Rev(3), fact, run())
            .unwrap();
        assert!(
            matches!(out, CloseOutcome::Proposed { .. }),
            "{name}: {out:?}"
        );
        assert_eq!(status(&core), "open", "{name}");
        assert_eq!(
            count(&core, "SELECT count(*) FROM evidence WHERE closed_item = 1"),
            0,
            "{name}"
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM changes WHERE status = 'proposed' AND proposal_kind = 'close_item'"),
            1,
            "{name}"
        );
        let sent = events.named("proposals:counts");
        assert_eq!(
            sent.last().map(|p| p["waiting"].clone()),
            Some(json!(1)),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_suggested_item_gets_at_most_a_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "suggested", "open");
    let out = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1_000), run())
        .unwrap();
    assert!(matches!(out, CloseOutcome::Proposed { .. }), "{out:?}");
    let review: String = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT review_state FROM items WHERE id = 'itm_1'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        (status(&core).as_str(), review.as_str()),
        ("open", "suggested")
    );
    // The waiting proposal shows its evidence and is as sure as it.
    let page = core
        .proposals_list(
            &main_window(),
            ProposalsListArgs {
                kinds: vec![],
                page: PageRequest {
                    cursor: None,
                    limit: None,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].kind, ProposalKind::CloseItem);
    assert_eq!(page.rows[0].confidence, ConfidenceLevel::High);
    assert_eq!(page.rows[0].evidence.len(), 1);
}

#[test]
fn rejected_closed_and_missing_items_are_skipped_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "rejected", "open");
    let out = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1), run())
        .unwrap();
    assert_eq!(out, CloseOutcome::Skipped(Skip::NotEligible));
    let out = core
        .close_on_evidence("itm_none", Rev(1), jira_done(NOW - 1), run())
        .unwrap();
    assert_eq!(out, CloseOutcome::Skipped(Skip::Missing));
    assert_eq!(count(&core, "SELECT count(*) FROM evidence"), 0);
    assert_eq!(count(&core, "SELECT count(*) FROM changes"), 0);

    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "done");
    let out = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1), run())
        .unwrap();
    assert_eq!(out, CloseOutcome::Skipped(Skip::NotEligible));
}

#[test]
fn a_retry_makes_no_second_closure_or_duplicate_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let fact = weak(Completion::Commit, NOW - 1);
    assert!(matches!(
        core.close_on_evidence("itm_1", Rev(3), fact.clone(), run())
            .unwrap(),
        CloseOutcome::Proposed { .. }
    ));
    assert_eq!(
        core.close_on_evidence("itm_1", Rev(3), fact, run())
            .unwrap(),
        CloseOutcome::Skipped(Skip::Duplicate)
    );
    assert_eq!(count(&core, "SELECT count(*) FROM evidence"), 1);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM changes WHERE status = 'proposed'"
        ),
        1
    );
}

#[test]
fn an_item_edited_during_collection_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    // The collector read revision 2; the item is at 3 now.
    let out = core
        .close_on_evidence("itm_1", Rev(2), jira_done(NOW - 1), run())
        .unwrap();
    assert_eq!(out, CloseOutcome::Skipped(Skip::Stale));
    assert_eq!(status(&core), "open");
    assert_eq!(count(&core, "SELECT count(*) FROM evidence"), 0);
    assert_eq!(count(&core, "SELECT count(*) FROM changes"), 0);
}

#[test]
fn a_bitbucket_merge_closes_and_a_low_confidence_call_fact_is_stored_as_a_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let mut speech = weak(Completion::Speech, NOW - 1);
    speech.source = EvidenceSource::Call;
    speech.confidence = ConfidenceLevel::Low;
    speech.reference = "cal_2:100-200".into();
    assert!(matches!(
        core.close_on_evidence("itm_1", Rev(3), speech, run())
            .unwrap(),
        CloseOutcome::Proposed { .. }
    ));
    let sources: String = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT source || ':' || confidence FROM evidence",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(sources, "call:low");

    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let mut pr = merged_pr(NOW - 1, true, Some("VSTOR-1"));
    pr.source = EvidenceSource::Bitbucket;
    let out = core.close_on_evidence("itm_1", Rev(3), pr, run()).unwrap();
    assert!(matches!(out, CloseOutcome::Closed { .. }), "{out:?}");
}

#[tokio::test]
async fn accepting_a_close_proposal_closes_the_item_with_its_evidence_and_undo_reopens_it() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "suggested", "open");
    let CloseOutcome::Proposed {
        change_id,
        evidence_id,
    } = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1_000), run())
        .unwrap()
    else {
        panic!("a suggested item gets a proposal");
    };
    let shown = core
        .proposals_list(
            &main_window(),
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
        .rows[0]
        .rev;
    let out = core
        .proposal_decide(
            &main_window(),
            ProposalDecideArgs {
                proposal_id: change_id,
                rev: shown,
                decision: ProposalDecision::Accept,
            },
        )
        .await
        .unwrap();
    assert_eq!(out.applied, 1);
    assert_eq!(status(&core), "closed_by_evidence");
    let pointer: String = core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT closed_by_evidence_id FROM items WHERE id = 'itm_1'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(pointer, evidence_id.as_str());
    // History undoes the acceptance: the item is open and points at nothing.
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: UndoTarget::Change {
                change_id: out.proposal.id,
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(status(&core), "open");
}

#[tokio::test]
async fn an_evidence_closed_item_reads_its_closing_evidence_until_it_is_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let mut pr = merged_pr(NOW - 1_000, true, Some("VSTOR-1"));
    pr.summary = "PR #448 merged on 14 Oct".into();
    let CloseOutcome::Closed { evidence_id, .. } =
        core.close_on_evidence("itm_1", Rev(3), pr, run()).unwrap()
    else {
        panic!("a linked default-branch merge closes the item");
    };
    let closing = EvidenceView {
        id: evidence_id,
        source: EvidenceSource::Github,
        reference: "https://example.test/pr/448".into(),
        url: Some("https://example.test/pr/448".into()),
        span: None,
        summary: "PR #448 merged on 14 Oct".into(),
        confidence: ConfidenceLevel::High,
        dated_at: TimestampMs(NOW - 1_000),
        collected_at: TimestampMs(NOW),
        closed_item: true,
    };
    let item_id = ItemIdArgs {
        item_id: ItemId::new("itm_1"),
    };

    let detail = core
        .item_get(&main_window(), item_id.clone())
        .await
        .unwrap();
    assert_eq!(detail.item.status, ItemStatus::ClosedByEvidence);
    assert_eq!(detail.item.closed_by.as_ref(), Some(&closing));
    // The inspector shows the closing evidence from `closed_by`; the list keeps the call spans.
    assert!(
        detail.evidence.iter().all(|e| !e.closed_item),
        "{:?}",
        detail.evidence
    );

    let listed = core
        .items_list(
            &main_window(),
            ItemsListArgs {
                filter: ItemFilter::default(),
                page: PageRequest {
                    cursor: None,
                    limit: None,
                },
            },
        )
        .await
        .unwrap()
        .rows;
    let row = listed.iter().find(|i| i.id.as_str() == "itm_1").unwrap();
    assert_eq!(row.closed_by.as_ref(), Some(&closing));

    core.item_reopen(
        &main_window(),
        ItemReopenArgs {
            item_id: ItemId::new("itm_1"),
            rev: detail.item.rev,
        },
    )
    .await
    .unwrap();
    let reopened = core.item_get(&main_window(), item_id).await.unwrap();
    assert_eq!(reopened.item.status, ItemStatus::Open);
    assert_eq!(
        reopened.item.closed_by, None,
        "a reopened item points at nothing"
    );
}

// #1577: a job run's change carries the core's clock, not the wall clock, so on a fixed clock
// (the harness, the fixture day) today's Activity lists it.
#[tokio::test]
async fn a_run_s_closure_is_stamped_with_the_core_clock_and_listed_today() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core, "accepted", "open");
    let CloseOutcome::Closed { change_id, .. } = core
        .close_on_evidence("itm_1", Rev(3), jira_done(NOW - 1_000), run())
        .unwrap()
    else {
        panic!("closes");
    };
    let id = change_id.clone();
    let ts: i64 = core
        .store()
        .read(move |c| {
            c.query_row("SELECT ts FROM changes WHERE id = ?", [id.as_str()], |r| {
                r.get(0)
            })
        })
        .unwrap();
    assert_eq!(ts, NOW);
    let today = core
        .activity_get(
            &main_window(),
            ActivityArgs {
                day: None,
                actor: ActorFilter::All,
            },
        )
        .await
        .unwrap();
    assert!(
        today
            .groups
            .iter()
            .flat_map(|g| &g.changes)
            .any(|c| c.id == change_id),
        "{today:?}"
    );
}
