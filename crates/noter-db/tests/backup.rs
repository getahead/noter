//! FEATURE cpt-noter-feature-core-maintenance, verified backups and the integrity check
//! (`cpt-noter-algo-core-maintenance-verify`): a snapshot is checked before it counts, rotation
//! keeps only verified snapshots, and a failed verification never costs a good one.

use std::path::{Path, PathBuf};

use noter_db::{backup, Store, MIGRATIONS};
use noter_protocol::{CoreError, ErrorCode};

fn open(dir: &Path) -> Store {
    Store::open(&dir.join("noter.db"), &[MIGRATIONS]).expect("store opens")
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn bad(_: &Path) -> Result<(), CoreError> {
    Err(CoreError::new(
        ErrorCode::Internal,
        "snapshot failed its check",
    ))
}

#[test]
fn a_backup_is_a_verified_copy_named_by_time_and_openable() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let out = dir.path().join("backups");
    let made = backup::take(&store, &out, 1_000, 7, &backup::verify).unwrap();
    assert_eq!(names(&out), ["noter-0000000000001000.db"]);
    assert_eq!(made.kept, 1);
    // The copy opens as a database of its own, with the schema.
    let copy = Store::open(&out.join(&names(&out)[0]), &[MIGRATIONS]).unwrap();
    assert!(copy
        .read(|c| c.query_row("SELECT count(*) FROM changes", [], |r| r.get::<_, i64>(0)))
        .is_ok());
}

#[test]
fn rotation_keeps_the_newest_verified_backups_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let out = dir.path().join("backups");
    for t in [1, 2, 3, 4] {
        backup::take(&store, &out, t, 2, &backup::verify).unwrap();
    }
    assert_eq!(
        names(&out),
        ["noter-0000000000000003.db", "noter-0000000000000004.db"]
    );
}

#[test]
fn a_failed_verification_keeps_every_good_snapshot_and_leaves_no_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let out = dir.path().join("backups");
    backup::take(&store, &out, 1, 1, &backup::verify).unwrap();
    let err = backup::take(&store, &out, 2, 1, &bad).unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    // keep = 1 would have rotated the old one out had the new one counted.
    assert_eq!(names(&out), ["noter-0000000000000001.db"]);
}

#[test]
fn verify_rejects_a_file_that_is_not_a_database() {
    let dir = tempfile::tempdir().unwrap();
    let junk: PathBuf = dir.path().join("junk.db");
    std::fs::write(&junk, vec![7u8; 8192]).unwrap();
    assert!(backup::verify(&junk).is_err());
    assert!(backup::verify(&dir.path().join("missing.db")).is_err());
}

#[test]
fn the_integrity_check_passes_on_a_healthy_database() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    assert!(store.integrity_check().is_ok());
}
