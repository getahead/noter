//! FEATURE cpt-noter-feature-core-evidence-proposals (E-5): `activity_get`, the Activity day view:
//! the local day's change log (one row per batch, grouped by run), the waiting proposals and the
//! failed runs that still need attention.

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
use noter_core::{BoxFuture, Core, CoreDeps, NativeServices};
use noter_db::Insert;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

/// 2026-10-16 08:00 UTC.
const NOW: i64 = 1_792_137_600_000;
const HOUR: i64 = 3_600_000;
const MINUTE: i64 = 60_000;
/// 2026-10-16 00:00 UTC.
const MIDNIGHT: i64 = NOW - 8 * HOUR;
const JOB: &str = "job_evidence_collection";

fn open(dir: &Path) -> Core {
    open_with(dir, |_| {})
}

fn open_with(dir: &Path, set: impl FnOnce(&mut CoreDeps)) -> Core {
    let mut deps = CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()));
    set(&mut deps);
    Core::open(dir, deps).expect("core opens")
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

async fn activity(core: &Core, day: Option<&str>, actor: ActorFilter) -> ActivityView {
    try_activity(core, day, actor).await.expect("activity")
}

async fn try_activity(
    core: &Core,
    day: Option<&str>,
    actor: ActorFilter,
) -> Result<ActivityView, CoreError> {
    core.activity_get(
        &main_window(),
        ActivityArgs {
            day: day.map(|d| LocalDate(d.into())),
            actor,
        },
    )
    .await
}

async fn counts(core: &Core) -> ProposalCounts {
    core.app_snapshot(&main_window(), NoArgs {})
        .await
        .unwrap()
        .proposals
}

/// A change row at `ts` by `actor`; a `batch` groups rows, `evidence` is a JSON id list.
fn change(
    id: &str,
    ts: i64,
    actor: &str,
    status: &str,
    batch: Option<&str>,
    evidence: &str,
) -> Insert {
    row(
        "changes",
        &[
            ("id", json!(id)),
            ("ts", json!(ts)),
            ("actor", json!(actor)),
            ("entity_type", json!("item")),
            ("entity_id", json!(format!("itm_{id}"))),
            ("summary", json!(format!("Summary of {id}"))),
            ("reason", json!("")),
            ("evidence_ids", json!(evidence)),
            ("status", json!(status)),
            ("batch_id", json!(batch)),
            (
                "proposal_kind",
                json!((status == "proposed").then_some("close_item")),
            ),
        ],
    )
}

fn run(id: &str, started: i64, finished: Option<i64>, status: &str) -> Insert {
    row(
        "job_runs",
        &[
            ("id", json!(id)),
            ("job_id", json!(JOB)),
            ("started_at", json!(started)),
            ("finished_at", json!(finished)),
            ("status", json!(status)),
            (
                "error_code",
                json!((status == "failed").then_some("tracker_unreachable")),
            ),
        ],
    )
}

fn seed_job(core: &Core) {
    core.store()
        .insert_batch(vec![row(
            "jobs",
            &[
                ("id", json!(JOB)),
                ("kind", json!("evidence_collection")),
                ("trigger", json!("hourly")),
            ],
        )])
        .unwrap();
}

fn ids(rows: &[ChangeRow]) -> Vec<&str> {
    rows.iter().map(|r| r.id.as_str()).collect()
}

fn sorted_ids(view: &ActivityView) -> Vec<String> {
    let mut v: Vec<_> = view
        .groups
        .iter()
        .flat_map(|g| &g.changes)
        .map(|c| c.id.as_str().to_string())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn an_omitted_day_is_today_and_an_empty_day_has_empty_collections() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let view = activity(&core, None, ActorFilter::All).await;
    assert_eq!(view.day, LocalDate("2026-10-16".into()));
    assert!(view.groups.is_empty() && view.proposals.is_empty() && view.needs_attention.is_empty());
}

#[tokio::test]
async fn a_bad_day_is_invalid_input() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    for day in ["yesterday", "2026-13-40", "2026-10-1"] {
        let error = try_activity(&core, Some(day), ActorFilter::All)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidInput, "{day}");
    }
}

#[tokio::test]
async fn the_day_runs_from_local_midnight_to_local_midnight() {
    struct ThreeHoursAhead;
    impl NativeServices for ThreeHoursAhead {
        fn permission(&self, _: PermissionKind) -> PermissionState {
            PermissionState::NotAsked
        }
        fn request_permission(&self, _: PermissionKind) -> BoxFuture<'_, PermissionState> {
            Box::pin(async { PermissionState::NotAsked })
        }
        fn environment(&self) -> EnvironmentReading {
            EnvironmentReading::default()
        }
        fn set_login_item(&self, _: bool) -> Result<(), CoreError> {
            Ok(())
        }
        fn utc_offset_minutes(&self, _: TimestampMs) -> i32 {
            180
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let core = open_with(dir.path(), |d| d.native = Arc::new(ThreeHoursAhead));
    // Local 16 Oct is 15 Oct 21:00 UTC up to 16 Oct 21:00 UTC.
    core.store()
        .insert_batch(vec![
            change("before", MIDNIGHT - 4 * HOUR, "you", "applied", None, "[]"),
            change("first", MIDNIGHT - 2 * HOUR, "you", "applied", None, "[]"),
            change("last", MIDNIGHT + 20 * HOUR, "you", "applied", None, "[]"),
            change("after", MIDNIGHT + 22 * HOUR, "you", "applied", None, "[]"),
        ])
        .unwrap();
    let view = activity(&core, Some("2026-10-16"), ActorFilter::All).await;
    assert_eq!(sorted_ids(&view), ["first", "last"]);
    // Today by the same clock is 11:00 local, still the 16th.
    assert_eq!(
        activity(&core, None, ActorFilter::All).await.day,
        LocalDate("2026-10-16".into())
    );
}

#[tokio::test]
async fn each_actor_filter_keeps_its_own_changes_and_user_changes_have_no_run() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    seed_job(&core);
    core.store()
        .insert_batch(vec![
            run("run_1", NOW - 3 * HOUR, Some(NOW - 2 * HOUR), "succeeded"),
            change("mine", NOW - 4 * HOUR, "you", "applied", None, "[]"),
            change(
                "jobs",
                NOW - 150 * MINUTE,
                &format!("job:{JOB}"),
                "applied",
                None,
                "[]",
            ),
            change("model", NOW - HOUR, "llm_run:llm_1", "applied", None, "[]"),
        ])
        .unwrap();
    let all = activity(&core, None, ActorFilter::All).await;
    assert_eq!(sorted_ids(&all), ["jobs", "mine", "model"]);
    assert_eq!(
        sorted_ids(&activity(&core, None, ActorFilter::You).await),
        ["mine"]
    );
    assert_eq!(
        sorted_ids(&activity(&core, None, ActorFilter::Jobs).await),
        ["jobs"]
    );
    assert_eq!(
        sorted_ids(&activity(&core, None, ActorFilter::Models).await),
        ["model"]
    );

    let user = all
        .groups
        .iter()
        .find(|g| g.run.is_none())
        .expect("user group");
    assert!(ids(&user.changes).contains(&"mine"));
    let job = all
        .groups
        .iter()
        .find(|g| g.run.is_some())
        .expect("run group");
    assert_eq!(ids(&job.changes), ["jobs"]);
}

#[tokio::test]
async fn job_changes_group_under_their_run_with_one_row_per_batch() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    seed_job(&core);
    let job = format!("job:{JOB}");
    core.store()
        .insert_batch(vec![
            run("run_1", NOW - 5 * HOUR, Some(NOW - 4 * HOUR), "succeeded"),
            run("run_2", NOW - 2 * HOUR, Some(NOW - HOUR), "succeeded"),
            change(
                "a1",
                NOW - 290 * MINUTE,
                &job,
                "applied",
                Some("bat_a"),
                "[]",
            ),
            change(
                "a2",
                NOW - 289 * MINUTE,
                &job,
                "applied",
                Some("bat_a"),
                "[]",
            ),
            change(
                "a3",
                NOW - 288 * MINUTE,
                &job,
                "applied",
                Some("bat_a"),
                "[]",
            ),
            change("b1", NOW - 90 * MINUTE, &job, "applied", None, "[]"),
        ])
        .unwrap();
    let view = activity(&core, None, ActorFilter::Jobs).await;
    assert_eq!(view.groups.len(), 2);
    // Newest run first.
    assert_eq!(
        view.groups[0].run.as_ref().unwrap().id,
        JobRunId::new("run_2")
    );
    assert_eq!((view.groups[0].changes.len(), view.groups[0].total), (1, 1));
    let batch = &view.groups[1];
    assert_eq!(batch.run.as_ref().unwrap().id, JobRunId::new("run_1"));
    // The batch is one row, the newest of its three; `total` counts the changes behind it.
    assert_eq!(ids(&batch.changes), ["a3"]);
    assert_eq!(batch.total, 3);
    assert_eq!(batch.changes[0].batch_id, Some(BatchId::new("bat_a")));
    assert_eq!(batch.changes[0].batch_size, 3);
}

#[tokio::test]
async fn an_undone_batch_stays_in_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    core.store()
        .insert_batch(vec![
            change("u1", NOW - 3 * HOUR, "you", "undone", Some("bat_u"), "[]"),
            change(
                "u2",
                NOW - 3 * HOUR + 1,
                "you",
                "undone",
                Some("bat_u"),
                "[]",
            ),
        ])
        .unwrap();
    let view = activity(&core, None, ActorFilter::You).await;
    let row = &view.groups[0].changes[0];
    assert_eq!((row.status, row.batch_size), (ChangeStatus::Undone, 2));
}

#[tokio::test]
async fn proposals_wait_outside_the_day_log_and_the_counts_agree_with_the_lists() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    seed_job(&core);
    core.store()
        .insert_batch(vec![
            change("p1", NOW - HOUR, "you", "proposed", None, "[]"),
            change("p2", NOW - 2 * HOUR, "you", "proposed", None, "[]"),
            change("done", NOW - 3 * HOUR, "you", "applied", None, "[]"),
            run("run_f", NOW - 4 * HOUR, Some(NOW - 4 * HOUR + 1), "failed"),
        ])
        .unwrap();
    core.proposals_changed();
    let view = activity(&core, None, ActorFilter::You).await;
    assert_eq!(ids(&view.groups[0].changes), ["done"]);
    assert_eq!(view.proposals.len(), 2);
    assert_eq!(view.needs_attention.len(), 1);
    assert_eq!(
        view.needs_attention[0].error,
        Some(ErrorCode::TrackerUnreachable)
    );
    // The sidebar counts come from the same rows, whatever the day and actor.
    let totals = counts(&core).await;
    assert_eq!(totals.waiting as usize, view.proposals.len());
    assert_eq!(totals.needs_attention as usize, view.needs_attention.len());
    let other = activity(&core, Some("2026-10-01"), ActorFilter::Models).await;
    assert_eq!((other.proposals.len(), other.needs_attention.len()), (2, 1));
    assert!(other.groups.is_empty());
}

#[tokio::test]
async fn a_later_successful_run_clears_the_warning() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    seed_job(&core);
    core.store()
        .insert_batch(vec![run(
            "run_f",
            NOW - 4 * HOUR,
            Some(NOW - 4 * HOUR),
            "failed",
        )])
        .unwrap();
    assert_eq!(
        activity(&core, None, ActorFilter::All)
            .await
            .needs_attention
            .len(),
        1
    );
    core.store()
        .insert_batch(vec![run(
            "run_ok",
            NOW - 3 * HOUR,
            Some(NOW - 3 * HOUR),
            "succeeded",
        )])
        .unwrap();
    assert!(activity(&core, None, ActorFilter::All)
        .await
        .needs_attention
        .is_empty());
}

#[tokio::test]
async fn a_change_carries_the_evidence_behind_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    core.store()
        .insert_batch(vec![
            row(
                "calls",
                &[
                    ("id", json!("cal_1")),
                    ("rev", json!(1)),
                    ("started_at", json!(NOW - 3 * HOUR)),
                    ("ended_at", json!(NOW - 2 * HOUR)),
                    ("title", json!("Call one")),
                    ("call_type", json!("planning")),
                    ("status", json!("ready")),
                    ("mode_used", json!("cloud_redacted")),
                ],
            ),
            row(
                "items",
                &[
                    ("id", json!("itm_close")),
                    ("rev", json!(1)),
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
                    ("item_id", json!("itm_close")),
                    ("source", json!("github")),
                    ("ref", json!("https://example.test/pr/448")),
                    ("summary", json!("PR #448 merged on 14 Oct")),
                    ("confidence", json!("medium")),
                    ("dated_at", json!(NOW - 5_000)),
                    ("collected_at", json!(NOW - 4_000)),
                ],
            ),
            change("close", NOW - HOUR, "you", "applied", None, r#"["evd_1"]"#),
            change("plain", NOW - 2 * HOUR, "you", "applied", None, "[]"),
        ])
        .unwrap();
    let view = activity(&core, None, ActorFilter::All).await;
    let rows = &view.groups[0].changes;
    let close = rows.iter().find(|c| c.id.as_str() == "close").unwrap();
    assert_eq!(close.evidence.len(), 1);
    assert_eq!(close.evidence[0].summary, "PR #448 merged on 14 Oct");
    assert_eq!(close.evidence[0].source, EvidenceSource::Github);
    assert!(rows
        .iter()
        .find(|c| c.id.as_str() == "plain")
        .unwrap()
        .evidence
        .is_empty());
}
