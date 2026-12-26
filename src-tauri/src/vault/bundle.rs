//! The secret part of the vault: the seed and the label of every identity.
//!
//! Every tree and every encoding that has a seed in it is held by something that wipes it,
//! from the moment it exists.

use cardanowall::cbor::{decode_canonical_cbor, CborValue};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::cbor::{map, Fields, Wiped, BYTE_ORDER_MARK};
use super::errors::VaultError;
use crate::secret::SecretSeed;

/// The most identities in a vault. No user gets near it.
pub const MAX_IDENTITIES: usize = 256;
/// The longest label, in bytes.
pub const MAX_LABEL_BYTES: usize = 256;
/// The longest moment, in bytes: one of this app has 20 to 30.
const MAX_MOMENT_BYTES: usize = 64;
/// The length of a seed.
pub const SEED_LEN: usize = 32;

/// One identity of the vault.
pub struct IdentityEntry {
    /// Its id, which this vault gave it.
    pub id: Uuid,
    /// The seed that all its keys come from.
    pub seed: SecretSeed,
    /// What the user calls it. As secret as the seed: it may name a person.
    pub label: Zeroizing<String>,
    /// When it came into the vault (ISO 8601).
    pub created_at: String,
    /// Whether the user has put it away.
    pub archived: bool,
}

impl std::fmt::Debug for IdentityEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityEntry")
            .field("id", &self.id)
            .field("seed", &"<redacted>")
            .field("label", &"<redacted>")
            .field("archived", &self.archived)
            .finish()
    }
}

/// The plaintext of the encrypted part.
///
/// # Errors
///
/// [`VaultError::Full`] for too many identities, and [`VaultError::LabelTooLong`].
pub fn encode(identities: &[IdentityEntry]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if identities.len() > MAX_IDENTITIES {
        return Err(VaultError::Full);
    }
    for entry in identities {
        check_label(&entry.label)?;
    }
    // Every copy of a seed belongs to the tree as soon as it is made.
    let mut tree = Wiped(CborValue::Array(Vec::with_capacity(identities.len())));
    if let CborValue::Array(items) = &mut tree.0 {
        items.extend(identities.iter().map(|entry| {
            map(vec![
                ("id", CborValue::bytes(entry.id.as_bytes().to_vec())),
                ("seed", CborValue::bytes(entry.seed.expose().to_vec())),
                ("label", CborValue::text(entry.label.as_str())),
                ("created_at", CborValue::text(entry.created_at.clone())),
                ("archived", CborValue::Bool(entry.archived)),
            ])
        }));
    }
    tree.encode()
}

/// See that an identity can be called `label`.
///
/// # Errors
///
/// [`VaultError::LabelTooLong`], and [`VaultError::LabelUnusable`] for one that could be
/// written and never be read again.
pub fn check_label(label: &str) -> Result<(), VaultError> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(VaultError::LabelTooLong);
    }
    if label.starts_with(BYTE_ORDER_MARK) {
        return Err(VaultError::LabelUnusable);
    }
    Ok(())
}

/// Read the plaintext of the encrypted part.
///
/// # Errors
///
/// [`VaultError::VaultCorrupt`] for anything that [`encode`] would not have written.
pub fn decode(plaintext: &[u8]) -> Result<Vec<IdentityEntry>, VaultError> {
    let tree = Wiped(decode_canonical_cbor(plaintext).map_err(|_| VaultError::VaultCorrupt)?);
    let CborValue::Array(items) = &tree.0 else {
        return Err(VaultError::VaultCorrupt);
    };
    if items.len() > MAX_IDENTITIES {
        return Err(VaultError::VaultCorrupt);
    }
    items.iter().map(decode_entry).collect()
}

fn decode_entry(item: &CborValue) -> Result<IdentityEntry, VaultError> {
    let fields = Fields::of(item, &["id", "seed", "label", "created_at", "archived"])?;
    let label = fields.text("label")?;
    let created_at = fields.text("created_at")?;
    if label.len() > MAX_LABEL_BYTES || created_at.len() > MAX_MOMENT_BYTES {
        return Err(VaultError::VaultCorrupt);
    }
    Ok(IdentityEntry {
        id: Uuid::from_bytes(*fields.array("id")?),
        seed: SecretSeed::new(*fields.array("seed")?),
        label: Zeroizing::new(label.to_string()),
        created_at: created_at.to_string(),
        archived: fields.boolean("archived")?,
    })
}

#[cfg(test)]
mod tests {
    use cardanowall::cbor::encode_canonical_cbor;

    use super::*;

    fn entry(seed: u8, label: &str, archived: bool) -> IdentityEntry {
        IdentityEntry {
            id: Uuid::from_bytes([seed; 16]),
            seed: SecretSeed::new([seed; SEED_LEN]),
            label: Zeroizing::new(label.to_string()),
            created_at: "2026-06-13T00:00:00Z".to_string(),
            archived,
        }
    }

    #[test]
    fn identities_are_read_back_as_they_were_written() {
        assert!(decode(&encode(&[]).unwrap()).unwrap().is_empty());
        let written = [entry(1, "alice", false), entry(2, "", true)];
        let read = decode(&encode(&written).unwrap()).unwrap();
        assert_eq!(read.len(), 2);
        for (read, written) in read.iter().zip(&written) {
            assert_eq!(read.id, written.id);
            assert_eq!(read.seed.expose(), written.seed.expose());
            assert_eq!(read.label, written.label);
            assert_eq!(read.created_at, written.created_at);
            assert_eq!(read.archived, written.archived);
        }
    }

    #[test]
    fn what_goes_beyond_the_limits_is_not_written() {
        let longest = "x".repeat(MAX_LABEL_BYTES);
        assert!(encode(&[entry(1, &longest, false)]).is_ok());
        let longer = [entry(1, "fits", false), entry(2, &(longest + "x"), false)];
        assert_eq!(encode(&longer), Err(VaultError::LabelTooLong));
        // Such a mark comes with text that is copied from some files, and is not seen.
        let marked = [entry(1, "\u{feff}Work", false)];
        assert_eq!(encode(&marked), Err(VaultError::LabelUnusable));
        let mut many: Vec<_> = (0..MAX_IDENTITIES).map(|_| entry(1, "", false)).collect();
        assert!(encode(&many).is_ok());
        many.push(entry(1, "", false));
        assert_eq!(encode(&many), Err(VaultError::Full));
    }

    #[test]
    fn an_entry_that_is_not_whole_is_refused() {
        let with = |seed: Vec<u8>, created_at: &str, extra: Option<(&'static str, CborValue)>| {
            let mut fields = vec![
                ("id", CborValue::bytes(vec![0; 16])),
                ("seed", CborValue::bytes(seed)),
                ("label", CborValue::text("x")),
                ("created_at", CborValue::text(created_at)),
                ("archived", CborValue::Bool(false)),
            ];
            fields.extend(extra);
            let tree = CborValue::Array(vec![map(fields)]);
            decode(&encode_canonical_cbor(&tree).unwrap())
        };
        assert!(with(vec![0; 32], "t", None).is_ok());
        for refused in [
            with(vec![0; 31], "t", None),
            with(vec![0; 32], &"t".repeat(MAX_MOMENT_BYTES + 1), None),
            with(vec![0; 32], "t", Some(("unknown", CborValue::Bool(true)))),
        ] {
            assert_eq!(refused.unwrap_err(), VaultError::VaultCorrupt);
        }
    }
}
