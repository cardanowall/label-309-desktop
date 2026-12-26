//! The publications that are not finished: what the user confirmed, how far each part
//! of it is, and why it goes no further by itself.
//!
//! One publication has one or more parts, and each part is one record. A part stores
//! files, or none. Nothing here says what comes next: that follows from what is written
//! down already. Every step is one write, made as soon as the step is done, so that
//! whoever goes on, in this run of the app or in the next, neither stores nor publishes
//! anything twice.
//!
//! A finished publication is gone from here and is in [`sent`](super::sent). Its last
//! part gets there and ends the publication in one transaction ([`end_part`]).
//!
//! One job at a time works on a publication
//! ([`RunningPublishes`](crate::publish::running::RunningPublishes)). The user can take
//! it from the job by cancelling, so every write says whether it still found its row.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::drafts;
use super::sent::IS_PUBLISHED;
use crate::network::DeploymentNetwork;

/// What the user wants with a record the gateway does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// That it is published.
    Publish,
    /// That it is not: they cancelled what was left.
    Cancel,
    /// That it is not, and that they hear no more of the publication.
    GiveUp,
    /// Nobody can tell. The publication comes from a copy of the database, and may have
    /// been finished or given up after that was made.
    Unknown,
}

impl Wish {
    const ALL: [Self; 4] = [Self::Publish, Self::Cancel, Self::GiveUp, Self::Unknown];

    fn as_str(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::Cancel => "cancel",
            Self::GiveUp => "give-up",
            Self::Unknown => "unknown",
        }
    }
}

impl ToSql for Wish {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for Wish {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        let known = Self::ALL.into_iter().find(|wish| wish.as_str() == text);
        known.ok_or(FromSqlError::InvalidType)
    }
}

/// What the user confirmed with one press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub id: String,
    /// The draft it was composed from, which goes when the publication is finished.
    pub draft_id: Option<String>,
    /// The signing key (hex) of the identity that publishes, which may not be here.
    pub author: String,
    pub provider_id: String,
    /// The account of the gateway it was started on, or last continued on.
    pub provider_fingerprint: String,
    pub network: DeploymentNetwork,
    /// The most it may cost in all, in USD micro-cents.
    pub budget_usd_micros: u64,
    pub wish: Wish,
    /// What has to be put in order before it can go on: a code of [`IpcErrorCode`].
    ///
    /// [`IpcErrorCode`]: crate::ipc::error::IpcErrorCode
    pub stopped_by: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
}

/// A part, as it is when the user confirms it.
#[derive(Debug, Clone)]
pub struct NewPart {
    /// What it publishes, the same for two parts that publish the same.
    pub what: String,
    pub plan_json: String,
    pub price_json: String,
    /// The leaves of its Merkle batch, one after the other.
    pub merkle_leaves: Option<Vec<u8>>,
    /// How many files it has, a stored list of leaves among them.
    pub files: u32,
}

/// One record of a publication, without the leaves of its Merkle batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub position: u32,
    pub plan_json: String,
    pub price_json: String,
    /// It was sent, and the gateway has not said what became of it.
    pub may_be_published: bool,
    /// Under this id it is in Sent.
    pub poe_id: Option<String>,
    /// The SHA-256 (hex) of `record_cbor` when it was written.
    pub record_sha256: Option<String>,
    pub record_cbor: Option<Vec<u8>>,
    /// How many leaves its Merkle batch has.
    pub leaf_count: u64,
}

/// One file of a part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartFile {
    pub index: u32,
    /// How it is sealed, once it is.
    pub enc_json: Option<String>,
    /// What its ciphertext begins with, if it is sealed with a passphrase (hex).
    pub key_commitment: Option<String>,
    /// The SHA-256 (hex) of its ciphertext.
    pub stored_sha256: Option<String>,
    /// The upload that was begun for it.
    pub upload_session_id: Option<String>,
    /// It was sent, and the gateway has not said whether it is stored.
    pub may_be_stored: bool,
    /// How many sealed copies of it were lost after they were sent, each of which may have
    /// been paid for.
    pub lost_copies: u32,
    /// Where it is stored, once it is.
    pub uri: Option<String>,
    /// What storing it cost, if the gateway said so.
    pub charged_usd_micros: Option<u64>,
}

/// How a file was sealed.
#[derive(Debug, Clone, Copy)]
pub struct Sealed<'a> {
    pub enc_json: &'a str,
    pub key_commitment: Option<&'a str>,
    pub stored_sha256: &'a str,
}

/// What became of confirming a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// It is written down.
    Yes,
    /// Not, for another publication here that is not finished publishes the same, or was
    /// made from the same draft.
    UnderWay,
    /// Not, for the same was published before or may have been, and the user was not told
    /// of that.
    PublishedBefore,
}

/// How sure it is that something was published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum HowPublished {
    /// It is in Sent.
    Published,
    /// The user gave it up while a record of it was sent and not answered: the gateway may
    /// have taken it, and be paid for it.
    GivenUp,
    /// The gateway called the record failed, but it was in a transaction, and nobody has
    /// looked for that on the chain yet.
    Failed,
}

impl HowPublished {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "published" => Some(Self::Published),
            "given-up" => Some(Self::GivenUp),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

impl FromSql for HowPublished {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::parse(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

/// What published the same before, or may have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedBefore {
    /// That of the record in Sent, or of the publication that may have become one.
    pub id: String,
    /// Unix seconds.
    pub created_at: i64,
    /// How sure it is.
    pub how: HowPublished,
}

/// The last that published one of `whats`, or may have. A record that failed published
/// nothing if it was in no transaction, or if that was found to be another one. Until
/// somebody has looked it counts, but only where nothing else does: whoever hears that
/// something is published need not hear that it may be.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn published_before<'a>(
    conn: &Connection,
    whats: impl Iterator<Item = &'a str>,
) -> rusqlite::Result<Option<PublishedBefore>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, created_at, how FROM ( \
           SELECT s.poe_id AS id, s.created_at AS created_at, \
             CASE WHEN {IS_PUBLISHED} THEN 'published' ELSE 'failed' END AS how \
           FROM sent_part p JOIN sent s ON s.poe_id = p.poe_id \
           WHERE p.what = ?1 \
             AND ({IS_PUBLISHED} OR (s.tx_hash IS NOT NULL AND s.chain_verified IS NULL)) \
         UNION ALL SELECT given_up.id, given_up.created_at, 'given-up' \
           FROM publish_part p JOIN publication given_up ON given_up.id = p.publication_id \
           WHERE p.what = ?1 AND given_up.wish = 'give-up' \
             AND p.may_be_published = 1 AND p.poe_id IS NULL) \
         ORDER BY how = 'failed', created_at DESC, id DESC LIMIT 1"
    ))?;
    let mut last: Option<PublishedBefore> = None;
    for what in whats {
        let found = stmt
            .query_row([what], |row| {
                Ok(PublishedBefore {
                    id: row.get(0)?,
                    created_at: row.get(1)?,
                    how: row.get(2)?,
                })
            })
            .optional()?;
        let rank = |one: &PublishedBefore| (one.how != HowPublished::Failed, one.created_at);
        let is_before_last =
            |found: &PublishedBefore| last.as_ref().is_none_or(|last| rank(found) > rank(last));
        if let Some(found) = found.filter(is_before_last) {
            last = Some(found);
        }
    }
    Ok(last)
}

/// Whether a record of `publication` was sent and the gateway has not said what became of
/// it.
macro_rules! unanswered {
    () => {
        "EXISTS (SELECT 1 FROM publish_part p WHERE p.publication_id = publication.id \
           AND p.may_be_published = 1 AND p.poe_id IS NULL)"
    };
}

/// Whether the app asks by itself what became of a record of `publication`, whatever the
/// user wants with the rest.
///
/// It does not when something about the gateway has to be put in order first. A disk that
/// did not take the answer is no such thing: it may take the next. And of a publication
/// that was given up the user hears nothing, so nobody would put anything in order for it:
/// it is asked about until there is an answer. Only a record that cannot be read any more
/// is no use asking about.
const ASKING: &str = concat!(
    "(",
    unanswered!(),
    " AND (COALESCE(stopped_by, 'disk-failed') = 'disk-failed' \
       OR (wish = 'give-up' AND stopped_by <> 'record-damaged')))"
);

/// Whether nothing more will be heard of `publication`: there is no record to ask about, or
/// it cannot be read any more.
const NOTHING_TO_HEAR: &str = concat!(
    "(NOT ",
    unanswered!(),
    " OR COALESCE(stopped_by, '') = 'record-damaged')"
);

/// Whether nothing is lost with `publication`: neither a record that is or may be
/// published, nor a file whose storage was or may have been paid for.
const NOTHING_TO_LOSE: &str = "NOT EXISTS (SELECT 1 FROM publish_part p \
       WHERE p.publication_id = publication.id \
         AND (p.may_be_published = 1 OR p.poe_id IS NOT NULL)) \
     AND NOT EXISTS (SELECT 1 FROM publish_file f \
       WHERE f.publication_id = publication.id \
         AND (f.may_be_stored = 1 OR f.lost_copies > 0 \
              OR (f.uri IS NOT NULL AND COALESCE(f.charged_usd_micros, 1) > 0)))";

const PUBLICATION: &str = "id, draft_id, author, provider_id, provider_fingerprint, \
     network, budget_usd_micros, wish, stopped_by, created_at";

fn to_publication(row: &Row<'_>) -> rusqlite::Result<Publication> {
    Ok(Publication {
        id: row.get(0)?,
        draft_id: row.get(1)?,
        author: row.get(2)?,
        provider_id: row.get(3)?,
        provider_fingerprint: row.get(4)?,
        network: row.get(5)?,
        budget_usd_micros: row.get::<_, i64>(6)?.unsigned_abs(),
        wish: row.get(7)?,
        stopped_by: row.get(8)?,
        created_at: row.get(9)?,
    })
}

/// Write down what the user confirmed, unless the same is being published already.
/// `known` is the id of what [`published_before`] found when they confirmed it, as far as
/// they were told.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn insert(
    conn: &mut Connection,
    publication: &Publication,
    parts: &[NewPart],
    known: Option<&str>,
) -> rusqlite::Result<Inserted> {
    let tx = conn.transaction()?;
    let under_way = "SELECT 1 FROM publish_part p \
         JOIN publication other ON other.id = p.publication_id \
         WHERE p.what = ?1 AND other.wish <> 'give-up'";
    for part in parts {
        if tx.prepare(under_way)?.exists([&part.what])? {
            return Ok(Inserted::UnderWay);
        }
    }
    // It is kept with the publication from now on.
    drafts::keep_composition(&tx, None)?;
    let of_draft = "SELECT 1 FROM publication WHERE draft_id = ?1";
    if tx.prepare(of_draft)?.exists([&publication.draft_id])? {
        return Ok(Inserted::UnderWay);
    }
    let whats = parts.iter().map(|part| part.what.as_str());
    let last = published_before(&tx, whats)?;
    if last.is_some_and(|last| Some(last.id.as_str()) != known) {
        return Ok(Inserted::PublishedBefore);
    }
    tx.execute(
        &format!(
            "INSERT INTO publication ({PUBLICATION}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
        ),
        params![
            publication.id,
            publication.draft_id,
            publication.author,
            publication.provider_id,
            publication.provider_fingerprint,
            publication.network,
            in_sqlite(publication.budget_usd_micros),
            publication.wish,
            publication.stopped_by,
            publication.created_at,
        ],
    )?;
    for (position, part) in (0_u32..).zip(parts) {
        tx.execute(
            "INSERT INTO publish_part \
             (publication_id, position, what, plan_json, price_json, merkle_leaves) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                publication.id,
                position,
                part.what,
                part.plan_json,
                part.price_json,
                part.merkle_leaves
            ],
        )?;
        for index in 0..part.files {
            tx.execute(
                "INSERT INTO publish_file (publication_id, position, file_index) \
                 VALUES (?1, ?2, ?3)",
                params![publication.id, position, index],
            )?;
        }
    }
    tx.commit()?;
    Ok(Inserted::Yes)
}

/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<Publication>> {
    conn.query_row(
        &format!("SELECT {PUBLICATION} FROM publication WHERE id = ?1"),
        [id],
        to_publication,
    )
    .optional()
}

/// An amount as SQLite has it. More than fits is more than anybody pays.
fn in_sqlite(usd_micros: u64) -> i64 {
    i64::try_from(usd_micros).unwrap_or(i64::MAX)
}

/// Those the user has not given up, the newest first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Publication>> {
    let mut publications = all(conn)?;
    publications.retain(|publication| publication.wish != Wish::GiveUp);
    Ok(publications)
}

/// Every one that is written down, also those that were given up and wait for an answer. The
/// newest first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn all(conn: &Connection) -> rusqlite::Result<Vec<Publication>> {
    conn.prepare(&format!(
        "SELECT {PUBLICATION} FROM publication ORDER BY created_at DESC, id"
    ))?
    .query_map([], to_publication)?
    .collect()
}

/// Those the app asks the gateway about by itself, the oldest first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn asking(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare(&format!(
        "SELECT id FROM publication WHERE {ASKING} ORDER BY created_at, id"
    ))?
    .query_map([], |row| row.get(0))?
    .collect()
}

/// The parts of a publication, in their order.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn parts(conn: &Connection, id: &str) -> rusqlite::Result<Vec<Part>> {
    conn.prepare(
        "SELECT position, plan_json, price_json, may_be_published, poe_id, \
                record_sha256, record_cbor, COALESCE(length(merkle_leaves), 0) / 32 \
         FROM publish_part WHERE publication_id = ?1 ORDER BY position",
    )?
    .query_map([id], |row| {
        Ok(Part {
            position: row.get(0)?,
            plan_json: row.get(1)?,
            price_json: row.get(2)?,
            may_be_published: row.get(3)?,
            poe_id: row.get(4)?,
            record_sha256: row.get(5)?,
            record_cbor: row.get(6)?,
            leaf_count: row.get::<_, i64>(7)?.unsigned_abs(),
        })
    })?
    .collect()
}

/// The leaves of the Merkle batch of a part, one after the other.
///
/// # Errors
///
/// Propagates any `rusqlite` error, also when there is no such part.
pub fn merkle_leaves(
    conn: &Connection,
    id: &str,
    position: u32,
) -> rusqlite::Result<Option<Vec<u8>>> {
    conn.query_row(
        "SELECT merkle_leaves FROM publish_part WHERE publication_id = ?1 AND position = ?2",
        params![id, position],
        |row| row.get(0),
    )
}

/// Write a plan down anew that publishes the same.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_plan(
    conn: &Connection,
    id: &str,
    position: u32,
    plan_json: &str,
) -> rusqlite::Result<bool> {
    set_of_part(conn, "plan_json = ?3", params![id, position, plan_json])
}

/// A plan without the places of its files, only with their names: it came from another
/// device, where they were in other places.
pub(super) fn without_places(plan_json: &str) -> rusqlite::Result<String> {
    let mut plan: serde_json::Value =
        serde_json::from_str(plan_json).map_err(|error| drafts::unreadable(0, error))?;
    let files = plan.get_mut("files").and_then(|files| files.as_array_mut());
    for file in files.into_iter().flatten() {
        if let Some(serde_json::Value::String(path)) = file.get_mut("path") {
            let name = drafts::parts_of(path)
                .next()
                .unwrap_or_default()
                .to_string();
            *path = name;
        }
    }
    Ok(plan.to_string())
}

/// What a part publishes, the same for two parts that publish the same.
///
/// # Errors
///
/// Propagates any `rusqlite` error, also when there is no such part.
pub fn what(conn: &Connection, id: &str, position: u32) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT what FROM publish_part WHERE publication_id = ?1 AND position = ?2",
        params![id, position],
        |row| row.get(0),
    )
}

/// The files of a part, in their order.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn files(conn: &Connection, id: &str, position: u32) -> rusqlite::Result<Vec<PartFile>> {
    conn.prepare(
        "SELECT file_index, enc_json, key_commitment, stored_sha256, \
                upload_session_id, may_be_stored, lost_copies, uri, charged_usd_micros \
         FROM publish_file WHERE publication_id = ?1 AND position = ?2 ORDER BY file_index",
    )?
    .query_map(params![id, position], |row| {
        Ok(PartFile {
            index: row.get(0)?,
            enc_json: row.get(1)?,
            key_commitment: row.get(2)?,
            stored_sha256: row.get(3)?,
            upload_session_id: row.get(4)?,
            may_be_stored: row.get(5)?,
            lost_copies: row.get(6)?,
            uri: row.get(7)?,
            charged_usd_micros: row
                .get::<_, Option<i64>>(8)?
                .and_then(|charged| u64::try_from(charged).ok()),
        })
    })?
    .collect()
}

/// A file is sealed and its ciphertext is on the disk. An upload that was begun was one of
/// other bytes.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_sealed(
    conn: &Connection,
    id: &str,
    position: u32,
    index: u32,
    sealed: Sealed<'_>,
) -> rusqlite::Result<bool> {
    set_of_file(
        conn,
        "enc_json = ?4, key_commitment = ?5, stored_sha256 = ?6, upload_session_id = NULL",
        params![
            id,
            position,
            index,
            sealed.enc_json,
            sealed.key_commitment,
            sealed.stored_sha256,
        ],
    )
}

/// The ciphertext of a file is not on the disk any more, or is another one, and the file has
/// to be sealed again.
///
/// If the ciphertext was sent, it may be stored, and what is sealed again is stored and paid
/// for on its own. So the publication stops at the same moment for the user to agree to that.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_copy_lost(
    conn: &Connection,
    id: &str,
    position: u32,
    index: u32,
) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE publication SET stopped_by = 'sealed-copy-lost' \
         WHERE id = ?1 AND EXISTS (SELECT 1 FROM publish_file \
           WHERE publication_id = ?1 AND position = ?2 AND file_index = ?3 \
             AND may_be_stored = 1)",
        params![id, position, index],
    )?;
    let is_there = set_of_file(
        &tx,
        "enc_json = NULL, key_commitment = NULL, stored_sha256 = NULL, \
         upload_session_id = NULL, lost_copies = lost_copies + may_be_stored, may_be_stored = 0",
        params![id, position, index],
    )?;
    tx.commit()?;
    Ok(is_there)
}

/// An upload was begun, and can be continued under this id.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_upload_session(
    conn: &Connection,
    id: &str,
    position: u32,
    index: u32,
    session_id: &str,
) -> rusqlite::Result<bool> {
    set_of_file(
        conn,
        "upload_session_id = ?4",
        params![id, position, index, session_id],
    )
}

/// A file is about to be sent, or the gateway said that it is not stored.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_may_be_stored(
    conn: &Connection,
    id: &str,
    position: u32,
    index: u32,
    may_be: bool,
) -> rusqlite::Result<bool> {
    set_of_file(
        conn,
        "may_be_stored = ?4",
        params![id, position, index, may_be],
    )
}

/// A file is stored, and this is what it cost.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_stored(
    conn: &Connection,
    id: &str,
    position: u32,
    index: u32,
    uri: &str,
    charged_usd_micros: Option<u64>,
) -> rusqlite::Result<bool> {
    // More than fits is no price. It is kept as one that is not known.
    let charged = charged_usd_micros.and_then(|charged| i64::try_from(charged).ok());
    set_of_file(
        conn,
        "uri = ?4, charged_usd_micros = ?5, upload_session_id = NULL, may_be_stored = 0",
        params![id, position, index, uri, charged],
    )
}

/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_price(
    conn: &Connection,
    id: &str,
    position: u32,
    price_json: &str,
) -> rusqlite::Result<bool> {
    set_of_part(conn, "price_json = ?3", params![id, position, price_json])
}

/// The record of a part is ready to be sent.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_record(
    conn: &Connection,
    id: &str,
    position: u32,
    record_cbor: &[u8],
    record_sha256: &str,
) -> rusqlite::Result<bool> {
    set_of_part(
        conn,
        "record_cbor = ?3, record_sha256 = ?4",
        params![id, position, record_cbor, record_sha256],
    )
}

/// The record of a part is about to be sent, or the gateway said that it does not have
/// it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_may_be_published(
    conn: &Connection,
    id: &str,
    position: u32,
    may_be: bool,
) -> rusqlite::Result<bool> {
    set_of_part(conn, "may_be_published = ?3", params![id, position, may_be])
}

/// The record of a part is in Sent under `poe_id`. With the last one, the publication is
/// finished: it goes, and the draft it was composed from goes with it.
///
/// `conn` is the transaction that writes the row in Sent.
///
/// Another device may have published the part too, and its record have come from there. That
/// stays in Sent, and the part is the one that was published here.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn end_part(conn: &Connection, id: &str, position: u32, poe_id: &str) -> rusqlite::Result<()> {
    set_of_part(conn, "poe_id = ?3", params![id, position, poe_id])?;
    conn.execute(
        "INSERT INTO sent_part (publication_id, part, what, poe_id) \
         SELECT publication_id, position, what, poe_id FROM publish_part \
           WHERE publication_id = ?1 AND position = ?2 \
         ON CONFLICT DO UPDATE SET what = excluded.what, poe_id = excluded.poe_id",
        params![id, position],
    )?;
    remove_finished(conn, Some(id)).map(drop)
}

/// Remove the publications that have all their parts in Sent, or only `id` if it is one of
/// them, and the drafts they were composed from. Returns how many there were.
fn remove_finished(conn: &Connection, id: Option<&str>) -> rusqlite::Result<usize> {
    let finished = "(?1 IS NULL OR id = ?1) AND NOT EXISTS (SELECT 1 FROM publish_part p \
         WHERE p.publication_id = publication.id AND p.poe_id IS NULL)";
    conn.execute(
        &format!(
            "DELETE FROM draft WHERE id IN (SELECT draft_id FROM publication WHERE {finished})"
        ),
        [id],
    )?;
    conn.execute(&format!("DELETE FROM publication WHERE {finished}"), [id])
}

/// Sent says of parts that they are there, though they were published on another device:
/// they are not to be published again. Returns how many publications are finished by that.
///
/// A part whose own record was sent from here and is another one stays: it may be published
/// too, and only the answer to it says so.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn end_those_in_sent(conn: &Connection) -> rusqlite::Result<u32> {
    conn.execute_batch(
        "UPDATE publish_part AS p SET poe_id = s.poe_id \
           FROM sent_part s JOIN sent r USING (poe_id) JOIN publication u ON u.id = s.publication_id \
         WHERE s.publication_id = p.publication_id AND s.part = p.position \
           AND s.what = p.what AND r.network = u.network \
           AND (p.may_be_published = 0 OR p.record_sha256 = r.record_sha256) \
           AND p.poe_id IS NULL",
    )?;
    let ended = remove_finished(conn, None)?;
    Ok(u32::try_from(ended).unwrap_or(u32::MAX))
}

/// Take what was done for the publications that are under way here and in `archive`, an
/// attached database with the same tables, on whose device they got further: what was stored
/// and paid for there is not to be stored and paid for again. Returns how many there are.
///
/// A part is taken as a whole, and only if nothing was done for it here that is not known
/// there. The user is asked about it again.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn take_progress(conn: &Connection) -> rusqlite::Result<u32> {
    const OF_PART: &str = "f.publication_id = h.publication_id AND f.position = h.position";
    // What was done for a file, but not whether it may have been stored: in what comes from
    // another device, nobody knows that.
    const DONE: &str = "enc_json, stored_sha256, lost_copies, uri";
    let done = |of: &str| {
        let columns = DONE.split(", ").map(|column| format!("{of}.{column}"));
        columns.collect::<Vec<_>>().join(", ")
    };
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE part_further AS \
         SELECT h.publication_id, h.position FROM main.publish_part h \
           JOIN archive.publish_part a USING (publication_id, position) \
           JOIN main.publication hp ON hp.id = h.publication_id \
           JOIN archive.publication ap ON ap.id = h.publication_id \
         WHERE hp.wish <> 'give-up' AND ap.wish <> 'give-up' \
           AND h.publication_id NOT IN (SELECT id FROM running) \
           AND ap.provider_fingerprint = hp.provider_fingerprint \
           AND a.what = h.what \
           AND a.poe_id IS NULL AND h.poe_id IS NULL AND h.record_cbor IS NULL \
           AND NOT EXISTS ( \
             SELECT 1 FROM main.publish_file f \
               LEFT JOIN archive.publish_file t USING (publication_id, position, file_index) \
             WHERE {OF_PART} AND (f.lost_copies > COALESCE(t.lost_copies, 0) \
               OR (f.stored_sha256 IS NOT NULL \
                   AND (f.stored_sha256, f.enc_json) IS NOT (t.stored_sha256, t.enc_json)) \
               OR (f.uri IS NOT NULL AND f.uri IS NOT t.uri) \
               OR (f.may_be_stored = 1 AND t.uri IS NULL AND t.may_be_stored IS NOT 1))) \
           AND (a.record_cbor IS NOT NULL OR EXISTS ( \
             SELECT 1 FROM main.publish_file f \
               JOIN archive.publish_file t USING (publication_id, position, file_index) \
             WHERE {OF_PART} AND ({}) IS NOT ({}))); \
         UPDATE main.publish_part AS h SET record_cbor = a.record_cbor, \
             record_sha256 = a.record_sha256, may_be_published = a.may_be_published \
           FROM archive.publish_part a \
           WHERE a.publication_id = h.publication_id AND a.position = h.position \
             AND (h.publication_id, h.position) IN part_further; \
         DELETE FROM main.publish_file WHERE (publication_id, position) IN part_further; \
         INSERT INTO main.publish_file SELECT * FROM archive.publish_file \
           WHERE (publication_id, position) IN part_further; \
         UPDATE main.publication AS h SET wish = a.wish, stopped_by = a.stopped_by \
           FROM archive.publication a \
           WHERE a.id = h.id AND h.id IN (SELECT publication_id FROM part_further);",
        done("f"),
        done("t"),
    ))?;
    conn.query_row(
        "SELECT COUNT(DISTINCT publication_id) FROM part_further",
        [],
        |row| row.get(0),
    )
}

/// What a publication waits for before it can go on, or with `None`, that there is nothing.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn stop(conn: &Connection, id: &str, reason: Option<&str>) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE publication SET stopped_by = ?2 WHERE id = ?1",
        params![id, reason],
    )?;
    Ok(changed > 0)
}

/// The user does not want what the gateway does not have yet to be published.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn cancel(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE publication SET wish = 'cancel' WHERE id = ?1 AND wish <> 'give-up'",
        [id],
    )?;
    Ok(changed > 0)
}

/// The user wants a publication to go on, on the account that `fingerprint` says, and to
/// cost no more than `budget_usd_micros`. An upload that was begun on another account cannot
/// be continued.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn go_on(
    conn: &Connection,
    id: &str,
    fingerprint: &str,
    budget_usd_micros: u64,
) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE publish_file SET upload_session_id = NULL WHERE publication_id = \
           (SELECT id FROM publication WHERE id = ?1 AND provider_fingerprint <> ?2)",
        params![id, fingerprint],
    )?;
    let goes_on = tx.execute(
        "UPDATE publication SET wish = 'publish', stopped_by = NULL, \
           provider_fingerprint = ?2, budget_usd_micros = ?3 \
         WHERE id = ?1 AND wish <> 'give-up'",
        params![id, fingerprint, in_sqlite(budget_usd_micros)],
    )?;
    tx.commit()?;
    Ok(goes_on > 0)
}

/// The user gives a publication up. Only a record that was sent stays, until there is an
/// answer: if it is published, the user finds it in Sent. Returns whether there was anything
/// to give up.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn give_up(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let removed = tx.execute(
        &format!(
            "DELETE FROM publication WHERE id = ?1 AND wish <> 'give-up' AND {NOTHING_TO_HEAR}"
        ),
        [id],
    )?;
    let kept = tx.execute(
        "UPDATE publication SET wish = 'give-up', draft_id = NULL \
         WHERE id = ?1 AND wish <> 'give-up'",
        [id],
    )?;
    if kept > 0 {
        tx.execute(
            "DELETE FROM publish_part \
             WHERE publication_id = ?1 AND (may_be_published = 0 OR poe_id IS NOT NULL)",
            [id],
        )?;
    }
    tx.commit()?;
    Ok(removed + kept > 0)
}

/// Forget a publication that was given up, unless its answer is still waited for. Returns
/// whether it was.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn end_given_up(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    let removed = conn.execute(
        &format!(
            "DELETE FROM publication WHERE id = ?1 AND wish = 'give-up' AND {NOTHING_TO_HEAR}"
        ),
        [id],
    )?;
    Ok(removed > 0)
}

/// Forget a publication if nothing is lost with it. Returns whether it was.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn remove_if_nothing_is_lost(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    let removed = conn.execute(
        &format!("DELETE FROM publication WHERE id = ?1 AND {NOTHING_TO_LOSE}"),
        [id],
    )?;
    Ok(removed > 0)
}

/// The publications on a gateway that the user has not given up, and for each whether the
/// app asks by itself what became of it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn on_provider(conn: &Connection, provider_id: &str) -> rusqlite::Result<Vec<(String, bool)>> {
    conn.prepare(&format!(
        "SELECT id, {ASKING} FROM publication WHERE provider_id = ?1 AND wish <> 'give-up'"
    ))?
    .query_map([provider_id], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// Whether a gateway was sent a record of which only it can say what became of it, and the
/// user waits for nothing here any more: the publication was given up, or it is over and the
/// record is in Sent without a transaction.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn is_owed_an_answer(conn: &Connection, provider_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM publication \
                            WHERE provider_id = ?1 AND wish = 'give-up' \
                              AND NOT {NOTHING_TO_HEAR}) \
                 OR EXISTS (SELECT 1 FROM sent \
                            WHERE provider_id = ?1 AND tx_hash IS NULL \
                              AND status NOT IN ('confirmed', 'failed'))"
        ),
        [provider_id],
        |row| row.get(0),
    )
}

/// The uploads of a publication that were begun and not finished.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn upload_sessions(conn: &Connection, id: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
        "SELECT upload_session_id FROM publish_file \
         WHERE publication_id = ?1 AND upload_session_id IS NOT NULL",
    )?
    .query_map([id], |row| row.get(0))?
    .collect()
}

/// The files of a publication that are sealed and not stored yet, as `(part, file)`. Their
/// ciphertext is on the disk, and no other is needed.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn sealed_files(conn: &Connection, id: &str) -> rusqlite::Result<Vec<(u32, u32)>> {
    conn.prepare(
        "SELECT position, file_index FROM publish_file \
         WHERE publication_id = ?1 AND stored_sha256 IS NOT NULL AND uri IS NULL",
    )?
    .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// Forget what was cancelled and loses nothing, and what was given up and of which nothing
/// more will be heard.
/// Only for the start, before anything runs: the app was closed before the job could do it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn remove_ended(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "DELETE FROM publication WHERE wish = 'cancel' AND {NOTHING_TO_LOSE}; \
         DELETE FROM publication WHERE wish = 'give-up' AND {NOTHING_TO_HEAR};"
    ))
}

/// This database is a copy that was made earlier. What it has as begun may have been
/// finished, cancelled or given up since, and nothing here can tell. So nothing goes on by
/// itself, and the user decides about each. That goes for one of which nothing was paid for
/// when the copy was made, too: it may have been published since. A sealed file may have been
/// stored after the copy was made. A record that waits for an answer is asked about: that
/// publishes nothing.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn doubt(conn: &Connection) -> rusqlite::Result<()> {
    remove_ended(conn)?;
    conn.execute_batch(
        "UPDATE publish_file SET may_be_stored = 1 \
           WHERE stored_sha256 IS NOT NULL AND uri IS NULL; \
         UPDATE publication SET wish = 'unknown', \
             stopped_by = CASE stopped_by WHEN 'sealed-copy-lost' THEN stopped_by END \
           WHERE wish <> 'give-up';",
    )
}

/// `set` a column of the part `(?1, ?2)`. Returns whether there is such a part.
fn set_of_part(
    conn: &Connection,
    set: &str,
    params: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        &format!("UPDATE publish_part SET {set} WHERE publication_id = ?1 AND position = ?2"),
        params,
    )?;
    Ok(changed > 0)
}

/// `set` a column of the file `(?1, ?2, ?3)`. Returns whether there is such a file.
fn set_of_file(
    conn: &Connection,
    set: &str,
    params: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE publish_file SET {set} \
             WHERE publication_id = ?1 AND position = ?2 AND file_index = ?3"
        ),
        params,
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::fixtures;

    /// The publication `p` with one part of one file.
    fn begun() -> (tempfile::TempDir, Database) {
        let (dir, db) = fixtures::database();
        let mut conn = db.get().unwrap();
        crate::db::providers::insert(&conn, &fixtures::provider("g", true)).unwrap();
        let publication = fixtures::publication("p", "g");
        insert(&mut conn, &publication, &[fixtures::part(1)], None).unwrap();
        (dir, db)
    }

    #[test]
    fn a_draft_is_published_once_at_a_time() {
        let (_dir, db) = begun();
        let mut conn = db.get().unwrap();
        let mut begin = |id: &str| {
            let publication = Publication {
                draft_id: Some("d".to_string()),
                ..fixtures::publication(id, "g")
            };
            insert(&mut conn, &publication, &[fixtures::part(1)], None).unwrap()
        };
        assert_eq!(begin("one"), Inserted::Yes);
        assert_eq!(begin("two"), Inserted::UnderWay);
        give_up(&db.get().unwrap(), "one").unwrap();
        assert_eq!(begin("two"), Inserted::Yes);
    }

    #[test]
    fn a_publication_goes_by_itself_only_when_nothing_is_lost_with_it() {
        type Step = fn(&Connection) -> rusqlite::Result<bool>;
        let steps: [(&str, Step, bool); 8] = [
            ("begun", |_| Ok(true), true),
            (
                "being uploaded",
                |conn| set_upload_session(conn, "p", 0, 0, "s"),
                true,
            ),
            (
                "uploaded without an answer",
                |conn| set_may_be_stored(conn, "p", 0, 0, true),
                false,
            ),
            (
                "sealed again after its copy was sent and lost",
                |conn| {
                    set_may_be_stored(conn, "p", 0, 0, true)?;
                    set_copy_lost(conn, "p", 0, 0)
                },
                false,
            ),
            (
                "stored for free",
                |conn| set_stored(conn, "p", 0, 0, "ar://x", Some(0)),
                true,
            ),
            (
                "stored and paid for",
                |conn| set_stored(conn, "p", 0, 0, "ar://x", Some(1)),
                false,
            ),
            (
                "stored at an unknown price",
                |conn| set_stored(conn, "p", 0, 0, "ar://x", None),
                false,
            ),
            (
                "sent without an answer",
                |conn| set_may_be_published(conn, "p", 0, true),
                false,
            ),
        ];
        for (what, step, goes) in steps {
            let (_dir, db) = begun();
            let conn = db.get().unwrap();
            assert!(step(&conn).unwrap(), "{what}");
            let is_gone = remove_if_nothing_is_lost(&conn, "p").unwrap();
            assert_eq!(is_gone, goes, "{what}");
            assert_eq!(get(&conn, "p").unwrap().is_none(), goes, "{what}");
        }
    }

    #[test]
    fn an_upload_is_not_continued_on_another_account() {
        let (_dir, db) = begun();
        let conn = db.get().unwrap();
        let account = get(&conn, "p").unwrap().unwrap().provider_fingerprint;
        set_upload_session(&conn, "p", 0, 0, "s").unwrap();
        stop(&conn, "p", Some("key-rejected")).unwrap();
        assert!(go_on(&conn, "p", &account, 5).unwrap());
        assert_eq!(upload_sessions(&conn, "p").unwrap(), ["s"]);
        let goes_on = get(&conn, "p").unwrap().unwrap();
        assert_eq!((goes_on.stopped_by, goes_on.budget_usd_micros), (None, 5));
        assert!(go_on(&conn, "p", "another account", 5).unwrap());
        assert!(upload_sessions(&conn, "p").unwrap().is_empty());
    }

    fn publishing(what: &str) -> NewPart {
        NewPart {
            what: what.to_string(),
            ..fixtures::part(1)
        }
    }

    #[test]
    fn the_same_is_not_taken_on_a_second_time_while_the_first_goes_on_or_unseen_after() {
        let (_dir, db) = half_done();
        let mut conn = db.get().unwrap();
        let again = fixtures::publication("q", "g");
        let parts = [publishing("another"), publishing("the same")];
        let mut confirm = |known| insert(&mut conn, &again, &parts, known).unwrap();
        assert_eq!(confirm(Some("p")), Inserted::UnderWay);
        assert_eq!(get(&db.get().unwrap(), "q").unwrap(), None);
        // It was sent, and may be published yet.
        give_up(&db.get().unwrap(), "p").unwrap();
        assert_eq!(confirm(None), Inserted::PublishedBefore);
        assert_eq!(confirm(Some("p")), Inserted::Yes);
    }

    #[test]
    fn what_is_in_sent_is_published_again_only_by_somebody_who_knows_of_it() {
        let (_dir, db) = half_done();
        let mut conn = db.get().unwrap();
        let again = fixtures::publication("q", "g");
        let parts = [publishing("another"), publishing("a")];
        // The first one is over. It has published two things.
        end_part(&conn, "p", 1, "poe_2").unwrap();
        give_up(&conn, "p").unwrap();
        let mut confirm = |known| insert(&mut conn, &again, &parts, known).unwrap();
        assert_eq!(confirm(None), Inserted::PublishedBefore);
        assert_eq!(confirm(Some("poe_0")), Inserted::PublishedBefore);
        assert_eq!(get(&db.get().unwrap(), "q").unwrap(), None);
        assert_eq!(confirm(Some("poe_1")), Inserted::Yes);
    }

    #[test]
    fn a_record_that_two_publications_became_is_that_of_both() {
        let (_dir, db) = half_done();
        let mut conn = db.get().unwrap();
        let again = fixtures::publication("q", "g");
        let part = publishing("a");
        give_up(&conn, "p").unwrap();
        let again = insert(&mut conn, &again, &[part], Some("poe_1")).unwrap();
        assert_eq!(again, Inserted::Yes);
        end_part(&conn, "q", 0, "poe_1").unwrap();
        for id in ["p", "q"] {
            let records = crate::db::sent::of_publication(&conn, id).unwrap();
            assert_eq!(records.len(), 1, "{id}");
            assert_eq!(records[0].poe_id, "poe_1", "{id}");
        }
    }

    /// The publication `p` with a part that is in Sent, one that was sent without an answer
    /// and one that was not sent.
    fn half_done() -> (tempfile::TempDir, Database) {
        let (dir, db) = fixtures::database();
        let mut conn = db.get().unwrap();
        crate::db::providers::insert(&conn, &fixtures::provider("g", true)).unwrap();
        let publication = Publication {
            draft_id: Some("draft".to_string()),
            ..fixtures::publication("p", "g")
        };
        let parts = [
            publishing("a"),
            publishing("the same"),
            publishing("a third one"),
        ];
        insert(&mut conn, &publication, &parts, None).unwrap();
        for id in ["poe_1", "poe_2"] {
            crate::db::sent::insert(&conn, &fixtures::sent(id, "submitting")).unwrap();
        }
        end_part(&conn, "p", 0, "poe_1").unwrap();
        set_may_be_published(&conn, "p", 1, true).unwrap();
        (dir, db)
    }

    #[test]
    fn what_is_published_is_not_composed_any_more() {
        let (_dir, db) = fixtures::database();
        let mut conn = db.get().unwrap();
        crate::db::providers::insert(&conn, &fixtures::provider("g", true)).unwrap();
        let payload = fixtures::draft("draft").payload;
        let composition = crate::db::models::Composition {
            draft_id: None,
            payload,
            merkle_text: String::new(),
            updated_at: 1,
        };
        crate::db::drafts::keep_composition(&conn, Some(&composition)).unwrap();
        let is_kept = |conn: &Connection| crate::db::drafts::kept_composition(conn).unwrap();
        insert(
            &mut conn,
            &fixtures::publication("p", "g"),
            &[publishing("a")],
            None,
        )
        .unwrap();
        assert_eq!(is_kept(&conn), None);
        // The same is under way already, and what is composed stays with the user.
        crate::db::drafts::keep_composition(&conn, Some(&composition)).unwrap();
        let again = fixtures::publication("q", "g");
        let again = insert(&mut conn, &again, &[publishing("a")], None).unwrap();
        assert_eq!(again, Inserted::UnderWay);
        assert_eq!(is_kept(&conn), Some((composition, None)));
    }

    #[test]
    fn a_draft_is_read_together_with_what_was_made_from_it() {
        let (_dir, db) = half_done();
        let conn = db.get().unwrap();
        crate::db::drafts::upsert(&conn, &fixtures::draft("draft")).unwrap();
        let made_from = |id: &str| {
            let found = crate::db::drafts::get_with_publication(&conn, id).unwrap();
            found.map(|(_, publication)| publication)
        };
        assert_eq!(made_from("draft"), Some(Some("p".to_string())));
        // What is given up can be composed anew.
        assert!(give_up(&conn, "p").unwrap());
        assert_eq!(made_from("draft"), Some(None));
        assert_eq!(made_from("another"), None);
    }

    #[test]
    fn of_what_is_given_up_only_the_answer_is_waited_for() {
        let (_dir, db) = half_done();
        let mut conn = db.get().unwrap();
        assert!(give_up(&conn, "p").unwrap());
        assert!(!give_up(&conn, "p").unwrap());
        assert_eq!(list(&conn).unwrap(), []);
        assert_eq!(on_provider(&conn, "g").unwrap(), []);
        assert_eq!(asking(&conn).unwrap(), ["p"]);
        let left: Vec<u32> = parts(&conn, "p")
            .unwrap()
            .iter()
            .map(|p| p.position)
            .collect();
        assert_eq!(left, [1]);
        // It cannot be taken up again, and the same can be published anew.
        assert!(!go_on(&conn, "p", "account", 1).unwrap());
        assert!(!cancel(&conn, "p").unwrap());
        let anew = fixtures::publication("q", "g");
        let anew = insert(&mut conn, &anew, &[publishing("the same")], Some("p")).unwrap();
        assert_eq!(anew, Inserted::Yes);
        end_part(&conn, "p", 1, "poe_2").unwrap();
        assert_eq!(get(&conn, "p").unwrap(), None);
    }

    #[test]
    fn what_is_given_up_stays_as_long_as_there_is_something_to_hear() {
        for (is_sent, reason, stays) in [
            (true, None, true),
            (true, Some("key-rejected"), true),
            (true, Some("record-damaged"), false),
            (false, None, false),
            (false, Some("key-rejected"), false),
        ] {
            let (_dir, db) = half_done();
            let conn = db.get().unwrap();
            set_may_be_published(&conn, "p", 1, is_sent).unwrap();
            stop(&conn, "p", reason).unwrap();
            assert!(give_up(&conn, "p").unwrap());
            let is_there = || get(&conn, "p").unwrap().is_some();
            assert_eq!(is_there(), stays, "{is_sent} {reason:?}");
            assert_eq!(!asking(&conn).unwrap().is_empty(), stays);
            // Whatever stops the asking later is no answer either.
            stop(&conn, "p", Some("key-rejected")).unwrap();
            assert!(!end_given_up(&conn, "p").unwrap());
            remove_ended(&conn).unwrap();
            assert_eq!(is_there(), stays, "{is_sent} {reason:?}");
        }
    }

    #[test]
    fn a_lost_copy_that_was_sent_waits_for_the_user_from_that_moment_on() {
        for was_sent in [true, false] {
            let (_dir, db) = begun();
            let conn = db.get().unwrap();
            set_sealed(&conn, "p", 0, 0, SEALED).unwrap();
            set_may_be_stored(&conn, "p", 0, 0, was_sent).unwrap();
            assert!(set_copy_lost(&conn, "p", 0, 0).unwrap());
            let stopped_by = || get(&conn, "p").unwrap().unwrap().stopped_by;
            let expected = was_sent.then(|| "sealed-copy-lost".to_string());
            assert_eq!(stopped_by(), expected);
            let file = files(&conn, "p", 0).unwrap().remove(0);
            assert_eq!((file.enc_json, file.stored_sha256), (None, None));
            assert_eq!(
                (file.may_be_stored, file.lost_copies),
                (false, u32::from(was_sent))
            );
            doubt(&conn).unwrap();
            assert_eq!(stopped_by(), expected);
        }
    }

    const SEALED: Sealed<'static> = Sealed {
        enc_json: "{}",
        key_commitment: None,
        stored_sha256: "ab",
    };

    #[test]
    fn what_a_copy_has_as_begun_goes_on_only_when_the_user_says_so() {
        let (_dir, db) = half_done();
        let mut conn = db.get().unwrap();
        for id in ["paid", "begun", "cancelled", "given up"] {
            let publication = fixtures::publication(id, "g");
            insert(&mut conn, &publication, &[fixtures::part(2)], None).unwrap();
        }
        set_stored(&conn, "paid", 0, 0, "ar://x", Some(1)).unwrap();
        set_sealed(&conn, "paid", 0, 1, SEALED).unwrap();
        cancel(&conn, "cancelled").unwrap();
        set_may_be_published(&conn, "given up", 0, true).unwrap();
        give_up(&conn, "given up").unwrap();

        doubt(&conn).unwrap();
        let mut wishes: Vec<(String, Wish)> = list(&conn)
            .unwrap()
            .into_iter()
            .map(|publication| (publication.id, publication.wish))
            .collect();
        wishes.sort_by(|a, b| a.0.cmp(&b.0));
        // The one that was only begun may have been published after the copy was made.
        let expected = ["begun", "p", "paid"].map(|id| (id, Wish::Unknown));
        assert_eq!(wishes, expected.map(|(id, wish)| (id.to_string(), wish)));
        assert_eq!(asking(&conn).unwrap(), ["given up", "p"]);
        // It may have been stored since the copy was made.
        let of_paid = files(&conn, "paid", 0).unwrap();
        assert!(!of_paid[0].may_be_stored && of_paid[1].may_be_stored);
    }

    #[test]
    fn a_gateway_that_has_to_be_put_in_order_is_not_asked() {
        let (_dir, db) = half_done();
        let conn = db.get().unwrap();
        cancel(&conn, "p").unwrap();
        for (reason, is_asked) in [
            (Some("key-rejected"), false),
            (Some("disk-failed"), true),
            (None, true),
        ] {
            stop(&conn, "p", reason).unwrap();
            assert_eq!(!asking(&conn).unwrap().is_empty(), is_asked, "{reason:?}");
        }
        assert_eq!(get(&conn, "p").unwrap().unwrap().wish, Wish::Cancel);
    }
}
