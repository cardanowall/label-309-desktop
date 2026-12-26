//! The address book, keyed by the correspondent's Ed25519 signing key.
//!
//! Deleting a contact also clears the denormalized sender label cached on any
//! inbox match for that signer, so a removed contact stops leaking its label
//! into the Inbox view.
//!
//! The signing key (`ed25519_pub`) is normalized to lowercase hex at every write
//! and lookup, because the inbox trust badge joins it against the locally-verified
//! `record.signer_ed25519`, which is stored lowercase. Without this, a mixed-case
//! contact row would silently miss the join and badge Unverified (an under-trust),
//! so the normalization is at the DAO boundary rather than left to callers.

use rusqlite::{params, Connection, OptionalExtension};

use super::models::Contact;

fn row_to_contact(row: &rusqlite::Row<'_>) -> rusqlite::Result<Contact> {
    Ok(Contact {
        ed25519_pub: row.get(0)?,
        label: row.get(1)?,
        fingerprint: row.get(2)?,
        x25519_recipient: row.get(3)?,
        xwing_recipient: row.get(4)?,
        verified_via: row.get(5)?,
        verified_at: row.get(6)?,
        notes: row.get(7)?,
        added_at: row.get(8)?,
    })
}

const SELECT_COLS: &str = "ed25519_pub, label, fingerprint, x25519_recipient, \
     xwing_recipient, verified_via, verified_at, notes, added_at";

/// Insert a contact, unless there is one with its signing key. Returns whether there was
/// none.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn insert(conn: &Connection, contact: &Contact) -> rusqlite::Result<bool> {
    Ok(write(conn, contact, "NOTHING")? > 0)
}

/// Insert or update a contact by signing key.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn upsert(conn: &Connection, contact: &Contact) -> rusqlite::Result<()> {
    write(
        conn,
        contact,
        "UPDATE SET \
           label = excluded.label, \
           fingerprint = excluded.fingerprint, \
           x25519_recipient = excluded.x25519_recipient, \
           xwing_recipient = excluded.xwing_recipient, \
           verified_via = excluded.verified_via, \
           verified_at = excluded.verified_at, \
           notes = excluded.notes",
    )?;
    Ok(())
}

/// Insert a contact, or do `on_conflict` when there is one with its signing key. Returns
/// how many rows that wrote.
fn write(conn: &Connection, contact: &Contact, on_conflict: &str) -> rusqlite::Result<usize> {
    conn.execute(
        &format!(
            "INSERT INTO contact \
             (ed25519_pub, label, fingerprint, x25519_recipient, xwing_recipient, \
              verified_via, verified_at, notes, added_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(ed25519_pub) DO {on_conflict}"
        ),
        params![
            contact.ed25519_pub.to_lowercase(),
            contact.label,
            contact.fingerprint,
            contact.x25519_recipient,
            contact.xwing_recipient,
            contact.verified_via,
            contact.verified_at,
            contact.notes,
            contact.added_at,
        ],
    )
}

/// Fetch a contact by signing key.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, ed25519_pub: &str) -> rusqlite::Result<Option<Contact>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM contact WHERE ed25519_pub = ?1"),
        params![ed25519_pub.to_lowercase()],
        row_to_contact,
    )
    .optional()
}

/// The contact with this signing key in `database`, `main` or an attached one.
///
/// # Errors
///
/// Propagates any `rusqlite` error, also when they are not there.
pub(super) fn get_in(
    conn: &Connection,
    database: &str,
    ed25519_pub: &str,
) -> rusqlite::Result<Contact> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM {database}.contact WHERE ed25519_pub = ?1"),
        params![ed25519_pub],
        row_to_contact,
    )
}

/// Find contacts by fingerprint (a trust-badge compare may surface more than one
/// if fingerprints collide on the short tag).
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn by_fingerprint(conn: &Connection, fingerprint: &str) -> rusqlite::Result<Vec<Contact>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM contact WHERE fingerprint = ?1 ORDER BY ed25519_pub"
    ))?;
    let rows = stmt.query_map(params![fingerprint], row_to_contact)?;
    rows.collect()
}

/// List every contact, by label then key.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Contact>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM contact ORDER BY label, ed25519_pub"
    ))?;
    let rows = stmt.query_map([], row_to_contact)?;
    rows.collect()
}

/// Delete a contact.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn delete(conn: &Connection, ed25519_pub: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM contact WHERE ed25519_pub = ?1",
        params![ed25519_pub.to_lowercase()],
    )?;
    Ok(())
}
