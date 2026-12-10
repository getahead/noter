//! FEATURE cpt-noter-feature-core-evidence-proposals (E-2): the evidence collection job. Open items
//! with a linked key are looked up through the user's own tools; an audit row precedes every
//! lookup; a missing tool never invents evidence; an unreachable tracker fails the run and keeps
//! what earlier batches committed.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/row.rs"]
mod common_row;
#[path = "common/test_support.rs"]
mod test_support;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use common_events::Events;
use common_row::row;
use noter_core::{
    Completion, Core, CoreDeps, EvidenceTool, EvidenceTools, Fact, ToolError, ToolFuture,
};
use noter_jobs::{Request, Trigger};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

const NOW: i64 = 1_792_137_600_000;
const ENDED: i64 = NOW - 3_000_000;

/// Scripted tools: what each key answers, and what the audit log held at each lookup.
#[derive(Default)]
struct Fake {
    present: Mutex<Vec<EvidenceTool>>,
    answers: Mutex<HashMap<String, Result<Vec<Fact>, ToolError>>>,
    /// (tool, key, audit lookup rows committed when the tool was called)
    calls: Mutex<Vec<(EvidenceTool, String, i64)>>,
    core: OnceLock<Arc<Core>>,
}

impl EvidenceTools for Fake {
    fn version(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<String>> {
        let there = self.present.lock().unwrap().contains(&tool);
        Box::pin(async move { there.then(|| "1.0.0".to_string()) })
    }

    fn lookup(
        &self,
        tool: EvidenceTool,
        key: &str,
    ) -> ToolFuture<'_, Result<Vec<Fact>, ToolError>> {
        let audited: i64 = self
            .core
            .get()
            .unwrap()
            .store()
            .read(|c| {
                c.query_row(
                    "SELECT count(*) FROM audit_log WHERE kind = 'lookup'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        self.calls
            .lock()
            .unwrap()
            .push((tool, key.to_string(), audited));
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .unwrap_or(Ok(vec![]));
        Box::pin(async move { answer })
    }
}

fn jira_done(key: &str) -> Fact {
    Fact {
        source: EvidenceSource::Jira,
        reference: key.into(),
        summary: format!("{key} moved to Done"),
        dated_at: TimestampMs(NOW - 1_000),
        confidence: ConfidenceLevel::High,
        completion: Completion::JiraDone,
        key: Some(key.into()),
    }
}

struct Rig {
    core: Arc<Core>,
    fake: Arc<Fake>,
    _dir: tempfile::TempDir,
}

async fn open(keys: &[&str], tools: &[EvidenceTool]) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::default());
    let deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), events);
    let core = Arc::new(Core::open(dir.path(), deps).unwrap());
    core.start_first_run();
    let fake = Arc::new(Fake::default());
    fake.present.lock().unwrap().extend_from_slice(tools);
    fake.core.set(core.clone()).ok();
    core.set_evidence_tools(fake.clone());
    let mut rows = vec![row(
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
    )];
    for (n, key) in keys.iter().enumerate() {
        rows.push(row(
            "items",
            &[
                ("id", json!(format!("itm_{n}"))),
                ("rev", json!(1)),
                ("call_id", json!("cal_1")),
                ("kind", json!("action_item")),
                ("text", json!(format!("Do {key}"))),
                ("lang", json!("en")),
                ("status", json!("open")),
                ("review_state", json!("accepted")),
                ("created_by", json!("llm")),
                (
                    "linked_issue_key",
                    json!(if key.is_empty() { None } else { Some(*key) }),
                ),
            ],
        ));
    }
    core.store().insert_batch(rows).unwrap();
    Rig {
        core,
        fake,
        _dir: dir,
    }
}

/// Runs the job once and waits for its run to end.
async fn collect(core: &Arc<Core>) -> JobRunRow {
    let id = core
        .scheduler()
        .trigger(Request::new(JobKind::EvidenceCollection, Trigger::OnDemand))
        .unwrap()
        .expect("a run is queued");
    for _ in 0..500 {
        let runs = core.scheduler().runs().unwrap();
        if let Some(run) = runs.into_iter().find(|r| r.id == id) {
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

fn status_of(core: &Core, id: &str) -> String {
    let id = id.to_string();
    core.store()
        .read(move |c| c.query_row("SELECT status FROM items WHERE id = ?", [id], |r| r.get(0)))
        .unwrap()
}

#[tokio::test]
async fn a_linked_done_issue_closes_the_item_and_an_audit_row_precedes_each_lookup() {
    let rig = open(
        &["VSTOR-1", "VSTOR-2", ""],
        &[EvidenceTool::Acli, EvidenceTool::Gh],
    )
    .await;
    rig.fake
        .answers
        .lock()
        .unwrap()
        .insert("VSTOR-1".into(), Ok(vec![jira_done("VSTOR-1")]));
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    assert_eq!(status_of(&rig.core, "itm_0"), "closed_by_evidence");
    assert_eq!(
        status_of(&rig.core, "itm_1"),
        "open",
        "nothing found, nothing invented"
    );
    assert_eq!(
        status_of(&rig.core, "itm_2"),
        "open",
        "no linked key, no lookup"
    );
    let calls = rig.fake.calls.lock().unwrap().clone();
    assert!(calls.iter().all(|(_, key, _)| !key.is_empty()));
    // The audit row of a lookup is committed before the tool is called.
    for (n, (_, _, audited)) in calls.iter().enumerate() {
        assert!(
            *audited > n as i64,
            "lookup {n} ran with {audited} audit rows"
        );
    }
    assert!(run.counts.iter().any(|c| c.label == "closed" && c.n == 1));
}

#[tokio::test]
async fn a_missing_tool_fails_the_run_without_inventing_evidence() {
    let rig = open(&["VSTOR-1"], &[]).await;
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Failed);
    assert_eq!(run.error, Some(ErrorCode::EvidenceToolMissing));
    assert!(rig.fake.calls.lock().unwrap().is_empty());
    let n: i64 = rig
        .core
        .store()
        .read(|c| c.query_row("SELECT count(*) FROM evidence", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn an_unreachable_tracker_fails_the_run_and_keeps_the_earlier_closure() {
    let rig = open(
        &["VSTOR-1", "VSTOR-2"],
        &[EvidenceTool::Acli, EvidenceTool::Gh],
    )
    .await;
    {
        let mut answers = rig.fake.answers.lock().unwrap();
        answers.insert("VSTOR-1".into(), Ok(vec![jira_done("VSTOR-1")]));
        answers.insert("VSTOR-2".into(), Err(ToolError::Unreachable));
    }
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Failed);
    assert_eq!(run.error, Some(ErrorCode::TrackerUnreachable));
    assert_eq!(status_of(&rig.core, "itm_0"), "closed_by_evidence");
    assert_eq!(status_of(&rig.core, "itm_1"), "open");
}

#[tokio::test]
async fn a_second_run_finds_nothing_new_and_makes_no_duplicates() {
    let rig = open(&["VSTOR-1"], &[EvidenceTool::Acli, EvidenceTool::Gh]).await;
    rig.fake
        .answers
        .lock()
        .unwrap()
        .insert("VSTOR-1".into(), Ok(vec![jira_done("VSTOR-1")]));
    collect(&rig.core).await;
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded);
    let n: i64 = rig
        .core
        .store()
        .read(|c| c.query_row("SELECT count(*) FROM evidence", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 1);
}

fn settings_ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

#[tokio::test]
async fn bitbucket_is_asked_too_when_it_is_enabled() {
    let rig = open(
        &["VSTOR-1"],
        &[EvidenceTool::Acli, EvidenceTool::Gh, EvidenceTool::Bkt],
    )
    .await;
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    let asked: Vec<_> = rig.fake.calls.lock().unwrap().iter().map(|c| c.0).collect();
    assert!(asked.contains(&EvidenceTool::Bkt), "{asked:?}");
}

#[tokio::test]
async fn a_bkt_that_is_not_installed_is_skipped_and_the_run_still_succeeds() {
    let rig = open(&["VSTOR-1"], &[EvidenceTool::Acli, EvidenceTool::Gh]).await;
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    assert!(rig
        .fake
        .calls
        .lock()
        .unwrap()
        .iter()
        .all(|c| c.0 != EvidenceTool::Bkt));
}

#[tokio::test]
async fn an_installed_bkt_is_left_alone_when_bitbucket_is_switched_off() {
    let rig = open(
        &["VSTOR-1"],
        &[EvidenceTool::Acli, EvidenceTool::Gh, EvidenceTool::Bkt],
    )
    .await;
    let mut evidence = noter_core::default_settings().evidence;
    evidence.bitbucket = false;
    let current = rig
        .core
        .settings_get(&settings_ctx(), NoArgs {})
        .await
        .unwrap();
    rig.core
        .settings_update(
            &settings_ctx(),
            SettingsUpdateArgs {
                rev: current.rev,
                section: SettingsSection::Evidence(evidence),
            },
        )
        .await
        .unwrap();
    let run = collect(&rig.core).await;
    assert_eq!(run.status, JobRunStatus::Succeeded, "{:?}", run.error);
    assert!(rig
        .fake
        .calls
        .lock()
        .unwrap()
        .iter()
        .all(|c| c.0 != EvidenceTool::Bkt));
}
