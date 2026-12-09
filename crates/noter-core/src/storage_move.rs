//! `storage_move` (core-credentials-privacy, storage flow): the media folders (`audio/`,
//! `models/`, `engine-io/`) move to a folder the user chose. `noter.db` and `logs/` stay in
//! Application Support. The job copies with a checkpoint per file, verifies the file set and
//! sizes, switches the media root under the capture lock (the path goes through the logged
//! settings writer), then deletes the old copy; a failure keeps the old path.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Weak};

use noter_jobs::{BoxFuture, JobHandler, Request, RunCtx, Stop, Trigger};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{Caller, CommandCtx};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

use crate::{internal, lock, object, Core, SaveKind};

/// What moves with the media root.
const MOVABLE: [&str; 3] = ["audio", "models", "engine-io"];
/// Folders under the home folder that sync to a cloud service.
const CLOUD: [&str; 3] = [
    "Library/Mobile Documents",
    "Library/CloudStorage",
    "Dropbox",
];
/// Files copied between two progress writes.
const PROGRESS_EVERY: usize = 25;

/// A path in a cloud-synced folder of `home`.
fn in_cloud_folder(path: &Path, home: &Path) -> bool {
    CLOUD.iter().any(|c| path.starts_with(home.join(c)))
}

/// `path` with symlinks resolved as far as it exists: the deepest existing ancestor is
/// canonicalized and the missing rest appended.
fn resolved(path: &Path) -> std::io::Result<PathBuf> {
    let mut rest = Vec::new();
    let mut head = path;
    loop {
        match head.canonicalize() {
            Ok(base) => return Ok(rest.iter().rev().fold(base, |p, c| p.join(c))),
            Err(e) => {
                let (Some(parent), Some(name)) = (head.parent(), head.file_name()) else {
                    return Err(e);
                };
                rest.push(name.to_owned());
                head = parent;
            }
        }
    }
}

fn refused(message: &str) -> CoreError {
    CoreError::new(ErrorCode::InvalidInput, message.to_string()).with_detail(
        ErrorDetail::Validation {
            field: "path".into(),
            rule: ValidationRule::InvalidFormat,
        },
    )
}

/// Every regular file under `root/<movable>`, as (path relative to `root`, size), sorted.
fn files_under(root: &Path) -> std::io::Result<Vec<(PathBuf, u64)>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, u64)>) -> std::io::Result<()> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        for entry in entries {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                walk(root, &entry.path(), out)?;
            } else if meta.is_file() {
                let path = entry.path();
                let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                out.push((rel, meta.len()));
            }
            // shortcut: symlinks and special files are not media and stay behind; upgrade if the
            // engine ever writes one.
        }
        Ok(())
    }
    let mut out = Vec::new();
    for m in MOVABLE {
        walk(root, &root.join(m), &mut out)?;
    }
    out.sort();
    Ok(out)
}

/// Whether `dir` holds anything.
fn non_empty(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => dir.exists(),
    }
}

/// Removes what a failed move put at `dst`: the movable folders it created, or the contents of
/// ones that already existed empty.
fn clean_destination(dst: &Path, existed: &[&str]) {
    for m in MOVABLE {
        let dir = dst.join(m);
        if existed.contains(&m) {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        } else {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

impl Core {
    // @cpt-dod:cpt-noter-dod-core-credentials-privacy-storage:p1
    /// `storage_move`: checks the destination and queues the job.
    pub(crate) async fn start_storage_move(
        &self,
        args: StorageMoveArgs,
    ) -> Result<JobAccepted, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-path
        let chosen = match args.path {
            Some(p) => PathBuf::from(p),
            None => self
                .deps
                .native_ops
                .save_panel("Noter", SaveKind::Folder)
                .await
                .ok_or_else(|| CoreError::new(ErrorCode::Cancelled, "no folder chosen"))?,
        };
        if !chosen.is_absolute() || chosen.components().any(|c| c == Component::ParentDir) {
            return Err(refused("choose a full folder path"));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cloud = |p: &Path| {
            home.as_deref().is_some_and(|h| {
                in_cloud_folder(p, h) || h.canonicalize().is_ok_and(|c| in_cloud_folder(p, &c))
            })
        };
        let cloud_error = || {
            CoreError::new(
                ErrorCode::StorageInCloudFolder,
                "a cloud-synced folder cannot hold the media",
            )
        };
        if cloud(&chosen) {
            return Err(cloud_error());
        }
        let dst = resolved(&chosen).map_err(|_| refused("that folder cannot be reached"))?;
        if cloud(&dst) {
            return Err(cloud_error());
        }
        if dst.exists() && !dst.is_dir() {
            return Err(refused("that is not a folder"));
        }
        let current = self.media_root();
        let current = current.canonicalize().unwrap_or(current);
        // Onto the root itself, or into a folder being moved, the copy would feed on itself.
        if dst == current || MOVABLE.iter().any(|m| dst.starts_with(current.join(m))) {
            return Err(refused("the media already live there"));
        }
        if MOVABLE.iter().any(|m| non_empty(&dst.join(m))) {
            return Err(refused(
                "that folder already holds audio, models or engine files",
            ));
        }
        // @cpt-end:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-path
        // @cpt-begin:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-job
        let mut req = Request::new(JobKind::StorageMove, Trigger::OnDemand);
        req.subject = Some(dst.display().to_string());
        let queued = self.in_runtime(|| self.jobs.trigger(req))?;
        queued
            .map(|job_run_id| JobAccepted { job_run_id })
            .ok_or_else(|| internal("the move could not be queued"))
        // @cpt-end:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-job
    }

    /// The `StorageMove` job: copy and verify, switch, then clean up; any failure puts the
    /// destination back as it was.
    async fn storage_move_job(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        let dst = PathBuf::from(
            ctx.subject()
                .ok_or_else(|| Stop::Failed(internal("a move names its destination")))?,
        );
        let src = self.media_root();
        let made_dst = !dst.exists();
        let existed: Vec<&str> = MOVABLE
            .into_iter()
            .filter(|m| dst.join(m).exists())
            .collect();
        let result = self.copy_and_switch(ctx, &src, &dst).await;
        // @cpt-begin:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-failure
        if result.is_err() {
            let d = dst.clone();
            let _ = tokio::task::spawn_blocking(move || {
                clean_destination(&d, &existed);
                if made_dst {
                    let _ = std::fs::remove_dir(&d);
                }
            })
            .await;
        }
        // @cpt-end:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-failure
        result
    }

    async fn copy_and_switch(&self, ctx: &mut RunCtx, src: &Path, dst: &Path) -> Result<(), Stop> {
        let fail =
            |e: std::io::Error| Stop::Failed(internal(format!("storage move: {}", e.kind())));
        let stopped = || Stop::Failed(internal("storage move stopped"));
        let listed = {
            let s = src.to_path_buf();
            tokio::task::spawn_blocking(move || files_under(&s))
                .await
                .map_err(|_| stopped())?
                .map_err(fail)?
        };
        // @cpt-begin:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-idle
        // The scheduler holds the run while a call is live; a checkpoint before each file keeps
        // the copy off a live capture and lets a cancel stop it.
        for (n, (rel, _)) in listed.iter().enumerate() {
            ctx.checkpoint().await?;
            let (from, to) = (src.join(rel), dst.join(rel));
            tokio::task::spawn_blocking(move || {
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(from, to).map(drop)
            })
            .await
            .map_err(|_| stopped())?
            .map_err(fail)?;
            if n % PROGRESS_EVERY == PROGRESS_EVERY - 1 {
                let done = (n + 1) as f32 / listed.len() as f32;
                ctx.commit_batch(vec![], vec![], Some(done * 0.9)).await?;
            }
        }
        // @cpt-end:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-idle
        let copied = {
            let d = dst.to_path_buf();
            tokio::task::spawn_blocking(move || files_under(&d))
                .await
                .map_err(|_| stopped())?
                .map_err(fail)?
        };
        if copied != listed {
            return Err(Stop::Failed(internal(
                "the copy does not match the original",
            )));
        }
        ctx.commit_batch(vec![], vec![], Some(0.95)).await?;
        // @cpt-begin:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-switch
        let _capture = loop {
            ctx.checkpoint().await?;
            let capture = self.capture.lock().await;
            if !self.capture_guard.borrow().live {
                break capture;
            }
        };
        self.set_media_root(dst.to_path_buf())
            .await
            .map_err(Stop::Failed)?;
        let wrote = {
            let mut settings = lock(&self.settings);
            let mut general = settings.general.clone();
            general.storage_path = dst.display().to_string();
            general.storage_in_cloud_folder = false;
            let section = SettingsSection::General(general);
            let at = CommandCtx {
                caller: Caller::Window {
                    label: WindowLabel::Settings,
                },
            };
            self.write_section(&at, &settings, &section, None, "storage_move")
                .map(|rev| self.settings_written(&mut settings, section, rev))
        };
        if let Err(e) = wrote {
            // The path did not switch: the media root goes back with it.
            let _ = self.set_media_root(src.to_path_buf()).await;
            return Err(Stop::Failed(e));
        }
        // @cpt-end:cpt-noter-flow-core-credentials-privacy-storage:p1:inst-storage-switch
        let old = src.to_path_buf();
        let removed = tokio::task::spawn_blocking(move || {
            MOVABLE
                .iter()
                .all(|m| match std::fs::remove_dir_all(old.join(m)) {
                    Ok(()) => true,
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                })
        })
        .await
        .unwrap_or(false);
        if !removed {
            self.log(object(json!({
                "level": "warn", "module": "storage", "code": "old_copy_left"
            })));
        }
        Ok(())
    }
}

/// The scheduler's handler for the `StorageMove` job.
struct MoveJob(Weak<Core>);

impl JobHandler for MoveJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            core.storage_move_job(ctx).await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::StorageMove,
        Arc::new(MoveJob(Arc::downgrade(core))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_folders_are_matched_under_the_home_folder_only() {
        let home = Path::new("/Users/ann");
        assert!(in_cloud_folder(Path::new("/Users/ann/Dropbox/Noter"), home));
        assert!(in_cloud_folder(
            Path::new("/Users/ann/Library/Mobile Documents/x"),
            home
        ));
        assert!(!in_cloud_folder(Path::new("/Users/ann/Documents"), home));
        assert!(!in_cloud_folder(Path::new("/Volumes/Dropbox"), home));
    }

    #[test]
    fn a_missing_destination_resolves_through_its_existing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let target = resolved(&dir.path().join("a/b")).unwrap();
        assert_eq!(target, base.join("a/b"));
    }
}
