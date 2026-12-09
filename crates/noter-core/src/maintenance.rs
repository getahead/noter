//! Maintenance runners on the scheduler (`cpt-noter-feature-core-maintenance`): the nightly
//! verified backup and the database integrity check. Their triggers and policy are the
//! scheduler's; storage does the work (`noter_db::backup`).

use std::sync::{Arc, Weak};

use noter_jobs::{BoxFuture, JobHandler, RunCtx, Stop};
use noter_protocol::model::{CountEntry, JobKind};
use noter_protocol::{internal, CoreError};

use crate::Core;

/// Where verified snapshots live, beside `noter.db`.
const BACKUPS: &str = "backups";

/// Left by a failed nightly check: the next start restores from the newest passing backup.
pub(crate) const INTEGRITY_FAILED: &str = "integrity-failed";

fn count(label: &str, n: u32) -> CountEntry {
    CountEntry {
        label: label.into(),
        n,
    }
}

/// Runs blocking storage work off the async runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, Stop> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Stop::Failed(internal(e)))?
        .map_err(Stop::Failed)
}

struct BackupJob(Weak<Core>);

impl JobHandler for BackupJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            ctx.checkpoint().await?;
            let kept = u32::from(lock_settings(&core).maintenance.backups_kept);
            let (store, dir, now) = (
                core.store.clone(),
                core.data_dir.join(BACKUPS),
                core.deps.clock.now().0,
            );
            // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-return
            let taken = blocking(move || {
                noter_db::backup::take(&store, &dir, now, kept, &noter_db::backup::verify)
            })
            .await?;
            ctx.commit_batch(
                vec![],
                vec![
                    count("backups kept", taken.kept),
                    count("rotated out", taken.removed),
                ],
                Some(0.9),
            )
            .await
            // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-return
        })
    }
}

fn lock_settings(core: &Core) -> noter_protocol::model::Settings {
    crate::lock(&core.settings).clone()
}

struct IntegrityJob(Weak<Core>);

impl JobHandler for IntegrityJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            ctx.checkpoint().await?;
            let store = core.store.clone();
            // The repair is recovery's, at the next start: a database in use is not swapped.
            let flag = core.data_dir.join(INTEGRITY_FAILED);
            blocking(move || {
                store.integrity_check().inspect_err(|_| {
                    let _ = std::fs::write(&flag, b"");
                })
            })
            .await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs
        .register(JobKind::Backup, Arc::new(BackupJob(Arc::downgrade(core))));
    core.jobs.register(
        JobKind::IntegrityCheck,
        Arc::new(IntegrityJob(Arc::downgrade(core))),
    );
}
