//! Asking the user where a file goes, for every command that writes one.
//!
//! The path comes from the save dialog of the system and never from the window. The
//! dialog belongs to the user, though, and opens anywhere, also where the app keeps the
//! vault and the database.

use std::path::Path;

use tauri::AppHandle;

use super::with_state;
use crate::dialogs::{self, FileKind};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::saves::Destination;
use crate::state::AppState;

/// Let the user choose where to save a file, `file_name` unless they change it. `kind` is
/// the type the dialog offers: how it is called there, and the ending of its files.
///
/// `None` if the user closed the dialog.
///
/// # Errors
///
/// [`IpcErrorCode::SaveFailed`] for a place in the app's own folders.
pub(super) async fn choose_path(
    app: &AppHandle,
    file_name: String,
    kind: Option<FileKind>,
) -> Result<Option<Destination>, IpcError> {
    // Not on the thread of the window: it draws the dialog that this waits for.
    with_state(app, move |app, state| {
        let Some(path) = dialogs::choose_place(app, file_name, kind.as_ref()) else {
            return Ok(None);
        };
        refuse_own_folders(state, &path)?;
        Ok(Some(Destination::chosen(path)))
    })
    .await
}

fn refuse_own_folders(state: &AppState, path: &Path) -> Result<(), IpcError> {
    if state.folder().holds(path) {
        return Err(IpcError::new(
            IpcErrorCode::SaveFailed,
            "This folder is the app's own, and no place for other files.",
        ));
    }
    Ok(())
}
