//! Verified backups (`cpt-noter-algo-core-maintenance-verify`): a consistent snapshot through
//! SQLite's online backup API on a read connection (the writer keeps working), checked with
//! `quick_check` before it counts, then rotation of verified snapshots only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use noter_protocol::{internal, CoreError, ErrorCode};
use rusqlite::{backup::Backup, Connection, OpenFlags};

use crate::Store;

/// What a backup left behind.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken {
    /// Verified snapshots on disk after rotation.
    pub kept: u32,
    /// Older snapshots rotated out.
    pub removed: u32,
}

fn io(e: std::io::Error) -> CoreError {
    if e.raw_os_error() == Some(28) {
        return CoreError::new(ErrorCode::DiskFull, "no space left for the backup");
    }
    internal(e)
}

/// `Ok` when `path` is a database whose `quick_check` passes.
// @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-backup
pub fn verify(path: &Path) -> Result<(), CoreError> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(internal)?;
    match conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)) {
        Ok(r) if r == "ok" => Ok(()),
        Ok(r) => Err(internal(format!("the snapshot failed its check: {r}"))),
        Err(e) => Err(internal(e)),
    }
}
// @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-backup

fn is_snapshot(name: &str) -> bool {
    name.strip_prefix("noter-")
        .and_then(|n| n.strip_suffix(".db"))
        .is_some_and(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn snapshots(dir: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(io)?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_str().is_some_and(is_snapshot))
        .map(|e| e.path())
        .collect();
    found.sort();
    Ok(found)
}

/// Snapshots the live database into `dir` as `noter-<stamp>.db`, verifies the copy with
/// `verify`, then keeps only the newest `keep` verified snapshots. A copy that fails
/// verification is deleted and earlier snapshots stay as they were.
pub fn take(
    store: &Store,
    dir: &Path,
    stamp: i64,
    keep: u32,
    verify: &dyn Fn(&Path) -> Result<(), CoreError>,
) -> Result<Taken, CoreError> {
    std::fs::create_dir_all(dir).map_err(io)?;
    let part = dir.join(format!("noter-{stamp:016}.db.part"));
    let _ = std::fs::remove_file(&part);
    // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-bad-backup
    let copied = copy(store, &part).and_then(|()| verify(&part));
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-bad-backup
    std::fs::rename(&part, dir.join(format!("noter-{stamp:016}.db"))).map_err(io)?;
    // @cpt-begin:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-rotate
    let all = snapshots(dir)?;
    let excess = all.len().saturating_sub(keep.max(1) as usize);
    for old in &all[..excess] {
        std::fs::remove_file(old).map_err(io)?;
    }
    // @cpt-end:cpt-noter-algo-core-maintenance-verify:p1:inst-verify-rotate
    Ok(Taken {
        kept: (all.len() - excess) as u32,
        removed: excess as u32,
    })
}

fn copy(store: &Store, to: &Path) -> Result<(), CoreError> {
    let mut dest = Connection::open(to).map_err(internal)?;
    store.read(|src| {
        // One step: the whole snapshot is a single consistent read.
        Backup::new(src, &mut dest)?.run_to_completion(i32::MAX, Duration::ZERO, None)
    })?;
    // The copy carries the source's WAL mode; a snapshot is one self-contained file.
    dest.pragma_update(None, "journal_mode", "DELETE")
        .map_err(internal)
}

/// What recovery restored.
#[derive(Debug, PartialEq, Eq)]
pub struct Recovered {
    /// The snapshot's file name in the backups folder.
    pub restored_from: String,
}

// @cpt-dod:cpt-noter-dod-core-maintenance-recovery:p1
/// Replaces the corrupt database at `db` with the newest snapshot in `dir` that passes
/// `verify`. The corrupt file (and its WAL) is kept beside it as `<db>.corrupt-<stamp>` and
/// every snapshot stays, so recovery never destroys its own sources. With no passing snapshot
/// nothing is touched and the error says so.
pub fn recover(db: &Path, dir: &Path, stamp: i64) -> Result<Recovered, CoreError> {
    // @cpt-begin:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-select
    let chosen = snapshots(dir)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .find(|s| verify(s).is_ok());
    // @cpt-end:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-select
    // @cpt-begin:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-no-backup
    let Some(chosen) = chosen else {
        return Err(internal(
            "no backup passes its check; the database was left as it is",
        ));
    };
    // @cpt-end:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-no-backup
    // @cpt-begin:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-restore
    let side = |suffix: &str| {
        let mut name = db.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let mut moved = vec![];
    for ext in ["", "-wal", "-shm"] {
        let from = side(ext);
        if from.exists() {
            let to = side(&format!(".corrupt-{stamp:016}{ext}"));
            std::fs::rename(&from, &to).map_err(io)?;
            moved.push((from, to));
        }
    }
    let staged = side(".restore");
    let restored = std::fs::copy(&chosen, &staged)
        .and_then(|_| std::fs::rename(&staged, db))
        .map_err(io);
    if let Err(e) = restored {
        let _ = std::fs::remove_file(&staged);
        for (from, to) in moved {
            let _ = std::fs::rename(to, from);
        }
        return Err(e);
    }
    // @cpt-end:cpt-noter-algo-core-maintenance-recover:p1:inst-recover-restore
    Ok(Recovered {
        restored_from: chosen
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

impl Store {
    /// `PRAGMA integrity_check` on the live database: `Ok`, or an error naming the first problem
    /// the check reports (page numbers, never record text).
    pub fn integrity_check(&self) -> Result<(), CoreError> {
        let first =
            self.read(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)))?;
        if first == "ok" {
            return Ok(());
        }
        Err(internal(format!("the integrity check failed: {first}")))
    }
}
