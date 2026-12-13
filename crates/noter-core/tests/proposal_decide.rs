//! FEATURE cpt-noter-feature-core-evidence-proposals (E-4): `proposal_decide` and
//! `proposal_always_for_term`. Accepting applies the whole proposed batch or nothing, with a
//! revision guard; rejecting and dismissing change no target; the term rule and the acceptance
//! commit together.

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
use noter_db::{ChangeMeta, Insert, Mutation};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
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

fn item(id: &str, text: &str) -> Insert {
    row(
        "items",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("call_id", json!("cal_1")),
            ("kind", json!("action_item")),
            ("text", json!(text)),
            ("lang", json!("en")),
            ("status", json!("open")),
            ("review_state", json!("accepted")),
            ("created_by", json!("llm")),
        ],
    )
}

/// One proposed change row (`n` orders the rows).
#[allow(clippy::too_many_arguments)]
fn proposed(
    n: i64,
    id: &str,
    entity: (&str, &str),
    field: &str,
    values: (&str, &str),
    batch: &str,
    kind: &str,
) -> Insert {
    row(
        "changes",
        &[
            ("id", json!(id)),
            ("ts", json!(NOW - 10_000 + n)),
            ("actor", json!("job:job_reconcile_terms")),
            ("entity_type", json!(entity.0)),
            ("entity_id", json!(entity.1)),
            ("field", json!(field)),
            ("before", json!(values.0)),
            ("after", json!(values.1)),
            ("summary", json!(format!("Summary of {id}"))),
            ("reason", json!("You corrected it 3 times")),
            ("confidence", json!("high")),
            ("status", json!("proposed")),
            ("batch_id", json!(batch)),
            ("proposal_kind", json!(kind)),
        ],
    )
}

/// Two items and a glossary term, a three-row term batch and one single proposal.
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
            item("itm_1", "the o-store plan"),
            item("itm_2", "o-store sizing"),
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
    let term = ("glossary", "gls_ostor");
    core.store()
        .insert_batch(vec![
            proposed(
                1,
                "chg_t1",
                term,
                "spoken_forms",
                ("[]", "[\"o-store\"]"),
                "bat_term",
                "apply_term",
            ),
            proposed(
                2,
                "chg_t2",
                ("item", "itm_1"),
                "text",
                ("the o-store plan", "the ostor plan"),
                "bat_term",
                "apply_term",
            ),
            proposed(
                3,
                "chg_t3",
                ("item", "itm_2"),
                "text",
                ("o-store sizing", "ostor sizing"),
                "bat_term",
                "apply_term",
            ),
            proposed(
                4,
                "chg_s1",
                ("item", "itm_2"),
                "text",
                ("o-store sizing", "ostor sizing!"),
                "bat_single",
                "merge_topics",
            ),
        ])
        .unwrap();
}

/// A user edit of one column, as the app would log it (it moves the row's `rev`).
fn edit(
    core: &Core,
    entity: &'static str,
    table: &'static str,
    id: &str,
    column: &'static str,
    value: &str,
) {
    core.store()
        .write(
            Mutation {
                entity_type: entity,
                table,
                id: id.into(),
                base_rev: None,
                bump_rev: true,
                values: vec![(column, json!(value))],
            },
            ChangeMeta {
                actor: Actor::You,
                summary: "Edited".into(),
                reason: String::new(),
                evidence_ids: vec![],
                batch_id: None,
                undoable: true,
                surface: None,
            },
        )
        .unwrap();
}

async fn decide(
    core: &Core,
    id: &str,
    rev: u32,
    decision: ProposalDecision,
) -> Result<ProposalOutcome, CoreError> {
    core.proposal_decide(
        &main_window(),
        ProposalDecideArgs {
            proposal_id: ChangeId::new(id),
            rev: Rev(rev),
            decision,
        },
    )
    .await
}

fn text_of(core: &Core, id: &str) -> String {
    let id = id.to_string();
    core.store()
        .read(move |c| c.query_row("SELECT text FROM items WHERE id = ?", [id], |r| r.get(0)))
        .unwrap()
}

fn statuses(core: &Core) -> Vec<(String, String)> {
    core.store()
        .read(|c| {
            c.prepare("SELECT id, status FROM changes WHERE id LIKE 'chg_%' ORDER BY rowid")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap()
}

fn status(rows: &[(String, String)], id: &str) -> String {
    rows.iter().find(|(i, _)| i == id).unwrap().1.clone()
}

async fn rev_of(core: &Core, id: &str) -> Rev {
    core.proposals_list(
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
    .rows
    .into_iter()
    .find(|p| p.id.as_str() == id)
    .unwrap()
    .rev
}

#[tokio::test]
async fn accepting_applies_the_whole_batch_once_and_history_can_undo_it() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events) = open(dir.path());
    seed(&core);
    let rev = rev_of(&core, "chg_t1").await;
    events.take();
    let out = decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    assert_eq!(out.status, ChangeStatus::Applied);
    assert_eq!(out.applied, 3);
    assert_eq!(out.batch_id.as_ref().map(BatchId::as_str), Some("bat_term"));
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    assert_eq!(text_of(&core, "itm_2"), "ostor sizing");
    let rows = statuses(&core);
    assert_eq!(
        ["chg_t1", "chg_t2", "chg_t3"].map(|i| status(&rows, i)),
        ["applied", "applied", "applied"]
    );
    assert_eq!(
        status(&rows, "chg_s1"),
        "proposed",
        "another proposal stays waiting"
    );
    // The sidebar count moved and said so.
    assert!(events
        .take()
        .iter()
        .any(|(e, p)| *e == "proposals:counts" && p["waiting"] == 1));
    // Deciding twice is not applicable.
    let again = decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::ProposalNotApplicable);
    // The batch is one undoable change in History.
    let undone = core
        .change_undo(
            &main_window(),
            UndoArgs {
                target: UndoTarget::Batch {
                    batch_id: BatchId::new("bat_term"),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(undone.undone, 3);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
}

#[tokio::test]
async fn a_stale_revision_or_a_target_edited_later_is_a_conflict_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let shown = rev_of(&core, "chg_t1").await;
    // The glossary term was edited after the proposal was shown: its revision moved.
    edit(&core, "glossary", "glossary", "gls_ostor", "lang", "en");
    let err = decide(&core, "chg_t1", shown.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(matches!(
        err.detail,
        Some(ErrorDetail::Conflict {
            current_rev: Rev(2)
        })
    ));

    // One target of the batch changed under the revision the user saw: all or nothing.
    edit(&core, "item", "items", "itm_2", "text", "edited by you");
    let shown = rev_of(&core, "chg_t1").await;
    let err = decide(&core, "chg_t1", shown.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(
        text_of(&core, "itm_1"),
        "the o-store plan",
        "the first target was not applied"
    );
    assert_eq!(
        status(&statuses(&core), "chg_t1"),
        "proposed",
        "the proposal keeps waiting"
    );
}

#[tokio::test]
async fn reject_and_dismiss_change_no_target_and_take_the_proposal_off_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let rev = rev_of(&core, "chg_t1").await;
    let out = decide(&core, "chg_t1", rev.0, ProposalDecision::Reject)
        .await
        .unwrap();
    assert_eq!((out.status, out.applied), (ChangeStatus::Rejected, 0));
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
    // Dismiss works even on a stale revision.
    let out = decide(&core, "chg_s1", 99, ProposalDecision::Dismiss)
        .await
        .unwrap();
    assert_eq!(out.status, ChangeStatus::Rejected);
    let rows = statuses(&core);
    assert_eq!(
        ["chg_t1", "chg_t2", "chg_t3", "chg_s1"].map(|i| status(&rows, i)),
        ["rejected"; 4]
    );
    let missing = decide(&core, "chg_none", 1, ProposalDecision::Reject)
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn always_for_this_term_accepts_the_batch_and_saves_the_rule_together() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let term = core
        .proposal_always_for_term(
            &main_window(),
            AlwaysForTermArgs {
                proposal_id: ChangeId::new("chg_t1"),
                always: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(term.term, "ostor");
    assert!(term.always_apply);
    assert_eq!(term.accepted.as_ref().map(|o| o.applied), Some(3));
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    assert_eq!(status(&statuses(&core), "chg_t1"), "applied");

    // A proposal that is not about a term is refused before anything is written.
    let err = core
        .proposal_always_for_term(
            &main_window(),
            AlwaysForTermArgs {
                proposal_id: ChangeId::new("chg_s1"),
                always: true,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert_eq!(status(&statuses(&core), "chg_s1"), "proposed");
}

async fn history(core: &Core, decisions: bool, batch: Option<&str>) -> Vec<ChangeRow> {
    core.history_list(
        &main_window(),
        HistoryListArgs {
            target: HistoryTarget::All,
            actor: ActorFilter::All,
            job_id: None,
            from: None,
            to: None,
            batch_id: batch.map(BatchId::new),
            proposal_decisions: decisions,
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

#[tokio::test]
async fn a_rejection_and_a_dismissal_each_log_one_decision_row_at_decision_time() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Reject)
        .await
        .unwrap();
    decide(&core, "chg_s1", 99, ProposalDecision::Dismiss)
        .await
        .unwrap();

    let decisions = history(&core, true, None).await;
    // One row per decision (not one per proposed row), written by the user, nothing to undo.
    assert_eq!(decisions.len(), 2);
    for row in &decisions {
        assert_eq!(row.actor, Actor::You);
        assert_eq!(row.status, ChangeStatus::Applied);
        assert!(row.undoable, "a decision can be undone from Activity");
        assert!(row.summary.starts_with("Rejected: "), "{}", row.summary);
    }
    // The proposal's own rows are `rejected` and stay out of the decision view.
    let all = history(&core, false, None).await;
    assert_eq!(all.len(), 4 + 2);
    assert!(decisions.iter().all(|d| d.at.0 > NOW - 10_000 + 4));
}

#[tokio::test]
async fn an_acceptance_logs_one_decision_row_at_decision_time_and_waiting_rows_never_count() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    assert!(
        history(&core, true, None).await.is_empty(),
        "waiting rows are no decision"
    );
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    // One row for the decision, dated now; the three applied rows keep the proposal's own day.
    let decisions = history(&core, true, None).await;
    assert_eq!(decisions.len(), 1);
    let row = &decisions[0];
    assert!(row.summary.starts_with("Accepted: "), "{}", row.summary);
    assert_eq!(
        (row.actor.clone(), row.status, row.undoable),
        (Actor::You, ChangeStatus::Applied, true)
    );
    assert!(row.at.0 > NOW - 10_000 + 4);
    assert!(history(&core, false, Some("bat_term"))
        .await
        .iter()
        .all(|r| r.id != row.id && r.at.0 <= NOW - 10_000 + 4));
}

#[tokio::test]
async fn history_honours_the_batch_filter_alone_and_with_the_decision_filter() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    assert_eq!(history(&core, false, Some("bat_term")).await.len(), 3);
    assert!(history(&core, false, Some("bat_none")).await.is_empty());
    assert!(history(&core, true, Some("bat_term")).await.is_empty());
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    // The decision row belongs to no batch; the batch's own rows are not decisions.
    assert!(history(&core, true, Some("bat_term")).await.is_empty());
    assert_eq!(history(&core, false, Some("bat_term")).await.len(), 3);
}

async fn undo(core: &Core, id: &str) -> Result<UndoResult, CoreError> {
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: UndoTarget::Change {
                change_id: ChangeId::new(id),
            },
        },
    )
    .await
}

async fn waiting(core: &Core) -> Vec<String> {
    core.proposals_list(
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
    .rows
    .iter()
    .map(|p| p.id.as_str().to_string())
    .collect()
}

#[tokio::test]
async fn undoing_a_rejection_puts_the_proposal_back_to_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let before = waiting(&core).await;
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Reject)
        .await
        .unwrap();
    assert_eq!(waiting(&core).await.len(), before.len() - 1);
    let decision = history(&core, true, None).await.remove(0);

    let done = undo(&core, decision.id.as_str()).await.unwrap();
    assert_eq!(done.undone, 3, "the whole proposed batch is waiting again");
    assert_eq!(waiting(&core).await, before);
    assert_eq!(status(&statuses(&core), "chg_t1"), "proposed");
    assert_eq!(
        core.app_snapshot(&main_window(), NoArgs {})
            .await
            .unwrap()
            .proposals
            .waiting as usize,
        before.len()
    );
    let row = history(&core, true, None).await.remove(0);
    assert_eq!((row.status, row.undoable), (ChangeStatus::Undone, false));
    assert_eq!(
        undo(&core, decision.id.as_str()).await.unwrap_err().code,
        ErrorCode::AlreadyUndone
    );
    // The restored proposal can be decided again.
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
}

#[tokio::test]
async fn undoing_an_acceptance_undoes_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let rev = rev_of(&core, "chg_t1").await;
    decide(&core, "chg_t1", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    let decision = history(&core, true, None).await.remove(0);

    let done = undo(&core, decision.id.as_str()).await.unwrap();
    assert_eq!(done.undone, 3);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
    let row = history(&core, true, None).await.remove(0);
    assert_eq!(row.status, ChangeStatus::Undone);
    assert_eq!(
        undo(&core, decision.id.as_str()).await.unwrap_err().code,
        ErrorCode::AlreadyUndone
    );
}

async fn always_applies(core: &Core) -> bool {
    core.glossary_list(&main_window(), NoArgs {})
        .await
        .unwrap()
        .terms
        .into_iter()
        .find(|t| t.term == "ostor")
        .unwrap()
        .always_apply
}

async fn save_rule(core: &Core) -> GlossaryTerm {
    core.proposal_always_for_term(
        &main_window(),
        AlwaysForTermArgs {
            proposal_id: ChangeId::new("chg_t1"),
            always: true,
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_failed_save_rule_undo_keeps_the_rule_applied() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    save_rule(&core).await;
    let decision = history(&core, true, None).await.remove(0);
    // A user can undo the accepted batch separately in History.
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: UndoTarget::Batch {
                batch_id: BatchId::new("bat_term"),
            },
        },
    )
    .await
    .unwrap();
    assert!(undo(&core, decision.id.as_str()).await.is_err());
    assert!(
        always_applies(&core).await,
        "a refused undo must keep the saved rule"
    );
}

#[tokio::test]
async fn save_rule_can_be_decided_again_after_undoing_and_redoing_its_batch() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    save_rule(&core).await;
    let decision = history(&core, true, None).await.remove(0);
    let batch = UndoTarget::Batch {
        batch_id: BatchId::new("bat_term"),
    };
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: batch.clone(),
        },
    )
    .await
    .unwrap();
    core.change_redo(&main_window(), RedoArgs { target: batch })
        .await
        .unwrap();
    assert_eq!(undo(&core, decision.id.as_str()).await.unwrap().undone, 3);
    assert!(!always_applies(&core).await);
    assert!(waiting(&core).await.contains(&"chg_t1".to_string()));
    let reopened = history(&core, false, Some("bat_term")).await;
    assert_eq!(
        reopened
            .iter()
            .filter(|r| r.status == ChangeStatus::Proposed)
            .count(),
        3
    );
    assert!(reopened.iter().all(|r| !r.undoable && !r.redoable));

    save_rule(&core).await;
    assert!(always_applies(&core).await);
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    let applied = history(&core, false, Some("bat_term")).await;
    assert_eq!(applied.iter().filter(|r| r.undoable).count(), 3);
    assert!(applied.iter().all(|r| !r.redoable));
    let second = history(&core, true, None).await.remove(0);
    assert_eq!(undo(&core, second.id.as_str()).await.unwrap().undone, 3);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
}

// #1645: Save Rule is one decision; undoing it returns to the state before it.
#[tokio::test]
async fn undoing_always_for_this_term_restores_the_rule_and_the_proposal_waits_again() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    let before = waiting(&core).await;
    save_rule(&core).await;
    assert!(always_applies(&core).await);
    let decision = history(&core, true, None).await.remove(0);

    undo(&core, decision.id.as_str()).await.unwrap();
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
    assert!(
        !always_applies(&core).await,
        "the rule is back to its value before the decision"
    );
    assert_eq!(waiting(&core).await, before, "the proposal waits again");
    assert_eq!(status(&statuses(&core), "chg_t1"), "proposed");
    let row = history(&core, true, None).await.remove(0);
    assert_eq!(row.status, ChangeStatus::Undone);
    assert_eq!(row.undone_at, Some(TimestampMs(NOW)));
    assert_eq!(
        undo(&core, decision.id.as_str()).await.unwrap_err().code,
        ErrorCode::AlreadyUndone
    );

    // Redo is deciding again: Save Rule re-applies both.
    let term = save_rule(&core).await;
    assert!(term.always_apply);
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    assert!(!waiting(&core).await.contains(&"chg_t1".to_string()));
}

#[tokio::test]
async fn a_close_proposal_seeded_with_a_text_delta_accepts_and_the_item_reads_its_evidence_back() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    // How the harness seeds one: the two columns accepting sets, as JSON text, and the evidence.
    core.store()
        .insert_batch(vec![
            row(
                "evidence",
                &[
                    ("id", json!("evd_c")),
                    ("item_id", json!("itm_1")),
                    ("source", json!("github")),
                    ("ref", json!("https://example.test/pr/448")),
                    ("summary", json!("PR #448 merged on 14 Oct")),
                    ("confidence", json!("high")),
                    ("dated_at", json!(NOW - 5_000)),
                    ("collected_at", json!(NOW - 4_000)),
                    ("closed_item", json!(1)),
                ],
            ),
            row(
                "changes",
                &[
                    ("id", json!("chg_close")),
                    ("ts", json!(NOW - 1_000)),
                    ("actor", json!("job:job_evidence")),
                    ("entity_type", json!("item")),
                    ("entity_id", json!("itm_1")),
                    (
                        "delta",
                        json!(r#"{"status":["open","closed_by_evidence"],"closed_by_evidence_id":[null,"evd_c"]}"#),
                    ),
                    ("summary", json!("Close the o-store item")),
                    ("reason", json!("PR merged")),
                    ("evidence_ids", json!(r#"["evd_c"]"#)),
                    ("status", json!("proposed")),
                    ("proposal_kind", json!("close_item")),
                ],
            ),
        ])
        .unwrap();
    let rev = rev_of(&core, "chg_close").await;
    let out = decide(&core, "chg_close", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    assert_eq!(out.applied, 1);
    let item = core
        .item_get(
            &main_window(),
            ItemIdArgs {
                item_id: ItemId::new("itm_1"),
            },
        )
        .await
        .unwrap()
        .item;
    assert_eq!(item.status, ItemStatus::ClosedByEvidence);
    assert_eq!(
        item.closed_by.expect("closed by").summary,
        "PR #448 merged on 14 Oct"
    );
}

#[tokio::test]
async fn an_item_edited_before_the_list_was_read_still_conflicts_and_dismiss_keeps_the_later_text()
{
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    // The user edited the item after the proposal was made and before Activity listed it, so the
    // revision the list shows is already the new one: the guard is the value the proposal replaces.
    edit(&core, "item", "items", "itm_2", "text", "edited by you");
    let shown = rev_of(&core, "chg_s1").await;
    let err = decide(&core, "chg_s1", shown.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(text_of(&core, "itm_2"), "edited by you");
    // Dismiss works on the stale proposal and writes nothing to the item.
    decide(&core, "chg_s1", shown.0, ProposalDecision::Dismiss)
        .await
        .unwrap();
    assert_eq!(text_of(&core, "itm_2"), "edited by you");
    assert_eq!(status(&statuses(&core), "chg_s1"), "rejected");
}

/// A correction as noter-mcp's `propose_correction` stages it: one undoable proposed row, no
/// batch, written by an agent run.
fn correction(id: &str, item: &str, values: (&str, &str)) -> Insert {
    row(
        "changes",
        &[
            ("id", json!(id)),
            ("ts", json!(NOW - 1_000)),
            ("actor", json!("llm_run:run_fix")),
            ("entity_type", json!("item")),
            ("entity_id", json!(item)),
            ("field", json!("text")),
            ("before", json!(values.0)),
            ("after", json!(values.1)),
            ("summary", json!("Proposed a correction to a item text")),
            ("reason", json!("Anna said Monday")),
            ("evidence_ids", json!("[]")),
            ("status", json!("proposed")),
            ("undoable", json!(1)),
            ("proposal_kind", json!("correction")),
        ],
    )
}

// #1486: a staged correction is a proposal like the others.
#[tokio::test]
async fn a_correction_is_listed_and_counted_accepts_into_its_field_and_undoes() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    core.store()
        .insert_batch(vec![correction(
            "chg_fix",
            "itm_1",
            ("the o-store plan", "the o-store plan for Monday"),
        )])
        .unwrap();
    core.proposals_changed();
    let only = core
        .proposals_list(
            &main_window(),
            ProposalsListArgs {
                kinds: vec![ProposalKind::Correction],
                page: PageRequest {
                    cursor: None,
                    limit: None,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(only.total, Some(1));
    assert_eq!(only.rows[0].kind, ProposalKind::Correction);
    assert_eq!(only.rows[0].target.kind, EntityKind::Item);
    assert_eq!(
        core.app_snapshot(&main_window(), NoArgs {})
            .await
            .unwrap()
            .proposals
            .waiting,
        3,
        "the correction counts with the term batch and the single proposal"
    );

    let rev = rev_of(&core, "chg_fix").await;
    let out = decide(&core, "chg_fix", rev.0, ProposalDecision::Accept)
        .await
        .unwrap();
    assert_eq!((out.status, out.applied), (ChangeStatus::Applied, 1));
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan for Monday");
    let decision = history(&core, true, None).await.remove(0);
    assert_eq!(undo(&core, decision.id.as_str()).await.unwrap().undone, 1);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
}

#[tokio::test]
async fn a_correction_whose_field_moved_is_a_conflict_and_one_whose_target_is_gone_is_not_applicable(
) {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    core.store()
        .insert_batch(vec![
            correction("chg_fix", "itm_1", ("the o-store plan", "the plan")),
            correction("chg_gone", "itm_2", ("o-store sizing", "sizing")),
        ])
        .unwrap();
    // The field no longer reads `before`: refused, nothing written, still waiting.
    edit(&core, "item", "items", "itm_1", "text", "edited by you");
    let rev = rev_of(&core, "chg_fix").await;
    let err = decide(&core, "chg_fix", rev.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(text_of(&core, "itm_1"), "edited by you");
    assert_eq!(status(&statuses(&core), "chg_fix"), "proposed");

    let rev = rev_of(&core, "chg_gone").await;
    // The item is deleted outside any command (no command deletes an item and its proposals).
    noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .unwrap()
        .execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM items WHERE id = 'itm_2';")
        .unwrap();
    let err = decide(&core, "chg_gone", rev.0, ProposalDecision::Accept)
        .await
        .unwrap_err();
    // The change cannot be applied (`inst-apply-valid`).
    assert_eq!(err.code, ErrorCode::ProposalNotApplicable);
    assert_eq!(status(&statuses(&core), "chg_gone"), "proposed");
}

#[tokio::test]
async fn rejecting_a_correction_logs_one_decision_leaves_the_field_and_undo_restores_it() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = open(dir.path());
    seed(&core);
    core.store()
        .insert_batch(vec![correction(
            "chg_fix",
            "itm_1",
            ("the o-store plan", "the plan"),
        )])
        .unwrap();
    let rev = rev_of(&core, "chg_fix").await;
    let out = decide(&core, "chg_fix", rev.0, ProposalDecision::Reject)
        .await
        .unwrap();
    assert_eq!(out.status, ChangeStatus::Rejected);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
    let decisions = history(&core, true, None).await;
    assert_eq!(decisions.len(), 1);
    assert!(!waiting(&core).await.contains(&"chg_fix".to_string()));
    undo(&core, decisions[0].id.as_str()).await.unwrap();
    assert!(waiting(&core).await.contains(&"chg_fix".to_string()));
}
