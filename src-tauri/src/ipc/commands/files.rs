//! How the window gets hold of files: the user chooses them in the dialog of the system or
//! drops them on the window, and the core tells the window a number for each
//! ([`ChosenFiles`](crate::files::ChosenFiles)). The bytes stay in the core.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _, PhysicalPosition, Runtime};
use tauri_specta::Event as _;

use crate::dialogs;
use crate::files::{self, ChosenFileDto, FileHashes, FileId, NotRead};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::{FilesDropped, FilesNotTaken};
use crate::state::AppState;
use crate::worker::CancellationToken;

/// Both hashes of a file, and its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HashFileDto {
    /// The SHA-256 (hex).
    pub sha256_hex: String,
    /// The BLAKE2b-256 (hex).
    pub blake2b256_hex: String,
    /// The size in bytes, as a decimal number: a large one is not exact in JavaScript.
    pub size: String,
}

/// Let the user choose files in the dialog of the system. None, if they close it.
///
/// Public: it answers with names and numbers, and the window has no dialog of its own.
#[tauri::command]
pub async fn pick_files(app: AppHandle) -> Result<Vec<ChosenFileDto>, IpcError> {
    super::with_state(&app, |app, state| {
        Ok(admit(app, state, &dialogs::choose_files(app)))
    })
    .await
}

/// Take on files the user chose, and tell the window if there are some that cannot be.
fn admit<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    paths: &[PathBuf],
) -> Vec<ChosenFileDto> {
    let mut files = Vec::with_capacity(paths.len());
    let mut not_taken = Vec::new();
    for path in paths {
        match state.files().admit(path) {
            Some(file) => files.push(file),
            None => not_taken.push(path),
        }
    }
    if let Some(first) = not_taken.first() {
        let name = first.file_name().unwrap_or(first.as_os_str());
        let _ = FilesNotTaken {
            name: name.to_string_lossy().into_owned(),
            count: u32::try_from(not_taken.len()).unwrap_or(u32::MAX),
        }
        .emit(app);
    }
    files
}

/// The user dropped files on the window: take them on, and tell the window which files
/// these are and where they fell.
pub(crate) fn dropped<R: Runtime>(
    app: &AppHandle<R>,
    paths: &[PathBuf],
    position: PhysicalPosition<f64>,
) {
    // Without the app's data there is nothing to drop them on yet.
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let files = admit(app, &state, paths);
    if !files.is_empty() {
        let PhysicalPosition { x, y } = position.cast::<i32>();
        let _ = FilesDropped { files, x, y }.emit(app);
    }
}

/// Hash a file the user chose.
///
/// Public: the hashes of a file are what is published of it.
///
/// # Errors
///
/// [`IpcErrorCode::FileUnavailable`] when it cannot be read to its end, and
/// [`IpcErrorCode::FileChanged`] when it is written to meanwhile.
#[tauri::command]
pub async fn hash_file(app: AppHandle, file: FileId) -> Result<HashFileDto, IpcError> {
    let FileHashes {
        sha256,
        blake2b256,
        size,
    } = hash_chosen(&app, file).await?;
    Ok(HashFileDto {
        sha256_hex: cardanowall::hex::encode(&sha256),
        blake2b256_hex: cardanowall::hex::encode(&blake2b256),
        size: size.to_string(),
    })
}

/// Hash a file the user chose, whatever its size.
async fn hash_chosen(app: &AppHandle, file: FileId) -> Result<FileHashes, IpcError> {
    let state = app.state::<AppState>();
    let reading = state.files().read(file).ok_or_else(unavailable)?;
    let path = reading.path.clone();
    let content = state
        .worker()
        .run(CancellationToken::new(), move |job| {
            files::hash(&path, |_| !job.is_cancelled())
        })
        .await
        .map_err(|_| IpcError::internal())?;
    state.files().was_read(&reading, content.ok());
    content.map_err(|error| match error {
        NotRead::Changed => IpcError::new(
            IpcErrorCode::FileChanged,
            "The file was changed while it was read.",
        ),
        NotRead::Unreadable | NotRead::Cancelled => unavailable(),
    })
}

pub(super) fn unavailable() -> IpcError {
    IpcError::new(
        IpcErrorCode::FileUnavailable,
        "The file is not there, or cannot be read.",
    )
}
