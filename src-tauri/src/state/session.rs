//! Whether the vault is open, and everything that is done with it while it is.
//!
//! The app is either **locked**, with nothing of the vault in memory, or **unlocked**, with
//! the contents of the vault in an [`UnlockedSession`]. What the system's keychain gave on
//! macOS stays in memory until the app ends, also while it is locked, for the user would be
//! asked for it again (see [`keychain`](crate::vault::keychain)). It starts locked.
//! [`LockState`] is that truth and never leaves the core; the window is told a
//! [`LockStatus`].
//!
//! ## An unlock does not outlive a lock
//!
//! To derive the key from a passphrase takes long, runs on a thread of the pool, and is
//! abandoned there when the user locks meanwhile. Its outcome must not open the vault
//! again. That the state is `Locked` does not tell of this, for it was already when the
//! unlock began. So every lock counts up the unlock generation. An unlock notes it before
//! it begins, and [`AppState::try_install_session`] takes the session only if the
//! generation is the same and the state is `Locked`; otherwise the session is dropped,
//! and zeroized with that. Whatever else takes long with a session does the same with
//! its outcome.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use cardanowall::client::Signer as _;
use cardanowall::seed_derive::{signer_from_seed, SeedSigner};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event as _;

use super::AppState;
use crate::inbox::InboxScanStatusDto;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::{InboxChanged, InboxScanChanged, LockStateChanged};
use crate::secret::SecretInput;
use crate::vault::contents::PublicIdentity;
use crate::vault::errors::VaultError;
use crate::vault::projection::IdentityProjection;
use crate::vault::protection::UnlockMode;
use crate::vault::session::{IdentityRecipientKeys, Seen, Standing, UnlockedSession};
use crate::vault::VaultManager;
use crate::worker::CancellationToken;

/// The internal lock state. Not marshalable — see the module docs.
#[derive(Default)]
pub enum LockState {
    /// Nothing that is in the vault is in memory.
    #[default]
    Locked,
    /// A session is open; [`UnlockedSession`] holds its secret material. A lock lets go
    /// of it, and it is zeroized with the last holder: what takes long with a session,
    /// such as a change of the vault, holds it for that time without keeping a lock
    /// from landing.
    Unlocked(Arc<UnlockedSession>),
}

impl std::fmt::Debug for LockState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockState::Locked => f.write_str("Locked"),
            LockState::Unlocked(session) => f.debug_tuple("Unlocked").field(session).finish(),
        }
    }
}

/// The public, non-secret projection of the lock state that the UI renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LockStatus {
    /// Whether a session is currently unlocked.
    pub unlocked: bool,
    /// The number of identities loaded in the current session (`0` while locked).
    pub identity_count: u32,
    /// What the open vault can be opened with (`None` while locked). Before a seed is
    /// shown or the protection changed, the passphrase is asked for where there is one.
    pub mode: Option<UnlockMode>,
    /// Whether the disk has confirmed the last change of the open vault. If not, the
    /// change may be gone after a power cut. `true` while locked.
    pub is_lasting: bool,
    /// How many times the state has changed since the start. Of two statuses the one
    /// with more changes is the later one, whichever arrived first.
    pub changes: u32,
    /// How many times the vault was locked or moved away since the start. What was typed
    /// or shown before belongs to a session that is over.
    pub locks: u32,
}

/// The lock state and what keeps its changes in order.
#[derive(Default)]
pub(super) struct Lock {
    state: RwLock<LockState>,
    /// How many times the vault was locked or moved away; see the module docs.
    generation: Arc<AtomicU64>,
    /// Whether a session is open, for those who must not wait for the state: it is asked
    /// for with every command, on the thread of the window. Written together with the
    /// state.
    is_open: AtomicBool,
    /// How many times the state has changed.
    changes: AtomicU32,
    /// Lets one change of the vault run at a time. A change reads the session, writes the
    /// whole vault file from it, and puts the result back as the session; of two side by
    /// side, the second would write a vault without the first one's change. An unlock
    /// takes it only at its end, for the session to go live: until then it may wait for
    /// the keychain, and must not keep the user from the passphrase meanwhile.
    vault_changes: Mutex<()>,
    /// Held while a lock ends what the session had set going, and while a session goes
    /// live. What is ended is found by what it is and not by whose it is, so the next
    /// session has nothing of its own before the last one is over.
    endings: Mutex<()>,
    /// Cancelled with the session: what asks a gateway once, with its key.
    asking: Mutex<CancellationToken>,
    /// Keeps the announcements in the order of the states they carry, so that the last
    /// one the window gets is the current one.
    announcements: Mutex<()>,
}

impl Lock {
    /// The generation, for those who hold content that a lock has to take away.
    pub(super) fn generation(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.generation)
    }
}

/// The window named an identity that is not in the open vault.
fn no_such_identity() -> IpcError {
    IpcError::new(IpcErrorCode::NoVault, "No such identity is loaded.")
}

impl AppState {
    /// The current unlock generation. An unlock captures this **before** spawning
    /// its (slow, abandonable) KDF and passes it back to
    /// [`AppState::try_install_session`]; a `lock` between capture and install
    /// bumps the generation and so invalidates the stale install.
    #[must_use]
    pub fn unlock_generation(&self) -> u64 {
        self.lock.generation.load(Ordering::SeqCst)
    }

    /// Whether a session is currently unlocked. Never waits.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.lock.is_open.load(Ordering::SeqCst)
    }

    /// The current public lock status for the UI.
    #[must_use]
    pub fn status(&self) -> LockStatus {
        self.status_of(&self.lock.state.read().expect("lock-state RwLock poisoned"))
    }

    /// The status of `state`, which the caller holds, so that the counts are its own.
    fn status_of(&self, state: &LockState) -> LockStatus {
        let session = match state {
            LockState::Locked => None,
            LockState::Unlocked(session) => Some(session),
        };
        LockStatus {
            unlocked: session.is_some(),
            identity_count: session.map_or(0, |session| session.identity_count()),
            mode: session.map(|session| session.mode()),
            is_lasting: session.is_none_or(|session| session.is_lasting()),
            changes: self.lock.changes.load(Ordering::SeqCst),
            locks: u32::try_from(self.unlock_generation()).unwrap_or(u32::MAX),
        }
    }

    /// Put `next` in the place of the lock state. The only way it changes.
    fn set_lock_state(&self, state: &mut LockState, next: LockState) {
        let is_open = matches!(next, LockState::Unlocked(_));
        *state = next;
        self.lock.is_open.store(is_open, Ordering::SeqCst);
        if !is_open {
            self.lock.generation.fetch_add(1, Ordering::SeqCst);
        }
        self.lock.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// Guard that a command requiring an unlocked session may proceed.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no
    /// session is unlocked.
    pub fn require_unlocked(&self) -> Result<(), IpcError> {
        if self.is_unlocked() {
            Ok(())
        } else {
            Err(IpcError::locked())
        }
    }

    /// The live session with its unlock generation, for what takes long. A lock does not
    /// wait for the holder, who has to look at the generation before the outcome is put
    /// to use, and let go of the session soon.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no session is unlocked.
    pub fn session(&self) -> Result<(Arc<UnlockedSession>, u64), IpcError> {
        match &*self.lock.state.read().expect("lock-state RwLock poisoned") {
            LockState::Unlocked(session) => Ok((Arc::clone(session), self.unlock_generation())),
            LockState::Locked => Err(IpcError::locked()),
        }
    }

    /// Run `f` with a shared read guard over the unlocked session, held across
    /// the whole operation so a concurrent lock cannot pull the material
    /// mid-operation. Returns [`IpcError::locked`] if the session is locked.
    ///
    /// Sign/decrypt/export borrow the seed under this guard — a local borrow,
    /// never marshaled.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no
    /// session is unlocked.
    pub fn with_session<T>(
        &self,
        f: impl FnOnce(&UnlockedSession) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let guard = self.lock.state.read().expect("lock-state RwLock poisoned");
        match &*guard {
            LockState::Unlocked(session) => f(session),
            LockState::Locked => Err(IpcError::locked()),
        }
    }

    /// The public projections of the vault's identities, whether it is open or not.
    ///
    /// An open vault answers from its session, a locked one with what its file says. That
    /// is to be shown and not to be acted on: nothing vouches for it yet.
    ///
    /// # Errors
    ///
    /// Returns the error of deriving the projections, or of reading the file.
    pub fn identity_projections(&self) -> Result<Vec<IdentityProjection>, VaultError> {
        if let LockState::Unlocked(session) =
            &*self.lock.state.read().expect("lock-state RwLock poisoned")
        {
            return session.projections();
        }
        match self.vault.look() {
            Ok(vault) => vault
                .identities
                .iter()
                .map(PublicIdentity::projection)
                .collect(),
            Err(VaultError::NoVault) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    /// Run `f` with the per-identity recipient keys derived under the session read
    /// guard, plus the unlock generation captured at the same instant. The keys
    /// are dropped (and zeroized) before this returns.
    ///
    /// This is the **only** way to reach recipient key material: the closure
    /// receives a borrowed slice whose lifetime is confined to the call (it does
    /// not appear in `R`), so a copy of a recipient key cannot escape the guarded
    /// scope. The closure returns only a non-secret value (the trial-decrypt
    /// outcome), and the zeroizing bundles exist only while the read guard is held —
    /// so "locked ⇒ no recipient-key copies in memory" stays type-enforced rather
    /// than a convention. The generation is captured here so a caller can compare it
    /// across batches and bail if a re-lock / re-unlock raced in.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no
    /// session is unlocked.
    pub fn with_recipient_keys<R>(
        &self,
        f: impl FnOnce(u64, &[IdentityRecipientKeys]) -> R,
    ) -> Result<R, IpcError> {
        let guard = self.lock.state.read().expect("lock-state RwLock poisoned");
        match &*guard {
            LockState::Unlocked(session) => {
                let generation = self.unlock_generation();
                let keys = session.recipient_keys();
                let result = f(generation, &keys);
                // `keys` drops here (zeroizing each bundle) before the read guard
                // releases — the borrow handed to `f` cannot outlive this scope.
                drop(keys);
                Ok(result)
            }
            LockState::Locked => Err(IpcError::locked()),
        }
    }

    /// Run `f` with EXACTLY one identity's recipient keys plus the unlock
    /// generation captured at the same instant, **with no session lock held while
    /// `f` runs**.
    ///
    /// The recipient open path is one blocking worker job whose body is `f`; it
    /// performs network I/O and a decrypt, neither of which may run under the
    /// session lock. So this takes the session read guard ONLY to (a) confirm the
    /// session is unlocked, (b) read the unlock generation, and (c) derive the
    /// single identity's zeroizing recipient bundle — then **releases the guard
    /// before invoking `f`**. The keys are handed to `f` by borrow whose lifetime
    /// is confined to the call (it cannot appear in `R`), so a copy cannot escape,
    /// and they are dropped (zeroized) when this returns. The generation lets `f`
    /// stamp its result so a lock that raced in is noticed later.
    ///
    /// Because the lock is released before `f` runs, a concurrent lock CAN proceed
    /// during the open. That is intended: what was opened is held for the window
    /// only if the generation has not moved, so after a lock it is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no session is unlocked, or
    /// [`IpcError::new`] with [`IpcErrorCode::NoVault`](crate::ipc::error::IpcErrorCode::NoVault)
    /// when no identity with `identity_id` is loaded.
    pub fn with_recipient_keys_for<R>(
        &self,
        identity_id: &str,
        f: impl FnOnce(u64, &IdentityRecipientKeys) -> R,
    ) -> Result<R, IpcError> {
        // Derive the single identity's keys + capture the generation under the
        // read guard, then RELEASE the guard before running `f`.
        let (generation, keys) = {
            let guard = self.lock.state.read().expect("lock-state RwLock poisoned");
            match &*guard {
                LockState::Unlocked(session) => {
                    let generation = self.unlock_generation();
                    let keys = session
                        .recipient_keys_for(identity_id)
                        .ok_or_else(no_such_identity)?;
                    (generation, keys)
                }
                LockState::Locked => return Err(IpcError::locked()),
            }
            // `guard` drops here — the session read lock is released before `f`.
        };
        let result = f(generation, &keys);
        // `keys` drops here, zeroizing the bundle, after `f` has finished with it.
        drop(keys);
        Ok(result)
    }

    /// What `f` does with the signing key of the identity whose public key this is.
    ///
    /// The lock state is held for as long as `f` runs, which must not wait for anything. The
    /// signer is made of the seed for it and wiped after it.
    ///
    /// # Errors
    ///
    /// [`IpcError::locked`] when the vault is not open, [`IpcErrorCode::NoVault`] when no
    /// identity in it has this key, and what `f` returns.
    fn with_signer<T>(
        &self,
        public_key: &[u8],
        f: impl FnOnce(&SeedSigner) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let guard = self.lock.state.read().expect("lock-state RwLock poisoned");
        let session = match &*guard {
            LockState::Unlocked(session) => session,
            LockState::Locked => return Err(IpcError::locked()),
        };
        let public_key = public_key.try_into().map_err(|_| no_such_identity())?;
        let id = session.find_by_ed25519(public_key);
        session
            .with_seed(id.ok_or_else(no_such_identity)?, |seed| {
                let signer = signer_from_seed(seed.expose());
                f(&signer.map_err(|_| IpcError::internal())?)
            })
            .map_err(|_| no_such_identity())?
    }

    /// Whether the vault is open, and was not locked since `generation`.
    #[must_use]
    pub(crate) fn is_open_since(&self, generation: u64) -> bool {
        self.is_unlocked() && self.unlock_generation() == generation
    }

    /// What `f` gets with the key of a gateway, unless the vault was locked since
    /// `generation`: then nothing is asked for, and what was is dropped.
    ///
    /// A lock does not wait for `f`, for the keychain may take as long as it likes, up to an
    /// answer of the user. So whoever begins something with what comes of it has it end with
    /// the lock by itself, through a token that the lock cancels or a place that it empties.
    pub(crate) fn while_open_since<T>(&self, generation: u64, f: impl FnOnce() -> T) -> Option<T> {
        if !self.is_open_since(generation) {
            return None;
        }
        let got = f();
        if self.is_open_since(generation) {
            return Some(got);
        }
        // The lock had the keys forgotten, and `f` may have come with one after that. If the
        // vault is open again, it is as good there as one that was read since.
        if !self.is_unlocked() {
            self.provider_manager.forget_keys();
        }
        None
    }

    /// Create the vault and make its session the live one, as one change of the vault.
    /// `captured_generation` and the outcome are those of [`go_live`](Self::go_live).
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::VaultExists`] if there is a vault already, including
    /// one that another call created meanwhile, or the error of creating it.
    pub fn create_vault(
        &self,
        mode: UnlockMode,
        passphrase: Option<&SecretInput>,
        captured_generation: u64,
    ) -> Result<bool, VaultError> {
        let change = self.begin_vault_change();
        let session = self.vault.create(mode, passphrase)?;
        Ok(self.install(&change, session, captured_generation))
    }

    /// Move the vault aside to make room for a new one; see [`VaultManager::set_aside`].
    /// An unlock of it that is under way comes to nothing.
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultExists`] if the vault is open, for then it is a good one, and
    /// the errors of moving it.
    pub fn set_vault_aside(&self) -> Result<(), VaultError> {
        let _change = self.begin_vault_change();
        if self.is_unlocked() {
            return Err(VaultError::VaultExists);
        }
        self.vault.set_aside()?;
        let mut guard = self.lock.state.write().expect("lock-state RwLock poisoned");
        self.set_lock_state(&mut guard, LockState::Locked);
        Ok(())
    }

    /// Change the vault, make the result the live session, and bring the mirror's
    /// identity rows in line with it.
    ///
    /// `change` gets the live session, writes the changed vault, and returns the
    /// session that matches it. Changes run one at a time, each from the session
    /// the one before it left, so none is lost. A `lock` does not wait for the running
    /// change, which is still written; the next one then finds the vault locked. As long as
    /// `change` runs, what it was given is still in memory, so it must not wait for the user,
    /// as the keychain can.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when no session is unlocked, or the error of
    /// `change`, which then left both the file and the session as they were. A change
    /// that the disk did not confirm is made: [`LockStatus::is_lasting`] tells of it. So is
    /// one after which the keychain tells for the first time that the vault is an older one:
    /// it is locked then.
    pub fn change_vault<T, E: Into<IpcError>>(
        &self,
        change: impl FnOnce(&VaultManager, &UnlockedSession) -> Result<(UnlockedSession, T), E>,
    ) -> Result<T, IpcError> {
        self.change_held(&self.begin_vault_change(), change)
    }

    fn change_held<T, E: Into<IpcError>>(
        &self,
        held: &MutexGuard<'_, ()>,
        change: impl FnOnce(&VaultManager, &UnlockedSession) -> Result<(UnlockedSession, T), E>,
    ) -> Result<T, IpcError> {
        let (before, generation) = self.session()?;
        let (session, outcome) = change(&self.vault, &before).map_err(Into::into)?;
        drop(before);
        let projections = session.projections();
        let seen = session.seen();
        {
            let mut guard = self.lock.state.write().expect("lock-state RwLock poisoned");
            // A lock may have landed since the change began, and an unlock after it.
            // The vault on disk has the change either way; the session must stay closed,
            // or be the one the unlock opened.
            if self.is_unlocked() && self.unlock_generation() == generation {
                self.set_lock_state(&mut guard, LockState::Unlocked(Arc::new(session)));
            } else {
                // What a locked vault says of itself has changed all the same.
                self.lock.changes.fetch_add(1, Ordering::SeqCst);
                // A lock is the end of it now, and not only once the keychain has answered.
                drop(session);
            }
        }
        self.follow(held, &seen, projections);
        Ok(outcome)
    }

    /// Bring what follows the vault up to what is in use now: the mark in the keychain and the
    /// identities in the database. Returns whether the vault may be in use. If it turns out to be
    /// an older one, it is locked here, before anybody else can open or change it.
    fn follow(
        &self,
        held: &MutexGuard<'_, ()>,
        seen: &Seen,
        projections: Result<Vec<IdentityProjection>, VaultError>,
    ) -> bool {
        let standing = self.vault.note_in_use(seen);
        if standing == Standing::Older {
            self.lock_session();
            return false;
        }
        self.mirror_identities(held, projections, standing != Standing::Unknown);
        if standing == Standing::LatestUnwritten {
            // Best effort: until it is written, the next change or unlock does it.
            let _ = self.change_held(held, |vault, session| {
                Ok::<_, IpcError>((vault.keep(session)?, ()))
            });
        }
        true
    }

    /// Make sure of what is not sure yet about the open vault: that its file is on the disk,
    /// and, as after any change, whether it is the latest one. Changes nothing in it.
    ///
    /// # Errors
    ///
    /// Those of [`change_vault`](Self::change_vault).
    pub fn keep_vault(&self) -> Result<(), IpcError> {
        self.change_vault(|vault, session| Ok::<_, IpcError>((vault.keep(session)?, ())))
    }

    /// Open the vault through `open`, make the session the live one, and bring what
    /// follows the vault up to it: the mark in the keychain and the mirror's identity
    /// rows, which a crash may have left behind.
    ///
    /// `captured_generation` is the unlock generation from before the user asked; see
    /// [`try_install_session`](Self::try_install_session) for when the session is dropped
    /// instead. Returns whether the session is live.
    ///
    /// # Errors
    ///
    /// The error of `open`.
    pub fn go_live(
        &self,
        captured_generation: u64,
        open: impl Fn(&VaultManager) -> Result<UnlockedSession, VaultError>,
    ) -> Result<bool, VaultError> {
        // To open takes long, or waits for the user, and no change of the vault waits for
        // that. So one that a lock left running may have written the file meanwhile.
        let mut session = open(&self.vault)?;
        let change = self.begin_vault_change();
        if !self.vault.is_latest(&session) {
            session = open(&self.vault)?;
        }
        Ok(self.install(&change, session, captured_generation))
    }

    fn install(
        &self,
        change: &MutexGuard<'_, ()>,
        session: UnlockedSession,
        captured_generation: u64,
    ) -> bool {
        let projections = session.projections();
        let seen = session.seen();
        self.try_install_session(session, captured_generation).1
            && self.follow(change, &seen, projections)
    }

    fn ending(&self) -> MutexGuard<'_, ()> {
        self.lock.endings.lock().expect("endings Mutex poisoned")
    }

    fn asking(&self) -> MutexGuard<'_, CancellationToken> {
        self.lock.asking.lock().expect("asking Mutex poisoned")
    }

    /// The token of what asks a gateway once with its key. A lock cancels it. To be taken
    /// before the key is had, so that it is of the same session or of an earlier one.
    pub(super) fn asking_token(&self) -> CancellationToken {
        self.asking().clone()
    }

    /// Install a freshly built session **only if** no `lock` intervened since the
    /// unlock began — the install guard against an abandoned-KDF resurrection.
    ///
    /// An unlock that ran its KDF on the worker pool may return after a `lock`
    /// (the pool abandons cancelled jobs). The caller captured the unlock
    /// generation before spawning the KDF and passes it here. Under the write
    /// lock this installs **only if** that captured generation still equals the
    /// current one *and* the state is `Locked`; any `lock` in between bumped the
    /// generation, so the freshly built session is dropped (zeroized) and the
    /// state is left untouched. **Never install into a non-`Locked` state, and
    /// never install across a `lock`.**
    ///
    /// Returns the resulting status, and whether the session was installed.
    pub fn try_install_session(
        &self,
        session: UnlockedSession,
        captured_generation: u64,
    ) -> (LockStatus, bool) {
        let _last_one_is_over = self.ending();
        let mut guard = self.lock.state.write().expect("lock-state RwLock poisoned");
        // A `lock` intervened (generation moved) or another unlock already won (state is
        // Unlocked): drop the stale session rather than resurrect it.
        let installs = !self.is_unlocked() && self.unlock_generation() == captured_generation;
        if installs {
            self.set_lock_state(&mut guard, LockState::Unlocked(Arc::new(session)));
        }
        (self.status_of(&guard), installs)
    }

    fn begin_vault_change(&self) -> MutexGuard<'_, ()> {
        self.lock
            .vault_changes
            .lock()
            .expect("vault-changes Mutex poisoned")
    }

    /// Bring the mirror's identity rows in line with the vault, which also gives
    /// every identity its sync watermark.
    ///
    /// Runs inside a vault change, so that `projections` are still the vault's when
    /// they are written. Out of order, this would remove the rows of an identity
    /// added meanwhile, and the inbox with them.
    ///
    /// They come from the open vault and never from what the file says while it is
    /// locked, so a damaged file, or one that is not there, cannot lead to the removal
    /// of rows. Nor can an older vault that nobody knows for one: unless `are_all`, no row
    /// is removed. Best effort: the vault already has the change, and a mirror that failed
    /// to follow is repaired by the next unlock.
    fn mirror_identities(
        &self,
        _change: &MutexGuard<'_, ()>,
        projections: Result<Vec<IdentityProjection>, VaultError>,
        are_all: bool,
    ) {
        let outcome = projections
            .map_err(anyhow::Error::from)
            .and_then(|projections| {
                let conn = self.db.get()?;
                if are_all {
                    crate::db::identities::reconcile(&conn, &projections)?;
                } else {
                    crate::db::identities::add(&conn, &projections)?;
                }
                Ok(())
            });
        if let Err(err) = outcome {
            eprintln!("identity_meta reconcile skipped: {err:?}");
        }
    }

    /// Lock the vault, and with that end everything that has something from it or the key
    /// of a gateway. An unlock that is under way comes to nothing, also if the vault was
    /// locked already.
    pub fn lock_session(&self) -> LockStatus {
        let _until_it_is_over = self.ending();
        // Whoever starts the search for messages looks at the lock state first. Nobody does
        // that between here and the change of it. The search is stopped before, for it
        // reads the lock state while it tries the keys, which the change waits for.
        let status = self.reading.while_inbox_stays(|| {
            self.stop_inbox_engine();
            let mut guard = self.lock.state.write().expect("lock-state RwLock poisoned");
            self.set_lock_state(&mut guard, LockState::Locked);
            self.status_of(&guard)
        });
        // With the generation counted up, nothing is held any more by whoever took it
        // before. An open that was announced and had not taken it yet is not one of them.
        // Cancelled first, it sees that it is not wanted, or has its item in place to be
        // closed here. Those that run have the keys of an identity, and end with this too.
        self.downloads.cancel_opens();
        self.opened.close_all();
        self.candidate_registry.revoke_all();
        self.forget_archive();
        // What follows the balance and the records in Sent has the key of a gateway, and
        // so has what asks about them once. No reader starts any more: a key is had only
        // for the generation before it. A publication that is on its way keeps the key it was begun with, for it goes on.
        std::mem::take(&mut *self.asking()).cancel();
        self.stop_balance_stream();
        self.stop_all_lifecycle_trackers();
        self.provider_manager.forget_keys();
        status
    }

    /// Tell the window through `tell` what is over with a lock, unless the vault was locked
    /// since `generation`. The window hears of the next lock after it.
    pub(super) fn announce_while_open(&self, generation: u64, tell: impl FnOnce()) {
        let _order = self.announcing();
        if self.is_open_since(generation) {
            tell();
        }
    }

    fn announcing(&self) -> MutexGuard<'_, ()> {
        self.lock
            .announcements
            .lock()
            .expect("lock-announcements Mutex poisoned")
    }

    /// Tell the window the current lock state.
    ///
    /// The state is read here and not taken from the caller: by the time an
    /// operation gets to announce its own outcome, a lock may have followed it.
    pub fn announce_lock_state<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        let _order = self.announcing();
        let status = self.status();
        if !status.unlocked {
            // The engine was stopped by the lock, perhaps in the middle of its work.
            let _ = InboxScanChanged(InboxScanStatusDto::idle()).emit(app);
        } else {
            // It may be another vault than before. The messages of an identity that it does
            // not have are gone.
            let _ = InboxChanged {}.emit(app);
        }
        let _ = LockStateChanged(status).emit(app);
    }
}

impl crate::publish::SigningProvider for AppState {
    fn can_sign(&self, public_key: &[u8]) -> Result<(), IpcError> {
        self.with_signer(public_key, |_| Ok(()))
    }

    fn sign(&self, public_key: &[u8], sig_structure_bytes: &[u8]) -> Result<Vec<u8>, IpcError> {
        self.with_signer(public_key, |signer| {
            let signature = signer.sign(sig_structure_bytes);
            signature.map_err(|_| IpcError::internal())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloads::DownloadPurpose;
    use crate::publish::SigningProvider as _;
    use crate::state::testing::{app_state as state, unlock, unlocked_session};
    use tempfile::TempDir;

    /// Open the vault of [`unlock`].
    fn open(vault: &VaultManager) -> Result<UnlockedSession, VaultError> {
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        vault.unlock_passphrase(&passphrase)
    }

    #[test]
    fn starts_locked() {
        let (_dir, s) = state();
        assert!(!s.is_unlocked());
        let status = s.status();
        assert_eq!((status.identity_count, status.mode), (0, None));
        assert_eq!((status.changes, status.locks), (0, 0));
    }

    #[test]
    fn a_session_goes_live_only_when_the_last_one_is_over() {
        let (_dir, s) = state();
        let (first, second) = (unlocked_session(&s), unlocked_session(&state().1));
        assert!(s.try_install_session(first, 0).1);
        std::thread::scope(|threads| {
            // The lock has something left to end.
            let held = s.asking();
            let lock = threads.spawn(|| s.lock_session());
            while s.is_unlocked() {
                std::thread::yield_now();
            }
            let unlock = threads.spawn(|| s.try_install_session(second, 1).1);
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(!s.is_unlocked());
            drop(held);
            assert!(!lock.join().unwrap().unlocked);
            assert!(unlock.join().unwrap());
        });
        assert!(s.is_unlocked());
        assert!(!s.asking_token().is_cancelled());
    }

    #[test]
    fn of_two_statuses_the_one_with_more_changes_is_the_later() {
        let (_dir, s) = state();
        let mut seen = vec![s.status()];
        unlock(&s);
        seen.push(s.status());
        s.change_vault(|vault, session| vault.generate_identity(session, "a".to_string()))
            .unwrap();
        seen.push(s.status());
        seen.push(s.lock_session());
        // Locked again, which ends whatever was typed since.
        seen.push(s.lock_session());
        assert!(seen.is_sorted_by(|a, b| a.changes < b.changes));
        let locks: Vec<_> = seen.iter().map(|status| status.locks).collect();
        assert_eq!(locks, [0, 0, 0, 1, 2]);
    }

    /// The window asks this of every command, on its own thread.
    #[test]
    fn whether_the_vault_is_open_is_said_without_waiting() {
        let (_dir, s) = state();
        unlock(&s);
        let _changing = s.lock.state.write().unwrap();
        assert!(s.is_unlocked());
    }

    /// A folder that cannot be opened cannot be told to reach the disk.
    #[cfg(unix)]
    #[test]
    fn the_status_says_that_a_change_is_not_confirmed_until_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, s) = state();
        unlock(&s);
        assert!(s.status().is_lasting);
        let allow = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };

        allow(0o300);
        let changed =
            s.change_vault(|vault, session| vault.generate_identity(session, "a".to_string()));
        allow(0o700);
        // It is made all the same.
        changed.unwrap();
        let status = s.status();
        assert!(status.identity_count == 1 && !status.is_lasting);

        s.change_vault(|vault, session| vault.keep(session).map(|session| (session, ())))
            .unwrap();
        let status = s.status();
        assert!(status.identity_count == 1 && status.is_lasting);
    }

    #[test]
    fn a_lock_does_not_wait_for_a_change_of_the_vault() {
        let (_dir, s) = state();
        unlock(&s);
        let changed = s.change_vault(|vault, session| {
            // On this very thread: if it waited, it would wait for ever.
            assert!(!s.lock_session().unlocked);
            vault.generate_identity(session, "a".to_string())
        });
        changed.unwrap();
        // The change is written, the vault stays locked, and whoever has asked for its
        // status meanwhile knows to ask again.
        assert!(!s.is_unlocked());
        assert!(s.status().changes > 2);
        assert_eq!(s.identity_projections().unwrap().len(), 1);
    }

    #[test]
    fn an_unlock_of_a_vault_that_was_set_aside_comes_to_nothing() {
        let (_dir, s) = state();
        unlock(&s);
        s.lock_session();
        let opened = s.go_live(s.unlock_generation(), |vault| {
            let session = open(vault);
            if s.vault().look().is_ok() {
                s.set_vault_aside().unwrap();
            }
            session
        });
        assert_eq!(opened, Err(VaultError::NoVault));
        assert!(!s.is_unlocked());
    }

    /// A lock does not wait for a change of the vault, so an unlock right after it may
    /// read the file that the change is about to replace.
    #[test]
    fn an_unlock_gets_the_vault_that_a_change_has_written_meanwhile() {
        let (_dir, s) = state();
        unlock(&s);
        let (before, _) = s.session().unwrap();
        s.lock_session();
        let locked = s.status();
        let opened = s.go_live(s.unlock_generation(), |vault| {
            let session = open(vault);
            if vault.is_latest(&before) {
                vault.generate_identity(&before, "a".to_string()).unwrap();
            }
            session
        });
        assert_eq!(opened, Ok(true));
        assert_eq!(s.status().identity_count, 1);
        assert!(s.status().changes > locked.changes);
        s.change_vault(|vault, session| vault.generate_identity(session, "b".to_string()))
            .unwrap();
    }

    #[test]
    fn install_guard_refuses_when_already_unlocked() {
        let (_dir, s) = state();
        let gen = s.unlock_generation();
        let session = unlocked_session(&s);
        let (_, installed) = s.try_install_session(session, gen);
        assert!(installed);
        assert!(s.is_unlocked());

        // A second install over an unlocked state is refused (the stale session
        // drops).
        let (_dir2, s2) = state();
        let other = unlocked_session(&s2);
        let (_, installed2) = s.try_install_session(other, s.unlock_generation());
        assert!(!installed2, "must not install over an unlocked state");
    }

    #[test]
    fn abandoned_kdf_cannot_resurrect_a_locked_session() {
        // Model the abandoned-KDF race: an unlock captures the generation, a lock
        // arrives mid-KDF (bumping the generation while the state stays Locked),
        // then the stale KDF result returns and tries to install. The install
        // guard must drop the stale session and keep the state Locked.
        let (_dir, s) = state();
        let captured = s.unlock_generation();

        // The unlock's KDF is "in flight"; meanwhile a lock fires.
        let status = s.lock_session();
        assert!(!status.unlocked);
        assert!(!s.is_unlocked());

        // The stale KDF result now returns and tries to install under the OLD
        // generation. It must be refused even though the state is Locked. (The
        // session is built from an independent state so the vault-create helper
        // does not collide with `s`'s own vault file.)
        let stale = unlocked_session(&state().1);
        let (status, installed) = s.try_install_session(stale, captured);
        assert!(
            !installed,
            "a session built under a pre-lock generation must not install"
        );
        assert!(!status.unlocked);
        assert!(
            !s.is_unlocked(),
            "the state must stay Locked after the bump"
        );

        // A fresh unlock (capturing the new generation) installs normally.
        let fresh_gen = s.unlock_generation();
        let fresh = unlocked_session(&state().1);
        let (_, installed) = s.try_install_session(fresh, fresh_gen);
        assert!(
            installed,
            "a fresh unlock with the current generation installs"
        );
        assert!(s.is_unlocked());
    }

    #[test]
    fn a_session_that_goes_live_brings_the_mirror_up_to_the_vault() {
        let (_dir, s) = state();
        unlock(&s);
        let added = s
            .change_vault(|vault, session| vault.generate_identity(session, "a".to_string()))
            .unwrap();
        let mirrored = || -> Vec<String> {
            let conn = s.db().get().unwrap();
            let mut rows = conn.prepare("SELECT id FROM identity_meta").unwrap();
            let ids = rows.query_map([], |row| row.get(0)).unwrap();
            ids.map(Result::unwrap).collect()
        };
        assert_eq!(mirrored(), [added.identity_id.as_str()]);

        s.lock_session();
        s.db()
            .get()
            .unwrap()
            .execute("DELETE FROM identity_meta", [])
            .unwrap();
        assert_eq!(s.go_live(s.unlock_generation(), open), Ok(true));
        assert!(s.is_unlocked());
        assert_eq!(mirrored(), [added.identity_id.as_str()]);
    }

    #[test]
    fn the_identities_are_the_same_whether_the_vault_is_open_or_not() {
        let (dir, s) = state();
        assert!(s.identity_projections().unwrap().is_empty());
        unlock(&s);
        for label in ["a", "b", "c"] {
            s.change_vault(|vault, session| vault.generate_identity(session, label.to_string()))
                .unwrap();
        }
        let open = s.identity_projections().unwrap();
        assert_eq!(open.len(), 3);
        s.lock_session();
        assert_eq!(s.identity_projections().unwrap(), open);

        std::fs::write(crate::vault::format::vault_path(dir.path()), b"{}").unwrap();
        assert_eq!(s.identity_projections(), Err(VaultError::VaultCorrupt));
    }

    #[test]
    fn only_a_locked_vault_can_be_set_aside() {
        let (dir, s) = state();
        assert_eq!(s.set_vault_aside(), Err(VaultError::NoVault));
        unlock(&s);
        assert_eq!(s.set_vault_aside(), Err(VaultError::VaultExists));
        assert!(crate::vault::format::vault_path(dir.path()).exists());
        s.lock_session();
        assert_eq!(s.set_vault_aside(), Ok(()));
        assert!(!crate::vault::format::vault_path(dir.path()).exists());
        // There is room for another one now.
        unlock(&s);
    }

    #[test]
    fn a_vault_change_needs_an_unlocked_vault() {
        let (_dir, s) = state();
        let err = s
            .change_vault(|vault, session| vault.generate_identity(session, "a".to_string()))
            .expect_err("locked");
        assert_eq!(err.code, IpcErrorCode::Locked);
    }

    #[test]
    fn vault_changes_made_at_once_are_all_kept() {
        // Each change writes the whole vault from the session it started with, so
        // two that started from the same one would lose the first one's identity.
        let (_dir, s) = state();
        unlock(&s);
        std::thread::scope(|scope| {
            for i in 0..6 {
                let s = &s;
                scope.spawn(move || {
                    s.change_vault(|vault, session| {
                        vault.generate_identity(session, format!("identity {i}"))
                    })
                    .expect("every change succeeds");
                });
            }
        });
        let labels = |session: &UnlockedSession| {
            let mut labels: Vec<String> = session
                .labeled_identities()
                .into_iter()
                .map(|(_, label)| label)
                .collect();
            labels.sort();
            labels
        };
        let expected: Vec<String> = (0..6).map(|i| format!("identity {i}")).collect();
        assert_eq!(
            s.with_session(|session| Ok(labels(session))).unwrap(),
            expected
        );
        // The file holds the same six, not only the session.
        s.lock_session();
        let pw = SecretInput::new("correct horse battery staple".to_string());
        let reopened = s.vault().unlock_passphrase(&pw).unwrap();
        assert_eq!(labels(&reopened), expected);
    }

    #[test]
    fn of_two_vaults_created_at_once_only_one_exists() {
        let (_dir, s) = state();
        let pw = SecretInput::new("correct horse battery staple".to_string());
        let outcomes: Vec<bool> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..2)
                .map(|_| {
                    scope.spawn(|| {
                        s.create_vault(UnlockMode::Passphrase, Some(&pw), s.unlock_generation())
                            .is_ok_and(|live| live)
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        assert_eq!(outcomes.iter().filter(|created| **created).count(), 1);
        assert!(s.is_unlocked());
    }

    #[test]
    fn require_unlocked_gates_on_lock_state() {
        let (_dir, s) = state();
        let err = s.require_unlocked().expect_err("locked state must reject");
        assert_eq!(err.code, IpcErrorCode::Locked);

        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        assert!(s.require_unlocked().is_ok());

        let status = s.lock_session();
        assert!(!status.unlocked);
        assert_eq!(s.require_unlocked().unwrap_err().code, IpcErrorCode::Locked);
    }

    #[test]
    fn with_recipient_keys_for_is_locked_when_locked() {
        let (_dir, s) = state();
        let err = s
            .with_recipient_keys_for("any-id", |_gen, _keys| ())
            .expect_err("a locked vault must reject");
        assert_eq!(err.code, IpcErrorCode::Locked);
    }

    #[test]
    fn with_recipient_keys_for_unknown_identity_is_no_vault() {
        let (_dir, s) = state();
        // A passphrase vault with zero identities: any id is unknown.
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        let err = s
            .with_recipient_keys_for("00000000-0000-0000-0000-000000000000", |_g, _k| ())
            .expect_err("an unknown identity must error");
        assert_eq!(err.code, IpcErrorCode::NoVault);
    }

    /// Open an item of `content` in the window of `s`, as an open begun under the
    /// unlock generation `generation` does.
    fn hold(s: &AppState, generation: u64, content: &[u8]) -> Option<String> {
        let source =
            crate::open::PreviewSource::Buffered(zeroize::Zeroizing::new(content.to_vec()));
        s.opened().hold(crate::open::opened::tests::item(
            generation,
            source,
            crate::open::detect::PreviewRender::Text,
        ))
    }

    #[test]
    fn a_lock_closes_what_is_open_and_the_handler_serves_nothing_more() {
        use tauri::http::{Request, StatusCode};

        let (_dir, s) = state();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        let generation = s.unlock_generation();
        let token = hold(&s, generation, b"plaintext-bytes").expect("held while unlocked");

        let req = Request::builder()
            .uri(format!("stream://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        let ok = crate::stream::serve_request(s.opened(), &req);
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.body(), b"plaintext-bytes");

        s.lock_session();
        assert_eq!(s.opened().count(), 0);
        let after = crate::stream::serve_request(s.opened(), &req);
        assert_eq!(after.status(), StatusCode::NOT_FOUND);
        assert!(after.body().is_empty());

        // An open that began before the lock ends after it: nothing decrypted stays.
        assert!(hold(&s, generation, b"plaintext-bytes").is_none());
        assert_eq!(s.opened().count(), 0);
    }

    #[test]
    fn a_new_page_begins_with_nothing_open_and_nothing_downloading() {
        let (_dir, s) = state();
        hold(&s, s.unlock_generation(), b"shown by the old page").unwrap();
        let open = s.downloads().begin("open", DownloadPurpose::Open).unwrap();
        let verify = s
            .downloads()
            .begin("verify", DownloadPurpose::Verify)
            .unwrap();

        s.forget_page();
        assert_eq!(s.opened().count(), 0);
        assert!(open.cancel_token().is_cancelled());
        assert!(verify.cancel_token().is_cancelled());
    }

    #[test]
    fn a_lock_stops_the_downloads_that_were_to_open_an_item() {
        let (_dir, s) = state();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        let open = s.downloads().begin("open", DownloadPurpose::Open).unwrap();
        let verify = s
            .downloads()
            .begin("verify", DownloadPurpose::Verify)
            .unwrap();

        s.lock_session();
        assert!(open.cancel_token().is_cancelled());
        assert!(!verify.cancel_token().is_cancelled());
    }

    /// Build an unlocked session with exactly one generated identity, returning the
    /// installed state and the new identity's id.
    fn state_with_one_identity() -> (TempDir, AppState, String) {
        let (dir, s) = state();
        let session = unlocked_session(&s);
        let (session, projection) = s
            .vault()
            .generate_identity(&session, "signer".to_string())
            .expect("generate identity");
        // Reconcile the public `identity_meta` mirror from the session's
        // projections, exactly as the generate-identity command does, so the
        // signer's public key has a row to compare against.
        {
            let conn = s.db().get().unwrap();
            let projections = session.projections().unwrap();
            crate::db::identities::reconcile(&conn, &projections).unwrap();
        }
        let (_, installed) = s.try_install_session(session, s.unlock_generation());
        assert!(installed);
        (dir, s, projection.identity_id)
    }

    #[test]
    fn a_record_is_signed_with_the_key_that_was_asked_for() {
        let (_dir, s, id) = state_with_one_identity();
        let conn = s.db().get().unwrap();
        let shown = crate::db::identities::get(&conn, &id).unwrap().unwrap();
        let key = cardanowall::hex::decode(&shown.ed25519_pub).unwrap();
        assert!(s.can_sign(&key).is_ok());
        let signature = s.sign(&key, b"the bytes").unwrap();
        let verified = |bytes: &[u8]| cardanowall::cose::ed25519_verify(&key, bytes, &signature);
        assert!(verified(b"the bytes"));
        assert!(!verified(b"other bytes"));
    }

    #[test]
    fn nobody_signs_with_a_key_that_is_not_in_an_open_vault() {
        let (_dir, s, id) = state_with_one_identity();
        let conn = s.db().get().unwrap();
        let shown = crate::db::identities::get(&conn, &id).unwrap().unwrap();
        let key = cardanowall::hex::decode(&shown.ed25519_pub).unwrap();
        for unknown in [&[7; 32][..], &[7; 31]] {
            let refused = [s.can_sign(unknown).err(), s.sign(unknown, b"x").err()];
            assert!(refused.map(|error| error.unwrap().code) == [IpcErrorCode::NoVault; 2]);
        }
        s.lock_session();
        let refused = [s.can_sign(&key).err(), s.sign(&key, b"x").err()];
        assert!(refused.map(|error| error.unwrap().code) == [IpcErrorCode::Locked; 2]);
    }
}
