//! Sealing a file for a record, and the `enc` block that goes into the record.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use cardanowall::poe_standard::{EncScheme1, EncryptionEnvelope, ItemEntry, PassphraseBlock, Slot};
use cardanowall::sealed_poe::kem::X25519_KEY_LENGTH;
use cardanowall::sealed_poe::{
    derive_passphrase_cek, open_with_passphrase_cek, passphrase_seal_stream, seal_stream,
    DerivePassphraseCekArgs, EciesSealedPoeError, EciesSealedPoeErrorCode, PassphraseCekOpenArgs,
    PassphraseCekOpenResult, PassphraseOpenLimits, PassphraseParams, PassphraseSealStreamArgs,
    PassphraseSealedEnvelope, SealStreamArgs, SealedEnvelope, SealedKem, SealedSlots,
    SealedStreamError, MLKEM768X25519_PUBLIC_KEY_LENGTH, PASSPHRASE_COMMITMENT_LENGTH, TAG_SIZE,
};
use sha2::{Digest, Sha256};

use super::errors::{
    cancelled, disk_failed, file_changed, file_unavailable, passphrase_unusable, seal_failed,
};
use super::record::Hashes;
use crate::disk::Room;
use crate::files::open_regular;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::record_view::passphrase_envelope_from_item;
use crate::secret::SecretInput;

/// The Argon2id parameters every passphrase-sealed publish uses: the registry
/// floors (`m = 65536 KiB`, `t = 3`, `p = 1`). Pinned here — not read from a
/// config — because the SDK estimator's passphrase envelope arm charges exactly
/// these widths; a larger `t`/`p` (past CBOR's one-byte immediate range) would
/// silently exit the estimator's upper-bound contract and could under-quote.
/// The salt and nonce are not chosen here: the SDK draws both fresh for every
/// envelope (a 16-byte salt, the wire minimum and the width the estimator
/// charges).
const PASSPHRASE_ARGON2: PassphraseParams = PassphraseParams {
    m: 65536,
    t: 3,
    p: 1,
};

/// What a file is sealed with.
pub(super) enum SealWith<'a> {
    /// The public keys of the recipients, all of one scheme.
    Recipients { keys: Vec<Vec<u8>>, kem: SealedKem },
    /// A passphrase. Every file gets a key of its own from it.
    Passphrase(&'a SecretInput),
}

impl SealWith<'_> {
    /// Whether the recipient key at `index` is not the length its KEM's keys
    /// have — the mark of a recipient set that mixes address types.
    fn key_length_differs(&self, index: Option<usize>) -> bool {
        match self {
            Self::Recipients { keys, kem } => {
                let expected = match kem {
                    SealedKem::X25519 => X25519_KEY_LENGTH,
                    SealedKem::Mlkem768X25519 => MLKEM768X25519_PUBLIC_KEY_LENGTH,
                };
                index
                    .and_then(|i| keys.get(i))
                    .is_some_and(|key| key.len() != expected)
            }
            Self::Passphrase(_) => false,
        }
    }
}

/// A file that was sealed.
pub(super) struct SealedFile {
    /// The `enc` block of its item in the record.
    pub(super) enc: EncryptionEnvelope,
    /// The SHA-256 (hex) of the ciphertext.
    pub(super) sha256: String,
    /// What the ciphertext begins with, if it is sealed with a passphrase (hex).
    pub(super) key_commitment: Option<String>,
}

/// Seal the file at `source` into a new file at `target`. No more than a chunk of either
/// is in memory, and `target` is on the disk when this returns: what it is said to be is
/// written down next.
///
/// `hashes` go into the seal, and a source that is no longer the content they name is
/// refused. `goes_on` is told how much of the source was read and says whether to go on.
pub(super) fn seal_file(
    source: &Path,
    target: &Path,
    with: &SealWith<'_>,
    hashes: &Hashes,
    goes_on: &dyn Fn(u64) -> bool,
) -> Result<SealedFile, IpcError> {
    let read = Cell::new(0);
    let source = open_regular(source).map_err(|_| file_unavailable())?;
    // What is sealed takes a little more room than its content, and the disk is not to
    // be found full when most of it is written.
    let content_len = source.metadata().map_err(|_| file_unavailable())?.len();
    let folder = target.parent().ok_or_else(disk_failed)?;
    let room = Room::in_folder(folder);
    room.check(0, content_len).map_err(|_| disk_failed())?;
    let plaintext = CountingReader {
        inner: source,
        read: &read,
    };
    let file = File::create(target).map_err(|_| disk_failed())?;
    let mut ciphertext = HashingWriter::new(file, room);
    let cancel = || !goes_on(read.get());
    let enc = match with {
        SealWith::Recipients { keys, kem } => seal_stream(SealStreamArgs {
            plaintext,
            ciphertext_out: &mut ciphertext,
            hashes,
            recipient_public_keys: keys,
            kem: *kem,
            cancel: Some(&cancel),
        })
        .map(|envelope| recipients_envelope(&envelope)),
        SealWith::Passphrase(passphrase) => passphrase_seal_stream(PassphraseSealStreamArgs {
            plaintext,
            blob_out: &mut ciphertext,
            hashes,
            passphrase: passphrase.expose(),
            params: Some(PASSPHRASE_ARGON2),
            cancel: Some(&cancel),
        })
        .map(|envelope| passphrase_envelope(&envelope)),
    }
    .map_err(|error| refused_stream(error, with))?;
    let (sha256, start) = ciphertext.finish().map_err(|_| disk_failed())?;
    Ok(SealedFile {
        enc,
        sha256: cardanowall::hex::encode(&sha256),
        key_commitment: matches!(with, SealWith::Passphrase(_))
            .then(|| cardanowall::hex::encode(&start)),
    })
}

/// Whether `passphrase` is the one a file was sealed with, by what is written down of
/// that file. Takes as long as sealing with it does.
pub(super) fn is_passphrase_of(
    passphrase: &SecretInput,
    enc: EncryptionEnvelope,
    hashes: &Hashes,
    key_commitment: &str,
) -> Result<bool, IpcError> {
    let item = ItemEntry {
        hashes: hashes.clone().into_iter().collect(),
        uris: None,
        enc: Some(enc),
    };
    let envelope = passphrase_envelope_from_item(&item).ok_or_else(IpcError::internal)?;
    let key = derive_passphrase_cek(DerivePassphraseCekArgs {
        envelope: &envelope,
        passphrase: passphrase.expose(),
        limits: PassphraseOpenLimits::default(),
    })
    .map_err(|_| passphrase_unusable())?;
    // The ciphertext is not needed to tell, only its header. An empty body cannot be
    // opened, but how far the opening comes says whether the key is the right one.
    let mut header = cardanowall::hex::decode(key_commitment).map_err(|_| IpcError::internal())?;
    header.resize(PASSPHRASE_COMMITMENT_LENGTH + TAG_SIZE, 0);
    let opened = open_with_passphrase_cek(PassphraseCekOpenArgs {
        envelope: &envelope,
        cek: key.as_slice(),
        blob: &header,
        hashes,
    })
    .map_err(|_| IpcError::internal())?;
    Ok(!matches!(
        opened,
        PassphraseCekOpenResult::KeyCommitmentFailed
    ))
}

/// Counts what is read through it.
struct CountingReader<'a> {
    inner: File,
    read: &'a Cell<u64>,
}

impl Read for CountingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.read.set(self.read.get() + read as u64);
        Ok(read)
    }
}

/// A file that is hashed as it is written.
struct HashingWriter {
    inner: BufWriter<File>,
    hasher: Sha256,
    /// The first bytes.
    start: Vec<u8>,
    /// Another file may be written there at the same time, so it is looked at again with
    /// every piece.
    room: Room,
    len: u64,
}

impl HashingWriter {
    fn new(file: File, room: Room) -> Self {
        Self {
            inner: BufWriter::new(file),
            hasher: Sha256::new(),
            start: Vec::new(),
            room,
            len: 0,
        }
    }

    /// Put everything on the disk. Returns the hash of it and its first bytes.
    fn finish(mut self) -> io::Result<([u8; 32], Vec<u8>)> {
        self.inner.flush()?;
        self.inner.get_ref().sync_all()?;
        Ok((self.hasher.finalize().into(), self.start))
    }
}

impl Write for HashingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.room.check(self.len, buf.len() as u64)?;
        let written = self.inner.write(buf)?;
        self.len += written as u64;
        self.hasher.update(&buf[..written]);
        let missing = PASSPHRASE_COMMITMENT_LENGTH - self.start.len();
        self.start.extend_from_slice(&buf[..written.min(missing)]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The `enc` block of what was sealed with a passphrase.
fn passphrase_envelope(env: &PassphraseSealedEnvelope) -> EncryptionEnvelope {
    let kdf = &env.passphrase;
    EncryptionEnvelope::Scheme1(EncScheme1 {
        scheme: u64::try_from(env.scheme).unwrap_or(1),
        aead: env.aead.clone(),
        nonce: env.nonce.clone(),
        kem: None,
        slots: None,
        slots_mac: None,
        passphrase: Some(PassphraseBlock {
            alg: kdf.alg.clone(),
            salt: kdf.salt.clone(),
            params: vec![
                ("m".to_string(), kdf.params.m),
                ("t".to_string(), kdf.params.t),
                ("p".to_string(), kdf.params.p),
            ],
        }),
    })
}

/// The `enc` block of what was sealed to recipients.
fn recipients_envelope(env: &SealedEnvelope) -> EncryptionEnvelope {
    let slots = match &env.slots {
        SealedSlots::X25519(slots) => slots
            .iter()
            .map(|s| Slot {
                epk: Some(s.epk.clone()),
                kem_ct: None,
                wrap: Some(s.wrap.clone()),
            })
            .collect(),
        SealedSlots::Mlkem768X25519(slots) => slots
            .iter()
            .map(|s| Slot {
                epk: None,
                kem_ct: Some(s.kem_ct.clone()),
                wrap: Some(s.wrap.clone()),
            })
            .collect(),
    };
    EncryptionEnvelope::Scheme1(EncScheme1 {
        scheme: u64::try_from(env.scheme).unwrap_or(1),
        aead: env.aead.clone(),
        nonce: env.nonce.clone(),
        kem: Some(env.kem.clone()),
        slots: Some(slots),
        slots_mac: Some(env.slots_mac.clone()),
        passphrase: None,
    })
}

/// Why the content was not sealed.
fn refused(err: EciesSealedPoeError, with: &SealWith<'_>) -> IpcError {
    match err.code {
        EciesSealedPoeErrorCode::InvalidRecipientKey if with.key_length_differs(err.index) => {
            IpcError::new(
                IpcErrorCode::MixedKem,
                "Recipients use different address types; choose one type or send separate records.",
            )
        }
        // The bytes read for the seal are not the bytes hashed a step earlier: the
        // file changed underneath the publish. Nothing was uploaded for it, and
        // attaching the file again hashes and prices what it holds now.
        EciesSealedPoeErrorCode::ContentHashMismatch => file_changed(),
        EciesSealedPoeErrorCode::EncPassphraseEmpty
        | EciesSealedPoeErrorCode::EncPassphraseUnnormalizable
        | EciesSealedPoeErrorCode::PassphraseInputTooLong => passphrase_unusable(),
        _ => seal_failed(),
    }
}

/// Why sealing a file ended early.
fn refused_stream(err: SealedStreamError, with: &SealWith<'_>) -> IpcError {
    match err {
        SealedStreamError::Cancelled => cancelled(),
        SealedStreamError::Refused(error) => refused(error, with),
        SealedStreamError::Source(_) => file_unavailable(),
        SealedStreamError::Target(_) => disk_failed(),
        SealedStreamError::NotOpened(_) => seal_failed(),
    }
}

/// An `enc` block as it is kept with a publication, every byte string in hex. It is
/// sealed either to recipients (`kem`, `slots`, `slots_mac`) or with a passphrase
/// (`passphrase`).
#[derive(serde::Serialize, serde::Deserialize)]
struct EnvelopeJson {
    scheme: u64,
    aead: String,
    nonce: String,
    #[serde(default)]
    kem: Option<String>,
    #[serde(default)]
    slots: Option<Vec<SlotJson>>,
    #[serde(default)]
    slots_mac: Option<String>,
    #[serde(default)]
    passphrase: Option<PassphraseJson>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SlotJson {
    epk: Option<String>,
    kem_ct: Option<String>,
    wrap: Option<String>,
}

/// How the key was made from the passphrase. All of it is in the record too.
#[derive(serde::Serialize, serde::Deserialize)]
struct PassphraseJson {
    alg: String,
    salt: String,
    m: u64,
    t: u64,
    p: u64,
}

/// The JSON of an `enc` block this app has made.
pub(super) fn envelope_to_json(env: &EncryptionEnvelope) -> Result<String, IpcError> {
    let EncryptionEnvelope::Scheme1(scheme1) = env else {
        return Err(IpcError::internal());
    };
    let slots = scheme1.slots.as_ref().map(|slots| {
        slots
            .iter()
            .map(|s| SlotJson {
                epk: s.epk.as_ref().map(|b| cardanowall::hex::encode(b)),
                kem_ct: s.kem_ct.as_ref().map(|b| cardanowall::hex::encode(b)),
                wrap: s.wrap.as_ref().map(|b| cardanowall::hex::encode(b)),
            })
            .collect()
    });
    let passphrase = scheme1.passphrase.as_ref().and_then(|block| {
        let param = |name: &str| {
            block
                .params
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| *v)
        };
        Some(PassphraseJson {
            alg: block.alg.clone(),
            salt: cardanowall::hex::encode(&block.salt),
            m: param("m")?,
            t: param("t")?,
            p: param("p")?,
        })
    });
    let json = EnvelopeJson {
        scheme: scheme1.scheme,
        aead: scheme1.aead.clone(),
        nonce: cardanowall::hex::encode(&scheme1.nonce),
        kem: scheme1.kem.clone(),
        slots,
        slots_mac: scheme1
            .slots_mac
            .as_ref()
            .map(|b| cardanowall::hex::encode(b)),
        passphrase,
    };
    serde_json::to_string(&json).map_err(|_| IpcError::internal())
}

/// The `enc` block of a JSON from [`envelope_to_json`]. One that is sealed both ways, or
/// neither, is not one: the record would not be what was sealed.
pub(super) fn envelope_from_json(json: &str) -> Result<EncryptionEnvelope, IpcError> {
    let parsed: EnvelopeJson = serde_json::from_str(json).map_err(|_| IpcError::internal())?;
    let nonce = cardanowall::hex::decode(&parsed.nonce).map_err(|_| IpcError::internal())?;

    if let Some(pw) = parsed.passphrase {
        if parsed.kem.is_some() || parsed.slots.is_some() || parsed.slots_mac.is_some() {
            return Err(IpcError::internal());
        }
        return Ok(EncryptionEnvelope::Scheme1(EncScheme1 {
            scheme: parsed.scheme,
            aead: parsed.aead,
            nonce,
            kem: None,
            slots: None,
            slots_mac: None,
            passphrase: Some(cardanowall::poe_standard::PassphraseBlock {
                alg: pw.alg,
                salt: cardanowall::hex::decode(&pw.salt).map_err(|_| IpcError::internal())?,
                params: vec![
                    ("m".to_string(), pw.m),
                    ("t".to_string(), pw.t),
                    ("p".to_string(), pw.p),
                ],
            }),
        }));
    }

    let slots = parsed
        .slots
        .ok_or_else(IpcError::internal)?
        .into_iter()
        .map(|s| {
            Ok(Slot {
                epk: hex_opt(s.epk)?,
                kem_ct: hex_opt(s.kem_ct)?,
                wrap: hex_opt(s.wrap)?,
            })
        })
        .collect::<Result<Vec<_>, IpcError>>()?;
    let slots_mac = parsed.slots_mac.ok_or_else(IpcError::internal)?;
    Ok(EncryptionEnvelope::Scheme1(EncScheme1 {
        scheme: parsed.scheme,
        aead: parsed.aead,
        nonce,
        kem: parsed.kem,
        slots: Some(slots),
        slots_mac: Some(cardanowall::hex::decode(&slots_mac).map_err(|_| IpcError::internal())?),
        passphrase: None,
    }))
}

/// Decode an optional hex field.
fn hex_opt(value: Option<String>) -> Result<Option<Vec<u8>>, IpcError> {
    match value {
        Some(hex) => Ok(Some(
            cardanowall::hex::decode(&hex).map_err(|_| IpcError::internal())?,
        )),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_sealed_file_does_not_take_the_last_of_the_disk() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = File::create(dir.path().join("sealed")).unwrap();
        let room = Room::in_folder(dir.path()).on_disk(|_| Ok(0));
        let mut sealed = HashingWriter::new(file, room);
        let mebibyte = vec![7; 1024 * 1024];
        for _ in 0..64 {
            sealed.write_all(&mebibyte).unwrap();
        }
        let refused = sealed.write_all(&[7]).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull);
    }
}
