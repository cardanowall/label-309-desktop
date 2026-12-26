//! The local Sent ledger, keyed by the opaque gateway publish id.
//!
//! There is no firehose on the desktop; the per-record lifecycle SSE plus a
//! catch-up poll feed this table. A row is inserted at publish (carrying the exact
//! canonical record bytes it published) and moves forward through its status as the
//! gateway reports progress ([`follow`]). Only a confirmation can be taken back, by an
//! answer that was given after it ([`follow_confirmed`]).

use rusqlite::{
    named_params, params, Connection, OptionalExtension, Transaction, TransactionBehavior,
};

use super::feeds::Shown;
use super::identities;
use super::models::{DbRecord, SentRow};
use super::records::{self, RecordCursor};
use super::sought::Sought;

/// Who can read the files of a publication, as `sent.scheme` keeps it. All of them are
/// sealed in the same way.
pub mod scheme {
    /// Everyone.
    pub const OPEN: i64 = 0;
    /// The recipients.
    pub const SEALED: i64 = 1;
    /// Whoever has the passphrase.
    pub const PASSPHRASE: i64 = 2;
}

/// The lifecycle rank used to enforce forward-only status writes. A higher rank
/// is "later"; an update may only move a row to a rank `>=` its current one. The
/// four post-publish wire statuses map onto a strict order, with the local-only
/// pre-publish states ranked below them so any wire status supersedes them.
///
/// `failed` is terminal and ranks at the top alongside `confirmed`: once a row is
/// in either terminal state a later non-terminal frame (a reconnect snapshot
/// racing a terminal one) can never regress it.
fn status_rank(status: &str) -> i64 {
    match status {
        "drafting" => 0,
        "queued" => 1,
        "submitting" => 2,
        "confirming" => 3,
        // Both terminal states share the top rank: neither can be regressed, and a
        // `confirmed` frame never downgrades a `failed` row (or vice versa).
        "confirmed" | "failed" => 4,
        // An unknown status sorts below every known one so a malformed frame can
        // never advance (or regress) a row.
        _ => -1,
    }
}

fn row_to_sent(row: &rusqlite::Row<'_>) -> rusqlite::Result<SentRow> {
    Ok(SentRow {
        poe_id: row.get(0)?,
        network: row.get(1)?,
        tx_hash: row.get(2)?,
        provider_id: row.get(3)?,
        identity_id: row.get(4)?,
        status: row.get(5)?,
        scheme: row.get(6)?,
        signed: row.get(7)?,
        recipients_json: row.get(8)?,
        cost_usd_micros: row.get(9)?,
        balance_after: row.get(10)?,
        created_at: row.get(11)?,
        confirmed_at: row.get(12)?,
        failure_code: row.get(13)?,
        record_cbor: row.get(14)?,
        record_sha256: row.get(15)?,
        supersedes_tx: row.get(16)?,
        chain_verified: row.get(17)?,
        chain_verified_at: row.get(18)?,
        chain_mismatch: row.get(19)?,
        item_count: row.get(20)?,
    })
}

/// The columns [`row_to_sent`] reads, over `sent` as `s`. A gateway that has another address
/// by now is not the one it went to.
const SELECT_COLS: &str = "s.poe_id, s.network, s.tx_hash, \
     (SELECT p.id FROM provider p WHERE p.id = s.provider_id AND p.base_url = s.gateway_url), \
     s.identity_id, \
     s.status, s.scheme, s.signed, s.recipients_json, s.cost_usd_micros, s.balance_after, \
     s.created_at, s.confirmed_at, s.failure_code, s.record_cbor, s.record_sha256, \
     s.supersedes_tx, s.chain_verified, s.chain_verified_at, s.chain_mismatch, \
     s.item_count";

/// The number of columns in [`SELECT_COLS`], for a query that adds its own.
const COLUMNS: usize = 21;

/// The statuses a tracker treats as terminal: no further lifecycle frames are
/// expected, so reconciliation never (re)starts a tracker for these rows.
pub const TERMINAL_STATUSES: [&str; 2] = ["confirmed", "failed"];

/// SQL that says whether the record of the row `s` of Sent is published, or on its way. A
/// gateway may call one failed that is on the chain all the same.
pub const IS_PUBLISHED: &str = "(s.status <> 'failed' OR s.chain_verified = 1)";

/// What becomes of a row that is there already when the same record comes again: it only
/// moves forward, and learns what it did not know. The transaction is the one that was named
/// with the later status. Whoever uses it says when it is not the same record, for of another
/// one under its id it takes nothing.
fn forward() -> String {
    let rank = |status: &str| {
        format!(
            "(CASE {status} \
               WHEN 'drafting' THEN 0 WHEN 'queued' THEN 1 \
               WHEN 'submitting' THEN 2 WHEN 'confirming' THEN 3 \
               WHEN 'confirmed' THEN 4 WHEN 'failed' THEN 4 ELSE -1 END)"
        )
    };
    let is_later = format!("{} > {}", rank("excluded.status"), rank("status"));
    // As in `change`.
    let is_of_no_use =
        format!("({is_later}) AND (excluded.status = 'failed' OR excluded.tx_hash <> tx_hash)");
    let found = ["chain_verified", "chain_verified_at", "chain_mismatch"]
        .map(|it| format!("{it} = CASE WHEN {is_of_no_use} THEN NULL ELSE {it} END, "))
        .concat();
    format!(
        "ON CONFLICT(poe_id) DO UPDATE SET \
           status = CASE WHEN {is_later} THEN excluded.status ELSE status END, \
           tx_hash = CASE WHEN {is_later} THEN COALESCE(excluded.tx_hash, tx_hash) \
             ELSE COALESCE(tx_hash, excluded.tx_hash) END, \
           {found}{LEARNT}"
    )
}

/// What a row learns of the same record when it did not know it yet.
const LEARNT: &str = "\
       failure_code = CASE \
           WHEN status <> 'confirmed' AND (status = 'failed' OR excluded.status = 'failed') \
             THEN COALESCE(failure_code, excluded.failure_code) ELSE failure_code END, \
       confirmed_at = CASE \
           WHEN status <> 'failed' AND (status = 'confirmed' OR excluded.status = 'confirmed') \
             THEN COALESCE(confirmed_at, excluded.confirmed_at) ELSE confirmed_at END, \
       balance_after = COALESCE(balance_after, excluded.balance_after), \
       gateway_url = \
         CASE WHEN provider_id IS NULL THEN excluded.gateway_url ELSE gateway_url END, \
       provider_id = COALESCE(provider_id, excluded.provider_id), \
       identity_id = COALESCE(identity_id, excluded.identity_id)";

/// Write down a publication the gateway has accepted. Returns `false`, and writes nothing,
/// when another record has its id already.
///
/// The gateway answers with the same id every time the same record is sent, so there can
/// be a row, and it may know more by now than this answer says. Such a row only moves
/// forward: the status by its rank, and the hash, the balance and the end of it by what
/// was not known yet. `confirmed_at` belongs to a confirmed row alone and `failure_code`
/// to a failed one. What was published stays as it was written first.
///
/// An identity or a gateway that was removed meanwhile is left out, as it is from every
/// row it was in.
///
/// Idempotent, so it is safe under [`crate::db::with_busy_retry`].
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn insert(conn: &Connection, row: &SentRow) -> rusqlite::Result<bool> {
    let written = conn.execute(
        &format!(
            "INSERT INTO sent \
         (poe_id, tx_hash, provider_id, identity_id, status, scheme, signed, \
          recipients_json, cost_usd_micros, balance_after, created_at, confirmed_at, \
          failure_code, record_cbor, record_sha256, supersedes_tx, network, item_count, \
          gateway_url) \
         VALUES (?1, ?2, (SELECT id FROM provider WHERE id = ?3), \
          (SELECT id FROM identity_meta WHERE id = ?4), ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, \
          ?13, ?14, ?15, ?16, ?17, ?18, (SELECT base_url FROM provider WHERE id = ?3)) \
         {} WHERE sent.record_sha256 = excluded.record_sha256 \
           AND sent.network = excluded.network",
            forward()
        ),
        params![
            row.poe_id,
            row.tx_hash,
            row.provider_id,
            row.identity_id,
            row.status,
            row.scheme,
            row.signed,
            row.recipients_json,
            row.cost_usd_micros,
            row.balance_after,
            row.created_at,
            row.confirmed_at,
            row.failure_code,
            row.record_cbor,
            row.record_sha256,
            row.supersedes_tx,
            row.network,
            row.item_count,
        ],
    )?;
    Ok(written > 0)
}

/// Whether the row `here` is of the same record as the row `there` of an attached database:
/// the bytes are the same, on the same chain, and by the same account as far as both say.
/// Not every gateway gives an id that nobody else does. `gateway` is the SQL that says
/// which gateway here the one of `there` is.
pub(super) fn same_record(here: &str, there: &str, gateway: &str) -> String {
    format!(
        "{here}.record_sha256 = {there}.record_sha256 AND {here}.network = {there}.network \
         AND COALESCE({here}.provider_id = {gateway}, true)"
    )
}

/// Take the rows of `archive.sent`, an attached database that has the same tables. A row
/// that is here already goes on like in [`insert`]. That a record is on the chain as it was
/// sent is not taken over: it is found out again here. `gateway` and `identity` are the SQL
/// that says which row here `s.provider_id` and `s.identity_id` mean. Returns how many rows
/// are new, and how many went on.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn take_archived(
    conn: &Connection,
    gateway: &str,
    identity: &str,
) -> rusqlite::Result<(u32, u32)> {
    let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, u32>(0));
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE sent_before AS \
           SELECT h.poe_id, h.status, h.tx_hash, {same} AS is_same \
           FROM main.sent h JOIN archive.sent s USING (poe_id); \
         INSERT INTO main.sent \
         (poe_id, network, tx_hash, provider_id, identity_id, status, scheme, signed, \
          item_count, recipients_json, cost_usd_micros, balance_after, created_at, \
          confirmed_at, failure_code, record_cbor, record_sha256, supersedes_tx, \
          gateway_url) \
         SELECT s.poe_id, s.network, s.tx_hash, {gateway}, {identity}, s.status, s.scheme, \
          s.signed, s.item_count, s.recipients_json, s.cost_usd_micros, s.balance_after, \
          s.created_at, s.confirmed_at, s.failure_code, s.record_cbor, s.record_sha256, \
          s.supersedes_tx, s.gateway_url \
         FROM archive.sent s \
         WHERE s.poe_id NOT IN (SELECT poe_id FROM sent_before WHERE is_same IS NOT true) \
         {forward};",
        same = same_record("h", "s", gateway),
        forward = forward(),
    ))?;
    let new =
        "SELECT COUNT(*) FROM archive.sent WHERE poe_id NOT IN (SELECT poe_id FROM sent_before)";
    let updated = "SELECT COUNT(*) FROM main.sent s JOIN sent_before b USING (poe_id) \
         WHERE (s.status, s.tx_hash) IS NOT (b.status, b.tx_hash)";
    Ok((count(new)?, count(updated)?))
}

/// What it means that a gateway calls a record `status` and names this transaction for it.
///
/// A record is confirmed in a transaction. One that is said to be without that it is known
/// which one has still to be followed, for nobody could check it.
#[must_use]
pub fn anchored<'a>(status: &'a str, tx_hash: Option<&str>) -> &'a str {
    if status == "confirmed" && tx_hash.is_none() {
        "confirming"
    } else {
        status
    }
}

/// What a gateway has said of a record.
#[derive(Debug, Clone, Copy)]
pub struct News<'a> {
    /// How far it is.
    pub status: &'a str,
    /// The transaction it is in, if that was said.
    pub tx_hash: Option<&'a str>,
    /// Why it has failed, if it has and that was said.
    pub failure_code: Option<&'a str>,
    /// When it was said (unix seconds).
    pub at: i64,
}

/// How far a record is, as far as it is known here. `confirmed_at` belongs to a confirmed
/// one alone, and `failure_code` to a failed one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Standing {
    status: String,
    tx_hash: Option<String>,
    confirmed_at: Option<i64>,
    failure_code: Option<String>,
}

impl Standing {
    /// Let it have what belongs to its status, as far as `news` of the same status says it.
    fn complete(&mut self, news: &News<'_>) {
        if self.status != news.status {
            return;
        }
        match self.status.as_str() {
            "confirmed" => {
                self.confirmed_at.get_or_insert(news.at);
            }
            "failed" if self.failure_code.is_none() => {
                self.failure_code = news.failure_code.map(str::to_string);
            }
            _ => {}
        }
    }
}

/// Have `with` change how far a record is. Returns whether it is another one now. What was
/// found of the record on the chain is of no use when it is in another transaction, on the
/// chain no more, or said to have failed: it may have been there before that.
fn change(
    conn: &Connection,
    poe_id: &str,
    with: impl FnOnce(&mut Standing),
) -> rusqlite::Result<bool> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let was = tx
        .query_row(
            "SELECT status, tx_hash, confirmed_at, failure_code FROM sent WHERE poe_id = ?1",
            [poe_id],
            |row| {
                Ok(Standing {
                    status: row.get(0)?,
                    tx_hash: row.get(1)?,
                    confirmed_at: row.get(2)?,
                    failure_code: row.get(3)?,
                })
            },
        )
        .optional()?;
    let Some(was) = was else {
        return Ok(false);
    };
    let mut is = was.clone();
    with(&mut is);
    if is == was {
        return Ok(false);
    }
    let has_moved = was.tx_hash.is_some() && is.tx_hash != was.tx_hash;
    let has_left = was.status == "confirmed" && is.status != "confirmed";
    let has_failed = was.status != "failed" && is.status == "failed";
    tx.execute(
        "UPDATE sent SET status = ?2, tx_hash = ?3, confirmed_at = ?4, failure_code = ?5 \
         WHERE poe_id = ?1",
        params![
            poe_id,
            is.status,
            is.tx_hash,
            is.confirmed_at,
            is.failure_code
        ],
    )?;
    if has_moved || has_left || has_failed {
        tx.execute(
            "UPDATE sent SET chain_verified = NULL, chain_verified_at = NULL, \
             chain_mismatch = NULL WHERE poe_id = ?1",
            [poe_id],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

/// Write down what a gateway says of a record that is on its way. Returns whether that
/// was news.
///
/// The status only moves forward, for a frame of an earlier connection can come late: a
/// `submitting` does not undo a `confirming`, and neither `confirmed` nor `failed` is undone
/// at all. The transaction is the one that was named last until then. A gateway puts a
/// record into another one when the chain has dropped the first.
///
/// `asked` is the transaction the gateway was asked about, if it was asked about one and not
/// about the record. What it says does not count when the record is in another one by now.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn follow(
    conn: &Connection,
    poe_id: &str,
    asked: Option<&str>,
    news: &News<'_>,
) -> rusqlite::Result<bool> {
    change(conn, poe_id, |record| {
        if asked.is_some() && record.tx_hash.as_deref() != asked {
            return;
        }
        let is_final = TERMINAL_STATUSES.contains(&record.status.as_str());
        if status_rank(news.status) > status_rank(&record.status) {
            record.status = news.status.to_string();
        }
        if let Some(tx_hash) = news.tx_hash {
            if !is_final || record.tx_hash.is_none() {
                record.tx_hash = Some(tx_hash.to_string());
            }
        }
        record.complete(news);
    })
}

/// How long after a record was confirmed the gateway has to say it again for it to be
/// settled. An hour is some 180 blocks.
const SETTLING_SECONDS: i64 = 60 * 60;

/// Write down what a gateway says of a record that was confirmed when it was asked, in the
/// transaction `had`. Returns whether that was news.
///
/// Unlike in [`follow`] a confirmation can be taken back here, for the gateway has said this
/// after it had confirmed the record. The record is then on its way again, or has failed.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn follow_confirmed(
    conn: &Connection,
    poe_id: &str,
    had: &str,
    news: &News<'_>,
) -> rusqlite::Result<bool> {
    let is_there = news.status == "confirmed" && news.tx_hash.is_none_or(|it| it == had);
    if is_there {
        conn.execute(
            "UPDATE sent SET settled = 1 WHERE poe_id = ?1 AND status = 'confirmed' \
             AND tx_hash = ?2 AND confirmed_at <= ?3",
            params![poe_id, had, news.at - SETTLING_SECONDS],
        )?;
        return Ok(false);
    }
    change(conn, poe_id, |record| {
        let is_known = status_rank(news.status) >= status_rank("submitting");
        if !is_known || record.status != "confirmed" || record.tx_hash.as_deref() != Some(had) {
            return;
        }
        record.status = news.status.to_string();
        record.confirmed_at = None;
        // One that is to be sent again is in no transaction until the gateway names one.
        if news.tx_hash.is_some() || news.status == "submitting" {
            record.tx_hash = news.tx_hash.map(str::to_string);
        }
        record.complete(news);
    })
}

/// A record that is in a transaction, and whose gateway can be asked how it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InTransaction {
    /// Its id.
    pub poe_id: String,
    /// The gateway it was sent to.
    pub provider_id: String,
    /// The transaction it is in, as far as it is known here.
    pub tx_hash: String,
}

/// The confirmed records that are not settled, the earliest first, as far as their gateway
/// can be asked. However long ago one was confirmed, it is here until the gateway has said it
/// again: the app may have been closed since. See [`follow_confirmed`].
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list_unsettled(conn: &Connection) -> rusqlite::Result<Vec<InTransaction>> {
    conn.prepare(
        "SELECT s.poe_id, s.provider_id, s.tx_hash FROM sent s \
         JOIN provider p ON p.id = s.provider_id AND p.base_url = s.gateway_url \
           AND p.api_key_ref IS NOT NULL \
         WHERE s.status = 'confirmed' AND s.settled = 0 AND s.tx_hash IS NOT NULL \
         ORDER BY s.confirmed_at, s.poe_id",
    )?
    .query_map([], |row| {
        Ok(InTransaction {
            poe_id: row.get(0)?,
            provider_id: row.get(1)?,
            tx_hash: row.get(2)?,
        })
    })?
    .collect()
}

/// Fetch a Sent row by publish id.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, poe_id: &str) -> rusqlite::Result<Option<SentRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM sent s WHERE s.poe_id = ?1"),
        params![poe_id],
        row_to_sent,
    )
    .optional()
}

/// Whether a record was sent through this gateway, at whatever address it has now.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn went_through(conn: &Connection, poe_id: &str, provider_id: &str) -> rusqlite::Result<bool> {
    let mut found = conn.prepare("SELECT 1 FROM sent WHERE poe_id = ?1 AND provider_id = ?2")?;
    found.exists([poe_id, provider_id])
}

/// The gateway has moved from `before` to `now`, and is the same one: what was sent to it is
/// asked about there.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn move_with_gateway(
    conn: &Connection,
    provider_id: &str,
    before: &str,
    now: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sent SET gateway_url = ?3 WHERE provider_id = ?1 AND gateway_url = ?2",
        [provider_id, before, now],
    )?;
    Ok(())
}

/// Every row that is not in a terminal state, for the trackers to be attached to.
///
/// The oldest come first. There are fewer trackers than there may be rows, and a
/// row that waits longest must not wait behind every new one.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list_non_terminal(conn: &Connection) -> rusqlite::Result<Vec<SentRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM sent s \
         WHERE s.status NOT IN ('confirmed', 'failed') ORDER BY s.created_at, s.poe_id"
    ))?;
    let rows = stmt.query_map([], row_to_sent)?;
    rows.collect()
}

/// The records of a publication that are in Sent, in its order.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn of_publication(conn: &Connection, id: &str) -> rusqlite::Result<Vec<SentRow>> {
    conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM sent_part p JOIN sent s ON s.poe_id = p.poe_id \
         WHERE p.publication_id = ?1 ORDER BY p.part"
    ))?
    .query_map([id], row_to_sent)?
    .collect()
}

/// Every row, the newest first.
pub fn list_all(conn: &Connection) -> rusqlite::Result<Vec<SentRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM sent s ORDER BY s.created_at DESC, s.poe_id DESC"
    ))?;
    let rows = stmt.query_map([], row_to_sent)?;
    rows.collect()
}

/// A publication made from this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSent {
    /// The row.
    pub row: SentRow,
    /// When the block with it was made (unix seconds), once its record has been read
    /// from a gateway.
    pub block_time: Option<i64>,
    /// The names of the contacts it was sealed to, in order.
    pub contacts: Vec<String>,
}

/// A record that one of the user's identities signed somewhere else: on another
/// device, in the web app, or before this app was set up anew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedElsewhere {
    /// The record.
    pub record: DbRecord,
    /// The identity.
    pub identity_id: String,
    /// The key it signed with.
    pub ed25519_pub: String,
}

/// What the [`row_id`](SentEntry::row_id) of a record that was found begins with. No id that
/// a gateway gives does.
pub const FOUND: &str = "chain:";

/// An entry of Sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentEntry {
    /// Published from this device.
    Local(Box<LocalSent>),
    /// Found among the public records.
    Elsewhere(Box<SignedElsewhere>),
}

impl SentEntry {
    /// The time Sent is ordered by (unix seconds): when the user published it, or
    /// when its block was made. Neither changes later, so an entry keeps its place.
    #[must_use]
    pub fn sent_at(&self) -> i64 {
        match self {
            Self::Local(local) => local.row.created_at,
            Self::Elsewhere(found) => found.record.block_time,
        }
    }

    /// What it is known by in the list: the id of a publication from this device, or the
    /// transaction of a record that was found.
    #[must_use]
    pub fn row_id(&self) -> String {
        match self {
            Self::Local(local) => local.row.poe_id.clone(),
            Self::Elsewhere(found) => format!("{FOUND}{}", found.record.tx_hash),
        }
    }

    /// Its place.
    #[must_use]
    pub fn cursor(&self) -> SentCursor {
        match self {
            Self::Local(local) => SentCursor::Local(self.sent_at(), local.row.poe_id.clone()),
            Self::Elsewhere(found) => {
                SentCursor::Elsewhere((self.sent_at(), found.record.mirror_seq))
            }
        }
    }
}

/// The place of an entry in Sent. Of those in one second, the ones published from this
/// device come first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentCursor {
    /// The `(created_at, poe_id)` of a publication from this device.
    Local(i64, String),
    /// The place of a record signed elsewhere.
    Elsewhere(RecordCursor),
}

/// What a page of Sent is narrowed to.
#[derive(Debug, Clone, Copy)]
pub struct SentSought<'a> {
    /// By whom it was sealed to, or by its transaction.
    pub sought: &'a Sought,
    /// Or by who published it: the ids of identities, as a JSON list. Their names are in
    /// the vault, so whoever asks has compared them.
    pub identities: &'a str,
}

/// Up to `limit` entries of what the user has published, the newest first: all, or those
/// below `after`, and those that are `sought` alone.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn page(
    conn: &Connection,
    shown: Shown,
    sought: Option<SentSought<'_>>,
    after: Option<&SentCursor>,
    limit: i64,
) -> rusqlite::Result<Vec<SentEntry>> {
    // The same place among each of the two kinds. No id is below the empty one, and
    // every record is below the highest number.
    let (after_local, after_elsewhere) = match after {
        None => (None, None),
        Some(SentCursor::Local(at, poe_id)) => {
            (Some((*at, poe_id.as_str())), Some((*at, i64::MAX)))
        }
        Some(SentCursor::Elsewhere((at, seq))) => (Some((*at, "")), Some((*at, *seq))),
    };
    let local = local(conn, shown, sought, after_local, limit)?;
    let elsewhere = elsewhere(conn, shown, sought, after_elsewhere, limit)?;
    let mut entries: Vec<SentEntry> = local
        .into_iter()
        .map(|entry| SentEntry::Local(Box::new(entry)))
        .chain(
            elsewhere
                .into_iter()
                .map(|entry| SentEntry::Elsewhere(Box::new(entry))),
        )
        .collect();
    // Stable, so each source keeps its own order within one second.
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.sent_at()));
    entries.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(entries)
}

/// The place of the entry `row_id`, if the list that is [paged](page) has it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn open_place(
    conn: &Connection,
    shown: Shown,
    sought: Option<SentSought<'_>>,
    row_id: &str,
) -> rusqlite::Result<Option<SentCursor>> {
    let just_above = match row_id.strip_prefix(FOUND) {
        None => get(conn, row_id)?
            .map(|row| SentCursor::Local(row.created_at, format!("{}\u{1}", row.poe_id))),
        Some(tx_hash) => super::records::get(conn, shown, tx_hash)?
            .map(|record| SentCursor::Elsewhere((record.block_time, record.mirror_seq + 1))),
    };
    let Some(just_above) = just_above else {
        return Ok(None);
    };
    // If the list has it, it is the first one that is not above it.
    let first = page(conn, shown, sought, Some(&just_above), 1)?;
    let is_it = |entry: &&SentEntry| entry.row_id() == row_id;
    Ok(first.first().filter(is_it).map(SentEntry::cursor))
}

fn local(
    conn: &Connection,
    shown: Shown,
    sought: Option<SentSought<'_>>,
    after: Option<(i64, &str)>,
    limit: i64,
) -> rusqlite::Result<Vec<LocalSent>> {
    let (created_at, poe_id) = after.unzip();
    let below = match after {
        Some(_) => "(s.created_at, s.poe_id) < (?2, ?3)",
        None => "?2 IS NULL AND ?3 IS NULL",
    };
    let on_the_chain = match shown.network {
        Some(_) => "s.network = ?1",
        None => "?1 IS NULL",
    };
    let is_sought = match sought {
        Some(_) => {
            "(s.tx_hash GLOB ?6 OR s.identity_id IN (SELECT value FROM json_each(?7)) \
              OR EXISTS (SELECT 1 FROM json_each(s.recipients_json) \
                         WHERE value IN (SELECT value FROM json_each(?8))))"
        }
        None => "?6 IS NULL AND ?7 IS NULL AND ?8 IS NULL",
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS}, r.block_time \
         FROM sent s LEFT JOIN record r ON r.tx_hash = s.tx_hash AND r.feed_id = ?5 \
         WHERE {on_the_chain} AND {below} AND {is_sought} \
         ORDER BY s.created_at DESC, s.poe_id DESC LIMIT ?4"
    ))?;
    let rows = stmt.query_map(
        params![
            shown.network,
            created_at,
            poe_id,
            limit,
            shown.feed_id,
            sought.and_then(|by| by.sought.starts.as_deref()),
            sought.map(|by| by.identities),
            sought.map(|by| by.sought.addresses.as_str()),
        ],
        |row| Ok((row_to_sent(row)?, row.get(COLUMNS)?)),
    )?;
    let rows: Vec<(SentRow, Option<i64>)> = rows.collect::<rusqlite::Result<_>>()?;
    rows.into_iter()
        .map(|(row, block_time)| local_sent(conn, row, block_time))
        .collect()
}

/// A row of this device with what is known about it from elsewhere.
fn local_sent(
    conn: &Connection,
    row: SentRow,
    block_time: Option<i64>,
) -> rusqlite::Result<LocalSent> {
    let contacts = match row.recipients_json.as_deref() {
        None => Vec::new(),
        Some(addresses) => conn
            .prepare_cached(
                "WITH address AS (SELECT value FROM json_each(?1)) \
                 SELECT label FROM contact \
                 WHERE x25519_recipient IN address OR xwing_recipient IN address \
                 ORDER BY label",
            )?
            .query_map(params![addresses], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?,
    };
    Ok(LocalSent {
        row,
        block_time,
        contacts,
    })
}

/// That the record `r` is none of the publications from this device that are shown with
/// it. One that has just been sent has no transaction here yet, but its bytes are known.
///
/// The plus signs keep `SQLite` from going through all publications on a chain to find
/// one that the index of transactions leads to.
const NOT_FROM_HERE: &str = "NOT EXISTS ( \
       SELECT 1 FROM sent s \
       WHERE s.tx_hash = r.tx_hash AND (:network IS NULL OR +s.network = :network)) \
     AND NOT EXISTS ( \
       SELECT 1 FROM sent s \
       WHERE s.tx_hash IS NULL AND s.record_sha256 = lower(hex(r.digest)) \
         AND (:network IS NULL OR +s.network = :network))";

/// The records signed by the user's identities that were not published from this
/// device. Each identity's are read in order from the index of signers; one that
/// two of them signed is the first signer's.
fn elsewhere(
    conn: &Connection,
    shown: Shown,
    sought: Option<SentSought<'_>>,
    after: Option<RecordCursor>,
    limit: i64,
) -> rusqlite::Result<Vec<SignedElsewhere>> {
    let (block_time, mirror_seq) = after.unzip();
    let below = match after {
        Some(_) => "(k.block_time, k.mirror_seq) < (:block_time, :mirror_seq)",
        None => ":block_time IS NULL AND :mirror_seq IS NULL",
    };
    let is_sought = match sought {
        Some(_) => {
            "(r.tx_hash GLOB :starts OR :identity IN (SELECT value FROM json_each(:identities)))"
        }
        None => ":starts IS NULL AND :identities IS NULL AND :identity IS NOT NULL",
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT {} \
         FROM record_signer k CROSS JOIN record r ON r.mirror_seq = k.mirror_seq \
         WHERE k.ed25519_pub = :signer AND {below} AND r.feed_id = :feed \
           AND {is_sought} AND {NOT_FROM_HERE} \
           AND NOT EXISTS ( \
             SELECT 1 FROM record_signer first JOIN identity_meta i USING (ed25519_pub) \
             WHERE first.mirror_seq = k.mirror_seq AND first.position < k.position) \
         ORDER BY k.block_time DESC, k.mirror_seq DESC LIMIT :limit",
        records::SELECT_COLS
    ))?;
    let mut found = Vec::new();
    for identity in identities::list(conn)? {
        let rows = stmt.query_map(
            named_params! {
                ":signer": identity.ed25519_pub,
                ":feed": shown.feed_id,
                ":network": shown.network,
                ":block_time": block_time,
                ":mirror_seq": mirror_seq,
                ":limit": limit,
                ":identity": identity.id,
                ":starts": sought.and_then(|by| by.sought.starts.as_deref()),
                ":identities": sought.map(|by| by.identities),
            },
            records::row_to_record,
        )?;
        for record in rows {
            found.push(SignedElsewhere {
                record: record?,
                identity_id: identity.id.clone(),
                ed25519_pub: identity.ed25519_pub.clone(),
            });
        }
    }
    found
        .sort_by_key(|entry| std::cmp::Reverse((entry.record.block_time, entry.record.mirror_seq)));
    found.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(found)
}

/// How many records are `identity_id`'s: published from here, or signed
/// by it elsewhere.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn count_by_identity(
    conn: &Connection,
    shown: Shown,
    identity_id: &str,
) -> rusqlite::Result<i64> {
    conn.query_row(
        &format!(
            "SELECT (SELECT COUNT(*) FROM sent \
                     WHERE identity_id = :identity AND (:network IS NULL OR network = :network)) \
               + (SELECT COUNT(DISTINCT k.mirror_seq) \
                  FROM identity_meta i JOIN record_signer k USING (ed25519_pub) \
                  JOIN record r ON r.mirror_seq = k.mirror_seq \
                  WHERE i.id = :identity AND r.feed_id = :feed AND {NOT_FROM_HERE})"
        ),
        named_params! {
            ":identity": identity_id,
            ":network": shown.network,
            ":feed": shown.feed_id,
        },
        |row| row.get(0),
    )
}

/// One publication from this device, as a page shows it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get_local(
    conn: &Connection,
    shown: Shown,
    poe_id: &str,
) -> rusqlite::Result<Option<LocalSent>> {
    let found = conn
        .query_row(
            &format!(
                "SELECT {SELECT_COLS}, r.block_time \
                 FROM sent s LEFT JOIN record r ON r.tx_hash = s.tx_hash AND r.feed_id = ?2 \
                 WHERE s.poe_id = ?1"
            ),
            params![poe_id, shown.feed_id],
            |row| Ok((row_to_sent(row)?, row.get(COLUMNS)?)),
        )
        .optional()?;
    found
        .map(|(row, block_time)| local_sent(conn, row, block_time))
        .transpose()
}

/// Persist the Merkle leaves of a published batch on its Sent row, in tree
/// order, replacing any prior set.
///
/// A `poe_id` maps to exactly one frozen record (the gateway content-dedups on
/// the record hash), so writing the same leaves when it is sent again is
/// idempotent by construction — the delete-then-insert keeps the write
/// re-runnable without a defensive conflict clause. Each leaf is a 64-hex
/// content digest (public data); the schema enforces the length.
///
/// The delete + per-leaf inserts land ATOMICALLY: a failure partway through the
/// insert loop (e.g. a leaf that violates the 64-hex schema check) must never
/// leave a partial leaf set, which would silently break every later inclusion
/// certificate for the batch. When the caller already holds a transaction (the
/// publish path wraps the Sent-row insert and these leaves in one `tx`) the write
/// joins it; on a bare connection this opens its own transaction so the
/// all-or-nothing guarantee holds either way.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_merkle_leaves(
    conn: &Connection,
    poe_id: &str,
    leaves_hex: &[String],
) -> rusqlite::Result<()> {
    if conn.is_autocommit() {
        // Bare connection: wrap the replace in a private transaction so a mid-loop
        // insert failure rolls the delete back too.
        let tx = conn.unchecked_transaction()?;
        write_merkle_leaves(&tx, poe_id, leaves_hex)?;
        tx.commit()
    } else {
        // Already inside the caller's transaction (the publish path) — reuse it so
        // the leaves commit or roll back together with the Sent row.
        write_merkle_leaves(conn, poe_id, leaves_hex)
    }
}

/// Replace the stored Merkle leaves for `poe_id` with `leaves_hex`, in tree order.
/// Runs the delete + inserts as bare statements; the caller
/// ([`set_merkle_leaves`]) guarantees they execute inside a transaction so the
/// replacement is atomic.
fn write_merkle_leaves(
    conn: &Connection,
    poe_id: &str,
    leaves_hex: &[String],
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sent_merkle_leaves WHERE poe_id = ?1",
        params![poe_id],
    )?;
    let mut stmt = conn.prepare(
        "INSERT INTO sent_merkle_leaves (poe_id, leaf_index, leaf_hex) VALUES (?1, ?2, ?3)",
    )?;
    for (index, leaf_hex) in leaves_hex.iter().enumerate() {
        stmt.execute(params![poe_id, index as i64, leaf_hex])?;
    }
    Ok(())
}

/// The stored Merkle leaves of a Sent row's published batch, in tree order.
/// Empty for a record with no Merkle batch (or one published before the leaves
/// were persisted locally).
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn merkle_leaves(conn: &Connection, poe_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT leaf_hex FROM sent_merkle_leaves WHERE poe_id = ?1 ORDER BY leaf_index")?;
    let rows = stmt.query_map(params![poe_id], |row| row.get(0))?;
    rows.collect()
}

/// Write down what became of holding the record `examined` against its transaction on the
/// chain: `mismatch` says why the transaction does not have what was published, or is
/// `None` when it does. The answer that came last counts.
///
/// Returns `false`, and writes nothing, when the record is not that one any more, or is in
/// another transaction by now.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_compared(
    conn: &Connection,
    examined: &SentRow,
    mismatch: Option<&str>,
    at: i64,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE sent SET chain_verified = ?1, chain_verified_at = ?2, chain_mismatch = ?3 \
         WHERE poe_id = ?4 AND network = ?5 AND tx_hash = ?6 AND record_sha256 = ?7",
        params![
            mismatch.is_none(),
            at,
            mismatch,
            examined.poe_id,
            examined.network,
            examined.tx_hash,
            examined.record_sha256,
        ],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::contacts;
    use crate::fixtures::{
        block_time, contact, database, identity, sent as row, shown, shown_from, signer, take, tx,
        Fixture,
    };
    use crate::network::DeploymentNetwork;
    use crate::vault::projection::IdentityProjection;

    #[test]
    fn insert_round_trips_the_new_columns() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        let mut r = row("poe_1", "submitting");
        r.record_cbor = Some(vec![0xa1, 0x61, 0x76, 0x01]);
        r.record_sha256 = "deadbeef".to_string();
        r.supersedes_tx = Some("ab".repeat(32));
        insert(&conn, &r).unwrap();
        let got = get(&conn, "poe_1").unwrap().unwrap();
        assert_eq!(got.record_cbor, r.record_cbor);
        assert_eq!(got.record_sha256, "deadbeef");
        assert_eq!(got.supersedes_tx, r.supersedes_tx);
    }

    /// What a gateway says at the time 99.
    fn news<'a>(status: &'a str, tx_hash: Option<&'a str>) -> News<'a> {
        News {
            status,
            tx_hash,
            failure_code: None,
            at: 99,
        }
    }

    #[test]
    fn a_record_moves_forward_and_never_back() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "submitting")).unwrap();
        let hear = |status| follow(&conn, "p", None, &news(status, None)).unwrap();

        assert!(hear("confirming"));
        // What comes late, and what this app does not know.
        assert!(!hear("submitting") && !hear("on-the-moon"));
        assert_eq!(get(&conn, "p").unwrap().unwrap().status, "confirming");

        assert!(hear("confirmed"));
        assert!(!hear("confirming") && !hear("failed"));
        let got = get(&conn, "p").unwrap().unwrap();
        assert_eq!(got.status, "confirmed");
        assert_eq!((got.confirmed_at, got.failure_code), (Some(99), None));
    }

    #[test]
    fn a_failure_stays_and_says_why() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "confirming")).unwrap();
        let why = News {
            failure_code: Some("cardano-submission-failed"),
            ..news("failed", None)
        };
        assert!(follow(&conn, "p", None, &why).unwrap());
        assert!(!follow(&conn, "p", None, &news("confirmed", None)).unwrap());
        let got = get(&conn, "p").unwrap().unwrap();
        assert_eq!(got.status, "failed");
        assert_eq!(got.failure_code.as_deref(), why.failure_code);
        assert_eq!(got.confirmed_at, None);
    }

    /// It may have been on the chain before the chain dropped it.
    #[test]
    fn what_was_found_before_a_failure_says_nothing_after_it() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "submitting")).unwrap();
        follow(&conn, "p", None, &news("confirming", Some("first"))).unwrap();
        let found = || get(&conn, "p").unwrap().unwrap();
        set_compared(&conn, &found(), None, 5).unwrap();
        assert!(follow(&conn, "p", None, &news("failed", None)).unwrap());
        assert_eq!(
            (found().chain_verified, found().chain_verified_at),
            (None, None)
        );
        // What is found since does.
        set_compared(&conn, &found(), None, 6).unwrap();
        assert!(!follow(&conn, "p", None, &news("failed", None)).unwrap());
        assert_eq!(found().chain_verified, Some(true));
    }

    #[test]
    fn the_same_record_that_comes_again_brings_the_transaction_of_its_status() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        let of = |status: &str, tx_hash: &str| SentRow {
            tx_hash: Some(tx_hash.to_string()),
            ..row("p", status)
        };
        insert(&conn, &of("confirming", "first")).unwrap();
        let found = || get(&conn, "p").unwrap().unwrap();
        set_compared(&conn, &found(), None, 5).unwrap();
        // What is behind says nothing.
        insert(&conn, &of("submitting", "zeroth")).unwrap();
        assert_eq!(found().tx_hash.as_deref(), Some("first"));
        assert_eq!(found().chain_verified, Some(true));

        insert(&conn, &of("confirmed", "second")).unwrap();
        assert_eq!(found().status, "confirmed");
        assert_eq!(found().tx_hash.as_deref(), Some("second"));
        assert_eq!(
            (found().chain_verified, found().chain_verified_at),
            (None, None)
        );
    }

    #[test]
    fn a_record_is_in_the_transaction_that_was_named_last_until_it_is_final() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "submitting")).unwrap();
        let hear = |status, tx| follow(&conn, "p", None, &news(status, Some(tx))).unwrap();
        let place = || get(&conn, "p").unwrap().unwrap().tx_hash.unwrap();

        assert!(hear("confirming", "first"));
        set_compared(&conn, &get(&conn, "p").unwrap().unwrap(), Some("other"), 5).unwrap();
        // The chain dropped it, and the gateway has sent another one.
        assert!(hear("confirming", "second"));
        assert_eq!(place(), "second");
        // What was found in the first says nothing of the second.
        assert_eq!(get(&conn, "p").unwrap().unwrap().chain_verified, None);

        assert!(hear("confirmed", "third"));
        assert!(!hear("confirmed", "fourth"));
        assert_eq!(place(), "third");
    }

    #[test]
    fn what_is_said_of_a_transaction_does_not_count_for_the_next_one() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "submitting")).unwrap();
        follow(&conn, "p", None, &news("confirming", Some("second"))).unwrap();
        let hear_of = |tx| follow(&conn, "p", Some(tx), &news("confirmed", None)).unwrap();
        assert!(!hear_of("first"));
        assert!(hear_of("second"));
    }

    /// A record that was confirmed at the time 99 in the transaction `first`, and found
    /// there.
    fn confirmed(conn: &Connection, poe_id: &str) {
        insert(conn, &row(poe_id, "submitting")).unwrap();
        follow(conn, poe_id, None, &news("confirmed", Some("first"))).unwrap();
        set_compared(conn, &get(conn, poe_id).unwrap().unwrap(), None, 100).unwrap();
    }

    #[test]
    fn a_confirmation_can_be_taken_back() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        for (status, tx_hash, place) in [
            ("confirming", None, Some("first")),
            ("submitting", Some("second"), Some("second")),
            // The gateway names none, for the record has to be sent again.
            ("submitting", None, None),
            ("failed", None, Some("first")),
        ] {
            conn.execute("DELETE FROM sent", []).unwrap();
            confirmed(&conn, status);
            let said = news(status, tx_hash);
            assert!(follow_confirmed(&conn, status, "first", &said).unwrap());
            let got = get(&conn, status).unwrap().unwrap();
            assert_eq!((got.status.as_str(), got.confirmed_at), (status, None));
            assert_eq!(got.tx_hash.as_deref(), place);
            assert_eq!((got.chain_verified, got.chain_verified_at), (None, None));
        }
    }

    #[test]
    fn a_record_can_be_confirmed_again_in_another_transaction() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        confirmed(&conn, "p");
        let said = News {
            at: 500,
            ..news("confirmed", Some("second"))
        };
        assert!(follow_confirmed(&conn, "p", "first", &said).unwrap());
        let got = get(&conn, "p").unwrap().unwrap();
        assert_eq!(got.tx_hash.as_deref(), Some("second"));
        assert_eq!((got.confirmed_at, got.chain_verified), (Some(500), None));
    }

    #[test]
    fn an_answer_that_is_not_about_this_confirmation_changes_nothing() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        confirmed(&conn, "p");
        let before = get(&conn, "p").unwrap();
        // It was in another transaction when that was asked, or it is a word nobody knows.
        assert!(!follow_confirmed(&conn, "p", "zeroth", &news("confirming", None)).unwrap());
        assert!(!follow_confirmed(&conn, "p", "first", &news("on-the-moon", None)).unwrap());
        assert_eq!(get(&conn, "p").unwrap(), before);
        // It is on its way again by now.
        insert(&conn, &row("q", "confirming")).unwrap();
        assert!(!follow_confirmed(&conn, "q", "first", &news("failed", None)).unwrap());
    }

    #[test]
    fn a_confirmed_record_is_asked_about_until_it_is_settled() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        for (id, key) in [("keyed", Some("k")), ("keyless", None)] {
            let gateway = crate::db::models::Provider {
                api_key_ref: key.map(str::to_string),
                ..crate::fixtures::provider(id, false)
            };
            crate::db::providers::insert(&conn, &gateway).unwrap();
        }
        let sent_to = |poe_id: &str, gateway: &str| {
            confirmed(&conn, poe_id);
            conn.execute(
                "UPDATE sent SET provider_id = p.id, gateway_url = p.base_url \
                   FROM provider p WHERE poe_id = ?1 AND p.id = ?2",
                [poe_id, gateway],
            )
            .unwrap();
        };
        sent_to("p", "keyed");
        // Nobody can ask about this one.
        sent_to("q", "keyless");
        let asked = || -> Vec<String> {
            let rows = list_unsettled(&conn).unwrap();
            rows.into_iter().map(|row| row.poe_id).collect()
        };
        let still_there = |at| {
            let said = News {
                at,
                ..news("confirmed", Some("first"))
            };
            assert!(!follow_confirmed(&conn, "p", "first", &said).unwrap());
        };
        assert_eq!(asked(), ["p"]);
        still_there(100);
        assert_eq!(asked(), ["p"], "it was confirmed a moment ago");
        // As long as there is no answer from after that it is asked about, for years too.
        still_there(99 + SETTLING_SECONDS);
        assert!(asked().is_empty());
    }

    #[test]
    fn insert_is_idempotent_and_forward_only_on_a_poe_id_conflict() {
        // The gateway returns the prior row on a same-record dedup replay, so a
        // second publish of identical content reaches `insert` with an existing
        // poe_id. The upsert must not error, must not regress the status or null a
        // known tx_hash, and must preserve the immutable record bytes.
        let (_d, db) = database();
        let conn = db.get().unwrap();

        // First publish: a fresh row at `confirming` with a tx hash and record bytes.
        let mut first = row("p", "confirming");
        first.tx_hash = Some("aa".repeat(32));
        first.record_cbor = Some(vec![0xa1, 0x61, 0x76, 0x01]);
        first.record_sha256 = "deadbeef".to_string();
        insert(&conn, &first).unwrap();

        // A later forward-only frame confirms the row before the dedup replay lands.
        assert!(follow(
            &conn,
            "p",
            None,
            &News {
                at: 123,
                ..news("confirmed", None)
            }
        )
        .unwrap());

        // The dedup replay re-inserts the SAME poe_id with the gateway's initial
        // shape (`submitting`, no tx hash, fresh record bytes). It must NOT error...
        let mut replay = row("p", "submitting");
        replay.tx_hash = None;
        replay.record_cbor = Some(vec![0xff]); // a (wrong) clobber attempt
        replay.record_sha256 = "00".to_string();
        insert(&conn, &replay).unwrap();

        // ...and must not regress: status stays `confirmed`, the tx hash and the
        // original record bytes survive, confirmed_at is intact.
        let got = get(&conn, "p").unwrap().unwrap();
        assert_eq!(got.status, "confirmed", "status must not regress");
        assert_eq!(
            got.tx_hash.as_deref(),
            Some("aa".repeat(32).as_str()),
            "a known tx_hash is never nulled on replay"
        );
        assert_eq!(
            got.record_cbor.as_deref(),
            Some([0xa1, 0x61, 0x76, 0x01].as_slice()),
            "the immutable record bytes are preserved"
        );
        assert_eq!(got.confirmed_at, Some(123));
    }

    #[test]
    fn insert_replay_never_cross_stamps_a_terminal_side_field() {
        // The forward-only upsert must gate the terminal side fields on the WINNING
        // status, exactly as `apply_forward` does. A dedup replay that arrives with
        // the OTHER terminal status (both share the top rank, so it cannot change the
        // status) must NOT cross-stamp: a `failed` replay onto a `confirmed` row
        // leaves `failure_code` NULL, and a `confirmed` replay onto a `failed` row
        // leaves `confirmed_at` NULL. The bug this pins let the upsert's unconditional
        // COALESCE merge the wrong terminal's side field.
        let (_d, db) = database();
        let conn = db.get().unwrap();

        // A confirmed row; a `failed` dedup replay must not stamp a failure_code.
        insert(&conn, &row("c", "confirmed")).unwrap();
        let mut failed_replay = row("c", "failed");
        failed_replay.failure_code = Some("boom".to_string());
        insert(&conn, &failed_replay).unwrap();
        let c = get(&conn, "c").unwrap().unwrap();
        assert_eq!(
            c.status, "confirmed",
            "the confirmed status is not regressed"
        );
        assert_eq!(
            c.failure_code, None,
            "a confirmed row never gains a failure_code on a failed replay"
        );

        // A failed row; a `confirmed` dedup replay must not stamp a confirmed_at.
        insert(&conn, &row("f", "failed")).unwrap();
        let mut confirmed_replay = row("f", "confirmed");
        confirmed_replay.confirmed_at = Some(999);
        insert(&conn, &confirmed_replay).unwrap();
        let f = get(&conn, "f").unwrap().unwrap();
        assert_eq!(f.status, "failed", "the failed status is not regressed");
        assert_eq!(
            f.confirmed_at, None,
            "a failed row never gains a confirmed_at on a confirmed replay"
        );
    }

    #[test]
    fn list_non_terminal_excludes_terminal_rows() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        let at = |created_at: i64, id: &str, status: &str| {
            let row = SentRow {
                created_at,
                ..row(id, status)
            };
            insert(&conn, &row).unwrap();
        };
        at(3, "a", "submitting");
        at(1, "b", "confirmed");
        at(2, "c", "confirming");
        at(4, "d", "failed");
        let left = list_non_terminal(&conn).unwrap();
        // The oldest first.
        let ids: Vec<_> = left.iter().map(|row| row.poe_id.as_str()).collect();
        assert_eq!(ids, ["c", "a"]);
    }

    /// Seed a minimal `identity_meta` row so a Sent row's `identity_id` FK
    /// resolves (the column references `identity_meta(id)`).
    fn seed_identity(conn: &Connection, id: &str) {
        conn.execute(
            "INSERT INTO identity_meta \
             (id, ed25519_pub, fingerprint, archived, created_at) \
             VALUES (?1, ?2, ?2, 0, 1)",
            params![id, format!("{id:0>64}")],
        )
        .unwrap();
    }

    #[test]
    fn list_all_is_cross_identity_and_newest_first() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        seed_identity(&conn, "id-1");
        seed_identity(&conn, "id-2");
        // Two identities, three rows; created_at descending should order them
        // c (3) -> b (2) -> a (1) regardless of identity.
        let mut a = row("a", "confirmed");
        a.identity_id = Some("id-1".to_string());
        a.created_at = 1;
        let mut b = row("b", "confirmed");
        b.identity_id = Some("id-2".to_string());
        b.created_at = 2;
        let mut c = row("c", "confirmed");
        c.identity_id = Some("id-1".to_string());
        c.created_at = 3;
        insert(&conn, &a).unwrap();
        insert(&conn, &b).unwrap();
        insert(&conn, &c).unwrap();

        let ids: Vec<String> = list_all(&conn)
            .unwrap()
            .into_iter()
            .map(|r| r.poe_id)
            .collect();
        assert_eq!(
            ids,
            vec!["c".to_string(), "b".to_string(), "a".to_string()],
            "list_all spans identities, newest created_at first"
        );
    }

    #[test]
    fn what_the_chain_says_of_a_record_is_kept_until_it_says_something_else() {
        let (_d, db) = database();
        let conn = db.get().unwrap();
        let mut examined = row("p", "confirmed");
        examined.tx_hash = Some(tx(1));
        insert(&conn, &examined).unwrap();
        let known = || {
            let row = get(&conn, "p").unwrap().unwrap();
            (
                row.chain_verified,
                row.chain_verified_at,
                row.chain_mismatch,
            )
        };
        assert_eq!(known(), (None, None, None));

        assert!(set_compared(&conn, &examined, Some("other"), 100).unwrap());
        assert_eq!(known(), (Some(false), Some(100), Some("other".into())));
        assert!(set_compared(&conn, &examined, None, 200).unwrap());
        assert_eq!(known(), (Some(true), Some(200), None));

        // What was found of another transaction, record, network or id is not about this one.
        let mut others = [(); 4].map(|()| examined.clone());
        others[0].tx_hash = Some(tx(2));
        others[1].record_sha256 = "other".to_string();
        others[2].network = DeploymentNetwork::Preprod;
        others[3].poe_id = "q".to_string();
        for other in others {
            assert!(!set_compared(&conn, &other, Some("other"), 300).unwrap());
            assert_eq!(known(), (Some(true), Some(200), None));
        }
    }

    #[test]
    fn insert_replay_preserves_an_established_chain_verdict() {
        // A chain-verify verdict is a verification result, not lifecycle state:
        // a later same-record publish replay (forward-only upsert) must not clear
        // it. The verdict columns are absent from the upsert's SET clause.
        let (_d, db) = database();
        let conn = db.get().unwrap();
        let mut first = row("p", "confirming");
        first.tx_hash = Some("aa".repeat(32));
        first.record_cbor = Some(vec![0xa1, 0x61, 0x76, 0x01]);
        insert(&conn, &first).unwrap();

        // Establish a verdict.
        assert!(set_compared(&conn, &first, None, 50).unwrap());

        // A dedup replay re-inserts the same poe_id (fresh shape, no verdict).
        let mut replay = row("p", "submitting");
        replay.record_cbor = Some(vec![0xa1, 0x61, 0x76, 0x01]);
        insert(&conn, &replay).unwrap();

        let got = get(&conn, "p").unwrap().unwrap();
        assert_eq!(
            got.chain_verified,
            Some(true),
            "a publish replay must not clear an established chain verdict"
        );
        assert_eq!(got.chain_verified_at, Some(50));
    }

    #[test]
    fn set_merkle_leaves_replace_is_atomic_and_rolls_back_a_bad_leaf() {
        // The replace must be all-or-nothing: a leaf that fails the 64-hex schema
        // check partway through the insert loop must roll the delete back too, so
        // the prior leaves survive intact rather than leaving a partial set that
        // would break later certificates.
        let (_d, db) = database();
        let conn = db.get().unwrap();
        insert(&conn, &row("p", "confirmed")).unwrap();

        let good: Vec<String> = vec!["aa".repeat(32), "bb".repeat(32)];
        set_merkle_leaves(&conn, "p", &good).unwrap();
        assert_eq!(merkle_leaves(&conn, "p").unwrap(), good);

        // Second leaf is not 64-hex → the INSERT fails the CHECK constraint.
        let bad: Vec<String> = vec!["cc".repeat(32), "not-hex".to_string()];
        assert!(set_merkle_leaves(&conn, "p", &bad).is_err());
        assert_eq!(
            merkle_leaves(&conn, "p").unwrap(),
            good,
            "a failed replacement rolls back to the prior leaves"
        );
    }

    /// The hashes or the ids of all entries, read by pages of `limit`.
    fn read_all(conn: &Connection, limit: i64) -> Vec<String> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let entries = page(conn, shown(conn), None, after.as_ref(), limit).unwrap();
            assert!(entries.len() as i64 <= limit);
            let Some(last) = entries.last() else {
                return all;
            };
            after = Some(last.cursor());
            all.extend(entries.into_iter().map(|entry| match entry {
                SentEntry::Local(local) => local.row.poe_id,
                SentEntry::Elsewhere(found) => found.record.tx_hash,
            }));
        }
    }

    #[test]
    fn pages_of_any_size_give_both_kinds_once_and_in_order() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        identities::reconcile(&conn, &[identity([1; 32]), identity([2; 32])]).unwrap();
        // From here, some in the same second as another.
        for (poe_id, height) in [("a", 10), ("b", 20), ("c", 20), ("d", 35)] {
            let mut published = row(poe_id, "confirmed");
            published.created_at = block_time(height);
            insert(&conn, &published).unwrap();
        }
        // From elsewhere, by either identity or by both.
        let by = |seeds: &[u8]| {
            seeds.iter().fold(Fixture::open(seeds), |record, seed| {
                record.signed_by([*seed; 32])
            })
        };
        take(
            &db,
            &[
                by(&[1]).row(&tx(1), 5),
                by(&[2]).row(&tx(2), 20),
                by(&[2, 1]).row(&tx(3), 30),
                by(&[1, 2]).row(&tx(4), 40),
                by(&[3]).row(&tx(5), 50),
            ],
        );
        let expected = [
            tx(4),
            "d".into(),
            tx(3),
            "c".into(),
            "b".into(),
            tx(2),
            "a".into(),
            tx(1),
        ];
        for limit in 1..=9 {
            assert_eq!(read_all(&conn, limit), expected, "by {limit}");
        }

        // Each of them has the place that a page of the list gives it.
        let place = |row_id: &str| open_place(&conn, shown(&conn), None, row_id).unwrap();
        for entry in page(&conn, shown(&conn), None, None, 10).unwrap() {
            assert_eq!(place(&entry.row_id()), Some(entry.cursor()));
        }
        // Nobody's, or not there.
        assert_eq!(place(&format!("{FOUND}{}", tx(5))), None);
        assert_eq!(place(&format!("{FOUND}{}", tx(6))), None);
        assert_eq!(place("e"), None);
    }

    #[test]
    fn a_search_finds_what_was_published_by_recipient_transaction_and_identity() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let [me, other] = [identity([1; 32]), identity([2; 32])];
        identities::reconcile(&conn, &[me.clone(), other.clone()]).unwrap();
        let friend = contact([7; 32], "Алиса");
        contacts::upsert(&conn, &friend).unwrap();
        let sealed_to = |addresses: &[&Option<String>]| {
            serde_json::to_string(&addresses.iter().flat_map(|one| *one).collect::<Vec<_>>()).ok()
        };
        for (poe_id, at, identity_id, recipients_json) in [
            ("a", 10, &me, sealed_to(&[&friend.x25519_recipient])),
            ("b", 20, &me, sealed_to(&[&friend.xwing_recipient])),
            ("c", 30, &other, None),
        ] {
            let mut published = row(poe_id, "confirmed");
            published.tx_hash = None;
            published.created_at = block_time(at);
            published.identity_id = Some(identity_id.identity_id.clone());
            published.recipients_json = recipients_json;
            insert(&conn, &published).unwrap();
        }
        take(
            &db,
            &[
                Fixture::open(b"x").signed_by([1; 32]).row(&tx(1), 5),
                Fixture::open(b"y").signed_by([2; 32]).row(&tx(2), 6),
            ],
        );
        let found = |typed: &str, identities: &[&str]| -> Vec<String> {
            let sought = Sought::read(&conn, typed).unwrap().unwrap();
            let sought = SentSought {
                sought: &sought,
                identities: &serde_json::to_string(identities).unwrap(),
            };
            page(&conn, shown(&conn), Some(sought), None, 10)
                .unwrap()
                .into_iter()
                .map(|entry| match entry {
                    SentEntry::Local(local) => local.row.poe_id,
                    SentEntry::Elsewhere(found) => found.record.tx_hash,
                })
                .collect()
        };
        assert_eq!(found("али", &[]), ["b", "a"]);
        assert_eq!(found(&tx(2)[..8], &[]), [tx(2)]);
        assert_eq!(found("work", &[&other.identity_id]), ["c".into(), tx(2)]);
        assert_eq!(found("work", &[]), [""; 0]);
    }

    #[test]
    fn a_publication_names_the_contacts_it_was_sealed_to() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let friends = [contact([7; 32], "Boris"), contact([8; 32], "Anna")];
        for friend in &friends {
            contacts::upsert(&conn, friend).unwrap();
        }
        let mut published = row("p", "confirmed");
        published.recipients_json = serde_json::to_string(&[
            friends[0].x25519_recipient.as_deref().unwrap(),
            friends[1].xwing_recipient.as_deref().unwrap(),
            "age1somebodyelse",
        ])
        .ok();
        insert(&conn, &published).unwrap();
        insert(&conn, &row("q", "confirmed")).unwrap();
        let contacts_of = |poe_id: &str| {
            let found = get_local(&conn, shown(&conn), poe_id).unwrap().unwrap();
            found.contacts
        };
        assert_eq!(contacts_of("p"), ["Anna", "Boris"]);
        assert_eq!(contacts_of("q"), [""; 0]);
    }

    #[test]
    fn a_record_published_from_here_is_not_repeated_as_found_on_the_chain() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        identities::reconcile(&conn, &[identity([1; 32])]).unwrap();
        let mut published = row("poe", "confirmed");
        published.tx_hash = Some(tx(1));
        insert(&conn, &published).unwrap();
        take(
            &db,
            &[Fixture::open(b"x").signed_by([1; 32]).row(&tx(1), 7)],
        );

        let entries = page(&conn, shown(&conn), None, None, 10).unwrap();
        let [SentEntry::Local(local)] = &entries[..] else {
            panic!("{entries:?}");
        };
        assert_eq!(local.block_time, Some(block_time(7)));
    }

    #[test]
    fn a_publication_whose_transaction_is_not_known_yet_is_not_listed_twice() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let me = identity([1; 32]);
        identities::reconcile(&conn, std::slice::from_ref(&me)).unwrap();
        let record = Fixture::open(b"x").signed_by([1; 32]);
        let found = record.row(&tx(1), 7);
        let cbor = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            &found.metadata_cbor_base64,
        )
        .unwrap();
        let mut published = row("poe", "submitting");
        published.identity_id = Some(me.identity_id.clone());
        published.record_sha256 = cardanowall::hex::encode(&cardanowall::hash::sha256(&cbor));
        insert(&conn, &published).unwrap();

        // The gateway's feed can have it before the publication is told of its block.
        take(
            &db,
            &[found, Fixture::open(b"y").signed_by([1; 32]).row(&tx(2), 8)],
        );
        let mut entries = read_all(&conn, 10);
        entries.sort();
        let mut expected = ["poe".to_string(), tx(2)];
        expected.sort();
        assert_eq!(entries, expected);
        let count = || count_by_identity(&conn, shown(&conn), &me.identity_id).unwrap();
        assert_eq!(count(), 2);

        // The same bytes on another chain are another publication, and hide nothing.
        conn.execute("UPDATE sent SET network = 'preprod'", [])
            .unwrap();
        let mut entries = read_all(&conn, 10);
        entries.sort();
        let mut expected = [tx(1), tx(2)];
        expected.sort();
        assert_eq!(entries, expected);
        assert_eq!(count(), 2);
        conn.execute("UPDATE sent SET tx_hash = ?1", [tx(1)])
            .unwrap();
        assert_eq!(read_all(&conn, 10).len(), 2);
    }

    #[test]
    fn a_record_counts_once_for_each_identity_that_published_or_signed_it() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let (me, work) = (identity([1; 32]), identity([2; 32]));
        identities::reconcile(&conn, &[me.clone(), work.clone()]).unwrap();
        for (poe_id, hash) in [("unsigned", None), ("signed", Some(tx(1)))] {
            let mut published = row(poe_id, "confirmed");
            published.identity_id = Some(me.identity_id.clone());
            published.tx_hash = hash;
            insert(&conn, &published).unwrap();
        }
        take(
            &db,
            &[
                Fixture::open(b"here").signed_by([1; 32]).row(&tx(1), 7),
                Fixture::open(b"elsewhere")
                    .signed_by([1; 32])
                    .signed_by([2; 32])
                    .row(&tx(2), 8),
            ],
        );
        let count = |id: &IdentityProjection, shown| {
            count_by_identity(&conn, shown, &id.identity_id).unwrap()
        };
        assert_eq!(count(&me, shown(&conn)), 3);
        assert_eq!(count(&work, shown(&conn)), 1);
        // A gateway from which nothing was read yet, on the same chain and on another.
        let other = |network| shown_from(&conn, "https://other.example", network);
        assert_eq!(count(&me, other(DeploymentNetwork::Mainnet)), 2);
        assert_eq!(count(&me, other(DeploymentNetwork::Preprod)), 0);
    }

    #[test]
    fn a_found_record_names_the_identity_that_signed_first() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        identities::reconcile(&conn, &[identity([1; 32]), identity([2; 32])]).unwrap();
        // The first signature is a stranger's.
        let record = Fixture::open(b"x")
            .signed_by([9; 32])
            .signed_by([2; 32])
            .signed_by([1; 32]);
        take(&db, &[record.row(&tx(1), 7)]);
        let read = page(&conn, shown(&conn), None, None, 10).unwrap();
        let [SentEntry::Elsewhere(found)] = &read[..] else {
            panic!("{read:?}");
        };
        assert_eq!(found.ed25519_pub, signer([2; 32]));
        assert_eq!(found.identity_id, identity([2; 32]).identity_id);
    }

    #[test]
    fn each_network_has_a_list_of_its_own() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let mut test = row("test", "confirmed");
        test.network = DeploymentNetwork::Preprod;
        insert(&conn, &test).unwrap();
        insert(&conn, &row("real", "confirmed")).unwrap();
        assert_eq!(read_all(&conn, 10), ["real"]);
        // While it is not known which one is looked at, none is left out.
        let entries = page(&conn, Shown::default(), None, None, 10).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn the_oldest_unfinished_publication_is_followed_first() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        for (poe_id, status, at) in [
            ("new", "confirming", 30),
            ("done", "confirmed", 5),
            ("old", "submitting", 10),
        ] {
            let mut published = row(poe_id, status);
            published.created_at = at;
            insert(&conn, &published).unwrap();
        }
        let ids: Vec<String> = list_non_terminal(&conn)
            .unwrap()
            .into_iter()
            .map(|row| row.poe_id)
            .collect();
        assert_eq!(ids, ["old", "new"]);
    }
}
