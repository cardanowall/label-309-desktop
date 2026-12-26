//! The unlocked session: the decrypted identity material held in zeroizing
//! memory while the vault is open.
//!
//! `lock = drop`: every field that holds a seed or a key wipes itself when it is
//! dropped, so nothing of them is left the instant the session leaves memory (an
//! explicit lock or the process tearing down). The session exposes **only the
//! non-secret projection** to callers; a seed is reachable only through
//! [`UnlockedSession::with_seed`], a scoped local borrow used for an in-process
//! sign/decrypt/export — never marshaled.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use cardanowall::sealed_poe::{
    ecies_sealed_poe_trial_decrypt, unwrap_stream, EciesSealedPoeError, RecipientKeyBundle,
    RecipientSecretKeys, SealedEnvelope, SealedStreamError, TrialDecryptResult, UnwrapStreamArgs,
};
use cardanowall::seed_derive::{
    derive_ed25519_keypair, derive_mlkem768x25519_keypair, derive_x25519_keypair,
    DerivedEd25519KeyPair, DerivedMlKem768X25519KeyPair, DerivedX25519KeyPair,
};

use super::bundle::IdentityEntry;
use super::contents::PublicIdentity;
use super::crypto::Key;
use super::device_key::DeviceKey;
use super::errors::VaultError;
use super::keychain::KeychainStore;
use super::mark::Unasked;
use super::projection::{IdentityProjection, PublicKeys};
use super::protection::{Protection, UnlockMode};
use crate::secret::{SecretInput, SecretSeed};

/// One loaded identity: the secret seed, its label, the derived keypairs (all
/// zeroizing), plus non-secret metadata.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct LoadedIdentity {
    #[zeroize(skip)]
    id: Uuid,
    seed: SecretSeed,
    label: Zeroizing<String>,
    ed25519: DerivedEd25519KeyPair,
    x25519: DerivedX25519KeyPair,
    xwing: DerivedMlKem768X25519KeyPair,
    #[zeroize(skip)]
    created_at: String,
    #[zeroize(skip)]
    archived: bool,
}

impl LoadedIdentity {
    /// The identities of a bundle, in the order of their ids, with their keys derived.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Crypto`] if key derivation fails (impossible for a
    /// valid 32-byte seed).
    pub(super) fn load(entries: &[IdentityEntry]) -> Result<Vec<Self>, VaultError> {
        let mut identities = entries
            .iter()
            .map(Self::from_entry)
            .collect::<Result<Vec<_>, _>>()?;
        identities.sort_by_key(|identity| identity.id);
        Ok(identities)
    }

    fn from_entry(entry: &IdentityEntry) -> Result<Self, VaultError> {
        let seed = entry.seed.expose();
        let failed = |_| VaultError::Crypto;
        Ok(Self {
            id: entry.id,
            seed: SecretSeed::new(*seed),
            label: entry.label.clone(),
            ed25519: derive_ed25519_keypair(seed).map_err(failed)?,
            x25519: derive_x25519_keypair(seed).map_err(failed)?,
            xwing: derive_mlkem768x25519_keypair(seed).map_err(failed)?,
            created_at: entry.created_at.clone(),
            archived: entry.archived,
        })
    }

    /// What is public of it.
    #[must_use]
    pub fn public(&self) -> PublicIdentity {
        PublicIdentity {
            id: self.id,
            keys: PublicKeys {
                ed25519: self.ed25519.public_key,
                x25519: self.x25519.public_key,
                xwing: Box::new(self.xwing.public_key),
            },
            archived: self.archived,
            created_at: self.created_at.clone(),
        }
    }

    /// A copy of it for the next bundle.
    pub(super) fn as_entry(&self) -> IdentityEntry {
        IdentityEntry {
            id: self.id,
            seed: self.seed.clone(),
            label: self.label.clone(),
            created_at: self.created_at.clone(),
            archived: self.archived,
        }
    }
}

impl std::fmt::Debug for LoadedIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedIdentity")
            .field("id", &self.id)
            .field("seed", &"<redacted>")
            .field("label", &"<redacted>")
            .field("archived", &self.archived)
            .finish()
    }
}

/// What it takes to write the vault again, and to know that the file is still the one
/// this session is about.
///
/// It all comes from the file that was opened or written, after the data key vouched
/// for it. A change is built on this and never on what the disk says meanwhile. The
/// passphrase is not here: a change of an identity leaves the protection as it is, and
/// a change of the protection asks for the passphrase.
#[derive(Clone)]
pub(super) struct OpenVault {
    /// The data key.
    pub key: Key,
    pub protection: Protection,
    pub id: Uuid,
    pub revision: u64,
    /// The seal of the file, which no other file has.
    pub seal: [u8; 32],
    /// Whether it may turn out to be an older one.
    pub unasked: Unasked,
    /// Whether the file says so of itself.
    pub says_unasked: bool,
    /// The names of the keys of this device that this vault had before, and that the keychain
    /// still has.
    pub retired: Retired,
    /// Whether the file is sure to be there after a power cut.
    pub is_lasting: bool,
}

/// Which vault is opened or written, and as of when: what the keychain is to know of it.
/// Nothing in it is secret.
#[derive(Debug)]
pub struct Seen {
    pub(super) id: Uuid,
    pub(super) revision: u64,
    /// Whether it may turn out to be an older one.
    pub(super) unasked: Unasked,
    /// Whether the file says so of itself.
    pub(super) says_unasked: bool,
    /// Whether the file is sure to be there after a power cut.
    pub(super) is_lasting: bool,
    /// The names of the keys of this device that it needs no more.
    pub(super) retired: Retired,
}

/// Names of keys of this device that no vault needs any more, until they are out of the
/// keychain. Clones are one and the same.
#[derive(Debug, Clone, Default)]
pub struct Retired(Arc<Mutex<Vec<String>>>);

impl Retired {
    /// These, and `account` if there is one.
    pub(super) fn and(&self, account: Option<&str>) -> Self {
        let mut accounts = self.lock().clone();
        accounts.extend(account.map(str::to_string));
        Self(Arc::new(Mutex::new(accounts)))
    }

    /// Take them out of the keychain. Those that it does not let go of are tried again.
    pub(super) fn forget(&self, keychain: &dyn KeychainStore) {
        self.lock()
            .retain(|account| !DeviceKey::forget(keychain, account));
    }

    fn lock(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the keychain has to say of the vault that is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// This is the latest one.
    Latest,
    /// It is, but the file says of itself that nobody knows. It has to be written once more
    /// ([`VaultManager::keep`](super::VaultManager::keep)), and only then does the keychain
    /// learn of it.
    LatestUnwritten,
    /// Nobody knows: the keychain does not answer.
    Unknown,
    /// It is an older one, and was opened while the keychain did not answer. The session has to
    /// end, and the next unlock asks the user.
    Older,
}

/// A single identity's recipient secret keys, zeroized on drop.
///
/// Core-only by construction: it is never `Serialize`/`specta::Type` and never
/// `Clone`, so it cannot cross the IPC boundary or be duplicated by accident, and
/// its fields are private. The trial-decrypt scan derives one of these per
/// unlocked identity at the start of a batch (cloning the already-derived private
/// keys — no KDF) and drops the whole set at batch end, so a held copy of a
/// recipient key never outlives the scan batch. The SDK's [`RecipientKeyBundle`]
/// does not zeroize itself, so this wrapper's [`Drop`] wipes both key vectors.
pub struct IdentityRecipientKeys {
    /// The owning identity's id (`identity_meta.id`, a UUID string). Non-secret;
    /// used to attribute a match to the identity that decrypted it.
    identity_id: String,
    /// The single-identity recipient key bundle (one X25519 private key + one
    /// X-Wing secret seed). The KEM branch the scan dispatches comes from the
    /// envelope, not from here.
    bundle: RecipientKeyBundle,
}

impl IdentityRecipientKeys {
    /// The owning identity's id (non-secret).
    #[must_use]
    pub fn identity_id(&self) -> &str {
        &self.identity_id
    }

    /// Trial-decrypt a sealed envelope against this identity's recipient keys,
    /// returning only the **non-secret** match metadata.
    ///
    /// Both the key bundle and the recovered CEK stay inside the wrapper: the
    /// trial-decrypt call is made here, internally, so the raw `&RecipientKeyBundle`
    /// is unreachable to callers; and the [`TrialDecryptResult::Match`]'s CEK is
    /// zeroized here rather than handed back, because the scan does not fetch or
    /// unwrap ciphertext (it needs only the matched slot index). The returned
    /// `Some(slot_idx)` is the index of the accepted recipient slot; `None` means
    /// the record is not addressed to this identity. No CEK can escape this method.
    ///
    /// # Errors
    ///
    /// Returns the SDK [`EciesSealedPoeError`] for a malformed or oversize
    /// envelope (rejected by the structural asserts before any decapsulation).
    pub fn trial_decrypt(
        &self,
        envelope: &SealedEnvelope,
        hashes: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<usize>, EciesSealedPoeError> {
        match ecies_sealed_poe_trial_decrypt(
            envelope,
            hashes,
            RecipientSecretKeys::Bundle(&self.bundle),
            None,
        )? {
            TrialDecryptResult::Match { slot_idx, cek } => {
                // The CEK is not needed here (this path does not unwrap ciphertext): wipe
                // it the instant it lands so no content-encryption key escapes the
                // wrapper.
                let _ = zeroize::Zeroizing::new(cek);
                Ok(Some(slot_idx))
            }
            TrialDecryptResult::NoMatch => Ok(None),
        }
    }

    /// Stream-unwrap a sealed envelope's ciphertext against this identity's
    /// recipient keys, writing the recovered plaintext to `plaintext_out`
    /// chunk-by-chunk — never buffering the whole plaintext.
    ///
    /// The key bundle stays inside the wrapper: the unwrap is made here, so the raw
    /// `&RecipientKeyBundle` is unreachable to callers. The recovered plaintext goes
    /// only to the caller's sink. `Ok(())` is the whole verdict: every chunk
    /// authenticated and the plaintext written has every digest in `hashes`. The
    /// bytes written before any error are tentative and must be discarded.
    ///
    /// `cancel` is polled by the SDK once per chunk before it is opened, so a lock
    /// mid-stream aborts promptly with [`SealedStreamError::Cancelled`] rather
    /// than decrypting gigabytes the generation-checked mint would then refuse.
    ///
    /// # Errors
    ///
    /// Returns the SDK [`SealedStreamError`]: `Refused` for malformed input,
    /// `NotOpened` with the non-secret reason the item did not open, `Source` /
    /// `Target` for an I/O failure on the ciphertext reader or the plaintext
    /// sink, and `Cancelled`.
    pub fn unwrap_stream<R: Read, W: Write>(
        &self,
        envelope: &SealedEnvelope,
        ciphertext: R,
        plaintext_out: W,
        hashes: &BTreeMap<String, Vec<u8>>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), SealedStreamError> {
        unwrap_stream(UnwrapStreamArgs {
            envelope,
            ciphertext,
            plaintext_out,
            hashes,
            keys: RecipientSecretKeys::Bundle(&self.bundle),
            cancel: Some(cancel),
        })
    }
}

impl IdentityRecipientKeys {
    /// Build a recipient-key wrapper directly from a raw 32-byte seed, for tests
    /// that exercise the open path without standing up a full unlocked vault. The
    /// derivation matches [`UnlockedSession::recipient_keys_of`] exactly (the same
    /// X25519 private key + X-Wing secret seed), so a fixture sealed to the seed's
    /// derived public keys opens under the wrapper this returns.
    #[cfg(test)]
    pub(crate) fn from_seed_for_test(identity_id: &str, seed: &[u8; 32]) -> Self {
        let x25519 = cardanowall::seed_derive::derive_x25519_keypair(seed).unwrap();
        let xwing = cardanowall::seed_derive::derive_mlkem768x25519_keypair(seed).unwrap();
        Self {
            identity_id: identity_id.to_string(),
            bundle: RecipientKeyBundle {
                x25519_private_keys: vec![x25519.secret_key.to_vec()],
                mlkem768x25519_secret_seeds: vec![xwing.secret_seed.to_vec()],
            },
        }
    }
}

impl Drop for IdentityRecipientKeys {
    fn drop(&mut self) {
        // The SDK bundle holds the raw private keys in plain `Vec<Vec<u8>>`s with
        // no zeroize of its own; wipe both before the memory is freed.
        for k in &mut self.bundle.x25519_private_keys {
            k.zeroize();
        }
        for k in &mut self.bundle.mlkem768x25519_secret_seeds {
            k.zeroize();
        }
    }
}

impl std::fmt::Debug for IdentityRecipientKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityRecipientKeys")
            .field("identity_id", &self.identity_id)
            .field("bundle", &"<redacted>")
            .finish()
    }
}

/// The live material of an unlocked session.
pub struct UnlockedSession {
    /// In the order of their ids.
    identities: Vec<LoadedIdentity>,
    vault: OpenVault,
}

impl UnlockedSession {
    /// The session of an open vault with these identities.
    pub(super) fn new(identities: Vec<LoadedIdentity>, vault: OpenVault) -> Self {
        Self { identities, vault }
    }

    /// What it takes to write the vault again.
    pub(super) fn vault(&self) -> &OpenVault {
        &self.vault
    }

    /// Which vault this is, and as of when, for
    /// [`VaultManager::note_in_use`](super::VaultManager::note_in_use).
    pub(crate) fn seen(&self) -> Seen {
        // Until the file is sure to be there after a power cut, the one before may come back,
        // and with it the need for its key.
        let retired = match self.vault.is_lasting {
            true => self.vault.retired.clone(),
            false => Retired::default(),
        };
        Seen {
            id: self.vault.id,
            revision: self.vault.revision,
            unasked: self.vault.unasked.clone(),
            says_unasked: self.vault.says_unasked,
            is_lasting: self.vault.is_lasting,
            retired,
        }
    }

    /// The identities as entries of the next bundle.
    pub(crate) fn entries(&self) -> Vec<IdentityEntry> {
        self.identities
            .iter()
            .map(LoadedIdentity::as_entry)
            .collect()
    }

    /// What this vault can be opened with.
    #[must_use]
    pub fn mode(&self) -> UnlockMode {
        self.vault.protection.mode()
    }

    /// Whether the vault of this session is sure to be on the disk after a power cut.
    #[must_use]
    pub fn is_lasting(&self) -> bool {
        self.vault.is_lasting
    }

    /// The locks of this vault. No two protections are the same, even of one vault with
    /// one passphrase.
    #[must_use]
    pub fn protection(&self) -> &Protection {
        &self.vault.protection
    }

    /// Check that `passphrase` is the one of this vault, before a seed is shown or the
    /// protection changed.
    ///
    /// It is checked against the protection this session was opened with, and not
    /// against the file: another file put in its place cannot bring a passphrase of its
    /// own. Takes as long as an unlock does.
    ///
    /// # Errors
    ///
    /// [`VaultError::PassphraseRequired`] if no passphrase opens this vault, and
    /// [`VaultError::WrongPassphrase`] if it is another one.
    pub fn verify_passphrase(&self, passphrase: &SecretInput) -> Result<(), VaultError> {
        if !self.mode().has_passphrase() {
            return Err(VaultError::PassphraseRequired);
        }
        self.vault
            .protection
            .open_with_passphrase(passphrase)
            .map(drop)
    }

    /// The number of loaded identities (non-secret).
    #[must_use]
    pub fn identity_count(&self) -> u32 {
        self.identities.len() as u32
    }

    /// The loaded identities, in the order of their ids.
    #[must_use]
    pub fn identities(&self) -> &[LoadedIdentity] {
        &self.identities
    }

    /// The ids of the loaded identities (`identity_meta.id`, UUID strings).
    #[must_use]
    pub fn identity_ids(&self) -> Vec<String> {
        self.identities.iter().map(|i| i.id.to_string()).collect()
    }

    fn find(&self, id: Uuid) -> Option<&LoadedIdentity> {
        self.identities.iter().find(|identity| identity.id == id)
    }

    /// The public projection of one identity.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownIdentity`] if no identity with `id` is loaded.
    pub fn projection(&self, id: Uuid) -> Result<IdentityProjection, VaultError> {
        self.find(id)
            .ok_or(VaultError::UnknownIdentity)?
            .public()
            .projection()
    }

    /// What one identity is called, which only the open vault knows.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownIdentity`] if no identity with `id` is loaded.
    pub fn label(&self, id: Uuid) -> Result<&str, VaultError> {
        Ok(&self.find(id).ok_or(VaultError::UnknownIdentity)?.label)
    }

    /// The id of the identity with this signing key, if it is loaded.
    #[must_use]
    pub fn find_by_ed25519(&self, public_key: &[u8; 32]) -> Option<Uuid> {
        let same = |identity: &&LoadedIdentity| identity.ed25519.public_key == *public_key;
        self.identities
            .iter()
            .find(same)
            .map(|identity| identity.id)
    }

    /// The public projections of every loaded identity — the authoritative source for
    /// reconciling the local `identity_meta` mirror after a mutation or unlock.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Crypto`] if a projection's recipient encoding fails.
    pub fn projections(&self) -> Result<Vec<IdentityProjection>, VaultError> {
        self.identities
            .iter()
            .map(|identity| identity.public().projection())
            .collect()
    }

    /// Borrow an identity's seed for a scoped in-process operation (sign /
    /// decrypt / export). The borrow lives only inside the closure; the seed
    /// never leaves the core.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownIdentity`] if no identity with `id` is loaded.
    pub fn with_seed<T>(
        &self,
        id: Uuid,
        f: impl FnOnce(&SecretSeed) -> T,
    ) -> Result<T, VaultError> {
        let identity = self.find(id).ok_or(VaultError::UnknownIdentity)?;
        Ok(f(&identity.seed))
    }

    /// The `(identity_id, label)` pairs of every loaded identity, read from the
    /// **in-memory** bundle (never disk, never a seed).
    ///
    /// The identity label is vault-secret: it is only in the encrypted part of the
    /// vault, so the only way to render a real label is from here, while unlocked.
    /// This clones each label out of its zeroizing buffer into a plain `String`
    /// precisely so the unlock-gated labeled-list command can return it to the UI; no
    /// seed or key is exposed.
    #[must_use]
    pub fn labeled_identities(&self) -> Vec<(String, String)> {
        self.identities
            .iter()
            .map(|i| (i.id.to_string(), i.label.to_string()))
            .collect()
    }

    /// Derive a zeroizing recipient-key bundle per loaded identity for the
    /// trial-decrypt scan.
    ///
    /// Each identity's already-derived X25519 private key and X-Wing secret seed
    /// are cloned into a single-entry [`RecipientKeyBundle`] paired with the
    /// identity id (`identity_meta.id`). No KDF runs — the keys were derived at
    /// unlock; this only copies them into a scoped, zeroizing wrapper that the
    /// scan drops at batch end. Order is irrelevant: every identity scans the
    /// mirror independently against its own watermark.
    ///
    /// The returned keys are core-only — never serialized, never marshaled — and
    /// the wrapper wipes them on drop, so deriving them under the session read
    /// guard (and dropping them when the guard releases) keeps "no recipient-key
    /// copies in memory while locked" a true invariant.
    ///
    /// `pub(crate)` and reachable only through
    /// [`AppState::with_recipient_keys`](crate::state::AppState::with_recipient_keys),
    /// which hands the slice to a closure and drops the bundles before returning —
    /// so there is no public path that returns owned recipient keys and the borrow
    /// cannot escape the guarded scope.
    #[must_use]
    pub(crate) fn recipient_keys(&self) -> Vec<IdentityRecipientKeys> {
        self.identities
            .iter()
            .map(Self::recipient_keys_of)
            .collect()
    }

    /// Derive the zeroizing recipient-key bundle for EXACTLY one identity (by its
    /// `identity_meta.id` UUID string), or `None` if no such identity is loaded.
    ///
    /// The recipient open path addresses a single identity, so it derives only
    /// that identity's keys rather than the whole session's set — the same
    /// zeroizing, core-only wrapper [`recipient_keys`](Self::recipient_keys)
    /// builds, reachable only through
    /// [`AppState::with_recipient_keys_for`](crate::state::AppState::with_recipient_keys_for),
    /// which drops it before returning so the borrow cannot escape the guarded
    /// scope.
    #[must_use]
    pub(crate) fn recipient_keys_for(&self, identity_id: &str) -> Option<IdentityRecipientKeys> {
        self.identities
            .iter()
            .find(|i| i.id.to_string() == identity_id)
            .map(Self::recipient_keys_of)
    }

    /// Build the zeroizing recipient-key wrapper for one loaded identity (no KDF —
    /// the keys were derived at unlock; this clones them into the scoped wrapper).
    fn recipient_keys_of(identity: &LoadedIdentity) -> IdentityRecipientKeys {
        IdentityRecipientKeys {
            identity_id: identity.id.to_string(),
            bundle: RecipientKeyBundle {
                x25519_private_keys: vec![identity.x25519.secret_key.to_vec()],
                mlkem768x25519_secret_seeds: vec![identity.xwing.secret_seed.to_vec()],
            },
        }
    }
}

impl std::fmt::Debug for UnlockedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnlockedSession")
            .field("identity_count", &self.identity_count())
            .field("keys", &"<redacted>")
            .finish()
    }
}
