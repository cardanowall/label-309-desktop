//! The key of this device: what opens the vault without a passphrase. It is in the
//! system's keychain, and nowhere else.
//!
//! Every key is kept under a random name of its own, which the vault file gives.
//! So a new key is never written over one that the file on the disk still needs: it
//! comes first, then the file that names it, and only then the old key goes.

use std::cell::Cell;

use super::crypto::{random, Key};
use super::errors::VaultError;
use super::keychain::KeychainStore;

/// The service the items are under.
pub const SERVICE: &str = "com.cardanowall.desktop.vault";
const ACCOUNT_PREFIX: &str = "vault-key-";

/// The key, and under which name it is in the keychain.
#[derive(Clone)]
pub struct DeviceKey {
    account: String,
    kek: Key,
}

impl DeviceKey {
    /// A new key, not in the keychain yet.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if the system gives no random bytes.
    pub fn new() -> Result<Self, VaultError> {
        let name = random::<16>()?;
        Ok(Self {
            account: format!("{ACCOUNT_PREFIX}{}", cardanowall::hex::encode(&*name)),
            kek: random()?,
        })
    }

    /// Under which name it is in the keychain.
    #[must_use]
    pub fn account(&self) -> &str {
        &self.account
    }

    /// The key itself.
    #[must_use]
    pub fn kek(&self) -> &[u8; 32] {
        &self.kek
    }

    /// Put it into the keychain.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if the keychain does not take it.
    pub fn store(&self, keychain: &dyn KeychainStore) -> Result<(), VaultError> {
        keychain.set_secret(SERVICE, &self.account, self.kek())
    }

    /// Read the key under the name `account`.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if the keychain cannot be read now, and
    /// [`VaultError::DeviceKeyMissing`] if this key is not in it.
    pub fn read(keychain: &dyn KeychainStore, account: &str) -> Result<Self, VaultError> {
        let item = keychain.get_secret(SERVICE, account)?;
        let kek = item
            .and_then(|item| Some(Key::new(item.as_slice().try_into().ok()?)))
            .ok_or(VaultError::DeviceKeyMissing)?;
        Ok(Self {
            account: account.to_string(),
            kek,
        })
    }

    /// Remove the key under the name `account` from the keychain. What it opened is not there
    /// any more. Returns whether the key is gone.
    pub fn forget(keychain: &dyn KeychainStore, account: &str) -> bool {
        let outcome = keychain.delete_credential(SERVICE, account);
        if let Err(err) = &outcome {
            eprintln!("a key of the vault that is not needed stays in the keychain: {err}");
        }
        outcome.is_ok()
    }
}

/// A new key that is in the keychain, for a vault that is still to be written with it. It is
/// taken out again if that does not come about.
pub struct NewDeviceKey<'a> {
    keychain: &'a dyn KeychainStore,
    key: DeviceKey,
    /// Whether the vault needs it by now.
    is_needed: Cell<bool>,
}

impl<'a> NewDeviceKey<'a> {
    /// Put a new key into the keychain.
    ///
    /// # Errors
    ///
    /// Those of [`DeviceKey::new`] and [`DeviceKey::store`].
    pub fn store(keychain: &'a dyn KeychainStore) -> Result<Self, VaultError> {
        let key = DeviceKey::new()?;
        key.store(keychain)?;
        Ok(Self {
            keychain,
            key,
            is_needed: Cell::new(false),
        })
    }

    /// The key.
    pub fn key(&self) -> &DeviceKey {
        &self.key
    }

    /// The vault is written and needs the key from now on.
    pub fn keep(&self) {
        self.is_needed.set(true);
    }
}

impl Drop for NewDeviceKey<'_> {
    fn drop(&mut self) {
        if !self.is_needed.get() {
            DeviceKey::forget(self.keychain, self.key.account());
        }
    }
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceKey")
            .field("account", &self.account)
            .field("kek", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::super::keychain::MockKeychain;
    use super::*;

    #[test]
    fn a_key_is_read_back_until_it_is_forgotten() {
        let keychain = MockKeychain::new();
        let key = DeviceKey::new().unwrap();
        let read = || DeviceKey::read(&keychain, key.account());
        assert_eq!(read().unwrap_err(), VaultError::DeviceKeyMissing);
        key.store(&keychain).unwrap();
        assert_eq!(read().unwrap().kek(), key.kek());
        DeviceKey::forget(&keychain, key.account());
        assert_eq!(read().unwrap_err(), VaultError::DeviceKeyMissing);
    }

    #[test]
    fn an_item_of_another_shape_is_no_key() {
        let keychain = MockKeychain::new();
        for len in [0, 31, 33] {
            keychain.set_secret(SERVICE, "x", &vec![1; len]).unwrap();
            let read = DeviceKey::read(&keychain, "x");
            assert_eq!(read.unwrap_err(), VaultError::DeviceKeyMissing);
        }
    }
}
