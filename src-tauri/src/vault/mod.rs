//! The vault: the identities of the user, in one encrypted file.
//!
//! [`VaultManager`] is the one type that reads and writes it. What an open vault
//! holds is an [`UnlockedSession`], in memory only; everything else that leaves this
//! module is public.
//!
//! ## One key, wrapped
//!
//! A random data key encrypts the seeds. It is in the file only wrapped: by a
//! passphrase, by a key in the system's keychain, or by each of the two (see
//! [`protection`]). It also vouches for the readable parts of the file (see
//! [`format`]).
//!
//! ## Writing it again
//!
//! A change of an identity writes the whole file with the same data key and the same
//! protection, which takes no passphrase. A change of the protection takes a new data
//! key: whatever opened the vault before opens nothing written since.
//!
//! The file is replaced as a whole, so after a crash it is the old one or the new one.
//! Whatever can go wrong before that leaves the vault as it was. After it, the disk may
//! still not confirm that the file will outlive a power cut. The change is made then, and
//! the session says so ([`UnlockedSession::is_lasting`]) until the disk has confirmed
//! ([`VaultManager::keep`]); only then does the keychain learn how far the vault has got,
//! and that a key is not needed any more.
//!
//! ## An older copy
//!
//! The keychain knows the latest revision this device has seen (see [`mark`]). A file
//! that is older, or whose age cannot be told, is refused until the user accepts it: that
//! very file, and for one time. Only a vault that a passphrase alone opens is not refused for
//! a keychain that does not answer. If it is changed then, the file says since which revision,
//! and once the keychain answers, it is that one which has to be the latest
//! ([`VaultManager::note_in_use`]).

pub mod bundle;
pub mod candidate;
pub(crate) mod cbor;
pub mod contents;
pub mod crypto;
pub mod device_key;
pub mod errors;
pub mod export;
pub mod fingerprint;
pub mod format;
pub mod keychain;
pub mod mark;
pub mod projection;
pub mod protection;
pub mod session;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use uuid::Uuid;
use zeroize::Zeroizing;

use cardanowall::sealed_poe::{stream_open, stream_seal};
use cardanowall::seed_encoding::parse_identity_seed;

use crate::durable_file::{self, sync_dir};
use crate::secret::{SecretInput, SecretSeed};

use bundle::{IdentityEntry, SEED_LEN};
use contents::{Contents, PublicIdentity};
use crypto::{body_key, check_new_passphrase, random, same, seal, Key};
use device_key::{DeviceKey, NewDeviceKey};
use errors::VaultError;
use format::VaultFile;
use keychain::KeychainStore;
use mark::Unasked;
use projection::{IdentityProjection, PublicKeys};
use protection::{Protection, UnlockMode};
use session::{LoadedIdentity, OpenVault, Retired, Seen, Standing, UnlockedSession};

/// What the folder of a vault that was set aside is called, before the date.
const SET_ASIDE: &str = "vault-set-aside-";

/// What the vault file says of itself while it is locked. Nothing vouches for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedVault {
    /// What it can be opened with.
    pub mode: UnlockMode,
    /// The identities in it.
    pub identities: Vec<PublicIdentity>,
}

/// Why a vault that could be opened was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// This device has seen a later revision of it.
    Older,
    /// The keychain, which this vault opens with too, does not tell.
    Unknown,
}

/// A file that opens and was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    /// Its seal, which no other file has.
    seal: [u8; 32],
    /// Why.
    pub doubt: Doubt,
}

/// The file that was refused last, and whether the user takes it all the same.
type LastRefused = Option<(Refused, bool)>;

/// What is where the vault file of a session goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The file that the session is about.
    Ours,
    /// Nothing.
    Empty,
    /// Something that is no vault, or not a whole one.
    Damaged,
}

/// What a vault is to be opened with from now on. If it does not come to that, the key of this
/// device is taken out of the keychain when this is dropped, which may wait for the user: so
/// it has to outlive the use of any session.
pub struct NewLocks<'a> {
    mode: UnlockMode,
    /// The key of this device, in the keychain already: the file must never name one that
    /// the keychain does not have.
    device_key: Option<NewDeviceKey<'a>>,
}

/// Reads and writes the vault of one data folder.
pub struct VaultManager {
    folder: PathBuf,
    keychain: Arc<dyn KeychainStore>,
    refused: Mutex<LastRefused>,
}

impl VaultManager {
    /// The vault in `folder`, with its device key in `keychain`.
    #[must_use]
    pub fn new(folder: PathBuf, keychain: Arc<dyn KeychainStore>) -> Self {
        Self {
            folder,
            keychain,
            refused: Mutex::new(None),
        }
    }

    /// What can be known of the vault without opening it.
    ///
    /// # Errors
    ///
    /// [`VaultError::NoVault`] if there is none, and the errors of
    /// [`VaultFile::read`] and of decoding the readable parts.
    pub fn look(&self) -> Result<LockedVault, VaultError> {
        let file = VaultFile::read(&self.folder)?;
        Ok(LockedVault {
            mode: Protection::decode(&file.protection)?.mode(),
            identities: Contents::decode(&file.contents)?.identities,
        })
    }

    // --- open --------------------------------------------------------------

    /// Create an empty vault and open it.
    ///
    /// # Errors
    ///
    /// - [`VaultError::VaultExists`] if there is a vault already, in whatever state.
    /// - [`VaultError::PassphraseUnusable`] if the mode takes a passphrase and there is
    ///   none, or not a good one.
    /// - [`VaultError::KeychainUnavailable`] if the mode takes the keychain and it
    ///   does not take the key.
    pub fn create(
        &self,
        mode: UnlockMode,
        passphrase: Option<&SecretInput>,
    ) -> Result<UnlockedSession, VaultError> {
        match VaultFile::read(&self.folder) {
            Err(VaultError::NoVault) => {
                let passphrase = new_passphrase(mode, passphrase)?;
                let next = Seen {
                    id: Uuid::new_v4(),
                    revision: 1,
                    unasked: Unasked::default(),
                    says_unasked: false,
                    is_lasting: false,
                    retired: Retired::default(),
                };
                self.protect(Place::Empty, next, &[], &self.new_locks(mode)?, passphrase)
            }
            _ => Err(VaultError::VaultExists),
        }
    }

    /// Open the vault with its passphrase.
    ///
    /// # Errors
    ///
    /// - [`VaultError::WrongPassphrase`] if it is another one, or the vault has none.
    /// - [`VaultError::RollbackDetected`] if this device has seen a later revision, and
    ///   [`VaultError::RevisionUnknown`] if that cannot be told.
    /// - [`VaultError::NoVault`], [`VaultError::VaultCorrupt`],
    ///   [`VaultError::NewerFormat`] and [`VaultError::Io`] for the file.
    pub fn unlock_passphrase(
        &self,
        passphrase: &SecretInput,
    ) -> Result<UnlockedSession, VaultError> {
        let file = VaultFile::read(&self.folder)?;
        let protection = Protection::decode(&file.protection)?;
        let key = protection.open_with_passphrase(passphrase)?;
        self.open(&file, protection, key)
    }

    /// Open the vault with the key of this device.
    ///
    /// # Errors
    ///
    /// - [`VaultError::PassphraseRequired`] if only a passphrase opens this vault.
    /// - [`VaultError::KeychainUnavailable`] if the keychain cannot be read now.
    /// - [`VaultError::DeviceKeyMissing`] if the key is not in it: the vault came from
    ///   another device, or the item was removed.
    /// - The errors of [`unlock_passphrase`](Self::unlock_passphrase), but for the
    ///   passphrase.
    pub fn unlock_keychain(&self) -> Result<UnlockedSession, VaultError> {
        let file = VaultFile::read(&self.folder)?;
        let protection = Protection::decode(&file.protection)?;
        let account = protection
            .keychain_account()
            .ok_or(VaultError::PassphraseRequired)?;
        let device_key = DeviceKey::read(&*self.keychain, account)?;
        // Names of keys are never used twice, so if this one does not fit, the file is
        // not as it was written.
        let key = protection
            .open_with_keychain(&device_key)?
            .ok_or(VaultError::VaultCorrupt)?;
        self.open(&file, protection, key)
    }

    fn open(
        &self,
        file: &VaultFile,
        protection: Protection,
        key: Key,
    ) -> Result<UnlockedSession, VaultError> {
        let (contents, plaintext) = open_whole(file, &key)?;
        let identities = LoadedIdentity::load(&bundle::decode(&plaintext)?)?;
        // Only of a whole vault is it asked whether it is the latest.
        let seen = mark::read(&*self.keychain, contents.vault);
        let since = contents.unasked_since.unwrap_or(contents.revision);
        let doubt = match seen {
            Ok(Some(seen)) if since < seen => Some(Doubt::Older),
            Ok(_) => None,
            // A vault that opens with a passphrase alone may be on a computer that has no
            // keychain, and never had a mark. If there is one, it is asked again later.
            Err(_) => protection.keychain_account().map(|_| Doubt::Unknown),
        };
        if let Some(doubt) = doubt {
            self.refuse_unless_accepted(file.seal, doubt)?;
        }
        // That the keychain knows the revision does not say so: it may be of another file.
        let is_lasting = durable_file::settle(&format::vault_path(&self.folder));
        let vault = OpenVault {
            key,
            protection,
            id: contents.vault,
            revision: contents.revision,
            seal: file.seal,
            unasked: Unasked::since(seen.is_err().then_some(since)),
            says_unasked: contents.unasked_since.is_some(),
            retired: Retired::default(),
            is_lasting,
        };
        Ok(UnlockedSession::new(identities, vault))
    }

    fn refuse_unless_accepted(&self, seal: [u8; 32], doubt: Doubt) -> Result<(), VaultError> {
        let refused = Refused { seal, doubt };
        let mut last = self.last_refused();
        if *last == Some((refused, true)) {
            return Ok(());
        }
        *last = Some((refused, false));
        Err(match doubt {
            Doubt::Older => VaultError::RollbackDetected,
            Doubt::Unknown => VaultError::RevisionUnknown,
        })
    }

    /// The vault that the last unlock was refused, though it opens.
    #[must_use]
    pub fn refused(&self) -> Option<Refused> {
        self.last_refused().map(|(refused, _)| refused)
    }

    /// Let the next unlock take this vault, unless another one was refused meanwhile.
    pub fn accept(&self, refused: Refused) {
        if let Some((last, is_accepted)) = &mut *self.last_refused() {
            *is_accepted |= *last == refused;
        }
    }

    /// This vault is the one in use now, as it was opened or written: nothing that was refused
    /// before is of interest, and unless it turns out to be an older one, its revision is the one
    /// this device has seen last, and the keys it had before are not needed.
    ///
    /// The keychain may wait for the user here, so it is done without the session, which a lock
    /// would otherwise not be the end of.
    #[must_use]
    pub fn note_in_use(&self, vault: &Seen) -> Standing {
        *self.last_refused() = None;
        let Ok(mark) = mark::read(&*self.keychain, vault.id) else {
            return match vault.unasked.revision() {
                Some(_) => Standing::Unknown,
                None => Standing::Latest,
            };
        };
        if vault.unasked.was_before(mark) {
            return Standing::Older;
        }
        vault.retired.forget(&*self.keychain);
        // Of a file that says of itself since when nobody knows, that is compared with the mark,
        // which has to stay as it is until then.
        if vault.says_unasked {
            return Standing::LatestUnwritten;
        }
        // Noted ahead of the file, the revision would make the vault that comes back
        // after a power cut an older one.
        if vault.is_lasting && mark != Some(vault.revision) {
            self.note_revision(vault.id, vault.revision);
        }
        Standing::Latest
    }

    /// Whether the file is the one that this session was opened from or has written.
    #[must_use]
    pub fn is_latest(&self, session: &UnlockedSession) -> bool {
        VaultFile::read(&self.folder).is_ok_and(|file| file.seal == session.vault().seal)
    }

    /// Best effort: the vault is as good without it.
    fn note_revision(&self, vault: Uuid, revision: u64) {
        if let Err(err) = mark::store(&*self.keychain, vault, revision) {
            eprintln!("the revision of the vault was not noted in the keychain: {err}");
        }
    }

    fn last_refused(&self) -> MutexGuard<'_, LastRefused> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Move the vault file, whatever is in it, to a folder of its own beside it, to
    /// make room for a new vault. The key of this device stays in the keychain, so
    /// that the file can be put back.
    ///
    /// # Errors
    ///
    /// [`VaultError::NoVault`] if there is none, and [`VaultError::Io`] if it cannot be
    /// moved; it is then where it was.
    pub fn set_aside(&self) -> Result<(), VaultError> {
        let from = format::vault_path(&self.folder);
        match from.symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(VaultError::NoVault)
            }
            found => found.map_err(|_| VaultError::Io)?,
        };
        let to = self
            .folder
            .join(crate::replacement::dated_name(&self.folder, SET_ASIDE));
        std::fs::create_dir(&to).map_err(|_| VaultError::Io)?;
        self.move_vault(&from, &to.join(format::VAULT_FILE))
            .inspect_err(|_| {
                let _ = std::fs::remove_dir(&to);
            })
            .map_err(|_| VaultError::Io)
    }

    /// Give the file its new name before it loses the old one, so that a power cut at
    /// any moment leaves it at one of the two.
    fn move_vault(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let folder = to.parent().unwrap_or(to);
        if std::fs::hard_link(from, to).is_err() {
            // Not every file system has two names for one file.
            std::fs::rename(from, to)?;
            sync_dir(folder);
            sync_dir(&self.folder);
            return Ok(());
        }
        if !(sync_dir(folder) && sync_dir(&self.folder)) {
            std::fs::remove_file(to)?;
            return Err(std::io::ErrorKind::Other.into());
        }
        std::fs::remove_file(from)?;
        sync_dir(&self.folder);
        Ok(())
    }

    // --- change ------------------------------------------------------------

    /// Add a new identity.
    ///
    /// # Errors
    ///
    /// Those of [`add_identity`](Self::add_identity).
    pub fn generate_identity(
        &self,
        session: &UnlockedSession,
        label: String,
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        self.add_identity(session, &*random()?, label)
    }

    /// Add the identity with this seed. One that is here already stays as it is, under
    /// its id, which the rest of the app refers to.
    ///
    /// # Errors
    ///
    /// [`VaultError::Full`] if there are too many already, [`VaultError::LabelTooLong`],
    /// and the errors of [`save`](Self::save).
    pub fn add_identity(
        &self,
        session: &UnlockedSession,
        seed: &[u8; SEED_LEN],
        label: String,
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        let public = PublicKeys::of_seed(seed)?;
        if let Some(id) = session.find_by_ed25519(&public.ed25519) {
            let session = self.keep(session)?;
            let known = session.projection(id)?;
            return Ok((session, known));
        }
        let entry = IdentityEntry {
            id: Uuid::new_v4(),
            seed: SecretSeed::new(*seed),
            label: Zeroizing::new(label),
            created_at: now_iso8601(),
            archived: false,
        };
        let id = entry.id;
        let mut entries = session.entries();
        entries.push(entry);
        let session = self.save(session, &entries)?;
        let added = session.projection(id)?;
        Ok((session, added))
    }

    /// Add those of `entries` that are not here yet, as they are and in one write. One that
    /// is here already stays as it is. Returns how many were added.
    ///
    /// Each keeps its id, unless an identity here has it already.
    ///
    /// # Errors
    ///
    /// Those of [`add_identity`](Self::add_identity). None was added then.
    pub fn add_identities(
        &self,
        session: &UnlockedSession,
        entries: &[IdentityEntry],
    ) -> Result<(UnlockedSession, u32), VaultError> {
        let mut all = session.entries();
        let before = all.len();
        let mut keys = HashSet::new();
        for entry in entries {
            let key = PublicKeys::of_seed(entry.seed.expose())?.ed25519;
            if session.find_by_ed25519(&key).is_some() || !keys.insert(key) {
                continue;
            }
            let is_taken = all.iter().any(|known| known.id == entry.id);
            all.push(IdentityEntry {
                id: if is_taken { Uuid::new_v4() } else { entry.id },
                seed: entry.seed.clone(),
                label: entry.label.clone(),
                created_at: entry.created_at.clone(),
                archived: entry.archived,
            });
        }
        let added = all.len() - before;
        let session = if added == 0 {
            self.keep(session)?
        } else {
            self.save(session, &all)?
        };
        Ok((session, u32::try_from(added).unwrap_or(u32::MAX)))
    }

    /// Add the identity with the seed that `text` gives, in any of its forms.
    ///
    /// # Errors
    ///
    /// [`VaultError::SeedParse`] if `text` is no seed, and the errors of
    /// [`add_identity`](Self::add_identity).
    pub fn import_identity(
        &self,
        session: &UnlockedSession,
        label: String,
        text: &SecretInput,
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        let seed = parse_identity_seed(text.expose())
            .map(Zeroizing::new)
            .map_err(|_| VaultError::SeedParse)?;
        self.add_identity(session, &seed, label)
    }

    /// Make sure that what the session holds is on the disk, without a change of it.
    /// Writes the file only if it is not there as it should be, or says of itself that nobody
    /// knows whether it is the latest one, though that is known by now.
    ///
    /// # Errors
    ///
    /// Those of [`save`](Self::save).
    pub fn keep(&self, session: &UnlockedSession) -> Result<UnlockedSession, VaultError> {
        let is_settled = session.vault().unasked.revision().is_none();
        let is_outdated = session.vault().says_unasked && is_settled;
        if is_outdated || self.place(session)? != Place::Ours {
            return self.save(session, &session.entries());
        }
        let mut vault = session.vault().clone();
        vault.is_lasting = durable_file::settle(&format::vault_path(&self.folder));
        let identities = LoadedIdentity::load(&session.entries())?;
        Ok(UnlockedSession::new(identities, vault))
    }

    /// Put an identity away or take it back. Its seed stays either way.
    ///
    /// # Errors
    ///
    /// [`VaultError::UnknownIdentity`] if it is not here, and the errors of
    /// [`save`](Self::save).
    pub fn archive_identity(
        &self,
        session: &UnlockedSession,
        id: Uuid,
        archived: bool,
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        self.change_identity(session, id, |entry| entry.archived = archived)
    }

    /// Give an identity another label. The projection does not show it: a label is as
    /// secret as the seed.
    ///
    /// # Errors
    ///
    /// Those of [`archive_identity`](Self::archive_identity), and
    /// [`VaultError::LabelTooLong`].
    pub fn rename_identity(
        &self,
        session: &UnlockedSession,
        id: Uuid,
        label: String,
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        self.change_identity(session, id, |entry| entry.label = Zeroizing::new(label))
    }

    fn change_identity(
        &self,
        session: &UnlockedSession,
        id: Uuid,
        change: impl FnOnce(&mut IdentityEntry),
    ) -> Result<(UnlockedSession, IdentityProjection), VaultError> {
        let mut entries = session.entries();
        change(
            entries
                .iter_mut()
                .find(|entry| entry.id == id)
                .ok_or(VaultError::UnknownIdentity)?,
        );
        let session = self.save(session, &entries)?;
        let changed = session.projection(id)?;
        Ok((session, changed))
    }

    /// Prepare to have the vault open with `mode`, which takes a new key of this device where
    /// the mode has one. The keychain may wait for the user here, so it is done before the
    /// session is taken for the change.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if the keychain does not take the key.
    pub fn new_locks(&self, mode: UnlockMode) -> Result<NewLocks<'_>, VaultError> {
        let store = || NewDeviceKey::store(&*self.keychain);
        Ok(NewLocks {
            mode,
            device_key: mode.has_keychain().then(store).transpose()?,
        })
    }

    /// Change what opens the vault: the way, the passphrase, or both. Whatever opened
    /// it before does not open it any more, also not with an older copy of its locks.
    ///
    /// `current` is the passphrase the vault has now, if it has one. Without `new`, it
    /// stays the passphrase where the mode takes one.
    ///
    /// # Errors
    ///
    /// - [`VaultError::PassphraseRequired`] if the vault has a passphrase and `current`
    ///   is absent, and [`VaultError::WrongPassphrase`] if it is not the one.
    /// - [`VaultError::PassphraseUnusable`] if the mode takes a passphrase and there is none,
    ///   or not a good one, and the errors of [`save`](Self::save) for the file. The old
    ///   protection then stays.
    pub fn change_protection(
        &self,
        session: &UnlockedSession,
        locks: &NewLocks<'_>,
        current: Option<&SecretInput>,
        new: Option<&SecretInput>,
    ) -> Result<UnlockedSession, VaultError> {
        let current = if session.mode().has_passphrase() {
            let current = current.ok_or(VaultError::PassphraseRequired)?;
            session.verify_passphrase(current)?;
            Some(current)
        } else {
            None
        };
        let passphrase = new_passphrase(locks.mode, new.or(current))?;
        let place = self.place(session)?;
        let old = session.vault();
        let next = Seen {
            id: old.id,
            revision: old.revision + 1,
            unasked: old.unasked.clone(),
            says_unasked: old.says_unasked,
            is_lasting: false,
            retired: old.retired.and(old.protection.keychain_account()),
        };
        self.protect(place, next, &session.entries(), locks, passphrase)
    }

    // --- write -------------------------------------------------------------

    /// Write the vault that `next` tells of, with these identities, under a new data key and
    /// new locks.
    fn protect(
        &self,
        place: Place,
        next: Seen,
        entries: &[IdentityEntry],
        locks: &NewLocks<'_>,
        passphrase: Option<&SecretInput>,
    ) -> Result<UnlockedSession, VaultError> {
        let device_key = locks.device_key.as_ref().map(NewDeviceKey::key);
        let key = random()?;
        let next = OpenVault {
            protection: Protection::wrap(&key, passphrase, device_key)?,
            key,
            id: next.id,
            revision: next.revision,
            seal: [0; 32],
            unasked: next.unasked,
            says_unasked: next.says_unasked,
            retired: next.retired,
            is_lasting: next.is_lasting,
        };
        let written = self.write(place, entries, next)?;
        if let Some(device_key) = &locks.device_key {
            device_key.keep();
        }
        Ok(written)
    }

    /// Write the vault with these identities, everything else as it was.
    ///
    /// # Errors
    ///
    /// [`VaultError::ChangedOnDisk`] if the file is not the one the session is about, so
    /// that writing would erase what is in it, and [`VaultError::Io`] if it cannot be
    /// written. The file is then as it was.
    fn save(
        &self,
        session: &UnlockedSession,
        entries: &[IdentityEntry],
    ) -> Result<UnlockedSession, VaultError> {
        let place = self.place(session)?;
        let mut next = session.vault().clone();
        next.revision += 1;
        self.write(place, entries, next)
    }

    /// Write the vault that `next` describes, whose seal and whose lasting come from here.
    fn write(
        &self,
        place: Place,
        entries: &[IdentityEntry],
        mut next: OpenVault,
    ) -> Result<UnlockedSession, VaultError> {
        let identities = LoadedIdentity::load(entries)?;
        let unasked_since = next.unasked.revision();
        next.says_unasked = unasked_since.is_some();
        let body_salt = *random()?;
        let contents = Contents {
            vault: next.id,
            revision: next.revision,
            unasked_since,
            body_salt,
            identities: identities.iter().map(LoadedIdentity::public).collect(),
        };
        let readable = (next.protection.encode()?, contents.encode()?);
        let sealed_part = VaultFile::sealed_part(&readable.0, &readable.1);
        let file = VaultFile {
            seal: seal(&next.key, &sealed_part),
            protection: readable.0,
            contents: readable.1,
            body: stream_seal(&*body_key(&next.key, &body_salt), &bundle::encode(entries)?),
        };
        next.is_lasting = match place {
            Place::Ours => file.replace(&self.folder)?,
            Place::Empty => file.create(&self.folder)?,
            // What is left of it may still be of use to somebody.
            Place::Damaged => {
                self.set_aside()?;
                file.create(&self.folder)?
            }
        };
        next.seal = file.seal;
        Ok(UnlockedSession::new(identities, next))
    }

    /// What is where the file of this session goes. A vault that is not the one the
    /// session is about must not be written over.
    fn place(&self, session: &UnlockedSession) -> Result<Place, VaultError> {
        match VaultFile::read(&self.folder) {
            Ok(file) if file.seal == session.vault().seal => {
                match open_whole(&file, &session.vault().key) {
                    Ok(_) => Ok(Place::Ours),
                    Err(_) => Ok(Place::Damaged),
                }
            }
            Ok(_) | Err(VaultError::NewerFormat) => Err(VaultError::ChangedOnDisk),
            Err(VaultError::NoVault) => Ok(Place::Empty),
            Err(VaultError::VaultCorrupt) => Ok(Place::Damaged),
            Err(err) => Err(err),
        }
    }
}

/// The passphrase that a vault is to have from now on, where the mode takes one.
fn new_passphrase(
    mode: UnlockMode,
    passphrase: Option<&SecretInput>,
) -> Result<Option<&SecretInput>, VaultError> {
    if !mode.has_passphrase() {
        return Ok(None);
    }
    let passphrase = passphrase.ok_or(VaultError::PassphraseUnusable)?;
    check_new_passphrase(passphrase)?;
    Ok(Some(passphrase))
}

/// Make sure that `file` is as it was written with `key`, all of it, and take it apart:
/// what is readable, and what was in the body.
fn open_whole(file: &VaultFile, key: &Key) -> Result<(Contents, Zeroizing<Vec<u8>>), VaultError> {
    let readable = VaultFile::sealed_part(&file.protection, &file.contents);
    if !same(&seal(key, &readable), &file.seal) {
        return Err(VaultError::VaultCorrupt);
    }
    let contents = Contents::decode(&file.contents)?;
    let body = stream_open(&*body_key(key, &contents.body_salt), &file.body)
        .map_err(|_| VaultError::VaultCorrupt)?;
    Ok((contents, Zeroizing::new(body)))
}

/// The current UTC time as an ISO-8601 string (second precision).
pub(crate) fn now_iso8601() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_iso8601(now)
}

/// Format a Unix-epoch seconds value as `YYYY-MM-DDTHH:MM:SSZ` (UTC), via Howard
/// Hinnant's civil-date algorithm — no date-library dependency for a timestamp
/// the vault uses only as a display/audit hint.
pub(crate) fn format_iso8601(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}
