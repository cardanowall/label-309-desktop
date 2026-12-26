//! What one part of a publication publishes, as the user confirmed it.
//!
//! A plan is kept with the publication until that is finished, so it holds no secret: a
//! passphrase is asked for again when it is needed again.

use std::path::PathBuf;

use cardanowall::merkle::MERKLE_ALG_ID;
use cardanowall::sealed_poe::{SealedKem, KEM_MLKEM768X25519, KEM_X25519};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::record::{hashes_of, hex_sha256, Hashes};
use crate::db::sent::scheme;
use crate::files::FileHashes;
use crate::ipc::error::IpcError;
use crate::network::DeploymentNetwork;

/// The largest Merkle batch. The leaves are held in memory, and so is the list of them
/// when it is stored: 32 bytes for each. Far above any real batch.
pub const MAX_MERKLE_LEAVES: usize = 1_048_576;

/// The lines of a typed Merkle batch that are leaves, as they were typed. One with nothing
/// but blanks in it is none.
pub fn typed_leaves(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.trim().is_empty())
}

/// One record: its files, its Merkle batch, or both. The leaves of the batch are kept
/// beside the plan, for there can be a million of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartPlan {
    /// The files, in the order of the record.
    pub files: Vec<PlannedFile>,
    /// What becomes of them.
    pub content: Content,
    /// Whether the list of the leaves is stored too, for anyone to read. Without it, the
    /// record has the root alone.
    pub store_leaves: bool,
    /// The public key (hex) of whoever signs the record, if it is signed.
    pub signed_by: Option<String>,
    /// The transaction (hex) whose record this one supersedes.
    pub supersedes_tx: Option<String>,
}

/// A file with the content the user saw the hashes of. That is what is published. If
/// something else is at the path by then, nothing is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedFile {
    pub path: PathBuf,
    /// The SHA-256 (hex).
    pub sha256: String,
    /// The BLAKE2b-256 (hex).
    pub blake2b256: String,
    /// In bytes.
    pub size: u64,
}

impl PlannedFile {
    #[must_use]
    pub fn new(path: PathBuf, content: &FileHashes) -> Self {
        Self {
            path,
            sha256: cardanowall::hex::encode(&content.sha256),
            blake2b256: cardanowall::hex::encode(&content.blake2b256),
            size: content.size,
        }
    }

    /// Its hashes, as the record has them.
    pub(super) fn hashes(&self) -> Result<Hashes, IpcError> {
        let digest = |hex: &str| {
            let bytes = cardanowall::hex::decode(hex).ok();
            bytes
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(IpcError::internal)
        };
        Ok(hashes_of(
            &digest(&self.sha256)?,
            &digest(&self.blake2b256)?,
        ))
    }

    /// Whether it is known where it is. Of one that was chosen on another device there is only
    /// the name.
    pub(super) fn has_place(&self) -> bool {
        self.path.is_absolute()
    }

    /// Whether this is its content.
    pub(super) fn is(&self, content: &FileHashes) -> bool {
        *self == Self::new(self.path.clone(), content)
    }
}

/// What becomes of the files of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Content {
    /// They are stored for anyone to read.
    Public,
    /// They stay here. The record has their hashes.
    HashOnly,
    /// They are stored sealed to recipients.
    Sealed {
        /// The public key (hex) of every recipient. The one who publishes is among them
        /// if they are to read it too.
        recipient_keys: Vec<String>,
        /// The scheme of all these keys.
        kem: Kem,
        /// The addresses the user gave, for Sent.
        recipients: Vec<String>,
    },
    /// They are stored sealed with a passphrase.
    Passphrase,
}

/// The scheme the keys of a sealed record are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Kem {
    X25519,
    Mlkem768X25519,
}

impl Kem {
    fn id(self) -> &'static str {
        match self {
            Self::X25519 => KEM_X25519,
            Self::Mlkem768X25519 => KEM_MLKEM768X25519,
        }
    }
}

impl From<Kem> for SealedKem {
    fn from(kem: Kem) -> Self {
        match kem {
            Kem::X25519 => Self::X25519,
            Kem::Mlkem768X25519 => Self::Mlkem768X25519,
        }
    }
}

impl PartPlan {
    /// # Errors
    ///
    /// An internal error: every plan is written by [`to_json`](Self::to_json).
    pub fn from_json(json: &str) -> Result<Self, IpcError> {
        serde_json::from_str(json).map_err(|_| IpcError::internal())
    }

    /// # Errors
    ///
    /// An internal error for a path that is not Unicode. Such a file is refused when it
    /// is chosen.
    pub fn to_json(&self) -> Result<String, IpcError> {
        serde_json::to_string(self).map_err(|_| IpcError::internal())
    }

    /// Whether what it stores can be read only by some.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        matches!(self.content, Content::Sealed { .. } | Content::Passphrase)
    }

    /// Whether it is sealed and how, as [`scheme`] has it.
    #[must_use]
    pub fn scheme(&self) -> i64 {
        match self.content {
            Content::HashOnly | Content::Public => scheme::OPEN,
            Content::Sealed { .. } => scheme::SEALED,
            Content::Passphrase => scheme::PASSPHRASE,
        }
    }

    /// Whether its files are stored, sealed or not.
    #[must_use]
    pub fn stores_files(&self) -> bool {
        self.content != Content::HashOnly
    }

    /// How many files it has, a stored list of leaves among them.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.files.len() + usize::from(self.store_leaves)
    }

    /// The addresses the user sealed it to, as Sent keeps them.
    #[must_use]
    pub fn recipients_json(&self) -> Option<String> {
        match &self.content {
            Content::Sealed { recipients, .. } if !recipients.is_empty() => {
                serde_json::to_string(recipients).ok()
            }
            _ => None,
        }
    }

    /// What it publishes on `network`, in a form that is the same for two parts that
    /// publish the same: the content, whoever may read it, the author and the record it
    /// supersedes. Two sealed records of one file are never the same bytes, so the bytes
    /// cannot tell.
    #[must_use]
    pub fn what(&self, network: DeploymentNetwork, merkle_root: Option<[u8; 32]>) -> String {
        let files: Vec<[&String; 2]> = self
            .files
            .iter()
            .map(|file| [&file.sha256, &file.blake2b256])
            .collect();
        let read_by = match &self.content {
            Content::Public => serde_json::json!("everyone"),
            Content::HashOnly => serde_json::json!("nobody"),
            Content::Passphrase => serde_json::json!("passphrase"),
            Content::Sealed {
                recipient_keys,
                kem,
                ..
            } => {
                let mut keys = recipient_keys.clone();
                keys.sort_unstable();
                keys.dedup();
                serde_json::json!({ "kem": kem.id(), "keys": keys })
            }
        };
        let merkle = merkle_root.map(|root| {
            serde_json::json!({
                "alg": MERKLE_ALG_ID,
                "root": cardanowall::hex::encode(&root),
                "stored": self.store_leaves,
            })
        });
        let what = serde_json::json!({
            "network": network.as_str(),
            "files": files,
            "read_by": read_by,
            "merkle": merkle,
            "signed_by": self.signed_by,
            "supersedes": self.supersedes_tx,
        });
        hex_sha256(what.to_string().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, content: u8) -> PlannedFile {
        let content = FileHashes {
            sha256: [content; 32],
            blake2b256: [content; 32],
            size: 1,
        };
        PlannedFile::new(path.into(), &content)
    }

    fn sealed_to(keys: &[&str], recipients: &[&str]) -> PartPlan {
        let owned = |list: &[&str]| list.iter().map(ToString::to_string).collect();
        PartPlan {
            files: vec![file("a.pdf", 1)],
            content: Content::Sealed {
                recipient_keys: owned(keys),
                kem: Kem::X25519,
                recipients: owned(recipients),
            },
            store_leaves: false,
            signed_by: None,
            supersedes_tx: None,
        }
    }

    #[test]
    fn a_plan_is_read_back_as_it_was_written() {
        for content in [
            Content::Public,
            Content::HashOnly,
            Content::Passphrase,
            sealed_to(&["aa"], &["age1x"]).content,
        ] {
            let plan = PartPlan {
                content,
                store_leaves: true,
                signed_by: Some("bb".into()),
                supersedes_tx: Some("cc".into()),
                ..sealed_to(&[], &[])
            };
            assert_eq!(PartPlan::from_json(&plan.to_json().unwrap()).unwrap(), plan);
        }
    }

    #[test]
    fn the_same_thing_is_recognised_whatever_the_file_or_a_contact_is_called() {
        let network = DeploymentNetwork::Mainnet;
        let one = sealed_to(&["aa", "bb"], &["age1x"]);
        let other = PartPlan {
            files: vec![file("elsewhere/b.pdf", 1)],
            ..sealed_to(&["bb", "aa"], &["age1y"])
        };
        assert_eq!(one.what(network, None), other.what(network, None));
    }

    #[test]
    fn whatever_makes_another_record_makes_it_another_thing() {
        let network = DeploymentNetwork::Mainnet;
        let plan = PartPlan {
            content: Content::Public,
            store_leaves: true,
            ..sealed_to(&[], &[])
        };
        let with = |change: fn(&mut PartPlan)| {
            let mut changed = plan.clone();
            change(&mut changed);
            changed.what(network, Some([7; 32]))
        };
        let all = [
            with(|_| {}),
            with(|plan| plan.content = Content::HashOnly),
            with(|plan| plan.content = Content::Passphrase),
            with(|plan| plan.content = sealed_to(&["aa"], &[]).content),
            with(|plan| plan.content = sealed_to(&["aa", "bb"], &[]).content),
            with(|plan| plan.store_leaves = false),
            with(|plan| plan.signed_by = Some("aa".into())),
            with(|plan| plan.supersedes_tx = Some("aa".into())),
            with(|plan| plan.files = vec![file("a.pdf", 2)]),
            with(|plan| plan.files.push(file("a.pdf", 1))),
            plan.what(DeploymentNetwork::Preprod, Some([7; 32])),
            plan.what(network, Some([8; 32])),
            plan.what(network, None),
        ];
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), all.len());
    }
}
