//! Plain row structs for the local schema.
//!
//! These are DB-internal: they carry no `specta::Type` / `Serialize` derive
//! because they never cross the IPC boundary. The public DTOs the command layer
//! returns are defined where their commands live. Times are unix seconds; hex fields are lowercase; `*_json` fields hold JSON text.

use super::drafts::{DraftKind, DraftPayload};
use crate::network::DeploymentNetwork;

/// A saved gateway connection (`provider`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    /// UUID v4 primary key.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Gateway base URL.
    pub base_url: String,
    /// Keychain locator for the API key, or `None` if no key is set.
    pub api_key_ref: Option<String>,
    /// Which account the key leads to, or led to where it came from: see
    /// [`account_with`](crate::provider::account_with).
    pub account: Option<String>,
    /// Conformance/probe result JSON, when known.
    pub capabilities_json: Option<String>,
    /// Health-probe result JSON, when known.
    pub health_json: Option<String>,
    /// Whether this is the active provider.
    pub is_active: bool,
    /// Creation time (unix seconds).
    pub created_at: i64,
}

/// A row of the vault projection (`identity_meta`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityMetaRow {
    /// The vault projection's stable id (UUID).
    pub id: String,
    /// Ed25519 signing public key (hex).
    pub ed25519_pub: String,
    /// X25519 KEM public key (hex), when derived.
    pub x25519_pub: Option<String>,
    /// X-Wing hybrid KEM public key (hex), when derived.
    pub xwing_pub: Option<String>,
    /// Grouped short fingerprint tag.
    pub fingerprint: String,
    /// `age1…` classical recipient string, when derived.
    pub age_recipient: Option<String>,
    /// `age1pqc1…` hybrid recipient string, when derived.
    pub age1pqc_recipient: Option<String>,
    /// Whether the identity is archived.
    pub archived: bool,
    /// Creation time (unix seconds).
    pub created_at: i64,
}

/// A public record (`record`), with what is worked out from the tables beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbRecord {
    /// The record's place in the order of arrival.
    pub mirror_seq: i64,
    /// 64-hex transaction hash.
    pub tx_hash: String,
    /// The SHA-256 of its bytes (hex).
    pub sha256: String,
    /// The chain it is on.
    pub network: DeploymentNetwork,
    /// The height of its block.
    pub block_height: i64,
    /// When its block was made (unix seconds).
    pub block_time: i64,
    /// How deep the block lies, itself included.
    pub num_confirmations: i64,
    /// Who can read its files: the bits of [`super::records::kind`].
    pub kinds: i64,
    /// How many content items there are.
    pub item_count: i64,
    /// How many recipients the sealed items go to.
    pub slot_count: i64,
    /// The key algorithm of the sealed items, by its name in the registry.
    pub kem: Option<String>,
    /// The first key with a valid signature (hex).
    pub signer_ed25519: Option<String>,
    /// The transaction whose record this one says it replaces.
    pub supersedes_tx: Option<String>,
}

/// A slot of a sealed record that an identity can open (`inbox_match`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxMatch {
    /// The record's place in the order of arrival.
    pub mirror_seq: i64,
    /// The item.
    pub item_idx: i64,
    /// The slot in the item's envelope.
    pub slot_idx: i64,
    /// The identity that can open it.
    pub identity_id: String,
}

/// A Sent-ledger row (`sent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRow {
    /// Opaque gateway publish id (primary key).
    pub poe_id: String,
    /// The chain it was published to.
    pub network: DeploymentNetwork,
    /// Transaction hash, set on confirm.
    pub tx_hash: Option<String>,
    /// Provider the publish went to; `None` after that provider is removed
    /// (`ON DELETE SET NULL`) — Sent history outlives the provider connection.
    pub provider_id: Option<String>,
    /// Authoring identity id; `None` after that identity is pruned
    /// (`ON DELETE SET NULL`) — Sent history outlives the identity.
    pub identity_id: Option<String>,
    /// Lifecycle status.
    pub status: String,
    /// Whether it is sealed and how, as [`scheme`](super::sent::scheme) has it.
    pub scheme: i64,
    /// Whether the record is signed.
    pub signed: bool,
    /// How many files the record has. A batch of leaves is none.
    pub item_count: i64,
    /// The addresses it was sealed to as a JSON list, when it was sealed to any.
    pub recipients_json: Option<String>,
    /// What it cost in all (USD micros), storage included, when known.
    pub cost_usd_micros: Option<i64>,
    /// Balance after the debit (USD micros), when known.
    pub balance_after: Option<i64>,
    /// Creation time (unix seconds).
    pub created_at: i64,
    /// Confirmation time (unix seconds), when confirmed.
    pub confirmed_at: Option<i64>,
    /// RFC 7807 failure code, when failed.
    pub failure_code: Option<String>,
    /// The exact published canonical-CBOR record bytes — the anchor for the local
    /// byte-compare. Public chain-bound metadata; `None` until published.
    pub record_cbor: Option<Vec<u8>>,
    /// Lowercase `hex(sha256(record_cbor))` — the displayed content key; `None`
    /// until published.
    pub record_sha256: String,
    /// Hex tx hash this record supersedes, `None` when none.
    pub supersedes_tx: Option<String>,
    /// Whether its transaction, read from the chain, has the bytes that were published.
    /// `None` until an explorer has shown it.
    pub chain_verified: Option<bool>,
    /// When that was found out (unix seconds).
    pub chain_verified_at: Option<i64>,
    /// Why it does not have them, if so: a code for technical details.
    pub chain_mismatch: Option<String>,
}

/// An address-book entry (`contact`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    /// Correspondent's Ed25519 signing key (hex; primary key).
    pub ed25519_pub: String,
    /// Display label.
    pub label: String,
    /// Derived fingerprint.
    pub fingerprint: String,
    /// `age1…` classical recipient, vouched out-of-band, when known.
    pub x25519_recipient: Option<String>,
    /// `age1pqc1…` hybrid recipient, when known.
    pub xwing_recipient: Option<String>,
    /// Provenance string for the verification.
    pub verified_via: Option<String>,
    /// Verification time (unix seconds), when verified.
    pub verified_at: Option<i64>,
    /// Free-form notes.
    pub notes: Option<String>,
    /// When the contact was added (unix seconds).
    pub added_at: i64,
}

/// A draft of the composer (`draft`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRow {
    /// A UUID.
    pub id: String,
    pub kind: DraftKind,
    pub payload: DraftPayload,
    /// The typed lines of its Merkle batch, as they were typed.
    pub merkle_text: String,
    /// When it was saved last (unix seconds).
    pub updated_at: i64,
}

/// A draft in the list of them, without the typed lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedDraft {
    pub id: String,
    pub kind: DraftKind,
    pub payload: DraftPayload,
    /// How many leaves the typed lines are.
    pub merkle_lines: u32,
    pub updated_at: i64,
}

/// What is in the composer and saved nowhere else (`composition`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composition {
    /// The draft it was made from.
    pub draft_id: Option<String>,
    pub payload: DraftPayload,
    pub merkle_text: String,
    pub updated_at: i64,
}
