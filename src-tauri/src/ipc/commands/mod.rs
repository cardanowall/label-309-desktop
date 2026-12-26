//! The command implementations, grouped by domain.
//!
//! Each command is a `#[tauri::command]` function returning
//! `Result<T, IpcError>` where `T` is a public DTO. The catalogue in the parent
//! module ([`crate::ipc`]) enumerates every one of these with its lock-state and
//! sensitive-operation metadata, and a test asserts the two stay in lockstep.

// `collect_commands!` references each command at its defining path (e.g.
// `commands::lifecycle::app_version`) so the macro-generated helper items the
// `#[tauri::command]` attribute emits alongside the function are in scope.
// Re-exporting the functions would not carry those helpers, so the modules are
// public and the commands are referenced through them directly.
pub mod archive;
pub mod certificate;
pub mod clipboard;
pub mod compose;
pub mod contacts;
pub mod drafts;
pub mod explorer;
pub mod export;
pub mod files;
pub mod identity;
pub mod inbox;
pub mod lifecycle;
pub mod menu;
pub mod open;
pub mod provider;
pub mod publish;
pub mod record_detail;
mod saving;
pub mod sent;
pub mod settings;
pub mod startup;
pub mod supersede;
pub mod sync;
pub mod updates;
pub mod vault;
pub mod verify;

use tauri::{AppHandle, Manager as _};

use crate::db::feeds::Shown;
use crate::ipc::error::IpcError;
use crate::state::AppState;

/// Do the work of a command where it may wait: for the disk, for another writer of the
/// database, for the system's keychain, for a lock.
///
/// A command that is a plain function runs on the thread that draws the window, and an
/// `async` one that waits holds up the others of its kind. So whatever touches the
/// app's data goes through here or through the worker pool.
///
/// Two commands sent at once may end in either order. Where the order matters, the
/// window sends the second after the first has ended.
async fn off_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&AppHandle) -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || work(&app))
        .await
        .map_err(|_| IpcError::internal())?
}

/// [`off_main`], with the state of the app.
async fn with_state<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&AppHandle, &AppState) -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    off_main(app, move |app| {
        // It is not there until the app's data is open.
        let state = app.try_state::<AppState>().ok_or_else(IpcError::internal)?;
        work(app, &state)
    })
    .await
}

/// What the lists show now.
fn shown(conn: &rusqlite::Connection) -> Result<Shown, IpcError> {
    crate::provider::shown(conn).map_err(|_| IpcError::internal())
}
