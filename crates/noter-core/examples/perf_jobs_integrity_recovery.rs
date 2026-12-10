//! Perf scenario `jobs_integrity_recovery`: the corruption drill's start. A data folder with a
//! backup and one call that only exists in its per-call files has its database corrupted; the
//! core then opens (restores the backup, re-imports the call from its files) and answers
//! `app_snapshot`, which is the time to a working app. One thread and a fixed clock, so the
//! instruction count does not depend on scheduling or the time of day.

use std::path::Path;
use std::sync::Arc;

use noter_core::{Clock, Core, CoreDeps, EventEmitter};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::WindowLabel;
use noter_protocol::{NoArgs, TimestampMs};
use serde_json::Value;

const ROUNDS: usize = 5;

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> TimestampMs {
        TimestampMs(1_790_000_000_000)
    }
}

struct NoEvents;

impl EventEmitter for NoEvents {
    fn emit(&self, _event: &'static str, _payload: Value) {}
}

fn deps() -> CoreDeps {
    CoreDeps::new(Arc::new(FixedClock), Arc::new(NoEvents))
}

/// A migrated folder with a backup of its database and one call that is only in its files.
fn prepare(dir: &Path, runtime: &tokio::runtime::Runtime) {
    runtime.block_on(Core::open(dir, deps()).expect("first install").shutdown());
    let backups = dir.join("backups");
    std::fs::create_dir_all(&backups).expect("backups folder");
    std::fs::copy(
        dir.join("noter.db"),
        backups.join("noter-0000000000000001.db"),
    )
    .expect("backup");
    let call = dir.join("audio/call_lost");
    std::fs::create_dir_all(&call).expect("call folder");
    std::fs::write(
        call.join("transcript.jsonl"),
        r#"{"id":"seg_1","call_id":"call_lost","channel":"mic","t0_ms":0,"t1_ms":1500,"text":"We ship Friday","lang":"en","lang_p":0.9,"confidence":0.9,"state":"confirmed","pass":"live","corrections":[]}
"#,
    )
    .expect("transcript");
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.join(format!("noter.db{ext}")));
    }
    std::fs::write(dir.join("noter.db"), vec![0x5a; 8192]).expect("corrupt");
}

/// Runs `rounds` drills; returns the bytes of every serialized snapshot as a checksum.
fn drill(rounds: usize) -> usize {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let ctx = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    };
    let mut bytes = 0;
    for _ in 0..rounds {
        let dir = tempfile::tempdir().expect("temp data folder");
        prepare(dir.path(), &runtime);
        let core = Core::open(dir.path(), deps()).expect("recovers");
        let snapshot = runtime
            .block_on(core.app_snapshot(&ctx, NoArgs {}))
            .expect("app_snapshot");
        bytes += serde_json::to_string(&snapshot)
            .expect("snapshot serializes")
            .len();
        runtime.block_on(core.shutdown());
        std::hint::black_box(snapshot);
    }
    bytes
}

fn main() {
    println!("{}", drill(ROUNDS));
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_drill_restores_and_answers() {
        assert!(super::drill(1) > 0);
    }
}
