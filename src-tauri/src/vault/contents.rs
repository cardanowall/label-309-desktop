//! What is public of what is in the vault, readable while it is locked: how many
//! times it was written, and who its identities are.
//!
//! This part is written anew with every change. The seal of the file vouches for it,
//! and only the data key can check the seal, so while the vault is locked it is no
//! more than what the file says.

use cardanowall::cbor::{decode_canonical_cbor, CborValue};
use uuid::Uuid;

use super::bundle::MAX_IDENTITIES;
use super::cbor::{encode, map, Fields};
use super::errors::VaultError;
use super::projection::{IdentityProjection, PublicKeys};

/// The readable contents of a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// The id of the vault, given when it was created. It stays the same whatever is
    /// changed in it or about its protection.
    pub vault: Uuid,
    /// How many times the vault was written, this time included.
    pub revision: u64,
    /// The revision since which it was changed without the keychain having said whether that was
    /// the latest one, if it was.
    pub unasked_since: Option<u64>,
    /// The salt of the key of the body, drawn for this write.
    pub body_salt: [u8; 32],
    /// The identities, in the order of their ids.
    pub identities: Vec<PublicIdentity>,
}

/// What is public of an identity. Its label is not: that is in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicIdentity {
    /// Its id, which this vault gave it.
    pub id: Uuid,
    /// Its public keys.
    pub keys: PublicKeys,
    /// Whether the user has put it away.
    pub archived: bool,
    /// When it came into the vault (ISO 8601).
    pub created_at: String,
}

impl PublicIdentity {
    /// The form in which the rest of the app and the window get it.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if the keys cannot be written as recipients.
    pub fn projection(&self) -> Result<IdentityProjection, VaultError> {
        let keys = self.keys.projection()?;
        Ok(IdentityProjection {
            identity_id: self.id.to_string(),
            ed25519_pub: keys.ed25519_pub,
            x25519_pub: keys.x25519_pub,
            xwing_pub: keys.xwing_pub,
            fingerprint: keys.fingerprint,
            age_recipient: keys.age_recipient,
            age1pqc_recipient: keys.age1pqc_recipient,
            archived: self.archived,
            created_at: self.created_at.clone(),
        })
    }

    fn to_cbor(&self) -> CborValue {
        map(vec![
            ("id", CborValue::bytes(self.id.as_bytes().to_vec())),
            ("ed25519", CborValue::bytes(self.keys.ed25519.to_vec())),
            ("x25519", CborValue::bytes(self.keys.x25519.to_vec())),
            ("xwing", CborValue::bytes(self.keys.xwing.to_vec())),
            ("archived", CborValue::Bool(self.archived)),
            ("created_at", CborValue::text(self.created_at.clone())),
        ])
    }

    fn from_cbor(value: &CborValue) -> Result<Self, VaultError> {
        let keys = &["id", "ed25519", "x25519", "xwing", "archived", "created_at"];
        let fields = Fields::of(value, keys)?;
        Ok(Self {
            id: Uuid::from_bytes(*fields.array("id")?),
            keys: PublicKeys {
                ed25519: *fields.array("ed25519")?,
                x25519: *fields.array("x25519")?,
                xwing: Box::new(*fields.array("xwing")?),
            },
            archived: fields.boolean("archived")?,
            created_at: fields.text("created_at")?.to_string(),
        })
    }
}

/// The one key that is not always there.
const UNASKED_SINCE: &str = "unasked_since";

impl Contents {
    /// The bytes of the readable part.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if encoding fails, which it does not for this shape.
    pub fn encode(&self) -> Result<Vec<u8>, VaultError> {
        let identities = self.identities.iter().map(PublicIdentity::to_cbor);
        let mut entries = vec![
            ("vault", CborValue::bytes(self.vault.as_bytes().to_vec())),
            ("revision", CborValue::Unsigned(self.revision)),
            ("body_salt", CborValue::bytes(self.body_salt.to_vec())),
            ("identities", CborValue::Array(identities.collect())),
        ];
        if let Some(revision) = self.unasked_since {
            entries.push((UNASKED_SINCE, CborValue::Unsigned(revision)));
        }
        encode(entries)
    }

    /// Read the readable part.
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultCorrupt`] for anything that [`encode`](Self::encode) would
    /// not have written.
    pub fn decode(bytes: &[u8]) -> Result<Self, VaultError> {
        let value = decode_canonical_cbor(bytes).map_err(|_| VaultError::VaultCorrupt)?;
        let keys = &[
            "vault",
            "revision",
            "body_salt",
            "identities",
            UNASKED_SINCE,
        ];
        let fields = Fields::of(&value, keys)?;
        let revision = fields.unsigned("revision")?;
        let unasked_since = match fields.optional(UNASKED_SINCE) {
            Some(_) => Some(fields.unsigned(UNASKED_SINCE)?),
            None => None,
        };
        if unasked_since.is_some_and(|since| since >= revision) {
            return Err(VaultError::VaultCorrupt);
        }
        let identities = fields.list("identities")?;
        if identities.len() > MAX_IDENTITIES {
            return Err(VaultError::VaultCorrupt);
        }
        Ok(Self {
            vault: Uuid::from_bytes(*fields.array("vault")?),
            revision,
            unasked_since,
            body_salt: *fields.array("body_salt")?,
            identities: identities
                .iter()
                .map(PublicIdentity::from_cbor)
                .collect::<Result<_, _>>()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_are_read_back_as_they_were_written() {
        let identity = |seed: u8, archived| PublicIdentity {
            id: Uuid::from_bytes([seed; 16]),
            keys: PublicKeys::of_seed(&[seed; 32]).unwrap(),
            archived,
            created_at: "2026-06-13T00:00:00Z".to_string(),
        };
        let contents = |unasked_since| Contents {
            vault: Uuid::from_bytes([7; 16]),
            revision: 12,
            unasked_since,
            body_salt: [9; 32],
            identities: vec![identity(1, false), identity(2, true)],
        };
        let read = |contents: &Contents| Contents::decode(&contents.encode().unwrap());
        for contents in [contents(None), contents(Some(11))] {
            assert_eq!(read(&contents), Ok(contents));
        }
        // Every write counts, also those that nobody was asked about.
        let wrong = read(&contents(Some(12)));
        assert_eq!(wrong, Err(VaultError::VaultCorrupt));
        let contents = contents(None);
        let shown = contents.identities[1].projection().unwrap();
        assert_eq!(shown.identity_id, Uuid::from_bytes([2; 16]).to_string());
        assert!(shown.archived);
    }
}
