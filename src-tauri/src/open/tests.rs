//! What opening a file gives and refuses, whatever its size and however it is sealed.
//!
//! Files are really sealed with the SDK and resolved from the CBOR of a record; only the
//! gateways are made up.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use cardanowall::poe_standard::{EncScheme1, EncryptionEnvelope, ItemEntry, Slot};
use cardanowall::sealed_poe::{
    ecies_sealed_poe_wrap, SealedEnvelope, SealedKem, SealedSlots, WrapArgs,
};
use cardanowall::seed_derive::derive_x25519_keypair;
use cardanowall::verifier::fetch::{
    FetchTransport, OutboundError, TransportAnswer, TransportRequest, DENY_HOSTS_DEFAULT,
};

use crate::cache::CiphertextCache;
use crate::fixtures::Fixture;
use crate::open::acquire::{open_public, open_sealed, open_with_passphrase, OpenContext};
use crate::open::detect::PreviewRender;
use crate::open::network::ContentNetwork;
use crate::open::scratch::{OpenScratch, OPEN_SCRATCH_DIR};
use crate::open::spill::{MAX_RESPONSE_WINDOW_BYTES, SPILL_CHUNK_BYTES};
use crate::open::{
    resolve_item_source, resolve_passphrase_item, resolve_public_item, resolve_sealed_item,
    OpenError, PreviewSource, ReadyPreview, MAX_INLINE_PREVIEW_BYTES, MAX_IN_MEMORY_BYTES,
};
use crate::secret::SecretInput;
use crate::vault::session::IdentityRecipientKeys;
use crate::watch::{Phase, Step, Watch};

/// The content of most files here.
const MARKER: &[u8] = b"TOP-SECRET-PLAINTEXT-MARKER-bytes-0123456789";
/// The seed of the identity the sealed files are for.
const SEED: [u8; 32] = [0x11; 32];
const PASSPHRASE: &str = "the right one";
/// The two gateways, asked in this order.
const FIRST: &str = "https://first.example";
const SECOND: &str = "https://second.example";

/// Content of several chunks and a short last one.
fn chunks() -> Vec<u8> {
    let len = SPILL_CHUNK_BYTES * 3 + 777;
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// `bytes` with one changed in the middle.
fn damaged(bytes: &[u8]) -> Vec<u8> {
    let mut damaged = bytes.to_vec();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0xff;
    damaged
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// A conformant Arweave address: any other is refused before a gateway is asked.
fn address(of: &str) -> String {
    format!("ar://{}", of.repeat(43))
}

fn sha256_of(content: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let digest = cardanowall::hash::sha256(content).to_vec();
    [("sha2-256".to_string(), digest)].into()
}

/// Seal `plaintext` to the seed's classical X25519 key, returning the on-chain
/// item (a single `ar://` URI) plus the off-chain ciphertext.
pub(crate) fn sealed_item(recipient_seed: &[u8; 32], plaintext: &[u8]) -> (ItemEntry, Vec<u8>) {
    let recipient = derive_x25519_keypair(recipient_seed).unwrap();
    let hashes = sha256_of(plaintext);
    let sealed = ecies_sealed_poe_wrap(WrapArgs {
        plaintext,
        hashes: &hashes,
        recipient_public_keys: &[recipient.public_key.to_vec()],
        kem: SealedKem::X25519,
    })
    .unwrap();
    (item_of(&sealed.envelope, hashes), sealed.ciphertext)
}

/// An item whose envelope commits to `committed` while its off-chain ciphertext
/// holds `held`, encrypted under the very content key the envelope wraps. The
/// header and every chunk authenticate; only the content is not the committed
/// one. This is what a sealer publishes who names one document and uploads
/// another.
pub(crate) fn sealed_item_holding_other_content(
    recipient_seed: &[u8; 32],
    committed: &[u8],
    held: &[u8],
) -> (ItemEntry, Vec<u8>) {
    let (item, _, other) = sealed_item_and_another_file(recipient_seed, committed, held);
    (item, other)
}

/// An item that commits to `committed`, its ciphertext, and `held` encrypted under the
/// same content key.
fn sealed_item_and_another_file(
    recipient_seed: &[u8; 32],
    committed: &[u8],
    held: &[u8],
) -> (ItemEntry, Vec<u8>, Vec<u8>) {
    use cardanowall::sealed_poe::stream::stream_seal;
    use cardanowall::sealed_poe::testing::{ecies_sealed_poe_wrap_deterministic, FixedSealSecrets};
    use cardanowall::sealed_poe::transcript::slots_payload_key;

    let recipient = derive_x25519_keypair(recipient_seed).unwrap();
    let hashes = sha256_of(committed);
    let (cek, nonce) = ([0x5c_u8; 32], [0x3d_u8; 24]);
    let sealed = ecies_sealed_poe_wrap_deterministic(
        WrapArgs {
            plaintext: committed,
            hashes: &hashes,
            recipient_public_keys: &[recipient.public_key.to_vec()],
            kem: SealedKem::X25519,
        },
        FixedSealSecrets {
            cek: &cek,
            nonce: &nonce,
            ephemeral_secrets: &[vec![0x77_u8; 32]],
        },
    )
    .unwrap();
    let other = stream_seal(&slots_payload_key(&cek, &nonce), held);
    (item_of(&sealed.envelope, hashes), sealed.ciphertext, other)
}

/// The on-chain item of a classical seal: its hashes, a single `ar://` URI and
/// the envelope lowered to the wire block.
fn item_of(env: &SealedEnvelope, hashes: BTreeMap<String, Vec<u8>>) -> ItemEntry {
    let slots = match &env.slots {
        SealedSlots::X25519(slots) => slots
            .iter()
            .map(|s| Slot {
                epk: Some(s.epk.clone()),
                kem_ct: None,
                wrap: Some(s.wrap.clone()),
            })
            .collect(),
        SealedSlots::Mlkem768X25519(_) => unreachable!("classical seal"),
    };
    let enc = EncryptionEnvelope::Scheme1(EncScheme1 {
        scheme: u64::try_from(env.scheme).unwrap(),
        aead: env.aead.clone(),
        nonce: env.nonce.clone(),
        kem: Some(env.kem.clone()),
        slots: Some(slots),
        slots_mac: Some(env.slots_mac.clone()),
        passphrase: None,
    });
    ItemEntry {
        hashes: hashes.into_iter().collect(),
        uris: Some(vec![address("a")]),
        enc: Some(enc),
    }
}

/// Encode an item as a minimal label-309 record's canonical CBOR (v=1, items=[…]).
/// Built via the SDK's encoder so it round-trips through `validate_poe_record`.
fn record_cbor(item: &ItemEntry) -> Vec<u8> {
    use cardanowall::poe_standard::{encode_poe_record, EncodeRecordOptions, PoeRecord};
    let record = PoeRecord {
        v: 1,
        items: Some(vec![item.clone()]),
        merkle: None,
        supersedes: None,
        sigs: None,
        crit: None,
        extensions: Vec::new(),
    };
    encode_poe_record(&record, &EncodeRecordOptions::default()).expect("encode test record")
}

/// Seal `plaintext` under `passphrase`, returning the on-chain item (a single
/// `ar://` URI + the scheme-1 passphrase envelope) plus the off-chain blob
/// (`commitment(32) || STREAM`).
fn passphrase_item(passphrase: &str, plaintext: &[u8]) -> (ItemEntry, Vec<u8>) {
    use cardanowall::poe_standard::PassphraseBlock;
    use cardanowall::sealed_poe::{
        passphrase_sealed_poe_seal, PassphraseParams, PassphraseSealArgs,
    };

    let hashes = sha256_of(plaintext);
    let sealed = passphrase_sealed_poe_seal(PassphraseSealArgs {
        plaintext,
        hashes: &hashes,
        passphrase,
        params: Some(PassphraseParams {
            m: 65536,
            t: 3,
            p: 1,
        }),
    })
    .unwrap();
    let env = sealed.envelope;
    let item = ItemEntry {
        hashes: hashes.into_iter().collect(),
        uris: Some(vec![address("a")]),
        enc: Some(EncryptionEnvelope::Scheme1(EncScheme1 {
            scheme: u64::try_from(env.scheme).unwrap(),
            aead: env.aead,
            nonce: env.nonce,
            kem: None,
            slots: None,
            slots_mac: None,
            passphrase: Some(PassphraseBlock {
                alg: env.passphrase.alg,
                salt: env.passphrase.salt,
                params: vec![
                    ("m".to_string(), env.passphrase.params.m),
                    ("t".to_string(), env.passphrase.params.t),
                    ("p".to_string(), env.passphrase.params.p),
                ],
            }),
        })),
    };
    (item, sealed.blob)
}

/// A passphrase item that commits to `committed` while its blob holds `held`,
/// encrypted under the key the passphrase derives. The commitment and every
/// chunk check; only the content is not the committed one.
fn passphrase_item_holding_other_content(
    passphrase: &str,
    committed: &[u8],
    held: &[u8],
) -> (ItemEntry, Vec<u8>) {
    use cardanowall::sealed_poe::stream::stream_seal;
    use cardanowall::sealed_poe::{
        derive_passphrase_cek, passphrase_payload_key, DerivePassphraseCekArgs,
        PassphraseOpenLimits, PASSPHRASE_COMMITMENT_LENGTH,
    };

    let (item, blob) = passphrase_item(passphrase, committed);
    let Some(EncryptionEnvelope::Scheme1(enc)) = &item.enc else {
        unreachable!("a passphrase item carries a scheme-1 block");
    };
    let envelope = enc.passphrase_envelope().expect("passphrase envelope");
    let cek = derive_passphrase_cek(DerivePassphraseCekArgs {
        envelope: &envelope,
        passphrase,
        limits: PassphraseOpenLimits::default(),
    })
    .unwrap();
    // The leading commitment binds the key and the committed hashes, never the
    // content, so it stays valid in front of another payload.
    let mut forged = blob[..PASSPHRASE_COMMITMENT_LENGTH].to_vec();
    forged.extend(stream_seal(
        &passphrase_payload_key(&cek[..], &envelope.nonce),
        held,
    ));
    (item, forged)
}

/// A file published without encryption.
fn public_item(content: &[u8]) -> ItemEntry {
    ItemEntry {
        hashes: sha256_of(content).into_iter().collect(),
        uris: Some(vec![address("a")]),
        enc: None,
    }
}

// ---------------------------------------------------------------------------
// Gateways and the place an open works in
// ---------------------------------------------------------------------------

/// What a gateway does with a request.
#[derive(Clone)]
enum Answer {
    /// It serves these bytes, from where it is asked to begin.
    Serves(Vec<u8>),
    /// It announces these bytes and never gets past the first so many of them: there it
    /// closes the connection.
    BreaksAt(usize, Vec<u8>),
    /// It serves so many bytes of these at a time and closes the connection.
    Drips(usize, Vec<u8>),
    /// It announces a file of so many bytes.
    Announces(u64),
}

/// Gateways that answer by address, and what they were asked for: the address, and the
/// position to begin at.
#[derive(Default)]
struct Served {
    answers: Mutex<BTreeMap<String, Answer>>,
    asked: Mutex<Vec<(String, u64)>>,
    /// Set as soon as a part of a file was read from one of them.
    begun: Arc<AtomicBool>,
}

impl Served {
    /// Answer `ar://<of…>` at `gateway`.
    fn at(self, gateway: &str, of: &str, answer: Answer) -> Self {
        self.now_at(gateway, of, answer);
        self
    }

    fn now_at(&self, gateway: &str, of: &str, answer: Answer) {
        let url = format!("{gateway}/{}", of.repeat(43));
        self.answers.lock().unwrap().insert(url, answer);
    }

    fn asked(&self) -> Vec<(String, u64)> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

/// The body of an answer.
struct Body {
    rest: io::Cursor<Vec<u8>>,
    /// Whether the connection is closed after it, instead of the file being complete.
    breaks: bool,
    begun: Arc<AtomicBool>,
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.begun.store(true, Ordering::SeqCst);
        match self.rest.read(buf)? {
            0 if self.breaks => Err(io::ErrorKind::ConnectionReset.into()),
            read => Ok(read),
        }
    }
}

impl FetchTransport for Served {
    fn fetch(
        &self,
        url: &str,
        request: &TransportRequest<'_>,
    ) -> Result<TransportAnswer, OutboundError> {
        let range = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("range"));
        let from = range.map_or(0, |(_, value)| {
            let from = value.strip_prefix("bytes=").unwrap();
            from.trim_end_matches('-').parse::<u64>().unwrap()
        });
        self.asked.lock().unwrap().push((url.to_string(), from));
        let answer = self.answers.lock().unwrap().get(url).cloned();
        let (bytes, breaks_at) = match answer {
            Some(Answer::Serves(bytes)) => (bytes, None),
            Some(Answer::Drips(count, bytes)) => {
                let end = (usize::try_from(from).unwrap() + count).min(bytes.len());
                (bytes, Some(end))
            }
            Some(Answer::BreaksAt(end, bytes)) => (bytes, Some(end)),
            Some(Answer::Announces(len)) => {
                let mut answer = TransportAnswer::new(200, Vec::new());
                answer.content_length = Some(len);
                return Ok(answer);
            }
            None => {
                return Err(OutboundError::Transport {
                    url: url.to_string(),
                    message: "nobody is there".to_string(),
                })
            }
        };
        let total = bytes.len();
        let start = usize::try_from(from).unwrap();
        let end = breaks_at.map_or(total, |end: usize| end.max(start));
        let mut answer = TransportAnswer::new(200, Vec::new());
        if range.is_some() {
            answer.status = 206;
            answer.content_range = Some(format!("bytes {from}-{}/{total}", total - 1));
        }
        answer.content_length = Some((total - start) as u64);
        answer.body = Box::new(Body {
            rest: io::Cursor::new(bytes[start..end].to_vec()),
            breaks: breaks_at.is_some(),
            begun: Arc::clone(&self.begun),
        });
        Ok(answer)
    }
}

/// How a file is opened.
#[derive(Clone, Copy)]
enum With<'a> {
    Keys([u8; 32]),
    Passphrase(&'a str),
    Nothing,
}

/// A device: its cache and the folder its opens work in.
struct Device {
    dir: TempDir,
    cache: CiphertextCache,
    scratch: OpenScratch,
}

impl Device {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let cache = CiphertextCache::new(dir.path()).expect("cache");
        let scratch = OpenScratch::new(dir.path()).expect("scratch");
        Self {
            dir,
            cache,
            scratch,
        }
    }

    fn open(
        &self,
        item: &ItemEntry,
        with: With<'_>,
        served: &Served,
    ) -> Result<ReadyPreview, OpenError> {
        self.open_watched(item, with, served, &Watch::new(&|| true, &|_| {}))
    }

    fn open_watched(
        &self,
        item: &ItemEntry,
        with: With<'_>,
        served: &Served,
        watch: &Watch<'_>,
    ) -> Result<ReadyPreview, OpenError> {
        let context = OpenContext {
            generation: 7,
            cache: &self.cache,
            scratch: &self.scratch,
            network: &network(served),
            watch,
        };
        let record = record_cbor(item);
        match with {
            With::Keys(seed) => {
                let keys = IdentityRecipientKeys::from_seed_for_test("id-1", &seed);
                open_sealed(&keys, &resolve_sealed_item(&record, 0)?, &context)
            }
            With::Passphrase(passphrase) => {
                let passphrase = SecretInput::new(passphrase.to_string());
                let item = resolve_passphrase_item(&record, 0)?;
                open_with_passphrase(&passphrase, &item, &context)
            }
            With::Nothing => open_public(&resolve_public_item(&record, 0)?, &context),
        }
    }

    /// How many files opens left in the folder they work in. Decrypted content is never
    /// there under a name, or, on Windows, under none that anybody else can open it by, so it
    /// does not count even while it is open.
    fn left(&self) -> usize {
        std::fs::read_dir(self.dir.path().join(OPEN_SCRATCH_DIR))
            .expect("scratch folder")
            .filter(|entry| std::fs::File::open(entry.as_ref().unwrap().path()).is_ok())
            .count()
    }
}

fn network(served: &Served) -> ContentNetwork<'_> {
    ContentNetwork {
        transport: served,
        arweave_gateways: vec![FIRST.to_string(), SECOND.to_string()],
        ipfs_gateways: Vec::new(),
        deny_hosts: DENY_HOSTS_DEFAULT.map(str::to_string).to_vec(),
    }
}

/// The whole content of an open file, read as the window reads it.
fn content(opened: &ReadyPreview) -> Vec<u8> {
    let mut content = Vec::new();
    while (content.len() as u64) < opened.source.len() {
        let window = opened
            .source
            .window(content.len() as u64, opened.source.len() - 1)
            .expect("the content is there");
        content.extend_from_slice(&window);
    }
    content
}

/// The same content published in each of the three ways: the item, what is stored for
/// it, and what opens it.
fn every_way(plaintext: &[u8]) -> [(ItemEntry, Vec<u8>, With<'static>); 3] {
    let (sealed, ciphertext) = sealed_item(&SEED, plaintext);
    let (with_passphrase, blob) = passphrase_item(PASSPHRASE, plaintext);
    [
        (sealed, ciphertext, With::Keys(SEED)),
        (with_passphrase, blob, With::Passphrase(PASSPHRASE)),
        (public_item(plaintext), plaintext.to_vec(), With::Nothing),
    ]
}

/// What an altered copy of a file is called, by the way it was published.
fn altered(with: With<'_>) -> OpenError {
    match with {
        With::Nothing => OpenError::WrongContent,
        With::Keys(_) | With::Passphrase(_) => OpenError::WrongContent,
    }
}

// ---------------------------------------------------------------------------
// A file that opens
// ---------------------------------------------------------------------------

#[test]
fn a_file_opens_and_then_needs_no_network() {
    for (item, stored, with) in every_way(MARKER) {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored.clone()));
        let opened = device.open(&item, with, &served).expect("it opens");
        assert_eq!(content(&opened), MARKER);
        assert_eq!(opened.render, PreviewRender::Text);
        assert_eq!(opened.generation, 7);
        assert_eq!(device.cache.bytes_of(&address("a")).unwrap(), stored);
        assert_eq!(device.left(), 0);

        let offline = Served::default();
        let again = device.open(&item, with, &offline).expect("it opens again");
        assert_eq!(content(&again), MARKER);
        assert!(offline.asked().is_empty());
    }
}

#[test]
fn content_too_large_for_memory_is_on_the_disk_and_read_in_parts() {
    // Larger than what is held in memory, than one answer to the window, and than what
    // the window shows as a whole. The gateway breaks off once, too.
    let mut plaintext = b"RIFF\x00\x00\x00\x00WAVE".to_vec();
    plaintext.resize(MAX_IN_MEMORY_BYTES + SPILL_CHUNK_BYTES + 5, 0x5a);
    let seed = With::Keys(SEED);
    let (sealed, ciphertext) = sealed_item(&SEED, &plaintext);
    for (item, stored, with) in [
        (sealed, ciphertext, seed),
        (public_item(&plaintext), plaintext.clone(), With::Nothing),
    ] {
        let device = Device::new();
        let served = Served::default()
            .at(FIRST, "a", Answer::BreaksAt(3_000_000, stored.clone()))
            .at(SECOND, "a", Answer::Serves(stored));
        let opened = device.open(&item, with, &served).expect("it opens");
        assert!(matches!(opened.source, PreviewSource::OnDisk(_)));
        assert_eq!(opened.source.len(), plaintext.len() as u64);
        let start = plaintext.len() - 9;
        let end = opened.source.window(start as u64, u64::MAX >> 1);
        assert!(end.is_none(), "a part that is not there");
        let end = opened.source.window(start as u64, opened.source.len() - 1);
        assert_eq!(&*end.unwrap(), &plaintext[start..]);
        let window = opened.source.window(0, opened.source.len() - 1).unwrap();
        assert_eq!(window.len(), MAX_RESPONSE_WINDOW_BYTES);
        // A recording is played in parts, so its size is no reason not to show it.
        assert_eq!(opened.render, PreviewRender::Audio);
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn a_document_larger_than_the_window_can_take_is_only_saved() {
    let document = |len: u64| {
        let mut content = b"%PDF-1.7\n".to_vec();
        content.resize(usize::try_from(len).unwrap(), b' ');
        content
    };
    for (len, render) in [
        (MAX_INLINE_PREVIEW_BYTES, PreviewRender::Pdf),
        (MAX_INLINE_PREVIEW_BYTES + 1, PreviewRender::TooLarge),
    ] {
        let device = Device::new();
        let content = document(len);
        assert!(device.cache.put(&address("a"), &content));
        let item = public_item(&content);
        let opened = device
            .open(&item, With::Nothing, &Served::default())
            .expect("it opens");
        assert_eq!(opened.render, render);
        assert_eq!(opened.detected.ext, ".pdf");
    }
}

#[test]
fn an_empty_file_opens() {
    for (item, stored, with) in every_way(b"") {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
        let opened = device.open(&item, with, &served).expect("it opens");
        assert_eq!(opened.source.len(), 0);
        assert_eq!(opened.render, PreviewRender::None);
    }
}

// ---------------------------------------------------------------------------
// Copies that are something else
// ---------------------------------------------------------------------------

#[test]
fn an_altered_copy_is_never_shown_nor_kept() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(damaged(&stored)));
        let refused = device
            .open(&item, with, &served)
            .expect_err("it is altered");
        assert_eq!(refused, altered(with));
        assert!(device.cache.bytes_of(&address("a")).is_none());
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn an_altered_copy_costs_only_its_own_gateway() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        let served = Served::default()
            .at(FIRST, "a", Answer::Serves(damaged(&stored)))
            .at(SECOND, "a", Answer::Serves(stored.clone()));
        let opened = device.open(&item, with, &served).expect("the other opens");
        assert_eq!(content(&opened), chunks());
        assert_eq!(device.cache.bytes_of(&address("a")).unwrap(), stored);
    }
}

#[test]
fn the_copy_at_another_address_opens_and_is_kept_under_that_address() {
    for (mut item, stored, with) in every_way(MARKER) {
        item.uris = Some(vec![address("a"), address("b")]);
        let device = Device::new();
        let served = Served::default()
            .at(FIRST, "a", Answer::Serves(damaged(&stored)))
            .at(FIRST, "b", Answer::Serves(stored.clone()));
        let opened = device.open(&item, with, &served).expect("the other opens");
        assert_eq!(content(&opened), MARKER);
        assert!(device.cache.bytes_of(&address("a")).is_none());
        assert_eq!(device.cache.bytes_of(&address("b")).unwrap(), stored);
    }
}

#[test]
fn a_cached_copy_the_disk_damaged_is_replaced() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        assert!(device.cache.put(&address("a"), &damaged(&stored)));
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored.clone()));
        let opened = device.open(&item, with, &served).expect("it is replaced");
        assert_eq!(content(&opened), chunks());
        assert_eq!(device.cache.bytes_of(&address("a")).unwrap(), stored);
    }
}

#[test]
fn a_damaged_cached_copy_does_not_stop_the_next_one() {
    for (mut item, stored, with) in every_way(&chunks()) {
        item.uris = Some(vec![address("a"), address("b")]);
        let device = Device::new();
        assert!(device.cache.put(&address("a"), &damaged(&stored)));
        assert!(device.cache.put(&address("b"), &stored));
        let offline = Served::default();
        let opened = device.open(&item, with, &offline).expect("the other opens");
        assert_eq!(content(&opened), chunks());
        assert!(offline.asked().is_empty());
        assert!(device.cache.bytes_of(&address("a")).is_none());
        assert!(device.cache.bytes_of(&address("b")).is_some());
    }
}

#[cfg(unix)]
#[test]
fn a_damaged_cached_copy_that_cannot_be_deleted_does_not_stop_the_next_one() {
    use std::os::unix::fs::PermissionsExt;

    let (mut item, stored) = sealed_item(&SEED, MARKER);
    item.uris = Some(vec![address("a"), address("b")]);
    let device = Device::new();
    assert!(device.cache.put(&address("a"), &damaged(&stored)));
    assert!(device.cache.put(&address("b"), &stored));
    let copy = device.cache.path_of(&address("a"));
    let folder = copy.parent().unwrap();
    let original = std::fs::metadata(folder).unwrap().permissions();
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let opened = device.open(&item, With::Keys(SEED), &Served::default());
    // Before anything is asserted, so that the folder can be deleted.
    std::fs::set_permissions(folder, original).unwrap();
    assert_eq!(content(&opened.expect("the other opens")), MARKER);
    assert!(copy.exists(), "it could not be deleted");
}

#[cfg(unix)]
#[test]
fn a_cached_copy_that_cannot_be_read_is_downloaded_again() {
    use std::os::unix::fs::PermissionsExt;

    let (item, stored) = sealed_item(&SEED, MARKER);
    let device = Device::new();
    assert!(device.cache.put(&address("a"), &stored));
    let unreadable = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(device.cache.path_of(&address("a")), unreadable).unwrap();
    let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
    let opened = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(content(&opened.expect("it opens")), MARKER);
    assert!(device.cache.bytes_of(&address("a")).is_some());
}

#[test]
fn a_copy_that_decrypts_to_another_file_costs_only_its_own_gateway() {
    let held: Vec<u8> = chunks().iter().map(|byte| byte ^ 0x55).collect();
    let (mut item, good, other) = sealed_item_and_another_file(&SEED, &chunks(), &held);
    item.uris = Some(vec![address("a"), address("b")]);
    let device = Device::new();
    // One on this device, one at a gateway, and then the right one.
    assert!(device.cache.put(&address("a"), &other));
    let served = Served::default().at(FIRST, "a", Answer::Serves(other)).at(
        FIRST,
        "b",
        Answer::Serves(good),
    );
    let opened = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(content(&opened.expect("the right one opens")), chunks());
}

#[test]
fn content_other_than_the_committed_one_is_refused_though_it_decrypts() {
    // Somebody names one document in the record and stores another under its keys.
    let held: Vec<u8> = chunks().iter().map(|byte| byte ^ 0x55).collect();
    let sealed = sealed_item_holding_other_content(&SEED, &chunks(), &held);
    let blob = passphrase_item_holding_other_content(PASSPHRASE, &chunks(), &held);
    for ((item, stored), with) in [
        (sealed, With::Keys(SEED)),
        (blob, With::Passphrase(PASSPHRASE)),
    ] {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
        let refused = device.open(&item, with, &served).expect_err("another file");
        assert_eq!(refused, OpenError::WrongContent);
        assert!(device.cache.bytes_of(&address("a")).is_none());
        assert_eq!(device.left(), 0);
    }
}

// ---------------------------------------------------------------------------
// Keys and passphrases that are not the file's
// ---------------------------------------------------------------------------

#[test]
fn a_file_for_somebody_else_is_not_even_downloaded() {
    let (item, stored) = sealed_item(&[0x22; 32], MARKER);
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
    let refused = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(refused.unwrap_err(), OpenError::WrongRecipientKey);
    assert!(served.asked().is_empty());
}

#[test]
fn a_record_whose_hashes_were_changed_does_not_open() {
    let (mut item, stored) = sealed_item(&SEED, MARKER);
    item.hashes = sha256_of(b"another document").into_iter().collect();
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
    let refused = device.open(&item, With::Keys(SEED), &served);
    assert!(matches!(
        refused.unwrap_err(),
        OpenError::WrongRecipientKey | OpenError::TamperedHeader
    ));
    assert!(served.asked().is_empty());
}

#[test]
fn a_mistyped_passphrase_costs_no_download_and_no_copy() {
    let (item, blob) = passphrase_item(PASSPHRASE, &chunks());
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::Serves(blob.clone()));
    let open = |passphrase| {
        let opened = device.open(&item, With::Passphrase(passphrase), &served);
        opened.map(|opened| content(&opened))
    };
    let downloaded = Cell::new(false);
    let on_step = |step: Step| {
        downloaded.set(downloaded.get() || (step.phase == Phase::Downloading && step.done > 0));
    };
    let watch = Watch::new(&|| true, &on_step);
    let refused = device.open_watched(&item, With::Passphrase("a typo"), &served, &watch);
    assert_eq!(refused.unwrap_err(), OpenError::PassphraseRejected);
    assert!(!downloaded.get(), "only its beginning was read");

    assert_eq!(open(PASSPHRASE).unwrap(), chunks());
    served.now_at(FIRST, "a", Answer::Serves(damaged(&blob)));
    // The copy that is here is the good one, and a typo does not trade it for another.
    assert_eq!(open("a typo").unwrap_err(), OpenError::PassphraseRejected);
    assert_eq!(device.cache.bytes_of(&address("a")).unwrap(), blob);
    assert_eq!(open(PASSPHRASE).unwrap(), chunks());

    let offline = Served::default();
    let refused = device.open(&item, With::Passphrase("a typo"), &offline);
    assert_eq!(refused.unwrap_err(), OpenError::PassphraseRejected);
    let opened = device.open(&item, With::Passphrase(PASSPHRASE), &offline);
    assert_eq!(content(&opened.unwrap()), chunks());
}

#[test]
fn a_gateway_that_serves_something_else_does_not_condemn_the_passphrase() {
    let (item, blob) = passphrase_item(PASSPHRASE, MARKER);
    let page = b"<html>this gateway is closed for maintenance, come back later</html>";
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::Serves(page.to_vec()));
    for _ in 0..2 {
        // The page is all there is to try the passphrase on.
        let refused = device.open(&item, With::Passphrase(PASSPHRASE), &served);
        assert_eq!(refused.unwrap_err(), OpenError::PassphraseRejected);
    }
    served.now_at(SECOND, "a", Answer::Serves(blob));
    let opened = device.open(&item, With::Passphrase(PASSPHRASE), &served);
    assert_eq!(content(&opened.expect("the other opens")), MARKER);
}

#[test]
fn a_right_passphrase_is_not_blamed_for_an_altered_copy() {
    let (item, blob) = passphrase_item(PASSPHRASE, &chunks());
    let device = Device::new();
    assert!(device.cache.put(&address("a"), &damaged(&blob)));
    let served = Served::default().at(FIRST, "a", Answer::Serves(damaged(&blob)));
    let refused = device.open(&item, With::Passphrase(PASSPHRASE), &served);
    assert_eq!(refused.unwrap_err(), OpenError::WrongContent);
}

// ---------------------------------------------------------------------------
// Gateways that are not there, break off, or never end
// ---------------------------------------------------------------------------

#[test]
fn a_download_that_broke_off_goes_on_where_it_stopped() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::BreaksAt(100_000, stored.clone()));
        let refused = device.open(&item, with, &served);
        assert_eq!(refused.unwrap_err(), OpenError::CiphertextUnavailable);
        assert_eq!(device.left(), 1, "what arrived is kept");
        served.asked();

        served.now_at(SECOND, "a", Answer::Serves(stored.clone()));
        let opened = device.open(&item, with, &served).expect("it goes on");
        assert_eq!(content(&opened), chunks());
        let (url, from) = served.asked().pop().expect("somebody was asked");
        assert!(url.starts_with(SECOND));
        assert_eq!(from, 100_000);
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn a_connection_that_never_stops_breaking_is_left_and_what_arrived_is_kept() {
    let (item, stored) = sealed_item(&SEED, &chunks());
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::Drips(5, stored.clone()));
    let refused = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(refused.unwrap_err(), OpenError::CiphertextUnavailable);
    let arrived = served.asked().last().expect("it was asked").1;
    assert!(arrived > 0 && arrived < stored.len() as u64);

    served.now_at(FIRST, "a", Answer::Serves(stored));
    let opened = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(content(&opened.expect("it goes on")), chunks());
    assert!(served.asked()[0].1 >= arrived);
}

#[test]
fn a_large_download_does_not_take_the_last_of_the_disk() {
    let large = vec![7; MAX_IN_MEMORY_BYTES + 1];
    let mut device = Device::new();
    device.scratch = device.scratch.on_disk(|_| Ok(0));
    let served = Served::default().at(FIRST, "a", Answer::Serves(large.clone()));
    let refused = device.open(&public_item(&large), With::Nothing, &served);
    assert_eq!(refused.unwrap_err(), OpenError::DiskFailed);
    assert_eq!(device.left(), 0);

    // It was another gateway's error page that was too large.
    let item = public_item(b"the file is small");
    let served = Served::default().at(FIRST, "a", Answer::Serves(large)).at(
        SECOND,
        "a",
        Answer::Serves(b"the file is small".to_vec()),
    );
    let opened = device.open(&item, With::Nothing, &served);
    assert_eq!(content(&opened.expect("it is here")), b"the file is small");
}

#[test]
fn what_arrived_is_kept_also_when_another_gateway_had_something_too_large() {
    let (item, stored) = sealed_item(&SEED, &chunks());
    let mut device = Device::new();
    device.scratch = device.scratch.on_disk(|_| Ok(0));
    let too_large = Answer::Announces(MAX_IN_MEMORY_BYTES as u64 + 1);
    let served = Served::default().at(FIRST, "a", too_large).at(
        SECOND,
        "a",
        Answer::BreaksAt(100_000, stored.clone()),
    );
    let refused = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(refused.unwrap_err(), OpenError::DiskFailed);
    assert_eq!(device.left(), 1);

    let served = Served::default().at(SECOND, "a", Answer::Serves(stored));
    let opened = device.open(&item, With::Keys(SEED), &served);
    assert_eq!(content(&opened.expect("it goes on")), chunks());
    assert_eq!(served.asked().last().expect("it was asked").1, 100_000);
}

#[test]
fn what_a_download_that_broke_off_left_proves_the_passphrase() {
    let (item, blob) = passphrase_item(PASSPHRASE, &chunks());
    let device = Device::new();
    let served = Served::default().at(FIRST, "a", Answer::BreaksAt(100_000, blob.clone()));
    let open = |passphrase| device.open(&item, With::Passphrase(passphrase), &served);
    assert_eq!(
        open(PASSPHRASE).unwrap_err(),
        OpenError::CiphertextUnavailable
    );

    // Now there is only a page about maintenance.
    let page = b"<html>this gateway is closed for maintenance, come back later</html>";
    served.now_at(FIRST, "a", Answer::Serves(page.to_vec()));
    assert_eq!(open("a typo").unwrap_err(), OpenError::PassphraseRejected);
    assert_eq!(device.left(), 1, "a typo costs nothing of it");
    served.asked();

    served.now_at(FIRST, "a", Answer::Serves(blob));
    assert_eq!(content(&open(PASSPHRASE).expect("it goes on")), chunks());
    // Nobody was asked how the file begins.
    assert_eq!(
        served
            .asked()
            .iter()
            .map(|(_, from)| *from)
            .collect::<Vec<_>>(),
        [100_000]
    );
}

#[test]
fn nobody_who_has_the_file_is_not_a_wrong_file() {
    for (item, _, with) in every_way(MARKER) {
        let device = Device::new();
        let refused = device.open(&item, with, &Served::default());
        assert_eq!(refused.unwrap_err(), OpenError::CiphertextUnavailable);
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn a_file_that_never_ends_is_refused() {
    for (item, _, with) in every_way(MARKER) {
        let served = Served::default()
            .at(FIRST, "a", Answer::Announces(u64::MAX))
            .at(SECOND, "a", Answer::Announces(u64::MAX));
        let mut device = Device::new();
        device.scratch = device.scratch.on_disk(|_| Ok(u64::MAX));
        let refused = device.open(&item, with, &served);
        assert_eq!(refused.unwrap_err(), OpenError::TooLarge);
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn a_gateway_that_must_not_be_contacted_is_not_and_the_others_are() {
    for (item, stored, with) in every_way(MARKER) {
        let device = Device::new();
        let served = Served::default().at(SECOND, "a", Answer::Serves(stored));
        let open = |gateways: &[&str]| {
            let mut network = network(&served);
            network.arweave_gateways = gateways.iter().map(|at| (*at).to_string()).collect();
            let context = OpenContext {
                generation: 7,
                cache: &device.cache,
                scratch: &device.scratch,
                network: &network,
                watch: &Watch::new(&|| true, &|_| {}),
            };
            let record = record_cbor(&item);
            let opened = match with {
                With::Keys(seed) => {
                    let keys = IdentityRecipientKeys::from_seed_for_test("id-1", &seed);
                    open_sealed(&keys, &resolve_sealed_item(&record, 0)?, &context)
                }
                With::Passphrase(passphrase) => {
                    let passphrase = SecretInput::new(passphrase.to_string());
                    let item = resolve_passphrase_item(&record, 0)?;
                    open_with_passphrase(&passphrase, &item, &context)
                }
                With::Nothing => open_public(&resolve_public_item(&record, 0)?, &context),
            };
            opened.map(|opened| content(&opened))
        };
        let local = "http://localhost:1984";
        assert_eq!(open(&[local]), Err(OpenError::ServiceIndependenceViolation));
        assert!(served.asked().is_empty());
        assert_eq!(open(&[local, SECOND]).as_deref(), Ok(MARKER));
    }
}

// ---------------------------------------------------------------------------
// Giving up
// ---------------------------------------------------------------------------

#[test]
fn a_download_that_was_given_up_leaves_nothing() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
        let may_continue = || !served.begun.load(Ordering::SeqCst);
        let watch = Watch::new(&may_continue, &|_| {});
        let refused = device.open_watched(&item, with, &served, &watch);
        assert_eq!(refused.unwrap_err(), OpenError::Cancelled);
        assert!(!may_continue(), "it had begun");
        assert!(device.cache.bytes_of(&address("a")).is_none());
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn a_check_that_was_given_up_stops_in_the_middle_and_keeps_the_copy() {
    for (item, stored, with) in every_way(&chunks()) {
        let device = Device::new();
        assert!(device.cache.put(&address("a"), &stored));
        let read = Cell::new(0);
        let on_step = |step: Step| {
            if step.phase == Phase::Checking {
                read.set(step.done);
            }
        };
        let may_continue = || read.get() == 0;
        let watch = Watch::new(&may_continue, &on_step);
        let refused = device.open_watched(&item, with, &Served::default(), &watch);
        assert_eq!(refused.unwrap_err(), OpenError::Cancelled);
        assert!(read.get() < stored.len() as u64);
        assert!(device.cache.bytes_of(&address("a")).is_some());
        assert_eq!(device.left(), 0);
    }
}

#[test]
fn an_open_that_was_given_up_before_it_began_asks_nobody() {
    for (item, stored, with) in every_way(MARKER) {
        let device = Device::new();
        let served = Served::default().at(FIRST, "a", Answer::Serves(stored));
        let watch = Watch::new(&|| false, &|_| {});
        let refused = device.open_watched(&item, with, &served, &watch);
        assert_eq!(refused.unwrap_err(), OpenError::Cancelled);
        assert!(served.asked().is_empty());
    }
}

// ---------------------------------------------------------------------------
// Which items are opened which way
// ---------------------------------------------------------------------------

/// The shared loader classifies the two sealed classes symmetrically: a
/// passphrase item is NOT a recipient item (and vice versa), while the
/// envelope-agnostic source (URIs + hashes) resolves identically for both.
#[test]
fn resolvers_classify_recipient_and_passphrase_items_separately() {
    let (pw_item, _blob) = passphrase_item("hunter2 horse", MARKER);
    let pw_cbor = record_cbor(&pw_item);
    // The recipient resolver refuses a passphrase item…
    match resolve_sealed_item(&pw_cbor, 0) {
        Err(OpenError::NotSealed) => {}
        Err(e) => panic!("a passphrase item is not recipient-sealed: {e:?}"),
        Ok(_) => panic!("a passphrase item must not resolve as recipient-sealed"),
    }
    // …the passphrase resolver accepts it with the exact wire KDF fields…
    let resolved = resolve_passphrase_item(&pw_cbor, 0).expect("passphrase-sealed");
    assert_eq!(
        (
            resolved.envelope.passphrase.params.m,
            resolved.envelope.passphrase.params.t,
            resolved.envelope.passphrase.params.p
        ),
        (65536, 3, 1)
    );
    assert_eq!(resolved.source.uris.len(), 1);

    // …and both resolvers share ONE loader: the envelope-agnostic source is the
    // same projection either path starts from.
    let source = resolve_item_source(&pw_cbor, 0).expect("source resolves");
    assert_eq!(source.uris, resolved.source.uris);
    assert_eq!(source.hashes, resolved.source.hashes);

    // Symmetric refusal: a recipient item is not passphrase-sealed.
    let (rcpt_item, _ct) = sealed_item(&[0x11u8; 32], MARKER);
    let rcpt_cbor = record_cbor(&rcpt_item);
    match resolve_passphrase_item(&rcpt_cbor, 0) {
        Err(OpenError::NotSealed) => {}
        Err(e) => panic!("a recipient item is not passphrase-sealed: {e:?}"),
        Ok(_) => panic!("a recipient item must not resolve as passphrase-sealed"),
    }
}

/// The buffered passphrase open: the right passphrase recovers the exact
/// plaintext (and caches the verified ciphertext); the wrong passphrase is the
/// calm generic rejection — nothing released. A tampered blob is
/// the SAME generic rejection (indistinguishable by design).
/// The public resolver accepts only an unsealed item that actually carries
/// content: a recipient- or passphrase-sealed item is `NotPublic`, and a
/// hash-only public item (no URIs) is `NoContent`.
#[test]
fn resolve_public_item_rejects_sealed_and_hash_only() {
    // A recipient-sealed item routes to the recipient path, not the public one.
    let (sealed, _ct) = sealed_item(&[0x11u8; 32], MARKER);
    let sealed_cbor = record_cbor(&sealed);
    match resolve_public_item(&sealed_cbor, 0) {
        Err(OpenError::NotPublic) => {}
        Err(e) => panic!("a recipient-sealed item must be NotPublic, got {e:?}"),
        Ok(_) => panic!("a recipient-sealed item must not resolve as public"),
    }

    // A passphrase-sealed item is likewise not public.
    let (pw_item, _blob) = passphrase_item("hunter2 horse", MARKER);
    let pw_cbor = record_cbor(&pw_item);
    match resolve_public_item(&pw_cbor, 0) {
        Err(OpenError::NotPublic) => {}
        Err(e) => panic!("a passphrase-sealed item must be NotPublic, got {e:?}"),
        Ok(_) => panic!("a passphrase-sealed item must not resolve as public"),
    }

    // A hash-only PUBLIC item (enc: None, no URIs) has nothing to fetch.
    let hash_only = ItemEntry {
        hashes: sha256_of(MARKER).into_iter().collect(),
        uris: None,
        enc: None,
    };
    let hash_only_cbor = record_cbor(&hash_only);
    match resolve_public_item(&hash_only_cbor, 0) {
        Err(OpenError::NoContent) => {}
        Err(e) => panic!("a hash-only public item must be NoContent, got {e:?}"),
        Ok(_) => panic!("a hash-only public item must not resolve"),
    }

    // A public item with an address resolves.
    let cbor = record_cbor(&public_item(MARKER));
    let resolved = resolve_public_item(&cbor, 0).expect("a public item with a URI resolves");
    assert_eq!(resolved.uris, [address("a")]);
}

#[test]
fn an_envelope_of_another_kind_keeps_only_its_own_file_shut() {
    let record = Fixture::sealed_with_an_unknown_kem(b"later")
        .and(Fixture::open(b"public"))
        .and(Fixture::sealed(b"mail", &[[7; 32]]))
        .cbor();
    assert!(resolve_public_item(&record, 1).is_ok());
    assert!(resolve_sealed_item(&record, 2).is_ok());
    assert!(matches!(
        resolve_sealed_item(&record, 0),
        Err(OpenError::NotSealed)
    ));
    assert!(matches!(
        resolve_public_item(&record, 0),
        Err(OpenError::NotPublic)
    ));
}
