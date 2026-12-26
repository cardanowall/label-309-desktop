//! Sync commands: read the engine status, trigger a manual refresh, and toggle
//! background sync.
//!
//! All three are lock-INDEPENDENT (`requires_unlock: false`) and non-sensitive:
//! they manage the reading of the public records, which runs while the vault is
//! locked. None returns secret bytes; the status is the public
//! [`SyncStatusDto`] projection.

use tauri::{AppHandle, State};

use crate::ipc::commands::with_state;
use crate::ipc::error::IpcError;
use crate::state::AppState;
use crate::sync::SyncStatusDto;

/// How far the feed of the active provider is read.
#[tauri::command]
pub fn sync_status(state: State<'_, AppState>) -> Result<SyncStatusDto, IpcError> {
    Ok(state.sync_status())
}

/// Trigger an immediate manual refresh of the running sync engine.
///
/// A no-op (still `Ok`) when no engine is running. Safe while locked.
#[tauri::command]
pub fn trigger_sync(state: State<'_, AppState>) -> Result<(), IpcError> {
    state.trigger_sync();
    Ok(())
}

/// Enable or disable background sync, persisting the preference and converging
/// the engine to match.
///
/// Enabling starts the engine for the active provider (if any); disabling stops
/// the running engine. The convergence goes through [`AppState::reconcile_sync`]
/// so it reads the authoritative state rather than racing a concurrent switch.
/// Safe while locked — the engine is lock-independent.
#[tauri::command]
pub async fn set_sync_enabled(app: AppHandle, enabled: bool) -> Result<(), IpcError> {
    with_state(&app, move |app, state| {
        state
            .set_sync_enabled(enabled)
            .map_err(|_| IpcError::internal())?;
        state.reconcile_sync(app);
        Ok(())
    })
    .await
}
