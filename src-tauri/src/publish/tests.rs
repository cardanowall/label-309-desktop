//! Publications from the confirmation to Sent, against a gateway that charges for what it
//! takes. Whatever interrupts one, continuing it gives one record per part and one charge
//! for everything.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cardanowall::client::Signer as _;
use cardanowall::merkle::merkle_root;
use cardanowall::poe_standard::{
    validate_poe_record, PoeRecord, ValidateResult, ValidatorOptions, ValidatorRole,
};
use cardanowall::sealed_poe::{
    ecies_sealed_poe_unwrap, passphrase_sealed_poe_open, PassphraseOpenArgs, PassphraseOpenLimits,
    PassphraseOpenResult, RecipientSecretKeys, UnwrapResult,
};
use cardanowall::seed_derive::{derive_x25519_keypair, signer_from_seed};
use tempfile::TempDir;

use super::overview::{NeedsPassphrase, Overview};
use super::plan::{Content, Kem, PartPlan, PlannedFile};
use super::price::{at_most, Price, PricedShape};
use super::progress::Reporter;
use super::quotes::SeenQuotes;
use super::run::{self, Job};
use super::running::RunningPublishes;
use super::stand_in_gateway::{client, Gateway, Obstacle, CHUNK, PUBLISH_COSTS, STORAGE_COSTS};
use super::{PublishQuarantine, SigningProvider};
use crate::db::models::SentRow;
use crate::db::publications::{self, Inserted, NewPart, Publication, Wish};
use crate::db::sent::scheme;
use crate::db::Database;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::network::DeploymentNetwork;
use crate::record_view::{envelope_from_item, passphrase_envelope_from_item};
use crate::secret::SecretInput;

/// Ends a job at one of its writes, as the end of the app or a full disk would.
pub(super) mod fault {
    use std::cell::Cell;

    use crate::ipc::error::IpcError;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in super::super) enum Fault {
        /// The app ends before the write, with everything before it done.
        EndBefore,
        /// The app ends right after the write.
        EndAfter,
        /// The disk does not take the write.
        Refuse,
    }

    thread_local! {
        static NEXT: Cell<Option<(Fault, usize)>> = const { Cell::new(None) };
    }

    /// Have `fault` happen at a write of this thread, counted from 0.
    pub(super) fn at(fault: Fault, write: usize) {
        NEXT.set(Some((fault, write)));
    }

    /// Have none, and return whether there was still one to happen.
    pub(super) fn none() -> bool {
        NEXT.take().is_some()
    }

    pub(in super::super) fn before_a_write() -> Result<(), IpcError> {
        match NEXT.get() {
            Some((Fault::EndBefore, 0)) => {
                NEXT.set(None);
                std::panic::resume_unwind(Box::new("the app ends"));
            }
            Some((Fault::Refuse, 0)) => {
                NEXT.set(None);
                Err(super::super::errors::disk_failed())
            }
            _ => Ok(()),
        }
    }

    pub(in super::super) fn after_a_write() {
        match NEXT.get() {
            Some((Fault::EndAfter, 0)) => {
                NEXT.set(None);
                std::panic::resume_unwind(Box::new("the app ends"));
            }
            Some((fault, write)) => NEXT.set(Some((fault, write.saturating_sub(1)))),
            None => {}
        }
    }
}

use fault::Fault;

const SEED: [u8; 32] = [5; 32];
const READER: [u8; 32] = [7; 32];
const PASSPHRASE: &str = "correct horse battery staple";

/// The keys of the user, or a vault that is locked.
struct Vault {
    is_locked: Arc<AtomicBool>,
}

impl SigningProvider for Vault {
    fn can_sign(&self, public_key: &[u8]) -> Result<(), IpcError> {
        self.sign(public_key, b"").map(|_| ())
    }

    fn sign(&self, public_key: &[u8], bytes: &[u8]) -> Result<Vec<u8>, IpcError> {
        if self.is_locked.load(Ordering::Relaxed) {
            return Err(IpcError::locked());
        }
        let signer = signer_from_seed(&SEED).unwrap();
        if signer.signer_pubkey() != public_key {
            return Err(IpcError::new(IpcErrorCode::NoVault, "No such identity."));
        }
        Ok(signer.sign(bytes).unwrap())
    }
}

/// A part and the leaves of its Merkle batch.
type Confirmed = (PartPlan, Option<Vec<[u8; 32]>>);

/// How a job is left.
#[derive(Debug)]
enum End {
    /// With what is in Sent of the publication.
    Published(Vec<SentRow>),
    Failed(IpcErrorCode),
    /// The app ended with it.
    Cut,
}

/// The app with an identity, a gateway and files to publish.
struct Bench {
    dir: TempDir,
    db: Database,
    quarantine: PublishQuarantine,
    gateway: Arc<Gateway>,
    running: RunningPublishes,
    vault: Vault,
    now: fn() -> i64,
    quotes: SeenQuotes,
    /// Whether the gateway publishes to another chain now.
    is_on_another_chain: AtomicBool,
    /// Whether the gateway has another key by now.
    has_another_key: bool,
}

thread_local! {
    /// How long the app has been running.
    static UPTIME: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// So much time passes that no quote from before is good any more.
fn let_quotes_run_out() {
    UPTIME.set(UPTIME.get() + Duration::from_secs(16 * 60));
}

impl Bench {
    fn new() -> Self {
        let (dir, db) = crate::fixtures::database();
        let conn = db.get().unwrap();
        crate::db::providers::insert(&conn, &crate::fixtures::provider("g", true)).unwrap();
        crate::db::identities::reconcile(&conn, &[crate::fixtures::identity(SEED)]).unwrap();
        drop(conn);
        Self {
            quarantine: PublishQuarantine::new(dir.path()).unwrap(),
            dir,
            db,
            gateway: Arc::new(Gateway::default()),
            running: RunningPublishes::default(),
            vault: Vault {
                is_locked: Arc::default(),
            },
            now: || 1000,
            quotes: SeenQuotes::new(|| UPTIME.get()),
            is_on_another_chain: AtomicBool::new(false),
            has_another_key: false,
        }
    }

    fn identity() -> String {
        crate::fixtures::identity(SEED).identity_id
    }

    /// A file of `size` bytes that no other name gives.
    fn file(&self, name: &str, size: usize) -> PlannedFile {
        let path = self.path(name);
        let content: Vec<u8> = name.bytes().cycle().take(size).collect();
        std::fs::write(&path, content).unwrap();
        let hashes = crate::files::hash(&path, |_| true).unwrap();
        PlannedFile::new(path, &hashes)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn plan(&self, content: Content, names: &[&str]) -> PartPlan {
        PartPlan {
            files: names.iter().map(|name| self.file(name, 100)).collect(),
            content,
            store_leaves: false,
            signed_by: None,
            supersedes_tx: None,
        }
    }

    /// The user confirms these parts, each with the leaves of its batch, whatever they
    /// published before.
    fn confirm(&self, id: &str, parts: &[Confirmed]) -> Inserted {
        let mut in_all = 0;
        let parts: Vec<NewPart> = parts
            .iter()
            .map(|(plan, leaves)| {
                let stored =
                    plan.file_count() - usize::from(!plan.stores_files()) * plan.files.len();
                let shape = PricedShape {
                    record_bytes: 4096,
                    recipient_count: 1,
                    file_sizes: vec![100; stored],
                };
                let price = Price::ask(&client(&self.gateway), shape, "f", (self.now)()).unwrap();
                in_all += price.total(&price.nothing_stored()).unwrap();
                let root = leaves.as_ref().map(|leaves| merkle_root(leaves).unwrap());
                NewPart {
                    what: plan.what(DeploymentNetwork::Mainnet, root),
                    plan_json: plan.to_json().unwrap(),
                    price_json: price.to_json().unwrap(),
                    merkle_leaves: leaves.as_ref().map(|leaves| leaves.concat()),
                    files: u32::try_from(plan.file_count()).unwrap(),
                }
            })
            .collect();
        let mut conn = self.db.get().unwrap();
        let publication = Publication {
            id: id.to_string(),
            // Each has a draft of its own, with the same name.
            draft_id: Some(id.to_string()),
            author: crate::fixtures::identity(SEED).ed25519_pub,
            provider_id: "g".to_string(),
            provider_fingerprint: "f".to_string(),
            network: DeploymentNetwork::Mainnet,
            budget_usd_micros: at_most(in_all),
            wish: Wish::Publish,
            stopped_by: None,
            created_at: 1,
        };
        crate::db::drafts::upsert(&conn, &crate::fixtures::draft(id)).unwrap();
        let whats = parts.iter().map(|part| part.what.as_str());
        let before = publications::published_before(&conn, whats).unwrap();
        let before = before.map(|before| before.id);
        publications::insert(&mut conn, &publication, &parts, before.as_deref()).unwrap()
    }

    fn work(
        &self,
        id: &str,
        is_asking: bool,
        work: impl Fn(&Job<'_>) -> Result<(), IpcError>,
    ) -> End {
        let client = client(&self.gateway);
        let running = if is_asking {
            self.running.begin_asking(id)
        } else {
            self.running.begin(id, || Ok::<_, ()>(())).unwrap()
        };
        let running = running.expect("no job is left");
        let job = Job {
            db: &self.db,
            quarantine: &self.quarantine,
            signer: &self.vault,
            client: &client,
            running: &running,
            quotes: &self.quotes,
            is_on_its_account: !self.has_another_key,
            check_network: &|| {
                if self.is_on_another_chain.load(Ordering::Relaxed) {
                    Err(super::errors::network_changed())
                } else {
                    Ok(())
                }
            },
            reporter: Reporter::new(Arc::new(|_| {}), running.cancel_token()),
            published: &|_| {},
            now: self.now,
        };
        match catch_unwind(AssertUnwindSafe(|| work(&job))) {
            Ok(Ok(())) => {
                let conn = self.db.get().unwrap();
                End::Published(crate::db::sent::of_publication(&conn, id).unwrap())
            }
            Ok(Err(error)) => End::Failed(error.code),
            Err(_) => End::Cut,
        }
    }

    fn publish(&self, id: &str) -> End {
        let passphrase = SecretInput::new(PASSPHRASE.to_string());
        self.work(id, false, |job| job.run(Some(&passphrase), true))
    }

    /// The user continues it, for the price they are shown.
    fn go_on_with(&self, id: &str, passphrase: Option<&str>) -> End {
        let budget = self.overview(id).budget_usd_micros();
        publications::go_on(&self.db.get().unwrap(), id, "f", budget).unwrap();
        let passphrase = passphrase.map(|text| SecretInput::new(text.to_string()));
        self.work(id, false, |job| job.run(passphrase.as_ref(), false))
    }

    fn go_on(&self, id: &str) -> End {
        self.go_on_with(id, Some(PASSPHRASE))
    }

    fn ask(&self, id: &str) -> End {
        self.work(id, true, |job| job.ask())
    }

    /// The app is started again.
    fn restart(&self) {
        publications::remove_ended(&self.db.get().unwrap()).unwrap();
        self.sweep();
    }

    /// Remove the copies nobody needs.
    fn sweep(&self) {
        let conn = self.db.get().unwrap();
        self.quarantine
            .remove_unused(&self.running, |id| publications::sealed_files(&conn, id));
    }

    fn publication(&self, id: &str) -> Option<Publication> {
        publications::get(&self.db.get().unwrap(), id).unwrap()
    }

    fn overview(&self, id: &str) -> Overview {
        let publication = self.publication(id).expect("it is still there");
        super::overview::of(&self.db.get().unwrap(), &publication).unwrap()
    }

    /// The user gives it up.
    fn give_up(&self, id: &str) -> bool {
        let conn = self.db.get().unwrap();
        let given_up = run::give_up(&conn, &self.quarantine, id).unwrap();
        given_up.is_some()
    }

    fn stopped_by(&self, id: &str) -> Option<String> {
        self.publication(id).expect("it is still there").stopped_by
    }

    fn is_asking(&self, id: &str) -> bool {
        let asking = publications::asking(&self.db.get().unwrap()).unwrap();
        asking.contains(&id.to_string())
    }

    /// The rows of Sent, the oldest first.
    fn sent(&self) -> Vec<SentRow> {
        let mut rows = crate::db::sent::list_all(&self.db.get().unwrap()).unwrap();
        rows.sort_by(|a, b| a.poe_id.cmp(&b.poe_id));
        rows
    }

    fn copies(&self) -> usize {
        std::fs::read_dir(self.dir.path().join(super::QUARANTINE_DIR))
            .unwrap()
            .count()
    }

    /// Nothing is left of a publication but its rows in Sent.
    fn assert_finished(&self, id: &str) {
        assert_eq!(self.publication(id), None);
        assert_eq!(self.copies(), 0);
        let conn = self.db.get().unwrap();
        assert!(crate::db::drafts::get(&conn, id).unwrap().is_none());
        let ids: Vec<String> = self.gateway.records().into_iter().map(|r| r.id).collect();
        let rows = self.sent();
        let sent: Vec<String> = rows.iter().map(|row| row.poe_id.clone()).collect();
        assert_eq!(sent, ids);
        for (row, record) in rows.iter().zip(self.gateway.records()) {
            assert_eq!(row.record_cbor.as_deref(), Some(&*record.cbor));
        }
    }
}

fn sealed_to_reader() -> Content {
    let key = derive_x25519_keypair(&READER).unwrap().public_key;
    Content::Sealed {
        recipient_keys: vec![cardanowall::hex::encode(&key)],
        kem: Kem::X25519,
        recipients: vec!["age1reader".to_string()],
    }
}

fn signer_key() -> String {
    cardanowall::hex::encode(&signer_from_seed(&SEED).unwrap().signer_pubkey())
}

fn one(plan: PartPlan) -> Vec<Confirmed> {
    vec![(plan, None)]
}

/// The record as everybody else reads it.
fn read(cbor: &[u8]) -> PoeRecord {
    let options = ValidatorOptions {
        role: ValidatorRole::RecipientOrStrict,
        ..ValidatorOptions::default()
    };
    match validate_poe_record(cbor, &options) {
        ValidateResult::Ok { record, .. } => *record,
        ValidateResult::Fail { issues, .. } => panic!("not a valid record: {issues:?}"),
    }
}

// --- what is published -------------------------------------------------------

#[test]
fn every_kind_of_content_is_published_as_it_was_confirmed() {
    let leaves = vec![[1; 32], [2; 32], [3; 32]];
    for (content, stored, batch, store_leaves) in [
        (Content::Public, 2, None, false),
        (Content::HashOnly, 0, None, false),
        (sealed_to_reader(), 2, None, false),
        (Content::Passphrase, 2, None, false),
        (Content::HashOnly, 0, Some(leaves.clone()), false),
        (Content::HashOnly, 1, Some(leaves.clone()), true),
        (sealed_to_reader(), 3, Some(leaves), true),
    ] {
        let bench = Bench::new();
        let plan = PartPlan {
            store_leaves,
            signed_by: Some(signer_key()),
            supersedes_tx: Some("ab".repeat(32)),
            ..bench.plan(content.clone(), &["one", "two"])
        };
        bench.confirm("p", &[(plan.clone(), batch.clone())]);
        let End::Published(published) = bench.publish("p") else {
            panic!("{content:?} is not published");
        };
        bench.assert_finished("p");

        let row = &bench.sent()[0];
        assert_eq!(published[0].poe_id, row.poe_id);
        assert_eq!(
            row.cost_usd_micros,
            i64::try_from(bench.gateway.charged()).ok()
        );
        assert_eq!(
            bench.gateway.charged(),
            PUBLISH_COSTS + STORAGE_COSTS * stored
        );
        assert_eq!(row.balance_after, Some(9_876_543));
        assert_eq!(row.scheme != scheme::OPEN, plan.is_sealed());
        assert!(row.signed);
        assert_eq!(row.supersedes_tx, plan.supersedes_tx);
        assert_eq!(row.recipients_json, plan.recipients_json());
        assert_eq!(row.identity_id, Some(Bench::identity()));

        let record = read(row.record_cbor.as_ref().unwrap());
        assert_eq!(record.sigs.unwrap().len(), 1);
        assert_eq!(record.supersedes.unwrap(), [0xab; 32]);
        let items = record.items.unwrap();
        assert_eq!(items.len(), 2);
        for (item, file) in items.iter().zip(&plan.files) {
            let content = std::fs::read(&file.path).unwrap();
            let sha256 = cardanowall::hash::sha256(&content).to_vec();
            assert!(item.hashes.contains(&("sha2-256".to_string(), sha256)));
            assert_eq!(item.uris.is_some(), plan.stores_files());
            assert_eq!(item.enc.is_some(), plan.is_sealed());
        }
        let commit = record.merkle.map(|merkle| merkle[0].clone());
        assert_eq!(commit.is_some(), batch.is_some());
        if let (Some(commit), Some(leaves)) = (commit, batch) {
            assert_eq!(commit.root, merkle_root(&leaves).unwrap());
            assert_eq!(commit.leaf_count, 3);
            assert_eq!(commit.uris.is_some(), store_leaves);
            let kept = crate::db::sent::merkle_leaves(&bench.db.get().unwrap(), &row.poe_id);
            let leaves: Vec<_> = leaves.iter().map(|l| cardanowall::hex::encode(l)).collect();
            assert_eq!(kept.unwrap(), leaves);
        }
    }
}

#[test]
fn what_is_stored_of_a_sealed_file_opens_for_its_reader() {
    for content in [sealed_to_reader(), Content::Passphrase] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(content.clone(), &["one"])));
        bench.publish("p");
        let item = &read(&bench.gateway.records()[0].cbor).items.unwrap()[0];
        let hashes: BTreeMap<String, Vec<u8>> = item.hashes.iter().cloned().collect();
        let stored = &bench.gateway.stored()[0];
        assert_eq!(
            item.uris.as_ref().unwrap()[0],
            Gateway::uri(&super::record::hex_sha256(stored))
        );
        let plaintext = if content == Content::Passphrase {
            let opened = passphrase_sealed_poe_open(PassphraseOpenArgs {
                envelope: &passphrase_envelope_from_item(item).unwrap(),
                blob: stored,
                passphrase: PASSPHRASE,
                hashes: &hashes,
                limits: PassphraseOpenLimits::default(),
            });
            match opened.unwrap() {
                PassphraseOpenResult::Opened { plaintext } => plaintext,
                other => panic!("not opened: {other:?}"),
            }
        } else {
            let secret = derive_x25519_keypair(&READER).unwrap().secret_key;
            let opened = ecies_sealed_poe_unwrap(
                &envelope_from_item(item).unwrap(),
                stored,
                &hashes,
                RecipientSecretKeys::Single(secret.as_slice()),
                None,
            );
            match opened.unwrap() {
                UnwrapResult::Matched { plaintext } => plaintext,
                other => panic!("not opened: {other:?}"),
            }
        };
        assert_eq!(
            plaintext,
            std::fs::read(bench.dir.path().join("one")).unwrap()
        );
    }
}

// --- whatever interrupts it --------------------------------------------------

/// Two records: one with a small file, a large one and a stored list of leaves, and one
/// more.
fn two_parts(bench: &Bench, content: &Content) -> Vec<Confirmed> {
    let mut first = bench.plan(content.clone(), &["one", "two"]);
    first.files[1] = bench.file("two", CHUNK * 3);
    first.store_leaves = true;
    first.signed_by = Some(signer_key());
    let second = bench.plan(content.clone(), &["three"]);
    vec![(first, Some(vec![[1; 32], [2; 32]])), (second, None)]
}

const TWO_PARTS_COST: u64 = 2 * PUBLISH_COSTS + 4 * STORAGE_COSTS;

/// Do what the user and the app do about an unfinished publication until it is finished.
fn finish(bench: &Bench, parts: &[Confirmed]) {
    for _ in 0..8 {
        if bench.publication("p").is_none() {
            if bench.gateway.records().len() == parts.len() {
                return;
            }
            // Nothing was lost with it, and the form is still filled in.
            bench.confirm("p", parts);
            bench.publish("p");
        } else if bench.is_asking("p") {
            bench.ask("p");
        } else {
            bench.go_on("p");
        }
    }
    panic!("it is never finished: {:?}", bench.publication("p"));
}

#[test]
fn an_end_at_any_write_costs_nothing_and_publishes_nothing_twice() {
    for content in [Content::Public, sealed_to_reader()] {
        for fault in [Fault::EndBefore, Fault::EndAfter, Fault::Refuse] {
            let mut write = 0;
            loop {
                let bench = Bench::new();
                let parts = two_parts(&bench, &content);
                bench.confirm("p", &parts);
                fault::at(fault, write);
                let end = bench.publish("p");
                let is_over = fault::none();
                if fault != Fault::Refuse {
                    bench.restart();
                }
                finish(&bench, &parts);
                bench.assert_finished("p");
                assert_eq!(
                    bench.gateway.records().len(),
                    2,
                    "{fault:?} at {write}: {end:?}"
                );
                let charged = bench.gateway.charged();
                assert_eq!(charged, TWO_PARTS_COST, "{fault:?} at {write}: {end:?}");
                if is_over {
                    assert!(write > 10, "only {write} writes");
                    break;
                }
                write += 1;
            }
        }
    }
}

#[test]
fn a_connection_lost_at_any_request_costs_nothing_and_publishes_nothing_twice() {
    for content in [Content::Public, sealed_to_reader()] {
        for arrives in [false, true] {
            // The first two are the quotes for the form.
            let mut at = 3;
            loop {
                let bench = Bench::new();
                let parts = two_parts(&bench, &content);
                bench.confirm("p", &parts);
                bench
                    .gateway
                    .obstruct(move |number, _| (number == at).then_some(lost(arrives)));
                let end = bench.publish("p");
                let is_over = bench.gateway.all_requests().len() < at;
                bench.gateway.clear_the_way();
                finish(&bench, &parts);
                bench.assert_finished("p");
                assert_eq!(bench.gateway.records().len(), 2, "request {at}: {end:?}");
                assert_eq!(
                    bench.gateway.charged(),
                    TWO_PARTS_COST,
                    "request {at}: {end:?}"
                );
                if is_over {
                    assert!(at > 10, "only {at} requests");
                    break;
                }
                at += 1;
            }
        }
    }
}

#[test]
fn a_passphrase_is_asked_for_again_only_while_a_file_is_still_to_be_sealed() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::Passphrase, &["one", "two"])));
    // The first file is stored, the second one is not sealed yet.
    bench.gateway.obstruct(|_, request| {
        (request == "POST uploads").then_some(Obstacle::Refusal(401, "unauthorized"))
    });
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::KeyRejected)
    ));
    // Nothing was paid for, so it is gone; the same again with one file stored.
    assert_eq!(bench.publication("p"), None);
    bench.confirm("p", &one(bench.plan(Content::Passphrase, &["one", "two"])));
    let mut files = 0;
    bench.gateway.obstruct(move |_, request| {
        files += usize::from(request == "POST uploads");
        (files == 2).then_some(Obstacle::Refusal(401, "unauthorized"))
    });
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::KeyRejected)
    ));
    bench.gateway.clear_the_way();
    let needs = || bench.overview("p").needs_passphrase;
    // The second one was sealed before it was refused.
    assert_eq!(needs(), NeedsPassphrase::No);
    let conn = bench.db.get().unwrap();
    publications::set_copy_lost(&conn, "p", 0, 1).unwrap();
    assert_eq!(needs(), NeedsPassphrase::Same);

    let end = bench.go_on_with("p", None);
    assert!(matches!(end, End::Failed(IpcErrorCode::PassphraseRequired)));
    let end = bench.go_on_with("p", Some("another passphrase"));
    assert!(matches!(end, End::Failed(IpcErrorCode::WrongPassphrase)));
    assert_eq!(bench.stopped_by("p").as_deref(), Some("wrong-passphrase"));
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    bench.assert_finished("p");
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + 2 * STORAGE_COSTS);
}

#[test]
fn a_file_that_was_sent_is_sealed_anew_only_when_the_user_agrees() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(sealed_to_reader(), &["one"])));
    bench
        .gateway
        .obstruct(|_, request| (request == "POST uploads").then_some(Obstacle::NoAnswer));
    fault::at(Fault::EndBefore, 5);
    let cancel_when_waiting = bench.work("p", false, |job| {
        let cancel = job.running.cancel_token();
        let reporter = Reporter::new(
            Arc::new(move |progress| {
                if progress.waiting {
                    cancel.cancel();
                }
            }),
            job.running.cancel_token(),
        );
        Job { reporter, ..*job }.run(None, false)
    });
    fault::none();
    assert!(matches!(
        cancel_when_waiting,
        End::Failed(IpcErrorCode::Cancelled)
    ));
    bench.gateway.clear_the_way();
    std::fs::remove_file(bench.quarantine.path_for("p", 0, 0)).unwrap();

    let end = bench.go_on("p");
    assert!(
        matches!(end, End::Failed(IpcErrorCode::SealedCopyLost)),
        "{end:?}"
    );
    assert_eq!(bench.gateway.charged(), STORAGE_COSTS);
    // From here on it is known that both may be paid for, even when the app ends now.
    assert_eq!(bench.stopped_by("p").as_deref(), Some("sealed-copy-lost"));
    assert!(bench.overview("p").may_have_paid_more);
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    bench.assert_finished("p");
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + 2 * STORAGE_COSTS);
    // Nobody knows here what it cost in all.
    assert_eq!(bench.sent()[0].cost_usd_micros, None);
}

#[test]
fn a_file_that_was_paid_for_is_not_paid_for_again_after_an_answer_that_is_no_receipt() {
    // A small file goes in one request, a large one in a session.
    for size in [100, CHUNK * 3] {
        let bench = Bench::new();
        let mut plan = bench.plan(sealed_to_reader(), &["one"]);
        plan.files = vec![bench.file("one", size)];
        bench.confirm("p", &one(plan));
        bench.gateway.obstruct(|_, request| {
            let is_end = request == "POST uploads" || request.ends_with("/complete");
            is_end.then_some(Obstacle::WrongReceipt)
        });
        let end = bench.publish("p");
        assert!(
            matches!(end, End::Failed(IpcErrorCode::UploadFailed)),
            "{end:?}"
        );
        assert_eq!(bench.gateway.charged(), STORAGE_COSTS);
        // What it was paid for is kept, and goes on.
        assert_eq!(bench.copies(), 1);
        assert!(bench.overview("p").may_have_paid_more);
        bench.gateway.clear_the_way();
        assert!(matches!(bench.go_on("p"), End::Published(_)));
        bench.assert_finished("p");
        assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + STORAGE_COSTS);
    }
}

#[test]
#[cfg(unix)]
fn a_copy_that_cannot_be_read_now_is_not_lost() {
    use std::os::unix::fs::PermissionsExt as _;
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(sealed_to_reader(), &["one"])));
    fault::at(Fault::EndAfter, 0);
    assert!(matches!(bench.publish("p"), End::Cut));
    let copy = bench.quarantine.path_for("p", 0, 0);
    let allow = |mode| {
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let sealed = std::fs::read(&copy).unwrap();
    allow(0o000);
    let end = bench.go_on("p");
    assert!(
        matches!(end, End::Failed(IpcErrorCode::DiskFailed)),
        "{end:?}"
    );
    allow(0o600);
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    assert_eq!(bench.gateway.stored(), [sealed]);
}

#[test]
fn a_damaged_or_missing_copy_is_sealed_again() {
    for damage in [Some(&b"something else"[..]), None] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(sealed_to_reader(), &["one"])));
        fault::at(Fault::EndAfter, 0);
        assert!(matches!(bench.publish("p"), End::Cut));
        assert_eq!(bench.copies(), 1);
        let copy = bench.quarantine.path_for("p", 0, 0);
        match damage {
            Some(bytes) => std::fs::write(&copy, bytes).unwrap(),
            None => std::fs::remove_file(&copy).unwrap(),
        }
        assert!(matches!(bench.go_on("p"), End::Published(_)));
        bench.assert_finished("p");
        assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + STORAGE_COSTS);
    }
}

#[test]
fn a_file_that_changes_on_the_way_is_not_published() {
    for content in [Content::Public, sealed_to_reader()] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(content, &["one"])));
        fault::at(Fault::EndBefore, 0);
        assert!(matches!(bench.publish("p"), End::Cut));
        bench.file("one", 200);
        let end = bench.go_on("p");
        assert!(
            matches!(end, End::Failed(IpcErrorCode::FileChanged)),
            "{end:?}"
        );
        assert_eq!(bench.stopped_by("p").as_deref(), Some("file-changed"));
        assert_eq!(bench.gateway.charged(), 0);
        // It is the file that counts, so it goes on with the one that was confirmed.
        bench.file("one", 100);
        assert!(matches!(bench.go_on("p"), End::Published(_)));
    }
}

#[test]
fn a_file_of_a_later_part_that_changed_is_noticed_before_anything_is_paid() {
    for (content, name) in [(Content::Public, "three"), (sealed_to_reader(), "two")] {
        let bench = Bench::new();
        bench.confirm("p", &two_parts(&bench, &content));
        std::fs::write(bench.path(name), b"something else").unwrap();
        let end = bench.publish("p");
        assert!(
            matches!(end, End::Failed(IpcErrorCode::FileChanged)),
            "{end:?}"
        );
        assert_eq!(bench.gateway.charged(), 0);
        assert_eq!(bench.publication("p"), None);
    }
}

#[test]
fn a_file_that_is_not_stored_is_not_read_again() {
    let bench = Bench::new();
    let plan = bench.plan(Content::HashOnly, &["one"]);
    let sha256 = plan.files[0].hashes().unwrap();
    bench.confirm("p", &one(plan));
    std::fs::remove_file(bench.path("one")).unwrap();
    assert!(matches!(bench.publish("p"), End::Published(_)));
    let record = read(&bench.gateway.records()[0].cbor);
    let published: BTreeMap<_, _> = record.items.unwrap().remove(0).hashes.into_iter().collect();
    assert_eq!(published, sha256);
}

#[test]
fn a_gateway_that_changes_its_chain_on_the_way_gets_no_record() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::Public, &["one"])));
    bench.is_on_another_chain.store(true, Ordering::Relaxed);
    // The price it was confirmed for is good no more.
    bench.gateway.end_quotes();
    let end = bench.publish("p");
    assert!(
        matches!(end, End::Failed(IpcErrorCode::NetworkChanged)),
        "{end:?}"
    );
    assert_eq!(bench.gateway.records(), []);
    assert_eq!(bench.stopped_by("p").as_deref(), Some("network-changed"));
}

#[test]
fn a_locked_vault_keeps_a_record_from_being_signed_and_nothing_else_is_lost() {
    let bench = Bench::new();
    let plan = PartPlan {
        signed_by: Some(signer_key()),
        ..bench.plan(Content::Public, &["one"])
    };
    bench.confirm("p", &one(plan));
    let is_locked = Arc::clone(&bench.vault.is_locked);
    bench.gateway.obstruct(move |_, _| {
        is_locked.store(true, Ordering::Relaxed);
        None
    });
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::Locked)
    ));
    assert_eq!(bench.gateway.records(), []);
    assert_eq!(bench.gateway.charged(), STORAGE_COSTS);
    bench.gateway.clear_the_way();
    // It stays so while the vault is locked.
    assert!(matches!(
        bench.go_on("p"),
        End::Failed(IpcErrorCode::Locked)
    ));
    bench.vault.is_locked.store(false, Ordering::Relaxed);
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + STORAGE_COSTS);
}

// --- the gateway refuses -----------------------------------------------------

#[test]
fn a_new_key_continues_what_the_old_one_could_not() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::Public, &["one"])));
    bench.gateway.obstruct(|_, request| {
        (request == "POST publish").then_some(Obstacle::Refusal(401, "unauthorized"))
    });
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::KeyRejected)
    ));
    // The file is paid for, so it waits for the user.
    assert_eq!(bench.stopped_by("p").as_deref(), Some("key-rejected"));
    assert!(!bench.is_asking("p"));
    bench.gateway.clear_the_way();
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + STORAGE_COSTS);
}

#[test]
fn a_key_that_is_revoked_while_the_answer_is_missing_stops_the_asking_only() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench
        .gateway
        .obstruct(|_, request| (request == "POST publish").then_some(Obstacle::NoAnswer));
    let end = bench.publish("p");
    assert!(matches!(end, End::Failed(IpcErrorCode::PublishUnconfirmed)));
    assert!(bench.is_asking("p"));
    assert_eq!(bench.stopped_by("p"), None);

    for (status, code, expected) in [
        (401, "unauthorized", IpcErrorCode::KeyRejected),
        (403, "account-disabled", IpcErrorCode::KeyRejected),
        (404, "", IpcErrorCode::PublishUnconfirmed),
        (503, "service-unavailable", IpcErrorCode::PublishUnconfirmed),
    ] {
        bench
            .gateway
            .obstruct(move |_, _| Some(Obstacle::Refusal(status, code)));
        let end = bench.ask("p");
        assert!(
            matches!(end, End::Failed(got) if got == expected),
            "{status}: {end:?}"
        );
        let parts = publications::parts(&bench.db.get().unwrap(), "p").unwrap();
        assert!(parts[0].may_be_published, "{status}");
        assert_eq!(
            bench.is_asking("p"),
            expected == IpcErrorCode::PublishUnconfirmed
        );
        publications::stop(&bench.db.get().unwrap(), "p", None).unwrap();
    }
    bench.gateway.clear_the_way();
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    bench.assert_finished("p");
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS);
    // It is this publication that paid for it.
    assert_eq!(
        bench.sent()[0].cost_usd_micros,
        i64::try_from(PUBLISH_COSTS).ok()
    );
}

#[test]
fn a_quote_that_runs_out_is_replaced_once() {
    for refusals in [1, 9] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
        let mut left = refusals;
        bench.gateway.obstruct(move |_, request| {
            (request == "POST publish" && left > 0).then(|| {
                left -= 1;
                Obstacle::Refusal(410, "quote-expired")
            })
        });
        let end = bench.publish("p");
        if refusals == 1 {
            assert!(matches!(end, End::Published(_)), "{end:?}");
        } else {
            assert!(
                matches!(end, End::Failed(IpcErrorCode::QuoteRejected)),
                "{end:?}"
            );
            assert_eq!(bench.gateway.requests("POST publish"), 2);
            assert_eq!(bench.publication("p"), None);
        }
    }
}

#[test]
fn a_refusal_of_a_repeat_is_final_only_when_the_quote_is_over() {
    for (status, code) in [(409, "quote-already-consumed"), (422, "validation-failed")] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
        bench
            .gateway
            .obstruct(|_, request| (request == "POST publish").then_some(Obstacle::NoConnection));
        bench.publish("p");
        bench.gateway.obstruct(move |_, request| {
            (request == "POST publish").then_some(Obstacle::Refusal(status, code))
        });
        // The first request may still get there, and is good for as long as its quote.
        bench.ask("p");
        let is_open = || {
            let parts = publications::parts(&bench.db.get().unwrap(), "p").unwrap();
            parts.first().is_some_and(|part| part.may_be_published)
        };
        assert!(is_open(), "{code}");
        publications::stop(&bench.db.get().unwrap(), "p", None).unwrap();

        let_quotes_run_out();
        if status == 422 {
            assert!(matches!(
                bench.ask("p"),
                End::Failed(IpcErrorCode::PublishRejected)
            ));
            assert!(!is_open());
        } else {
            let mut left = 1;
            bench.gateway.obstruct(move |_, request| {
                (request == "POST publish" && std::mem::take(&mut left) > 0)
                    .then_some(Obstacle::Refusal(status, code))
            });
            assert!(matches!(bench.ask("p"), End::Published(ref sent) if sent.len() == 1));
            bench.assert_finished("p");
        }
        assert!(bench.gateway.charged() <= PUBLISH_COSTS);
    }
}

#[test]
fn what_was_given_up_is_asked_about_for_as_long_as_its_quote_is_good() {
    let bench = Bench::new();
    let half_an_hour = 30 * 60;
    let now = u64::try_from((bench.now)()).unwrap();
    *bench.gateway.quotes_end.lock().unwrap() = Some(now + half_an_hour);
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench
        .gateway
        .obstruct(|_, request| (request == "POST publish").then_some(Obstacle::NoConnection));
    bench.publish("p");
    assert!(bench.give_up("p"));
    bench.gateway.clear_the_way();

    // The request can still be on its way, and the gateway would take it.
    let_quotes_run_out();
    assert!(matches!(
        bench.ask("p"),
        End::Failed(IpcErrorCode::PublishUnconfirmed)
    ));
    assert!(bench.publication("p").is_some());

    let_quotes_run_out();
    bench.ask("p");
    assert_eq!(bench.publication("p"), None);
    assert_eq!(bench.gateway.charged(), 0);
}

#[test]
fn what_is_given_up_while_the_app_asks_is_not_published_by_that() {
    let bench = Arc::new(Bench::new());
    let parts = [
        one(bench.plan(Content::HashOnly, &["one"])),
        one(bench.plan(Content::HashOnly, &["two"])),
    ]
    .concat();
    bench.confirm("p", &parts);
    // Both were sent, and none arrived.
    bench.gateway.obstruct(|_, _| Some(Obstacle::NoConnection));
    bench.publish("p");
    publications::set_may_be_published(&bench.db.get().unwrap(), "p", 1, true).unwrap();
    bench.gateway.obstruct({
        let bench = Arc::downgrade(&bench);
        let mut requests = 0;
        move |_, _| {
            requests += 1;
            if requests == 1 {
                assert!(bench.upgrade().unwrap().give_up("p"));
            }
            None
        }
    });
    bench.ask("p");
    // The first one was on its way already.
    assert_eq!(bench.gateway.records().len(), 1);
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS);
}

#[test]
fn a_price_that_another_account_was_asked_for_is_not_paid() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::Public, &["one", "two"])));
    let mut files = 0;
    bench.gateway.obstruct(move |_, request| {
        files += usize::from(request == "POST uploads");
        (files == 2).then_some(Obstacle::Refusal(401, "unauthorized"))
    });
    bench.publish("p");
    bench.gateway.clear_the_way();
    let asked = bench.gateway.requests("POST quote");
    // The same account: the price is good for both files.
    let continue_on = |account| {
        let budget = bench.overview("p").budget_usd_micros();
        publications::go_on(&bench.db.get().unwrap(), "p", account, budget).unwrap();
        fault::at(Fault::EndBefore, 0);
        bench.work("p", false, |job| job.run(None, false));
        fault::none();
        bench.gateway.requests("POST quote") - asked
    };
    assert_eq!(continue_on("f"), 0);
    assert_eq!(continue_on("another"), 1);
}

#[test]
fn a_record_that_failed_before_is_in_sent_as_failed() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench.publish("p");
    *bench.gateway.status.lock().unwrap() = Some("failed");
    bench.confirm("q", &one(bench.plan(Content::HashOnly, &["one"])));
    let End::Published(records) = bench.publish("q") else {
        panic!("there is no answer");
    };
    assert_eq!(records[0].status, "failed");
    assert_eq!(bench.publication("q"), None);
    assert_eq!(bench.sent().len(), 1);
}

// --- the price ---------------------------------------------------------------

#[test]
fn a_price_above_what_was_agreed_to_waits_for_the_user() {
    let mut bench = Bench::new();
    let parts = two_parts(&bench, &Content::Public);
    bench.confirm("p", &parts);
    // An hour later the quotes are old and the coin is dearer.
    bench.now = || 5000;
    *bench.gateway.dearer_by.lock().unwrap() = PUBLISH_COSTS;
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::PriceChanged)
    ));
    assert_eq!(bench.gateway.charged(), 0);
    // The form is still there and gets the new price. This one had something to lose:
    bench.confirm("p", &parts);
    *bench.gateway.dearer_by.lock().unwrap() = 3 * PUBLISH_COSTS;
    bench.gateway.obstruct(|_, request| {
        (request == "POST publish").then_some(Obstacle::Refusal(410, "quote-expired"))
    });
    assert!(matches!(
        bench.publish("p"),
        End::Failed(IpcErrorCode::PriceChanged)
    ));
    assert_eq!(bench.stopped_by("p").as_deref(), Some("price-changed"));
    assert_eq!(bench.gateway.records(), []);
    bench.gateway.clear_the_way();

    // Without a word from the user it does not go on.
    publications::stop(&bench.db.get().unwrap(), "p", None).unwrap();
    let end = bench.work("p", false, |job| job.run(None, false));
    assert!(
        matches!(end, End::Failed(IpcErrorCode::PriceChanged)),
        "{end:?}"
    );
    // Both prices are the new ones, for the user to agree to.
    let overview = bench.overview("p");
    assert!(overview.is_dearer);
    let dearer = 8 * PUBLISH_COSTS + 4 * STORAGE_COSTS;
    assert_eq!(overview.price_usd_micros, dearer);
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    assert_eq!(bench.gateway.charged(), dearer);
}

// --- the same twice ----------------------------------------------------------

#[test]
fn the_same_content_is_not_under_way_twice() {
    let bench = Bench::new();
    let plan = bench.plan(sealed_to_reader(), &["one"]);
    bench.confirm("p", &one(plan.clone()));
    fault::at(Fault::EndAfter, 1);
    assert!(matches!(bench.publish("p"), End::Cut));

    assert_eq!(bench.confirm("q", &one(plan.clone())), Inserted::UnderWay);
    assert_eq!(bench.publication("q"), None);
    // For other readers it is another publication.
    bench.confirm("r", &one(bench.plan(Content::HashOnly, &["one"])));
    assert!(matches!(bench.publish("r"), End::Published(_)));
    // And when the first one is over, the user may well want it again.
    assert!(matches!(bench.go_on("p"), End::Published(_)));
    bench.confirm("q", &one(plan));
    assert!(matches!(bench.publish("q"), End::Published(_)));
}

#[test]
fn a_record_the_gateway_had_before_costs_nothing_now() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench.publish("p");
    bench
        .db
        .get()
        .unwrap()
        .execute("DELETE FROM sent", [])
        .unwrap();
    bench.confirm("q", &one(bench.plan(Content::HashOnly, &["one"])));
    assert!(matches!(bench.publish("q"), End::Published(_)));
    assert_eq!(bench.sent()[0].cost_usd_micros, Some(0));
    assert_eq!(bench.gateway.charged(), PUBLISH_COSTS);
}

#[test]
fn a_file_the_gateway_had_before_costs_nothing_now() {
    let bench = Bench::new();
    let plan = bench.plan(Content::Public, &["one"]);
    bench.confirm("p", &one(plan.clone()));
    bench.publish("p");
    let signed = PartPlan {
        signed_by: Some(signer_key()),
        ..plan
    };
    bench.confirm("q", &one(signed));
    let End::Published(sent) = bench.publish("q") else {
        panic!("it is not published");
    };
    let costs = i64::try_from(PUBLISH_COSTS).ok();
    assert_eq!(sent[0].cost_usd_micros, costs);
    assert_eq!(bench.gateway.charged(), 2 * PUBLISH_COSTS + STORAGE_COSTS);
}

#[test]
fn a_record_that_failed_is_not_counted_as_published() {
    let bench = Bench::new();
    let parts = [
        one(bench.plan(Content::HashOnly, &["one"])),
        one(bench.plan(Content::Public, &["two"])),
    ]
    .concat();
    bench.confirm("p", &parts);
    bench.gateway.obstruct(|_, request| {
        (request == "POST uploads").then_some(Obstacle::Refusal(401, "unauthorized"))
    });
    bench.publish("p");
    fault::at(Fault::Refuse, 3);
    bench.gateway.clear_the_way();
    bench.go_on("p");
    fault::none();
    let counts = || {
        let overview = bench.overview("p");
        (overview.parts, overview.parts_done, overview.parts_failed)
    };
    assert_eq!(counts(), (2, 1, 0));
    let conn = bench.db.get().unwrap();
    conn.execute("UPDATE sent SET status = 'failed'", [])
        .unwrap();
    assert_eq!(counts(), (2, 1, 1));
}

// --- the user cancels or gives up --------------------------------------------

/// Cancel a publication as the window does.
fn cancel(bench: &Bench, id: &str) -> bool {
    let conn = bench.db.get().unwrap();
    bench
        .running
        .cancel(id, || publications::cancel(&conn, id))
        .unwrap()
}

/// Publish, and cancel when the request with this number is made.
fn publish_and_cancel_at(bench: &Arc<Bench>, id: &str, at: usize) -> (End, Option<bool>) {
    let accepted = Arc::new(Mutex::new(None));
    bench.gateway.obstruct({
        let (bench, id, accepted) = (Arc::downgrade(bench), id.to_string(), Arc::clone(&accepted));
        let mut number = 0;
        move |_, _| {
            number += 1;
            if number == at {
                let bench = bench.upgrade().unwrap();
                *accepted.lock().unwrap() = Some(cancel(&bench, &id));
            }
            None
        }
    });
    let end = bench.publish(id);
    bench.gateway.clear_the_way();
    let accepted = *accepted.lock().unwrap();
    (end, accepted)
}

#[test]
fn what_an_accepted_cancel_promises_is_kept_at_every_request() {
    let mut at = 1;
    loop {
        let bench = Arc::new(Bench::new());
        bench.confirm("p", &two_parts(&bench, &sealed_to_reader()));
        let (end, accepted) = publish_and_cancel_at(&bench, "p", at);
        let records = bench.gateway.records().len();
        match accepted {
            None => break,
            // It came when the last record was on its way.
            Some(false) => {
                assert!(matches!(end, End::Published(_)), "{at}: {end:?}");
                assert_eq!(records, 2);
            }
            Some(true) => {
                assert!(
                    matches!(end, End::Failed(IpcErrorCode::Cancelled)),
                    "{at}: {end:?}"
                );
                assert!(records < 2, "{at}");
                assert_eq!(bench.sent().len(), records, "{at}");
                match bench.publication("p") {
                    // Something was paid for, so the user decides about it.
                    Some(left) => {
                        assert_eq!((left.wish, left.stopped_by), (Wish::Cancel, None));
                        assert!(bench.gateway.charged() > 0, "{at}");
                        assert!(matches!(bench.go_on("p"), End::Published(_)), "{at}");
                        assert_eq!(bench.gateway.charged(), TWO_PARTS_COST, "{at}");
                    }
                    None => {
                        assert_eq!(bench.gateway.charged(), 0, "{at}");
                        assert_eq!(bench.gateway.open_sessions().len(), 0, "{at}");
                        assert_eq!(bench.copies(), 0, "{at}");
                    }
                }
            }
        }
        at += 1;
    }
    assert!(at > 10, "only {at} requests");
}

#[test]
fn a_file_that_may_be_paid_for_is_not_forgotten_with_a_cancel() {
    for arrives in [true, false] {
        let bench = Arc::new(Bench::new());
        bench.confirm("p", &one(bench.plan(sealed_to_reader(), &["one"])));
        bench.gateway.obstruct({
            let bench = Arc::downgrade(&bench);
            move |_, request| {
                (request == "POST uploads").then(|| {
                    assert!(cancel(&bench.upgrade().unwrap(), "p"));
                    lost(arrives)
                })
            }
        });
        let end = bench.publish("p");
        assert!(matches!(end, End::Failed(IpcErrorCode::Cancelled)));
        bench.gateway.clear_the_way();
        bench.restart();
        assert_eq!(bench.publication("p").unwrap().wish, Wish::Cancel);
        let overview = bench.overview("p");
        assert!(overview.may_have_paid_more);
        assert_eq!(overview.paid_usd_micros, 0);
        // Whoever continues it sends the same bytes, which are charged only once.
        assert!(matches!(bench.go_on("p"), End::Published(_)));
        bench.assert_finished("p");
        assert_eq!(bench.gateway.charged(), PUBLISH_COSTS + STORAGE_COSTS);
    }
}

#[test]
fn a_cancel_while_the_answer_is_missing_is_still_a_cancel_of_the_rest() {
    for has_arrived in [true, false] {
        let bench = Bench::new();
        let parts = [
            one(bench.plan(Content::HashOnly, &["one"])),
            one(bench.plan(Content::HashOnly, &["two"])),
        ]
        .concat();
        bench.confirm("p", &parts);
        bench
            .gateway
            .obstruct(move |_, request| (request == "POST publish").then_some(lost(has_arrived)));
        assert!(matches!(
            bench.publish("p"),
            End::Failed(IpcErrorCode::PublishUnconfirmed)
        ));
        publications::cancel(&bench.db.get().unwrap(), "p").unwrap();
        bench.gateway.clear_the_way();
        bench.restart();
        assert!(bench.is_asking("p"));

        let end = bench.ask("p");
        if has_arrived {
            assert!(matches!(end, End::Published(ref sent) if sent.len() == 1));
            assert_eq!(bench.publication("p").unwrap().wish, Wish::Cancel);
            assert!(!bench.is_asking("p"));
            // It is the user who decides about the second one now.
            assert!(bench.give_up("p"));
        } else {
            // The gateway does not have it, and could still get it.
            assert!(
                matches!(end, End::Failed(IpcErrorCode::PublishUnconfirmed)),
                "{end:?}"
            );
            assert!(bench.is_asking("p"));
            let_quotes_run_out();
            assert!(matches!(bench.ask("p"), End::Published(ref sent) if sent.is_empty()));
        }
        assert_eq!(bench.publication("p"), None);
        assert_eq!(bench.sent().len(), usize::from(has_arrived));
        assert_eq!(bench.gateway.records().len(), usize::from(has_arrived));
        // To ask costs nothing, and takes no price.
        assert_eq!(bench.gateway.requests("POST quote"), 2);
    }
}

/// What becomes of a request, or of the answer to it.
fn lost(arrives: bool) -> Obstacle {
    if arrives {
        Obstacle::NoAnswer
    } else {
        Obstacle::NoConnection
    }
}

#[test]
fn an_answer_that_comes_after_the_user_gave_up_still_lands_in_sent() {
    for given_up_while_asking in [false, true] {
        let bench = Arc::new(Bench::new());
        let parts = [
            one(bench.plan(Content::HashOnly, &["one"])),
            one(bench.plan(sealed_to_reader(), &["two"])),
        ]
        .concat();
        bench.confirm("p", &parts);
        bench
            .gateway
            .obstruct(|_, request| (request == "POST publish").then_some(Obstacle::NoAnswer));
        bench.publish("p");
        bench.gateway.clear_the_way();
        if given_up_while_asking {
            let bench_again = Arc::downgrade(&bench);
            bench.gateway.obstruct(move |_, _| {
                assert!(bench_again.upgrade().unwrap().give_up("p"));
                None
            });
        } else {
            assert!(bench.give_up("p"));
            assert!(!bench.give_up("p"), "it is given up already");
            assert_eq!(publications::list(&bench.db.get().unwrap()).unwrap(), []);
            bench.restart();
        }
        assert!(bench.is_asking("p"));
        assert!(matches!(bench.ask("p"), End::Published(ref sent) if sent.len() == 1));
        assert_eq!(bench.sent().len(), 1);
        assert_eq!(bench.publication("p"), None);
        // The same can be published anew in the meantime, and the draft is still there.
        let conn = bench.db.get().unwrap();
        assert!(crate::db::drafts::get(&conn, "p").unwrap().is_some());
    }
}

#[test]
fn what_the_user_gave_up_is_not_published_any_more() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench.gateway.obstruct(|_, _| Some(Obstacle::NoConnection));
    bench.publish("p");
    assert!(bench.give_up("p"));
    bench.gateway.clear_the_way();
    let_quotes_run_out();
    assert!(matches!(bench.ask("p"), End::Published(ref sent) if sent.is_empty()));
    assert_eq!(bench.publication("p"), None);
    assert_eq!(bench.gateway.records(), []);
    assert_eq!(bench.gateway.requests("POST quote"), 1);
}

#[test]
fn a_publication_from_a_copy_of_the_data_does_nothing_before_the_user_says_so() {
    for is_published in [true, false] {
        let mut bench = Bench::new();
        bench.confirm("p", &two_parts(&bench, &sealed_to_reader()));
        // The first record is sent, and there is no answer.
        bench
            .gateway
            .obstruct(move |_, request| (request == "POST publish").then_some(lost(is_published)));
        bench.publish("p");
        bench.gateway.clear_the_way();
        publications::doubt(&bench.db.get().unwrap()).unwrap();
        bench.now = || 5000;
        let_quotes_run_out();
        assert!(bench.overview("p").may_have_paid_more);

        let charged = bench.gateway.charged();
        assert!(matches!(bench.ask("p"), End::Published(_)));
        assert_eq!(bench.gateway.charged(), charged);
        assert_eq!(bench.sent().len(), usize::from(is_published));
        let left = bench.publication("p").unwrap();
        assert_eq!((left.wish, left.stopped_by), (Wish::Unknown, None));
        // They want it.
        assert!(matches!(bench.go_on("p"), End::Published(ref sent) if sent.len() == 2));
        bench.assert_finished("p");
        assert_eq!(bench.gateway.charged(), TWO_PARTS_COST);
    }
}

// --- as it comes to another device --------------------------------------------

const ID: &str = "0b0e8c1e-7a55-4f0c-9d6e-2a1f3c4d5e6f";

fn is_sound(conn: &rusqlite::Connection) -> bool {
    let publication = publications::get(conn, ID).unwrap().unwrap();
    super::is_sound(conn, &publication).unwrap_or(false)
}

#[test]
fn a_publication_that_ended_anywhere_is_one_that_the_app_wrote() {
    let mut is_given_up_with_a_gap = false;
    for content in [Content::Public, Content::HashOnly, sealed_to_reader()] {
        for write in 0.. {
            let bench = Bench::new();
            bench.confirm(ID, &two_parts(&bench, &content));
            fault::at(Fault::EndAfter, write);
            bench.publish(ID);
            if fault::none() || bench.publication(ID).is_none() {
                assert!(write > 5, "only {write} writes");
                break;
            }
            let conn = bench.db.get().unwrap();
            assert!(is_sound(&conn), "{content:?} at {write}");
            publications::give_up(&conn, ID).unwrap();
            if let Some(waited_for) = publications::parts(&conn, ID).unwrap().first() {
                assert!(is_sound(&conn), "{content:?} given up at {write}");
                is_given_up_with_a_gap |= waited_for.position > 0;
            }
        }
    }
    assert!(is_given_up_with_a_gap);
}

#[test]
fn a_publication_that_the_app_did_not_write_is_told_apart() {
    // The first record is written and signed, and not sent.
    let (bench, part) = (0..)
        .find_map(|write| {
            let bench = Bench::new();
            bench.confirm(ID, &two_parts(&bench, &Content::Public));
            fault::at(Fault::EndAfter, write);
            assert!(matches!(bench.publish(ID), End::Cut));
            let part = publications::parts(&bench.db.get().unwrap(), ID)
                .unwrap()
                .remove(0);
            part.record_cbor.is_some().then_some((bench, part))
        })
        .unwrap();
    let mut conn = bench.db.get().unwrap();
    let mut is_sound_with = |change: &dyn Fn(&rusqlite::Connection) -> rusqlite::Result<()>| {
        let tx = conn.transaction().unwrap();
        change(&tx).unwrap();
        is_sound(&tx)
    };
    assert!(is_sound_with(&|_| Ok(())));
    for sql in [
        "UPDATE publish_part SET what = 'another' WHERE position = 0",
        "UPDATE publish_part SET merkle_leaves = zeroblob(64) WHERE position = 0",
        "UPDATE publish_part SET merkle_leaves = NULL WHERE position = 0",
        "UPDATE publish_part SET plan_json = \
           replace(plan_json, '\"signed_by\":\"', '\"signed_by\":\"00') WHERE position = 0",
        "UPDATE publication SET author = 'another'",
        "UPDATE publish_file SET uri = 'ar://another' WHERE position = 0 AND file_index = 0",
        "UPDATE publish_file SET enc_json = '{}' WHERE position = 1",
        "DELETE FROM publish_file WHERE position = 1",
        "INSERT INTO publish_file (publication_id, position, file_index) \
           SELECT id, 1, 1 FROM publication",
        "DELETE FROM publish_part",
    ] {
        assert!(!is_sound_with(&|conn| conn.execute_batch(sql)), "{sql}");
    }

    let written = part.record_cbor.unwrap();
    let is_sound_with_record = |change: &dyn Fn(&mut PoeRecord)| {
        let mut record = read(&written);
        change(&mut record);
        let cbor = super::record::encoded(&record).unwrap();
        let sha256 = super::record::hex_sha256(&cbor);
        is_sound_with(&|conn| publications::set_record(conn, ID, 0, &cbor, &sha256).map(drop))
    };
    let mut is_sound_with_record = is_sound_with_record;
    assert!(is_sound_with_record(&|_| {}));
    assert!(!is_sound_with_record(&|record| record.sigs = None));
    assert!(!is_sound_with_record(&|record| {
        // With a signature that is not of this record any more.
        record.supersedes = Some(vec![1; 32]);
    }));
    // One that is not what was written is never sent, and does no harm.
    assert!(is_sound_with(&|conn| {
        publications::set_record(conn, ID, 0, b"damaged", "its digest").map(drop)
    }));
}

#[test]
fn an_id_that_is_a_path_is_none() {
    let bench = Bench::new();
    for id in ["../../p", "p", &ID.to_uppercase()] {
        bench.confirm(
            id,
            &one(bench.plan(Content::HashOnly, &[&id.replace('/', "-")])),
        );
        let publication = bench.publication(id).unwrap();
        let conn = bench.db.get().unwrap();
        assert!(!super::is_sound(&conn, &publication).unwrap(), "{id}");
    }
}

// --- what else can be wrong --------------------------------------------------

#[test]
fn a_record_that_is_damaged_here_is_never_sent() {
    for was_sent in [false, true] {
        let bench = Bench::new();
        bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
        // Before it is sent, and after that without an answer.
        fault::at(Fault::EndAfter, if was_sent { 1 } else { 0 });
        assert!(matches!(bench.publish("p"), End::Cut));
        let conn = bench.db.get().unwrap();
        let damage = "UPDATE publish_part SET record_cbor = X'A0'";
        conn.execute(damage, []).unwrap();
        let end = if was_sent {
            bench.ask("p")
        } else {
            bench.go_on("p")
        };
        if was_sent {
            assert!(
                matches!(end, End::Failed(IpcErrorCode::RecordDamaged)),
                "{end:?}"
            );
            assert_eq!(bench.stopped_by("p").as_deref(), Some("record-damaged"));
            assert!(!bench.is_asking("p"), "it would never end");
            assert_eq!(bench.gateway.records(), []);
        } else {
            assert!(matches!(end, End::Published(_)), "{end:?}");
            bench.assert_finished("p");
        }
    }
}

#[test]
fn an_answer_about_another_record_does_not_change_that_one() {
    let bench = Bench::new();
    let theirs = crate::fixtures::sent("poe_0", "confirmed");
    crate::db::sent::insert(&bench.db.get().unwrap(), &theirs).unwrap();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    let end = bench.publish("p");
    assert!(
        matches!(end, End::Failed(IpcErrorCode::PublishRejected)),
        "{end:?}"
    );
    assert_eq!(bench.sent(), [theirs]);
    // Nobody can say what became of this one.
    let parts = publications::parts(&bench.db.get().unwrap(), "p").unwrap();
    assert!(parts[0].may_be_published);
}

/// Restored from its seed, an identity has another id than before.
#[test]
fn an_identity_is_known_by_its_key() {
    let bench = Bench::new();
    let signed = PartPlan {
        signed_by: Some(crate::fixtures::identity(SEED).ed25519_pub),
        ..bench.plan(Content::HashOnly, &["one"])
    };
    bench.confirm("p", &one(signed));
    let conn = bench.db.get().unwrap();
    conn.execute("UPDATE identity_meta SET id = 'another'", [])
        .unwrap();
    assert!(matches!(bench.publish("p"), End::Published(_)));
    assert_eq!(bench.sent()[0].identity_id.as_deref(), Some("another"));
}

#[test]
fn nothing_is_paid_for_when_nobody_can_sign_the_record() {
    let bench = Bench::new();
    let signed = PartPlan {
        signed_by: Some("ab".repeat(32)),
        ..bench.plan(Content::Public, &["one"])
    };
    bench.confirm("p", &one(signed));
    let end = bench.publish("p");
    assert!(matches!(end, End::Failed(IpcErrorCode::NoVault)), "{end:?}");
    assert_eq!(bench.gateway.charged(), 0);
}

#[test]
fn an_identity_that_is_removed_meanwhile_does_not_lose_the_record() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(Content::HashOnly, &["one"])));
    bench
        .db
        .get()
        .unwrap()
        .execute("DELETE FROM identity_meta", [])
        .unwrap();
    assert!(matches!(bench.publish("p"), End::Published(_)));
    assert_eq!(bench.sent()[0].identity_id, None);
    assert_eq!(bench.sent()[0].provider_id.as_deref(), Some("g"));
}

#[test]
fn only_the_copies_that_are_still_needed_are_kept() {
    let bench = Bench::new();
    bench.confirm("p", &one(bench.plan(sealed_to_reader(), &["one", "two"])));
    fault::at(Fault::EndAfter, 0);
    assert!(matches!(bench.publish("p"), End::Cut));
    let needed = bench.quarantine.path_for("p", 0, 0);
    let left = bench.quarantine.path_for("gone", 0, 0);
    let being_written = bench.quarantine.path_for("other", 0, 0);
    for copy in [&left, &being_written] {
        std::fs::write(copy, b"x").unwrap();
    }
    let job = bench.running.begin("other", || Ok::<_, ()>(())).unwrap();
    bench.sweep();
    drop(job);
    assert!(needed.exists() && being_written.exists());
    assert!(!left.exists());
}

#[test]
fn a_copy_that_is_sealed_anew_meanwhile_is_not_removed() {
    let bench = Bench::new();
    let copy = bench.quarantine.path_for("p", 0, 0);
    std::fs::write(&copy, b"damaged").unwrap();
    let (tell, begun) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        bench.quarantine.remove_unused(&bench.running, |id| {
            // The user continues it right after it was found that nobody needs the copy.
            let (tell, bench, copy) = (tell.clone(), &bench, &copy);
            assert_eq!(id, "p");
            scope.spawn(move || {
                tell.send(()).unwrap();
                let job = bench.running.begin("p", || Ok::<_, ()>(())).unwrap();
                std::fs::write(copy, b"sealed anew").unwrap();
                drop(job);
            });
            begun.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            Ok(Vec::new())
        });
    });
    assert_eq!(std::fs::read(&copy).unwrap(), b"sealed anew");
}
