//! What the window tells the menu of the app.

use tauri::AppHandle;

use super::off_main;
use crate::ipc::error::IpcError;
use crate::menu;

/// Whether the window shows an open file, which the menu can save and close.
#[tauri::command]
pub async fn set_has_open_file(app: AppHandle, has: bool) -> Result<(), IpcError> {
    off_main(&app, move |app| {
        menu::set_has_open_file(app, has);
        Ok(())
    })
    .await
}
