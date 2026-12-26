//! Vault commands: what there is, creating and opening it, changing its protection,
//! and the two ways out when it does not open.
//!
//! Passphrases arrive as [`SecretInput`], which is not `Serialize`, so no command can
//! echo one back. Everything returned is public. Whatever reads the vault file, the
//! keychain, or derives a key runs off the window's thread, and so does all that an
//! unlock sets going.

use serde::Serialize;
use specta::Type;
use tauri::AppHandle;

use super::with_state;
use crate::ipc::enforce::confirm_sensitive;
use crate::ipc::error::IpcError;
use crate::native_i18n::SensitiveActionKind;
use crate::secret::SecretInput;
use crate::state::{AppState, LockStatus};
use crate::vault::errors::VaultError;
use crate::vault::protection::UnlockMode;
use crate::vault::session::UnlockedSession;
use crate::vault::{Doubt, VaultManager};

/// Tell the window that the vault is open, and set everything going that needs it.
///
/// `is_live` is whether the session became the live one. If a lock was faster, there is
/// nothing to set going, and nothing here touches a key.
///
/// Returns the status after all this, and not the one the session was installed with,
/// since a lock may have followed it.
pub(super) fn set_going(state: &AppState, app: &AppHandle, is_live: bool) -> LockStatus {
    // First of all, for what follows may wait for the system's keychain, and that for the
    // user.
    state.announce_lock_state(app);
    if is_live {
        // Mail that came while the vault was locked is here and not opened yet.
        state.reconcile_inbox(app);
        use_gateways(state, app);
    }
    state.status()
}

/// Set everything going that needs the key of a gateway.
fn use_gateways(state: &AppState, app: &AppHandle) {
    // A gateway that lets nobody read without a key could not be read until now.
    state.trigger_sync();
    // A gateway that owes an answer comes before the records its answer may bring to
    // Sent.
    crate::publish::control::ask_about_all(app, state, true);
    state.reconcile_lifecycle_trackers(app);
    // The stream brings the balance too, and one read is there sooner.
    state.kick_balance_read(app);
    state.reconcile_balance_stream(app);
}

/// Open the vault through `open`, make the session the live one, and set everything
/// going that needs it.
///
/// `locks` is how often the vault had been locked, as far as the window knew, when the
/// user asked for this. If it was locked since, the later word counts, and the vault stays
/// as it is: whichever of the two commands gets its thread first.
fn go_live(
    app: &AppHandle,
    state: &AppState,
    locks: u32,
    open: impl Fn(&VaultManager) -> Result<UnlockedSession, VaultError>,
) -> Result<LockStatus, IpcError> {
    let is_live = state.go_live(locks.into(), open)?;
    Ok(set_going(state, app, is_live))
}

/// Why a vault that is there cannot be opened, in whatever way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum VaultProblem {
    /// The file is not as this app wrote it.
    Damaged,
    /// A newer version of the app wrote it.
    NewerFormat,
    /// The disk does not give it now.
    Unreadable,
}

/// What there is to create or to unlock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VaultStatusDto {
    /// Whether there is a vault file, in whatever state.
    pub exists: bool,
    /// What opens it. While the vault is locked nothing vouches for this: an unlock may
    /// find otherwise.
    pub mode: Option<UnlockMode>,
    /// Whether it is open.
    pub unlocked: bool,
    /// How many identities are in it, the archived ones too.
    pub identity_count: u32,
    /// What is wrong with the file, if anything is.
    pub problem: Option<VaultProblem>,
    /// As in [`LockStatus`]: of two answers the one with more changes is the later one.
    pub changes: u32,
}

impl VaultStatusDto {
    fn of(state: &AppState) -> Self {
        let status = state.status();
        if status.unlocked {
            // The file is not asked: the open vault is what counts, and writes the file
            // again with the next change.
            return Self {
                exists: true,
                mode: status.mode,
                unlocked: true,
                identity_count: status.identity_count,
                problem: None,
                changes: status.changes,
            };
        }
        let locked = |exists, problem| Self {
            exists,
            mode: None,
            unlocked: false,
            identity_count: 0,
            problem,
            // Counted before the file was read: what changes meanwhile has a later answer.
            changes: status.changes,
        };
        match state.vault().look() {
            Ok(vault) => Self {
                mode: Some(vault.mode),
                identity_count: vault.identities.len() as u32,
                ..locked(true, None)
            },
            Err(VaultError::NoVault) => locked(false, None),
            Err(VaultError::NewerFormat) => locked(true, Some(VaultProblem::NewerFormat)),
            Err(VaultError::Io) => locked(true, Some(VaultProblem::Unreadable)),
            Err(_) => locked(true, Some(VaultProblem::Damaged)),
        }
    }
}

/// Say whether there is a vault, what opens it, and whether it is open.
///
/// Requires no unlock.
#[tauri::command]
pub async fn vault_status(app: AppHandle) -> Result<VaultStatusDto, IpcError> {
    with_state(&app, |_, state| Ok(VaultStatusDto::of(state))).await
}

/// Create an empty vault with this protection and open it.
///
/// Refuses if there is one already, whatever state it is in. `passphrase` is needed for
/// the modes that take one, and ignored for the other. It is not opened if it was locked
/// more than `locks` times by then: that is [`LockStatus::locks`] when the user asked.
#[tauri::command]
pub async fn create_vault(
    app: AppHandle,
    mode: UnlockMode,
    passphrase: Option<SecretInput>,
    locks: u32,
) -> Result<LockStatus, IpcError> {
    with_state(&app, move |app, state| {
        if mode.has_keychain() {
            state.keychain().ask_again();
        }
        let is_live = state.create_vault(mode, passphrase.as_ref(), locks.into())?;
        Ok(set_going(state, app, is_live))
    })
    .await
}

/// Open the vault with its passphrase, unless it was locked more than `locks` times by then:
/// that is [`LockStatus::locks`] when the user asked.
#[tauri::command]
pub async fn unlock_passphrase(
    app: AppHandle,
    passphrase: SecretInput,
    locks: u32,
) -> Result<LockStatus, IpcError> {
    with_state(&app, move |app, state| {
        go_live(app, state, locks, |vault| {
            vault.unlock_passphrase(&passphrase)
        })
    })
    .await
}

/// Open the vault with the key in the system's keychain. `locks` is as in
/// [`unlock_passphrase`].
#[tauri::command]
pub async fn unlock_keychain(app: AppHandle, locks: u32) -> Result<LockStatus, IpcError> {
    with_state(&app, move |app, state| {
        state.keychain().ask_again();
        go_live(app, state, locks, VaultManager::unlock_keychain)
    })
    .await
}

/// Open the vault at startup if that takes nothing from the user, and say whether it is
/// open. Does nothing once the vault was locked or moved away: a page that is loaded again
/// must not undo what the user did.
///
/// Never an error: where the keychain does not open the vault, the window asks for the
/// status and shows the way to unlock, and trying there tells what is the matter.
#[tauri::command]
pub async fn auto_unlock(app: AppHandle) -> Result<LockStatus, IpcError> {
    with_state(&app, |app, state| {
        let status = state.status();
        let may_open = !status.unlocked && status.locks == 0;
        if may_open && state.vault().look().is_ok_and(|v| v.mode.has_keychain()) {
            if let Err(err) = go_live(app, state, 0, VaultManager::unlock_keychain) {
                eprintln!("the vault did not open by itself: {}", err.code.as_str());
            }
        }
        Ok(state.status())
    })
    .await
}

/// Whether a gateway cannot be used because the system's keychain does not let the app have
/// its key. The window hears of every change of that with
/// [`KeysWithheldChanged`](crate::ipc::events::KeysWithheldChanged).
#[tauri::command]
pub async fn keys_withheld(app: AppHandle) -> Result<bool, IpcError> {
    with_state(&app, |_, state| {
        Ok(state.provider_manager().keys_are_withheld())
    })
    .await
}

/// Ask for the system's keychain once more, and have everything go on that waits for a key in
/// it. Answers after the user has: whether the app may use the keys is known by then.
#[tauri::command]
pub async fn ask_keychain_again(app: AppHandle) -> Result<(), IpcError> {
    with_state(&app, |app, state| {
        state.keychain().ask_again();
        if state.is_unlocked() {
            // Whether the vault is the latest may have been left open, too. What is wrong with
            // the file is told with the next change of it.
            let _ = state.keep_vault();
            state.announce_lock_state(app);
        }
        if state.is_unlocked() {
            state.look_for_keys();
            use_gateways(state, app);
        }
        Ok(())
    })
    .await
}

/// Change what opens the vault: the way, the passphrase, or both.
///
/// `current_passphrase` is needed if the vault has one now. Without `new_passphrase` it
/// stays the passphrase, if the new mode takes one. Requires an unlocked vault and native
/// confirmation.
#[tauri::command]
pub async fn change_vault_protection(
    app: AppHandle,
    mode: UnlockMode,
    current_passphrase: Option<SecretInput>,
    new_passphrase: Option<SecretInput>,
) -> Result<LockStatus, IpcError> {
    confirm_sensitive(&app, SensitiveActionKind::ChangeVaultProtection).await?;
    with_state(&app, move |app, state| {
        state.require_unlocked()?;
        // Also to take the key of this device out of it.
        let before = state.status().mode;
        if mode.has_keychain() || before.is_some_and(UnlockMode::has_keychain) {
            state.keychain().ask_again();
        }
        let locks = state.vault().new_locks(mode)?;
        state.change_vault(|vault, session| {
            let (current, new) = (current_passphrase.as_ref(), new_passphrase.as_ref());
            let session = vault.change_protection(session, &locks, current, new)?;
            Ok::<_, IpcError>((session, ()))
        })?;
        state.announce_lock_state(app);
        Ok(state.status())
    })
    .await
}

/// Try again to have the disk confirm the last change of the vault, which the returned
/// status tells of. Changes nothing in the vault, and requires that it is open.
#[tauri::command]
pub async fn settle_vault(app: AppHandle) -> Result<LockStatus, IpcError> {
    with_state(&app, |app, state| {
        state.keep_vault()?;
        state.announce_lock_state(app);
        Ok(state.status())
    })
    .await
}

/// Let the vault open that the last unlock refused, because it is older than the one last
/// used on this device or because that cannot be told. Opens nothing itself, and lets
/// only that very file open, once.
///
/// Requires no unlock: it is the way to one. Native confirmation, because identities
/// added since would be missing.
#[tauri::command]
pub async fn accept_refused_vault(app: AppHandle) -> Result<(), IpcError> {
    let refused = with_state(&app, |_, state| Ok(state.vault().refused())).await?;
    // Nothing is in the way any more.
    let Some(refused) = refused else {
        return Ok(());
    };
    let action = match refused.doubt {
        Doubt::Older => SensitiveActionKind::AcceptOlderVault,
        Doubt::Unknown => SensitiveActionKind::AcceptUnknownVault,
    };
    confirm_sensitive(&app, action).await?;
    with_state(&app, move |_, state| {
        state.vault().accept(refused);
        Ok(())
    })
    .await
}

/// Move the vault that cannot be opened aside, to make room for a new one. Nothing of it
/// is deleted.
///
/// Requires that no vault is open, and native confirmation.
#[tauri::command]
pub async fn set_vault_aside(app: AppHandle) -> Result<VaultStatusDto, IpcError> {
    confirm_sensitive(&app, SensitiveActionKind::SetVaultAside).await?;
    with_state(&app, |app, state| {
        state.set_vault_aside()?;
        // The lists of identities were of this vault.
        state.announce_lock_state(app);
        Ok(VaultStatusDto::of(state))
    })
    .await
}
