//! Who can open the vault: the data key, wrapped by a passphrase, by a key in the
//! system's keychain, or by each of the two.
//!
//! The data key is random and encrypts everything else. A lock wraps it with a key
//! of its own, under a commitment that tells a wrong key before anything is
//! unwrapped. Both are bound to the whole of the protection, so that no part of it
//! can be changed or moved into another vault: the binding is its encoding with the
//! wraps left blank, since they cannot be a part of what they are made from.
//!
//! What the readable parts say is believed only after the data key has vouched for
//! them (see [`super::format`]); before that, a changed protection only fails to open.

use cardanowall::cbor::{decode_canonical_cbor, CborValue};
use cardanowall::sealed_poe::{xchacha20_poly1305_decrypt, xchacha20_poly1305_encrypt};
use serde::{Deserialize, Serialize};
use specta::Type;
use zeroize::Zeroizing;

use super::cbor::{encode, map, Fields};
use super::crypto::{commitment, passphrase_kek, random, same, KdfCost, Key, SALT_LEN};
use super::device_key::DeviceKey;
use super::errors::VaultError;
use super::format::{FORMAT_VERSION, MAGIC};
use crate::secret::SecretInput;

const NONCE_LEN: usize = 24;
const WRAPPED_LEN: usize = 48;

/// What a vault can be opened with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum UnlockMode {
    /// A passphrase.
    Passphrase,
    /// The system's keychain, without the user having to do anything.
    Keychain,
    /// Either of the two.
    Both,
}

impl UnlockMode {
    /// Whether a passphrase opens the vault.
    #[must_use]
    pub fn has_passphrase(self) -> bool {
        self != Self::Keychain
    }

    /// Whether the system's keychain opens the vault.
    #[must_use]
    pub fn has_keychain(self) -> bool {
        self != Self::Passphrase
    }
}

/// The locks of a vault, at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    passphrase: Option<PassphraseLock>,
    keychain: Option<KeychainLock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PassphraseLock {
    cost: KdfCost,
    salt: [u8; SALT_LEN],
    wrap: Wrap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KeychainLock {
    /// Under which name the key is in the keychain.
    account: String,
    wrap: Wrap,
}

/// The data key, wrapped by another key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wrap {
    nonce: [u8; NONCE_LEN],
    wrapped: [u8; WRAPPED_LEN],
    commitment: [u8; 32],
}

impl Wrap {
    /// A place for the wrapped key, with the nonce it will be wrapped with: the nonce
    /// is a part of the binding.
    fn blank() -> Result<Self, VaultError> {
        Ok(Self {
            nonce: *random()?,
            wrapped: [0; WRAPPED_LEN],
            commitment: [0; 32],
        })
    }

    fn fill(&mut self, kek: &[u8; 32], binding: &[u8], key: &[u8; 32]) {
        self.wrapped = xchacha20_poly1305_encrypt(kek, &self.nonce, binding, key)
            .try_into()
            .expect("a key and a tag");
        self.commitment = commitment(kek, binding);
    }

    /// The data key, if `kek` is the key that wrapped it.
    fn open(&self, kek: &[u8; 32], binding: &[u8]) -> Option<Key> {
        if !same(&commitment(kek, binding), &self.commitment) {
            return None;
        }
        let key = xchacha20_poly1305_decrypt(kek, &self.nonce, binding, &self.wrapped).ok()?;
        let key = Zeroizing::new(key);
        let mut whole = Key::default();
        whole.copy_from_slice(&key);
        Some(whole)
    }

    fn to_cbor(&self) -> Vec<(&'static str, CborValue)> {
        vec![
            ("nonce", CborValue::bytes(self.nonce.to_vec())),
            ("wrapped", CborValue::bytes(self.wrapped.to_vec())),
            ("commitment", CborValue::bytes(self.commitment.to_vec())),
        ]
    }

    fn from_cbor(fields: Fields<'_>) -> Result<Self, VaultError> {
        Ok(Self {
            nonce: *fields.array("nonce")?,
            wrapped: *fields.array("wrapped")?,
            commitment: *fields.array("commitment")?,
        })
    }
}

impl Protection {
    /// Wrap `key` by each of the two that is given.
    ///
    /// # Errors
    ///
    /// The errors of [`passphrase_kek`] and [`random`].
    ///
    /// # Panics
    ///
    /// If neither is given.
    pub fn wrap(
        key: &[u8; 32],
        passphrase: Option<&SecretInput>,
        keychain: Option<&DeviceKey>,
    ) -> Result<Self, VaultError> {
        assert!(passphrase.is_some() || keychain.is_some());
        let passphrase = passphrase
            .map(|passphrase| {
                let lock = PassphraseLock {
                    cost: KdfCost::NEW,
                    salt: *random()?,
                    wrap: Wrap::blank()?,
                };
                let kek = passphrase_kek(passphrase, &lock.salt, lock.cost)?;
                Ok::<_, VaultError>((lock, kek))
            })
            .transpose()?;
        let (passphrase, kek) = passphrase.unzip();
        let mut protection = Self {
            passphrase,
            keychain: keychain
                .map(|key| {
                    Ok::<_, VaultError>(KeychainLock {
                        account: key.account().to_string(),
                        wrap: Wrap::blank()?,
                    })
                })
                .transpose()?,
        };
        let binding = protection.binding()?;
        if let (Some(lock), Some(kek)) = (&mut protection.passphrase, &kek) {
            lock.wrap.fill(kek, &binding, key);
        }
        if let (Some(lock), Some(with)) = (&mut protection.keychain, keychain) {
            lock.wrap.fill(with.kek(), &binding, key);
        }
        Ok(protection)
    }

    /// The data key, by the passphrase.
    ///
    /// # Errors
    ///
    /// [`VaultError::WrongPassphrase`] if this is not the passphrase, also when no
    /// passphrase opens this vault.
    pub fn open_with_passphrase(&self, passphrase: &SecretInput) -> Result<Key, VaultError> {
        let lock = self
            .passphrase
            .as_ref()
            .ok_or(VaultError::WrongPassphrase)?;
        let kek = passphrase_kek(passphrase, &lock.salt, lock.cost)?;
        lock.wrap
            .open(&kek, &self.binding()?)
            .ok_or(VaultError::WrongPassphrase)
    }

    /// The data key, by the key from the keychain, or `None` if that is not the key
    /// of this vault.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if the binding cannot be encoded.
    pub fn open_with_keychain(&self, with: &DeviceKey) -> Result<Option<Key>, VaultError> {
        let binding = self.binding()?;
        Ok(self
            .keychain
            .as_ref()
            .and_then(|lock| lock.wrap.open(with.kek(), &binding)))
    }

    /// Under which name the key of this vault is in the keychain, if it has one there.
    #[must_use]
    pub fn keychain_account(&self) -> Option<&str> {
        self.keychain.as_ref().map(|lock| lock.account.as_str())
    }

    /// What the vault can be opened with.
    #[must_use]
    pub fn mode(&self) -> UnlockMode {
        match (&self.passphrase, &self.keychain) {
            (Some(_), Some(_)) => UnlockMode::Both,
            (None, Some(_)) => UnlockMode::Keychain,
            (_, None) => UnlockMode::Passphrase,
        }
    }

    /// What every wrap is bound to: the format and this protection, the wraps blank.
    fn binding(&self) -> Result<Vec<u8>, VaultError> {
        let mut blank = self.clone();
        let locks = [
            blank.passphrase.as_mut().map(|lock| &mut lock.wrap),
            blank.keychain.as_mut().map(|lock| &mut lock.wrap),
        ];
        for wrap in locks.into_iter().flatten() {
            wrap.wrapped = [0; WRAPPED_LEN];
            wrap.commitment = [0; 32];
        }
        let mut binding = [MAGIC.as_slice(), &FORMAT_VERSION.to_be_bytes()].concat();
        binding.extend(blank.encode()?);
        Ok(binding)
    }

    /// The bytes of the readable part.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if encoding fails, which it does not for this shape.
    pub fn encode(&self) -> Result<Vec<u8>, VaultError> {
        let mut entries = Vec::new();
        if let Some(lock) = &self.passphrase {
            let (m_kib, t_iter, p) = lock.cost.parts();
            let mut fields = vec![
                ("m_kib", CborValue::Unsigned(m_kib.into())),
                ("t_iter", CborValue::Unsigned(t_iter.into())),
                ("p", CborValue::Unsigned(p.into())),
                ("salt", CborValue::bytes(lock.salt.to_vec())),
            ];
            fields.extend(lock.wrap.to_cbor());
            entries.push(("passphrase", map(fields)));
        }
        if let Some(lock) = &self.keychain {
            let mut fields = vec![("account", CborValue::text(lock.account.clone()))];
            fields.extend(lock.wrap.to_cbor());
            entries.push(("keychain", map(fields)));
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
        let fields = Fields::of(&value, &["passphrase", "keychain"])?;
        let passphrase = fields.optional("passphrase").map(|lock| {
            let keys = &[
                "m_kib",
                "t_iter",
                "p",
                "salt",
                "nonce",
                "wrapped",
                "commitment",
            ];
            let lock = Fields::of(lock, keys)?;
            Ok::<_, VaultError>(PassphraseLock {
                cost: KdfCost::new(
                    lock.unsigned("m_kib")?,
                    lock.unsigned("t_iter")?,
                    lock.unsigned("p")?,
                )?,
                salt: *lock.array("salt")?,
                wrap: Wrap::from_cbor(lock)?,
            })
        });
        let keychain = fields.optional("keychain").map(|lock| {
            let lock = Fields::of(lock, &["account", "nonce", "wrapped", "commitment"])?;
            Ok::<_, VaultError>(KeychainLock {
                account: lock.text("account")?.to_string(),
                wrap: Wrap::from_cbor(lock)?,
            })
        });
        if passphrase.is_none() && keychain.is_none() {
            return Err(VaultError::VaultCorrupt);
        }
        Ok(Self {
            passphrase: passphrase.transpose()?,
            keychain: keychain.transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    fn pw(text: &str) -> SecretInput {
        SecretInput::new(text.to_string())
    }

    fn of_both(keychain: &DeviceKey) -> Protection {
        Protection::wrap(&KEY, Some(&pw("correct horse")), Some(keychain)).unwrap()
    }

    #[test]
    fn each_lock_opens_by_its_own_key_only() {
        let keychain = DeviceKey::new().unwrap();
        let both = Protection::decode(&of_both(&keychain).encode().unwrap()).unwrap();
        assert_eq!(both.mode(), UnlockMode::Both);
        assert_eq!(
            *both.open_with_passphrase(&pw("correct horse")).unwrap(),
            KEY
        );
        assert_eq!(
            both.open_with_passphrase(&pw("wrong horse")).unwrap_err(),
            VaultError::WrongPassphrase
        );
        assert_eq!(*both.open_with_keychain(&keychain).unwrap().unwrap(), KEY);
        let another = DeviceKey::new().unwrap();
        assert!(both.open_with_keychain(&another).unwrap().is_none());

        let one = Protection::wrap(&KEY, None, Some(&keychain)).unwrap();
        assert_eq!(one.mode(), UnlockMode::Keychain);
        assert_eq!(
            one.open_with_passphrase(&pw("correct horse")).unwrap_err(),
            VaultError::WrongPassphrase
        );
    }

    #[test]
    fn a_lock_does_not_open_once_anything_about_the_protection_changed() {
        let keychain = DeviceKey::new().unwrap();
        let both = of_both(&keychain);
        let mut without_passphrase = both.clone();
        without_passphrase.passphrase = None;
        let mut other_salt = both.clone();
        other_salt.passphrase.as_mut().unwrap().salt[0] ^= 1;
        let mut other_account = both.clone();
        other_account.keychain.as_mut().unwrap().account.push('x');
        for changed in [without_passphrase, other_salt, other_account] {
            assert!(changed.open_with_keychain(&keychain).unwrap().is_none());
        }
        let mut other_wrap = both;
        other_wrap.keychain.as_mut().unwrap().wrap.wrapped[0] ^= 1;
        assert!(other_wrap.open_with_keychain(&keychain).unwrap().is_none());
    }

    #[test]
    fn a_protection_that_nothing_can_open_is_refused() {
        let decoded = Protection::decode(&encode(Vec::new()).unwrap());
        assert_eq!(decoded, Err(VaultError::VaultCorrupt));
        let unknown = encode(vec![("fingerprint", CborValue::Bool(true))]).unwrap();
        assert_eq!(Protection::decode(&unknown), Err(VaultError::VaultCorrupt));
    }
}
