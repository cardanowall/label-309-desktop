//! The store of Windows and of Linux, where every secret has an item of its own.
//!
//! The Windows Credential Manager takes no more than 2.5 KB for an item, so there is no room
//! for everything in one. Nor is there a reason: neither system asks the user anew for an
//! app that was updated.

use std::sync::{Mutex, PoisonError};

use keyring_core::{Entry, Error as KeyringError};
use zeroize::Zeroizing;

use super::KeychainStore;
use crate::vault::errors::VaultError;

/// Install the OS-native credential store as the process-wide default, unless it is
/// there already.
///
/// One backend per platform, chosen here rather than by a facade crate: the Windows
/// Credential Manager, and on Linux and the other Secret Service platforms the Secret
/// Service itself, never the kernel keyutils store (which keeps secrets only for the login
/// session and would drop the vault KEK at logout).
///
/// An error means the platform has no reachable store now (typically no Secret
/// Service daemon). The next use tries again, so that a daemon which comes up later
/// is found without a restart of the app. On Linux this waits for the daemon, which is
/// why it belongs to the use and not to the start.
fn select_native_store() -> Result<(), KeyringError> {
    static SELECTING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SELECTING.lock().unwrap_or_else(PoisonError::into_inner);
    if keyring_core::get_default_store().is_some() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    let store = windows_native_keyring_store::Store::new()?;
    #[cfg(all(unix, not(any(target_os = "ios", target_os = "android"))))]
    let store = zbus_secret_service_keyring_store::Store::new()?;

    keyring_core::set_default_store(store);
    Ok(())
}

/// Release the process-wide credential store at shutdown.
///
/// The default store is a process-global static holding the backend handle
/// (a Secret Service connection on Linux); dropping it explicitly at exit
/// closes that handle rather than leaking it to process teardown.
pub(super) fn release_native_store() {
    keyring_core::unset_default_store();
}

/// Whatever goes wrong with the store, the key in it cannot be had now.
fn unavailable(err: KeyringError) -> VaultError {
    // Its text names the store and the item, never the secret.
    eprintln!("the system keychain: {err}");
    VaultError::KeychainUnavailable
}

/// The real OS keychain store. On a box with no reachable daemon every call is
/// [`VaultError::KeychainUnavailable`].
pub struct OsKeychain;

impl OsKeychain {
    /// Construct the OS keychain handle.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    fn entry(service: &str, user: &str) -> Result<Entry, VaultError> {
        select_native_store().map_err(unavailable)?;
        Entry::new(service, user).map_err(unavailable)
    }
}

impl Default for OsKeychain {
    fn default() -> Self {
        Self::new()
    }
}

impl KeychainStore for OsKeychain {
    fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
        let entry = Self::entry(service, user)?;
        entry.set_secret(secret).map_err(unavailable)
    }

    fn get_secret(
        &self,
        service: &str,
        user: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let entry = Self::entry(service, user)?;
        match entry.get_secret() {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(other) => Err(unavailable(other)),
        }
    }

    fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
        let entry = Self::entry(service, user)?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(other) => Err(unavailable(other)),
        }
    }
}
