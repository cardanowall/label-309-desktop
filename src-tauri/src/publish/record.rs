//! The record of a part, built from what was written down of it.

use std::collections::BTreeMap;

use cardanowall::client::off_host_sign::{assemble_cose_sign1, prepare_sig_structure};
use cardanowall::merkle::{merkle_root, MERKLE_ALG_ID};
use cardanowall::poe_standard::{
    encode_poe_record, EncodeRecordOptions, ItemEntry, MerkleCommit, PoeRecord,
};
use sha2::{Digest, Sha256};

use super::plan::{PartPlan, PlannedFile};
use super::seal::envelope_from_json;
use super::SigningProvider;
use crate::db::publications::PartFile;
use crate::ipc::error::{IpcError, IpcErrorCode};

/// The hashes of a content, by the name of the algorithm.
pub(super) type Hashes = BTreeMap<String, Vec<u8>>;

/// The leaves of a Merkle batch, in tree order.
pub(super) type Leaves = Vec<[u8; 32]>;

/// A Merkle batch: its root and how many leaves it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Batch {
    pub(super) root: [u8; 32],
    pub(super) leaf_count: u64,
}

impl Batch {
    /// The batch of the leaves that are kept one after the other, and the leaves.
    pub(super) fn of(leaves: &[u8]) -> Result<(Self, Leaves), IpcError> {
        let (leaves, rest) = leaves.as_chunks::<32>();
        if !rest.is_empty() {
            return Err(IpcError::internal());
        }
        let batch = Self {
            root: merkle_root(leaves).map_err(|_| IpcError::internal())?,
            leaf_count: leaves.len() as u64,
        };
        Ok((batch, leaves.to_vec()))
    }
}

pub(super) fn hashes_of(sha256: &[u8; 32], blake2b256: &[u8; 32]) -> Hashes {
    [
        ("sha2-256".to_string(), sha256.to_vec()),
        ("blake2b-256".to_string(), blake2b256.to_vec()),
    ]
    .into()
}

/// Build the record of a part whose files are stored, sign it if the plan says so, and
/// encode it. The same input gives the same bytes every time.
pub(super) fn build(
    plan: &PartPlan,
    files: &[PartFile],
    batch: Option<Batch>,
    signer: &dyn SigningProvider,
) -> Result<Vec<u8>, IpcError> {
    let mut record = unsigned(plan, files, batch)?;
    if let Some(public_key) = &plan.signed_by {
        sign(&mut record, signer, &public_key_bytes(public_key)?)?;
    }
    encoded(&record)
}

/// The bytes of a record. The encoder writes only one that every verifier accepts.
pub(super) fn encoded(record: &PoeRecord) -> Result<Vec<u8>, IpcError> {
    encode_poe_record(record, &EncodeRecordOptions::default()).map_err(|_| IpcError::internal())
}

/// The record of a part whose files are stored, before anybody signs it.
pub(super) fn unsigned(
    plan: &PartPlan,
    files: &[PartFile],
    batch: Option<Batch>,
) -> Result<PoeRecord, IpcError> {
    let (files, leaves) = files
        .split_at_checked(plan.files.len())
        .ok_or_else(IpcError::internal)?;
    let stored_at = |file: &PartFile| Some(vec![file.uri.clone()?]);
    let items = plan
        .files
        .iter()
        .zip(files)
        .map(|(planned, file): (&PlannedFile, _)| {
            let uris = stored_at(file);
            if uris.is_some() != plan.stores_files() || file.enc_json.is_some() != plan.is_sealed()
            {
                return Err(IpcError::internal());
            }
            Ok(ItemEntry {
                hashes: planned.hashes()?.into_iter().collect(),
                uris,
                enc: file
                    .enc_json
                    .as_deref()
                    .map(envelope_from_json)
                    .transpose()?,
            })
        })
        .collect::<Result<Vec<_>, IpcError>>()?;
    let merkle = batch
        .map(|batch| {
            let uris = leaves.first().and_then(stored_at);
            if uris.is_some() != plan.store_leaves {
                return Err(IpcError::internal());
            }
            Ok(vec![MerkleCommit {
                alg: MERKLE_ALG_ID.to_string(),
                root: batch.root.to_vec(),
                leaf_count: batch.leaf_count,
                uris,
            }])
        })
        .transpose()?;
    Ok(PoeRecord {
        v: 1,
        items: (!items.is_empty()).then_some(items),
        merkle,
        supersedes: plan
            .supersedes_tx
            .as_deref()
            .map(transaction_hash)
            .transpose()?,
        ..PoeRecord::default()
    })
}

/// A public key as the plan has it.
pub(super) fn public_key_bytes(hex: &str) -> Result<Vec<u8>, IpcError> {
    cardanowall::hex::decode(hex).map_err(|_| IpcError::internal())
}

/// Sign the record with the key of `public_key`. The key stays where `signer` has it.
fn sign(
    record: &mut PoeRecord,
    signer: &dyn SigningProvider,
    public_key: &[u8],
) -> Result<(), IpcError> {
    let options = EncodeRecordOptions::default();
    let prepared =
        prepare_sig_structure(record, public_key, &options).map_err(|_| IpcError::internal())?;
    let signature = signer.sign(public_key, &prepared.sig_structure_bytes)?;
    // This verifies the signature too, so no record leaves here with one that does not.
    let assembled = assemble_cose_sign1(record, public_key, &signature, &options)
        .map_err(|_| IpcError::internal())?;
    record.sigs = Some(vec![assembled.sig_entry]);
    Ok(())
}

/// The hash of the transaction a record is to supersede, as the user gave it, in the one
/// form it is kept in.
///
/// # Errors
///
/// [`IpcErrorCode::InvalidParams`] for anything but 32 bytes in hex.
pub fn normalized_transaction_hash(hex: &str) -> Result<String, IpcError> {
    Ok(cardanowall::hex::encode(&transaction_hash(hex)?))
}

fn transaction_hash(hex: &str) -> Result<Vec<u8>, IpcError> {
    match cardanowall::hex::decode(hex.trim()) {
        Ok(hash) if hash.len() == 32 => Ok(hash),
        _ => Err(IpcError::new(
            IpcErrorCode::InvalidParams,
            "The superseded transaction must be a hash of 32 bytes in hex.",
        )),
    }
}

/// The SHA-256 of `bytes` (hex).
pub fn hex_sha256(bytes: &[u8]) -> String {
    cardanowall::hex::encode(Sha256::digest(bytes).as_slice())
}
