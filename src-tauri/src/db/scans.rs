//! How far each identity has tried to open the sealed records.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

/// One identity's progress. The default is that of an identity that has tried
/// nothing yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdentityScan {
    /// It has tried every record up to this `mirror_seq`.
    pub watermark: i64,
    /// Whether it has caught up with the records once.
    pub backfilled: bool,
    /// The set of algorithms it tried with.
    pub crypto_profile: i64,
}

/// How far `identity_id` has come.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, identity_id: &str) -> rusqlite::Result<IdentityScan> {
    let scan = conn
        .query_row(
            "SELECT decrypt_watermark, backfilled, crypto_profile \
             FROM identity_scan WHERE identity_id = ?1",
            params![identity_id],
            |row| {
                Ok(IdentityScan {
                    watermark: row.get(0)?,
                    backfilled: row.get(1)?,
                    crypto_profile: row.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(scan.unwrap_or_default())
}

/// Move `identity_id` on from `from` to `to`. Returns whether that was done: not if the
/// identity is gone, or has come somewhere else meanwhile.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn advance(
    tx: &Transaction<'_>,
    identity_id: &str,
    from: IdentityScan,
    to: IdentityScan,
) -> rusqlite::Result<bool> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM identity_meta WHERE id = ?1)",
        params![identity_id],
        |row| row.get(0),
    )?;
    if !exists || get(tx, identity_id)? != from {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO identity_scan (identity_id, decrypt_watermark, backfilled, crypto_profile) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(identity_id) DO UPDATE SET \
           decrypt_watermark = excluded.decrypt_watermark, \
           backfilled = excluded.backfilled, \
           crypto_profile = excluded.crypto_profile",
        params![identity_id, to.watermark, to.backfilled, to.crypto_profile],
    )?;
    Ok(true)
}
