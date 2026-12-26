//! What the app may say after a run of the public verifier.

use cardanowall::poe_standard::{
    encode_poe_record, encode_record_body_for_signing, EncodeRecordOptions, ItemEntry,
    MerkleCommit, PoeRecord, SigEntry,
};
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use cardanowall::cbor::CborValue;
use cardanowall::hash::sha256;
use cardanowall::verifier::fetch::{
    FetchTransport, OutboundError, TransportAnswer, TransportRequest,
};

use super::answer::{
    ContentKindDto, ContentStateDto, SignedDto, VerifyReasonDto, VerifyVerdictDto,
};
use super::certificate::{
    check_over, CertificateReasonDto, CertificateStateDto, MAX_CERTIFICATE_BYTES,
};
use super::{verify_offline, verify_over, CertificateAnswerDto, VerifyAnswerDto};
use crate::db::models::DbRecord;
use crate::fixtures::Chain;
use crate::ipc::error::IpcErrorCode;
use crate::network::DeploymentNetwork;
use crate::open::{MAX_FILE_BYTES, MAX_IN_MEMORY_BYTES};
use crate::watch::{Phase, Step, Watch};

const FINAL_DEPTH: u64 = 1000;
const FILE: &[u8] = b"an open file";
const IPFS_CID: &str = "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi";

fn txid(letter: char) -> String {
    letter.to_string().repeat(43)
}

/// What a storage gateway answers with.
enum Blob {
    Bytes(Vec<u8>),
    /// As many zeros, and whether their number is announced.
    Zeros(u64, bool),
}

/// The network: a storage that holds the given blobs, and an explorer of a chain.
struct Network {
    blobs: Vec<(char, Blob)>,
    chain: Chain,
}

impl Network {
    /// A network whose chain has `record`, `depth` blocks deep.
    fn with(record: &PoeRecord, depth: u64, blobs: Vec<(char, Blob)>) -> Self {
        let body = encode_poe_record(record, &EncodeRecordOptions::default()).unwrap();
        let chain = Chain::with(&body, depth);
        Self { blobs, chain }
    }

    /// Check the record as the app does, and collect how far it said it was.
    fn check(&self) -> (VerifyAnswerDto, Vec<Step>) {
        let steps = RefCell::new(Vec::new());
        let on_step = |step| steps.borrow_mut().push(step);
        let watch = Watch::new(&|| true, &on_step);
        let answer = verify_over(
            self,
            &self.chain.tx_hash,
            DeploymentNetwork::Mainnet,
            &watch,
        );
        (answer.unwrap(), steps.into_inner())
    }
}

impl FetchTransport for Network {
    fn fetch(
        &self,
        url: &str,
        request: &TransportRequest<'_>,
    ) -> Result<TransportAnswer, OutboundError> {
        let blob = self.blobs.iter().find(|(of, _)| url.contains(&txid(*of)));
        Ok(match blob {
            Some((_, Blob::Bytes(bytes))) => TransportAnswer::new(200, bytes.clone()),
            Some((_, Blob::Zeros(len, is_announced))) => TransportAnswer {
                content_length: is_announced.then_some(*len),
                body: Box::new(std::io::repeat(0).take(*len)),
                ..TransportAnswer::new(200, Vec::new())
            },
            None => return self.chain.fetch(url, request),
        })
    }
}

fn file(content: &[u8], copy: Option<char>) -> ItemEntry {
    ItemEntry {
        hashes: vec![("sha2-256".to_string(), sha256(content).to_vec())],
        uris: copy.map(|letter| vec![format!("ar://{}", txid(letter))]),
        enc: None,
    }
}

fn sealed() -> ItemEntry {
    crate::open::tests::sealed_item(&[7; 32], b"a secret").0
}

fn list(copy: Option<char>) -> MerkleCommit {
    MerkleCommit {
        alg: "rfc9162-sha256".to_string(),
        root: vec![3; 32],
        leaf_count: 2,
        uris: copy.map(|letter| vec![format!("ar://{}", txid(letter))]),
    }
}

fn record(items: Vec<ItemEntry>, merkle: Vec<MerkleCommit>) -> PoeRecord {
    PoeRecord {
        v: 1,
        items: Some(items).filter(|i| !i.is_empty()),
        merkle: Some(merkle).filter(|m| !m.is_empty()),
        supersedes: None,
        sigs: None,
        crit: None,
        extensions: Vec::new(),
    }
}

/// The answer to `record`, which lies `depth` blocks deep, with these blobs stored.
fn online(record: &PoeRecord, depth: u64, blobs: Vec<(char, Blob)>) -> VerifyAnswerDto {
    Network::with(record, depth, blobs).check().0
}

fn row(confirmations: i64) -> DbRecord {
    DbRecord {
        mirror_seq: 1,
        tx_hash: "ab".repeat(32),
        network: DeploymentNetwork::Mainnet,
        block_height: 5,
        block_time: 1_700_000_000,
        num_confirmations: confirmations,
        kinds: 1,
        item_count: 1,
        slot_count: 0,
        kem: None,
        signer_ed25519: None,
        supersedes_tx: None,
        sha256: "cd".repeat(32),
    }
}

fn offline(record: &PoeRecord, confirmations: i64) -> VerifyAnswerDto {
    let body = encode_poe_record(record, &EncodeRecordOptions::default()).unwrap();
    verify_offline(&row(confirmations), &body).unwrap()
}

fn states(answer: &VerifyAnswerDto) -> Vec<ContentStateDto> {
    answer.contents.iter().map(|c| c.state).collect()
}

#[test]
fn every_file_of_a_mixed_record_gets_its_own_answer() {
    let record = record(
        vec![file(FILE, Some('b')), sealed(), file(b"x", None)],
        vec![],
    );
    let answer = online(&record, FINAL_DEPTH, vec![('b', Blob::Bytes(FILE.into()))]);
    assert_eq!(answer.verdict, VerifyVerdictDto::Valid);
    assert_eq!(
        states(&answer),
        [
            ContentStateDto::Matches,
            ContentStateDto::Sealed,
            ContentStateDto::NoCopy
        ]
    );
    let indexes: Vec<_> = answer.contents.iter().map(|c| c.index).collect();
    assert_eq!(indexes, [0, 1, 2]);
    // The hashes to compare a file of one's own with.
    let [hash] = &answer.contents[2].hashes[..] else {
        panic!("the file was given one hash")
    };
    assert_eq!(hash.alg, "sha2-256");
    assert_eq!(hash.digest_hex, cardanowall::hex::encode(&sha256(b"x")));
}

#[test]
fn an_offline_check_says_so_only_where_a_copy_exists() {
    let record = record(
        vec![file(FILE, Some('b')), sealed(), file(b"x", None)],
        vec![list(Some('c')), list(None)],
    );
    let answer = offline(&record, FINAL_DEPTH as i64);
    assert_eq!(answer.verdict, VerifyVerdictDto::Valid);
    assert!(!answer.online);
    assert_eq!(
        states(&answer),
        [
            ContentStateDto::Offline,
            ContentStateDto::Sealed,
            ContentStateDto::NoCopy,
            ContentStateDto::Offline,
            ContentStateDto::NoCopy,
        ]
    );
    assert_eq!(answer.contents[3].kind, ContentKindDto::List);
    assert_eq!(answer.contents[3].index, 0);
}

#[test]
fn a_copy_that_could_not_be_compared_is_told_apart_by_its_cause() {
    let record = record(
        vec![
            file(FILE, Some('b')),
            file(b"gone", Some('c')),
            file(b"big", Some('d')),
            file(b"other", Some('e')),
            ItemEntry {
                uris: Some(vec![format!("ipfs://{IPFS_CID}")]),
                ..file(b"elsewhere", None)
            },
        ],
        vec![],
    );
    let blobs = vec![
        ('b', Blob::Bytes(FILE.into())),
        ('d', Blob::Zeros(MAX_FILE_BYTES + 1, true)),
        ('e', Blob::Bytes(b"not that".into())),
    ];
    let answer = online(&record, FINAL_DEPTH, blobs);
    assert_eq!(
        states(&answer),
        [
            ContentStateDto::Matches,
            ContentStateDto::Unavailable,
            ContentStateDto::TooLarge,
            ContentStateDto::WrongCopy,
            ContentStateDto::OtherStorage,
        ]
    );
    assert_eq!(answer.verdict, VerifyVerdictDto::Unverifiable);
    assert_eq!(answer.reason, Some(VerifyReasonDto::ContentUnavailable));
    // Every finding says which of the files it is about.
    for n in 1..5 {
        let place = format!("items.{n}");
        assert!(
            answer.issues.iter().any(|i| i.path.starts_with(&place)),
            "{place}"
        );
    }
}

#[test]
fn a_file_larger_than_memory_should_hold_is_compared_and_its_progress_told() {
    let len = MAX_IN_MEMORY_BYTES as u64 + 5;
    let mut hasher = cardanowall::hash::DualHasher::new();
    let piece = vec![0; 1 << 20];
    let mut left = len as usize;
    while left > 0 {
        let now = left.min(piece.len());
        hasher.update(&piece[..now]);
        left -= now;
    }
    let item = ItemEntry {
        hashes: vec![("sha2-256".to_string(), hasher.finish().sha256.to_vec())],
        ..file(b"", Some('b'))
    };
    let network = Network::with(
        &record(vec![item], vec![]),
        FINAL_DEPTH,
        vec![('b', Blob::Zeros(len, true))],
    );
    let (answer, steps) = network.check();
    assert_eq!(states(&answer), [ContentStateDto::Matches]);
    assert_eq!(answer.verdict, VerifyVerdictDto::Valid);
    let last = steps.last().unwrap();
    assert_eq!((last.phase, last.done), (Phase::Downloading, len));
    assert_eq!(last.total, Some(len));
}

#[test]
fn a_list_too_large_to_hold_is_left_and_the_rest_is_compared() {
    let too_long = MAX_IN_MEMORY_BYTES as u64 + 1;
    let record = record(
        vec![file(FILE, Some('b'))],
        vec![list(Some('c')), list(Some('d')), list(Some('e'))],
    );
    let blobs = vec![
        ('b', Blob::Bytes(FILE.into())),
        ('c', Blob::Zeros(too_long, true)),
        // It does not say so, and is found out by its bytes.
        ('d', Blob::Zeros(2 * too_long, false)),
    ];
    let answer = online(&record, FINAL_DEPTH, blobs);
    assert_eq!(
        states(&answer),
        [
            ContentStateDto::Matches,
            ContentStateDto::TooLarge,
            ContentStateDto::TooLarge,
            ContentStateDto::Unavailable,
        ]
    );
    // It was this app that did not look at them, so it cannot say that all is well.
    assert_eq!(answer.verdict, VerifyVerdictDto::Unverifiable);
    assert_eq!(answer.reason, Some(VerifyReasonDto::ContentUnavailable));
}

#[test]
fn a_list_too_large_to_hold_is_not_a_wrong_copy_because_another_one_was() {
    let too_long = MAX_IN_MEMORY_BYTES as u64 + 1;
    let [large, wrong] = [Some('c'), Some('d')].map(list);
    let both = MerkleCommit {
        uris: Some(
            [large.uris.clone(), wrong.uris]
                .into_iter()
                .flatten()
                .flatten()
                .collect(),
        ),
        ..large
    };
    let record = record(vec![file(FILE, Some('b'))], vec![both]);
    let blobs = vec![
        ('b', Blob::Bytes(FILE.into())),
        ('c', Blob::Zeros(too_long, true)),
        ('d', Blob::Bytes(b"no list".into())),
    ];
    let answer = online(&record, FINAL_DEPTH, blobs);
    assert_eq!(
        states(&answer),
        [ContentStateDto::Matches, ContentStateDto::TooLarge]
    );
    assert_eq!(answer.verdict, VerifyVerdictDto::Unverifiable);
}

#[test]
fn the_answer_tells_who_was_asked_and_who_named_the_time() {
    let record = record(vec![file(FILE, Some('b'))], vec![]);
    let blobs = vec![('b', Blob::Bytes(FILE.into()))];
    let answer = online(&record, FINAL_DEPTH, blobs);
    let [source] = &answer.chain_sources[..] else {
        panic!("{:?}", answer.chain_sources)
    };
    assert_eq!(Some(&source.block_time), answer.block_time.as_ref());
    assert_eq!(
        source.confirmations,
        answer.confirmations.unwrap().to_string()
    );
    let asked = |part: &str| {
        answer
            .requests
            .iter()
            .filter(|r| r.url.contains(part))
            .count()
    };
    assert!(asked(&source.url) > 0);
    let copy = answer.requests.iter().find(|r| r.url.contains(&txid('b')));
    let copy = copy.expect("the copy was asked for");
    assert_eq!((copy.status, copy.bytes.as_str()), (Some(200), "12"));

    let answer = offline(&record, FINAL_DEPTH as i64);
    assert!(answer.chain_sources.is_empty() && answer.requests.is_empty());
}

#[test]
fn a_check_that_was_given_up_has_no_answer() {
    let record = record(vec![file(FILE, Some('b'))], vec![]);
    let blobs = vec![('b', Blob::Zeros(1 << 30, true))];
    let network = Network::with(&record, FINAL_DEPTH, blobs);
    // At once, and in the middle of a download.
    for after in [0, 20_000_000] {
        let arrived = Cell::new(0);
        let may_continue = || arrived.get() < after;
        let on_step = |step: Step| arrived.set(step.done);
        let watch = Watch::new(&may_continue, &on_step);
        let of = network.chain.tx_hash.as_str();
        let error = verify_over(&network, of, DeploymentNetwork::Mainnet, &watch).unwrap_err();
        assert_eq!(error.code, IpcErrorCode::Cancelled);
        assert!(arrived.get() < 1 << 30);
    }
}

#[test]
fn nothing_is_final_while_the_record_is_shallow() {
    let record = record(vec![file(FILE, Some('b')), sealed()], vec![]);
    let answer = online(&record, 1, vec![('b', Blob::Bytes(FILE.into()))]);
    assert_eq!(answer.verdict, VerifyVerdictDto::Pending);
    assert_eq!(
        states(&answer),
        [ContentStateDto::NotFinal, ContentStateDto::Sealed]
    );
}

#[test]
fn a_stored_record_of_unknown_depth_is_pending() {
    let answer = offline(&record(vec![file(FILE, None)], vec![]), 0);
    assert_eq!(answer.verdict, VerifyVerdictDto::Pending);
    assert_eq!(answer.confirmations, Some(0));
    assert_eq!(answer.block_time.as_deref(), Some("1700000000"));
}

/// `record` signed by the key of `seed`, over `body` if given instead of its own.
fn signed(record: &PoeRecord, seed: &[u8; 32], body: Option<&[u8]>) -> PoeRecord {
    use cardanowall::cose::{cose_sign1_label309_build, CoseHeader, Label309Signer};
    // The registered COSE labels of `alg` and `kid`, and the identifier of EdDSA.
    const ALG: i64 = 1;
    const KID: i64 = 4;
    const EDDSA: i64 = -8;
    let keys = cardanowall::seed_derive::derive_ed25519_keypair(seed).unwrap();
    let own = encode_record_body_for_signing(record, &EncodeRecordOptions::default()).unwrap();
    let protected = CoseHeader::new()
        .with_int(ALG, CborValue::int(EDDSA))
        .with_int(KID, CborValue::bytes(keys.public_key.to_vec()));
    let cose_sign1 = cose_sign1_label309_build(
        &protected,
        &CoseHeader::new(),
        body.unwrap_or(&own),
        Label309Signer::Seed(&keys.secret_key),
    )
    .unwrap();
    let mut signed = record.clone();
    signed.sigs = Some(vec![SigEntry {
        cose_sign1,
        cose_key: None,
    }]);
    signed
}

#[test]
fn a_record_is_called_unsigned_only_if_it_carries_no_signature() {
    let plain = record(vec![file(FILE, None)], vec![]);
    let depth = FINAL_DEPTH as i64;
    assert_eq!(offline(&plain, depth).signed, Some(SignedDto::Unsigned));

    let good = signed(&plain, &[9; 32], None);
    let answer = offline(&good, depth);
    assert_eq!(answer.signed, Some(SignedDto::Signed));
    assert!(answer.signatures[0].signer_pub.is_some());
    // Signatures are not looked at before the record is final.
    assert_eq!(offline(&good, 1).signed, Some(SignedDto::NotVerified));

    let answer = offline(&signed(&plain, &[9; 32], Some(b"another record")), depth);
    assert_eq!(answer.verdict, VerifyVerdictDto::Failed);
    assert_eq!(answer.reason, Some(VerifyReasonDto::SignatureInvalid));
    assert_eq!(answer.signed, Some(SignedDto::NotVerified));
    // Nobody has proven that this key signed anything.
    assert_eq!(answer.signatures[0].signer_pub, None);
}

#[test]
fn a_broken_record_names_the_finding_that_decided() {
    let answer = verify_offline(&row(FINAL_DEPTH as i64), &[0xa0]).unwrap();
    assert_eq!(answer.verdict, VerifyVerdictDto::Failed);
    assert_eq!(answer.reason, Some(VerifyReasonDto::RecordInvalid));
    assert!(answer.blocking_issue.is_some());
    assert_eq!(answer.signed, None);
    assert!(answer.contents.is_empty());
}

/// The leaves of a published list.
fn leaves() -> Vec<[u8; 32]> {
    (0..5).map(|n| sha256(&[n])).collect()
}

/// A certificate for the leaf 2 of `leaves`, published in the transaction `tx_hash`.
fn certificate(leaves: &[[u8; 32]], tx_hash: &str) -> serde_json::Value {
    use cardanowall::certificate::{
        build_inclusion_certificate, CertificateAnchor, CertificateMerkle, CertificateTarget,
    };
    let anchor = CertificateAnchor {
        chain: "cardano".to_string(),
        network: "mainnet".to_string(),
        tx_hash: tx_hash.to_string(),
        metadata_label: 309,
        block_time: 1_700_000_000,
        block_height: None,
        slot: None,
        confirmations_at_generation: None,
        explorer_urls: None,
    };
    let list = CertificateMerkle {
        tree_alg: "rfc9162-sha256".to_string(),
        root: cardanowall::merkle::merkle_root(leaves).unwrap(),
        tree_size: leaves.len(),
        leaves_list_uri: None,
        leaves_list_url: None,
    };
    let target = CertificateTarget {
        leaf: leaves[2],
        leaf_alg: None,
        label: Some("mine".to_string()),
        index: None,
    };
    let certificate = build_inclusion_certificate(&anchor, &list, leaves, &[target], None);
    serde_json::to_value(certificate.unwrap()).unwrap()
}

/// A network whose chain has the list of `leaves`, `depth` blocks deep.
fn with_list(leaves: &[[u8; 32]], depth: u64) -> Network {
    let list = MerkleCommit {
        root: cardanowall::merkle::merkle_root(leaves).unwrap().to_vec(),
        leaf_count: leaves.len() as u64,
        ..list(None)
    };
    Network::with(&record(vec![], vec![list]), depth, vec![])
}

#[test]
fn a_text_too_long_for_a_certificate_is_not_read_at_all() {
    let leaves = leaves();
    let network = with_list(&leaves, FINAL_DEPTH);
    let text = certificate(&leaves, &network.chain.tx_hash).to_string();
    let watch = Watch::new(&|| true, &|_| {});
    for (len, is_read) in [
        (MAX_CERTIFICATE_BYTES, true),
        (MAX_CERTIFICATE_BYTES + 1, false),
    ] {
        let text = format!("{text}{}", " ".repeat(len - text.len()));
        let answer = check_over(&network, &text, &watch);
        assert_eq!(answer.is_ok(), is_read);
    }
}

fn checked(network: &Network, certificate: &serde_json::Value) -> CertificateAnswerDto {
    let watch = Watch::new(&|| true, &|_| {});
    let text = certificate.to_string();
    check_over(network, &text, &watch).unwrap()
}

#[test]
fn a_certificate_is_confirmed_by_the_chain_and_not_by_what_it_says() {
    let network = with_list(&leaves(), FINAL_DEPTH);
    let answer = checked(&network, &certificate(&leaves(), &network.chain.tx_hash));
    assert_eq!(answer.state, CertificateStateDto::Confirmed);
    assert_eq!(answer.reason, None);
    assert_eq!(answer.block_time.as_deref(), Some("1700000000"));
    assert_eq!(answer.tx_hash, network.chain.tx_hash);
    let [entry] = &answer.entries[..] else {
        panic!("it is about one hash")
    };
    assert_eq!(entry.hash_hex, cardanowall::hex::encode(&leaves()[2]));
    assert_eq!(entry.label.as_deref(), Some("mine"));
    assert!(entry.is_proven);

    // The same words about a list that is not there, or that is there since a moment ago.
    let other: Vec<_> = (9..12).map(|n| sha256(&[n])).collect();
    let answer = checked(&network, &certificate(&other, &network.chain.tx_hash));
    assert_eq!(answer.state, CertificateStateDto::Rejected);
    assert_eq!(answer.reason, Some(CertificateReasonDto::ListNotInRecord));
    assert_eq!(answer.block_time, None);
    let network = with_list(&leaves(), 1);
    let answer = checked(&network, &certificate(&leaves(), &network.chain.tx_hash));
    assert_eq!(answer.state, CertificateStateDto::Unconfirmed);
    assert_eq!(answer.reason, Some(CertificateReasonDto::NotFinal));
}

/// A network that was cut off, and counts who tries.
#[derive(Default)]
struct NoNetwork(AtomicUsize);

impl FetchTransport for NoNetwork {
    fn fetch(&self, _: &str, _: &TransportRequest<'_>) -> Result<TransportAnswer, OutboundError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(TransportAnswer::new(503, Vec::new()))
    }
}

#[test]
fn a_certificate_whose_proof_is_wrong_needs_no_chain_to_be_refused() {
    let watch = Watch::new(&|| true, &|_| {});
    let check = |certificate: &serde_json::Value| {
        let network = NoNetwork::default();
        let text = certificate.to_string();
        let answer = check_over(&network, &text, &watch);
        (answer, network.0.into_inner())
    };
    let good = certificate(&leaves(), &"ab".repeat(32));
    let (answer, requests) = check(&good);
    let answer = answer.unwrap();
    assert_eq!(answer.state, CertificateStateDto::Unconfirmed);
    let unreachable = CertificateReasonDto::ExplorersUnreachable;
    assert_eq!(answer.reason, Some(unreachable));
    assert!(answer.entries[0].is_proven && requests > 0);

    let mut wrong = good.clone();
    wrong["items"][0]["proof"][0] = "11".repeat(32).into();
    let (answer, requests) = check(&wrong);
    let answer = answer.unwrap();
    assert_eq!(answer.state, CertificateStateDto::Rejected);
    assert_eq!(answer.reason, Some(CertificateReasonDto::WrongProof));
    assert!(!answer.entries[0].is_proven && requests == 0);

    let mut of_another_format = good;
    of_another_format["format"] = "something-else".into();
    for no_certificate in [of_another_format, serde_json::json!({}), "text".into()] {
        let (answer, requests) = check(&no_certificate);
        assert_eq!(answer.unwrap_err().code, IpcErrorCode::InvalidParams);
        assert_eq!(requests, 0);
    }
}

#[test]
fn the_answer_names_the_bytes_the_chain_has() {
    let mut record = crate::fixtures::Fixture::open(b"content").0;
    let extension = ("x-note".to_string(), CborValue::Unsigned(7));
    record.extensions.push(extension);
    let on_chain = Network::with(&record, FINAL_DEPTH, vec![]);
    let bytes = encode_poe_record(&record, &EncodeRecordOptions::default()).unwrap();
    let sha256 = Some(cardanowall::hex::encode(&sha256(&bytes)));
    assert_eq!(on_chain.check().0.record_sha256, sha256);
    assert_eq!(offline(&record, 20).record_sha256, sha256);
}

/// A chain that remembers where it was asked for.
struct Asked<'a>(&'a Network, Mutex<Vec<String>>);

impl FetchTransport for Asked<'_> {
    fn fetch(
        &self,
        url: &str,
        request: &TransportRequest<'_>,
    ) -> Result<TransportAnswer, OutboundError> {
        self.1.lock().unwrap().push(url.to_string());
        self.0.fetch(url, request)
    }
}

#[test]
fn a_certificate_is_held_against_the_network_it_names() {
    let watch = Watch::new(&|| true, &|_| {});
    let network = with_list(&leaves(), FINAL_DEPTH);
    let mut certificate = certificate(&leaves(), &network.chain.tx_hash);
    // The explorers of one network know nothing of another.
    for (named, explorer) in [
        (DeploymentNetwork::Mainnet, "https://api.koios.rest/"),
        (DeploymentNetwork::Preprod, "https://preprod.koios.rest/"),
        (DeploymentNetwork::Preview, "https://preview.koios.rest/"),
    ] {
        certificate["anchor"]["network"] = named.as_str().into();
        let asked = Asked(&network, Mutex::default());
        let answer = check_over(&asked, &certificate.to_string(), &watch).unwrap();
        assert_eq!(answer.state, CertificateStateDto::Confirmed);
        assert_eq!(answer.network, named);
        let asked = asked.1.into_inner().unwrap();
        assert!(asked.iter().all(|url| url.starts_with(explorer)) && !asked.is_empty());
    }

    certificate["anchor"]["block_time"] = 1_700_000_001.into();
    certificate["anchor"]["block_time_iso"] = "2023-11-14T22:13:21.000Z".into();
    let answer = check_over(&network, &certificate.to_string(), &watch).unwrap();
    assert_eq!(answer.state, CertificateStateDto::Rejected);
    assert_eq!(answer.reason, Some(CertificateReasonDto::OtherTime));
}
