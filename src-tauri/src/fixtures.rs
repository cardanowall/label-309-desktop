//! Records for tests, as a gateway's feed serves them: real canonical CBOR, real
//! seals, and real signatures, so what reads them is exercised as it is.

use std::collections::BTreeMap;

use base64::Engine;
use cardanowall::cbor::{encode_canonical_cbor, CborValue};
use cardanowall::cose::{cose_sign1_label309_build, CoseHeader, Label309Signer};
use cardanowall::hash::{blake2b256, sha256};
use std::io::{BufRead as _, Read as _, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use cardanowall::poe_standard::{
    encode_poe_record, encode_record_body_for_signing, EncScheme1, EncodeRecordOptions,
    EncryptionEnvelope, ItemEntry, PassphraseBlock, PoeRecord, SigEntry, Slot,
};
use cardanowall::sealed_poe::{
    ecies_sealed_poe_wrap, SealedEnvelope, SealedKem, SealedSlots, WrapArgs,
};
use cardanowall::seed_derive::{
    derive_ed25519_keypair, derive_mlkem768x25519_keypair, derive_x25519_keypair,
};
use cardanowall::verifier::fetch::{
    FetchTransport, OutboundError, TransportAnswer, TransportRequest,
};
use rusqlite::Connection;
use tempfile::TempDir;
use uuid::Uuid;

use crate::db::drafts::{DraftKind, DraftMerkleBatch, DraftMode, DraftPayload};
use crate::db::feeds::{self, Shown};
use crate::db::models::{Contact, DraftRow, Provider, SentRow};
use crate::db::publications::{NewPart, Publication, Wish};
use crate::db::records::{self, RecordKey, RecordResource};
use crate::db::Database;
use crate::network::DeploymentNetwork;
use crate::provider::dto::HealthSnapshot;
use crate::publish::plan::Kem;
use crate::vault::contents::PublicIdentity;
use crate::vault::format_iso8601;
use crate::vault::projection::{IdentityProjection, PublicKeys};

/// When the block at height 0 was made.
const GENESIS: i64 = 1_700_000_000;
/// Between two blocks.
const BLOCK_SECONDS: i64 = 20;

/// Both databases, new. The folder goes away with the `TempDir`.
pub fn database() -> (TempDir, Database) {
    let dir = TempDir::new().expect("temp dir");
    let db = Database::open(dir.path()).expect("open the database");
    (dir, db)
}

/// Wait until nobody has the database in `file` open, before that is changed by hand. The
/// pool of a `Database` that is gone may close a connection a moment later, in a thread of
/// its own. While one is open, SQLite goes by what it remembers of the file, and Windows does
/// not delete it.
pub fn wait_until_closed(file: &Path) {
    let conn = Connection::open(file).unwrap();
    let give_up_at = Instant::now() + Duration::from_secs(10);
    // The write-ahead log can only be left by who has the file alone.
    let is_alone = || {
        conn.pragma_update_and_check(None, "journal_mode", "DELETE", |row| {
            row.get::<_, String>(0)
        })
        .is_ok_and(|mode| mode == "delete")
    };
    while !is_alone() {
        assert!(Instant::now() < give_up_at, "it is still open");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Give the file at `path` a length that takes no room on the disk, but all of it in memory.
pub fn stretch(path: &Path, len: u64) {
    // Windows has to be told that a file may have holes.
    if cfg!(windows) {
        let mut tell = std::process::Command::new("fsutil");
        let told = tell.args(["sparse", "setflag"]).arg(path).status();
        assert!(told.unwrap().success());
    }
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_len(len).unwrap();
}

/// When the block at `height` was made (unix seconds).
pub fn block_time(height: u64) -> i64 {
    GENESIS + BLOCK_SECONDS * i64::try_from(height).unwrap()
}

/// A transaction hash of its own for each `n`.
pub fn tx(n: u32) -> String {
    cardanowall::hex::encode(&sha256(&n.to_be_bytes()))
}

/// The signing key of the identity with `seed`, in hex.
pub fn signer(seed: [u8; 32]) -> String {
    cardanowall::hex::encode(&derive_ed25519_keypair(&seed).expect("ed25519").public_key)
}

/// A contact called `label` whose signing key is that of the identity with `seed`, and who
/// has an address of either kind.
pub fn contact(seed: [u8; 32], label: &str) -> Contact {
    let key = signer(seed);
    Contact {
        fingerprint: key.clone(),
        x25519_recipient: Some(format!("age1{key}")),
        xwing_recipient: Some(format!("age1pqc1{key}")),
        ed25519_pub: key,
        label: label.to_string(),
        verified_via: None,
        verified_at: None,
        notes: None,
        added_at: 1,
    }
}

/// The public side of an identity with `seed`, as the vault gives it.
pub fn identity(seed: [u8; 32]) -> IdentityProjection {
    PublicIdentity {
        id: Uuid::from_bytes(sha256(&seed)[..16].try_into().unwrap()),
        keys: PublicKeys::of_seed(&seed).unwrap(),
        archived: false,
        created_at: "2026-06-13T00:00:00Z".to_string(),
    }
    .projection()
    .expect("project the identity")
}

/// What a gateway on `network` says about its health.
pub fn health(network: DeploymentNetwork) -> HealthSnapshot {
    HealthSnapshot {
        status: "ok".to_string(),
        version: None,
        network: Some(network.as_str().to_string()),
        cardano_tip_height: None,
        cardano_tip_age_seconds: None,
        db_ok: true,
        checked_at: "1".to_string(),
    }
}

/// A server on this machine that answers every request with `status` and `body`, and
/// its address. It is there until the test ends.
pub fn answering(status: u16, body: String) -> String {
    answering_to(move |_| (status, body.clone()))
}

/// The same, with a status and a body for the head of each request, line by line.
pub fn answering_to(answer: impl Fn(&[String]) -> (u16, String) + Send + 'static) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            let mut request = std::io::BufReader::new(stream.try_clone().expect("clone"));
            let head: Vec<String> = request
                .by_ref()
                .lines()
                .map_while(Result::ok)
                .take_while(|line| !line.is_empty())
                .collect();
            // What nobody has read would take the answer away with it.
            let body_length = head.iter().find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                (name.eq_ignore_ascii_case("content-length")).then(|| value.parse().ok())?
            });
            let mut body = request.take(body_length.unwrap_or(0));
            std::io::copy(&mut body, &mut std::io::sink()).expect("read the body");
            let (status, body) = answer(&head);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    address
}

/// A connection to a gateway on the production network.
pub fn provider(id: &str, active: bool) -> Provider {
    Provider {
        id: id.to_string(),
        label: format!("Provider {id}"),
        base_url: "https://gateway.example".to_string(),
        api_key_ref: None,
        account: None,
        capabilities_json: None,
        health_json: serde_json::to_string(&health(DeploymentNetwork::Mainnet)).ok(),
        is_active: active,
        created_at: 1,
    }
}

/// A publication from this device that has got as far as `status`.
pub fn sent(poe_id: &str, status: &str) -> SentRow {
    SentRow {
        poe_id: poe_id.to_string(),
        network: DeploymentNetwork::Mainnet,
        tx_hash: None,
        provider_id: None,
        identity_id: None,
        status: status.to_string(),
        scheme: crate::db::sent::scheme::OPEN,
        signed: false,
        item_count: 1,
        recipients_json: None,
        cost_usd_micros: None,
        balance_after: None,
        created_at: 1,
        confirmed_at: None,
        failure_code: None,
        record_cbor: None,
        record_sha256: crate::publish::record::hex_sha256(poe_id.as_bytes()),
        supersedes_tx: None,
        chain_verified: None,
        chain_verified_at: None,
        chain_mismatch: None,
    }
}

/// A draft of a record without anything in it yet.
pub fn draft(id: &str) -> DraftRow {
    DraftRow {
        id: id.to_string(),
        kind: DraftKind::Public,
        payload: DraftPayload {
            files: Vec::new(),
            merkle: DraftMerkleBatch {
                is_on: false,
                hash_each_line: false,
                upload_manifest: true,
                files: Vec::new(),
            },
            mode: DraftMode::Public,
            seal_to_self: false,
            recipients: Vec::new(),
            scheme_preference: Kem::Mlkem768X25519,
            sign: false,
            author: None,
            supersedes_tx: None,
        },
        merkle_text: String::new(),
        updated_at: 1,
    }
}

/// What the user confirmed on the gateway `provider_id`, with nothing done yet.
pub fn publication(id: &str, provider_id: &str) -> Publication {
    Publication {
        id: id.to_string(),
        draft_id: None,
        author: "ab".repeat(32),
        provider_id: provider_id.to_string(),
        provider_fingerprint: format!("account of {provider_id}"),
        network: DeploymentNetwork::Mainnet,
        budget_usd_micros: 0,
        wish: Wish::Publish,
        stopped_by: None,
        created_at: 1,
    }
}

/// A part of a publication with `files` files. What it publishes says nothing: only the
/// tables are looked at.
pub fn part(files: u32) -> NewPart {
    NewPart {
        what: Uuid::new_v4().to_string(),
        plan_json: "{}".to_string(),
        price_json: "{}".to_string(),
        merkle_leaves: None,
        files,
    }
}

/// An item with a content hash by both algorithms and a well-formed address.
fn item(content: &[u8], enc: Option<EncryptionEnvelope>) -> ItemEntry {
    let address = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha256(content));
    ItemEntry {
        hashes: hashes(content).into_iter().collect(),
        uris: Some(vec![format!("ar://{address}")]),
        enc,
    }
}

fn hashes(content: &[u8]) -> BTreeMap<String, Vec<u8>> {
    [
        ("sha2-256".to_string(), sha256(content).to_vec()),
        ("blake2b-256".to_string(), blake2b256(content).to_vec()),
    ]
    .into()
}

/// A record in the making.
#[derive(Clone)]
pub struct Fixture(pub PoeRecord);

impl Fixture {
    /// A record of `content` that anyone can read.
    pub fn open(content: &[u8]) -> Self {
        Self::of(vec![item(content, None)])
    }

    /// A record of `content` sealed to the identities with these seeds.
    pub fn sealed(content: &[u8], recipients: &[[u8; 32]]) -> Self {
        Self::sealed_with(content, SealedKem::X25519, recipients)
    }

    /// The same, by the key algorithm `kem`.
    pub fn sealed_with(content: &[u8], kem: SealedKem, recipients: &[[u8; 32]]) -> Self {
        let keys: Vec<Vec<u8>> = recipients
            .iter()
            .map(|seed| match kem {
                SealedKem::X25519 => derive_x25519_keypair(seed).unwrap().public_key.to_vec(),
                SealedKem::Mlkem768X25519 => derive_mlkem768x25519_keypair(seed)
                    .unwrap()
                    .public_key
                    .to_vec(),
            })
            .collect();
        let sealed = ecies_sealed_poe_wrap(WrapArgs {
            plaintext: content,
            hashes: &hashes(content),
            recipient_public_keys: &keys,
            kem,
        })
        .expect("seal");
        Self::of(vec![item(content, Some(envelope(&sealed.envelope)))])
    }

    /// A record of `content` sealed by a key algorithm this version does not know.
    pub fn sealed_with_an_unknown_kem(content: &[u8]) -> Self {
        let enc = EncryptionEnvelope::Scheme1(EncScheme1 {
            scheme: 1,
            aead: "chacha20-poly1305-stream64k".to_string(),
            nonce: vec![0; 24],
            kem: Some("mlkem1024x25519".to_string()),
            slots: Some(vec![Slot {
                epk: None,
                kem_ct: Some(vec![7; 32]),
                wrap: Some(vec![9; 48]),
            }]),
            slots_mac: Some(vec![0; 32]),
            passphrase: None,
        });
        Self::of(vec![item(content, Some(enc))])
    }

    /// A record of `content` that a passphrase opens. It looks sealed, and nothing opens it.
    pub fn sealed_with_a_passphrase(content: &[u8]) -> Self {
        let enc = EncryptionEnvelope::Scheme1(EncScheme1 {
            scheme: 1,
            aead: "chacha20-poly1305-stream64k".to_string(),
            nonce: vec![0; 24],
            kem: None,
            slots: None,
            slots_mac: None,
            passphrase: Some(PassphraseBlock {
                alg: "argon2id".to_string(),
                salt: vec![5; 16],
                params: vec![
                    ("m".to_string(), 65_536),
                    ("p".to_string(), 1),
                    ("t".to_string(), 3),
                ],
            }),
        });
        Self::of(vec![item(content, Some(enc))])
    }

    fn of(items: Vec<ItemEntry>) -> Self {
        Self(PoeRecord {
            v: 1,
            items: Some(items),
            ..PoeRecord::default()
        })
    }

    /// One record with the items of both.
    pub fn and(mut self, other: Self) -> Self {
        let items = self.0.items.get_or_insert_default();
        items.extend(other.0.items.unwrap_or_default());
        self
    }

    /// The record says that it replaces the one in `tx_hash`.
    pub fn replacing(mut self, tx_hash: &str) -> Self {
        self.0.supersedes = Some(cardanowall::hex::decode(tx_hash).expect("a hash in hex"));
        self
    }

    /// Add the signature of the identity with `seed`. The last step: the signature
    /// covers everything else.
    pub fn signed_by(mut self, seed: [u8; 32]) -> Self {
        let mut signatures = self.0.sigs.take().unwrap_or_default();
        let key = derive_ed25519_keypair(&seed).expect("ed25519");
        let body = encode_record_body_for_signing(&self.0, &EncodeRecordOptions::default())
            .expect("the signed part");
        let protected = CoseHeader::new()
            .with_int(1, CborValue::int(-8))
            .with_int(4, CborValue::bytes(key.public_key.to_vec()));
        signatures.push(SigEntry {
            cose_sign1: cose_sign1_label309_build(
                &protected,
                &CoseHeader::new(),
                &body,
                Label309Signer::Seed(&key.secret_key),
            )
            .expect("sign"),
            cose_key: None,
        });
        self.0.sigs = Some(signatures);
        self
    }

    /// The record's bytes.
    pub fn cbor(&self) -> Vec<u8> {
        encode_poe_record(&self.0, &EncodeRecordOptions::default()).expect("encode")
    }

    /// The feed row of the record in `tx_hash`, in the block at `height`.
    ///
    /// What the row says about the record itself is wrong on purpose: the app works
    /// that out from the bytes.
    pub fn row(&self, tx_hash: &str, height: u64) -> RecordResource {
        row_of(&self.cbor(), tx_hash, height)
    }
}

/// The record in `tx_hash` as it is shown now.
pub fn key_of(conn: &rusqlite::Connection, shown: Shown, tx_hash: &str) -> RecordKey {
    let record = crate::db::records::get(conn, shown, tx_hash).unwrap();
    RecordKey {
        tx_hash: tx_hash.to_string(),
        sha256: record.expect("stored").sha256,
    }
}

/// The feed row of `cbor`, which may be anything.
pub fn row_of(cbor: &[u8], tx_hash: &str, height: u64) -> RecordResource {
    RecordResource {
        tx_hash: Some(tx_hash.to_string()),
        id: None,
        status: Some("confirmed".to_string()),
        block_height: Some(height),
        block_time: Some(format_iso8601(u64::try_from(block_time(height)).unwrap())),
        num_confirmations: 999,
        scheme: 9,
        item_count: 99,
        signer_ed25519: Some("a".repeat(64)),
        metadata_cbor_base64: base64::engine::general_purpose::STANDARD.encode(cbor),
        conformance_profile: None,
        account_id: None,
    }
}

fn envelope(sealed: &SealedEnvelope) -> EncryptionEnvelope {
    let slots = match &sealed.slots {
        SealedSlots::X25519(slots) => slots
            .iter()
            .map(|slot| Slot {
                epk: Some(slot.epk.clone()),
                kem_ct: None,
                wrap: Some(slot.wrap.clone()),
            })
            .collect(),
        SealedSlots::Mlkem768X25519(slots) => slots
            .iter()
            .map(|slot| Slot {
                epk: None,
                kem_ct: Some(slot.kem_ct.clone()),
                wrap: Some(slot.wrap.clone()),
            })
            .collect(),
    };
    EncryptionEnvelope::Scheme1(EncScheme1 {
        scheme: u64::try_from(sealed.scheme).unwrap(),
        aead: sealed.aead.clone(),
        nonce: sealed.nonce.clone(),
        kem: Some(sealed.kem.clone()),
        slots: Some(slots),
        slots_mac: Some(sealed.slots_mac.clone()),
        passphrase: None,
    })
}

/// The address of the gateway that [`take`] reads from.
pub const GATEWAY: &str = "https://gateway.test";

/// Take `rows` in as a page of a mainnet gateway's feed.
pub fn take(db: &Database, rows: &[RecordResource]) -> records::PageOutcome {
    take_from(db, GATEWAY, DeploymentNetwork::Mainnet, rows)
}

/// Take `rows` in as a page of the feed at `base_url`.
pub fn take_from(
    db: &Database,
    base_url: &str,
    network: DeploymentNetwork,
    rows: &[RecordResource],
) -> records::PageOutcome {
    records::take_page(db, rows, base_url, network).expect("take the page in")
}

/// What is shown while the gateway that [`take`] reads from is the active one.
pub fn shown(conn: &rusqlite::Connection) -> Shown {
    shown_from(conn, GATEWAY, DeploymentNetwork::Mainnet)
}

/// What is shown while the gateway at `base_url` is the active one.
pub fn shown_from(
    conn: &rusqlite::Connection,
    base_url: &str,
    network: DeploymentNetwork,
) -> Shown {
    let feed = feeds::get(conn, base_url, network).expect("read the feed");
    Shown {
        network: Some(network),
        feed_id: feed.map(|feed| feed.id),
    }
}

/// A chain with one transaction that carries a record, and an explorer that knows it.
pub struct Chain {
    /// The hash of the transaction.
    pub tx_hash: String,
    tx: Vec<u8>,
    /// How many blocks deep it is.
    pub depth: u64,
}

/// When the block with the transaction of a [`Chain`] was made (unix seconds).
pub const CHAIN_TIME: u64 = 1_700_000_000;

impl Chain {
    /// The chain that has the bytes `cbor` as a record.
    pub fn with(cbor: &[u8], depth: u64) -> Self {
        let chunks = cbor
            .chunks(64)
            .map(|chunk| CborValue::bytes(chunk.to_vec()));
        Self::with_metadata(
            vec![(CborValue::Unsigned(309), CborValue::Array(chunks.collect()))],
            depth,
        )
    }

    /// The chain whose transaction has this metadata.
    pub fn with_metadata(metadata: Vec<(CborValue, CborValue)>, depth: u64) -> Self {
        let encoded = |value| encode_canonical_cbor(&value).unwrap();
        let aux = encoded(CborValue::Map(metadata));
        let body = encoded(CborValue::Map(vec![(
            CborValue::Unsigned(7),
            CborValue::bytes(blake2b256(&aux).to_vec()),
        )]));
        Self {
            tx_hash: cardanowall::hex::encode(&blake2b256(&body)),
            // The body and the auxiliary data as they were hashed, no witnesses, and valid.
            tx: [&[0x84], &body[..], &[0xa0, 0xf5], &aux].concat(),
            depth,
        }
    }
}

impl FetchTransport for Chain {
    fn fetch(&self, url: &str, _: &TransportRequest<'_>) -> Result<TransportAnswer, OutboundError> {
        let of = self.tx_hash.as_str();
        let answer = if url.ends_with("/tx_cbor") {
            let tx = cardanowall::hex::encode(&self.tx);
            format!(r#"[{{"tx_hash":"{of}","cbor":"{tx}"}}]"#)
        } else if url.ends_with("/tx_info") {
            format!(
                r#"[{{"tx_hash":"{of}","tx_timestamp":{CHAIN_TIME},"absolute_slot":5,"block_height":100}}]"#
            )
        } else if url.ends_with("/tip") {
            format!(r#"[{{"block_height":{}}}]"#, 99 + self.depth)
        } else {
            return Ok(TransportAnswer::new(404, Vec::new()));
        };
        Ok(TransportAnswer::new(200, answer.into_bytes()))
    }
}
