//! The commands about new versions of the app (see [`crate::updates`]).
//!
//! They work before the app's data is open, and on the recovery screen, where a newer
//! version may be what helps. What becomes of a command is told by
//! [`UpdateStatusChanged`](crate::ipc::events::UpdateStatusChanged) as it happens, whichever
//! screen asked.

use tauri::AppHandle;

use crate::ipc::commands::off_main;
use crate::ipc::error::IpcError;
use crate::settings::UpdateChannel;
use crate::updates::{self, After, UpdateStatus};

/// The page with all versions, for a copy of the app that does not replace itself.
const RELEASES_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");

/// What is known of new versions. Asks nobody.
#[tauri::command]
pub fn update_status(app: AppHandle) -> Result<UpdateStatus, IpcError> {
    Ok(updates::status(&app))
}

/// Ask for new versions now.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<(), IpcError> {
    updates::check(&app).await;
    Ok(())
}

/// Download the version that was found, and check that it is genuine.
#[tauri::command]
pub async fn update_download(app: AppHandle) -> Result<(), IpcError> {
    updates::download(&app).await;
    Ok(())
}

/// Put the version that was downloaded in the place of this one and restart the app.
/// Refused while something is being published or saved.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), IpcError> {
    off_main(&app, |app| {
        match updates::install(app) {
            After::GoOn => {}
            After::Restart => app.request_restart(),
            After::Exit => app.exit(0),
        }
        Ok(())
    })
    .await
}

/// Choose which new versions the user takes, and ask for them.
#[tauri::command]
pub async fn set_update_channel(app: AppHandle, channel: UpdateChannel) -> Result<(), IpcError> {
    off_main(&app, move |app| {
        updates::choose_channel(app, channel).map_err(|_| IpcError::internal())
    })
    .await
}

/// Choose whether the app asks for new versions by itself.
#[tauri::command]
pub async fn set_updates_automatically(
    app: AppHandle,
    automatically: bool,
) -> Result<(), IpcError> {
    off_main(&app, move |app| {
        updates::set_automatic(app, automatically).map_err(|_| IpcError::internal())
    })
    .await
}

/// Open the page with all versions of the app in the browser.
#[tauri::command]
pub fn open_releases_page(app: AppHandle) -> Result<(), IpcError> {
    crate::menu::open_external(&app, RELEASES_URL);
    Ok(())
}
