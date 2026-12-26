//! The commands behind the recovery screen: what kept the app's data from
//! opening, and the ways out of it.
//!
//! They work before there is an [`AppState`](crate::state::AppState). None is
//! gated on an unlock (there is nothing to unlock yet) or on a native
//! confirmation: those that change anything move a database that cannot be opened,
//! delete nothing, and refuse to touch one that can.

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::ipc::commands::off_main;
use crate::ipc::error::IpcError;
use crate::startup::{self, Attempt, Startup, StartupStatus};

/// Report whether the app's data is open, and if not, why. The first call opens it.
#[tauri::command]
pub async fn startup_status(app: AppHandle) -> Result<StartupStatus, IpcError> {
    off_main(&app, |app| Ok(startup::status(app))).await
}

/// Try to open the app's data again, for example after another copy was closed or
/// space was freed on the disk.
#[tauri::command]
pub async fn startup_retry(app: AppHandle) -> Result<StartupStatus, IpcError> {
    off_main(&app, |app| {
        Ok(startup::open(app, Attempt::ExistingDatabase))
    })
    .await
}

/// Open the app's data with the copy of the database, moving the one that cannot be
/// opened into a dated folder beside it.
#[tauri::command]
pub async fn startup_use_copy(app: AppHandle) -> Result<StartupStatus, IpcError> {
    off_main(&app, |app| Ok(startup::open(app, Attempt::CopyIfUnusable))).await
}

/// Open the app's data with a new database, moving the one that cannot be opened
/// into a dated folder beside it. Identities are in the vault and stay.
#[tauri::command]
pub async fn startup_use_new_database(app: AppHandle) -> Result<StartupStatus, IpcError> {
    off_main(&app, |app| Ok(startup::open(app, Attempt::NewIfUnusable))).await
}

/// Open the data folder in the system's file manager.
#[tauri::command]
pub fn startup_show_data_folder(
    app: AppHandle,
    startup: State<'_, Startup>,
) -> Result<(), IpcError> {
    app.opener()
        .open_path(startup.paths().data().display().to_string(), None::<&str>)
        .map_err(|_| IpcError::internal())
}
