//! The media root (audio, models, engine I/O) can move while the core runs: call folders and
//! the engine's container follow it (G-5, the storage move's seam).

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use common_events::Events;
use std::sync::Arc;
use test_support::FixedClock;

use noter_core::{testing, Core, CoreDeps};
use noter_db::Insert;
use noter_engine_client::scripted::ScriptedEngine;
use noter_engine_client::EngineLauncher;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

const NOW: i64 = 1_792_137_600_000;

fn call(id: &str) -> Insert {
    let started = NOW - 40 * 86_400_000;
    Insert {
        table: "calls",
        values: vec![
            ("id", json!(id)),
            ("rev", json!(1)),
            ("started_at", json!(started)),
            ("ended_at", json!(Some(started + 3_000_000))),
            ("title", json!(format!("Call {id}"))),
            ("call_type", json!("planning")),
            ("status", json!("ready")),
            ("audio_not_stored", json!(false)),
            ("mode_used", json!("cloud_redacted")),
        ],
    }
}

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

#[tokio::test]
async fn after_the_media_root_moves_call_folders_and_the_engine_follow_it() {
    let data = tempfile::tempdir().unwrap();
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let engine = ScriptedEngine::new().with_container(first.path());
    let deps = CoreDeps {
        models_dir: Some(first.path().join("models")),
        engine: Arc::new(engine.clone()),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    let core = Core::open(data.path(), deps).unwrap();
    core.store().insert_batch(vec![call("moved")]).unwrap();
    testing::engine_ready(&core).await;
    assert_eq!(engine.launches(), 1);

    testing::set_media_root(&core, second.path().to_path_buf())
        .await
        .unwrap();

    assert_eq!(engine.container().as_deref(), Some(second.path()));
    testing::engine_ready(&core).await;
    assert_eq!(
        engine.launches(),
        2,
        "the engine restarted on the new folder"
    );
    let recording = second.path().join("audio/moved/mic.m4a");
    std::fs::create_dir_all(recording.parent().unwrap()).unwrap();
    std::fs::write(&recording, b"recording").unwrap();
    core.audio_delete(
        &ctx(),
        DeleteAudioArgs {
            call_ids: vec![CallId::new("moved")],
        },
    )
    .await
    .unwrap();
    assert!(
        !recording.exists(),
        "the call folder resolves under the new root"
    );
}
