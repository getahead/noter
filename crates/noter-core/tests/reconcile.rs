//! FEATURE cpt-noter-feature-core-maintenance, `cpt-noter-algo-core-maintenance-reconcile`:
//! the terms reconciliation proposes the glossary term for earlier items that still use one of
//! its variants, and never rewrites text, a user edit or a decided proposal.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/row.rs"]
mod common_row;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common_events::Events;
use common_row::row;
use noter_core::{Core, CoreDeps};
use noter_db::Insert;
use noter_jobs::{Request, Trigger};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

const NOW: i64 = 1_792_137_600_000;

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

async fn open(dir: &Path) -> Arc<Core> {
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    let core = Arc::new(Core::open(dir, deps).expect("core opens"));
    core.start_first_run();
    tokio::time::sleep(Duration::from_millis(10)).await;
    core
}

fn item(id: &str, text: &str, edited_from: Option<&str>) -> Insert {
    item_linked(id, text, edited_from, None)
}

fn item_linked(id: &str, text: &str, edited_from: Option<&str>, key: Option<&str>) -> Insert {
    row(
        "items",
        &[
            ("id", json!(id)),
            ("rev", json!(1)),
            ("call_id", json!("cal_1")),
            ("kind", json!("action_item")),
            ("text", json!(text)),
            ("generated_text", json!(edited_from)),
            ("linked_issue_key", json!(key)),
            ("lang", json!("en")),
            ("status", json!("open")),
            ("review_state", json!("accepted")),
            ("created_by", json!("llm")),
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
                    ("mode_used", json!("local_only")),
                ],
            ),
            row(
                "glossary",
                &[
                    ("id", json!("gls_ostor")),
                    ("term", json!("ostor")),
                    ("variants_latin", json!("[]")),
                    ("variants_cyrillic", json!("[\"остор\"]")),
                    ("spoken_forms", json!("[\"o-store\"]")),
                    ("always_apply", json!(0)),
                    ("rev", json!(1)),
                ],
            ),
            item("itm_1", "the o-store plan", None),
            item("itm_2", "O-Store sizing and остор limits", None),
            item("itm_3", "our storage budget", None),
            // The user rewrote this one: it is theirs, so nothing is proposed for it.
            item("itm_4", "o-store notes", Some("o-store notes (generated)")),
        ])
        .unwrap();
}

async fn run(core: &Core) -> JobRunRow {
    run_kind(core, JobKind::ReconcileTerms).await
}

async fn run_kind(core: &Core, kind: JobKind) -> JobRunRow {
    let id = core
        .scheduler()
        .trigger(Request::new(kind, Trigger::OnDemand))
        .unwrap()
        .expect("queued");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = core
                .scheduler()
                .runs()
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap();
            if !matches!(row.status, JobRunStatus::Running | JobRunStatus::Queued) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends")
}

async fn proposals(core: &Core) -> Vec<ProposalRow> {
    core.proposals_list(
        &main_window(),
        ProposalsListArgs {
            kinds: vec![],
            page: PageRequest::default(),
        },
    )
    .await
    .unwrap()
    .rows
}

fn text_of(core: &Core, id: &'static str) -> String {
    core.store()
        .read(move |c| c.query_row("SELECT text FROM items WHERE id = ?1", [id], |r| r.get(0)))
        .unwrap()
}

// @cpt-algo:cpt-noter-algo-core-maintenance-reconcile:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn earlier_items_using_a_term_variant_come_back_as_one_proposal_and_no_text_changes() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    seed(&core);
    let row = run(&core).await;
    assert_eq!(row.status, JobRunStatus::Succeeded);
    let found = proposals(&core).await;
    assert_eq!(found.len(), 1, "one batch for the term: {found:?}");
    assert_eq!(found[0].kind, ProposalKind::ApplyTerm);
    assert_eq!(found[0].term.as_deref(), Some("ostor"));
    // The term row and the two items that use a variant; the edited item and the unrelated
    // one are not in it.
    assert_eq!(found[0].count, 3);
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
    assert_eq!(text_of(&core, "itm_2"), "O-Store sizing and остор limits");
    assert_eq!(text_of(&core, "itm_4"), "o-store notes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_run_proposes_nothing_new_and_a_rejected_proposal_stays_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    seed(&core);
    run(&core).await;
    run(&core).await;
    let found = proposals(&core).await;
    assert_eq!(found.len(), 1, "the same candidates are not proposed twice");
    core.proposal_decide(
        &main_window(),
        ProposalDecideArgs {
            proposal_id: found[0].id.clone(),
            rev: found[0].rev,
            decision: ProposalDecision::Reject,
        },
    )
    .await
    .unwrap();
    run(&core).await;
    assert!(
        proposals(&core).await.is_empty(),
        "a rejected one is not proposed again"
    );
}

fn call_row() -> Insert {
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
            ("mode_used", json!("local_only")),
        ],
    )
}

fn linked_of(core: &Core, id: &'static str) -> Option<String> {
    core.store()
        .read(move |c| {
            c.query_row(
                "SELECT linked_issue_key FROM items WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
        })
        .unwrap()
}

// @cpt-algo:cpt-noter-algo-core-maintenance-reconcile:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn items_that_name_a_known_jira_key_without_a_link_come_back_as_one_proposal_per_key() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![
            call_row(),
            // OST is a project the user already links items to.
            item_linked("itm_known", "Old work", None, Some("OST-5")),
            item("itm_a", "Fix the login bug, see OST-12", None),
            item("itm_b", "OST-12 again, with the rollout", None),
            // ISO is no project the user links to, so ISO-27001 is not a reference.
            item("itm_c", "Discuss ISO-27001", None),
            // The user linked this one to another issue: it stays theirs.
            item_linked("itm_d", "OST-99 follow-up", None, Some("OST-7")),
        ])
        .unwrap();
    assert_eq!(run(&core).await.status, JobRunStatus::Succeeded);
    let found = core
        .proposals_list(
            &main_window(),
            ProposalsListArgs {
                kinds: vec![ProposalKind::RelinkReference],
                page: PageRequest::default(),
            },
        )
        .await
        .unwrap()
        .rows;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].count, 2);
    assert_eq!(linked_of(&core, "itm_a"), None, "nothing is applied");
    assert_eq!(linked_of(&core, "itm_d").as_deref(), Some("OST-7"));
    run(&core).await;
    let again = core
        .proposals_list(
            &main_window(),
            ProposalsListArgs {
                kinds: vec![ProposalKind::RelinkReference],
                page: PageRequest::default(),
            },
        )
        .await
        .unwrap()
        .rows;
    assert_eq!(again.len(), 1, "the same key is not proposed twice");
}

fn glossary_rev(core: &Core) -> i64 {
    core.store()
        .read(|c| {
            c.query_row("SELECT rev FROM glossary WHERE id = 'gls_ostor'", [], |r| {
                r.get(0)
            })
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepting_a_term_proposal_applies_it_and_bumps_the_rev_and_it_undoes_as_a_batch() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    seed(&core);
    run(&core).await;
    let found = proposals(&core).await;
    assert_eq!(glossary_rev(&core), 1);
    core.proposal_decide(
        &main_window(),
        ProposalDecideArgs {
            proposal_id: found[0].id.clone(),
            rev: found[0].rev,
            decision: ProposalDecision::Accept,
        },
    )
    .await
    .unwrap();
    assert_eq!(text_of(&core, "itm_1"), "the ostor plan");
    assert_eq!(text_of(&core, "itm_2"), "ostor sizing and ostor limits");
    assert_eq!(
        text_of(&core, "itm_4"),
        "o-store notes",
        "the user's item is untouched"
    );
    assert_eq!(
        glossary_rev(&core),
        2,
        "the no-op head row moves the term's rev"
    );
    core.change_undo(
        &main_window(),
        UndoArgs {
            target: UndoTarget::Batch {
                batch_id: found[0].batch_id.clone().expect("a batch"),
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(text_of(&core, "itm_1"), "the o-store plan");
}

// @cpt-algo:cpt-noter-algo-core-maintenance-reconcile:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn re_derive_rebuilds_the_chunks_of_every_call_from_its_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path()).await;
    core.store()
        .insert_batch(vec![
            call_row(),
            row(
                "segments",
                &[
                    ("id", json!("seg_1")),
                    ("call_id", json!("cal_1")),
                    ("channel", json!("mic")),
                    ("t0_ms", json!(0)),
                    ("t1_ms", json!(2000)),
                    ("text", json!("We ship on Friday")),
                    ("text_norm", json!("we ship on friday")),
                    ("pass", json!("live")),
                ],
            ),
        ])
        .unwrap();
    let chunks = |core: &Core| -> i64 {
        core.store()
            .read(|c| {
                c.query_row(
                    "SELECT count(*) FROM chunks WHERE call_id = 'cal_1'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap()
    };
    assert_eq!(chunks(&core), 0);
    let row = run_kind(&core, JobKind::ReDerive).await;
    assert_eq!(row.status, JobRunStatus::Succeeded);
    assert!(chunks(&core) > 0, "the transcript is chunked again");
    assert!(row
        .counts
        .iter()
        .any(|c| c.label == "calls re-chunked" && c.n == 1));
}
