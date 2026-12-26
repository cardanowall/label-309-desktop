//! A copy of the user's data, for the day its file is damaged.
//!
//! What the app keeps only here (contacts, Sent, drafts) would otherwise be lost
//! with one bad block. The copy is a database of its own, written anew from what
//! the original says rather than byte for byte, and it takes the place of the last
//! one only after it was read back and found whole.

use std::io;
use std::path::Path;
use std::sync::PoisonError;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags};

use super::{migrations, publications, schema, Database, OpenError, USER_FILE};
use crate::durable_file;

/// The copy, in the data folder.
pub(super) const FILE: &str = "user.copy.db";

/// What makes the copy: a connection of its own, to the user's data alone, so that
/// the copy takes none from the pool and hears of every write.
#[derive(Debug)]
pub(super) struct Copier {
    conn: Connection,
    /// SQLite's count of the changes that others made, when the last copy was begun.
    copied: Option<i64>,
}

impl Copier {
    /// # Errors
    ///
    /// Returns the error of opening the file.
    pub(super) fn new(data_dir: &Path) -> Result<Self, OpenError> {
        let conn = Connection::open(data_dir.join(USER_FILE))?;
        super::apply_lock_and_fk_pragmas(&conn)?;
        Ok(Self { conn, copied: None })
    }
}

impl Database {
    /// Bring the copy up to date, if anything was written since it was made. The first
    /// time after the start it is always made. Returns whether it was.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the data or writing the copy, or what is wrong
    /// with what was written; the copy is then the one there was.
    pub fn copy_if_changed(&self) -> anyhow::Result<bool> {
        let copy = self.data_dir().join(FILE);
        let mut copier = self.copier.lock().unwrap_or_else(PoisonError::into_inner);
        // Asked for before the copy begins: a change that lands meanwhile, and may or
        // may not be in it, makes another one.
        let changes = copier
            .conn
            .pragma_query_value(None, "data_version", |row| row.get(0))?;
        if copier.copied == Some(changes) && is_current_now(&copy).is_ok() {
            return Ok(false);
        }
        durable_file::replace_by(&copy, |unfinished| {
            let target = unfinished
                .to_str()
                .ok_or_else(|| rusqlite::Error::InvalidPath(unfinished.to_path_buf()))?;
            copier.conn.execute("VACUUM INTO ?1", params![target])?;
            check(unfinished)?;
            anyhow::Ok(())
        })?;
        copier.copied = Some(changes);
        Ok(true)
    }
}

/// Keep with the copy that it was up to date at this time.
fn is_current_now(copy: &Path) -> io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(SystemTime::now())
}

/// When the copy in `data_dir` was last up to date (unix seconds), or `None` if
/// there is none that this version of the app can open.
#[must_use]
pub fn usable(data_dir: &Path) -> Option<i64> {
    let path = data_dir.join(FILE);
    let current_at = std::fs::metadata(&path).ok()?.modified().ok()?;
    check(&path).ok()?;
    let seconds = current_at.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

/// Whether the database at `path` is whole. Making a copy does not check it by itself.
fn check(path: &Path) -> Result<(), OpenError> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    is_whole(&conn).map(drop)
}

/// Whether a database with the user's data is whole: every page of it, every reference
/// from one row to another, and every table there should be. It is small, so all of it is
/// read. Returns an empty one of the same version.
pub(super) fn is_whole(conn: &Connection) -> Result<Connection, OpenError> {
    let damaged = |detail: &str| OpenError::Damaged(detail.to_string());
    let version = migrations::version_of(conn)?;
    if version == 0 {
        return Err(damaged("the copy is empty"));
    }
    let verdict: String = conn.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if verdict != "ok" {
        return Err(OpenError::Damaged(verdict));
    }
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(damaged("a row refers to one that is not there"));
    }
    let mut expected = Connection::open_in_memory()?;
    migrations::run_to(&mut expected, version)?;
    if !schema::has_all_of(conn, &expected)? {
        return Err(damaged("a part of the schema is missing"));
    }
    Ok(expected)
}

/// Write what is to take the place of the user's data into the folder `next`: the
/// copy, as this version of the app has it.
///
/// What became of the publications it has as begun, the copy cannot tell, so they wait for
/// the user ([`doubt`](publications::doubt)).
///
/// # Errors
///
/// Returns the error of reading the copy or writing the file.
pub fn restore_into(data_dir: &Path, next: &Path) -> io::Result<()> {
    let restored = next.join(USER_FILE);
    std::fs::copy(data_dir.join(FILE), &restored)?;
    let end_begun = || -> Result<(), OpenError> {
        let mut conn = Connection::open(&restored)?;
        super::apply_lock_and_fk_pragmas(&conn)?;
        migrations::run(&mut conn)?;
        publications::doubt(&conn)?;
        Ok(())
    };
    end_begun().map_err(io::Error::other)?;
    std::fs::File::options()
        .write(true)
        .open(&restored)?
        .sync_all()
}
