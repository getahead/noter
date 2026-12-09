//! App and model update verification (`cpt-noter-algo-core-maintenance-verify`): a new bundle
//! is staged beside the working one, checked and smoke-tested, and only then replaces it. A
//! failure at any step leaves the working version untouched.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Weak};

use noter_jobs::{BoxFuture, JobHandler, Request, RunCtx, Stop, Trigger};
use noter_protocol::model::JobKind;
use noter_protocol::{CoreError, ErrorCode};

use crate::allowed_download_url;
use crate::first_run::{BundleSpec, FetchError};
use crate::models::{inside_bundle, sha256_hex, write_error};
use crate::{lock, Core};

/// The bundle whose change needs the vector indexes rebuilt.
const EMBEDDING_BUNDLE: &str = "bge-m3";

struct UpdateJob(Weak<Core>, JobKind);

impl JobHandler for UpdateJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            match self.1 {
                JobKind::AppUpdate => core.check_app_update().await,
                _ => core.update_models(ctx).await,
            }
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    for kind in [JobKind::AppUpdate, JobKind::ModelUpdate] {
        let job = UpdateJob(Arc::downgrade(core), kind);
        core.jobs.register(kind, Arc::new(job));
    }
}

impl Core {
    async fn check_app_update(&self) -> Result<(), Stop> {
        // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-app
        self.deps.updater.check().await?;
        self.refresh_setup();
        Ok(())
        // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-app
    }

    async fn update_models(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        // A first-run download owns the folder while it runs; the next weekly run catches up.
        let Some((specs, dir)) = lock(&self.downloads).idle_target() else {
            return Ok(());
        };
        let mut embedding_changed = false;
        // Only bundles the user has downloaded: first run owns the rest.
        for spec in specs.iter().filter(|s| dir.join(&s.name).is_dir()) {
            ctx.checkpoint().await?;
            let (live, check) = (dir.join(&spec.name), spec.clone());
            // shortcut: every weekly run hashes the installed bundles (seconds per GB); keep a
            // per-bundle stamp if that shows up in the perf runs.
            let current = tokio::task::spawn_blocking(move || is_current(&check, &live))
                .await
                .unwrap_or(false);
            if current {
                continue;
            }
            // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-model
            let staged = dir.join(format!("{}.update", spec.name));
            let verified = self.stage(spec, &staged).await;
            // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-model
            // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-reject
            if let Err(e) = verified {
                let _ = std::fs::remove_dir_all(&staged);
                self.log(crate::object(serde_json::json!({
                    "level": "error", "module": "updates", "code": e.code, "id": spec.name,
                })));
                return Err(Stop::Failed(e));
            }
            // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-reject
            // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-promote
            promote(&staged, &dir.join(&spec.name)).map_err(|e| {
                let _ = std::fs::remove_dir_all(&staged);
                Stop::Failed(CoreError::new(write_error(&e).1, "the model swap failed"))
            })?;
            embedding_changed |= spec.name == EMBEDDING_BUNDLE;
            // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-promote
        }
        if embedding_changed {
            // shortcut: the rebuild only fills vector rows that are missing; clearing the old
            // model's vectors and re-embedding the chunks comes with the first embedding change
            // that ships (no embedding-model id is stored yet).
            if let Err(e) = self
                .jobs
                .trigger(Request::new(JobKind::IndexRebuild, Trigger::OnDemand))
            {
                return Err(Stop::Failed(e));
            }
        }
        Ok(())
    }

    /// Downloads the bundle into `staged`, checks every file's checksum, then the smoke test.
    async fn stage(&self, spec: &BundleSpec, staged: &Path) -> Result<(), CoreError> {
        let refused = |why: &'static str| CoreError::new(ErrorCode::Internal, why);
        if spec
            .files
            .iter()
            .any(|f| !allowed_download_url(&f.url) || !inside_bundle(&f.path))
        {
            return Err(refused("the model is off the download allow-list"));
        }
        let _ = std::fs::remove_dir_all(staged);
        for file in &spec.files {
            let path = staged.join(&file.path);
            let mut out = crate::util::private_dir(path.parent().unwrap_or(staged))
                .and_then(|()| std::fs::File::create(&path))
                .map_err(|e| CoreError::new(write_error(&e).1, "the model could not be written"))?;
            let mut write_failed = None;
            let fetched = {
                let sink = Box::new(|bytes: &[u8]| match out.write_all(bytes) {
                    Ok(()) => true,
                    Err(e) => {
                        write_failed = Some(e);
                        false
                    }
                });
                self.deps.models.fetch(file, 0, sink).await
            };
            if let Some(e) = write_failed {
                return Err(CoreError::new(
                    write_error(&e).1,
                    "the model could not be written",
                ));
            }
            fetched.map_err(|e| match e {
                FetchError::Offline => CoreError::new(ErrorCode::Offline, "no connection"),
                _ => refused("the model could not be fetched"),
            })?;
            drop(out);
            if sha256_hex(&path).ok().as_deref() != Some(file.sha256.as_str()) {
                return Err(CoreError::new(
                    ErrorCode::ChecksumFailed,
                    "the model update does not match the pinned checksum",
                ));
            }
        }
        self.deps.models.smoke_test(spec, staged).await
    }
}

/// Every file of the bundle is there with the pinned checksum.
fn is_current(spec: &BundleSpec, live: &Path) -> bool {
    spec.files.iter().all(|f| {
        inside_bundle(&f.path)
            && sha256_hex(&live.join(&f.path)).ok().as_deref() == Some(f.sha256.as_str())
    })
}

/// Swaps the verified bundle in; the old one is deleted only once the new one is in place.
fn promote(staged: &Path, live: &Path) -> std::io::Result<()> {
    let prev = live.with_file_name(format!(
        "{}.prev",
        live.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&prev);
    std::fs::rename(live, &prev)?;
    if let Err(e) = std::fs::rename(staged, live) {
        let _ = std::fs::rename(&prev, live);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&prev);
    Ok(())
}
