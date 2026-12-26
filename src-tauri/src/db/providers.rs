//! Provider CRUD plus the single-active-provider constraint.
//!
//! At most one provider is active at a time, enforced both by a partial-unique
//! index and by [`set_active`] clearing the others in one transaction. Deleting
//! a provider cascades only its per-provider pagination cursor (`provider_sync`)
//! and nulls out its reference on Sent rows (`ON DELETE SET NULL`). It does NOT
//! touch the record mirror: records are global public chain data, not
//! provider-owned, so they (and their FTS rows, items, hashes, and inbox
//! matches) survive a provider removal.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::models::Provider;

fn row_to_provider(row: &rusqlite::Row<'_>) -> rusqlite::Result<Provider> {
    Ok(Provider {
        id: row.get(0)?,
        label: row.get(1)?,
        base_url: row.get(2)?,
        api_key_ref: row.get(3)?,
        account: row.get(4)?,
        capabilities_json: row.get(5)?,
        health_json: row.get(6)?,
        is_active: row.get::<_, i64>(7)? != 0,
        created_at: row.get(8)?,
    })
}

const SELECT_COLS: &str = "id, label, base_url, api_key_ref, account, \
     capabilities_json, health_json, is_active, created_at";

/// Insert a provider row.
///
/// # Errors
///
/// Propagates any `rusqlite` error, including the single-active-provider
/// uniqueness violation if an active provider is inserted while one already
/// exists.
pub fn insert(conn: &Connection, provider: &Provider) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO provider \
         (id, label, base_url, api_key_ref, account, capabilities_json, \
          health_json, is_active, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            provider.id,
            provider.label,
            provider.base_url,
            provider.api_key_ref,
            provider.account,
            provider.capabilities_json,
            provider.health_json,
            i64::from(provider.is_active),
            provider.created_at,
        ],
    )?;
    Ok(())
}

/// Fetch a provider by id.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<Provider>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM provider WHERE id = ?1"),
        params![id],
        row_to_provider,
    )
    .optional()
}

/// List every provider, newest first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Provider>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM provider ORDER BY created_at DESC, id"
    ))?;
    let rows = stmt.query_map([], row_to_provider)?;
    rows.collect()
}

/// The active provider, if one is set.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn active(conn: &Connection) -> rusqlite::Result<Option<Provider>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM provider WHERE is_active = 1"),
        [],
        row_to_provider,
    )
    .optional()
}

/// Give `known` another label and address. At another address nothing is known of the
/// gateway any more: what the last one said says nothing about the one that is there.
///
/// This, [`set_key`] and [`save_probe`] each change what is theirs, and only if the
/// provider still has the address and the key it was `known` with. Otherwise it was
/// edited meanwhile, and they return `false`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_address(
    conn: &Connection,
    known: &Provider,
    label: &str,
    base_url: &str,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE provider SET \
         label = ?4, base_url = ?5, \
         capabilities_json = CASE base_url WHEN ?5 THEN capabilities_json END, \
         health_json = CASE base_url WHEN ?5 THEN health_json END \
         WHERE id = ?1 AND base_url = ?2 AND api_key_ref IS ?3",
        params![known.id, known.base_url, known.api_key_ref, label, base_url],
    )?;
    Ok(changed > 0)
}

/// A key that a provider is to have.
#[derive(Debug, Clone, Copy)]
pub struct KeyInUse<'a> {
    /// The name of its keychain entry.
    pub name: &'a str,
    /// Which account it leads to.
    pub account: &'a str,
}

/// Point `known` at another key, or at none; the one it had is unused from now on. What
/// was found out about the gateway with that one is forgotten: the gateway may answer
/// another key differently. See [`set_address`].
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_key(
    tx: &Transaction<'_>,
    known: &Provider,
    key: Option<KeyInUse<'_>>,
) -> rusqlite::Result<bool> {
    let changed = tx.execute(
        "UPDATE provider SET api_key_ref = ?4, account = ?5, capabilities_json = NULL \
         WHERE id = ?1 AND base_url = ?2 AND api_key_ref IS ?3",
        params![
            known.id,
            known.base_url,
            known.api_key_ref,
            key.map(|key| key.name),
            key.map(|key| key.account)
        ],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    if let Some(before) = &known.api_key_ref {
        note_unused_key(tx, before)?;
    }
    if let Some(now) = key {
        forget_unused_key(tx, now.name)?;
    }
    Ok(true)
}

/// Write down that no provider uses the keychain entry `name`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn note_unused_key(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO unused_key (name) VALUES (?1) ON CONFLICT DO NOTHING",
        params![name],
    )?;
    Ok(())
}

/// The names of the keychain entries that no provider uses and that are still there.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn unused_keys(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM unused_key ORDER BY name")?;
    let names = stmt.query_map([], |row| row.get(0))?;
    names.collect()
}

/// The keychain entry `name` is gone, or a provider uses it now.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn forget_unused_key(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM unused_key WHERE name = ?1", params![name])?;
    Ok(())
}

/// Keep what a probe of `known` found: what the gateway can do, and what it said about
/// its health if it said anything. See [`set_address`].
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn save_probe(
    conn: &Connection,
    known: &Provider,
    capabilities_json: &str,
    health_json: Option<&str>,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE provider SET \
         capabilities_json = ?4, health_json = COALESCE(?5, health_json) \
         WHERE id = ?1 AND base_url = ?2 AND api_key_ref IS ?3",
        params![
            known.id,
            known.base_url,
            known.api_key_ref,
            capabilities_json,
            health_json
        ],
    )?;
    Ok(changed > 0)
}

/// Make `id` the sole active provider, clearing the flag on every other row in
/// one transaction.
///
/// Clearing the others first keeps the partial-unique index satisfied at every
/// intermediate step. If `id` names no provider the activating update matches no
/// row: committing then would leave ZERO active providers (a dead UI), so the
/// transaction is rolled back and a [`rusqlite::Error::QueryReturnedNoRows`] is
/// returned instead.
///
/// # Errors
///
/// Propagates any `rusqlite` error, and returns
/// [`rusqlite::Error::QueryReturnedNoRows`] when `id` matches no provider.
pub fn set_active(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    // `unchecked_transaction` opens a transaction over a shared `&Connection`
    // (the name is the rusqlite API, unrelated to `unsafe` code — this crate
    // forbids it) so the two flag updates apply atomically.
    let tx = conn.unchecked_transaction()?;
    tx.execute("UPDATE provider SET is_active = 0 WHERE is_active = 1", [])?;
    let activated = tx.execute(
        "UPDATE provider SET is_active = 1 WHERE id = ?1",
        params![id],
    )?;
    if activated == 0 {
        // The id names no row. Dropping `tx` without committing rolls back the
        // clear above, so a stale/unknown id can never strand the store with no
        // active provider.
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    tx.commit()
}

/// Keep what the gateway at `base_url` said about its health, if that is still the
/// provider's address.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn save_health(
    conn: &Connection,
    id: &str,
    base_url: &str,
    health_json: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE provider SET health_json = ?3 WHERE id = ?1 AND base_url = ?2",
        params![id, base_url, health_json],
    )?;
    Ok(())
}

/// Delete a provider.
///
/// Its reference on any `sent` or `draft` row becomes empty. The records of its
/// feed are in the other database and are not touched here: another provider may
/// have the same address, and one without any is forgotten by
/// [`forget_unused`](crate::db::feeds::forget_unused).
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM provider WHERE id = ?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use tempfile::TempDir;

    fn open() -> (TempDir, Database) {
        let dir = TempDir::new().expect("temp dir");
        let db = Database::open(dir.path()).expect("open db");
        (dir, db)
    }

    fn provider(id: &str, is_active: bool) -> Provider {
        Provider {
            id: id.to_string(),
            label: id.to_string(),
            base_url: "https://example.test".to_string(),
            api_key_ref: None,
            account: None,
            capabilities_json: None,
            health_json: None,
            is_active,
            created_at: 1,
        }
    }

    #[test]
    fn set_active_on_an_unknown_id_keeps_the_prior_active_and_reports_not_found() {
        // A stale/unknown id must not clear the active flag on the way to activating
        // a row that does not exist — that would strand the store with zero active
        // providers (a dead UI). The clear rolls back and the call reports not-found.
        let (_d, db) = open();
        let conn = db.get().unwrap();
        insert(&conn, &provider("p1", true)).unwrap();

        let err = set_active(&conn, "ghost").unwrap_err();
        assert!(matches!(err, rusqlite::Error::QueryReturnedNoRows));

        let still = active(&conn)
            .unwrap()
            .expect("p1 stays active after a failed set_active");
        assert_eq!(still.id, "p1");
    }
}
