//! Working on a publication, from the files to the rows in Sent.
//!
//! Every step is written down as soon as it is done, and a job begins by reading what is
//! written. It therefore goes on from wherever an earlier one ended: a stored file is
//! not stored again, a sealed one not sealed again, and a record that was sent goes out
//! again only as the same bytes, which the gateway recognises.
//!
//! A job that ends early leaves its publication in one of three ways ([`settle`]).
//! Without anything lost, it is gone. With a record out that the gateway has not
//! answered for, the app keeps asking by itself ([`Job::ask`]). Otherwise it waits, with
//! the reason, for the user to continue it or to give it up.
//!
//! What was published is not what a job returns, for it can be the work of several jobs:
//! it is in Sent ([`sent::of_publication`](crate::db::sent::of_publication)).

use std::cell::RefCell;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use cardanowall::client::{Label309Client, ResumableSource};
use cardanowall::merkle::encode_leaves_list;
use rusqlite::Connection;

use super::errors::{
    account_changed, cancelled, disk_failed, file_changed, file_unavailable, id_of_another_record,
    passphrase_required, price_changed, publish_unconfirmed, quote_rejected, sealed_copy_lost,
};
use super::gate::GatedClient;
use super::plan::Content;
use super::price::{self, Price, Storing};
use super::progress::{Progress, Reporter, Stage};
use super::quotes::SeenQuotes;
use super::record::{self, Batch, Leaves};
use super::running::RunningPublish;
use super::seal::{self, SealWith};
use super::send::{self, Accepted, NotAccepted};
use super::upload::{self, NotStored, Sent, Upload};
use super::work::{check_passphrase, Costs, Work};
use super::{PublishQuarantine, SigningProvider};
use crate::db::identities;
use crate::db::models::SentRow;
use crate::db::publications::{self, Publication, Sealed, Wish};
use crate::db::Database;
use crate::files::{self, NotRead};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::secret::SecretInput;

/// What a job works with. The publication is the one `running` has the id of.
pub struct Job<'a> {
    pub db: &'a Database,
    pub quarantine: &'a PublishQuarantine,
    pub signer: &'a dyn SigningProvider,
    pub client: &'a GatedClient,
    pub running: &'a RunningPublish,
    pub quotes: &'a SeenQuotes,
    /// Whether `client` has the account the publication is on. If it has another one, that
    /// the gateway does not have a record says nothing.
    pub is_on_its_account: bool,
    /// Fails when the gateway publishes to another chain than the user confirmed. Asked
    /// before every new price, for hours can pass between two of them.
    pub check_network: &'a dyn Fn() -> Result<(), IpcError>,
    /// Told how far the publication is.
    pub reporter: Reporter,
    /// Told the id of every record as soon as it is in Sent.
    pub published: &'a dyn Fn(&str),
    /// The clock, in Unix seconds.
    pub now: fn() -> i64,
}

impl Job<'_> {
    /// Publish everything of the publication that is not published yet.
    ///
    /// `is_new` is whether the user has confirmed it just now. What they composed is then
    /// still in front of them, so nothing of it is kept here unless something would be
    /// lost.
    ///
    /// # Errors
    ///
    /// Returns why it went no further.
    pub fn run(&self, passphrase: Option<&SecretInput>, is_new: bool) -> Result<(), IpcError> {
        self.publish_open_parts(passphrase)
            .map_err(|error| self.settle(error, is_new))
    }

    /// Find out what became of the records that were sent and not answered, by sending
    /// them again.
    ///
    /// One the gateway does not have is published by that, if the user still wants it and
    /// it costs no more than they agreed to.
    ///
    /// # Errors
    ///
    /// Returns why there is still no answer, or why a record was not published.
    pub fn ask(&self) -> Result<(), IpcError> {
        let ask = || {
            let publication = self.publication()?;
            for work in &mut self.load()? {
                if work.is_open() && work.part.may_be_published {
                    let record = work.record()?.ok_or_else(IpcError::internal)?;
                    match self.send(&publication, work, &record, true) {
                        // That it is not published is an answer, too.
                        Err(error) if error.code == IpcErrorCode::Cancelled => {}
                        sent => sent?,
                    }
                }
            }
            // The user can give it up all the while.
            self.read(|conn| publications::get(conn, self.id()))
        };
        match ask() {
            Err(error) => Err(self.settle(error, false)),
            // There is an answer for all of them, and nobody wants the rest.
            Ok(Some(left)) if left.wish != Wish::Publish => {
                self.settle(cancelled(), false);
                Ok(())
            }
            Ok(_) => Ok(()),
        }
    }

    fn publish_open_parts(&self, passphrase: Option<&SecretInput>) -> Result<(), IpcError> {
        let publication = self.publication()?;
        let mut works = self.load()?;
        works.retain(Work::is_open);
        check_passphrase(&works, passphrase)?;
        for work in &works {
            self.check_signer(work)?;
            self.check_files(work)?;
        }
        while let Some((work, rest)) = works.split_first_mut() {
            if let Err(error) = self.publish_part(&publication, work, passphrase, rest.is_empty()) {
                if error.code == IpcErrorCode::PriceChanged {
                    // The user is asked about all of them at once. The price of a record
                    // that was sent is what it was sent under.
                    for work in rest.iter_mut().filter(|work| !work.part.may_be_published) {
                        let files = work.storing();
                        let _ = self.renew_price(work.part.position, &mut work.price, &files);
                    }
                }
                return Err(error);
            }
            works.remove(0);
        }
        Ok(())
    }

    fn publish_part(
        &self,
        publication: &Publication,
        work: &mut Work,
        passphrase: Option<&SecretInput>,
        is_last: bool,
    ) -> Result<(), IpcError> {
        let record = match work.record()? {
            Some(record) => record,
            None => {
                self.store_files(work, passphrase)?;
                self.write_record(work)?
            }
        };
        self.send(publication, work, &record, is_last)
    }

    // --- reading -----------------------------------------------------------

    /// See that a record that is not written yet can be signed, before anything is paid for.
    fn check_signer(&self, work: &Work) -> Result<(), IpcError> {
        match &work.plan.signed_by {
            Some(key) if work.part.record_cbor.is_none() => {
                self.signer.can_sign(&record::public_key_bytes(key)?)
            }
            _ => Ok(()),
        }
    }

    /// See that the files that are still needed are what the user confirmed, before
    /// anything is paid for. Whoever reads them next sees to it again.
    fn check_files(&self, work: &Work) -> Result<(), IpcError> {
        for (index, planned) in work.files_to_read() {
            let report = self.report(work, Stage::Reading, index);
            let read = files::hash(&planned.path, |done| {
                report(done, planned.size, false);
                !self.is_cancelled()
            });
            let content = read.map_err(|error| match error {
                NotRead::Unreadable => file_unavailable(),
                NotRead::Changed => file_changed(),
                NotRead::Cancelled => cancelled(),
            })?;
            if !planned.is(&content) {
                return Err(file_changed());
            }
        }
        Ok(())
    }

    // --- storing -----------------------------------------------------------

    fn store_files(
        &self,
        work: &mut Work,
        passphrase: Option<&SecretInput>,
    ) -> Result<(), IpcError> {
        let with = match &work.plan.content {
            Content::Public | Content::HashOnly => None,
            Content::Sealed {
                recipient_keys,
                kem,
                ..
            } => Some(SealWith::Recipients {
                keys: recipient_keys
                    .iter()
                    .map(|key| cardanowall::hex::decode(key).map_err(|_| IpcError::internal()))
                    .collect::<Result<_, _>>()?,
                kem: (*kem).into(),
            }),
            Content::Passphrase => passphrase.map(SealWith::Passphrase),
        };
        for index in work.first_stored()..work.files.len() {
            if work.files[index].uri.is_some() {
                continue;
            }
            self.go_on()?;
            self.check_price(work)?;
            let Some(planned) = work.plan.files.get(index).cloned() else {
                let list = self.leaves_list(work)?;
                let sha256 = record::hex_sha256(&list);
                self.store(work, index, ResumableSource::Bytes(list), &sha256)?;
                continue;
            };
            if work.plan.is_sealed() {
                self.store_sealed(work, index, with.as_ref())?;
            } else {
                let source = ResumableSource::Path(planned.path);
                self.store(work, index, source, &planned.sha256)?;
            }
        }
        Ok(())
    }

    /// Seal a file, unless it is sealed already, and store the ciphertext.
    fn store_sealed(
        &self,
        work: &mut Work,
        index: usize,
        with: Option<&SealWith<'_>>,
    ) -> Result<(), IpcError> {
        let position = work.part.position;
        let copy = self
            .quarantine
            .path_for(self.id(), position, work.files[index].index);
        let mut sealed_again = false;
        loop {
            let sha256 = match &work.files[index].stored_sha256 {
                Some(sha256) => sha256.clone(),
                None => {
                    let sealed = self.seal(work, index, with, &copy);
                    if sealed.is_err() {
                        let _ = std::fs::remove_file(&copy);
                    }
                    sealed?
                }
            };
            let source = ResumableSource::Path(copy.clone());
            match self.store(work, index, source, &sha256) {
                // It cannot be read now. It may be the only copy of what is stored and paid
                // for, so it is not given up for that.
                Err(error)
                    if error.code == IpcErrorCode::FileUnavailable
                        && copy.try_exists().unwrap_or(true) =>
                {
                    return Err(disk_failed());
                }
                // The copy on the disk is gone, or is not what was written there. The file
                // itself is still what the user chose.
                Err(error)
                    if !sealed_again
                        && matches!(
                            error.code,
                            IpcErrorCode::FileChanged | IpcErrorCode::FileUnavailable
                        ) =>
                {
                    sealed_again = true;
                    let file = &mut work.files[index];
                    self.step(|conn| {
                        publications::set_copy_lost(conn, self.id(), position, file.index)
                    })?;
                    file.enc_json = None;
                    file.key_commitment = None;
                    file.stored_sha256 = None;
                    file.upload_session_id = None;
                    if file.may_be_stored {
                        return Err(sealed_copy_lost());
                    }
                }
                Err(error) => return Err(error),
                Ok(()) => {
                    let _ = std::fs::remove_file(&copy);
                    return Ok(());
                }
            }
        }
    }

    /// Seal a file into `copy` and return the SHA-256 of the ciphertext.
    fn seal(
        &self,
        work: &mut Work,
        index: usize,
        with: Option<&SealWith<'_>>,
        copy: &std::path::Path,
    ) -> Result<String, IpcError> {
        let position = work.part.position;
        let planned = &work.plan.files[index];
        let report = self.report(work, Stage::Sealing, index);
        let sealed = seal::seal_file(
            &planned.path,
            copy,
            with.ok_or_else(passphrase_required)?,
            &planned.hashes()?,
            &|read| {
                report(read, planned.size, false);
                !self.is_cancelled()
            },
        )?;
        // What is written down as sealed has to be there after a power cut, too.
        if !copy.parent().is_some_and(crate::durable_file::sync_dir) {
            return Err(disk_failed());
        }
        let enc_json = seal::envelope_to_json(&sealed.enc)?;
        let file = &mut work.files[index];
        self.step(|conn| {
            let sealed = Sealed {
                enc_json: &enc_json,
                key_commitment: sealed.key_commitment.as_deref(),
                stored_sha256: &sealed.sha256,
            };
            publications::set_sealed(conn, self.id(), position, file.index, sealed)
        })?;
        file.enc_json = Some(enc_json);
        file.key_commitment = sealed.key_commitment;
        file.stored_sha256 = Some(sealed.sha256.clone());
        file.upload_session_id = None;
        Ok(sealed.sha256)
    }

    /// Store the bytes of a file of a part, in whatever form it is stored.
    fn store(
        &self,
        work: &mut Work,
        index: usize,
        source: ResumableSource,
        sha256: &str,
    ) -> Result<(), IpcError> {
        let position = work.part.position;
        let report = self.report(work, Stage::Storing, index);
        let storing = work.storing();
        // An upload can take hours, and the gateway charges for it at its end.
        let price = RefCell::new(&mut work.price);
        let asked_at = Arc::new(AtomicI64::new(price.borrow().asked_at()));
        let file = &mut work.files[index];
        let set_may_be_stored = |may_be| {
            self.step(|conn| {
                publications::set_may_be_stored(conn, self.id(), position, file.index, may_be)
            })
        };
        let sent_before = file.may_be_stored;
        set_may_be_stored(true)?;
        let total_bytes = match &source {
            ResumableSource::Bytes(bytes) => bytes.len() as u64,
            ResumableSource::Path(path) => std::fs::metadata(path).map_or(0, |meta| meta.len()),
        };
        let stored = upload::store(
            self.client,
            Upload {
                source,
                sha256,
                session_id: file.upload_session_id.take(),
                may_be_stored: sent_before,
                // An id that is not written is only missed by a later job, which then
                // begins the upload again.
                on_session: Arc::new({
                    let (db, id, index) = (self.db.clone(), self.id().to_string(), file.index);
                    move |session_id: &str| {
                        if let Ok(conn) = db.get() {
                            let _ = write(&conn, |conn| {
                                publications::set_upload_session(
                                    conn, &id, position, index, session_id,
                                )
                            });
                        }
                    }
                }),
                tell: Arc::new(move |sent: Sent| report(sent.bytes, total_bytes, sent.waiting)),
                check_price: &|| {
                    let price = &mut **price.borrow_mut();
                    self.check_price_of(position, price, &storing)?;
                    asked_at.store(price.asked_at(), Ordering::SeqCst);
                    Ok(())
                },
                is_price_old: Arc::new({
                    let (asked_at, now) = (Arc::clone(&asked_at), self.now);
                    move || !price::is_fresh(asked_at.load(Ordering::SeqCst), now())
                }),
                cancel: self.running.cancel_token(),
            },
        );
        let stored = match stored {
            Ok(stored) => stored,
            Err(NotStored {
                reason,
                may_be_stored,
            }) => {
                file.may_be_stored = may_be_stored;
                if !may_be_stored {
                    // What is not taken back only makes the user decide.
                    let _ = set_may_be_stored(false);
                }
                return Err(reason);
            }
        };
        let charged = stored.charged_usd_micros;
        self.step(|conn| {
            publications::set_stored(conn, self.id(), position, file.index, &stored.uri, charged)
        })?;
        file.uri = Some(stored.uri);
        file.charged_usd_micros = charged;
        file.may_be_stored = false;
        Ok(())
    }

    /// The Merkle batch of a part, if it has one, and the leaves of it.
    fn batch(&self, work: &Work) -> Result<Option<(Batch, Leaves)>, IpcError> {
        let leaves =
            self.read(|conn| publications::merkle_leaves(conn, self.id(), work.part.position))?;
        leaves.as_deref().map(Batch::of).transpose()
    }

    /// The list of the leaves of a batch, as anyone can read it once it is stored.
    fn leaves_list(&self, work: &Work) -> Result<Vec<u8>, IpcError> {
        let (batch, leaves) = self.batch(work)?.ok_or_else(IpcError::internal)?;
        encode_leaves_list(&leaves, &batch.root, None).map_err(|_| IpcError::internal())
    }

    // --- publishing --------------------------------------------------------

    fn write_record(&self, work: &mut Work) -> Result<Vec<u8>, IpcError> {
        self.go_on()?;
        let record = record::build(
            &work.plan,
            &work.files,
            self.batch(work)?.map(|(batch, _)| batch),
            self.signer,
        )?;
        let sha256 = record::hex_sha256(&record);
        self.step(|conn| {
            publications::set_record(conn, self.id(), work.part.position, &record, &sha256)
        })?;
        Ok(record)
    }

    /// Send the record of a part until the gateway has it, and write the row in Sent.
    fn send(
        &self,
        publication: &Publication,
        work: &mut Work,
        record: &[u8],
        is_last: bool,
    ) -> Result<(), IpcError> {
        // The answer can come when the publication was given up meanwhile.
        let leaves = self.leaves(work)?;
        let mut quote_was_refused = false;
        loop {
            let sent_before = work.part.may_be_published;
            if !sent_before {
                self.go_on()?;
                if work.price.is_outgrown(record.len() as u64) {
                    let files = work.storing();
                    self.renew_price(work.part.position, &mut work.price, &files)?;
                }
                self.check_price(work)?;
            }
            if !self.may_send(is_last)? {
                if sent_before {
                    self.look_for(publication, work, record, leaves.as_deref())?;
                    if !work.is_open() {
                        return Ok(());
                    }
                }
                return Err(cancelled());
            }
            if !sent_before {
                self.set_may_be_published(work, true)?;
            }
            self.report(work, Stage::Sending, 0)(0, 0, false);
            let quote_id = &work.price.quote.id;
            let quote_is_over = self.quotes.is_over(&work.price.quote);
            let (refused, is_over) = match send::send(self.client, record, quote_id, sent_before) {
                Ok(accepted) => {
                    let row = self.row(publication, work, record, accepted, sent_before)?;
                    return self.keep(work, &row, leaves.as_deref());
                }
                Err(NotAccepted::Unknown(reason)) => return Err(reason),
                Err(NotAccepted::Refused(reason)) => (Some(reason), quote_is_over),
                Err(NotAccepted::Quote { is_over }) => (
                    quote_was_refused.then(quote_rejected),
                    is_over || quote_is_over,
                ),
            };
            // An earlier request may still be on its way, and has it published when it gets
            // there.
            if sent_before && !is_over {
                return Err(refused.unwrap_or_else(publish_unconfirmed));
            }
            self.set_may_be_published(work, false)?;
            self.running.was_not_sent();
            if let Some(reason) = refused {
                return Err(reason);
            }
            quote_was_refused = true;
            self.go_on()?;
            let files = work.storing();
            self.renew_price(work.part.position, &mut work.price, &files)?;
        }
    }

    /// Whether the user still wants the record that is about to be sent. If they do, and it
    /// `is_last`, a cancel comes too late from here on.
    fn may_send(&self, is_last: bool) -> Result<bool, IpcError> {
        // Whoever writes what they want has a connection and waits for the same lock.
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        self.running.may_send(is_last, || {
            let publication =
                publications::get(&conn, self.id()).map_err(|_| IpcError::internal())?;
            Ok(publication.is_some_and(|publication| publication.wish == Wish::Publish))
        })
    }

    /// Find out whether the gateway has a record that was sent and that the user does not
    /// want any more, or nobody knows whether they do. It is sent without a quote, which
    /// publishes nothing. If the gateway does not have it, the part is as if it had not been
    /// sent.
    fn look_for(
        &self,
        publication: &Publication,
        work: &mut Work,
        record: &[u8],
        leaves: Option<&[String]>,
    ) -> Result<(), IpcError> {
        let quote_is_over = self.quotes.is_over(&work.price.quote);
        if let Some(accepted) = send::find(self.client, record)? {
            let row = self.row(publication, work, record, accepted, true)?;
            return self.keep(work, &row, leaves);
        }
        if !quote_is_over {
            return Err(publish_unconfirmed());
        }
        if !self.is_on_its_account {
            return Err(account_changed());
        }
        self.set_may_be_published(work, false)
    }

    /// The leaves of the Merkle batch of a part, as Sent keeps them.
    fn leaves(&self, work: &Work) -> Result<Option<Vec<String>>, IpcError> {
        Ok(self.batch(work)?.map(|(_, leaves)| {
            leaves
                .iter()
                .map(|leaf| cardanowall::hex::encode(leaf))
                .collect()
        }))
    }

    fn set_may_be_published(&self, work: &mut Work, may_be: bool) -> Result<(), IpcError> {
        let position = work.part.position;
        self.step(|conn| publications::set_may_be_published(conn, self.id(), position, may_be))?;
        work.part.may_be_published = may_be;
        Ok(())
    }

    /// The row in Sent of a record the gateway has.
    fn row(
        &self,
        publication: &Publication,
        work: &Work,
        record: &[u8],
        accepted: Accepted,
        sent_before: bool,
    ) -> Result<SentRow, IpcError> {
        // A record that failed was paid back, and one the gateway had before this
        // publication sent it was paid for then. What was stored for it is paid for.
        let is_paid = accepted.status != "failed" && (!accepted.known || sent_before);
        let cost = if work.may_have_paid_more() {
            None
        } else if is_paid {
            work.price.total(&work.storing()).ok()
        } else {
            Some(work.paid_usd_micros())
        };
        let author = self.read(|conn| identities::by_key(conn, &publication.author))?;
        let now = (self.now)();
        Ok(SentRow {
            poe_id: accepted.poe_id,
            network: publication.network,
            tx_hash: accepted.tx_hash,
            provider_id: Some(publication.provider_id.clone()),
            identity_id: author.map(|author| author.id),
            status: accepted.status.to_string(),
            scheme: work.plan.scheme(),
            signed: work.plan.signed_by.is_some(),
            item_count: i64::try_from(work.plan.files.len()).unwrap_or(i64::MAX),
            recipients_json: work.plan.recipients_json(),
            cost_usd_micros: cost.and_then(|cost| i64::try_from(cost).ok()),
            balance_after: accepted.balance_after,
            created_at: now,
            confirmed_at: (accepted.status == "confirmed").then_some(now),
            failure_code: None,
            record_cbor: Some(record.to_vec()),
            record_sha256: record::hex_sha256(record),
            supersedes_tx: work.plan.supersedes_tx.clone(),
            chain_verified: None,
            chain_verified_at: None,
            chain_mismatch: None,
        })
    }

    /// Put a record into Sent, with the leaves of its batch, and end its part.
    fn keep(
        &self,
        work: &mut Work,
        row: &SentRow,
        leaves: Option<&[String]>,
    ) -> Result<(), IpcError> {
        // When the disk does not take it, the gateway is asked again and says the same.
        let is_kept = self.write(|conn| {
            let tx = conn.unchecked_transaction()?;
            if !crate::db::sent::insert(&tx, row)? {
                return Ok(false);
            }
            if let Some(leaves) = leaves {
                crate::db::sent::set_merkle_leaves(&tx, &row.poe_id, leaves)?;
            }
            publications::end_part(&tx, self.id(), work.part.position, &row.poe_id)?;
            tx.commit()?;
            Ok(true)
        })?;
        if !is_kept {
            return Err(id_of_another_record());
        }
        work.part.poe_id = Some(row.poe_id.clone());
        (self.published)(&row.poe_id);
        Ok(())
    }

    // --- the price ---------------------------------------------------------

    /// See that the publication costs no more than the user agreed to, before something of
    /// this part is paid for.
    fn check_price(&self, work: &mut Work) -> Result<(), IpcError> {
        let files = work.storing();
        self.check_price_of(work.part.position, &mut work.price, &files)
    }

    /// The same, for the part at `position`. `files` is how far each of its files is.
    fn check_price_of(
        &self,
        position: u32,
        price: &mut Price,
        files: &[Storing],
    ) -> Result<(), IpcError> {
        let publication = self.publication()?;
        if !price.is_fresh(&publication.provider_fingerprint, (self.now)()) {
            self.renew_price(position, price, files)?;
        }
        // What is written down of the parts is what they cost and are going to cost.
        let costs = Costs::of(&self.load()?)?;
        if costs.in_all() > publication.budget_usd_micros {
            Err(price_changed())
        } else {
            Ok(())
        }
    }

    /// Ask what is still to be paid of the part at `position`.
    fn renew_price(
        &self,
        position: u32,
        price: &mut Price,
        files: &[Storing],
    ) -> Result<(), IpcError> {
        (self.check_network)()?;
        let account = self.publication()?.provider_fingerprint;
        price.renew(self.client, files, &account, (self.now)())?;
        let json = price.to_json()?;
        self.step(|conn| publications::set_price(conn, self.id(), position, &json))
    }

    // --- the end -----------------------------------------------------------

    /// Leave the publication as it is to be found after `error`, and pass that on.
    fn settle(&self, error: IpcError, is_new: bool) -> IpcError {
        if let Ok(conn) = self.db.get() {
            let left_over = settle(&conn, self.quarantine, self.id(), &error, is_new);
            give_back(self.client, &left_over);
        }
        error
    }

    // --- what the steps share ----------------------------------------------

    fn id(&self) -> &str {
        self.running.id()
    }

    fn is_cancelled(&self) -> bool {
        self.running.cancel_token().is_cancelled()
    }

    /// Whether to go on: not when the user does not want what is left any more.
    fn go_on(&self) -> Result<(), IpcError> {
        if self.is_cancelled() || self.publication()?.wish != Wish::Publish {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    fn publication(&self) -> Result<Publication, IpcError> {
        self.read(|conn| publications::get(conn, self.id()))?
            .ok_or_else(cancelled)
    }

    fn load(&self) -> Result<Vec<Work>, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        Work::load(&conn, self.id())
    }

    fn read<T>(&self, op: impl Fn(&Connection) -> rusqlite::Result<T>) -> Result<T, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        op(&conn).map_err(|_| IpcError::internal())
    }

    fn write<T>(&self, op: impl Fn(&Connection) -> rusqlite::Result<T>) -> Result<T, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        write(&conn, op)
    }

    /// Write down a step. When the publication is not there any more, the user has given
    /// it up, and the job ends.
    fn step(&self, op: impl Fn(&Connection) -> rusqlite::Result<bool>) -> Result<(), IpcError> {
        if self.write(op)? {
            Ok(())
        } else {
            Err(cancelled())
        }
    }

    /// What reports how much is done of a file, out of how much, and whether it waits.
    fn report(
        &self,
        work: &Work,
        stage: Stage,
        file: usize,
    ) -> impl Fn(u64, u64, bool) + Send + Sync + 'static {
        let reporter = self.reporter.clone();
        // There are never more of either than fit.
        let at = Progress {
            stage,
            part: work.number,
            parts: work.parts,
            file: u32::try_from(file).unwrap_or(u32::MAX),
            files: u32::try_from(work.files.len()).unwrap_or(u32::MAX),
            done_bytes: 0,
            total_bytes: 0,
            waiting: false,
        };
        move |done_bytes, total_bytes, waiting| {
            reporter.report(Progress {
                done_bytes,
                total_bytes,
                waiting,
                ..at
            });
        }
    }
}

/// Every write of a job.
fn write<T>(
    conn: &Connection,
    op: impl Fn(&Connection) -> rusqlite::Result<T>,
) -> Result<T, IpcError> {
    #[cfg(test)]
    super::tests::fault::before_a_write()?;
    let written = crate::db::with_busy_retry(|| op(conn)).map_err(|_| disk_failed())?;
    #[cfg(test)]
    super::tests::fault::after_a_write();
    Ok(written)
}

/// Leave a publication as it is to be found after `error`. `is_new` is as in
/// [`Job::run`]. Returns the uploads that nobody goes on with.
pub(super) fn settle(
    conn: &Connection,
    quarantine: &PublishQuarantine,
    id: &str,
    error: &IpcError,
    is_new: bool,
) -> Vec<String> {
    let is_cancelled = error.code == IpcErrorCode::Cancelled;
    let is_unconfirmed = error.code == IpcErrorCode::PublishUnconfirmed;
    // Neither is something to put in order: what the user wants with the publication is
    // written down, and the app goes on asking.
    let reason = (!is_cancelled && !is_unconfirmed).then(|| error.code.as_str());
    // Without this it waits all the same, and only the reason is missing.
    let _ = write(conn, |conn| publications::stop(conn, id, reason));
    if is_unconfirmed {
        return Vec::new();
    }
    let wish = publications::get(conn, id)
        .ok()
        .flatten()
        .map(|publication| publication.wish);
    let removed = match wish {
        Some(Wish::GiveUp) => take_away(conn, quarantine, id, publications::end_given_up),
        Some(Wish::Cancel) => take_away(
            conn,
            quarantine,
            id,
            publications::remove_if_nothing_is_lost,
        ),
        Some(Wish::Publish) if is_new => take_away(
            conn,
            quarantine,
            id,
            publications::remove_if_nothing_is_lost,
        ),
        _ => Ok(None),
    };
    removed.ok().flatten().unwrap_or_default()
}

/// The user gives a publication up. Returns the uploads that nobody goes on with, or `None`
/// when it is not there any more.
///
/// # Errors
///
/// Returns an error when the disk does not take it.
pub(super) fn give_up(
    conn: &Connection,
    quarantine: &PublishQuarantine,
    id: &str,
) -> Result<Option<Vec<String>>, IpcError> {
    take_away(conn, quarantine, id, publications::give_up)
}

/// `remove` a publication or a part of it, and the sealed copies with it. Returns the
/// uploads that nobody goes on with, or `None` when nothing was removed.
fn take_away(
    conn: &Connection,
    quarantine: &PublishQuarantine,
    id: &str,
    remove: fn(&Connection, &str) -> rusqlite::Result<bool>,
) -> Result<Option<Vec<String>>, IpcError> {
    let internal = |_| IpcError::internal();
    let copies = || publications::sealed_files(conn, id).map_err(internal);
    let sessions = || publications::upload_sessions(conn, id).map_err(internal);
    let (copies_before, sessions_before) = (copies()?, sessions()?);
    if !write(conn, |conn| remove(conn, id))? {
        return Ok(None);
    }
    let (copies_left, sessions_left) = (copies()?, sessions()?);
    for (position, file) in copies_before {
        if !copies_left.contains(&(position, file)) {
            quarantine.remove(id, position, file);
        }
    }
    let mut left_over = sessions_before;
    left_over.retain(|session| !sessions_left.contains(session));
    Ok(Some(left_over))
}

/// Tell the gateway that nobody goes on with these uploads. It forgets them by itself,
/// only later.
pub fn give_back(client: &Label309Client, sessions: &[String]) {
    for session in sessions {
        upload::drop_session(client, Some(session));
    }
}
