//! What the user is asked in the dialogs of the system: to confirm, and to choose files.
//!
//! The window cannot draw these itself nor answer them, which is what they are for: a
//! confirmation and a path come from the user even if the page were not to be trusted.

#[cfg(feature = "e2e")]
pub(crate) use crate::remote::{choose_file, choose_files, choose_place, confirm};
#[cfg(not(feature = "e2e"))]
pub(crate) use of_the_system::{choose_file, choose_files, choose_place, confirm};

/// A type of files, as a dialog offers it.
#[cfg_attr(feature = "e2e", expect(dead_code, reason = "a test sees no dialog"))]
pub(crate) struct FileKind {
    label: &'static str,
    ending: String,
}

impl FileKind {
    /// Files whose names end in `ending`, without the dot, and what they are called.
    pub(crate) fn new(label: &'static str, ending: impl Into<String>) -> Self {
        let ending = ending.into();
        Self { label, ending }
    }
}

#[cfg(not(feature = "e2e"))]
mod of_the_system {
    use std::path::PathBuf;

    use tauri::{AppHandle, Runtime};
    use tauri_plugin_dialog::{
        DialogExt as _, FilePath, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
    };

    use super::FileKind;
    use crate::native_i18n::ConfirmText;

    /// Whether the user confirms what `text` says. No, if the dialog ends in any other way.
    ///
    /// It is not waited for on a thread, so it may be asked from any.
    pub(crate) async fn confirm<R: Runtime>(app: &AppHandle<R>, text: &ConfirmText) -> bool {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog()
            .message(&text.message)
            .title(&text.title)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::YesNo)
            .show_with_result(move |result| {
                // Nobody waits any more if the command was given up.
                let _ = tx.send(result);
            });
        matches!(rx.await, Ok(MessageDialogResult::Yes))
    }

    /// The files the user chooses. Not for the thread of the window, which draws the
    /// dialog that this waits for; the same goes for the two below.
    pub(crate) fn choose_files<R: Runtime>(app: &AppHandle<R>) -> Vec<PathBuf> {
        let chosen = app.dialog().file().blocking_pick_files();
        chosen.into_iter().flatten().filter_map(path).collect()
    }

    /// The file of a kind that the user chooses.
    pub(crate) fn choose_file<R: Runtime>(app: &AppHandle<R>, kind: &FileKind) -> Option<PathBuf> {
        let dialog = app.dialog().file();
        let dialog = dialog.add_filter(kind.label, &[&kind.ending]);
        dialog.blocking_pick_file().and_then(path)
    }

    /// Where the user wants a file, which is called `file_name` unless they change that.
    pub(crate) fn choose_place<R: Runtime>(
        app: &AppHandle<R>,
        file_name: String,
        kind: Option<&FileKind>,
    ) -> Option<PathBuf> {
        let mut dialog = app.dialog().file().set_file_name(file_name);
        if let Some(kind) = kind {
            dialog = dialog.add_filter(kind.label, &[&kind.ending]);
        }
        dialog.blocking_save_file().and_then(path)
    }

    fn path(chosen: FilePath) -> Option<PathBuf> {
        chosen.into_path().ok()
    }
}
