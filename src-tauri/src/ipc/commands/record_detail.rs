//! The full record-detail read-model: one command that decodes a stored record's
//! canonical CBOR once and projects EVERY structurally-present facet for the detail
//! panes.
//!
//! Both detail surfaces — the Inbox (recipient verifier, can decrypt) and the
//! Explorer (public verifier, no decrypt) — render the same record, so they read
//! the same projection. The thin browse/inbox DTOs are deliberate row summaries;
//! this is the substrate for the panes.
//!
//! Trust posture: every cryptographic claim is recomputed LOCALLY here. The
//! signer set comes from [`verify_record_signatures`] over the immutable stored
//! body (never the gateway's `signer_ed25519` claim); the encryption-envelope
//! facets are read from the structurally-validated `enc` block; the chain facts
//! (height / time / confirmations / supersedes) come from its row.
//! No secret material crosses the boundary — this is the public, recipient-blind
//! record surface, identical whether the vault is locked or unlocked.

use cardanowall::cose::decode_cose_sign1;
use cardanowall::poe_standard::{
    validate_poe_record, EncryptionEnvelope, ItemEntry, PoeRecord, ValidateResult, ValidatorOptions,
};
use cardanowall::verifier::signatures::verify_record_signatures;
use cardanowall::verifier::types::{CardanoNetwork, SignatureCheck};
use serde::Serialize;
use specta::Type;
use tauri::AppHandle;

use crate::db::models::DbRecord;
use crate::db::Database;
use crate::ipc::commands::explorer::RecordSummaryDto;
use crate::ipc::commands::supersede::SupersedeGraphDto;
use crate::ipc::commands::with_state;
use crate::ipc::error::IpcError;

/// COSE algorithm identifier for EdDSA (RFC 9053 §2.2) — the only signature
/// algorithm Label 309 v1 uses. Surfaced as a friendly name; any other identifier
/// falls back to its raw integer string.
const COSE_ALG_EDDSA: i64 = -8;

/// A digest of the content, with the name of its algorithm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct HashEntryDto {
    /// The hash algorithm name.
    pub alg: String,
    /// The digest, lowercase hex.
    pub digest_hex: String,
}

/// One top-level Merkle commitment, projected for the detail panes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MerkleCommitDto {
    /// The list-commitment algorithm name (e.g. `rfc9162-sha256`).
    pub alg: String,
    /// The Merkle root digest, lowercase hex.
    pub root_hex: String,
    /// The number of committed leaves, decimal string.
    pub leaf_count: String,
}

/// The record-level facets: version, the chain facts (from the mirror row), and
/// the structural extension/commitment fields decoded from the canonical CBOR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecordMetaDto {
    /// The record format version (`v`).
    pub v: String,
    /// The record's transaction hash.
    pub tx_hash: String,
    /// `hex(sha256(…))` of the record's bytes. A gateway may give others for the same
    /// transaction later.
    pub sha256: String,
    /// Block height (decimal string).
    pub block_height: String,
    /// Block time (unix seconds, decimal string).
    pub block_time: String,
    /// Confirmation depth (decimal string).
    pub num_confirmations: String,
    /// The raw tx hash this record claims to supersede (hex), when present. The
    /// VERIFIED-successor decision is the supersede graph's, not this projection's.
    pub supersedes_tx: Option<String>,
    /// The critical-extension names the record declares, possibly empty.
    pub crit: Vec<String>,
    /// The top-level Merkle commitments, possibly empty.
    pub merkle: Vec<MerkleCommitDto>,
}

/// One record-level signature, with its LOCALLY-computed verdict (never the
/// gateway's claim).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecordSignatureDto {
    /// The resolved signer Ed25519 public key, lowercase hex, when resolution
    /// succeeded.
    pub signer_ed25519: Option<String>,
    /// The signer-key resolution path (`in-signature-kid` / `wallet-inline-key`),
    /// when resolved.
    pub signer_type: Option<String>,
    /// The signature algorithm name (e.g. `EdDSA`), decoded from the COSE_Sign1
    /// protected header, when present.
    pub alg: Option<String>,
    /// The 4-state local verdict: `valid` | `unsupported` | `unresolved` |
    /// `invalid`.
    pub verdict: String,
}

impl RecordSignatureDto {
    /// Project one verified [`SignatureCheck`] plus its algorithm (decoded
    /// separately from the matching `sigs[]` COSE_Sign1) into the wire DTO.
    fn from_check(check: SignatureCheck, alg: Option<String>) -> Self {
        // Read the verdict (a borrow) before moving the owned fields out.
        let verdict = check.verdict_str().to_string();
        Self {
            signer_ed25519: check.signer_pub,
            signer_type: check.signer_type.map(|t| t.as_str().to_string()),
            alg,
            verdict,
        }
    }
}

/// The per-item encryption-envelope facets — the public, recipient-blind shape of
/// a sealed item's `enc` block. Present only for a scheme-1 envelope; an opaque
/// (unsupported-identifier) envelope or a public item carries `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct EnvelopeDto {
    /// The envelope scheme number (`1`).
    pub scheme: String,
    /// The AEAD / content-format identifier.
    pub aead: String,
    /// The KEM identifier (e.g. `x25519`, `mlkem768x25519`), when the envelope
    /// addresses recipients (absent for a passphrase-only block).
    pub kem: Option<String>,
    /// The AEAD nonce, lowercase hex.
    pub nonce_hex: String,
    /// The number of recipient slots — an anonymous count, NOT recipient
    /// identities. Decimal string.
    pub slot_count: String,
    /// Whether the envelope carries a passphrase stanza (a non-recipient unlock
    /// path).
    pub has_passphrase: bool,
    /// Whether the envelope is opaque — a valid record under identifiers this build
    /// does not model, so its structural surface is reported as unknown rather than
    /// decoded. Always `false` for a decoded scheme-1 envelope.
    pub opaque: bool,
}

/// One decoded item with its hashes, URIs, and (when sealed) its envelope facets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ItemDetailDto {
    /// The item index within the record.
    pub item_idx: u32,
    /// The item's committed content hashes (`alg` + lowercase-hex digest).
    pub hashes: Vec<HashEntryDto>,
    /// The item's storage URIs (`ar://…`, `ipfs://…`), possibly empty.
    pub uris: Vec<String>,
    /// The item's encryption-envelope facets, when the item is sealed.
    pub envelope: Option<EnvelopeDto>,
}

/// The full detail projection for one mirrored record — the substrate both detail
/// panes render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecordDetailFullDto {
    /// The record-level facets.
    pub record: RecordMetaDto,
    /// The record-level signatures with local verdicts, in `sigs[]` order.
    pub signatures: Vec<RecordSignatureDto>,
    /// The decoded items, in index order.
    pub items: Vec<ItemDetailDto>,
}

/// Everything a detail pane shows of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecordDetailDto {
    /// Its row in the lists.
    pub summary: RecordSummaryDto,
    /// What its bytes say.
    pub full: RecordDetailFullDto,
    /// The one it replaces, and those that replace it.
    pub graph: SupersedeGraphDto,
}

/// The record in a transaction, or `None` when it is not on this device. All of it is
/// read at one moment, so its parts are always of one gateway.
///
/// `requires_unlock = false`, not sensitive: a pure local read + structural
/// validation + signature verification over public chain bytes — no network, no
/// secret keys, no decryption. Safe while locked.
#[tauri::command]
pub async fn record_detail(
    app: AppHandle,
    tx_hash: String,
) -> Result<Option<RecordDetailDto>, IpcError> {
    with_state(&app, move |_, state| {
        read_detail(state.db(), &tx_hash.trim().to_ascii_lowercase())
            .map_err(|_| IpcError::internal())
    })
    .await
}

fn read_detail(db: &Database, tx_hash: &str) -> anyhow::Result<Option<RecordDetailDto>> {
    let stored = db.with_snapshot(|conn| {
        let shown = crate::provider::shown(conn)?;
        crate::db::records::get_with_body(conn, shown, tx_hash)?
            .map(|(record, body)| {
                let graph = crate::supersede::build_graph(conn, shown, tx_hash)?;
                Ok((record, body, graph))
            })
            .transpose()
    })?;
    let Some((record, body, graph)) = stored else {
        return Ok(None);
    };
    Ok(Some(RecordDetailDto {
        full: project_record_detail(&record, &body)?,
        summary: record.into(),
        graph: graph.into(),
    }))
}

/// Decode the record's canonical CBOR once and project the full detail.
///
/// A record is stored only after it passed validation, so a failure here means that its
/// bytes are damaged. Nothing is said of it then: without its body it would look like a
/// record that nobody signed.
fn project_record_detail(record: &DbRecord, body: &[u8]) -> anyhow::Result<RecordDetailFullDto> {
    match validate_poe_record(body, &ValidatorOptions::default()) {
        ValidateResult::Ok { record: parsed, .. } => Ok(RecordDetailFullDto {
            record: meta_from_row(record, &parsed),
            // A wallet signature is bound to the network of its transaction.
            signatures: project_signatures(&parsed, record.network.cardano_network()),
            items: project_items(&parsed),
        }),
        ValidateResult::Fail { .. } => anyhow::bail!("the stored bytes are no record"),
    }
}

/// Build the record-level meta from the row (height/time/confirmations/supersedes)
/// plus the structural fields off the validated record (`v`, `crit`, `merkle`). The
/// record body carries no anchor of its own.
fn meta_from_row(row: &DbRecord, parsed: &PoeRecord) -> RecordMetaDto {
    let crit = parsed.crit.clone().unwrap_or_default();
    let merkle = parsed
        .merkle
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|m| MerkleCommitDto {
            alg: m.alg.clone(),
            root_hex: cardanowall::hex::encode(&m.root),
            leaf_count: m.leaf_count.to_string(),
        })
        .collect();
    RecordMetaDto {
        v: parsed.v.to_string(),
        tx_hash: row.tx_hash.clone(),
        sha256: row.sha256.clone(),
        block_height: row.block_height.to_string(),
        block_time: row.block_time.to_string(),
        num_confirmations: row.num_confirmations.to_string(),
        supersedes_tx: row.supersedes_tx.clone(),
        crit,
        merkle,
    }
}

/// Verify the record's signatures LOCALLY and project each, pairing every verdict
/// with the algorithm decoded from its own `sigs[]` COSE_Sign1.
///
/// [`verify_record_signatures`] returns one [`SignatureCheck`] per `sigs[]` entry
/// in order, so the algorithm is read from the same-index entry.
fn project_signatures(parsed: &PoeRecord, network: CardanoNetwork) -> Vec<RecordSignatureDto> {
    let sigs = parsed.sigs.as_deref().unwrap_or(&[]);
    verify_record_signatures(parsed, network)
        .into_iter()
        .map(|check| {
            // The algorithm is a display facet, decoded from the matching COSE
            // structure; a malformed structure simply yields no algorithm name.
            let alg = sigs
                .get(check.index)
                .and_then(|sig| signature_alg_name(&sig.cose_sign1));
            RecordSignatureDto::from_check(check, alg)
        })
        .collect()
}

/// The friendly algorithm name from a COSE_Sign1's protected header, or `None`
/// when the structure does not decode. `-8` maps to `EdDSA`; any other identifier
/// is surfaced as its raw integer string so an unexpected algorithm is still
/// visible rather than hidden.
fn signature_alg_name(cose_sign1: &[u8]) -> Option<String> {
    let decoded = decode_cose_sign1(cose_sign1).ok()?;
    let alg = decoded.protected_header.alg()?;
    Some(if alg == COSE_ALG_EDDSA {
        "EdDSA".to_string()
    } else {
        alg.to_string()
    })
}

/// Project each validated item to its detail DTO: hashes, URIs, and the envelope
/// facets when sealed.
fn project_items(parsed: &PoeRecord) -> Vec<ItemDetailDto> {
    parsed
        .items
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(idx, item)| ItemDetailDto {
            item_idx: u32::try_from(idx).unwrap_or(u32::MAX),
            hashes: item
                .hashes
                .iter()
                .map(|(alg, digest)| HashEntryDto {
                    alg: alg.clone(),
                    digest_hex: cardanowall::hex::encode(digest),
                })
                .collect(),
            uris: item.uris.clone().unwrap_or_default(),
            envelope: envelope_facets(item),
        })
        .collect()
}

/// The public envelope facets of an item's `enc` block, or `None` for a public
/// item. A scheme-1 envelope decodes to its scheme/aead/kem/nonce/slot-count/
/// passphrase facts; an opaque envelope (unsupported identifiers, preserved
/// verbatim in the CBOR) reports its presence with `opaque = true` and no decoded
/// fields, so the pane states "encrypted under identifiers this build does not
/// model" rather than hiding it.
fn envelope_facets(item: &ItemEntry) -> Option<EnvelopeDto> {
    match item.enc.as_ref()? {
        EncryptionEnvelope::Scheme1(enc) => Some(EnvelopeDto {
            scheme: enc.scheme.to_string(),
            aead: enc.aead.clone(),
            kem: enc.kem.clone(),
            nonce_hex: cardanowall::hex::encode(&enc.nonce),
            slot_count: enc.slots.as_ref().map_or(0, Vec::len).to_string(),
            has_passphrase: enc.passphrase.is_some(),
            opaque: false,
        }),
        EncryptionEnvelope::Opaque(_) => Some(EnvelopeDto {
            scheme: String::new(),
            aead: String::new(),
            kem: None,
            nonce_hex: String::new(),
            slot_count: "0".to_string(),
            has_passphrase: false,
            opaque: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    use cardanowall::cbor::CborValue;
    use cardanowall::cose::{cose_sign1_label309_build, CoseHeader, Label309Signer};
    use cardanowall::poe_standard::{
        encode_poe_record, encode_record_body_for_signing, EncScheme1, EncodeRecordOptions,
        EncryptionEnvelope, ItemEntry, PoeRecord, SigEntry, Slot,
    };
    use cardanowall::sealed_poe::{
        ecies_sealed_poe_wrap, SealedEnvelope, SealedKem, SealedSlots, WrapArgs,
    };
    use cardanowall::seed_derive::{derive_ed25519_keypair, derive_x25519_keypair};

    use crate::network::DeploymentNetwork;

    /// COSE protected-header label for the signature algorithm (`alg`).
    const COSE_LABEL_ALG: i64 = 1;
    /// COSE protected-header label for the key id (`kid`, the raw Ed25519 pubkey).
    const COSE_LABEL_KID: i64 = 4;

    /// A valid Label 309 `ar://` URI: `ar://` + 43 base64url-no-pad chars (a 32-byte
    /// txid), so the structural validator's `^ar://[A-Za-z0-9_-]{43}$` accepts it.
    fn ar_uri(tag: &str) -> String {
        use base64::Engine;
        let txid = cardanowall::hash::sha256(tag.as_bytes());
        format!(
            "ar://{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(txid)
        )
    }

    /// The row of a record in a block.
    fn row() -> DbRecord {
        DbRecord {
            mirror_seq: 1,
            tx_hash: "ab".repeat(32),
            network: DeploymentNetwork::Mainnet,
            block_height: 100,
            block_time: 1_700_000_000,
            num_confirmations: 12,
            kinds: 2,
            item_count: 1,
            slot_count: 1,
            kem: Some("x25519".to_string()),
            signer_ed25519: None,
            supersedes_tx: None,
            sha256: "cd".repeat(32),
        }
    }

    /// Build a single sealed item from a sealed envelope (the X25519 arm), carrying
    /// one committed hash and an `ar://` URI.
    fn item_from_sealed(envelope: &SealedEnvelope, hashes: BTreeMap<String, Vec<u8>>) -> ItemEntry {
        let slots = match &envelope.slots {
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
        ItemEntry {
            hashes: hashes.into_iter().collect(),
            uris: Some(vec![ar_uri("blob")]),
            enc: Some(EncryptionEnvelope::Scheme1(EncScheme1 {
                scheme: u64::try_from(envelope.scheme).unwrap(),
                aead: envelope.aead.clone(),
                nonce: envelope.nonce.clone(),
                kem: Some(envelope.kem.clone()),
                slots: Some(slots),
                slots_mac: Some(envelope.slots_mac.clone()),
                passphrase: None,
            })),
        }
    }

    /// A signed, sealed single-item record: signer = `signer_seed`, recipient =
    /// `recipient_seed`'s X25519 key, with a genuine path-1 COSE_Sign1 authorship
    /// signature over the canonical body. Returns the canonical CBOR, as the mirror
    /// stores it.
    fn signed_sealed_record(signer_seed: &[u8; 32], recipient_seed: &[u8; 32]) -> Vec<u8> {
        let recipient = derive_x25519_keypair(recipient_seed).unwrap();
        let hashes: BTreeMap<String, Vec<u8>> = [(
            "sha2-256".to_string(),
            cardanowall::hash::sha256(b"hello world").to_vec(),
        )]
        .into();
        let sealed = ecies_sealed_poe_wrap(WrapArgs {
            plaintext: b"hello world",
            hashes: &hashes,
            recipient_public_keys: &[recipient.public_key.to_vec()],
            kem: SealedKem::X25519,
        })
        .unwrap();
        let record = PoeRecord {
            v: 1,
            items: Some(vec![item_from_sealed(&sealed.envelope, hashes)]),
            ..PoeRecord::default()
        };
        // Attach a genuine path-1 (embedded `kid`) authorship signature.
        let kp = derive_ed25519_keypair(signer_seed).unwrap();
        let body =
            encode_record_body_for_signing(&record, &EncodeRecordOptions::default()).unwrap();
        let protected = CoseHeader::new()
            .with_int(COSE_LABEL_ALG, CborValue::int(COSE_ALG_EDDSA))
            .with_int(COSE_LABEL_KID, CborValue::bytes(kp.public_key.to_vec()));
        let cose = cose_sign1_label309_build(
            &protected,
            &CoseHeader::new(),
            &body,
            Label309Signer::Seed(&kp.secret_key),
        )
        .unwrap();
        let mut signed = record;
        signed.sigs = Some(vec![SigEntry {
            cose_sign1: cose,
            cose_key: None,
        }]);
        encode_poe_record(&signed, &EncodeRecordOptions::default()).unwrap()
    }

    #[test]
    fn projects_meta_signatures_and_sealed_envelope() {
        let cbor = signed_sealed_record(&[0x11; 32], &[0x42; 32]);
        let detail = project_record_detail(&row(), &cbor).unwrap();

        // Record meta carries the chain facts from the row + v from the body.
        assert_eq!(detail.record.v, "1");
        assert_eq!(detail.record.block_height, "100");
        assert_eq!(detail.record.block_time, "1700000000");
        assert_eq!(detail.record.num_confirmations, "12");

        // The signature verified locally (the signer holds the key) and resolves to
        // an Ed25519 signer with an EdDSA algorithm.
        assert_eq!(detail.signatures.len(), 1);
        let sig = &detail.signatures[0];
        assert_eq!(sig.verdict, "valid");
        assert_eq!(sig.alg.as_deref(), Some("EdDSA"));
        assert!(sig.signer_ed25519.is_some());
        assert_eq!(sig.signer_type.as_deref(), Some("in-signature-kid"));

        // The single item carries its committed hash and the sealed-envelope facets.
        assert_eq!(detail.items.len(), 1);
        let item = &detail.items[0];
        assert_eq!(item.item_idx, 0);
        assert_eq!(item.hashes.len(), 1);
        assert_eq!(item.hashes[0].alg, "sha2-256");
        assert_eq!(item.uris, vec![ar_uri("blob")]);
        let env = item
            .envelope
            .as_ref()
            .expect("a sealed item has an envelope");
        assert!(!env.opaque);
        assert_eq!(env.kem.as_deref(), Some("x25519"));
        assert_eq!(env.slot_count, "1");
        assert!(!env.has_passphrase);
        assert!(!env.nonce_hex.is_empty());
    }

    #[test]
    fn a_damaged_record_is_not_shown_as_an_unsigned_one_without_files() {
        assert!(project_record_detail(&row(), &[0xa0]).is_err());
    }
}
