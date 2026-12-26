//! The forward-only migrations of the user's database.
//!
//! `PRAGMA user_version` is the schema counter. Each migration applies inside its
//! own transaction together with the new version, so a crash in the middle leaves
//! the database at the version before, never half-applied. A schema change is a new
//! entry; a shipped migration is never edited.

use rusqlite::Connection;

use super::OpenError;

/// One forward migration: a stable name (for diagnostics) and its DDL.
struct Migration {
    name: &'static str,
    sql: &'static str,
}

/// The ordered migration set. The applied schema version is the count of
/// migrations whose index is `< user_version`; entry `i` brings the schema to
/// `user_version == i + 1`.
const MIGRATIONS: &[Migration] = &[Migration {
    name: "0001_initial",
    sql: include_str!("../../migrations/0001_initial.sql"),
}];

/// The number of migrations defined — the target `user_version` for a fully
/// migrated database.
#[must_use]
pub fn target_version() -> i64 {
    MIGRATIONS.len() as i64
}

/// The schema version of the database behind `conn`.
///
/// Fails closed on a database from the future: if the on-disk `user_version` is
/// **greater** than the number of migrations this binary knows, the file was
/// written by a newer build whose schema this binary cannot understand. Rather
/// than silently treating it as up to date (and then reading/writing against a
/// schema it does not match), it is refused.
///
/// # Errors
///
/// [`OpenError::Newer`] if the on-disk `user_version` exceeds
/// [`target_version`]; otherwise the error of reading it.
pub fn version_of(conn: &Connection) -> Result<i64, OpenError> {
    let found: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let supported = target_version();
    if found > supported {
        return Err(OpenError::Newer { found, supported });
    }
    Ok(found)
}

/// Apply every pending migration to `conn`, advancing `user_version` to
/// [`target_version`].
///
/// Idempotent: a database already at the target version applies nothing.
///
/// # Errors
///
/// [`OpenError::Newer`] for a database from the future (see [`version_of`]);
/// otherwise the error of executing a migration's DDL or of reading or writing
/// `user_version`.
pub fn run(conn: &mut Connection) -> Result<(), OpenError> {
    run_to(conn, target_version())
}

/// Like [`run`], up to the schema `target` and no further.
///
/// # Errors
///
/// As [`run`].
pub(super) fn run_to(conn: &mut Connection, target: i64) -> Result<(), OpenError> {
    let current = version_of(conn)?;
    for (i, migration) in MIGRATIONS.iter().enumerate() {
        let version = (i + 1) as i64;
        if current >= version || version > target {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql).map_err(|err| {
            // Name the migration, and keep SQLite's own code: it is what tells a
            // full disk or a damaged file from a mistake in the migration.
            match err {
                rusqlite::Error::SqliteFailure(code, detail) => rusqlite::Error::SqliteFailure(
                    code,
                    Some(format!(
                        "migration {} failed: {}",
                        migration.name,
                        detail.unwrap_or_else(|| code.to_string())
                    )),
                ),
                other => other,
            }
        })?;
        // The version bump rides inside the same transaction as the DDL, so the
        // two commit together.
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}
