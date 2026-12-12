//! noter-db: one SQLite file, one writer task, a read-only pool, numbered migrations and the
//! change-log write path. The only crate that touches SQLite (`just arch`).
//!
//! Callers read with plain SQL through `rusqlite` (re-exported) and write only through
//! [`Store::write`] / [`Store::write_batch`] / [`Store::write_with`], which commit each row with
//! its `changes` row, [`Store::insert_batch`] for capture data (no change row) and
//! [`Store::delete`] (one content-free change row per record). [`Store::reverse`] undoes and
//! redoes logged changes.

// @cpt-component:cpt-noter-component-core-storage:p1
// @cpt-component:cpt-noter-component-core-changelog:p1
// @cpt-principle:cpt-noter-principle-core-single-writer:p1

pub mod backup;
mod change;
mod external_grants;
mod keyword;
mod migrate;
mod replay;

use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use noter_protocol::CoreError;
use rusqlite::{Connection, ErrorCode as SqliteCode, OpenFlags};

pub use change::{
    apply_mutation, log_change, to_sql, ChangeMeta, Custom, Insert, Logged, Mutation, Written,
};
pub use external_grants::active_grant;
pub use migrate::{Migration, MIGRATIONS};
pub use replay::{call_tags_text, redoable, replayable, Direction, Handle, Reversed};
pub use rusqlite;

/// Read-only connections opened with the store; more are opened when all are busy.
const READERS: usize = 2;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// `~/Library/Application Support/Noter/noter.db`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support/Noter/noter.db"))
}

/// Store lifecycle (closed → opening → migrating → ready → shutting_down → closed, or failed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreState {
    Closed,
    Opening,
    Migrating,
    Ready,
    Failed,
    ShuttingDown,
}

impl StoreState {
    // @cpt-state:cpt-noter-state-core-storage-lifecycle:p1
    fn advance(&mut self, next: StoreState) {
        use StoreState::*;
        let allowed = matches!(
            (*self, next),
            (Closed, Opening)
                | (Opening, Migrating)
                | (Opening, Failed)
                | (Migrating, Ready)
                | (Migrating, Failed)
                | (Ready, ShuttingDown)
                | (ShuttingDown, Closed)
        );
        debug_assert!(allowed, "store state {self:?} cannot become {next:?}");
        *self = next;
    }
}

/// Why the store did not open. In every case nothing was written and no writes are accepted.
#[derive(Debug)]
pub enum OpenError {
    Io(std::io::Error),
    /// The file is not a database or `PRAGMA quick_check` failed; carries the check's result, never record text.
    Corrupt(String),
    /// The file has a migration this binary does not know: it belongs to a newer app version.
    SchemaAhead {
        owner: String,
        version: u32,
    },
    /// The migration rolled back; the database stays at the previous version.
    Migration {
        owner: &'static str,
        version: u32,
        message: String,
    },
    /// The migration lists given to `open` are duplicated or out of order.
    InvalidMigrations(String),
    Sqlite(rusqlite::Error),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cannot create the database file: {e}"),
            Self::Corrupt(check) => write!(f, "the database failed its quick check: {check}"),
            Self::SchemaAhead { owner, version } => {
                write!(
                    f,
                    "the database has {owner} migration {version}, newer than this app"
                )
            }
            Self::Migration {
                owner,
                version,
                message,
            } => write!(f, "{owner} migration {version} failed: {message}"),
            Self::InvalidMigrations(why) => f.write_str(why),
            Self::Sqlite(e) => write!(f, "cannot open the database: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<std::io::Error> for OpenError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

pub type WriterCheck = Arc<dyn Fn(&Connection) -> Result<(), CoreError> + Send + Sync>;

thread_local! {
    static WRITER_CHECK: std::cell::RefCell<Option<WriterCheck>> = const { std::cell::RefCell::new(None) };
}

/// Make writes submitted by this poll conditional on a check run on the single writer.
pub fn with_writer_check<T>(check: WriterCheck, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<WriterCheck>);

    impl Drop for Reset {
        fn drop(&mut self) {
            WRITER_CHECK.with(|slot| {
                slot.replace(self.0.take());
            });
        }
    }

    let _reset = Reset(WRITER_CHECK.with(|slot| slot.replace(Some(check))));
    run()
}

/// The open database: the writer task owns the only read-write connection.
pub struct Store {
    path: PathBuf,
    state: Mutex<StoreState>,
    queue: Mutex<Option<mpsc::Sender<Job>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    readers: Mutex<Vec<Connection>>,
}

impl Store {
    /// Open (or create) the database at `path` and bring it to the newest schema of `migrations`
    /// (one list per crate that owns tables, `MIGRATIONS` first).
    // @cpt-flow:cpt-noter-flow-core-storage-open:p1
    // @cpt-dod:cpt-noter-dod-core-storage-single-writer:p1
    pub fn open(path: &Path, migrations: &[&[Migration]]) -> Result<Store, OpenError> {
        let mut state = StoreState::Closed;
        // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-open
        state.advance(StoreState::Opening);
        // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-open
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-resolve-path
        create_private(path)?;
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-resolve-path
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-open-writer
        let mut conn = open_writer(path).map_err(sqlite_err)?;
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-open-writer
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-quick-check
        let check = conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0));
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-quick-check
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-if-corrupt
        if check.as_deref() != Ok("ok") {
            // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-return-corrupt
            // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-corrupt
            state.advance(StoreState::Failed);
            // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-corrupt
            return Err(OpenError::Corrupt(check.unwrap_or_else(|e| e.to_string())));
            // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-return-corrupt
        }
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-if-corrupt
        // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-migrate
        state.advance(StoreState::Migrating);
        // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-migrate
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-run-migrations
        let migrated = migrate::run(&mut conn, migrations);
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-run-migrations
        if let Err(e) = migrated {
            // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-migrate-fail
            state.advance(StoreState::Failed);
            // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-migrate-fail
            return Err(e);
        }
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-start-writer
        let readers = (0..READERS)
            .map(|_| open_reader(path))
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;
        let (queue, jobs) = mpsc::channel::<Job>();
        let writer = std::thread::Builder::new()
            .name("noter-db-writer".into())
            .spawn(move || writer_task(conn, jobs))?;
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-start-writer
        // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-ready
        state.advance(StoreState::Ready);
        // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-ready
        // @cpt-begin:cpt-noter-flow-core-storage-open:p1:inst-return-ready
        Ok(Store {
            path: path.to_owned(),
            state: Mutex::new(state),
            queue: Mutex::new(Some(queue)),
            writer: Mutex::new(Some(writer)),
            readers: Mutex::new(readers),
        })
        // @cpt-end:cpt-noter-flow-core-storage-open:p1:inst-return-ready
    }

    pub fn state(&self) -> StoreState {
        *lock(&self.state)
    }

    /// Stamps every change row the writer logs from now on with `now` (ms) instead of the wall
    /// clock: the core passes its own clock, so a fixed clock (tests, the harness's fixture day)
    /// sees its changes on its own day (#1577).
    pub fn set_clock(
        &self,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Result<(), CoreError> {
        self.on_writer(move |conn| register_clock(conn, now).map_err(internal))
    }

    /// Read on a pooled read-only connection (read models).
    // @cpt-algo:cpt-noter-algo-core-storage-snapshot-read:p2
    pub fn read<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, CoreError> {
        if self.state() != StoreState::Ready {
            return Err(internal("the store is not open"));
        }
        // @cpt-begin:cpt-noter-algo-core-storage-snapshot-read:p2:inst-read-pool
        let conn = match lock(&self.readers).pop() {
            Some(conn) => conn,
            None => open_reader(&self.path).map_err(internal)?,
        };
        let result = f(&conn).map_err(internal);
        lock(&self.readers).push(conn);
        // @cpt-end:cpt-noter-algo-core-storage-snapshot-read:p2:inst-read-pool
        // @cpt-begin:cpt-noter-algo-core-storage-snapshot-read:p2:inst-return-read
        result
        // @cpt-end:cpt-noter-algo-core-storage-snapshot-read:p2:inst-return-read
    }

    /// Read for a stream snapshot: on the writer connection between two writer jobs, so the
    /// result matches what has been published. The caller holds the stream hub lock.
    pub fn read_snapshot<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, CoreError> {
        // @cpt-begin:cpt-noter-algo-core-storage-snapshot-read:p2:inst-if-snapshot
        // @cpt-begin:cpt-noter-algo-core-storage-snapshot-read:p2:inst-read-writer
        self.on_writer(move |conn| {
            conn.pragma_update(None, "query_only", true)
                .map_err(internal)?;
            let _writable_again = QueryOnly(conn);
            f(conn).map_err(internal)
        })
        // @cpt-end:cpt-noter-algo-core-storage-snapshot-read:p2:inst-read-writer
        // @cpt-end:cpt-noter-algo-core-storage-snapshot-read:p2:inst-if-snapshot
    }

    // @cpt-begin:cpt-noter-algo-core-knowledge-remove-index:p1:inst-drop-commit
    /// Reclaim free pages after a large deletion, yielding to queued writer work between batches.
    pub fn incremental_vacuum(&self) -> Result<(), CoreError> {
        let mut previous = i64::MAX;
        loop {
            let remaining = self.on_writer(|conn| {
                conn.execute_batch("PRAGMA incremental_vacuum(256)")
                    .map_err(internal)?;
                conn.query_row("PRAGMA freelist_count", [], |row| row.get::<_, i64>(0))
                    .map_err(internal)
            })?;
            if remaining == 0 || remaining >= previous {
                break;
            }
            previous = remaining;
        }
        // Publish the smaller database file outside the WAL. PASSIVE never waits for active readers.
        self.on_writer(|conn| {
            conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
                .map_err(internal)
        })
    }
    // @cpt-end:cpt-noter-algo-core-knowledge-remove-index:p1:inst-drop-commit

    /// Shut down: the writer drains its queue and checkpoints, then every connection closes.
    /// Later calls answer `internal`. Idempotent; also runs on drop.
    pub fn close(&self) {
        {
            let mut state = lock(&self.state);
            if *state != StoreState::Ready {
                return;
            }
            // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-shutdown
            state.advance(StoreState::ShuttingDown);
            // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-shutdown
        }
        drop(lock(&self.queue).take());
        if let Some(writer) = lock(&self.writer).take() {
            let _ = writer.join();
        }
        lock(&self.readers).clear();
        // @cpt-begin:cpt-noter-state-core-storage-lifecycle:p1:inst-st-closed
        lock(&self.state).advance(StoreState::Closed);
        // @cpt-end:cpt-noter-state-core-storage-lifecycle:p1:inst-st-closed
    }

    /// Run `f` on the writer task and wait for its result.
    pub fn on_writer<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        let (reply, result) = mpsc::sync_channel(1);
        let check = WRITER_CHECK.with(|slot| slot.borrow().clone());
        {
            let queue = lock(&self.queue);
            let queue = queue
                .as_ref()
                .ok_or_else(|| internal("the store is not open"))?;
            queue
                .send(Box::new(move |conn| {
                    let result = check
                        .map_or(Ok(()), |check| check(conn))
                        .and_then(|()| f(conn));
                    let _ = reply.send(result);
                }))
                .map_err(|_| internal("the writer task stopped"))?;
        }
        result
            .recv()
            .map_err(|_| internal("the writer task stopped"))?
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.close();
    }
}

/// Turns `query_only` off again when a snapshot read ends, even by a panic.
struct QueryOnly<'a>(&'a Connection);

impl Drop for QueryOnly<'_> {
    fn drop(&mut self) {
        let _ = self.0.pragma_update(None, "query_only", false);
    }
}

/// The only read-write connection: jobs run one at a time, in order, until the store closes.
/// A job that panics answers `internal` (its reply is dropped) and the writer goes on.
fn writer_task(mut conn: Connection, jobs: mpsc::Receiver<Job>) {
    for job in jobs {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut conn)));
    }
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}

/// The folder with mode 0700 and the file with mode 0600, when missing.
fn create_private(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

fn open_writer(path: &Path) -> rusqlite::Result<Connection> {
    load_extensions()?;
    let conn = Connection::open(path)?;
    // Before the first table exists, or it has no effect.
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    register_clock(&conn, now_ms)?;
    Ok(conn)
}

/// `noter_now()`: the time (ms) the writer stamps on a change row, the wall clock until the
/// core sets its own (`Store::set_clock`).
fn register_clock(
    conn: &Connection,
    now: impl Fn() -> i64 + Send + Sync + 'static,
) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "noter_now",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |_| Ok(now()),
    )
}

/// The time to stamp on a change written on `conn`: the store's clock on the writer, the wall
/// clock on a connection that has none.
pub(crate) fn stamp(conn: &Connection) -> i64 {
    conn.query_row("SELECT noter_now()", [], |r| r.get(0))
        .unwrap_or_else(|_| now_ms())
}

fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(conn)
}

/// FTS5 is bundled; register sqlite-vec and keyword boundaries for every connection.
fn load_extensions() -> rusqlite::Result<()> {
    static RESULT: OnceLock<i32> = OnceLock::new();
    let code = *RESULT.get_or_init(|| {
        // SAFETY: both static entry points follow SQLite's extension-init contract and
        // neither closes the connection, opens another one, nor changes the extension list.
        unsafe {
            #[allow(clippy::missing_transmute_annotations)]
            let code = rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute(
                sqlite_vec::sqlite3_vec_init as *const (),
            )));
            if code != rusqlite::ffi::SQLITE_OK {
                return code;
            }
            rusqlite::ffi::sqlite3_auto_extension(Some(keyword::init))
        }
    });
    if code == rusqlite::ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
    }
}

fn sqlite_err(e: rusqlite::Error) -> OpenError {
    match e.sqlite_error_code() {
        Some(SqliteCode::NotADatabase | SqliteCode::DatabaseCorrupt) => {
            OpenError::Corrupt(e.to_string())
        }
        _ => OpenError::Sqlite(e),
    }
}

/// `internal`: developer text for the log only, never record text.
use noter_protocol::internal;

fn now_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    since.as_millis() as i64
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Lowercase hexadecimal encoding used for SHA-256 digests.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "cannot become")]
    fn the_lifecycle_refuses_a_skipped_state() {
        StoreState::Closed.advance(StoreState::Ready);
    }

    #[test]
    fn open_errors_say_what_failed() {
        let cases = [
            (
                OpenError::Io(std::io::Error::other("denied")),
                "cannot create",
            ),
            (OpenError::Corrupt("page 3".into()), "quick check"),
            (
                OpenError::SchemaAhead {
                    owner: "x".into(),
                    version: 9,
                },
                "newer than this app",
            ),
            (
                OpenError::Migration {
                    owner: "x",
                    version: 2,
                    message: "no".into(),
                },
                "migration 2 failed",
            ),
            (OpenError::InvalidMigrations("dup".into()), "dup"),
            (
                OpenError::Sqlite(rusqlite::Error::InvalidQuery),
                "cannot open",
            ),
        ];
        for (e, text) in cases {
            assert!(e.to_string().contains(text), "{e}");
        }
    }

    // #1577: change rows carry the store's clock once the core sets it; a connection without one
    // (not the writer) stamps the wall clock.
    #[test]
    fn change_rows_carry_the_clock_the_store_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("noter.db"), &[MIGRATIONS]).unwrap();
        let meta = || ChangeMeta {
            actor: noter_protocol::model::Actor::You,
            summary: "Changed a setting".into(),
            reason: "test".into(),
            evidence_ids: vec![],
            batch_id: None,
            undoable: false,
            surface: None,
        };
        let logged = || Logged {
            entity_type: "setting",
            entity_id: "general.theme".into(),
            field: None,
            before: None,
            after: None,
            delta: None,
        };
        let ts = |store: &Store, id: String| -> i64 {
            store
                .read(move |c| {
                    c.query_row("SELECT ts FROM changes WHERE id = ?1", [id], |r| r.get(0))
                })
                .unwrap()
        };
        let before = now_ms();
        let wall = store
            .write_with(meta(), move |_| Ok(((), vec![logged()])))
            .unwrap();
        assert!(ts(&store, wall.change_ids[0].as_str().into()) >= before);

        store.set_clock(|| 1_700_000_000_000).unwrap();
        let fixed = store
            .write_with(meta(), move |_| Ok(((), vec![logged()])))
            .unwrap();
        assert_eq!(
            ts(&store, fixed.change_ids[0].as_str().into()),
            1_700_000_000_000
        );

        let plain = Connection::open_in_memory().unwrap();
        assert!(stamp(&plain) >= before);
    }
}
