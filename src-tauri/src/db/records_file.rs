//! The file with the public records.
//!
//! Whatever is wrong with it, the answer is a new one: all it holds can be read
//! from a gateway again. So it is never a reason for the app not to open.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use super::{
    apply_lock_and_fk_pragmas, check_for_damage, schema, OpenError, DAMAGE_CHECK_LIMIT,
    FILE_SUFFIXES,
};

/// What a connection calls the attached database.
pub(super) const NAME: &str = "records";
/// The file, in the data folder.
pub(super) const FILE: &str = "records.db";

/// Changes with every change of the schema below, and of what is worked out from a
/// record when it is stored.
const VERSION: i64 = 6;
const SCHEMA: &str = include_str!("../../schema/records.sql");
/// Its presence says that the file was found to be damaged while it was in use.
const DAMAGED: &str = "records.db.damaged";

/// Make the file ready to be attached and return where it is.
///
/// # Errors
///
/// Returns the reason a new file could not be made: the disk or the folder.
pub(super) fn make_ready(data_dir: &Path) -> Result<PathBuf, OpenError> {
    let path = data_dir.join(FILE);
    let damaged = data_dir.join(DAMAGED);
    if !damaged.exists() {
        match open_existing(&path) {
            Ok(true) => return Ok(path),
            Ok(false) => {}
            Err(err) if err.is_about_the_file() => {}
            Err(err) => return Err(err),
        }
    }
    let unavailable = |err: std::io::Error| OpenError::Unavailable(err.kind().to_string());
    remove(&path).map_err(unavailable)?;
    create(&path)?;
    match std::fs::remove_file(damaged) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(unavailable(err)),
        _ => Ok(path),
    }
}

/// Have [`make_ready`] start a new file, whatever it finds.
pub(super) fn mark_for_renewal(data_dir: &Path) -> std::io::Result<()> {
    std::fs::write(data_dir.join(DAMAGED), b"")
}

/// Whether the file at `path` can be used as it is. One that was not there is
/// made by looking, and cannot.
fn open_existing(path: &Path) -> Result<bool, OpenError> {
    let mut conn = Connection::open(path)?;
    apply_lock_and_fk_pragmas(&conn)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != VERSION {
        return Ok(false);
    }
    check_for_damage(&mut conn, DAMAGE_CHECK_LIMIT)?;
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(SCHEMA)?;
    Ok(schema::has_all_of(&conn, &expected)? && !conn.is_readonly(rusqlite::MAIN_DB)?)
}

fn create(path: &Path) -> Result<(), OpenError> {
    let mut conn = Connection::open(path)?;
    apply_lock_and_fk_pragmas(&conn)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    let tx = conn.transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(())
}

fn remove(path: &Path) -> std::io::Result<()> {
    for suffix in FILE_SUFFIXES {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::remove_file(PathBuf::from(name)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Attach the file at `path` to `conn`.
///
/// # Errors
///
/// Returns the error of attaching it.
pub(super) fn attach(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
    conn.execute(&format!("ATTACH DATABASE ?1 AS {NAME}"), params![path])?;
    Ok(())
}
