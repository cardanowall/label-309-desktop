//! The cryptographic operations of the vault, on the SDK's primitives.
//!
//! - **[`passphrase_kek`]** derives the key that a passphrase wraps the data key
//!   with: Argon2id over the normalized passphrase, at a cost from [`KdfCost`].
//! - **[`commitment`]** commits a wrapping key to what it wraps for. XChaCha20-
//!   Poly1305 does not, so this is what tells a wrong key, in constant time and
//!   before anything is unwrapped.
//! - **[`body_key`]** and **[`seal`]** are what the data key is used for: the key of
//!   the encrypted body, new with every salt, and the HMAC of the readable parts.

use std::sync::{Mutex, PoisonError};

use argon2::Block;
use hmac::{Hmac, KeyInit, Mac};
use rand::rngs::SysRng;
use rand::TryRng;
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use cardanowall::sealed_poe::normalize_passphrase;

use crate::secret::SecretInput;

use super::errors::VaultError;

// The MAC keys live on in the SHA-256 states HMAC is built from, and the passphrase
// in the first and last hash blocks Argon2 computes. Each crate wipes them only with
// its optional `zeroize` feature, so this stops the build if either feature is ever
// lost.
const _: () = {
    const fn wiped_on_drop<T: ZeroizeOnDrop>() {}
    const fn wipeable<T: Zeroize>() {}
    wiped_on_drop::<Sha256>();
    wipeable::<Block>();
};

/// A 32-byte key, wiped when it is dropped.
pub type Key = Zeroizing<[u8; 32]>;

/// The fewest characters of a new passphrase.
pub const MIN_PASSPHRASE_CHARS: usize = 8;
/// The length of the salt of a passphrase.
pub const SALT_LEN: usize = 16;

/// The HKDF labels that keep the keys derived from one key apart.
const COMMIT_INFO: &[u8] = b"cw-vault-commit-v1";
const BODY_INFO: &[u8] = b"cw-vault-body-v1";
const SEAL_INFO: &[u8] = b"cw-vault-seal-v1";

/// What deriving a key from a passphrase costs. A value of this type is within the
/// bounds: below them a passphrase would be cheap to guess, and above them a damaged
/// file could ask for more memory or time than the computer has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfCost {
    m_kib: u32,
    t_iter: u32,
    p: u32,
}

impl KdfCost {
    /// The cost of a new passphrase, which is also the least accepted. Security is
    /// dominated by the product of memory and iterations.
    pub const NEW: Self = Self {
        m_kib: 64 * 1024,
        t_iter: 3,
        p: 1,
    };
    const MOST: Self = Self {
        m_kib: 1024 * 1024,
        t_iter: 16,
        p: 8,
    };

    /// A cost read from a vault.
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultCorrupt`] for one out of bounds.
    pub fn new(m_kib: u32, t_iter: u32, p: u32) -> Result<Self, VaultError> {
        let within = |value, least, most| (least..=most).contains(&value);
        if within(m_kib, Self::NEW.m_kib, Self::MOST.m_kib)
            && within(t_iter, Self::NEW.t_iter, Self::MOST.t_iter)
            && within(p, Self::NEW.p, Self::MOST.p)
        {
            Ok(Self { m_kib, t_iter, p })
        } else {
            Err(VaultError::VaultCorrupt)
        }
    }

    /// Memory in KiB, iterations, parallelism.
    #[must_use]
    pub fn parts(self) -> (u32, u32, u32) {
        (self.m_kib, self.t_iter, self.p)
    }
}

/// Refuse a passphrase that a vault must not be protected with.
///
/// # Errors
///
/// [`VaultError::PassphraseUnusable`] if it is too short, or has characters that
/// cannot be normalized and so might not come out the same on another keyboard.
pub fn check_new_passphrase(passphrase: &SecretInput) -> Result<(), VaultError> {
    match normalized(passphrase) {
        Some(text) if text.chars().count() >= MIN_PASSPHRASE_CHARS => Ok(()),
        _ => Err(VaultError::PassphraseUnusable),
    }
}

/// The form in which a passphrase is the same however it was typed: composed or
/// decomposed letters, a full-width or an ordinary space.
fn normalized(passphrase: &SecretInput) -> Option<Zeroizing<String>> {
    normalize_passphrase(passphrase.expose())
        .ok()
        .map(Zeroizing::new)
}

/// The key that `passphrase` wraps the data key with. Takes a noticeable part of a
/// second and the memory of `cost`, on purpose. Of several at once each waits for its
/// turn, so that they never take the memory together.
///
/// # Errors
///
/// [`VaultError::WrongPassphrase`] for one that no vault can have, and
/// [`VaultError::Crypto`] if Argon2id fails.
pub fn passphrase_kek(
    passphrase: &SecretInput,
    salt: &[u8; SALT_LEN],
    cost: KdfCost,
) -> Result<Key, VaultError> {
    static DERIVING: Mutex<()> = Mutex::new(());
    let _turn = DERIVING.lock().unwrap_or_else(PoisonError::into_inner);
    let text = normalized(passphrase).ok_or(VaultError::WrongPassphrase)?;
    let mut kek = Key::default();
    cardanowall::kdf::argon2id_v13(
        text.as_bytes(),
        salt,
        cost.m_kib,
        cost.t_iter,
        cost.p,
        kek.as_mut_slice(),
    )
    .map_err(|_| VaultError::Crypto)?;
    Ok(kek)
}

/// The key of the encrypted body. `salt` must be new with every write: the body is
/// encrypted in chunks numbered from zero, so two bodies under one key would share
/// their nonces.
#[must_use]
pub fn body_key(key: &[u8; 32], salt: &[u8; 32]) -> Key {
    derive(key, salt, BODY_INFO)
}

/// The HMAC, by the data key, of the readable parts of a vault file.
#[must_use]
pub fn seal(key: &[u8; 32], readable: &[u8]) -> [u8; 32] {
    mac(key, SEAL_INFO, readable)
}

/// The commitment of a wrapping key to `binding`, everything that is in the file
/// about the wrapping.
#[must_use]
pub fn commitment(kek: &[u8; 32], binding: &[u8]) -> [u8; 32] {
    mac(kek, COMMIT_INFO, binding)
}

/// Whether two MACs or keys are the same, in constant time.
#[must_use]
pub fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.ct_eq(b).into()
}

/// Random bytes of the operating system.
///
/// # Errors
///
/// [`VaultError::Crypto`] if it has none to give.
pub fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, VaultError> {
    let mut bytes = Zeroizing::new([0u8; N]);
    SysRng
        .try_fill_bytes(bytes.as_mut_slice())
        .map_err(|_| VaultError::Crypto)?;
    Ok(bytes)
}

fn mac(key: &[u8; 32], info: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256>>::new_from_slice(&*derive(key, &[], info))
        .expect("HMAC takes a key of any length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

fn derive(key: &[u8; 32], salt: &[u8], info: &[u8]) -> Key {
    let bytes = Zeroizing::new(
        cardanowall::kdf::hkdf_sha256(key, salt, info, 32)
            .expect("32 bytes are within the maximum of HKDF"),
    );
    let mut derived = Key::default();
    derived.copy_from_slice(&bytes);
    derived
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pw(text: &str) -> SecretInput {
        SecretInput::new(text.to_string())
    }

    #[test]
    fn a_passphrase_is_the_same_however_it_was_typed() {
        let salt = [0x55; SALT_LEN];
        let kek = |text: &str| passphrase_kek(&pw(text), &salt, KdfCost::NEW).unwrap();
        let composed = kek("caf\u{e9} number five");
        assert_eq!(*composed, *kek("cafe\u{301} number\u{3000}five"));
        assert_ne!(*composed, *kek("cafe number five"));
    }

    #[test]
    fn a_new_passphrase_has_eight_characters_that_count() {
        assert_eq!(
            check_new_passphrase(&pw("\u{5bc6}\u{7801}\u{5bc6}\u{7801}1234")),
            Ok(())
        );
        for unusable in ["", "seven77", "   a      b   ", "not a \u{ffff} character"] {
            assert_eq!(
                check_new_passphrase(&pw(unusable)),
                Err(VaultError::PassphraseUnusable),
                "{unusable:?}"
            );
        }
    }

    #[test]
    fn a_cost_out_of_bounds_is_refused() {
        let (m, t, p) = KdfCost::NEW.parts();
        assert_eq!(KdfCost::new(m, t, p), Ok(KdfCost::NEW));
        assert!(KdfCost::new(1024 * 1024, 16, 8).is_ok());
        for (m, t, p) in [
            (m - 1, t, p),
            (m, t - 1, p),
            (m, t, 0),
            (1024 * 1024 + 1, t, p),
            (m, 17, p),
            (m, t, 9),
            (u32::MAX, u32::MAX, u32::MAX),
        ] {
            assert_eq!(KdfCost::new(m, t, p), Err(VaultError::VaultCorrupt));
        }
    }

    /// The derivation is the one of a record sealed with a passphrase: the first
    /// constant is also in the tests of the SDK.
    #[test]
    fn the_derived_keys_do_not_change() {
        let hex = |key: &[u8; 32]| cardanowall::hex::encode(key);
        let salt = std::array::from_fn(|i| i as u8);
        let kek = passphrase_kek(&pw("correct horse battery staple"), &salt, KdfCost::NEW).unwrap();
        assert_eq!(
            hex(&kek),
            "0d1a3c6523c8f06e4e0af9c515aa5b5448cfebd6838f2d52c3d8b6ef8ddc3c2e"
        );
        assert_eq!(
            hex(&commitment(&kek, &[0x77; 32])),
            "67d597461da9525371467446778a5a935a7cd9eca99a83fab33451731fca0059"
        );
    }

    #[test]
    fn keys_for_different_uses_differ() {
        let key = [3; 32];
        assert_ne!(*body_key(&key, &[1; 32]), *body_key(&key, &[2; 32]));
        assert_ne!(seal(&key, b"a"), commitment(&key, b"a"));
        assert_ne!(seal(&key, b"a"), seal(&key, b"b"));
        assert_ne!(seal(&key, b"a"), seal(&[4; 32], b"a"));
    }
}
