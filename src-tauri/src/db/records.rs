//! The public records: taking them from a gateway's feed and reading them back.
//!
//! A gateway is believed about two things only: which transaction a record is in,
//! and where that is in the chain. Everything else (whether it is sealed, who
//! signed it, what it replaces) is worked out here from the record's own bytes, so
//! that a hostile or broken gateway cannot put a name on a record.
//!
//! Neither of the two can be checked here, so a record belongs to the feed it came
//! in, and the lists show one feed. A gateway that lied is forgotten together with
//! the connection to it: nothing it said is in the way of what the next one says.
//!
//! Taking a page is in two halves. [`read_page`] does the work, checking the
//! records and their signatures, against what is stored and without a transaction.
//! [`store_page`] writes what came out of it. A page that brings nothing new, which
//! is what a quiet minute looks like, therefore writes nothing.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Deserialize;
use specta::Type;

use cardanowall::hash::sha256;
use cardanowall::poe_standard::{
    validate_poe_record, EncryptionEnvelope, PoeRecord, ValidateResult, ValidatorOptions,
};
use cardanowall::verifier::signatures::verify_record_signatures;

use super::feeds::{Feed, Shown};
use super::identities::parse_iso8601_secs;
use super::models::DbRecord;
use super::Database;
use crate::network::DeploymentNetwork;
use crate::publish::record::hex_sha256;

/// One feed row as the gateway returns it (the SDK `RecordResource` projection).
pub use cardanowall::client::types::RecordResource;

/// The largest record that is taken, as a denial-of-service backstop.
///
/// A record is bounded in practice by Cardano's transaction size (about 16 KB) and
/// the gateway caps it lower still, so 64 KiB is generous.
const MAX_RECORD_BYTES: usize = 64 * 1024;

/// The longest base64 that can decode to [`MAX_RECORD_BYTES`]: 4 characters for
/// every 3 bytes. A longer one is refused before it is decoded.
const MAX_RECORD_B64_LEN: usize = MAX_RECORD_BYTES.div_ceil(3) * 4;

/// The highest block a gateway is believed about. With a block every 20 seconds a
/// chain takes 2700 years to come here, and sums of such heights always fit.
pub(crate) const MAX_HEIGHT: i64 = u32::MAX as i64;

/// The height of a block as a gateway gives it, or `None` if no block has it.
pub(crate) fn height(given: u64) -> Option<i64> {
    i64::try_from(given)
        .ok()
        .filter(|height| *height <= MAX_HEIGHT)
}

/// How many records kept as unreadable are tried again in one transaction.
const RETRY_BATCH: i64 = 100;

/// Who can read the files of a record, as `record.kinds` keeps it: a bit for every kind
/// that is among them.
pub mod kind {
    /// Everyone. A record without files is of this kind too: it hides nothing.
    pub const PUBLIC: i64 = 1;
    /// The recipients it is encrypted to.
    pub const SEALED: i64 = 2;
    /// Whoever has the passphrase.
    pub const PASSPHRASE: i64 = 4;
    /// Nobody can tell who: it is encrypted in a way this version does not know.
    pub const UNKNOWN: i64 = 8;
}

/// What the record's own bytes say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    /// The bits of [`kind`].
    kinds: i64,
    item_count: i64,
    slot_count: i64,
    kem: Option<String>,
    supersedes_tx: Option<String>,
    /// `(item, algorithm, digest)`.
    hashes: Vec<(i64, String, String)>,
    /// Every key with a valid signature, in the order of the signatures.
    signers: Vec<String>,
}

/// Check the record in `cbor` and work out what it says, or `None` if this version
/// of the app cannot read it.
fn read(cbor: &[u8], network: DeploymentNetwork) -> Option<Reading> {
    let record = match validate_poe_record(cbor, &ValidatorOptions::default()) {
        ValidateResult::Ok { record, .. } => *record,
        ValidateResult::Fail { .. } => return None,
    };
    let items = record.items.as_deref().unwrap_or(&[]);

    let mut kinds = if items.is_empty() { kind::PUBLIC } else { 0 };
    let mut slot_count = 0;
    let mut kem = None;
    for item in items {
        kinds |= match &item.enc {
            None => kind::PUBLIC,
            Some(EncryptionEnvelope::Opaque(_)) => kind::UNKNOWN,
            Some(EncryptionEnvelope::Scheme1(enc)) => match enc.slots.as_deref() {
                None => kind::PASSPHRASE,
                Some(slots) => {
                    // The items of a record go to the same recipients, so the first
                    // envelope with slots speaks for all.
                    if slot_count == 0 {
                        slot_count = slots.len() as i64;
                        kem.clone_from(&enc.kem);
                    }
                    kind::SEALED
                }
            },
        };
    }

    let mut hashes = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        for (alg, digest) in &item.hashes {
            hashes.push((idx as i64, alg.clone(), cardanowall::hex::encode(digest)));
        }
    }

    Some(Reading {
        kinds,
        item_count: items.len() as i64,
        slot_count,
        kem,
        supersedes_tx: record
            .supersedes
            .as_ref()
            .map(|tx| cardanowall::hex::encode(tx)),
        hashes,
        signers: signers_of(&record, network),
    })
}

/// Every key with a valid signature on `record`, in the order of the signatures. A
/// signature made by a wallet is bound to the wallet's network, so it is valid only
/// on the chain the record is on.
pub(crate) fn signers_of(record: &PoeRecord, network: DeploymentNetwork) -> Vec<String> {
    let mut signers: Vec<String> = Vec::new();
    for check in verify_record_signatures(record, network.cardano_network()) {
        let Some(signer) = check.signer_pub.filter(|_| check.valid) else {
            continue;
        };
        let signer = signer.to_lowercase();
        if !signers.contains(&signer) {
            signers.push(signer);
        }
    }
    signers
}

/// A record and where a gateway says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    tx_hash: String,
    block_height: i64,
    block_time: i64,
    cbor: Vec<u8>,
}

/// Which transaction a row says its record is in, and the height and the time of its
/// block. `None` if it does not say, or if that cannot be.
fn place_of(row: &RecordResource) -> Option<(String, i64, i64)> {
    let tx_hash = row.tx_hash.as_ref()?.to_ascii_lowercase();
    if tx_hash.len() != 64 || !tx_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let block_height = row.block_height.and_then(height)?;
    // No chain is older than the clock it counts by.
    let block_time = parse_iso8601_secs(row.block_time.as_deref()?).filter(|time| *time >= 0)?;
    Some((tx_hash, block_height, block_time))
}

/// The height of the block that a row says its record is in, if it is a place at all.
pub(crate) fn height_of(row: &RecordResource) -> Option<i64> {
    place_of(row).map(|(_, height, _)| height)
}

/// What a feed row is worth, or `None` if it is not a record on a chain. A gateway
/// may show the caller their own publications before they are in a block; those are
/// followed elsewhere.
fn placed(row: &RecordResource) -> Option<Placed> {
    let (tx_hash, block_height, block_time) = place_of(row)?;
    if row.metadata_cbor_base64.len() > MAX_RECORD_B64_LEN {
        return None;
    }
    let cbor = base64::engine::general_purpose::STANDARD
        .decode(&row.metadata_cbor_base64)
        .ok()
        .filter(|cbor| cbor.len() <= MAX_RECORD_BYTES)?;
    Some(Placed {
        tx_hash,
        block_height,
        block_time,
        cbor,
    })
}

/// What one record of a page changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    New(Placed, Reading),
    /// This version of the app cannot read it.
    Unreadable(Placed),
    /// It is stored, in another block.
    Moved(Placed),
    /// It is stored, and the gateway has this transaction no longer.
    Gone(String),
}

/// What a page of a feed changes, worked out by [`read_page`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    feed_id: i64,
    changes: Vec<Change>,
}

/// About what a new record takes beside its bytes: its rows, and its places in the indexes.
const ROWS_OF_ONE: u64 = 1024;

impl Page {
    /// How many bytes it adds to the records that are here, or a few more or less.
    #[must_use]
    pub fn weight(&self) -> u64 {
        self.changes
            .iter()
            .map(|change| match change {
                Change::New(record, _) | Change::Unreadable(record) => {
                    record.cbor.len() as u64 + ROWS_OF_ONE
                }
                Change::Moved(_) | Change::Gone(_) => 0,
            })
            .sum()
    }
}

/// What [`store_page`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PageOutcome {
    /// Records that were not there before.
    pub inserted: usize,
    /// Records that are in another block now. One that could not be read is in no list,
    /// so its place does not count.
    pub moved: usize,
    /// Records that are gone: the gateway has them no longer, or serves something in their
    /// place that this version of the app cannot read.
    pub removed: usize,
}

/// Work out what a page of `feed` changes: its `rows`, and that there is nothing else in the
/// blocks `whole`. What is stored in one of those and is not among the rows is gone. The
/// chain may have replaced the block, and the transaction with it.
///
/// Rows that are not a record on a chain are passed over: the feed is public, and
/// one bad row must not stop the rest.
///
/// # Errors
///
/// Propagates any `rusqlite` error of reading what is stored.
pub fn read_page(
    conn: &Connection,
    rows: &[RecordResource],
    whole: &[Range<i64>],
    feed: &Feed,
) -> rusqlite::Result<Page> {
    // Of what a page says twice about one transaction, the last counts, like of what
    // two pages say.
    let mut said: HashMap<String, Placed> = HashMap::new();
    let mut order = Vec::new();
    for record in rows.iter().filter_map(placed) {
        let tx_hash = record.tx_hash.clone();
        if said.insert(tx_hash.clone(), record).is_none() {
            order.push(tx_hash);
        }
    }
    // One whose row says nothing that can be used is there all the same.
    let named: HashSet<String> = rows
        .iter()
        .filter_map(|row| Some(row.tx_hash.as_ref()?.to_ascii_lowercase()))
        .collect();
    let mut changes = Vec::new();
    for blocks in whole {
        let there = stored_in(conn, feed.id, blocks)?.into_iter();
        changes.extend(
            there
                .filter(|tx_hash| !named.contains(tx_hash))
                .map(Change::Gone),
        );
    }
    for record in order.iter().filter_map(|tx_hash| said.remove(tx_hash)) {
        match stored(conn, feed.id, &record.tx_hash)? {
            Some(known) if known == record => {}
            Some(known) if known.cbor == record.cbor => changes.push(Change::Moved(record)),
            known => {
                if known.is_some() {
                    // A transaction does not change, so one of the two was wrong. The
                    // gateway stands for what it says now.
                    eprintln!(
                        "a gateway serves other bytes for the known transaction {}",
                        record.tx_hash
                    );
                }
                changes.push(match read(&record.cbor, feed.network) {
                    Some(reading) => Change::New(record, reading),
                    None => Change::Unreadable(record),
                });
            }
        }
    }
    Ok(Page {
        feed_id: feed.id,
        changes,
    })
}

/// What is stored of a transaction of the feed, whether it could be read or not.
fn stored(conn: &Connection, feed_id: i64, tx_hash: &str) -> rusqlite::Result<Option<Placed>> {
    conn.prepare_cached(
        "SELECT r.block_height, r.block_time, b.metadata_cbor \
         FROM record r JOIN record_body b USING (mirror_seq) \
         WHERE r.tx_hash = ?2 AND r.feed_id = ?1 \
         UNION ALL \
         SELECT block_height, block_time, metadata_cbor \
         FROM unreadable_record WHERE feed_id = ?1 AND tx_hash = ?2 \
         LIMIT 1",
    )?
    .query_row(params![feed_id, tx_hash], |row| {
        Ok(Placed {
            tx_hash: tx_hash.to_string(),
            block_height: row.get(0)?,
            block_time: row.get(1)?,
            cbor: row.get(2)?,
        })
    })
    .optional()
}

/// The transactions of the feed that are stored as being in one of the `blocks`.
fn stored_in(
    conn: &Connection,
    feed_id: i64,
    blocks: &Range<i64>,
) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT tx_hash FROM record \
         WHERE feed_id = ?1 AND block_height >= ?2 AND block_height < ?3 \
         UNION ALL \
         SELECT tx_hash FROM unreadable_record \
         WHERE feed_id = ?1 AND block_height >= ?2 AND block_height < ?3",
    )?
    .query_map(params![feed_id, blocks.start, blocks.end], |row| row.get(0))?
    .collect()
}

/// The highest block of the feed that a record is stored in.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn highest_block(conn: &Connection, feed_id: i64) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT MAX(block_height) FROM record WHERE feed_id = ?1")?
        .query_row([feed_id], |row| row.get(0))
}

/// Write what [`read_page`] worked out.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn store_page(tx: &Transaction<'_>, page: &Page) -> rusqlite::Result<PageOutcome> {
    let mut outcome = PageOutcome::default();
    for change in &page.changes {
        match change {
            Change::New(record, reading) => {
                // Another reader of the feed may have been faster since the page was
                // worked out; then there is nothing left to do.
                if stored(tx, page.feed_id, &record.tx_hash)?.as_ref() != Some(record) {
                    remove(tx, page.feed_id, &record.tx_hash)?;
                    insert(tx, page.feed_id, record, reading)?;
                    outcome.inserted += 1;
                }
            }
            Change::Unreadable(record) => {
                if remove(tx, page.feed_id, &record.tx_hash)? {
                    outcome.removed += 1;
                }
                keep_unreadable(tx, page.feed_id, record)?;
            }
            Change::Gone(tx_hash) => {
                if remove(tx, page.feed_id, tx_hash)? {
                    outcome.removed += 1;
                }
            }
            Change::Moved(record) => {
                if put_in_block(tx, page.feed_id, record)? {
                    outcome.moved += 1;
                }
            }
        }
    }
    Ok(outcome)
}

fn insert(
    tx: &Transaction<'_>,
    feed_id: i64,
    record: &Placed,
    reading: &Reading,
) -> rusqlite::Result<()> {
    let mirror_seq: i64 = tx
        .prepare_cached(
            "INSERT INTO record \
             (feed_id, tx_hash, block_height, block_time, kinds, item_count, slot_count, kem, \
              supersedes_tx, digest) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) RETURNING mirror_seq",
        )?
        .query_row(
            params![
                feed_id,
                record.tx_hash,
                record.block_height,
                record.block_time,
                reading.kinds,
                reading.item_count,
                reading.slot_count,
                reading.kem,
                reading.supersedes_tx,
                sha256(&record.cbor),
            ],
            |row| row.get(0),
        )?;
    tx.prepare_cached("INSERT INTO record_body (mirror_seq, metadata_cbor) VALUES (?1, ?2)")?
        .execute(params![mirror_seq, record.cbor])?;
    let mut signer = tx.prepare_cached(
        "INSERT INTO record_signer (mirror_seq, position, ed25519_pub, block_time) \
         VALUES (?1, ?2, ?3, ?4)",
    )?;
    for (position, ed25519_pub) in reading.signers.iter().enumerate() {
        signer.execute(params![
            mirror_seq,
            position as i64,
            ed25519_pub,
            record.block_time
        ])?;
    }
    let mut hash = tx.prepare_cached(
        "INSERT INTO record_hash (mirror_seq, item_idx, alg, digest_hex) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for (item_idx, alg, digest_hex) in &reading.hashes {
        hash.execute(params![mirror_seq, item_idx, alg, digest_hex])?;
    }
    Ok(())
}

/// The tables with a row, or several, for each record.
const BESIDE_A_RECORD: [&str; 4] = ["record_body", "record_signer", "record_hash", "inbox_match"];

/// Remove what is stored of a transaction of the feed, if anything is. Returns whether
/// there was a record that could be read.
fn remove(tx: &Transaction<'_>, feed_id: i64, tx_hash: &str) -> rusqlite::Result<bool> {
    let of_it = "SELECT mirror_seq FROM record WHERE tx_hash = ?2 AND feed_id = ?1";
    for table in BESIDE_A_RECORD {
        tx.prepare_cached(&format!(
            "DELETE FROM {table} WHERE mirror_seq IN ({of_it})"
        ))?
        .execute(params![feed_id, tx_hash])?;
    }
    let remove_from = |table: &str| {
        tx.prepare_cached(&format!(
            "DELETE FROM {table} WHERE feed_id = ?1 AND tx_hash = ?2"
        ))?
        .execute(params![feed_id, tx_hash])
    };
    remove_from("unreadable_record")?;
    Ok(remove_from("record")? > 0)
}

/// Remove up to `limit` records of a feed. Returns whether that were the last ones.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn remove_some(
    tx: &Transaction<'_>,
    feed_id: i64,
    limit: usize,
) -> rusqlite::Result<bool> {
    let some_of = |table: &str, id: &str| -> rusqlite::Result<Vec<i64>> {
        tx.prepare_cached(&format!(
            "SELECT {id} FROM {table} WHERE feed_id = ?1 LIMIT ?2"
        ))?
        .query_map(params![feed_id, limit as i64], |row| row.get(0))?
        .collect()
    };
    let records = some_of("record", "mirror_seq")?;
    for table in BESIDE_A_RECORD.into_iter().chain(["record"]) {
        let mut remove =
            tx.prepare_cached(&format!("DELETE FROM {table} WHERE mirror_seq = ?1"))?;
        for mirror_seq in &records {
            remove.execute(params![mirror_seq])?;
        }
    }
    let unreadable = some_of("unreadable_record", "id")?;
    let mut remove = tx.prepare_cached("DELETE FROM unreadable_record WHERE id = ?1")?;
    for id in &unreadable {
        remove.execute(params![id])?;
    }
    Ok(records.len() < limit && unreadable.len() < limit)
}

/// Give a stored record its new place in the chain, everywhere the place is
/// repeated. Returns whether it is one that could be read.
fn put_in_block(tx: &Transaction<'_>, feed_id: i64, record: &Placed) -> rusqlite::Result<bool> {
    let Placed {
        tx_hash,
        block_height,
        block_time,
        ..
    } = record;
    let put = |table: &str| {
        tx.execute(
            &format!(
                "UPDATE {table} SET block_height = ?3, block_time = ?4 \
                 WHERE feed_id = ?1 AND tx_hash = ?2"
            ),
            params![feed_id, tx_hash, block_height, block_time],
        )
    };
    put("unreadable_record")?;
    if put("record")? == 0 {
        return Ok(false);
    }
    for table in ["record_signer", "inbox_match"] {
        tx.execute(
            &format!(
                "UPDATE {table} SET block_time = ?3 WHERE mirror_seq = \
                 (SELECT mirror_seq FROM record WHERE feed_id = ?1 AND tx_hash = ?2)"
            ),
            params![feed_id, tx_hash, block_time],
        )?;
    }
    Ok(true)
}

fn keep_unreadable(tx: &Transaction<'_>, feed_id: i64, record: &Placed) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO unreadable_record \
         (feed_id, tx_hash, block_height, block_time, metadata_cbor) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            feed_id,
            record.tx_hash,
            record.block_height,
            record.block_time,
            record.cbor
        ],
    )?;
    Ok(())
}

/// Try the records of a feed that could not be read once more, if the last to try was
/// another version of the app. `readable` hears how many can be read now, as often as
/// some are stored.
///
/// # Errors
///
/// Returns the first database error. What was read until then stays, and the rest
/// is tried again.
pub fn read_unreadable_again(
    db: &Database,
    feed: &Feed,
    app_version: &str,
    mut readable: impl FnMut(usize),
) -> anyhow::Result<()> {
    let tried: Option<String> = db.get()?.query_row(
        "SELECT tried_by_version FROM feed WHERE id = ?1",
        params![feed.id],
        |row| row.get(0),
    )?;
    if tried.as_deref() == Some(app_version) {
        return Ok(());
    }

    let mut after = 0;
    loop {
        let batch: Vec<(i64, Vec<u8>)> = {
            let conn = db.get()?;
            let mut stmt = conn.prepare(
                "SELECT id, metadata_cbor FROM unreadable_record \
                 WHERE feed_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![feed.id, after, RETRY_BATCH], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let Some((last, _)) = batch.last() else {
            break;
        };
        after = *last;

        let read_now: Vec<_> = batch
            .into_iter()
            .filter_map(|(id, cbor)| {
                let reading = read(&cbor, feed.network)?;
                Some((id, cbor, reading))
            })
            .collect();
        let stored = db.with_tx(|tx| {
            let mut stored = 0;
            for (id, cbor, reading) in read_now {
                // Only what was looked at: another reader may have been here since, or
                // the gateway may have said something else of the transaction. Where it
                // is in the chain is taken as it is known now.
                let record = tx
                    .query_row(
                        "DELETE FROM unreadable_record WHERE id = ?1 AND metadata_cbor = ?2 \
                         RETURNING tx_hash, block_height, block_time",
                        params![id, cbor],
                        |row| {
                            Ok(Placed {
                                tx_hash: row.get(0)?,
                                block_height: row.get(1)?,
                                block_time: row.get(2)?,
                                cbor: cbor.clone(),
                            })
                        },
                    )
                    .optional()?;
                if let Some(record) = record {
                    insert(tx, feed.id, &record, &reading)?;
                    stored += 1;
                }
            }
            Ok(stored)
        })?;
        readable(stored);
    }

    db.get()?.execute(
        "UPDATE feed SET tried_by_version = ?2 WHERE id = ?1",
        params![feed.id, app_version],
    )?;
    Ok(())
}

/// The columns [`row_to_record`] reads, over `record` as `r`.
///
/// The depth counts from the highest block the record's own gateway has reported, so
/// it grows without a write to the record.
pub(super) const SELECT_COLS: &str =
    "r.mirror_seq, r.tx_hash, (SELECT network FROM feed WHERE feed.id = r.feed_id), \
     r.block_height, r.block_time, \
     COALESCE(MAX(0, (SELECT tip_height FROM feed WHERE feed.id = r.feed_id) \
                      - r.block_height + 1), 0), \
     r.kinds, r.item_count, r.slot_count, r.kem, \
     (SELECT ed25519_pub FROM record_signer s WHERE s.mirror_seq = r.mirror_seq \
      ORDER BY s.position LIMIT 1), \
     r.supersedes_tx, lower(hex(r.digest))";

/// The number of columns in [`SELECT_COLS`], for a query that adds its own.
pub(super) const COLUMNS: usize = 13;

pub(super) fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<DbRecord> {
    Ok(DbRecord {
        mirror_seq: row.get(0)?,
        tx_hash: row.get(1)?,
        network: row.get(2)?,
        block_height: row.get(3)?,
        block_time: row.get(4)?,
        num_confirmations: row.get(5)?,
        kinds: row.get(6)?,
        item_count: row.get(7)?,
        slot_count: row.get(8)?,
        kem: row.get(9)?,
        signer_ed25519: row.get(10)?,
        supersedes_tx: row.get(11)?,
        sha256: row.get(12)?,
    })
}

/// The record in a transaction.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, shown: Shown, tx_hash: &str) -> rusqlite::Result<Option<DbRecord>> {
    conn.prepare_cached(&format!(
        "SELECT {SELECT_COLS} FROM record r WHERE r.tx_hash = ?1 AND r.feed_id = ?2"
    ))?
    .query_row(params![tx_hash, shown.feed_id], row_to_record)
    .optional()
}

/// A record together with its own bytes: the canonical CBOR that is in the
/// transaction.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get_with_body(
    conn: &Connection,
    shown: Shown,
    tx_hash: &str,
) -> rusqlite::Result<Option<(DbRecord, Vec<u8>)>> {
    let found = conn
        .query_row(
            &format!(
                "SELECT {SELECT_COLS}, b.metadata_cbor \
             FROM record r JOIN record_body b USING (mirror_seq) \
             WHERE r.tx_hash = ?1 AND r.feed_id = ?2"
            ),
            params![tx_hash, shown.feed_id],
            |row| Ok((row_to_record(row)?, row.get::<_, Vec<u8>>(COLUMNS)?)),
        )
        .optional()?;
    // The list and the search go by the digest. Bytes that have another one are not those of
    // any record, whatever they say.
    Ok(found.filter(|(record, body)| record.sha256 == hex_sha256(body)))
}

/// Which record of a list or a page the user means: the one with these bytes, in this
/// transaction. What a gateway says of a transaction can change while it is shown, and
/// another gateway can say something else of it. Nobody meant that.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
pub struct RecordKey {
    /// The transaction.
    pub tx_hash: String,
    /// The SHA-256 of the record's bytes (hex).
    pub sha256: String,
}

/// The very record `key`, with its bytes.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get_exact(
    conn: &Connection,
    shown: Shown,
    key: &RecordKey,
) -> rusqlite::Result<Option<(DbRecord, Vec<u8>)>> {
    let found = get_with_body(conn, shown, &key.tx_hash)?;
    Ok(found.filter(|(record, _)| record.sha256 == key.sha256))
}

/// The records that say they replace the one in `tx_hash`, and whether each has a
/// signer in common with it. Those that have come first, then the newer.
///
/// Anyone can say that their record replaces any other, as often as they like, so
/// no more than `limit` are returned.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn successors(
    conn: &Connection,
    shown: Shown,
    tx_hash: &str,
    limit: i64,
) -> rusqlite::Result<Vec<DbRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS}, EXISTS ( \
           SELECT 1 FROM record_signer theirs \
           JOIN record_signer ours USING (ed25519_pub) \
           JOIN record replaced ON replaced.mirror_seq = ours.mirror_seq \
           WHERE theirs.mirror_seq = r.mirror_seq \
             AND replaced.tx_hash = ?1 AND replaced.feed_id = ?2 \
         ) AS same_signer \
         FROM record r WHERE r.supersedes_tx = ?1 AND r.feed_id = ?2 \
         ORDER BY same_signer DESC, r.block_time DESC, r.mirror_seq DESC LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![tx_hash, shown.feed_id, limit], row_to_record)?;
    rows.collect()
}

/// The keys (hex) that signed both of two records, given by their `mirror_seq`, in the
/// order of the first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn shared_signers(conn: &Connection, one: i64, other: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT ours.ed25519_pub FROM record_signer ours \
           JOIN record_signer theirs USING (ed25519_pub) \
         WHERE ours.mirror_seq = ?1 AND theirs.mirror_seq = ?2 \
         GROUP BY ours.ed25519_pub ORDER BY min(ours.position)",
    )?;
    let keys = stmt.query_map(params![one, other], |row| row.get(0))?;
    keys.collect()
}

/// What the Explorer narrows its list to. An empty field narrows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowseFilter {
    /// One of [`kind`], which some file of the record is.
    pub kind: Option<i64>,
    /// Any of the record's signers, by the key in hex.
    pub signer: Option<String>,
    /// The lowest block height.
    pub block_min: Option<i64>,
    /// The highest block height.
    pub block_max: Option<i64>,
    /// The earliest block time (unix seconds).
    pub time_min: Option<i64>,
    /// The latest block time (unix seconds).
    pub time_max: Option<i64>,
}

/// Where a page of records ends: the `(block_time, mirror_seq)` of its last one.
/// The next page starts below it.
pub type RecordCursor = (i64, i64);

/// A page of the records, the newest block first. Within a block, and
/// between blocks of one second, the later arrival comes first, so the order is
/// complete and paging neither repeats nor skips.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn browse(
    conn: &Connection,
    shown: Shown,
    filter: &BrowseFilter,
    after: Option<RecordCursor>,
    limit: i64,
) -> rusqlite::Result<Vec<DbRecord>> {
    // One signer's records are read in order from the index of signers, which has
    // the time as well; everything else from the index of records.
    let (from, time, seq) = match filter.signer {
        Some(_) => (
            "record_signer s CROSS JOIN record r ON r.mirror_seq = s.mirror_seq",
            "s.block_time",
            "s.mirror_seq",
        ),
        None => ("record r", "r.block_time", "r.mirror_seq"),
    };
    let mut clauses = vec!["r.feed_id = ?".to_string()];
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(shown.feed_id)];
    let mut narrow = |clause: String, values: Vec<Box<dyn rusqlite::ToSql>>| {
        clauses.push(clause);
        binds.extend(values);
    };
    if let Some(signer) = &filter.signer {
        narrow(
            "s.ed25519_pub = ?".into(),
            vec![Box::new(signer.to_ascii_lowercase())],
        );
    }
    if let Some((block_time, mirror_seq)) = after {
        narrow(
            format!("({time}, {seq}) < (?, ?)"),
            vec![Box::new(block_time), Box::new(mirror_seq)],
        );
    }
    for (clause, value) in [
        ("r.kinds & ? <> 0".to_string(), filter.kind),
        ("r.block_height >= ?".to_string(), filter.block_min),
        ("r.block_height <= ?".to_string(), filter.block_max),
        (format!("{time} >= ?"), filter.time_min),
        (format!("{time} <= ?"), filter.time_max),
    ] {
        if let Some(value) = value {
            narrow(clause, vec![Box::new(value)]);
        }
    }
    binds.push(Box::new(limit));

    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM {from} WHERE {} ORDER BY {time} DESC, {seq} DESC LIMIT ?",
        clauses.join(" AND ")
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(binds), row_to_record)?;
    rows.collect()
}

/// How many records there are.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn count(conn: &Connection, shown: Shown) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM record WHERE feed_id = ?1",
        params![shown.feed_id],
        |row| row.get(0),
    )
}

/// A sealed record for the trial-decrypt scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRecord {
    /// The record's place in the order of arrival.
    pub mirror_seq: i64,
    /// The record's own bytes.
    pub metadata_cbor: Vec<u8>,
}

/// The records with something sealed to recipients in them whose `mirror_seq` is in
/// `(after_seq, up_to_seq]`, in the order of arrival, at most `limit`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list_sealed_for_scan(
    conn: &Connection,
    after_seq: i64,
    up_to_seq: i64,
    limit: i64,
) -> rusqlite::Result<Vec<ScanRecord>> {
    // The condition on the kinds is written as in the index of the sealed records.
    let mut stmt = conn.prepare_cached(
        "SELECT r.mirror_seq, b.metadata_cbor \
         FROM record r JOIN record_body b USING (mirror_seq) \
         WHERE r.kinds & 2 <> 0 AND r.mirror_seq > ?1 AND r.mirror_seq <= ?2 \
         ORDER BY r.mirror_seq LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![after_seq, up_to_seq, limit], |row| {
        Ok(ScanRecord {
            mirror_seq: row.get(0)?,
            metadata_cbor: row.get(1)?,
        })
    })?;
    rows.collect()
}

/// The highest `mirror_seq`, or `None` when there are no records. A scan covers what
/// is up to it when it starts; what arrives meanwhile is above, for the next one.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn max_mirror_seq(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT MAX(mirror_seq) FROM record", [], |row| row.get(0))
}

/// Take a page in one step, for a test that needs records to be there.
#[cfg(test)]
pub fn take_page(
    db: &Database,
    rows: &[RecordResource],
    base_url: &str,
    network: DeploymentNetwork,
) -> anyhow::Result<PageOutcome> {
    let feed = db.with_tx(|tx| super::feeds::get_or_create(tx, base_url, network))?;
    let page = read_page(&*db.get()?, rows, &[], &feed)?;
    db.with_tx(|tx| store_page(tx, &page))
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
