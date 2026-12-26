//! Copying what only the core can copy as it has to be.

use tauri::AppHandle;

use super::off_main;
use crate::clipboard;
use crate::ipc::error::IpcError;
use crate::secret::SecretInput;

/// Copy a seed that the window shows. It is marked as a secret, which is to get into no history
/// of the clipboard and to no other device.
///
/// # Errors
///
/// An internal error if the system does not take it.
#[tauri::command]
pub async fn copy_seed(app: AppHandle, seed: SecretInput) -> Result<(), IpcError> {
    off_main(&app, move |_| {
        clipboard::copy_secret(seed.expose()).map_err(|_| IpcError::internal())
    })
    .await
}
