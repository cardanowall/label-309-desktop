//! Exporting an inclusion certificate: the proof that one hash is in a list the user
//! published, for whoever they give it to. The leaves of the list are on this device. The
//! transaction it is in, and the time of that, are read from the chain, for whoever checks the
//! certificate holds it against the chain and not against a gateway. All of it is public.

use std::collections::HashMap;

use cardanowall::certificate::{
    build_inclusion_certificate, BuildCertificateError, CertificateAnchor, CertificateMerkle,
    CertificateTarget,
};
use cardanowall::poe_standard::{
    validate_poe_record, MerkleCommit, PoeRecord, ValidateResult, ValidatorOptions,
};
use cardanowall::verifier::fetch::FetchTransport;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _, State};

use crate::db::Database;
use crate::dialogs::FileKind;
use crate::downloads::DownloadPurpose;
use crate::files::FileId;
use crate::ipc::commands::files::unavailable;
use crate::ipc::commands::open::{begin_download, map_worker_err};
use crate::ipc::commands::saving::choose_path;
use crate::ipc::commands::with_state;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::sent::compare::{compare, Compared};
use crate::state::AppState;

/// What of a list a certificate is to prove.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateLeavesDto {
    /// Files the user chose and had read, whose hashes are leaves of it. The certificate
    /// names them.
    Files(Vec<FileId>),
    /// The leaf at this place, counted from 0.
    At(u32),
}

/// What became of a certificate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateExportDto {
    /// It was saved under this name.
    Saved(String),
    /// The user closed the dialog that asks for a place.
    NotSaved,
    /// These files are not in the list, so there is none.
    NotInList(Vec<FileId>),
}

/// Make an inclusion certificate for leaves of a list the user published, and save it where
/// they say.
///
/// Public: it is a file for anyone to have.
///
/// # Errors
///
/// Those of [`compare`], [`IpcErrorCode::ContentMismatch`] when the transaction does not have
/// what was published, [`IpcErrorCode::LeavesUnavailable`] when the leaves are not on this
/// device, [`IpcErrorCode::FileUnavailable`] when a file was not read, and
/// [`IpcErrorCode::InvalidParams`] when there is no such record, list or place.
///
/// `cancel_download` with `download_id` ends it while the chain is asked.
#[tauri::command]
pub async fn export_certificate(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    poe_id: String,
    leaves: CertificateLeavesDto,
) -> Result<CertificateExportDto, IpcError> {
    let download = begin_download(&state, &download_id, DownloadPurpose::Verify)?;
    let job_app = app.clone();
    let made = state
        .worker()
        .run(download.cancel_token().clone(), move |cancel| {
            let state = job_app.state::<AppState>();
            let wanted = Wanted::of(&state, leaves).ok_or_else(unavailable)?;
            let transport = crate::web::Transport::new();
            make(state.db(), &transport, &poe_id, &wanted, &|| {
                cancel.is_cancelled()
            })
        })
        .await
        .map_err(map_worker_err)??;
    drop(download);
    let (json, file_name) = match made {
        Made::Certificate { json, file_name } => (json, file_name),
        Made::NotInList(files) => return Ok(CertificateExportDto::NotInList(files)),
    };

    let label = &crate::native_i18n::native_strings_for(state.settings())
        .file_filter
        .inclusion_certificate;
    let kind = Some(FileKind::new(label, "json"));
    let Some(place) = choose_path(&app, file_name, kind).await? else {
        return Ok(CertificateExportDto::NotSaved);
    };
    with_state(&app, move |_, state| {
        let saves = state.saves();
        saves.write_open_to_all(&place, json.as_bytes())?;
        Ok(CertificateExportDto::Saved(place.name()))
    })
    .await
}

/// [`CertificateLeavesDto`] with what is known of the files.
enum Wanted {
    Files(Vec<WantedFile>),
    At(usize),
}

struct WantedFile {
    id: FileId,
    name: String,
    sha256: [u8; 32],
}

impl Wanted {
    /// `None` when a file was not read.
    fn of(state: &AppState, leaves: CertificateLeavesDto) -> Option<Self> {
        let files = match leaves {
            CertificateLeavesDto::At(place) => return Some(Self::At(place as usize)),
            CertificateLeavesDto::Files(files) => files,
        };
        let chosen = files.into_iter().map(|id| {
            let file = state.files().get(id)?;
            let name = file.path.file_name()?.to_string_lossy().into_owned();
            let sha256 = file.content?.sha256;
            Some(WantedFile { id, name, sha256 })
        });
        chosen.collect::<Option<_>>().map(Self::Files)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Made {
    Certificate {
        json: String,
        /// What to call the file.
        file_name: String,
    },
    NotInList(Vec<FileId>),
}

/// The places of the leaves that are wanted, with what the certificate says of them.
fn targets(
    wanted: &Wanted,
    leaves: &[[u8; 32]],
) -> Result<Result<Vec<CertificateTarget>, Vec<FileId>>, IpcError> {
    let files = match wanted {
        Wanted::At(place) => {
            let leaf = leaves.get(*place).ok_or_else(|| {
                IpcError::new(IpcErrorCode::InvalidParams, "The list is not that long.")
            })?;
            // Two equal leaves of a list are two, and the user means this one. How it was
            // hashed is not known: any hash can be put on a list.
            return Ok(Ok(vec![CertificateTarget {
                leaf: *leaf,
                leaf_alg: None,
                label: None,
                index: Some(*place),
            }]));
        }
        Wanted::Files(files) => files,
    };
    let mut places = HashMap::new();
    for (place, leaf) in leaves.iter().enumerate() {
        places.entry(leaf).or_insert(place);
    }
    let missing: Vec<_> = files
        .iter()
        .filter(|file| !places.contains_key(&file.sha256))
        .map(|file| file.id)
        .collect();
    if !missing.is_empty() {
        return Ok(Err(missing));
    }
    let found = files.iter().map(|file| CertificateTarget {
        leaf: file.sha256,
        leaf_alg: Some("sha2-256".to_string()),
        label: Some(file.name.clone()),
        index: places.get(&file.sha256).copied(),
    });
    Ok(Ok(found.collect()))
}

/// Make the certificate for the record `poe_id` of Sent, whose transaction is read through
/// `transport`.
fn make(
    db: &Database,
    transport: &dyn FetchTransport,
    poe_id: &str,
    wanted: &Wanted,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Made, IpcError> {
    let internal = |_| IpcError::internal();
    let conn = db.get().map_err(|_| IpcError::internal())?;
    let leaves = decode_leaves(&crate::db::sent::merkle_leaves(&conn, poe_id).map_err(internal)?)?;
    drop(conn);
    // What can be said without the chain is said without it.
    let targets = if leaves.is_empty() {
        Vec::new()
    } else {
        match targets(wanted, &leaves)? {
            Ok(targets) => targets,
            Err(missing) => return Ok(Made::NotInList(missing)),
        }
    };

    let Compared {
        row,
        chain,
        is_same,
    } = compare(db, transport, poe_id, is_cancelled)?;
    let (Some(tx_hash), Some(published), true) = (row.tx_hash, row.record_cbor, is_same) else {
        return Err(IpcError::new(
            IpcErrorCode::ContentMismatch,
            "The transaction does not have the record that was published.",
        ));
    };
    // It was valid when it was published, so a failure here means damage.
    let parsed = match validate_poe_record(&published, &ValidatorOptions::default()) {
        ValidateResult::Ok { record, .. } => *record,
        ValidateResult::Fail { .. } => return Err(IpcError::internal()),
    };
    let commit = first_merkle_commit(&parsed)?;
    if leaves.is_empty() {
        return Err(IpcError::new(
            IpcErrorCode::LeavesUnavailable,
            "The leaves of the list are not on this device.",
        ));
    }
    let merkle = CertificateMerkle {
        tree_alg: commit.alg.clone(),
        root: <[u8; 32]>::try_from(commit.root.as_slice()).map_err(|_| IpcError::internal())?,
        // The builder refuses when the leaves here are not as many.
        tree_size: usize::try_from(commit.leaf_count).map_err(|_| IpcError::internal())?,
        leaves_list_uri: commit.uris.as_ref().and_then(|uris| uris.first()).cloned(),
        leaves_list_url: None,
    };
    let anchor = CertificateAnchor {
        chain: "cardano".to_string(),
        network: row.network.as_str().to_string(),
        tx_hash: tx_hash.clone(),
        metadata_label: 309,
        block_time: chain.block_time,
        // The explorers are asked for the slot, which says the same.
        block_height: None,
        slot: Some(chain.block_slot),
        confirmations_at_generation: Some(chain.depth),
        explorer_urls: Some(row.network.explorer_urls(&tx_hash).to_vec()),
    };
    let certificate = build_inclusion_certificate(&anchor, &merkle, &leaves, &targets, None)
        .map_err(map_build_error)?;
    // They were found among the leaves, which the root was just computed from.
    if !certificate.items.iter().all(|item| item.verified) {
        return Err(IpcError::internal());
    }
    let about = match wanted {
        Wanted::Files(files) if files.len() == 1 => files[0].name.clone(),
        _ => tx_hash.chars().take(12).collect(),
    };
    Ok(Made::Certificate {
        json: serde_json::to_string_pretty(&certificate).map_err(|_| IpcError::internal())?,
        file_name: format!("{about}-certificate.json"),
    })
}

/// The record's first Merkle commitment, or the typed refusal for a record that
/// commits no batch (the certificate surface only applies to Merkle records).
fn first_merkle_commit(parsed: &PoeRecord) -> Result<&MerkleCommit, IpcError> {
    parsed
        .merkle
        .as_deref()
        .and_then(<[MerkleCommit]>::first)
        .ok_or_else(|| {
            IpcError::new(
                IpcErrorCode::InvalidParams,
                "This record does not commit a Merkle batch.",
            )
        })
}

/// Decode the stored 64-hex leaves into digest arrays. The store writes only
/// canonical 64-hex, so a decode failure is local-store corruption.
fn decode_leaves(leaves_hex: &[String]) -> Result<Vec<[u8; 32]>, IpcError> {
    leaves_hex
        .iter()
        .map(|hex| {
            cardanowall::hex::decode(hex)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .ok_or_else(IpcError::internal)
        })
        .collect()
}

/// Map a builder refusal onto the IPC codes: a tree/root disagreement means the
/// LOCAL leaf store no longer matches the on-chain commitment (the proof cannot
/// be built from it), an unsupported algorithm is a record this build cannot
/// prove against, and the rest are internal inconsistencies.
fn map_build_error(err: BuildCertificateError) -> IpcError {
    match err {
        BuildCertificateError::TreeSizeMismatch { .. } | BuildCertificateError::RootMismatch => {
            IpcError::new(
                IpcErrorCode::LeavesUnavailable,
                "The locally stored leaves do not match the on-chain commitment.",
            )
        }
        BuildCertificateError::UnsupportedTreeAlg { .. } => IpcError::new(
            IpcErrorCode::InvalidParams,
            "This record's Merkle algorithm is not supported by the certificate builder.",
        ),
        BuildCertificateError::NoTargets
        | BuildCertificateError::UnsupportedAnchor
        | BuildCertificateError::InvalidTxHash
        | BuildCertificateError::BlockTimeOutOfRange { .. }
        | BuildCertificateError::CountOutOfRange { .. }
        | BuildCertificateError::Merkle(_) => IpcError::internal(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardanowall::hash::sha256;
    use cardanowall::merkle::{merkle_root, MERKLE_ALG_ID};
    use cardanowall::poe_standard::{encode_poe_record, EncodeRecordOptions};
    use tempfile::TempDir;

    use crate::chain::FINAL_DEPTH;
    use crate::db::models::SentRow;
    use crate::fixtures::{database, Chain, CHAIN_TIME};

    const POE: &str = "poe_cert_test_000000000000";

    /// What a test begins with: a record in Sent, the leaves of its list, and the chain that
    /// has it.
    struct Published {
        _dir: TempDir,
        db: Database,
        leaves: Vec<[u8; 32]>,
        chain: Chain,
    }

    impl Published {
        fn new(cbor: &[u8], leaves: &[[u8; 32]], depth: u64) -> Self {
            let (dir, db) = database();
            let chain = Chain::with(cbor, depth);
            let conn = db.get().unwrap();
            let row = SentRow {
                tx_hash: Some(chain.tx_hash.clone()),
                record_cbor: Some(cbor.to_vec()),
                ..crate::fixtures::sent(POE, "confirmed")
            };
            crate::db::sent::insert(&conn, &row).unwrap();
            crate::db::sent::set_merkle_leaves(&conn, POE, &leaves_hex(leaves)).unwrap();
            drop(conn);
            Self {
                _dir: dir,
                db,
                leaves: leaves.to_vec(),
                chain,
            }
        }

        fn list(depth: u64) -> Self {
            let leaves = batch_leaves();
            Self::new(&merkle_record_cbor(&leaves), &leaves, depth)
        }

        fn made(&self, wanted: &Wanted) -> Result<Made, IpcError> {
            make(&self.db, &self.chain, POE, wanted, &|| false)
        }

        fn refusal(&self) -> IpcErrorCode {
            self.made(&Wanted::At(0)).unwrap_err().code
        }
    }

    fn batch_leaves() -> Vec<[u8; 32]> {
        (0u8..4).map(|i| sha256(&[i])).collect()
    }

    /// A real merkle-only record: the on-chain commitment for [`batch_leaves`].
    fn merkle_record_cbor(leaves: &[[u8; 32]]) -> Vec<u8> {
        let record = PoeRecord {
            v: 1,
            merkle: Some(vec![MerkleCommit {
                alg: MERKLE_ALG_ID.to_string(),
                root: merkle_root(leaves).unwrap().to_vec(),
                leaf_count: leaves.len() as u64,
                uris: Some(vec![format!("ar://{}", "L".repeat(43))]),
            }]),
            ..PoeRecord::default()
        };
        encode_poe_record(&record, &EncodeRecordOptions::default()).expect("encode merkle record")
    }

    fn leaves_hex(leaves: &[[u8; 32]]) -> Vec<String> {
        leaves
            .iter()
            .map(|leaf| cardanowall::hex::encode(leaf))
            .collect()
    }

    fn json_of(made: Result<Made, IpcError>) -> serde_json::Value {
        let Made::Certificate { json, .. } = made.expect("there is a certificate") else {
            panic!("a leaf was not found")
        };
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn a_certificate_can_be_made_for_every_leaf() {
        let published = Published::list(FINAL_DEPTH + 2);
        for (place, leaf) in published.leaves.iter().enumerate() {
            let certificate = json_of(published.made(&Wanted::At(place)));
            // Anyone who checks it finds the leaf where it says.
            let verdict = cardanowall::certificate::verify_inclusion_certificate(&certificate);
            assert!(verdict.ok);
            assert_eq!(verdict.items.len(), 1);
            assert_eq!(verdict.items[0].index, place as i64);
            assert_eq!(verdict.items[0].leaf, cardanowall::hex::encode(leaf));
            let anchor = verdict.anchor_claim.expect("it names its transaction");
            assert_eq!(anchor.tx_hash, published.chain.tx_hash);
            assert_eq!(anchor.metadata_label, 309);
            // The time and the depth are those of the chain, not of a gateway or this device.
            assert_eq!(anchor.block_time, CHAIN_TIME);
            assert_eq!(anchor.confirmations_at_generation, Some(FINAL_DEPTH + 2));
            let pages = anchor.explorer_urls.unwrap();
            assert!(pages.iter().all(|url| url.contains(&anchor.tx_hash)));
        }
    }

    #[test]
    fn files_are_found_in_the_list_by_what_is_in_them() {
        let published = Published::list(FINAL_DEPTH);
        let leaves = &published.leaves;
        let dir = TempDir::new().unwrap();
        let chosen = crate::files::ChosenFiles::default();
        let file = |name: &str, sha256: [u8; 32]| WantedFile {
            id: chosen.admit(&dir.path().join(name)).unwrap().id,
            name: name.to_string(),
            sha256,
        };
        let both = vec![file("b.pdf", leaves[3]), file("a.pdf", leaves[1])];
        let certificate = json_of(published.made(&Wanted::Files(both)));
        let verdict = cardanowall::certificate::verify_inclusion_certificate(&certificate);
        assert!(verdict.ok);
        let items = certificate["items"].as_array().unwrap();
        let mut named: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    item["label"].as_str().unwrap(),
                    item["index"].as_u64().unwrap(),
                )
            })
            .collect();
        named.sort_unstable();
        assert_eq!(named, [("a.pdf", 1), ("b.pdf", 3)]);

        // One that is not in it is named, and there is no certificate for the others. The
        // chain need not be asked for that.
        let (known, foreign) = (file("a.pdf", leaves[1]), file("c.pdf", sha256(b"c")));
        let id = foreign.id;
        let wanted = Wanted::Files(vec![known, foreign]);
        let nowhere = Chain::with(b"another", FINAL_DEPTH);
        let answer = make(&published.db, &nowhere, POE, &wanted, &|| false);
        assert_eq!(answer.unwrap(), Made::NotInList(vec![id]));
    }

    #[test]
    fn it_names_the_network_the_list_was_published_on() {
        let published = Published::list(FINAL_DEPTH);
        let conn = published.db.get().unwrap();
        conn.execute("UPDATE sent SET network = 'preprod'", [])
            .unwrap();
        drop(conn);
        let certificate = json_of(published.made(&Wanted::At(0)));
        assert_eq!(certificate["anchor"]["network"], "preprod");
        for url in certificate["anchor"]["explorer_urls"].as_array().unwrap() {
            assert!(url.as_str().unwrap().contains("preprod"), "{url}");
        }
    }

    #[test]
    fn there_is_none_of_a_list_the_chain_does_not_have_for_good() {
        let young = Published::list(FINAL_DEPTH - 1);
        assert_eq!(young.refusal(), IpcErrorCode::NotConfirmedYet);

        // The gateway named a transaction with something else in it.
        let mut elsewhere = Published::list(FINAL_DEPTH);
        elsewhere.chain = Chain::with(b"something else", FINAL_DEPTH);
        let conn = elsewhere.db.get().unwrap();
        conn.execute("UPDATE sent SET tx_hash = ?1", [&elsewhere.chain.tx_hash])
            .unwrap();
        drop(conn);
        assert_eq!(elsewhere.refusal(), IpcErrorCode::ContentMismatch);
        // Sent says so from now on.
        let conn = elsewhere.db.get().unwrap();
        let row = crate::db::sent::get(&conn, POE).unwrap().unwrap();
        assert_eq!(row.chain_verified, Some(false));
    }

    #[test]
    fn a_record_or_a_place_that_is_not_there_is_refused() {
        let published = Published::list(FINAL_DEPTH);
        let past_the_end = Wanted::At(published.leaves.len());
        let error = published.made(&past_the_end).unwrap_err();
        assert_eq!(error.code, IpcErrorCode::InvalidParams);
        let of_nobody = make(
            &published.db,
            &published.chain,
            "poe_ghost",
            &Wanted::At(0),
            &|| false,
        );
        assert_eq!(of_nobody.unwrap_err().code, IpcErrorCode::InvalidParams);
    }

    #[test]
    fn the_leaves_have_to_be_here_and_have_to_be_those_of_the_record() {
        let cbor = merkle_record_cbor(&batch_leaves());
        let without = Published::new(&cbor, &[], FINAL_DEPTH);
        assert_eq!(without.refusal(), IpcErrorCode::LeavesUnavailable);
        let others: Vec<_> = (10u8..14).map(|i| sha256(&[i])).collect();
        let foreign = Published::new(&cbor, &others, FINAL_DEPTH);
        assert_eq!(foreign.refusal(), IpcErrorCode::LeavesUnavailable);
    }

    #[test]
    fn a_record_without_a_list_is_refused() {
        let cbor = crate::fixtures::Fixture::open(b"x").cbor();
        let published = Published::new(&cbor, &[], FINAL_DEPTH);
        assert_eq!(published.refusal(), IpcErrorCode::InvalidParams);
    }
}
