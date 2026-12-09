//! The `metrics` and `metric_rollups` tables (DESIGN-core 3.7): what they accept, that a deleted
//! call takes its measurements with it, and that a roll-up group is one row per key.

use noter_db::{ChangeMeta, Insert, Mutation, Store};
use noter_protocol::model::Actor;
use serde_json::{json, Value};
#[path = "common/row.rs"]
mod common_row;
use common_row::row;

fn open(dir: &tempfile::TempDir) -> Store {
    Store::open(
        &dir.path().join("noter.db"),
        &[noter_db::MIGRATIONS, noter_core::MIGRATIONS],
    )
    .unwrap()
}

fn meta() -> ChangeMeta {
    ChangeMeta {
        actor: Actor::You,
        summary: "metrics".into(),
        reason: "metrics".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: true,
        surface: None,
    }
}

fn call(id: &str) -> Mutation {
    Mutation {
        entity_type: "call",
        table: "calls",
        id: id.into(),
        base_rev: None,
        bump_rev: true,
        values: vec![
            ("started_at", json!(1_792_137_600_000_i64)),
            ("title", json!("Planning")),
            ("call_type", json!("planning")),
            ("status", json!("recording")),
            ("mode_used", json!("cloud_redacted")),
        ],
    }
}

fn metric(id: &str, call_id: Option<&str>) -> Insert {
    row(
        "metrics",
        &[
            ("id", json!(id)),
            ("ts", json!(1_792_137_600_000_i64)),
            ("call_id", call_id.map_or(Value::Null, |c| json!(c))),
            ("name", json!("stage_ms")),
            ("stage", json!("signals")),
            ("component", json!("copilot")),
            ("value", json!(120.0)),
            ("unit", json!("ms")),
            ("tick_id", json!("tick_1")),
        ],
    )
}

fn count(store: &Store, sql: &str) -> i64 {
    let sql = sql.to_string();
    store
        .read(move |c| c.query_row(&sql, [], |r| r.get(0)))
        .unwrap()
}

#[test]
fn a_measurement_is_stored_and_goes_with_its_call() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    for id in ["call_1", "call_2"] {
        store.write(call(id), meta()).unwrap();
    }
    store
        .insert_batch(vec![
            metric("met_1", Some("call_1")),
            metric("met_2", Some("call_2")),
            // A machine sample belongs to no call.
            metric("met_3", None),
        ])
        .unwrap();
    store
        .delete("call", "calls", vec!["call_1".into()], meta())
        .unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM metrics"), 2);
    assert_eq!(
        count(
            &store,
            "SELECT count(*) FROM metrics WHERE call_id = 'call_1'"
        ),
        0
    );
}

#[test]
fn a_rollup_group_is_one_row_per_day_stage_component_and_agent() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let rollup = |p95: f64| {
        row(
            "metric_rollups",
            &[
                ("day", json!("2026-12-09")),
                ("name", json!("stage_ms")),
                ("stage", json!("first_token")),
                ("component", json!("copilot")),
                ("p50", json!(900.0)),
                ("p95", json!(p95)),
                ("count", json!(40)),
            ],
        )
    };
    store.insert_batch(vec![rollup(1400.0)]).unwrap();
    // The agent column is not NULL-able, so the same group cannot be written twice.
    assert!(store.insert_batch(vec![rollup(1500.0)]).is_err());
    assert_eq!(count(&store, "SELECT count(*) FROM metric_rollups"), 1);
}
