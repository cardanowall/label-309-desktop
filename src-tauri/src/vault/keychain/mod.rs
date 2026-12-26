//! The keychain of the system, which has the keys the app is not to keep in its own files:
//! what opens the vault without a passphrase, the latest revision of the vault that this
//! device has seen, and the API keys of the gateways.
//!
//! Everybody in the app has it as a [`KeychainStore`], in which every secret goes by a
//! service and a user. How it is kept depends on the system ([`select`]):
//!
//! - on macOS all the secrets are in one item ([`one_item`]), for the system asks the user
//!   for every item after an update;
//! - on Windows and Linux every secret has an item of its own (`separate_items`);
//! - a debug build has a file ([`dev_file`]), which no release does.
//!
//! The store is handed to whoever needs it and not found in a global, so that no test
//! touches the keychain of the computer it runs on, or that of another test.
//!
//! A store that cannot be used, or that the user does not let the app into, is
//! [`VaultError::KeychainUnavailable`]. That nothing is stored under a name is no failure,
//! and the one is never taken for the other.

use std::path::Path;
use std::sync::Arc;

use zeroize::Zeroizing;

use super::errors::VaultError;

#[cfg(debug_assertions)]
pub mod dev_file;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(test, debug_assertions, target_os = "macos"))]
pub mod one_item;
#[cfg(not(target_os = "macos"))]
pub mod separate_items;

/// The store of this app over the data folder `data`. There is one for the whole process:
/// it is what lets one answer of the user be good for everybody who needs a secret.
#[must_use]
pub fn select(data: &Path) -> Arc<dyn KeychainStore> {
    #[cfg(debug_assertions)]
    let store = one_item::OneItem::new(dev_file::DevFile::new(data));
    #[cfg(all(not(debug_assertions), target_os = "macos"))]
    let store = one_item::OneItem::new(macos::SystemItem::default());
    #[cfg(all(not(debug_assertions), not(target_os = "macos")))]
    let store = separate_items::OsKeychain::new();
    #[cfg(not(debug_assertions))]
    let _ = data;
    Arc::new(store)
}

/// Let go of the store of the system before the process ends.
pub fn release_native_store() {
    #[cfg(not(target_os = "macos"))]
    separate_items::release_native_store();
}

/// Where the secrets are. All values are opaque bytes to it.
///
/// Every use may wait for the user, whom the system can ask whether the app may.
pub trait KeychainStore: Send + Sync {
    /// Store `secret` under `(service, user)`, in the place of what was there.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if that is not possible now. What was there still
    /// is.
    fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError>;

    /// Read the secret under `(service, user)`, or `None` if there is none.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if it cannot be told now.
    fn get_secret(
        &self,
        service: &str,
        user: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError>;

    /// Delete the secret under `(service, user)`, if there is one.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if that is not possible now.
    fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError>;

    /// The user wants something that needs the keychain, or to be asked for it again: a store
    /// that they did not let the app into before asks them once more, with the next use of
    /// it. The others ask with every use anyway.
    fn ask_again(&self) {}
}

/// Secrets by service and account.
#[cfg(test)]
type Items = std::collections::HashMap<(String, String), Vec<u8>>;

/// An in-memory keychain for tests, which never touches the system's. Clones are the
/// same keychain, so a test can look into the one it gave away and make it fail.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct MockKeychain {
    items: Arc<std::sync::Mutex<Items>>,
    unavailable: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
impl MockKeychain {
    /// An available, empty keychain.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One that does nothing, as on a system that has none.
    #[must_use]
    pub fn unavailable() -> Self {
        let keychain = Self::new();
        keychain.set_available(false);
        keychain
    }

    /// Make it work or not from now on.
    pub fn set_available(&self, available: bool) {
        use std::sync::atomic::Ordering::SeqCst;
        self.unavailable.store(!available, SeqCst);
    }

    /// Forget everything, as if this were another computer.
    pub fn clear(&self) {
        self.items.lock().unwrap().clear();
    }

    /// How many items it has.
    #[must_use]
    pub fn count(&self) -> usize {
        self.items.lock().unwrap().len()
    }

    fn items(&self) -> Result<std::sync::MutexGuard<'_, Items>, VaultError> {
        if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(VaultError::KeychainUnavailable);
        }
        Ok(self.items.lock().unwrap())
    }
}

#[cfg(test)]
impl KeychainStore for MockKeychain {
    fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
        let name = (service.to_string(), user.to_string());
        self.items()?.insert(name, secret.to_vec());
        Ok(())
    }

    fn get_secret(
        &self,
        service: &str,
        user: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let name = (service.to_string(), user.to_string());
        Ok(self.items()?.get(&name).cloned().map(Zeroizing::new))
    }

    fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
        let name = (service.to_string(), user.to_string());
        self.items()?.remove(&name);
        Ok(())
    }
}
