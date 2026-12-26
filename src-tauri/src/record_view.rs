//! Shared projection of a validated record item onto the sealed-PoE envelope.
//!
//! Both the trial-decrypt scan ([`crate::inbox::scan`]) and the recipient open
//! path ([`crate::open`]) need to turn a structurally-validated item's `enc`
//! block into the discriminated [`SealedEnvelope`] the unwrap / trial-decrypt
//! path consumes. This is the single copy of that bridge so the two paths can
//! never diverge on what counts as a sealed-recipient envelope.
//!
//! The structural validator yields an [`EncryptionEnvelope`] whose typed
//! scheme-1 arm keeps every per-slot field optional (the schema layer cannot
//! know the KEM from a slot in isolation). [`envelope_from_item`] bridges that
//! arm to the sealed-PoE [`ParsedEnvelope`] and dispatches on `enc.kem`; it
//! returns `None` for anything that is not a recognised sealed-recipient
//! envelope (an opaque envelope under an unsupported KEM, a passphrase-only
//! block, a missing field, or an unknown KEM).

use cardanowall::poe_standard::{EncScheme1, EncryptionEnvelope, ItemEntry};
use cardanowall::sealed_poe::{
    sealed_envelope_from_parsed, ParsedEnvelope, ParsedSlot, PassphraseSealedEnvelope,
    SealedEnvelope,
};

/// Convert an item's `enc` block to a [`SealedEnvelope`], or `None` when the item
/// carries no trial-decryptable sealed-recipient envelope (a public item, an
/// opaque envelope under an unsupported KEM, or a passphrase-only block).
#[must_use]
pub fn envelope_from_item(item: &ItemEntry) -> Option<SealedEnvelope> {
    let EncryptionEnvelope::Scheme1(enc) = item.enc.as_ref()? else {
        // An opaque envelope (unsupported identifiers, preserved verbatim) has no
        // recipient key path this build can attempt.
        return None;
    };
    sealed_envelope_from_parsed(&parsed_from_scheme1(enc))
}

/// Project an item's `enc` block onto the passphrase-path envelope a passphrase
/// open consumes, or `None` when the item is not a passphrase-sealed scheme-1
/// envelope (public, recipient-sealed, opaque, or a passphrase block missing a
/// KDF parameter). Every field is public (identifiers, salt, params, nonce) —
/// the passphrase itself is the key material and never appears here.
///
/// A separate classification from [`envelope_from_item`] — the recipient path's
/// projection stays untouched (it correctly returns `None` for a passphrase-only
/// block), and this is the passphrase path's counterpart, so the two sealed
/// classes never blur.
#[must_use]
pub fn passphrase_envelope_from_item(item: &ItemEntry) -> Option<PassphraseSealedEnvelope> {
    let EncryptionEnvelope::Scheme1(enc) = item.enc.as_ref()? else {
        return None;
    };
    enc.passphrase_envelope()
}

/// Map the validator's typed scheme-1 envelope to the sealed-PoE
/// [`ParsedEnvelope`], field for field.
fn parsed_from_scheme1(enc: &EncScheme1) -> ParsedEnvelope {
    ParsedEnvelope {
        scheme: i64::try_from(enc.scheme).ok(),
        aead: Some(enc.aead.clone()),
        kem: enc.kem.clone(),
        nonce: Some(enc.nonce.clone()),
        slots: enc.slots.as_ref().map(|slots| {
            slots
                .iter()
                .map(|s| ParsedSlot {
                    epk: s.epk.clone(),
                    kem_ct: s.kem_ct.clone(),
                    wrap: s.wrap.clone(),
                })
                .collect()
        }),
        slots_mac: enc.slots_mac.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;

    use cardanowall::poe_standard::{EncScheme1, EncryptionEnvelope, ItemEntry, Slot};
    use cardanowall::sealed_poe::{ecies_sealed_poe_wrap, SealedKem, SealedSlots, WrapArgs};
    use cardanowall::seed_derive::derive_x25519_keypair;

    /// A public (unencrypted) item yields no sealed envelope.
    #[test]
    fn public_item_is_not_sealed() {
        let item = ItemEntry {
            hashes: vec![("sha2-256".to_string(), vec![0u8; 32])],
            uris: None,
            enc: None,
        };
        assert!(envelope_from_item(&item).is_none());
    }

    /// An opaque envelope (a KEM this build does not model) yields no sealed
    /// envelope — it is a valid third-party record we simply cannot open.
    #[test]
    fn opaque_envelope_is_not_sealed() {
        let item = ItemEntry {
            hashes: vec![("sha2-256".to_string(), vec![0u8; 32])],
            uris: None,
            enc: Some(EncryptionEnvelope::Opaque(
                cardanowall::cbor::CborValue::Null,
            )),
        };
        assert!(envelope_from_item(&item).is_none());
    }

    /// A real scheme-1 X25519 envelope round-trips to a [`SealedEnvelope`] whose
    /// slot count matches what was sealed.
    #[test]
    fn scheme1_x25519_projects_to_a_sealed_envelope() {
        let recipient = derive_x25519_keypair(&[0x42u8; 32]).unwrap();
        let hashes: BTreeMap<String, Vec<u8>> = [(
            "sha2-256".to_string(),
            cardanowall::hash::sha256(b"hi").to_vec(),
        )]
        .into();
        let sealed = ecies_sealed_poe_wrap(WrapArgs {
            plaintext: b"hi",
            hashes: &hashes,
            recipient_public_keys: &[recipient.public_key.to_vec()],
            kem: SealedKem::X25519,
        })
        .unwrap();
        let env = sealed.envelope;
        let slots = match &env.slots {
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
        let item = ItemEntry {
            hashes: hashes.into_iter().collect(),
            uris: Some(vec!["ar://x".to_string()]),
            enc: Some(EncryptionEnvelope::Scheme1(EncScheme1 {
                scheme: u64::try_from(env.scheme).unwrap(),
                aead: env.aead.clone(),
                nonce: env.nonce.clone(),
                kem: Some(env.kem.clone()),
                slots: Some(slots),
                slots_mac: Some(env.slots_mac.clone()),
                passphrase: None,
            })),
        };
        let projected = envelope_from_item(&item).expect("scheme-1 X25519 is sealed");
        assert_eq!(projected.slots.len(), 1);
    }

    /// A passphrase-only scheme-1 envelope is NOT a recipient envelope (the
    /// recipient projection stays `None`) but IS classified by the passphrase
    /// projection, which surfaces the exact wire KDF fields an open needs.
    #[test]
    fn passphrase_block_classifies_separately_from_recipient() {
        use cardanowall::poe_standard::PassphraseBlock;
        let item = ItemEntry {
            hashes: vec![("sha2-256".to_string(), vec![0u8; 32])],
            uris: Some(vec!["ar://x".to_string()]),
            enc: Some(EncryptionEnvelope::Scheme1(EncScheme1 {
                scheme: 1,
                aead: "chacha20-poly1305-stream64k".to_string(),
                nonce: vec![7u8; 24],
                kem: None,
                slots: None,
                slots_mac: None,
                passphrase: Some(PassphraseBlock {
                    alg: "argon2id".to_string(),
                    salt: vec![0x11; 16],
                    params: vec![
                        ("m".to_string(), 65536),
                        ("t".to_string(), 3),
                        ("p".to_string(), 1),
                    ],
                }),
            })),
        };
        assert!(
            envelope_from_item(&item).is_none(),
            "a passphrase-only block has no recipient key path"
        );
        let pw = passphrase_envelope_from_item(&item).expect("passphrase-sealed");
        assert_eq!(pw.passphrase.alg, "argon2id");
        let params = pw.passphrase.params;
        assert_eq!((params.m, params.t, params.p), (65536, 3, 1));
        assert_eq!(pw.passphrase.salt.len(), 16);
        assert_eq!(pw.nonce.len(), 24);

        // A passphrase block missing a KDF parameter does not classify (the open
        // cannot derive), and a recipient envelope never classifies as passphrase.
        let missing_param = ItemEntry {
            hashes: vec![("sha2-256".to_string(), vec![0u8; 32])],
            uris: None,
            enc: Some(EncryptionEnvelope::Scheme1(EncScheme1 {
                scheme: 1,
                aead: "chacha20-poly1305-stream64k".to_string(),
                nonce: vec![7u8; 24],
                kem: None,
                slots: None,
                slots_mac: None,
                passphrase: Some(PassphraseBlock {
                    alg: "argon2id".to_string(),
                    salt: vec![0x11; 16],
                    params: vec![("m".to_string(), 65536)],
                }),
            })),
        };
        assert!(passphrase_envelope_from_item(&missing_param).is_none());
    }
}
