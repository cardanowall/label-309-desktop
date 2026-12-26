//! What the composer asks for, and what that means for a record.
//!
//! The composer sends its fields as they are. [`compose`] checks that they go together
//! and works out the plan of the record, its size and what it would store, which is what
//! a price is asked for. The plan is what is published in the end, so the two cannot
//! differ.

use cardanowall::estimate::{EncShape, ItemShape, MerkleShape, RecordShape, MAX_RECORD_BYTES};
use cardanowall::merkle::{encode_leaves_list, MERKLE_ALG_ID};
use cardanowall::recipient::{parse_age_recipient, RecipientKem};
use cardanowall::sealed_poe::{CHUNK_SIZE, PASSPHRASE_COMMITMENT_LENGTH, TAG_SIZE};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::files::unavailable;
use crate::db::models::IdentityMetaRow;
use crate::files::{ChosenFiles, FileId};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::publish::control::NewRecord;
use crate::publish::errors::file_changed;
use crate::publish::plan::{typed_leaves, Content, Kem, PartPlan, PlannedFile, MAX_MERKLE_LEAVES};
use crate::publish::price::PricedShape;
use crate::publish::record::normalized_transaction_hash;

/// As long as the address of a stored file can be. The real one is known only when the
/// file is stored, and is a little shorter.
const LONGEST_URI: &str = "ar://0000000000000000000000000000000000000000000000000000000000000";

/// The Merkle batch of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MerkleBatchDto {
    /// The SHA-256 (hex) of each file that is a leaf, as the user saw it. They come first.
    pub files: Vec<String>,
    /// The other leaves, one a line. A line with nothing but blanks is none.
    pub text: String,
    /// Whether a line is a text whose hash is the leaf, or the leaf itself in hex. The
    /// record says that once for all its leaves, so with files only the latter is possible.
    pub hash_each_line: bool,
    /// Whether the list of the leaves is stored for anyone to read. Without it only the
    /// root is published, and whoever has the list can show what is in it.
    pub upload_manifest: bool,
}

/// A file of a record, as the user saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewedFileDto {
    pub id: FileId,
    /// The SHA-256 (hex) that was shown for it. It can be read again meanwhile.
    pub sha256_hex: String,
}

/// One record, as the composer has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposeParamsDto {
    pub files: Vec<ReviewedFileDto>,
    /// A batch may come with files, sealed or not: it is a part of the record of its own.
    pub merkle: Option<MerkleBatchDto>,
    /// Whether only the hashes of the files are published, and the files stay here.
    pub files_hash_only: bool,
    /// Whether the files are sealed to the one who publishes, alone or with others.
    pub seal_to_self: bool,
    /// Whether the files are sealed to `recipients`.
    pub seal_to_recipients: bool,
    /// Whether the files are sealed with a passphrase, which is given when it is
    /// published. This and recipients exclude each other.
    pub seal_passphrase: bool,
    /// The addresses of the recipients, all of one kind.
    pub recipients: Vec<String>,
    /// How the files are sealed to oneself alone. With recipients, their addresses decide.
    pub scheme_preference: Kem,
    /// Whether the author signs the record.
    pub sign: bool,
    /// The transaction (hex) of the record this one supersedes.
    pub supersedes_tx: Option<String>,
}

impl ComposeParamsDto {
    pub(super) fn is_sealed(&self) -> bool {
        self.seal_to_self || self.seal_to_recipients || self.seal_passphrase
    }
}

/// Work out the record that `params` ask for, as `author` would publish it. A file goes
/// into it with the content the user saw the hash of.
pub(super) fn compose(
    chosen: &ChosenFiles,
    author: &IdentityMetaRow,
    params: &ComposeParamsDto,
) -> Result<NewRecord, IpcError> {
    let files = params
        .files
        .iter()
        .map(|file| {
            let reviewed = &file.sha256_hex;
            let file = chosen.get(file.id).ok_or_else(unavailable)?;
            let content = file.content.ok_or_else(unavailable)?;
            if cardanowall::hex::encode(&content.sha256) != *reviewed {
                return Err(file_changed());
            }
            Ok(PlannedFile::new(file.path, &content))
        })
        .collect::<Result<Vec<_>, IpcError>>()?;
    let content = content_of(params, author)?;
    let leaves = match &params.merkle {
        Some(batch) => parse_merkle_leaves(batch)?,
        None => Vec::new(),
    };
    if files.is_empty() && leaves.is_empty() {
        return Err(invalid(
            "A publish needs content: at least one file or a Merkle batch.",
        ));
    }
    let plan = PartPlan {
        files,
        content,
        store_leaves: params
            .merkle
            .as_ref()
            .is_some_and(|batch| batch.upload_manifest),
        signed_by: params.sign.then(|| author.ed25519_pub.clone()),
        supersedes_tx: params
            .supersedes_tx
            .as_deref()
            .map(normalized_transaction_hash)
            .transpose()?,
    };
    let shape = priced_shape(&plan, &leaves)?;
    if shape.record_bytes > MAX_RECORD_BYTES {
        return Err(IpcError::new(
            IpcErrorCode::RecordTooLarge,
            "The record is larger than a transaction can carry.",
        ));
    }
    Ok(NewRecord {
        plan,
        shape,
        leaves,
    })
}

/// What becomes of the files, once it is seen that the choices go together.
fn content_of(params: &ComposeParamsDto, author: &IdentityMetaRow) -> Result<Content, IpcError> {
    if params.files.is_empty() && (params.is_sealed() || params.files_hash_only) {
        return Err(invalid(
            "There is no file to seal, or to publish the hashes of.",
        ));
    }
    if params.files_hash_only && params.is_sealed() {
        return Err(invalid("A file that stays here is not sealed."));
    }
    if params.files_hash_only {
        return Ok(Content::HashOnly);
    }
    if !params.is_sealed() {
        return Ok(Content::Public);
    }
    if !params.seal_passphrase {
        return sealed_to(params, author);
    }
    if params.seal_to_self || params.seal_to_recipients || !params.recipients.is_empty() {
        return Err(invalid(
            "A file is sealed with a passphrase or to recipients, not both.",
        ));
    }
    Ok(Content::Passphrase)
}

/// The recipients of a sealed record. All their keys are of one scheme, as the standard
/// wants it: a mixture is refused here, and the composer splits it into two records.
fn sealed_to(params: &ComposeParamsDto, author: &IdentityMetaRow) -> Result<Content, IpcError> {
    let recipients = if params.seal_to_recipients {
        params.recipients.clone()
    } else {
        Vec::new()
    };
    if params.seal_to_recipients && recipients.is_empty() {
        return Err(invalid("There is no recipient to seal the files to."));
    }
    let mut kem = None;
    let mut recipient_keys = Vec::with_capacity(recipients.len() + 1);
    for address in &recipients {
        let parsed = parse_age_recipient(address)
            .map_err(|_| invalid("A recipient address could not be parsed."))?;
        let its_kem = match parsed.kem {
            RecipientKem::X25519 => Kem::X25519,
            RecipientKem::MlKem768X25519 => Kem::Mlkem768X25519,
        };
        if *kem.get_or_insert(its_kem) != its_kem {
            return Err(IpcError::new(
                IpcErrorCode::MixedKem,
                "Recipients use different address types; choose one type or send separate records.",
            ));
        }
        recipient_keys.push(cardanowall::hex::encode(&parsed.public_key));
    }
    let kem = kem.unwrap_or(params.scheme_preference);
    if params.seal_to_self {
        let own_key = match kem {
            Kem::X25519 => &author.x25519_pub,
            Kem::Mlkem768X25519 => &author.xwing_pub,
        };
        recipient_keys.push(own_key.clone().ok_or_else(|| {
            IpcError::new(
                IpcErrorCode::MixedKem,
                "The selected identity has no receive key for the recipients' encryption scheme.",
            )
        })?);
    }
    Ok(Content::Sealed {
        recipient_keys,
        kem,
        recipients,
    })
}

/// How large the record is at most, and every file it stores.
fn priced_shape(plan: &PartPlan, leaves: &[[u8; 32]]) -> Result<PricedShape, IpcError> {
    let recipient_count = match &plan.content {
        Content::Sealed { recipient_keys, .. } => recipient_keys.len() as u64,
        Content::Public | Content::HashOnly | Content::Passphrase => 0,
    };
    let enc = || match &plan.content {
        Content::Public | Content::HashOnly => None,
        Content::Sealed { kem, .. } => Some(EncShape::Kem {
            kem: (*kem).into(),
            recipient_count,
        }),
        Content::Passphrase => Some(EncShape::Passphrase),
    };
    let stored_at = |is_stored: bool| match is_stored {
        true => vec![LONGEST_URI.to_string()],
        false => Vec::new(),
    };
    let items = plan
        .files
        .iter()
        .map(|_| ItemShape {
            hash_algs: vec!["sha2-256".to_string(), "blake2b-256".to_string()],
            uris: stored_at(plan.stores_files()),
            enc: enc(),
        })
        .collect();
    let record = RecordShape {
        items,
        signed: plan.signed_by.is_some(),
        supersedes: plan.supersedes_tx.is_some(),
        merkle: (!leaves.is_empty()).then(|| MerkleShape {
            alg: MERKLE_ALG_ID.to_string(),
            uris: stored_at(plan.store_leaves),
        }),
    };
    let stored_size = |file: &PlannedFile| match plan.content {
        Content::HashOnly => None,
        Content::Public => Some(file.size),
        Content::Sealed { .. } => Some(sealed_len(file.size)),
        Content::Passphrase => Some(sealed_len(file.size) + PASSPHRASE_COMMITMENT_LENGTH as u64),
    };
    let mut file_sizes: Vec<u64> = plan.files.iter().filter_map(stored_size).collect();
    if plan.store_leaves {
        file_sizes.push(leaves_list_len(leaves)?);
    }
    Ok(PricedShape {
        record_bytes: record.estimate_record_bytes(),
        recipient_count,
        file_sizes,
    })
}

/// How long the ciphertext of `size` bytes is: every chunk of them, and there is one even
/// for no bytes at all, has a tag of its own.
fn sealed_len(size: u64) -> u64 {
    let chunks = size.div_ceil(CHUNK_SIZE as u64).max(1);
    size + chunks * TAG_SIZE as u64
}

/// How long the stored list of `leaves` is.
fn leaves_list_len(leaves: &[[u8; 32]]) -> Result<u64, IpcError> {
    // Any root takes as many bytes as the real one.
    encode_leaves_list(leaves, &[0; 32], None)
        .map(|list| list.len() as u64)
        .map_err(|_| IpcError::internal())
}

/// The leaves of a batch.
pub(super) fn parse_merkle_leaves(batch: &MerkleBatchDto) -> Result<Vec<[u8; 32]>, IpcError> {
    if batch.hash_each_line && !batch.files.is_empty() {
        return Err(invalid("A batch with files has no lines to hash."));
    }
    let digest = |hex: &str| {
        cardanowall::hex::decode(hex.trim())
            .ok()
            .and_then(|leaf| leaf.try_into().ok())
            .ok_or_else(|| invalid("A Merkle leaf must be 32 bytes in hex."))
    };
    let typed = typed_leaves(&batch.text).map(|line| match batch.hash_each_line {
        // As it stands, for nobody would find out what was taken from it.
        true => Ok(cardanowall::hash::sha256(line.as_bytes())),
        false => digest(line),
    });
    // One more than there can be is enough to know.
    let leaves = batch
        .files
        .iter()
        .map(|hash| digest(hash))
        .chain(typed)
        .take(MAX_MERKLE_LEAVES + 1)
        .collect::<Result<Vec<[u8; 32]>, IpcError>>()?;
    match leaves.len() {
        0 => Err(invalid("A Merkle batch needs at least one leaf.")),
        1..=MAX_MERKLE_LEAVES => Ok(leaves),
        _ => Err(invalid("The Merkle batch has too many leaves.")),
    }
}

fn invalid(message: &'static str) -> IpcError {
    IpcError::new(IpcErrorCode::InvalidParams, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardanowall::sealed_poe::stream::stream_seal;
    use tempfile::TempDir;

    /// The files a composer has, and whoever publishes.
    struct Composer {
        dir: TempDir,
        chosen: ChosenFiles,
        author: IdentityMetaRow,
    }

    impl Composer {
        fn new() -> Self {
            Self {
                dir: TempDir::new().unwrap(),
                chosen: ChosenFiles::default(),
                author: IdentityMetaRow {
                    id: "me".to_string(),
                    ed25519_pub: "ab".repeat(32),
                    x25519_pub: Some("cd".repeat(32)),
                    xwing_pub: Some("ef".repeat(1216)),
                    fingerprint: String::new(),
                    age_recipient: None,
                    age1pqc_recipient: None,
                    archived: false,
                    created_at: 1,
                },
            }
        }

        /// A file of `size` bytes that the user has seen the hash of.
        fn file(&self, name: &str, size: usize) -> ReviewedFileDto {
            let path = self.dir.path().join(name);
            std::fs::write(&path, vec![0xAB; size]).unwrap();
            let id = self.chosen.admit(&path).unwrap().id;
            let reading = self.chosen.read(id).unwrap();
            let content = crate::files::hash(&path, |_| true).ok();
            self.chosen.was_read(&reading, content);
            let content = self.chosen.get(id).unwrap().content.unwrap();
            ReviewedFileDto {
                id,
                sha256_hex: cardanowall::hex::encode(&content.sha256),
            }
        }

        fn compose(&self, params: &ComposeParamsDto) -> Result<NewRecord, IpcError> {
            compose(&self.chosen, &self.author, params)
        }

        fn refusal(&self, params: &ComposeParamsDto) -> IpcErrorCode {
            match self.compose(params) {
                Ok(_) => panic!("composed"),
                Err(error) => error.code,
            }
        }
    }

    fn with_files(files: &[ReviewedFileDto]) -> ComposeParamsDto {
        ComposeParamsDto {
            files: files.to_vec(),
            merkle: None,
            files_hash_only: false,
            seal_to_self: false,
            seal_to_recipients: false,
            seal_passphrase: false,
            recipients: Vec::new(),
            scheme_preference: Kem::Mlkem768X25519,
            sign: false,
            supersedes_tx: None,
        }
    }

    fn batch(leaves: &[String]) -> MerkleBatchDto {
        MerkleBatchDto {
            text: leaves.join("\n"),
            hash_each_line: false,
            upload_manifest: true,
            files: Vec::new(),
        }
    }

    fn address(seed: u8) -> String {
        cardanowall::recipient::encode_age_x25519_recipient(&[seed; 32]).unwrap()
    }

    #[test]
    fn a_sealed_file_is_as_long_as_it_is_sealed() {
        for size in [0, 1, 1000, CHUNK_SIZE, CHUNK_SIZE + 1, 3 * CHUNK_SIZE + 7] {
            let sealed = stream_seal(&[0; 32], &vec![0xAB; size]);
            assert_eq!(sealed_len(size as u64), sealed.len() as u64, "{size}");
        }
    }

    #[test]
    fn every_file_is_priced_by_the_size_it_is_stored_with() {
        let composer = Composer::new();
        let files = [composer.file("a", 1000), composer.file("b", 100_000)];
        let public = with_files(&files);
        let sizes = |params: &ComposeParamsDto| composer.compose(params).unwrap().shape.file_sizes;
        assert_eq!(sizes(&public), [1000, 100_000]);
        let to_self = ComposeParamsDto {
            seal_to_self: true,
            ..public.clone()
        };
        assert_eq!(sizes(&to_self), [1000 + 16, 100_000 + 32]);
        let passphrase = ComposeParamsDto {
            seal_passphrase: true,
            ..public.clone()
        };
        assert_eq!(sizes(&passphrase), [32 + 1000 + 16, 32 + 100_000 + 32]);
        let hashes = ComposeParamsDto {
            files_hash_only: true,
            ..public
        };
        assert!(sizes(&hashes).is_empty());
    }

    #[test]
    fn a_batch_beside_sealed_files_is_priced_as_a_file_of_its_own() {
        let composer = Composer::new();
        let sealed = ComposeParamsDto {
            seal_to_self: true,
            ..with_files(&[composer.file("a", 4096)])
        };
        let leaves = ["aa".repeat(32), "bb".repeat(32)];
        let both = ComposeParamsDto {
            merkle: Some(batch(&leaves)),
            ..sealed.clone()
        };
        let alone = composer.compose(&sealed).unwrap();
        let both = composer.compose(&both).unwrap();
        assert!(both.shape.record_bytes > alone.shape.record_bytes);
        let (file, list) = both.shape.file_sizes.split_at(1);
        assert_eq!(file, alone.shape.file_sizes);
        let root = cardanowall::merkle::merkle_root(&both.leaves).unwrap();
        let stored = encode_leaves_list(&both.leaves, &root, None).unwrap();
        assert_eq!(list, [stored.len() as u64]);
    }

    #[test]
    fn what_does_not_go_together_is_refused() {
        let composer = Composer::new();
        let file = composer.file("a", 1);
        let with_passphrase = ComposeParamsDto {
            seal_passphrase: true,
            ..with_files(std::slice::from_ref(&file))
        };
        assert_eq!(
            composer.compose(&with_passphrase).unwrap().plan.content,
            Content::Passphrase
        );
        let merkle = Some(batch(&["aa".repeat(32)]));
        let refused = [
            with_files(&[]),
            ComposeParamsDto {
                seal_to_self: true,
                ..with_passphrase.clone()
            },
            ComposeParamsDto {
                recipients: vec![address(1)],
                ..with_passphrase.clone()
            },
            ComposeParamsDto {
                files_hash_only: true,
                ..with_passphrase.clone()
            },
            ComposeParamsDto {
                merkle: merkle.clone(),
                files: Vec::new(),
                ..with_passphrase
            },
            ComposeParamsDto {
                merkle,
                files_hash_only: true,
                ..with_files(&[])
            },
            ComposeParamsDto {
                seal_to_recipients: true,
                ..with_files(std::slice::from_ref(&file))
            },
            ComposeParamsDto {
                merkle: Some(batch(&["  ".to_string()])),
                ..with_files(std::slice::from_ref(&file))
            },
            ComposeParamsDto {
                supersedes_tx: Some("ab".repeat(31)),
                ..with_files(std::slice::from_ref(&file))
            },
        ];
        for params in refused {
            assert_eq!(
                composer.refusal(&params),
                IpcErrorCode::InvalidParams,
                "{params:?}"
            );
        }
    }

    #[test]
    fn a_file_the_user_did_not_choose_or_never_saw_the_hashes_of_is_refused() {
        let composer = Composer::new();
        let file = composer.file("a", 1);
        let stranger = Composer::new();
        assert_eq!(
            stranger.refusal(&with_files(std::slice::from_ref(&file))),
            IpcErrorCode::FileUnavailable
        );
        // It is read again, and that is not over.
        let _ = composer.chosen.read(file.id).unwrap();
        for files_hash_only in [false, true] {
            let params = ComposeParamsDto {
                files_hash_only,
                ..with_files(std::slice::from_ref(&file))
            };
            assert_eq!(composer.refusal(&params), IpcErrorCode::FileUnavailable);
        }
    }

    #[test]
    fn a_file_is_published_only_with_the_hash_the_user_saw() {
        let composer = Composer::new();
        let seen = composer.file("a", 1);
        assert!(composer
            .compose(&with_files(std::slice::from_ref(&seen)))
            .is_ok());
        // Chosen again as a leaf of a batch, it is read again, and is another file by now.
        let now = composer.file("a", 2);
        assert_eq!(now.id, seen.id);
        assert_eq!(
            composer.refusal(&with_files(&[seen])),
            IpcErrorCode::FileChanged
        );
        assert!(composer.compose(&with_files(&[now])).is_ok());
    }

    #[test]
    fn a_record_for_oneself_is_sealed_by_the_preferred_scheme() {
        let composer = Composer::new();
        let to_self = |scheme_preference| ComposeParamsDto {
            seal_to_self: true,
            scheme_preference,
            ..with_files(&[composer.file("a", 1)])
        };
        let classical = composer.compose(&to_self(Kem::X25519)).unwrap();
        let hybrid = composer.compose(&to_self(Kem::Mlkem768X25519)).unwrap();
        for (record, key, kem) in [
            (&classical, &composer.author.x25519_pub, Kem::X25519),
            (&hybrid, &composer.author.xwing_pub, Kem::Mlkem768X25519),
        ] {
            assert_eq!(
                record.plan.content,
                Content::Sealed {
                    recipient_keys: vec![key.clone().unwrap()],
                    kem,
                    recipients: Vec::new(),
                }
            );
        }
        assert!(classical.shape.record_bytes < hybrid.shape.record_bytes);
    }

    #[test]
    fn the_addresses_of_the_recipients_decide_the_scheme() {
        let composer = Composer::new();
        let recipients = vec![address(1), address(2)];
        let params = ComposeParamsDto {
            seal_to_self: true,
            seal_to_recipients: true,
            recipients: recipients.clone(),
            ..with_files(&[composer.file("a", 1)])
        };
        let record = composer.compose(&params).unwrap();
        let own = composer.author.x25519_pub.clone().unwrap();
        assert_eq!(
            record.plan.content,
            Content::Sealed {
                recipient_keys: vec!["01".repeat(32), "02".repeat(32), own],
                kem: Kem::X25519,
                recipients,
            }
        );
        assert_eq!(record.shape.recipient_count, 3);
    }

    #[test]
    fn a_record_that_no_transaction_can_carry_is_refused() {
        let composer = Composer::new();
        let params = with_files(&vec![composer.file("a", 1); 1000]);
        assert_eq!(composer.refusal(&params), IpcErrorCode::RecordTooLarge);
    }

    #[test]
    fn a_line_is_hashed_as_it_stands_and_a_hash_is_read_without_its_blanks() {
        let hash = |text: &str| cardanowall::hash::sha256(text.as_bytes());
        let of = |text: &str, hash_each_line, files: &[String]| {
            parse_merkle_leaves(&MerkleBatchDto {
                files: files.to_vec(),
                text: text.to_string(),
                hash_each_line,
                upload_manifest: true,
            })
        };
        let leaves = of("  one \n \n\ntwo\r\n", true, &[]).unwrap();
        assert_eq!(leaves, [hash("  one "), hash("two")]);
        let (first, second) = ("ab".repeat(32), "CD".repeat(32));
        let leaves = of(
            &format!("  {second} \n"),
            false,
            std::slice::from_ref(&first),
        )
        .unwrap();
        assert_eq!(leaves, [[0xAB; 32], [0xCD; 32]]);
        for (text, hash_each_line, files) in [
            ("a line", true, &[first][..]),
            ("a line", false, &[]),
            (" \n", true, &[]),
        ] {
            assert!(of(text, hash_each_line, files).is_err(), "{text}");
        }
    }
}
