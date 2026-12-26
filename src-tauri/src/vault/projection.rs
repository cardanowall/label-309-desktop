//! The public keys of an identity, and the forms in which they are shown.

use serde::{Deserialize, Serialize};
use specta::Type;

use cardanowall::hex;
use cardanowall::recipient::{encode_age_x25519_recipient, encode_age_xwing_recipient};
use cardanowall::seed_derive::{
    derive_ed25519_keypair, derive_mlkem768x25519_keypair, derive_x25519_keypair,
    MLKEM768X25519_PUBLIC_KEY_LENGTH,
};

use super::errors::VaultError;
use super::fingerprint::fingerprint_hex;

/// The public keys of an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKeys {
    /// The key its signatures are checked with.
    pub ed25519: [u8; 32],
    /// The classical key to encrypt to it with.
    pub x25519: [u8; 32],
    /// The hybrid post-quantum key (ML-KEM-768 and X25519) to encrypt to it with.
    pub xwing: Box<[u8; MLKEM768X25519_PUBLIC_KEY_LENGTH]>,
}

impl PublicKeys {
    /// The public keys of the identity with this seed.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if the derivation fails, which it does not for a seed of
    /// the right length.
    pub fn of_seed(seed: &[u8; 32]) -> Result<Self, VaultError> {
        let failed = |_| VaultError::Crypto;
        Ok(Self {
            ed25519: derive_ed25519_keypair(seed).map_err(failed)?.public_key,
            x25519: derive_x25519_keypair(seed).map_err(failed)?.public_key,
            xwing: Box::new(
                derive_mlkem768x25519_keypair(seed)
                    .map_err(failed)?
                    .public_key,
            ),
        })
    }

    /// The forms in which they are shown.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if they cannot be written as recipients.
    pub fn projection(&self) -> Result<CandidateProjection, VaultError> {
        let ed25519_pub = hex::encode(&self.ed25519);
        Ok(CandidateProjection {
            fingerprint: fingerprint_hex(&ed25519_pub),
            ed25519_pub,
            x25519_pub: hex::encode(&self.x25519),
            xwing_pub: hex::encode(self.xwing.as_slice()),
            age_recipient: encode_age_x25519_recipient(&self.x25519)
                .map_err(|_| VaultError::Crypto)?,
            age1pqc_recipient: encode_age_xwing_recipient(self.xwing.as_slice())
                .map_err(|_| VaultError::Crypto)?,
        })
    }
}

/// What is shown of an identity that is not in the vault yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CandidateProjection {
    /// Ed25519 signing public key, lowercase hex (32 bytes → 64 chars).
    pub ed25519_pub: String,
    /// X25519 classical KEM public key, lowercase hex.
    pub x25519_pub: String,
    /// X-Wing (ML-KEM-768 + X25519) hybrid KEM public key, lowercase hex.
    pub xwing_pub: String,
    /// KEM-agnostic identity fingerprint = the Ed25519 public-key hex.
    pub fingerprint: String,
    /// Classical `age1…` recipient encoding.
    pub age_recipient: String,
    /// Hybrid PQ `age1pqc1…` recipient encoding.
    pub age1pqc_recipient: String,
}

/// What is shown of an identity in the vault: its public side, without its label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IdentityProjection {
    /// The identity UUID, as a string.
    pub identity_id: String,
    /// Ed25519 signing public key, lowercase hex (32 bytes → 64 chars).
    pub ed25519_pub: String,
    /// X25519 classical KEM public key, lowercase hex.
    pub x25519_pub: String,
    /// X-Wing (ML-KEM-768 + X25519) hybrid KEM public key, lowercase hex.
    pub xwing_pub: String,
    /// KEM-agnostic identity fingerprint = the Ed25519 public-key hex.
    pub fingerprint: String,
    /// Classical `age1…` recipient encoding.
    pub age_recipient: String,
    /// Hybrid PQ `age1pqc1…` recipient encoding.
    pub age1pqc_recipient: String,
    /// Whether the identity is soft-archived.
    pub archived: bool,
    /// Creation timestamp (ISO-8601).
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_shown_has_every_key_and_not_the_seed() {
        let shown = PublicKeys::of_seed(&[7; 32]).unwrap().projection().unwrap();
        assert_eq!(shown.ed25519_pub.len(), 64);
        assert_eq!(shown.x25519_pub.len(), 64);
        assert_eq!(shown.xwing_pub.len(), 1216 * 2);
        assert_eq!(shown.fingerprint, shown.ed25519_pub);
        assert!(shown.age_recipient.starts_with("age1"));
        assert!(shown.age1pqc_recipient.starts_with("age1pqc1"));
        let everything = serde_json::to_string(&shown).unwrap();
        assert!(!everything.contains(&hex::encode(&[7; 32])));
    }
}
