//! The user's data on its way to another device: a copy of it that an archive holds, and
//! what becomes of it where there is data already.
//!
//! The copy is a database of its own, with the same tables. So an archive of an earlier
//! version of the app is brought up to date by the same migrations as the data itself, and
//! what is in it is taken over by the same database that keeps it.
//!
//! ## Nothing is lost, and nothing is there twice
//!
//! Every row is known by what it is and not by where it was made: a contact by their
//! signing key, a gateway by its address and account, a publication by the id its gateway
//! gave it, a message by its transaction and record. What is not here comes in; what is
//! here too stays, and learns what it did not know. Where both sides say different things,
//! a contact is up to the user and a draft is kept in both versions. To take the same
//! archive again changes nothing.
//!
//! What is this device's own stays out of it: the names of the keychain's entries, what the
//! gateways last said about themselves, and the settings. So does what only this device can
//! vouch for: a check against the chain is made again, and a file in a draft is one that the
//! user chose on the other device, not on this one.

use std::collections::HashSet;
use std::io::Read;

use rusqlite::config::DbConfig;
use rusqlite::serialize::Data;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::models::{Contact, Provider};
use super::sent::IS_PUBLISHED;
use super::{contacts, migrations, publications, schema, sent, spare, Database, OpenError};
use super::{drafts, USER_FILE};

/// What an archive holds as it is here, each table after those that its rows refer to. The
/// gateways come before all of it, without what is this device's own.
const TABLES: [&str; 11] = [
    "identity_meta",
    "contact",
    "blocked_sender",
    "inbox_mark",
    "sent",
    "sent_part",
    "sent_merkle_leaves",
    "publication",
    "publish_part",
    "publish_file",
    "draft",
];

/// A copy of the user's data, in memory.
pub struct ArchivedData(Connection);

impl std::fmt::Debug for ArchivedData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchivedData")
    }
}

/// A contact that is in the address book here and in an archive, with something else said
/// about them in each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactConflict {
    /// As they are here.
    pub here: Contact,
    /// As they are in the archive.
    pub archived: Contact,
}

/// What is taken over beyond what is new.
#[derive(Debug, Clone, Default)]
pub struct Choices {
    /// The signing keys of the contacts who are to be as they are in the archive. Of the
    /// others who are in both, those here stay as they are.
    pub contacts: Vec<String>,
    /// The publications that go on here right now. What is known of them here is the last
    /// word, so nothing of them is taken.
    pub running: HashSet<String>,
}

/// What came in, or would.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Merged {
    pub contacts: u32,
    /// Contacts who are now as they are in the archive.
    pub contacts_replaced: u32,
    pub blocked_senders: u32,
    /// Messages that were marked later in the archive than here.
    pub marks: u32,
    pub sent: u32,
    /// Records in Sent that got further there than here.
    pub sent_updated: u32,
    /// Publications that are not finished.
    pub publications: u32,
    /// Publications under way here that got further there.
    pub publications_updated: u32,
    /// Publications under way here that were finished there. They are not under way any
    /// more, and what they were composed from is no draft any more.
    pub publications_ended: u32,
    pub drafts: u32,
    /// Drafts that were changed on both sides, so that both versions are here now.
    pub drafts_in_both: u32,
    /// The gateways, as they are here now, each with its id in the archive.
    pub gateways: Vec<ArchivedGateway>,
}

/// A gateway of an archive, and what it is here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedGateway {
    pub archived_id: String,
    /// The one it is here.
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub is_new: bool,
}

impl ArchivedData {
    /// Read a copy of `len` bytes, and make sure that it is one: whole, and with nothing in
    /// it but the tables of the user's data. An earlier version is brought up to date.
    ///
    /// # Errors
    ///
    /// [`OpenError::Newer`] for a later version, and [`OpenError::Damaged`] for anything
    /// else than a copy, or if `bytes` does not have as many.
    pub fn read(bytes: impl Read, len: usize) -> Result<Self, OpenError> {
        let mut conn = Connection::open_in_memory()?;
        conn.deserialize_read_exact(rusqlite::MAIN_DB, bytes, len, false)
            .map_err(|_| OpenError::Damaged("it is no database".into()))?;
        // Whoever has the passphrase can have made it, so nothing in it is relied on.
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        conn.pragma_update(None, "cell_size_check", "ON")?;
        let expected = spare::is_whole(&conn)?;
        if !schema::is_the_same(&conn, &expected)? {
            return Err(OpenError::Damaged(
                "its tables are not those of the app".into(),
            ));
        }
        migrations::run(&mut conn)?;
        publications::doubt(&conn)?;
        Ok(Self(conn))
    }

    /// The database, to look into.
    #[must_use]
    pub fn conn(&self) -> &Connection {
        &self.0
    }

    /// The copy as [`read`](Self::read) takes it.
    ///
    /// # Errors
    ///
    /// Returns the error of SQLite when it is larger than what it gives in one piece.
    pub fn bytes(&mut self) -> rusqlite::Result<Data<'_>> {
        self.0.serialize(rusqlite::MAIN_DB)
    }
}

impl Database {
    /// A copy of the user's data as it is now, for an archive.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the data.
    pub fn archive(&self) -> anyhow::Result<ArchivedData> {
        let mut copy = Connection::open_in_memory()?;
        super::apply_lock_and_fk_pragmas(&copy)?;
        migrations::run(&mut copy)?;
        let path = self.data_dir().join(USER_FILE);
        let path = path
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(path.clone()))?;
        copy.execute("ATTACH ?1 AS here", [path])?;
        // One transaction, so that all of it is of one moment.
        let tx = copy.transaction()?;
        // Never written first and removed after: the bytes of it would stay in the copy.
        tx.execute_batch(
            "INSERT INTO main.provider (id, label, base_url, account, is_active, created_at) \
             SELECT id, label, base_url, account, is_active, created_at FROM here.provider",
        )?;
        for table in TABLES {
            tx.execute_batch(&format!(
                "INSERT INTO main.{table} SELECT * FROM here.{table}"
            ))?;
        }
        tx.commit()?;
        copy.execute_batch("DETACH here")?;
        Ok(ArchivedData(copy))
    }

    /// Take over what is in `data`, all of it or, after an error, nothing.
    ///
    /// # Errors
    ///
    /// Returns the error of the database.
    pub fn merge(&self, data: &mut ArchivedData, choices: &Choices) -> anyhow::Result<Merged> {
        self.with_archive(data, true, |tx| merge(tx, choices))
    }

    /// What [`merge`](Self::merge) would do, and the contacts it would leave as they are,
    /// though they are different in `data`.
    ///
    /// # Errors
    ///
    /// Returns the error of the database.
    pub fn compare(
        &self,
        data: &mut ArchivedData,
        choices: &Choices,
    ) -> anyhow::Result<(Merged, Vec<ContactConflict>)> {
        // By doing it, so that the two never say different things, and leaving it undone.
        self.with_archive(data, false, |tx| {
            let conflicts = contact_conflicts(tx)?;
            Ok((merge(tx, choices)?, conflicts))
        })
    }

    /// Run `work` over the user's data with `data` beside it, as `archive`, on a connection
    /// of its own: an attached database would stay with one of the pool.
    fn with_archive<T>(
        &self,
        data: &mut ArchivedData,
        is_kept: bool,
        work: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        let mut conn = Connection::open(self.data_dir().join(USER_FILE))?;
        super::apply_lock_and_fk_pragmas(&conn)?;
        super::wait_for_the_disk(&conn)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        conn.execute_batch("ATTACH ':memory:' AS archive")?;
        let bytes = data.bytes()?;
        // Not read-only, for the transaction takes the write lock of both. Nothing is
        // written to it.
        conn.deserialize_read_exact("archive", &*bytes, bytes.len(), false)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let outcome = work(&tx)?;
        if is_kept {
            tx.commit()?;
        }
        Ok(outcome)
    }
}

/// Which one here is meant by a gateway, an identity or a draft of the archive, and which
/// publications are running or finished here. These are tables of the connection's own, that
/// go with it.
const WHO_IS_WHO: &str = "
CREATE TEMP TABLE gateway_here (archived TEXT PRIMARY KEY, id TEXT NOT NULL);
CREATE TEMP TABLE identity_here (archived TEXT PRIMARY KEY, id TEXT NOT NULL);
CREATE TEMP TABLE draft_here (archived TEXT PRIMARY KEY, id TEXT NOT NULL);
CREATE TEMP TABLE running (id TEXT PRIMARY KEY);
CREATE TEMP TABLE finished AS SELECT DISTINCT publication_id AS id FROM main.sent_part
  WHERE publication_id NOT IN (SELECT id FROM main.publication);
INSERT INTO identity_here
  SELECT a.id, i.id FROM archive.identity_meta a JOIN main.identity_meta i USING (ed25519_pub);
";
const GATEWAY: &str = "(SELECT id FROM gateway_here WHERE archived = s.provider_id)";
const IDENTITY: &str = "(SELECT id FROM identity_here WHERE archived = s.identity_id)";

/// Whether something else is said of the contact `h` than of `a`. That their addresses were
/// compared is said of them too: the user relies on it.
const SAYS_ELSE: &str = "(h.label, h.x25519_recipient, h.xwing_recipient, COALESCE(h.notes, ''), \
       h.verified_via) \
     IS NOT (a.label, a.x25519_recipient, a.xwing_recipient, COALESCE(a.notes, ''), \
       a.verified_via)";

fn merge(tx: &Transaction<'_>, choices: &Choices) -> rusqlite::Result<Merged> {
    tx.execute_batch(WHO_IS_WHO)?;
    for id in &choices.running {
        tx.execute("INSERT INTO running (id) VALUES (?1)", [id])?;
    }
    let gateways = take_gateways(tx)?;
    let (contacts, contacts_replaced) = take_contacts(tx, &choices.contacts)?;
    let blocked_senders = changed(
        tx,
        "INSERT INTO main.blocked_sender SELECT * FROM archive.blocked_sender WHERE true \
         ON CONFLICT DO NOTHING",
    )?;
    let marks = changed(
        tx,
        "INSERT INTO main.inbox_mark SELECT * FROM archive.inbox_mark WHERE true \
         ON CONFLICT DO UPDATE SET \
           read = CASE WHEN excluded.read_set_at > read_set_at \
             THEN excluded.read ELSE read END, \
           read_set_at = MAX(read_set_at, excluded.read_set_at), \
           dismissed = CASE WHEN excluded.dismissed_set_at > dismissed_set_at \
             THEN excluded.dismissed ELSE dismissed END, \
           dismissed_set_at = MAX(dismissed_set_at, excluded.dismissed_set_at) \
         WHERE excluded.read_set_at > read_set_at \
           OR excluded.dismissed_set_at > dismissed_set_at",
    )?;
    let (sent, sent_updated) = sent::take_archived(tx, GATEWAY, IDENTITY)?;
    // An id can be that of another record here, whose parts and leaves these are not.
    tx.execute_batch(&format!(
        "INSERT INTO main.sent_part SELECT t.* FROM archive.sent_part t \
           JOIN archive.sent s USING (poe_id) JOIN main.sent h USING (poe_id) \
           WHERE {same} AND t.publication_id NOT IN (SELECT id FROM running) \
         ON CONFLICT DO NOTHING; \
         INSERT INTO main.sent_merkle_leaves SELECT t.* FROM archive.sent_merkle_leaves t \
           JOIN archive.sent s USING (poe_id) JOIN main.sent h USING (poe_id) \
           WHERE {same} \
         ON CONFLICT DO NOTHING;",
        same = sent::same_record("h", "s", GATEWAY)
    ))?;
    // What was finished there does not keep out what was begun after it.
    let publications_ended = publications::end_those_in_sent(tx)?;
    let publications_updated = publications::take_progress(tx)?;
    let (drafts, drafts_in_both) = take_drafts(tx)?;
    let publications = take_publications(tx)?;
    Ok(Merged {
        contacts,
        contacts_replaced,
        blocked_senders,
        marks,
        sent,
        sent_updated,
        publications,
        publications_updated,
        publications_ended,
        drafts,
        drafts_in_both,
        gateways,
    })
}

/// How many rows a statement changed.
fn changed(tx: &Transaction<'_>, sql: &str) -> rusqlite::Result<u32> {
    let changed = tx.execute(sql, [])?;
    Ok(u32::try_from(changed).unwrap_or(u32::MAX))
}

fn take_gateways(tx: &Transaction<'_>) -> rusqlite::Result<Vec<ArchivedGateway>> {
    let archived: Vec<Provider> = tx
        .prepare(
            "SELECT id, label, base_url, account, is_active, created_at FROM archive.provider \
             ORDER BY created_at, id",
        )?
        .query_map([], |row| {
            Ok(Provider {
                id: row.get(0)?,
                label: row.get(1)?,
                base_url: row.get(2)?,
                api_key_ref: None,
                account: row.get(3)?,
                capabilities_json: None,
                health_json: None,
                is_active: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let here = super::providers::list(tx)?;
    let is_active_here = here.iter().any(|gateway| gateway.is_active);
    let mut gateways = Vec::with_capacity(archived.len());
    for gateway in &archived {
        let id = id_here(&here, &archived, gateway, &gateways);
        let known = one_here(&here, &archived, gateway, &id);
        let taken = match known {
            Some(known) => {
                // What comes with it is of its account, and says which one that is.
                tx.execute(
                    "UPDATE main.provider SET account = ?2 WHERE id = ?1 AND account IS NULL",
                    params![known.id, gateway.account],
                )?;
                known.clone()
            }
            None => {
                let new = Provider {
                    id,
                    is_active: gateway.is_active && !is_active_here,
                    ..gateway.clone()
                };
                super::providers::insert(tx, &new)?;
                new
            }
        };
        tx.execute(
            "INSERT INTO gateway_here (archived, id) VALUES (?1, ?2)",
            [&gateway.id, &taken.id],
        )?;
        gateways.push(ArchivedGateway {
            archived_id: gateway.id.clone(),
            id: taken.id,
            label: taken.label,
            base_url: taken.base_url,
            is_new: known.is_none(),
        });
    }
    Ok(gateways)
}

/// The id of `gateway` of the archive here: its own, or if the one with that is another by
/// now, one that follows from what it is, so that it comes in once. It is another at another
/// address, or with the account of another one that is `archived` too, or it is one of the
/// archive that was `taken` before this one.
fn id_here(
    here: &[Provider],
    archived: &[Provider],
    gateway: &Provider,
    taken: &[ArchivedGateway],
) -> String {
    let is_that_of_another = |known: &Provider| {
        known.account.is_some()
            && gateway.account.is_some()
            && known.account != gateway.account
            && archived
                .iter()
                .any(|one| one.base_url == known.base_url && one.account == known.account)
    };
    let is_free = |id: &str| {
        let known = here.iter().find(|known| known.id == id);
        taken.iter().all(|one| one.id != id)
            && !known.is_some_and(|known| {
                known.base_url != gateway.base_url || is_that_of_another(known)
            })
    };
    let mut id = gateway.id.clone();
    while !is_free(&id) {
        id = id_from(&[&id, &gateway.base_url]);
    }
    id
}

/// The one of `here` that `gateway` of the archive is, where it would have the id `id`.
///
/// That is the one with this id, for it was taken over earlier, or the one that leads to the
/// same account. When the one with this id has another key by now, the user has changed it,
/// as they can without an archive, and it is still the one unless another has the account.
/// Where one side does not say which account it is, it is the only one at that address; of
/// several, nothing says which is which.
fn one_here<'a>(
    here: &'a [Provider],
    archived: &[Provider],
    gateway: &Provider,
    id: &str,
) -> Option<&'a Provider> {
    let is_there = |known: &&Provider| known.base_url == gateway.base_url;
    let may_be_it = |known: &&Provider| {
        known.account.is_none() || gateway.account.is_none() || known.account == gateway.account
    };
    let by_id = here.iter().find(|known| known.id == id);
    let by_account = || {
        let is_same =
            |known: &&Provider| known.account.is_some() && known.account == gateway.account;
        here.iter().filter(is_there).find(is_same)
    };
    let only_one = || {
        let mut at_it = here.iter().filter(is_there);
        let only = at_it.next().filter(|_| at_it.next().is_none())?;
        let is_only = archived.iter().filter(is_there).count() == 1;
        is_only.then_some(only).filter(may_be_it)
    };
    by_id
        .filter(may_be_it)
        .or_else(by_account)
        .or(by_id)
        .or_else(only_one)
}

/// Take the contacts who are not here, and those of `replacing` who are.
fn take_contacts(tx: &Transaction<'_>, replacing: &[String]) -> rusqlite::Result<(u32, u32)> {
    let mut replaced = 0;
    for key in replacing {
        replaced += tx.execute(
            &format!(
                "UPDATE main.contact AS h SET label = a.label, notes = a.notes, \
                   x25519_recipient = a.x25519_recipient, xwing_recipient = a.xwing_recipient, \
                   verified_via = a.verified_via, verified_at = a.verified_at \
                 FROM archive.contact a \
                 WHERE a.ed25519_pub = h.ed25519_pub AND h.ed25519_pub = ?1 AND {SAYS_ELSE}"
            ),
            [key],
        )?;
    }
    let added = changed(
        tx,
        "INSERT INTO main.contact SELECT * FROM archive.contact WHERE true \
         ON CONFLICT DO NOTHING",
    )?;
    Ok((added, u32::try_from(replaced).unwrap_or(u32::MAX)))
}

/// The contacts who are different here and in the archive, by their name here.
fn contact_conflicts(tx: &Transaction<'_>) -> rusqlite::Result<Vec<ContactConflict>> {
    let keys: Vec<String> = tx
        .prepare(&format!(
            "SELECT h.ed25519_pub FROM main.contact h JOIN archive.contact a USING (ed25519_pub) \
             WHERE {SAYS_ELSE} ORDER BY h.label, h.ed25519_pub"
        ))?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    keys.iter()
        .map(|key| {
            Ok(ContactConflict {
                here: contacts::get_in(tx, "main", key)?,
                archived: contacts::get_in(tx, "archive", key)?,
            })
        })
        .collect()
}

/// Take the publications that are not finished, unless they were finished or given up here
/// since they came. What is being published here already is left out of them, and one of
/// which nothing else is to be done, or was not done here since it was begun, stays out.
///
/// They wait for the user, as after the copy of the data was put in its place: what became
/// of them on the other device, nobody here can tell. A part of one that was published here
/// since it was begun is done. Where their files are here, only the user knows.
fn take_publications(tx: &Transaction<'_>) -> rusqlite::Result<u32> {
    // A part that was sent from there is taken in any case. It is only asked about, and
    // nobody else would ever hear that it was published and paid for.
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE part_new AS \
         SELECT p.publication_id, p.position FROM archive.publish_part p \
         WHERE p.publication_id NOT IN (SELECT id FROM main.publication) \
           AND p.publication_id NOT IN (SELECT id FROM finished) \
           AND (p.poe_id IS NOT NULL OR p.may_be_published = 1 OR NOT EXISTS ( \
             SELECT 1 FROM main.publish_part same \
               JOIN main.publication h ON h.id = same.publication_id \
               WHERE same.what = p.what AND same.poe_id IS NULL AND h.wish <> 'give-up')); \
         CREATE TEMP TABLE publication_new AS SELECT a.id FROM archive.publication a \
         WHERE EXISTS ( \
             SELECT 1 FROM part_new n JOIN archive.publish_part p USING (publication_id, position) \
             WHERE p.publication_id = a.id AND p.poe_id IS NULL \
               AND (p.may_be_published = 1 OR NOT EXISTS ( \
                 SELECT 1 FROM main.sent_part done JOIN main.sent s USING (poe_id) \
                 WHERE done.what = p.what AND {IS_PUBLISHED} \
                   AND s.created_at > a.created_at)))"
    ))?;
    tx.execute_batch(&format!(
        "INSERT INTO main.publication \
           (id, draft_id, author, provider_id, provider_fingerprint, network, \
            budget_usd_micros, wish, stopped_by, created_at) \
         SELECT s.id, \
            (SELECT id FROM draft_here WHERE archived = s.draft_id \
               AND id NOT IN (SELECT draft_id FROM main.publication \
                              WHERE draft_id IS NOT NULL)), \
            s.author, {GATEWAY}, \
            s.provider_fingerprint, s.network, s.budget_usd_micros, s.wish, s.stopped_by, \
            s.created_at \
           FROM archive.publication s WHERE s.id IN (SELECT id FROM publication_new); \
         DELETE FROM part_new WHERE publication_id NOT IN (SELECT id FROM publication_new); \
         INSERT INTO main.publish_part SELECT * FROM archive.publish_part \
           WHERE (publication_id, position) IN part_new; \
         INSERT INTO main.publish_file SELECT * FROM archive.publish_file \
           WHERE (publication_id, position) IN part_new;"
    ))?;
    let plans: Vec<(String, u32, String)> = tx
        .prepare(
            "SELECT publication_id, position, plan_json FROM main.publish_part \
             WHERE (publication_id, position) IN part_new",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, position, plan) in plans {
        publications::set_plan(tx, &id, position, &publications::without_places(&plan)?)?;
    }
    // One whose record may have been sent from there is as before: the answer to that is what
    // counts.
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE part_done AS \
         SELECT p.publication_id, p.position, p.what, done.poe_id, MIN(s.created_at) \
           FROM main.publish_part p JOIN main.publication u ON u.id = p.publication_id \
             JOIN main.sent_part done USING (what) JOIN main.sent s ON s.poe_id = done.poe_id \
           WHERE u.id IN (SELECT id FROM publication_new) \
             AND p.poe_id IS NULL AND p.may_be_published = 0 \
             AND {IS_PUBLISHED} AND s.created_at > u.created_at \
           GROUP BY p.publication_id, p.position; \
         UPDATE main.publish_part AS p SET poe_id = d.poe_id FROM part_done d \
           WHERE p.publication_id = d.publication_id AND p.position = d.position; \
         INSERT INTO main.sent_part (publication_id, part, what, poe_id) \
           SELECT publication_id, position, what, poe_id FROM part_done WHERE true \
         ON CONFLICT DO NOTHING;"
    ))?;
    tx.query_row(
        "SELECT COUNT(*) FROM main.publication \
         WHERE id IN (SELECT id FROM publication_new) AND wish <> 'give-up'",
        [],
        |row| row.get(0),
    )
}

/// Take the drafts, but not those that were published here meanwhile. One that is here with
/// something else in it comes in beside it, under an id that follows from what is in it, so
/// that it comes in once.
///
fn take_drafts(tx: &Transaction<'_>) -> rusqlite::Result<(u32, u32)> {
    let archived: Vec<(String, drafts::Written, i64)> = tx
        .prepare(
            "SELECT id, kind, payload_json, merkle_text, updated_at FROM archive.draft d \
             WHERE NOT EXISTS (SELECT 1 FROM archive.publication a \
               WHERE a.draft_id = d.id AND a.id IN (SELECT id FROM finished)) \
             ORDER BY id",
        )?
        .query_map([], |row| {
            let written = drafts::Written {
                kind: row.get(1)?,
                payload: row.get(2)?,
                merkle_text: row.get(3)?,
            };
            Ok((row.get(0)?, written, row.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let (mut added, mut in_both) = (0, 0);
    for (archived_id, there, updated_at) in archived {
        let without_places = drafts::without_places(&there.payload)?;
        let mut id = archived_id.clone();
        let is_here = loop {
            match drafts::text_of(tx, &id)? {
                None => break false,
                Some(here) if drafts::is_the_same(&here, &there)? => break true,
                Some(_) => id = id_from(&[&id, &there.kind, &without_places, &there.merkle_text]),
            }
        };
        tx.execute(
            "INSERT INTO draft_here (archived, id) VALUES (?1, ?2)",
            [&archived_id, &id],
        )?;
        if is_here {
            continue;
        }
        tx.execute(
            "INSERT INTO main.draft (id, kind, payload_json, merkle_text, merkle_lines, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                there.kind,
                without_places,
                there.merkle_text,
                drafts::lines_in(&there.merkle_text),
                updated_at
            ],
        )?;
        if id == archived_id {
            added += 1;
        } else {
            in_both += 1;
        }
    }
    Ok((added, in_both))
}

/// An id that follows from `parts`, so that whoever makes it again makes the same.
fn id_from(parts: &[&str]) -> String {
    let digest = cardanowall::hash::sha256(parts.join("\n").as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
