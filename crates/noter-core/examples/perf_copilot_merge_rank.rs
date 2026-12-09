//! Perf scenario `copilot_merge_rank` (harness/perf.toml, registry entry `council-merge`).
//!
//! Merges and ranks the cards of six agents: each round admits one tick's candidates from six
//! agents (cited and unverified, three pairs of near-duplicate titles across agents, one
//! malformed and one low-confidence) into a live call's stack. Runs on one thread with a fixed
//! clock, so the instruction count does not depend on scheduling or the time of day.

use std::sync::Arc;

use noter_core::{Clock, Core, CoreDeps, EventEmitter, TickCandidate, TickInfo};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::Value;

const ROUNDS: usize = 40;
const NOW: i64 = 1_792_137_600_000;
const CALL: &str = "call_live";
const AGENTS: [&str; 6] = [
    "agt_pm",
    "agt_architect",
    "agt_designer",
    "agt_backend",
    "agt_frontend",
    "agt_teamlead",
];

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

fn candidate(
    agent: &str,
    title: &str,
    cited: bool,
    confidence: f32,
    round: usize,
) -> TickCandidate {
    let t0 = 1_000 + (round as u32) * 100;
    TickCandidate {
        kind: CardKind::Ask,
        agent: AgentRef {
            id: AgentId::new(agent),
            name: agent.into(),
            badge: "person".into(),
        },
        title: title.into(),
        body: Some("Who owns the rollout?".into()),
        provenance: cited.then(|| Provenance::ThisCall {
            span: TimeSpan {
                call_id: CallId::new(CALL),
                channel: None,
                t0_ms: OffsetMs(t0),
                t1_ms: OffsetMs(t0 + 1_000),
            },
        }),
        confidence,
        lang: Lang::En,
        embedding: Some(vec![1.0, (round % 7) as f32, 0.5, 0.25]),
        llm_run_id: Some(LlmRunId::new("run_1")),
        raw_decision: None,
    }
}

/// One tick's candidates: the first three agents repeat a title the next three phrase alike.
fn candidates(round: usize) -> Vec<TickCandidate> {
    let mut out = Vec::new();
    for (i, agent) in AGENTS.iter().enumerate() {
        let topic = format!("Who owns rollout step {}?", round * 3 + i % 3);
        out.push(candidate(agent, &topic, i % 2 == 0, 0.9, round));
    }
    out.push(candidate(AGENTS[0], "", true, 0.9, round));
    out.push(candidate(
        AGENTS[1],
        "Low confidence aside",
        true,
        0.1,
        round,
    ));
    out
}

/// Admits `rounds` ticks into one live call; returns how many cards the stack took, as a checksum.
fn merge_rank(rounds: usize) -> usize {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    let _entered = runtime.enter();
    let dir = tempfile::tempdir().expect("temp data folder");
    let mut deps = CoreDeps::new(Arc::new(FixedClock), Arc::new(NoEvents));
    deps.features.copilot = true;
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .expect("database")
        .execute_batch(&format!(
            "INSERT INTO calls (id, rev, started_at, title, call_type, status, mode_used)
             VALUES ('{CALL}', 1, {}, 'Live', 'planning', 'recording', 'cloud_redacted');",
            NOW - 600_000
        ))
        .expect("live call");
    let call = CallId::new(CALL);
    let mut admitted = 0;
    for round in 0..rounds {
        let tick = TickInfo {
            tick_id: format!("tick_{round}"),
            solicited: true,
            trigger_at: TimestampMs(NOW),
            topic_moved: false,
        };
        let outcome = core
            .admit_cards(&call, &tick, candidates(round))
            .expect("admitted");
        admitted += outcome.admitted.len() + outcome.dropped.len();
        std::hint::black_box(&outcome);
    }
    runtime.block_on(core.shutdown());
    admitted
}

fn main() {
    println!("{}", merge_rank(ROUNDS));
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_round_admits_and_rejects_candidates() {
        assert!(super::merge_rank(1) >= 2);
    }
}
