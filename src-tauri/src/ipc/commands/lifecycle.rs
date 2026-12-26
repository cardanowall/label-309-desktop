//! Lifecycle commands: version probe and lock-state control.
//!
//! These are the always-available, no-unlock-required commands. `lock` is the
//! one state transition exposed here; unlock (and everything gated behind it)
//! lives with the vault commands.

use tauri::AppHandle;

use crate::ipc::commands::with_state;
use crate::ipc::error::IpcError;
use crate::state::LockStatus;

/// Report the application's own version string.
///
/// A non-secret, side-effect-free probe that proves the typed-IPC pipe end to
/// end. It is the version a new one is compared with. Requires no unlock.
#[tauri::command]
pub fn app_version(app: AppHandle) -> Result<String, IpcError> {
    Ok(app.package_info().version.to_string())
}

/// Report the current lock status (locked/unlocked plus a non-secret summary).
///
/// Readable while locked — the UI renders its lock indicator from it — so it
/// requires no unlock. Returns only the public [`LockStatus`] projection, never
/// session material.
#[tauri::command]
pub async fn lock_status(app: AppHandle) -> Result<LockStatus, IpcError> {
    with_state(&app, move |_, state| Ok(state.status())).await
}

/// Lock the session: drop (and zeroize, once it holds real secrets) the in-memory
/// session and return to the locked state.
///
/// Always permitted — locking is never gated — and idempotent. Emits
/// [`LockStateChanged`](crate::ipc::events::LockStateChanged) so every webview updates its lock indicator immediately.
#[tauri::command]
pub async fn lock(app: AppHandle) -> Result<LockStatus, IpcError> {
    with_state(&app, move |app, state| {
        let status = state.lock_session();
        // Best-effort notification; a failed emit must not fail the lock itself
        // (the state has already transitioned, which is the security-relevant part).
        state.announce_lock_state(app);
        Ok(status)
    })
    .await
}
