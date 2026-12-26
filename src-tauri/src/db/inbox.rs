//! The Inbox: the records that an identity of the user can open.
//!
//! Which records those are is worked out from the records and kept beside them.
//! What the user did with one (read it, dismissed it, blocked its sender) is kept
//! with the user's own data, by the record itself or by the sender's key, so it holds
//! when the records are read anew from this gateway or another.
//!
//! A message is one record, however many files it has and however many of the
//! user's identities it is for.

use rusqlite::{params, Connection, OptionalExtension};

use super::feeds::Shown;
use super::models::{DbRecord, InboxMatch};
use super::now_secs;
use super::records::{self, RecordCursor, RecordKey};
use super::sought::Sought;

/// The folder of the Inbox to read. What a blocked sender signed is in neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InboxScope {
    /// What was not dismissed.
    #[default]
    Inbox,
    /// What was dismissed.
    Dismissed,
}

/// What a page of the Inbox is narrowed to.
#[derive(Debug, Clone, Copy, Default)]
pub struct InboxFilter<'a> {
    /// The folder.
    pub scope: InboxScope,
    /// Only what was not read.
    pub unread_only: bool,
    /// The transaction of the message the user has open. It stays among the unread ones,
    /// though it was read by being opened.
    pub open: Option<&'a str>,
    /// Only what this identity can open.
    pub identity_id: Option<&'a str>,
    /// Only what is found by this.
    pub sought: Option<&'a Sought>,
}

/// That no signer of the record `m.mirror_seq` is blocked.
///
/// Any signer counts, not only the one that is shown: a sender could otherwise put
/// a throwaway key in front of their own.
const NOT_BLOCKED: &str = "NOT EXISTS ( \
     SELECT 1 FROM record_signer s JOIN blocked_sender b USING (ed25519_pub) \
     WHERE s.mirror_seq = m.mirror_seq)";

/// That the record `r` is found by its transaction or by one of its signers.
const SOUGHT: &str = "(r.tx_hash GLOB ?9 OR EXISTS ( \
     SELECT 1 FROM record_signer s WHERE s.mirror_seq = m.mirror_seq \
       AND (s.ed25519_pub GLOB ?9 OR s.ed25519_pub IN (SELECT value FROM json_each(?10)))))";

/// The mark `k` of the record `r`, if there is one.
const MARK: &str = "LEFT JOIN inbox_mark k ON k.tx_hash = r.tx_hash AND k.digest = r.digest";

/// Store what a scan found. A match that is already there stays as it is, and one of a
/// record that is no longer there is dropped.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn insert_match(conn: &Connection, m: &InboxMatch) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO inbox_match \
         (mirror_seq, item_idx, slot_idx, identity_id, feed_id, block_time) \
         SELECT mirror_seq, ?2, ?3, ?4, feed_id, block_time FROM record WHERE mirror_seq = ?1 \
         ON CONFLICT DO NOTHING",
    )?
    .execute(params![m.mirror_seq, m.item_idx, m.slot_idx, m.identity_id])?;
    Ok(())
}

/// A slot of a message that an identity can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxRecipient {
    /// The identity.
    pub identity_id: String,
    /// The item (file).
    pub item_idx: i64,
    /// The slot in the item's envelope.
    pub slot_idx: i64,
}

/// Who a message is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxSender {
    /// The signing key (lowercase hex).
    pub ed25519_pub: String,
    /// Whether it is one of the user's own identities.
    pub is_self: bool,
    /// Its name in the address book.
    pub contact_label: Option<String>,
    /// Whether the user has made sure that the contact has this key.
    pub is_checked: bool,
}

/// One message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxMessage {
    /// The record.
    pub record: DbRecord,
    /// What of it can be opened, and by whom.
    pub recipients: Vec<InboxRecipient>,
    /// Who signed it, or `None` if nobody did.
    pub sender: Option<InboxSender>,
    /// Whether the user has read it.
    pub read: bool,
    /// Whether the user has dismissed it.
    pub dismissed: bool,
}

/// A page of the messages, the newest block first. The cursor of a message is its
/// record's.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn page(
    conn: &Connection,
    shown: Shown,
    filter: InboxFilter<'_>,
    after: Option<RecordCursor>,
    limit: i64,
) -> rusqlite::Result<Vec<InboxMessage>> {
    let (block_time, mirror_seq) = after.unzip();
    let by_identity = match filter.identity_id {
        Some(_) => "m.identity_id = ?1",
        None => "?1 IS NULL",
    };
    let same_identity = match filter.identity_id {
        Some(_) => "AND earlier.identity_id = m.identity_id",
        None => "",
    };
    let not_first_page = match after {
        Some(_) => "(m.block_time, m.mirror_seq) < (?3, ?4)",
        None => "?3 IS NULL AND ?4 IS NULL",
    };
    let is_sought = match filter.sought {
        Some(_) => SOUGHT,
        None => "?9 IS NULL AND ?10 IS NULL",
    };
    // Read in order from an index of the matches, one match for each message. The
    // CROSS JOIN keeps the planner to it: any other order would read all of them.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {}, COALESCE(k.read, 0), COALESCE(k.dismissed, 0) \
         FROM inbox_match m CROSS JOIN record r ON r.mirror_seq = m.mirror_seq \
         {MARK} \
         WHERE {by_identity} AND m.feed_id = ?2 AND {not_first_page} \
           AND NOT EXISTS ( \
             SELECT 1 FROM inbox_match earlier \
             WHERE earlier.mirror_seq = m.mirror_seq {same_identity} \
               AND (earlier.item_idx, earlier.slot_idx, earlier.identity_id) \
                   < (m.item_idx, m.slot_idx, m.identity_id)) \
           AND COALESCE(k.dismissed, 0) = ?5 \
           AND (NOT ?6 OR COALESCE(k.read, 0) = 0 OR r.tx_hash = ?8) \
           AND {NOT_BLOCKED} AND {is_sought} \
         ORDER BY m.block_time DESC, m.mirror_seq DESC LIMIT ?7",
        records::SELECT_COLS
    ))?;
    let rows = stmt.query_map(
        params![
            filter.identity_id,
            shown.feed_id,
            block_time,
            mirror_seq,
            filter.scope == InboxScope::Dismissed,
            filter.unread_only,
            limit,
            filter.open,
            filter.sought.and_then(|sought| sought.starts.as_deref()),
            filter.sought.map(|sought| sought.keys.as_str()),
        ],
        |row| {
            Ok((
                records::row_to_record(row)?,
                row.get(records::COLUMNS)?,
                row.get(records::COLUMNS + 1)?,
            ))
        },
    )?;
    let rows: Vec<(DbRecord, bool, bool)> = rows.collect::<rusqlite::Result<_>>()?;
    rows.into_iter()
        .map(|(record, read, dismissed)| {
            Ok(InboxMessage {
                recipients: recipients(conn, record.mirror_seq, filter.identity_id)?,
                sender: sender(conn, record.mirror_seq)?,
                record,
                read,
                dismissed,
            })
        })
        .collect()
}

/// The place of the message that is [open](InboxFilter::open), if the list has it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn open_place(
    conn: &Connection,
    shown: Shown,
    filter: InboxFilter<'_>,
) -> rusqlite::Result<Option<RecordCursor>> {
    let Some(open) = filter.open else {
        return Ok(None);
    };
    let Some(record) = records::get(conn, shown, open)? else {
        return Ok(None);
    };
    // If the list has it, it is the first one that is not above it.
    let just_above = (record.block_time, record.mirror_seq + 1);
    let first = page(conn, shown, filter, Some(just_above), 1)?;
    Ok(first
        .first()
        .is_some_and(|message| message.record.mirror_seq == record.mirror_seq)
        .then_some((record.block_time, record.mirror_seq)))
}

fn recipients(
    conn: &Connection,
    mirror_seq: i64,
    identity_id: Option<&str>,
) -> rusqlite::Result<Vec<InboxRecipient>> {
    let mut stmt = conn.prepare_cached(
        "SELECT identity_id, item_idx, slot_idx FROM inbox_match \
         WHERE mirror_seq = ?1 AND (?2 IS NULL OR identity_id = ?2) \
         ORDER BY item_idx, slot_idx, identity_id",
    )?;
    let rows = stmt.query_map(params![mirror_seq, identity_id], |row| {
        Ok(InboxRecipient {
            identity_id: row.get(0)?,
            item_idx: row.get(1)?,
            slot_idx: row.get(2)?,
        })
    })?;
    rows.collect()
}

/// Who a record is from: of several signers the one the user knows best, being
/// themselves, a contact whose key they checked, any contact, or the first.
fn sender(conn: &Connection, mirror_seq: i64) -> rusqlite::Result<Option<InboxSender>> {
    conn.prepare_cached(
        "SELECT s.ed25519_pub, i.id IS NOT NULL AS is_self, c.label, \
                c.verified_via IS NOT NULL AS is_checked \
         FROM record_signer s \
         LEFT JOIN identity_meta i USING (ed25519_pub) \
         LEFT JOIN contact c USING (ed25519_pub) \
         WHERE s.mirror_seq = ?1 \
         ORDER BY is_self DESC, is_checked DESC, c.label IS NULL, s.position LIMIT 1",
    )?
    .query_row(params![mirror_seq], |row| {
        Ok(InboxSender {
            ed25519_pub: row.get(0)?,
            is_self: row.get(1)?,
            contact_label: row.get(2)?,
            is_checked: row.get(3)?,
        })
    })
    .optional()
}

/// How many messages are neither read nor dismissed.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn unread_count(conn: &Connection, shown: Shown) -> rusqlite::Result<i64> {
    conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT m.mirror_seq) \
             FROM inbox_match m JOIN record r USING (mirror_seq) \
             {MARK} \
             WHERE m.feed_id = ?1 AND COALESCE(k.read, 0) = 0 \
               AND COALESCE(k.dismissed, 0) = 0 AND {NOT_BLOCKED}"
        ),
        params![shown.feed_id],
        |row| row.get(0),
    )
}

/// How many messages are for `identity_id`, dismissed ones and those of blocked
/// senders too.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn count_for_identity(
    conn: &Connection,
    shown: Shown,
    identity_id: &str,
) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(DISTINCT mirror_seq) FROM inbox_match \
         WHERE identity_id = ?1 AND feed_id = ?2",
        params![identity_id, shown.feed_id],
        |row| row.get(0),
    )
}

/// The transaction of the record at `mirror_seq`, if it is one the user has not heard of:
/// from the gateway that is shown, in a block made at `since` or later, not read, not
/// dismissed, not from someone they have blocked, and not a message that was here before it,
/// from another gateway.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn news(
    conn: &Connection,
    shown: Shown,
    mirror_seq: i64,
    since: i64,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        &format!(
            "SELECT r.tx_hash FROM record r JOIN record m USING (mirror_seq) {MARK} \
             WHERE r.mirror_seq = ?1 AND r.block_time >= ?2 AND r.feed_id = ?3 \
               AND COALESCE(k.read, 0) = 0 AND COALESCE(k.dismissed, 0) = 0 \
               AND {NOT_BLOCKED} \
               AND NOT EXISTS ( \
                 SELECT 1 FROM record other JOIN inbox_match USING (mirror_seq) \
                 WHERE other.tx_hash = r.tx_hash AND other.digest = r.digest \
                   AND other.feed_id <> r.feed_id AND other.mirror_seq < r.mirror_seq)"
        ),
        params![mirror_seq, since, shown.feed_id],
        |row| row.get(0),
    )
    .optional()
}

/// Mark a message read or unread. Returns whether that changed anything, or `None` if
/// there is no such record.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn mark_read(
    conn: &Connection,
    shown: Shown,
    message: &RecordKey,
    read: bool,
) -> rusqlite::Result<Option<bool>> {
    mark(conn, shown, message, "read", read)
}

/// Dismiss a message or bring it back. Returns whether that changed anything, or
/// `None` if there is no such record.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn mark_dismissed(
    conn: &Connection,
    shown: Shown,
    message: &RecordKey,
    dismissed: bool,
) -> rusqlite::Result<Option<bool>> {
    mark(conn, shown, message, "dismissed", dismissed)
}

fn mark(
    conn: &Connection,
    shown: Shown,
    message: &RecordKey,
    column: &str,
    value: bool,
) -> rusqlite::Result<Option<bool>> {
    let tx_hash = message.tx_hash.as_str();
    let there = records::get(conn, shown, tx_hash)?;
    if there.is_none_or(|record| record.sha256 != message.sha256) {
        return Ok(None);
    }
    let changed = conn.execute(
        &format!(
            "INSERT INTO inbox_mark (tx_hash, digest, {column}, {column}_set_at) \
             SELECT tx_hash, digest, ?3, ?4 FROM record r \
               WHERE tx_hash = ?1 AND feed_id = ?2 \
               AND (?3 OR EXISTS (SELECT 1 FROM inbox_mark m \
                                  WHERE m.tx_hash = r.tx_hash AND m.digest = r.digest)) \
             ON CONFLICT DO UPDATE SET \
               {column} = excluded.{column}, \
               {column}_set_at = MAX(excluded.{column}_set_at, {column}_set_at + 1) \
             WHERE {column} <> excluded.{column}"
        ),
        params![tx_hash, shown.feed_id, value, now_secs()],
    )?;
    Ok(Some(changed > 0))
}

/// Block or unblock a sender by their signing key: every message they signed, or
/// will sign, is left out of both folders. Blocking again keeps the first date. Returns
/// whether that changed anything.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn block_sender(conn: &Connection, ed25519_pub: &str, blocked: bool) -> rusqlite::Result<bool> {
    let key = ed25519_pub.to_lowercase();
    let changed = if blocked {
        conn.execute(
            "INSERT INTO blocked_sender (ed25519_pub, blocked_at) VALUES (?1, ?2) \
             ON CONFLICT DO NOTHING",
            params![key, now_secs()],
        )?
    } else {
        conn.execute(
            "DELETE FROM blocked_sender WHERE ed25519_pub = ?1",
            params![key],
        )?
    };
    Ok(changed > 0)
}

/// A blocked sender, for the list where they can be unblocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedSenderRow {
    /// The signing key (lowercase hex).
    pub ed25519_pub: String,
    /// When they were blocked (unix seconds).
    pub blocked_at: i64,
    /// Their name in the address book.
    pub contact_label: Option<String>,
    /// How many messages this leaves out.
    pub hidden_count: i64,
}

/// Every blocked sender, the last blocked first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list_blocked_senders(
    conn: &Connection,
    shown: Shown,
) -> rusqlite::Result<Vec<BlockedSenderRow>> {
    let mut stmt = conn.prepare(
        "SELECT b.ed25519_pub, b.blocked_at, c.label, \
                (SELECT COUNT(*) FROM record_signer s \
                 WHERE s.ed25519_pub = b.ed25519_pub \
                   AND EXISTS (SELECT 1 FROM inbox_match m \
                               WHERE m.mirror_seq = s.mirror_seq AND m.feed_id = ?1)) \
         FROM blocked_sender b LEFT JOIN contact c USING (ed25519_pub) \
         ORDER BY b.blocked_at DESC, b.ed25519_pub",
    )?;
    let rows = stmt.query_map(params![shown.feed_id], |row| {
        Ok(BlockedSenderRow {
            ed25519_pub: row.get(0)?,
            blocked_at: row.get(1)?,
            contact_label: row.get(2)?,
            hidden_count: row.get(3)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
