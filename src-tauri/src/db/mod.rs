//! The app's data on this device: two SQLite databases behind one pooled
//! connection, and the repositories over them.
//!
//! ## Two databases
//!
//! What the user has only here (contacts, Sent, drafts, what is read and what is
//! dismissed) is in one file. The public records, which any gateway serves again,
//! are in another, with everything that is worked out from them. The two differ in
//! what may happen to them: the first is migrated from version to version, waits
//! for the disk on every write, and has a [copy](spare); the second is thrown away
//! and read again whenever its schema changes or the file is damaged.
//!
//! Every connection has both: the user's as the main one, the records attached to
//! it as `records`. No table name is in both, so queries name only the table. A
//! query may join the two; a foreign key may not.
//!
//! ## Why a pool over WAL, not a single `Mutex<Connection>`
//!
//! A background sync can hold a write transaction for a while, and with one shared
//! connection every read of the UI would wait behind it. `journal_mode=WAL` lets
//! readers go on beside one writer, and a small [`r2d2`] pool hands each caller a
//! connection of its own.
//!
//! ## Neither holds a secret
//!
//! No seed, key, or passphrase is ever written to either, so they are not
//! encrypted, by design.

pub mod archive;
pub mod contacts;
pub mod drafts;
pub mod feeds;
pub mod identities;
pub mod inbox;
pub mod migrations;
pub mod models;
pub mod providers;
pub mod publications;
pub mod records;
mod records_file;
pub mod scans;
mod schema;
pub mod search;
pub mod sent;
pub mod sought;
pub mod spare;

#[cfg(test)]
mod large_tests;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use r2d2::{CustomizeConnection, Pool, PooledConnection};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::disk::Room;

/// The pooled connection type the repositories operate over.
pub type DbConnection = PooledConnection<SqliteConnectionManager>;

/// The busy-timeout every connection waits on a locked database before
/// returning `SQLITE_BUSY`, in milliseconds. Long enough to ride out a
/// multi-second sync write without surfacing a spurious lock error to the UI.
/// The bootstrap connection and every pooled connection use the same value.
const BUSY_TIMEOUT_MS: u64 = 5000;

/// Apply what every connection needs before it takes a lock: the busy-timeout
/// first, so the next statement already waits by it, then foreign keys, which are
/// off by default.
fn apply_lock_and_fk_pragmas(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

/// Have a write of the user's data on the disk when it returns: what comes next may be a
/// payment, or an answer the user relies on. macOS flushes the disk's own cache only for
/// `fullfsync`.
fn wait_for_the_disk(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "fullfsync", "ON")?;
    conn.pragma_update(Some("main"), "synchronous", "FULL")
}

/// The maximum number of live physical connections the pool holds. A
/// single-user desktop never needs many; a deliberately small pool bounds the
/// open file handles while still letting UI reads run alongside a background
/// sync write under WAL.
const POOL_MAX_SIZE: u32 = 8;
/// The number of idle connections the pool keeps warmed, so the first read after
/// a quiet period does not pay a connection-open + pragma cost.
const POOL_MIN_IDLE: u32 = 1;

/// Makes a new physical connection of the pool ready: attaches the records and
/// sets what SQLite keeps per connection. The pool runs it once for each.
#[derive(Debug)]
struct Prepare {
    records: PathBuf,
}

impl CustomizeConnection<Connection, rusqlite::Error> for Prepare {
    fn on_acquire(&self, conn: &mut Connection) -> Result<(), rusqlite::Error> {
        apply_lock_and_fk_pragmas(conn)?;
        records_file::attach(conn, &self.records)?;
        wait_for_the_disk(conn)?;
        // The records are read again if a power loss takes the last of them.
        conn.pragma_update(Some(records_file::NAME), "synchronous", "NORMAL")?;
        // A transaction takes the write lock when it starts. One that starts by
        // reading and writes later is refused at once, whatever the busy-timeout,
        // if another connection wrote in between.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        Ok(())
    }
}

/// The handle to both databases. Cloneable and `Send + Sync` via the pool's
/// internal `Arc`, so it can live in the shared application state and be reached
/// from any worker thread.
#[derive(Clone)]
pub struct Database {
    pool: Pool<SqliteConnectionManager>,
    copier: Arc<Mutex<spare::Copier>>,
    room: Room,
}

/// The file with the user's data, in the data folder.
const USER_FILE: &str = "user.db";
/// The ends of the names SQLite gives to a database and to the files beside it.
const FILE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// How long opening the database may spend looking for damage. A database that
/// takes longer to read is opened with the part already read found sound.
const DAMAGE_CHECK_LIMIT: Duration = Duration::from_secs(1);

/// Why the database could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// A newer version of the app wrote it, with a schema this one does not know.
    Newer {
        /// The schema version in the file.
        found: i64,
        /// The newest schema version this build knows.
        supported: i64,
    },
    /// The file is not a sound database.
    Damaged(String),
    /// The disk is full.
    DiskFull,
    /// The file could not be opened or written for a reason outside it.
    Unavailable(String),
}

impl OpenError {
    /// Whether the file itself is the reason, so that a new database would open
    /// where this one does not. The other reasons would stop a new one too.
    #[must_use]
    pub fn is_about_the_file(&self) -> bool {
        matches!(self, Self::Newer { .. } | Self::Damaged(_))
    }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Newer { found, supported } => write!(
                f,
                "the database schema {found} is newer than this build supports ({supported})"
            ),
            Self::Damaged(detail) => write!(f, "the database is damaged: {detail}"),
            Self::DiskFull => f.write_str("the disk is full"),
            Self::Unavailable(detail) => write!(f, "the database cannot be opened: {detail}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<rusqlite::Error> for OpenError {
    fn from(err: rusqlite::Error) -> Self {
        use rusqlite::ffi::ErrorCode;
        match err {
            // SQLite adds the path of a file it could not open, and the path names
            // the user.
            rusqlite::Error::SqliteFailure(code, _) if code.code == ErrorCode::CannotOpen => {
                Self::Unavailable(code.to_string())
            }
            err => match err.sqlite_error_code() {
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                    Self::Damaged(err.to_string())
                }
                Some(ErrorCode::DiskFull) => Self::DiskFull,
                _ => Self::Unavailable(err.to_string()),
            },
        }
    }
}

impl Database {
    /// Open both databases in `data_dir`, creating what is not there.
    ///
    /// The user's data is checked for damage and migrated on a connection of its
    /// own, before the pool exists, so nobody is handed a connection to a half
    /// migrated schema. Then the records are made ready, from nothing if need be.
    ///
    /// # Errors
    ///
    /// Returns an [`OpenError`] that tells a file this build cannot use from a
    /// disk or a folder that cannot be used. Only the user's data can be the file.
    pub fn open(data_dir: &Path) -> Result<Self, OpenError> {
        let path = data_dir.join(USER_FILE);
        // The copy is made of a database with something in it. If that is gone, a new
        // one in its place would soon replace the copy as well.
        let has_copy = length_of(&data_dir.join(spare::FILE))?.is_some();
        let log = length_of(&data_dir.join(format!("{USER_FILE}-wal")))?;
        // Looked at before SQLite opens it: beside an empty file it deletes the changes
        // that wait in the write-ahead log, and they may be all that is left.
        let is_gone = length_of(&path)?.unwrap_or(0) == 0;
        if is_gone && (has_copy || log.unwrap_or(0) > 0) {
            return Err(OpenError::Damaged(
                "only its copy or its log is there".into(),
            ));
        }

        let mut bootstrap = Connection::open(&path)?;
        apply_lock_and_fk_pragmas(&bootstrap)?;
        // A database that is refused below stays as it is: closing the last
        // connection would otherwise fold the side files into it and delete them.
        bootstrap.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        // The version first: it is the one thing that can be read without the
        // schema. Everything below parses the schema, and one from a newer version
        // may use what this SQLite does not know, which it reports as damage.
        let version = migrations::version_of(&bootstrap)?;
        if has_copy && version == 0 {
            return Err(OpenError::Damaged(
                "it is empty, and its copy is not".into(),
            ));
        }
        // SQLite opens a file it may not write as a read-only database, and the
        // first write would fail somewhere deep in the app.
        if bootstrap.is_readonly(rusqlite::MAIN_DB)? {
            return Err(OpenError::Unavailable("the file is read-only".into()));
        }
        bootstrap.pragma_update(None, "journal_mode", "WAL")?;
        check_for_damage(&mut bootstrap, DAMAGE_CHECK_LIMIT)?;
        migrations::run(&mut bootstrap)?;
        let mut expected = Connection::open_in_memory()?;
        migrations::run(&mut expected)?;
        if !schema::has_all_of(&bootstrap, &expected)? {
            return Err(OpenError::Damaged("a part of the schema is missing".into()));
        }
        drop(bootstrap);

        let records = records_file::make_ready(data_dir)?;

        let manager = SqliteConnectionManager::file(path);
        let pool = Pool::builder()
            .max_size(POOL_MAX_SIZE)
            .min_idle(Some(POOL_MIN_IDLE))
            .connection_customizer(Box::new(Prepare { records }))
            .build(manager)
            // The pool's own text repeats SQLite's, with the path of the file.
            .map_err(|_| OpenError::Unavailable("no connection could be opened".into()))?;

        Ok(Self {
            pool,
            copier: Arc::new(Mutex::new(spare::Copier::new(data_dir)?)),
            room: Room::in_folder(data_dir),
        })
    }

    /// Check out a pooled connection for a read or a short write.
    ///
    /// # Errors
    ///
    /// Returns an error if the pool cannot supply a connection.
    pub fn get(&self) -> anyhow::Result<DbConnection> {
        Ok(self.pool.get()?)
    }

    /// Run `f` inside a single write transaction, committing on `Ok` and rolling
    /// back on `Err`.
    ///
    /// # Errors
    ///
    /// Returns the pool error, any error `f` returns, or a commit failure.
    pub fn with_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        let mut conn = self.pool.get()?;
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// The room on the disk that holds both databases.
    #[must_use]
    pub fn room(&self) -> &Room {
        &self.room
    }

    /// The folder that both databases are in.
    fn data_dir(&self) -> &Path {
        self.room.folder()
    }

    /// The same databases on a disk that says `free` of itself.
    #[cfg(test)]
    #[must_use]
    pub fn on_disk(self, free: fn(&Path) -> std::io::Result<u64>) -> Self {
        Self {
            room: self.room.on_disk(free),
            ..self
        }
    }

    /// Read the public records anew from the next start on. For damage that shows only
    /// when the app is running: the file cannot be replaced while it is open.
    pub fn renew_records_at_next_start(&self) {
        if let Err(err) = records_file::mark_for_renewal(self.data_dir()) {
            eprintln!("the records could not be marked as damaged: {err}");
        }
    }

    /// Run several reads that must agree with each other: they all see the data as
    /// it was at the first of them.
    ///
    /// # Errors
    ///
    /// Returns the pool error or any error `f` returns.
    pub fn with_snapshot<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        let conn = self.pool.get()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Deferred)?;
        Ok(f(&tx)?)
    }
}

/// How long a file is, or `None` if there is none. One that cannot be looked at is not
/// taken for one that is not there.
fn length_of(path: &Path) -> Result<Option<u64>, OpenError> {
    match std::fs::metadata(path) {
        Ok(file) => Ok(Some(file.len())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(OpenError::Unavailable(err.kind().to_string())),
    }
}

/// Read the database looking for damaged pages, for at most `limit`.
///
/// SQLite notices damage only when a query happens to touch it, which would
/// surface as an unrelated failure deep in the app; reading the file once at
/// startup finds it where the user can be told what it means.
///
/// # Errors
///
/// [`OpenError::Damaged`] for damage found, or the error of reading the file.
fn check_for_damage(conn: &mut Connection, limit: Duration) -> Result<(), OpenError> {
    let deadline = Instant::now() + limit;
    conn.progress_handler(10_000, Some(move || Instant::now() >= deadline))?;
    let verdict = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0));
    conn.progress_handler(0, None::<fn() -> bool>)?;
    match verdict {
        Ok(verdict) => judge(verdict),
        Err(err)
            if err.sqlite_error_code() == Some(rusqlite::ffi::ErrorCode::OperationInterrupted) =>
        {
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

/// What the first line of a `quick_check` says about the file.
///
/// SQLite puts a page it could not read into the same list as a page that is
/// wrong, in one place with the code of the read error and in another without. A
/// disk that fails to answer says nothing about the file, and must not lead to the
/// offer to replace it.
fn judge(verdict: String) -> Result<(), OpenError> {
    if verdict == "ok" {
        return Ok(());
    }
    let unread = verdict
        .split_once("unable to get the page. error code=")
        .and_then(|(_, rest)| {
            let digits = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            rest[..digits].parse::<i32>().ok()
        })
        .is_some_and(|code| code & 0xff != rusqlite::ffi::SQLITE_CORRUPT)
        || verdict.contains("failed to get page");
    if unread {
        Err(OpenError::Unavailable(verdict))
    } else {
        Err(OpenError::Damaged(verdict))
    }
}

/// The files with the user's data and its copy, in the data folder. They belong
/// together: SQLite discards a side file it finds without the main one, and with it
/// the changes that are only there.
pub fn user_files() -> Vec<String> {
    let mut names = FILE_SUFFIXES
        .map(|suffix| format!("{USER_FILE}{suffix}"))
        .to_vec();
    names.push(spare::FILE.to_string());
    names
}

/// Whether `err` says that a database file is damaged.
#[must_use]
pub fn is_damage(err: &anyhow::Error) -> bool {
    use rusqlite::ffi::ErrorCode;
    err.chain()
        .filter_map(|cause| cause.downcast_ref::<rusqlite::Error>())
        .any(|err| {
            matches!(
                err.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            )
        })
}

/// The time now, in unix seconds.
pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The number of attempts a [`with_busy_retry`] write makes before giving up. The
/// connection already carries a multi-second `busy_timeout`, so a `SQLITE_BUSY` /
/// `SQLITE_LOCKED` that survives the timeout is rare; a handful of retries with a
/// short backoff rides out the residual contention without pinning the caller.
const BUSY_RETRY_ATTEMPTS: u32 = 5;
/// The base backoff between [`with_busy_retry`] attempts. The wait grows linearly
/// with the attempt number (attempt × base), so five attempts span a few tens of
/// milliseconds — long enough for a competing writer to commit, short enough that a
/// post-commit Sent insert is not stalled perceptibly.
const BUSY_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(10);

/// Whether a `rusqlite` error is a *transient* lock contention (`SQLITE_BUSY` /
/// `SQLITE_LOCKED`) that a retry can resolve, as opposed to a structural error
/// (a constraint violation, a malformed statement) that will never succeed.
fn is_transient_lock(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ffi::ErrorCode::DatabaseBusy | rusqlite::ffi::ErrorCode::DatabaseLocked)
    )
}

/// Run a short write `op`, retrying a **bounded** number of times only on a
/// transient `SQLITE_BUSY` / `SQLITE_LOCKED`.
///
/// The connection's `busy_timeout` is the first line of defence; this is the
/// backstop for the residual case where a competing writer still holds the lock
/// past that timeout — most importantly the steps of a publication and the
/// lifecycle forward-only write, where losing the write would lose (or fail to
/// advance) the durable record of what was paid for. A non-lock error
/// (constraint, syntax) returns immediately — retrying it would only spin.
///
/// `op` must be idempotent across attempts, since a retried attempt re-runs it;
/// the writers that use this ([`sent::insert`]'s forward-only upsert,
/// [`sent::follow`]) are idempotent by construction.
///
/// # Errors
///
/// Returns `op`'s last error: the first non-transient error, or the transient one
/// that persisted through every attempt.
pub fn with_busy_retry<T>(mut op: impl FnMut() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    let mut attempt: u32 = 0;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(err) if is_transient_lock(&err) && attempt + 1 < BUSY_RETRY_ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(BUSY_RETRY_BACKOFF * attempt);
            }
            Err(err) => return Err(err),
        }
    }
}
