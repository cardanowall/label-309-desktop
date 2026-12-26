//! Opening the file a record names: get a copy of it, decrypt it if it is sealed,
//! compare it with the record, and only then hand it to the window.
//!
//! ## No network and no decryption under the session lock
//!
//! For a file sealed to an identity the open runs inside
//! [`crate::state::AppState::with_recipient_keys_for`]. That holds the lock of the
//! session only to derive the keys of the one identity, and releases it before the
//! open begins. The keys cannot leave it and are wiped when it returns.
//!
//! What an open returns is a [`ReadyPreview`], and nothing can be shown with that
//! alone. The token for the window is made after the job has ended, and only if the
//! vault is still in the state the open began in: a job that was cancelled keeps
//! running, so nothing it does may publish content.
//!
//! ## Nothing is shown before it was compared
//!
//! A [`ReadyPreview`] exists only for content with every hash the record names. Content
//! that has not, or a copy that was altered, is dropped, and no copy of it stays in the
//! cache. [`acquire`] is where that happens.

pub mod acquire;
pub mod detect;
pub mod network;
pub mod opened;
mod picture;
pub mod scratch;
pub mod spill;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeMap;

use zeroize::Zeroizing;

use cardanowall::poe_standard::{
    validate_poe_record, ItemEntry, ValidateResult, ValidatorOptions, ValidatorRole,
};
use cardanowall::sealed_poe::{
    EciesSealedPoeError, EciesSealedPoeErrorCode, PassphraseSealedEnvelope, SealedEnvelope,
    SealedOpenFailureReason,
};

use crate::open::detect::{detect_file_type, DetectedFileType, PreviewRender, DETECT_HEAD_BYTES};
use crate::open::spill::ContentFile;
use crate::record_view::{envelope_from_item, passphrase_envelope_from_item};

/// The largest file that is opened, as it is stored. Nothing limits what is published, so
/// this is far above that and stops only a gateway that never ends its answer: the disk is
/// what a large file needs, never memory.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

/// The largest sealed copy whose content is decrypted into memory. What is larger is
/// decrypted into a nameless file.
pub const MAX_IN_MEMORY_BYTES: usize = 64 * 1024 * 1024;

/// The largest content the window shows as a whole. It holds a document, a text or a
/// picture in memory, so a larger one can only be saved. A film or a recording has no
/// limit: its player reads it in parts.
pub const MAX_INLINE_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

/// A terminal failure of the open path. Each variant maps to a stable
/// [`crate::ipc::error::IpcError`] code at the command layer; none carries
/// plaintext or key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The record is not valid: the row that holds it is damaged.
    InvalidRecord,
    /// The requested item index is out of range for the record.
    ItemOutOfRange,
    /// The item carries no sealed-recipient envelope (a public item, or an
    /// opaque envelope under an unsupported KEM).
    NotSealed,
    /// The item IS sealed (a recipient- or passphrase-sealed envelope) and so
    /// cannot be opened by the public-content path — it routes to the recipient
    /// or passphrase open instead. The mirror of [`Self::NotSealed`] for the
    /// public path.
    NotPublic,
    /// A public item that commits only a hash: it carries no off-chain URIs, so
    /// there is no file to fetch, preview, or save. An availability-shaped
    /// outcome the UI surfaces as "this record stores only a hash".
    NoContent,
    /// The envelope is not addressed to this identity's recipient keys.
    WrongRecipientKey,
    /// The on-chain header (slot set + MAC) failed to authenticate — terminal
    /// across every blob source.
    TamperedHeader,
    /// Every copy that was found is something else than the record describes: it was
    /// altered, or it is another file.
    WrongContent,
    /// A passphrase open's single generic rejection: the wrong passphrase OR
    /// tampered/corrupted data — the passphrase construction makes the two
    /// indistinguishable by design, so the copy must never claim to know which.
    PassphraseRejected,
    /// A committed hash used an algorithm this build does not implement, so the
    /// recipient-verifier verdict cannot be reached.
    UnsupportedHashAlg,
    /// No gateway has the file. That says nothing about the record.
    CiphertextUnavailable,
    /// No gateway that may be contacted has the file, and there is one that must not
    /// be.
    ServiceIndependenceViolation,
    /// The file is larger than [`MAX_FILE_BYTES`].
    TooLarge,
    /// The open was cancelled (the worker token tripped). A non-error outcome the
    /// caller surfaces as "cancelled / retry".
    Cancelled,
    /// The disk of this device failed, or has no room for the file.
    DiskFailed,
    /// An unexpected internal failure.
    Internal,
}

/// An item's envelope-agnostic open inputs, resolved from the immutable record
/// CBOR: its ordered URI list, its committed hash map, and the item itself
/// (from which each path resolves its envelope class). The recipient path and the
/// passphrase path both resolve THIS first, then each resolves its own envelope
/// class on top — one loader, two envelope resolutions.
pub struct ItemSource {
    /// The item's ordered off-chain URI list (the authoritative ciphertext
    /// sources). Empty when the item carries no URIs.
    pub uris: Vec<String>,
    /// The item's committed content-hash map, bound into the envelope transcript
    /// and checked against the recovered plaintext.
    pub hashes: BTreeMap<String, Vec<u8>>,
    /// The full item.
    pub item: ItemEntry,
}

/// A recipient-sealed item resolved from the immutable record CBOR, ready for
/// the open walk: its discriminated envelope plus the envelope-agnostic source.
pub struct ResolvedItem {
    /// The discriminated sealed envelope projected from the item's `enc` block.
    pub envelope: SealedEnvelope,
    /// The item's ordered off-chain URI list (the authoritative ciphertext
    /// sources). Empty when the item carries no URIs.
    pub uris: Vec<String>,
    /// The item's committed content-hash map, bound into the slots transcript and
    /// checked against the recovered plaintext.
    pub hashes: BTreeMap<String, Vec<u8>>,
}

/// A passphrase-sealed item resolved from the immutable record CBOR: the wire
/// KDF/envelope fields plus the envelope-agnostic source.
pub struct ResolvedPassphraseItem {
    /// The passphrase envelope fields projected from the item's `enc` block.
    pub envelope: PassphraseSealedEnvelope,
    /// The envelope-agnostic open inputs (URIs, hashes, the item).
    pub source: ItemSource,
}

/// A PUBLIC (unsealed) item resolved from the immutable record CBOR: its ordered
/// off-chain URI list and its committed hashes. There is no envelope and no key: the
/// hashes are all that tells the file from another one.
pub struct ResolvedPublicItem {
    /// The item's ordered off-chain URI list (the authoritative content sources).
    /// Guaranteed non-empty by [`resolve_public_item`] (a hash-only item is
    /// [`OpenError::NoContent`], never a `ResolvedPublicItem`).
    pub uris: Vec<String>,
    /// The item's committed content hashes, as the record lists them.
    pub hashes: Vec<(String, Vec<u8>)>,
}

/// The content of an opened item: in memory, or in a file on the disk.
///
/// It was compared with every hash the record names before this was made. Content that
/// was sealed and is on the disk is in a nameless file, so dropping it frees the file;
/// content in memory is wiped.
pub enum PreviewSource {
    /// The whole content in memory.
    Buffered(Zeroizing<Vec<u8>>),
    /// The content on the disk.
    OnDisk(ContentFile),
}

impl PreviewSource {
    /// The size of the content.
    #[must_use]
    pub fn len(&self) -> u64 {
        match self {
            PreviewSource::Buffered(b) => b.len() as u64,
            PreviewSource::OnDisk(r) => r.len(),
        }
    }

    /// Whether the plaintext is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes from `start` to `end`, both included and both within the
    /// content. A file gives at most
    /// [`MAX_RESPONSE_WINDOW_BYTES`](spill::MAX_RESPONSE_WINDOW_BYTES) of them,
    /// counted from `start`. `None` when the disk could not be read.
    #[must_use]
    pub fn window(&self, start: u64, end: u64) -> Option<Zeroizing<Vec<u8>>> {
        match self {
            PreviewSource::Buffered(b) => {
                Some(Zeroizing::new(b[start as usize..=end as usize].to_vec()))
            }
            PreviewSource::OnDisk(r) => r.read_window(start, end).ok().map(Zeroizing::new),
        }
    }

    /// All of it in one buffer. `None` when the disk could not be read, and for a
    /// file larger than [`MAX_INLINE_PREVIEW_BYTES`]: only a film or a recording
    /// is shown at that size, and its player reads it in ranges.
    #[must_use]
    pub fn whole(&self) -> Option<Zeroizing<Vec<u8>>> {
        let len = self.len();
        if matches!(self, PreviewSource::OnDisk(_)) && len > MAX_INLINE_PREVIEW_BYTES {
            return None;
        }
        let mut whole = Zeroizing::new(Vec::with_capacity(usize::try_from(len).ok()?));
        while (whole.len() as u64) < len {
            // Never empty: the range asked for is not.
            let next = self.window(whole.len() as u64, len - 1)?;
            whole.extend_from_slice(&next);
        }
        Some(whole)
    }
}

/// An opened item's verified content and how to show it.
///
/// Non-`Clone` and redacted `Debug`, so the plaintext cannot be duplicated or
/// logged. It is held only while the vault stays in the state it was opened under
/// (see [`opened`]); otherwise it is dropped.
pub struct ReadyPreview {
    /// The unlock generation in force when the open began.
    pub generation: u64,
    /// The verified content.
    pub source: PreviewSource,
    /// How the webview should render the bytes.
    pub render: PreviewRender,
    /// What the content is: extension, MIME, label, and whether it may be unsafe.
    pub detected: DetectedFileType,
}

impl ReadyPreview {
    /// `source`, opened under `generation`: what it is, and how the window shows it.
    ///
    /// # Errors
    ///
    /// [`OpenError::DiskFailed`] when the content cannot be read back.
    pub(crate) fn of(generation: u64, source: PreviewSource) -> Result<Self, OpenError> {
        let size = source.len();
        let head = match size.min(DETECT_HEAD_BYTES as u64) {
            0 => Zeroizing::default(),
            head => source.window(0, head - 1).ok_or(OpenError::DiskFailed)?,
        };
        let detected = detect_file_type(&head);
        let render = match detected.render {
            render @ (PreviewRender::Audio | PreviewRender::Video | PreviewRender::None) => render,
            _ if size > MAX_INLINE_PREVIEW_BYTES => PreviewRender::TooLarge,
            PreviewRender::Raster => match picture::fits(&source) {
                Some(true) => PreviewRender::Raster,
                Some(false) => PreviewRender::TooLarge,
                None => PreviewRender::None,
            },
            render => render,
        };
        Ok(Self {
            generation,
            source,
            render,
            detected,
        })
    }
}

impl std::fmt::Debug for ReadyPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let place = match self.source {
            PreviewSource::Buffered(_) => "memory",
            PreviewSource::OnDisk(_) => "disk",
        };
        f.debug_struct("ReadyPreview")
            .field("generation", &self.generation)
            .field("source", &place)
            .field("plaintext", &"<redacted>")
            .field("render", &self.render)
            .field("ext", &self.detected.ext)
            .field("size", &self.source.len())
            .finish()
    }
}

/// Resolve a sealed item from the immutable record CBOR.
///
/// `metadata_cbor` is already 64 KiB-bounded at ingest; validating it here again reads
/// the item from the record itself and never from what the database says of it.
///
/// # Errors
///
/// - [`OpenError::InvalidRecord`] when the CBOR is no valid record.
/// - [`OpenError::ItemOutOfRange`] when `item_idx` is past the record's items.
/// - [`OpenError::NotSealed`] when the item carries no sealed-recipient envelope.
pub fn resolve_sealed_item(
    metadata_cbor: &[u8],
    item_idx: usize,
) -> Result<ResolvedItem, OpenError> {
    let source = resolve_item_source(metadata_cbor, item_idx)?;
    let envelope = envelope_from_item(&source.item).ok_or(OpenError::NotSealed)?;
    Ok(ResolvedItem {
        envelope,
        uris: source.uris,
        hashes: source.hashes,
    })
}

/// Resolve a passphrase-sealed item from the immutable record CBOR: the same
/// envelope-agnostic loader as [`resolve_sealed_item`], with the passphrase
/// envelope classification on top.
///
/// # Errors
///
/// - [`OpenError::InvalidRecord`] when the CBOR is no valid record.
/// - [`OpenError::ItemOutOfRange`] when `item_idx` is past the record's items.
/// - [`OpenError::NotSealed`] when the item carries no passphrase envelope (a
///   public or recipient-sealed item).
pub fn resolve_passphrase_item(
    metadata_cbor: &[u8],
    item_idx: usize,
) -> Result<ResolvedPassphraseItem, OpenError> {
    let source = resolve_item_source(metadata_cbor, item_idx)?;
    let envelope = passphrase_envelope_from_item(&source.item).ok_or(OpenError::NotSealed)?;
    Ok(ResolvedPassphraseItem { envelope, source })
}

/// Resolve a PUBLIC (unsealed) item from the immutable record CBOR: the same
/// envelope-agnostic loader as [`resolve_sealed_item`], asserting the item is not
/// sealed and carries content.
///
/// The item must (a) carry no `enc` block — a recipient- or passphrase-sealed
/// item routes to its own open path, so a sealed item here is
/// [`OpenError::NotPublic`] — and (b) carry at least one off-chain URI, since a
/// hash-only public record has nothing to fetch ([`OpenError::NoContent`]). No
/// envelope is projected and no key material is touched: the public plaintext is
/// verified against the item's committed `hashes` in [`acquire::open_public`].
///
/// # Errors
///
/// - [`OpenError::InvalidRecord`] when the CBOR is no valid record.
/// - [`OpenError::ItemOutOfRange`] when `item_idx` is past the record's items.
/// - [`OpenError::NotPublic`] when the item carries any `enc` block (it is sealed).
/// - [`OpenError::NoContent`] when the item commits only a hash (no URIs).
pub fn resolve_public_item(
    metadata_cbor: &[u8],
    item_idx: usize,
) -> Result<ResolvedPublicItem, OpenError> {
    let source = resolve_item_source(metadata_cbor, item_idx)?;
    if source.item.enc.is_some() {
        return Err(OpenError::NotPublic);
    }
    if source.uris.is_empty() {
        return Err(OpenError::NoContent);
    }
    Ok(ResolvedPublicItem {
        uris: source.uris,
        hashes: source.item.hashes,
    })
}

/// The envelope-agnostic half of item resolution: validate the record again, load the
/// item, and project its URIs + committed hashes. Shared by all the open paths so the
/// loader can never fork.
///
/// The record may have an envelope that this version does not know. That one does not open,
/// and says nothing against the other items, so the record is judged as anyone would.
///
/// # Errors
///
/// [`OpenError::InvalidRecord`] / [`OpenError::ItemOutOfRange`] as on
/// [`resolve_sealed_item`].
pub fn resolve_item_source(metadata_cbor: &[u8], item_idx: usize) -> Result<ItemSource, OpenError> {
    let options = ValidatorOptions {
        role: ValidatorRole::Public,
        ..ValidatorOptions::default()
    };
    let record = match validate_poe_record(metadata_cbor, &options) {
        ValidateResult::Ok { record, .. } => *record,
        ValidateResult::Fail { .. } => return Err(OpenError::InvalidRecord),
    };
    let items = record.items.unwrap_or_default();
    let item = items
        .get(item_idx)
        .ok_or(OpenError::ItemOutOfRange)?
        .clone();
    let uris = item.uris.clone().unwrap_or_default();
    let hashes = item.hashes.iter().cloned().collect();
    Ok(ItemSource { uris, hashes, item })
}

/// Map the reason a sealed item did not open onto the terminal [`OpenError`].
pub(crate) fn open_error_for_reason(reason: SealedOpenFailureReason) -> OpenError {
    match reason {
        SealedOpenFailureReason::WrongRecipientKey => OpenError::WrongRecipientKey,
        SealedOpenFailureReason::TamperedHeader => OpenError::TamperedHeader,
        SealedOpenFailureReason::TamperedCiphertext
        | SealedOpenFailureReason::ContentHashMismatch => OpenError::WrongContent,
    }
}

/// Map an open the SDK refused before any decryption (a fault in the envelope or
/// in the item's hashes) onto an [`OpenError`]: a committed hash algorithm this
/// build cannot compute is its own verdict; anything else is `otherwise`, the
/// calling path's malformed-envelope error.
pub(crate) fn open_error_for_refusal(
    refused: &EciesSealedPoeError,
    otherwise: OpenError,
) -> OpenError {
    match refused.code {
        EciesSealedPoeErrorCode::UnsupportedHashAlg => OpenError::UnsupportedHashAlg,
        _ => otherwise,
    }
}
