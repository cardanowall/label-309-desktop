//! The latest revision of a vault that this device has seen, kept in the system's
//! keychain.
//!
//! The file alone cannot tell that an older copy of it was put in its place, and the
//! mark can. It goes by the id of the vault, which is the same whatever protects it, so
//! an older copy is told also by one of the locks the vault had then. It is a guard for
//! this device only, and only as good as the system's keychain.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use uuid::Uuid;

use super::device_key::SERVICE;
use super::errors::VaultError;
use super::keychain::KeychainStore;

/// The revision since which a vault was changed, or only opened, while the keychain did not say
/// whether that was the latest one. Clones are one and the same: a session and those that follow
/// from it.
#[derive(Debug, Clone, Default)]
pub struct Unasked(Arc<Mutex<Option<u64>>>);

impl Unasked {
    pub fn since(revision: Option<u64>) -> Self {
        Self(Arc::new(Mutex::new(revision)))
    }

    /// The revision, as long as there is no answer.
    pub fn revision(&self) -> Option<u64> {
        *self.lock()
    }

    /// The keychain has answered with this mark. Whether the vault was an older one at that
    /// revision. If it was not, that is settled.
    pub fn was_before(&self, mark: Option<u64>) -> bool {
        let mut revision = self.lock();
        let was_before = revision.is_some_and(|revision| Some(revision) < mark);
        if !was_before {
            *revision = None;
        }
        was_before
    }

    fn lock(&self) -> MutexGuard<'_, Option<u64>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Note that this device has seen `revision` of `vault`.
///
/// # Errors
///
/// [`VaultError::KeychainUnavailable`] if the keychain does not take it.
pub fn store(keychain: &dyn KeychainStore, vault: Uuid, revision: u64) -> Result<(), VaultError> {
    keychain.set_secret(SERVICE, &account(vault), &revision.to_be_bytes())
}

/// The latest revision of `vault` that this device has seen, or none if it has not seen
/// the vault.
///
/// # Errors
///
/// [`VaultError::KeychainUnavailable`] if the keychain cannot be read now.
pub fn read(keychain: &dyn KeychainStore, vault: Uuid) -> Result<Option<u64>, VaultError> {
    let item = keychain.get_secret(SERVICE, &account(vault))?;
    Ok(item
        .and_then(|item| <[u8; 8]>::try_from(item.as_slice()).ok())
        .map(u64::from_be_bytes))
}

fn account(vault: Uuid) -> String {
    format!("vault-revision-{}", vault.simple())
}
