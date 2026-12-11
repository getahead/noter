//! Nightly retention (`cpt-noter-algo-core-maintenance-retention`): audio past the latest
//! retention setting, the live-segment copy seven days after a good archive pass, and metrics
//! past their retention. Every deletion is a content-free change that cannot be undone; the
//! per-call recovery files and the archive rows stay.

use std::sync::{Arc, Weak};

use noter_db::Logged;
use noter_jobs::{BoxFuture, JobHandler, RunCtx, Stop, BATCH_MAX};
use noter_protocol::model::{AudioRetention, CountEntry, JobKind};
use noter_protocol::{internal, CoreError};

use crate::Core;

const DAY_MS: i64 = 86_400_000;
/// The live copy of a transcript stays this long after its archive pass succeeded.
const LIVE_COPY_DAYS: i64 = 7;

// @cpt-dod:cpt-noter-dod-core-maintenance-retention-tests:p1
struct RetentionJob(Weak<Core>);

#[derive(Default)]
struct Totals {
    audio: u32,
    live: u32,
    metrics: u32,
    failed: u32,
}

impl Totals {
    fn counts(&self) -> Vec<CountEntry> {
        let entry = |label: &str, n| CountEntry {
            label: label.into(),
            n,
        };
        vec![
            entry("audio deleted", self.audio),
            entry("live copies deleted", self.live),
            entry("metrics deleted", self.metrics),
            entry("audio kept (file busy)", self.failed),
        ]
    }
}

impl JobHandler for RetentionJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            core.retain(ctx).await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::Retention,
        Arc::new(RetentionJob(Arc::downgrade(core))),
    );
}

impl Core {
    async fn retain(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        ctx.checkpoint().await?;
        let (audio_days, metric_days) = {
            let s = crate::lock(&self.settings);
            let audio = match s.audio.retention {
                AudioRetention::Days7 => Some(7),
                AudioRetention::Days30 => Some(30),
                AudioRetention::Days90 => Some(90),
                AudioRetention::Forever | AudioRetention::NeverStore => None,
            };
            (audio, i64::from(s.performance.retention_days))
        };
        let now = self.deps.clock.now().0;
        let mut totals = Totals::default();
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-batch
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-select
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-audio
        if let Some(days) = audio_days {
            // The same rule as `audio_delete_older`: older than the setting, never a live call.
            let cutoff = now - days * DAY_MS;
            let ids = self.ids(
                "SELECT id FROM calls
                 WHERE started_at < ?1 AND audio_deleted = 0 AND audio_not_stored = 0
                   AND status NOT IN ('recording', 'paused')
                 ORDER BY started_at, id",
                cutoff,
            )?;
            for batch in ids.chunks(BATCH_MAX) {
                ctx.checkpoint().await?;
                for id in batch {
                    let meta = ctx
                        .change_meta("Deleted audio past its retention")
                        .ok_or(Stop::Cancelled)?;
                    match self.remove_audio_of(id, meta) {
                        Ok(_) => totals.audio += 1,
                        // Not counted as removed; the next run tries again.
                        Err(_) => totals.failed += 1,
                    }
                }
                ctx.commit_batch(vec![], totals.counts(), None).await?;
            }
        }
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-audio
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-select
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-live
        let ids = self.ids(
            "SELECT c.id FROM calls c
             WHERE c.archive_status = 'done'
               AND EXISTS (SELECT 1 FROM segments s WHERE s.call_id = c.id AND s.pass = 'live')
               AND (SELECT max(r.finished_at) FROM job_runs r JOIN jobs j ON j.id = r.job_id
                    WHERE j.kind = 'archive_pass' AND r.subject = c.id AND r.status = 'succeeded') < ?1
             ORDER BY c.id",
            now - LIVE_COPY_DAYS * DAY_MS,
        )?;
        for batch in ids.chunks(BATCH_MAX) {
            ctx.checkpoint().await?;
            let meta = self.undoable_off(ctx)?;
            let batch = batch.to_vec();
            let done = self.store().write_with(meta, move |tx| {
                let mut logged = vec![];
                for id in &batch {
                    let n = tx
                        .execute(
                            "DELETE FROM segments WHERE call_id = ?1 AND pass = 'live'",
                            [id],
                        )
                        .map_err(internal)?;
                    logged.push(Logged {
                        entity_type: "call",
                        entity_id: id.clone(),
                        field: Some("live_segments".into()),
                        before: Some(n.to_string()),
                        after: Some("0".into()),
                        delta: None,
                    });
                }
                Ok((batch.len() as u32, logged))
            })?;
            totals.live += done.value;
            ctx.commit_batch(vec![], totals.counts(), None).await?;
        }
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-live
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-metrics
        let cutoff = now - metric_days * DAY_MS;
        loop {
            ctx.checkpoint().await?;
            let meta = self.undoable_off(ctx)?;
            let done = self.store().write_with(meta, move |tx| {
                let n = tx
                    .execute(
                        "DELETE FROM metrics WHERE id IN
                           (SELECT id FROM metrics WHERE ts < ?1 ORDER BY ts, id LIMIT ?2)",
                        (cutoff, BATCH_MAX as i64),
                    )
                    .map_err(internal)?;
                let logged = vec![Logged {
                    entity_type: "metrics",
                    entity_id: "retention".into(),
                    field: Some("rows".into()),
                    before: Some(n.to_string()),
                    after: Some("0".into()),
                    delta: None,
                }];
                Ok((n as u32, if n == 0 { vec![] } else { logged }))
            });
            // Nothing left to delete: the write reports no change and is refused.
            let n = match done {
                Ok(done) => done.value,
                Err(_) => 0,
            };
            if n == 0 {
                break;
            }
            totals.metrics += n;
            ctx.commit_batch(vec![], totals.counts(), None).await?;
        }
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-metrics
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-batch
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-files
        // Nothing above touches `transcript.jsonl`, `items.json` or `summary.md`: only audio
        // extensions are removed (`remove_audio_files`), and archive rows are never deleted.
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-files
        // @cpt-begin:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-return
        ctx.commit_batch(vec![], totals.counts(), Some(1.0)).await?;
        if totals.failed > 0 {
            return Err(Stop::Failed(internal(
                "audio of some calls could not be removed; the next run retries it",
            )));
        }
        Ok(())
        // @cpt-end:cpt-noter-algo-core-maintenance-retention:p1:inst-retention-return
    }

    fn ids(&self, sql: &'static str, cutoff: i64) -> Result<Vec<String>, CoreError> {
        self.store().read(move |c| {
            let mut stmt = c.prepare(sql)?;
            let rows = stmt.query_map([cutoff], |r| r.get::<_, String>(0))?;
            rows.collect()
        })
    }

    /// The run's change metadata for a deletion: content-free and not undoable.
    fn undoable_off(&self, ctx: &RunCtx) -> Result<noter_db::ChangeMeta, Stop> {
        let mut meta = ctx
            .change_meta("Deleted data past its retention")
            .ok_or(Stop::Cancelled)?;
        meta.undoable = false;
        Ok(meta)
    }
}
