//! Perf scenario `copilot_tick_scripted` (harness/perf.toml, registry entry `copilot-tick`).
//!
//! One copilot tick end to end with the scripted runtime: a confirmed question line from the
//! scripted engine is a signal, the loop starts a tick, the council runs through the router, and
//! its card goes through the card half into the stack. Each round is one such tick. Runs on one
//! thread with tokio's clock paused and a fixed wall clock, so the instruction count does not
//! depend on scheduling or the time of day. The stage timeline is not recorded here.

use std::sync::Arc;
use std::time::Duration;

use noter_core::{
    testing, Adapters, Clock, Core, CoreDeps, EventEmitter, MemorySecrets, Scripted,
    ScriptedAccountCli, Secret, SecretStore,
};
use noter_engine_client::scripted::ScriptedEngine;
use noter_protocol::engine::{EngineEvent, EngineSegment, EngineSegmentState};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};

const ROUNDS: usize = 20;
const NOW: i64 = 1_793_404_800_000;
const CALL: &str = "call_live";

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> TimestampMs {
        TimestampMs(NOW)
    }
}

struct NoEvents;

impl EventEmitter for NoEvents {
    fn emit(&self, _event: &'static str, _payload: Value) {}
}

fn tick_line(round: usize) -> Value {
    json!({"on": "council-tick", "output": {"cards": [{
        "agent": "agt_pm", "kind": "ask", "title": format!("Who signs off scope {round}?"),
        "body": null, "source": "this_call", "evidence_segment_ids": ["trigger"],
        "evidence_chunk_ids": [], "jira_key": null, "confidence": 0.8,
        "reason": "asked now", "lang": "en"
    }]}})
}

fn question(engine: &ScriptedEngine, round: usize) {
    let t0 = (round as u32) * 5_000;
    let segment = EngineSegment {
        id: format!("eng_{t0}"),
        call_id: CallId::new(CALL),
        channel: AudioChannel::Sys,
        t0_ms: OffsetMs(t0),
        t1_ms: OffsetMs(t0 + 1_000),
        state: EngineSegmentState::Confirmed,
        lang: Lang::En,
        lang_p: 0.9,
        speaker_label: "spk_0".into(),
        text: format!("What is the deadline for release {round}?"),
        words_path: None,
        avg_logprob: -0.1,
        no_speech_p: 0.01,
        corrections: vec![],
        crosstalk_labels: vec![],
    };
    assert!(engine.inject(EngineEvent::Segment { segment }));
}

/// Runs `rounds` ticks on one live Planning call with the Product Manager agent in the council;
/// returns the cards shown plus the ticks sent, as a checksum.
fn tick_scripted(rounds: usize) -> usize {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime");
    let _entered = runtime.enter();
    let dir = tempfile::tempdir().expect("temp data folder");
    let secrets = Arc::new(MemorySecrets::default());
    secrets
        .set("anthropic", &Secret::new("test-api-key".into()))
        .expect("key");
    let engine = ScriptedEngine::new();
    let llm = Scripted::new();
    let deps = CoreDeps {
        engine: Arc::new(engine.clone()),
        llm: Adapters::scripted(&llm),
        secrets,
        account_cli: Arc::new(ScriptedAccountCli::new()),
        ..CoreDeps::new(Arc::new(FixedClock), Arc::new(NoEvents))
    };
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    let main = noter_protocol::ipc::CommandCtx {
        caller: noter_protocol::ipc::Caller::Window {
            label: WindowLabel::Main,
        },
    };
    let checksum = runtime.block_on(async {
        use noter_protocol::ipc::CoreApi;
        testing::refresh_accounts(&core).await;
        let planning = CallTypeId("planning".into());
        let mut view = core.agents_get(&main, NoArgs {}).await.expect("agents");
        view.agents.retain(|a| a.id.as_str() == "agt_pm");
        for a in &mut view.agents {
            a.enabled = true;
            a.call_types = vec![planning.clone()];
            a.runtime = RuntimeChoice::ClaudeApiKey;
        }
        view.council = vec![CouncilModeRow {
            call_type: planning,
            live: CouncilMode::Fused,
            post_call: CouncilMode::Off,
            agents: vec![AgentId::new("agt_pm")],
        }];
        noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
            .expect("database")
            .execute_batch("DELETE FROM agents; DELETE FROM council_modes;")
            .expect("empty registry");
        testing::seed_agents(&core, &view).expect("registry");
        testing::set_copilot_flag(&core, true);
        noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
            .expect("database")
            .execute_batch(&format!(
                "INSERT INTO calls (id, rev, started_at, title, call_type, status, mode_used)
                 VALUES ('{CALL}', 1, {NOW}, 'Planning', 'planning', 'recording', 'cloud_redacted');"
            ))
            .expect("live call");
        let mut capture = core
            .app_snapshot(
                &noter_protocol::ipc::CommandCtx {
                    caller: noter_protocol::ipc::Caller::Window {
                        label: WindowLabel::CallScreen,
                    },
                },
                NoArgs {},
            )
            .await
            .expect("snapshot")
            .capture;
        capture.phase = CapturePhase::Recording;
        capture.call_id = Some(CallId::new(CALL));
        capture.started_at = Some(TimestampMs(NOW));
        testing::seed_capture(&core, capture).await.expect("capture");
        testing::engine_ready(&core).await;
        for round in 0..rounds {
            llm.answer_next(tick_line(round)).expect("script");
            question(&engine, round);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let shown = core.visible_cards(&CallId::new(CALL)).expect("cards").len();
        shown + llm.received().iter().filter(|r| r.skill == "council-tick").count()
    });
    runtime.block_on(core.shutdown());
    checksum
}

fn main() {
    println!("{}", tick_scripted(ROUNDS));
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_round_sends_a_tick_and_shows_its_card() {
        assert!(super::tick_scripted(1) >= 2);
    }
}
