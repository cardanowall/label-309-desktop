//! The commands that open a record's content and save it.
//!
//! **No command here returns plaintext or key bytes.** An open downloads the
//! content, decrypts it if it is sealed, compares it with the record, and holds it
//! in the core; the window gets a token ([`OpenedItemDto`]). With the token it
//! shows the content through the `stream://` protocol, saves it to a file, and
//! closes it.
//!
//! An open and an online check may download gigabytes. Each is given an id by the
//! window before it starts, which names it in [`DownloadProgressChanged`] and in
//! [`cancel_download`].

use std::io::Write;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event as _;

use cardanowall::sealed_poe::normalize_passphrase;

use crate::db::records::RecordKey;
use crate::dialogs::FileKind;
use crate::downloads::{Download, DownloadPurpose};
use crate::ipc::commands::inbox::InboxKeyDto;
use crate::ipc::commands::saving::choose_path;
use crate::ipc::commands::{shown, with_state};
use crate::ipc::enforce::confirm_sensitive;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::{DownloadPhaseDto, DownloadProgressChanged};
use crate::native_i18n::SensitiveActionKind;
use crate::open::acquire::{open_public, open_sealed, open_with_passphrase, OpenContext};
use crate::open::detect::{FileLabel, PreviewRender};
use crate::open::network::ContentNetwork;
use crate::open::opened::OpenedItem;
use crate::open::spill::SPILL_CHUNK_BYTES;
use crate::open::{
    resolve_passphrase_item, resolve_public_item, resolve_sealed_item, OpenError, PreviewSource,
    ReadyPreview,
};
use crate::saves::{Destination, SaveError};
use crate::secret::SecretInput;
use crate::state::AppState;
use crate::watch::{Phase, Step, Watch};
use crate::worker::WorkerError;

/// How the webview should render an opened item — the wire form of
/// [`PreviewRender`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PreviewRenderDto {
    /// Raster image (`<img>`).
    Raster,
    /// SVG in a sandboxed iframe.
    Svg,
    /// HTML in a sandboxed iframe.
    Html,
    /// PDF via PDF.js.
    Pdf,
    /// Audio element.
    Audio,
    /// Video element.
    Video,
    /// Plain text in a sandboxed iframe.
    Text,
    /// JSON as text.
    Json,
    /// CSV as text.
    Csv,
    /// Too large to be shown as a whole (download only).
    TooLarge,
    /// No inline renderer (download only).
    None,
}

impl From<PreviewRender> for PreviewRenderDto {
    fn from(r: PreviewRender) -> Self {
        match r {
            PreviewRender::Raster => Self::Raster,
            PreviewRender::Svg => Self::Svg,
            PreviewRender::Html => Self::Html,
            PreviewRender::Pdf => Self::Pdf,
            PreviewRender::Audio => Self::Audio,
            PreviewRender::Video => Self::Video,
            PreviewRender::Text => Self::Text,
            PreviewRender::Json => Self::Json,
            PreviewRender::Csv => Self::Csv,
            PreviewRender::TooLarge => Self::TooLarge,
            PreviewRender::None => Self::None,
        }
    }
}

/// The honest file category — the wire form of [`FileLabel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FileLabelDto {
    /// An image.
    Image,
    /// Audio.
    Audio,
    /// Video.
    Video,
    /// A PDF.
    Pdf,
    /// A document.
    Document,
    /// A spreadsheet.
    Spreadsheet,
    /// A presentation.
    Presentation,
    /// An archive.
    Archive,
    /// A native executable (always denylisted).
    Executable,
    /// Plain text.
    Text,
    /// Structured data.
    Data,
    /// Unrecognised bytes (always denylisted).
    Unknown,
}

impl From<FileLabel> for FileLabelDto {
    fn from(l: FileLabel) -> Self {
        match l {
            FileLabel::Image => Self::Image,
            FileLabel::Audio => Self::Audio,
            FileLabel::Video => Self::Video,
            FileLabel::Pdf => Self::Pdf,
            FileLabel::Document => Self::Document,
            FileLabel::Spreadsheet => Self::Spreadsheet,
            FileLabel::Presentation => Self::Presentation,
            FileLabel::Archive => Self::Archive,
            FileLabel::Executable => Self::Executable,
            FileLabel::Text => Self::Text,
            FileLabel::Data => Self::Data,
            FileLabel::Unknown => Self::Unknown,
        }
    }
}

/// An open item: what it is, and the token it is shown, saved and closed with.
/// **Never** carries the content.
///
/// That it is open says that it was compared with every hash the record commits
/// to; content that does not match is an error, never an open item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OpenedItemDto {
    /// The token. It lives until the item is closed or the vault locks.
    pub token: String,
    /// How the webview should render the content.
    pub render: PreviewRenderDto,
    /// The honest file category for the affordance copy.
    pub label: FileLabelDto,
    /// The safe, denylist-filtered extension (with leading dot).
    pub ext: String,
    /// The canonical MIME, when the format has a stable one.
    pub mime: Option<String>,
    /// The size of the content in bytes, as a decimal string.
    pub size_bytes: String,
    /// `true` when the bytes are an executable / unrecognised shape, so the UI
    /// warns before a download.
    pub is_denylisted: bool,
}

/// The result of saving a file: the chosen file's basename and the bytes written. Never the path (which could carry sensitive context) or the
/// content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SavedDto {
    /// `true` when the file was written; `false` when the user cancelled the
    /// dialog.
    pub written: bool,
    /// The chosen file's basename (no directory), when written.
    pub path_basename: Option<String>,
    /// The number of bytes written, as a decimal string, when written.
    pub bytes_written: Option<String>,
}

impl SavedDto {
    pub(crate) fn cancelled() -> Self {
        Self {
            written: false,
            path_basename: None,
            bytes_written: None,
        }
    }
}

/// Open a file sealed to one of the user's identities.
///
/// `requires_unlock = true`: decryption needs that identity's keys. They are
/// derived for this one open under the session lock, which is released before
/// anything is downloaded. Not sensitive: nothing is written and no secret is
/// returned.
#[tauri::command]
pub async fn open_inbox_item(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    key: InboxKeyDto,
    locks: u32,
) -> Result<OpenedItemDto, IpcError> {
    let address = ItemAddress {
        record: key.record,
        item_idx: key.item_idx,
        is_public: false,
    };
    let identity_id = key.identity_id;
    open_item(
        &app,
        &state,
        &download_id,
        locks,
        address,
        resolve_sealed_item,
        move |st, item, context| {
            st.with_recipient_keys_for(&identity_id, |_, keys| open_sealed(keys, item, context))?
                .map_err(map_open_err)
        },
    )
    .await
}

/// Open a file sealed with a passphrase.
///
/// `requires_unlock = false`: the passphrase is the key, and no key of the vault is
/// touched. It arrives as a write-only [`SecretInput`], moves into the download, is
/// used for the derivation, and is wiped when the download ends.
#[tauri::command]
pub async fn open_passphrase_item(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    record: RecordKey,
    item_idx: u32,
    passphrase: SecretInput,
    locks: u32,
) -> Result<OpenedItemDto, IpcError> {
    // Nothing can have been sealed with an empty passphrase, or one longer than the
    // standard allows, so there is no need to download the file to try it.
    if normalize_passphrase(passphrase.expose()).is_err() {
        return Err(map_open_err(OpenError::PassphraseRejected));
    }
    let address = ItemAddress {
        record,
        item_idx,
        is_public: false,
    };
    open_item(
        &app,
        &state,
        &download_id,
        locks,
        address,
        resolve_passphrase_item,
        move |_, item, context| {
            open_with_passphrase(&passphrase, item, context).map_err(map_open_err)
        },
    )
    .await
}

/// Open a file that was published without encryption.
///
/// `requires_unlock = false`: no key is involved. The content is taken only if it
/// has the hash the record names, so a gateway cannot put another file in its
/// place.
#[tauri::command]
pub async fn open_public_item(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    record: RecordKey,
    item_idx: u32,
    locks: u32,
) -> Result<OpenedItemDto, IpcError> {
    let address = ItemAddress {
        record,
        item_idx,
        is_public: true,
    };
    open_item(
        &app,
        &state,
        &download_id,
        locks,
        address,
        resolve_public_item,
        move |_, item, context| open_public(item, context).map_err(map_open_err),
    )
    .await
}

/// Which item of which record an open is about.
struct ItemAddress {
    record: RecordKey,
    item_idx: u32,
    /// Whether it was published without encryption.
    is_public: bool,
}

/// The bytes of the record `key`, from the copy on this device.
pub(super) fn stored_bytes(state: &AppState, key: &RecordKey) -> Result<Vec<u8>, IpcError> {
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    let stored = crate::db::records::get_exact(&conn, shown(&conn)?, key);
    let (_, bytes) = stored
        .map_err(|_| IpcError::internal())?
        .ok_or_else(not_stored)?;
    Ok(bytes)
}

/// The refusal for a record that is not among those of the active gateway, or not any more.
pub(super) fn not_stored() -> IpcError {
    IpcError::new(
        IpcErrorCode::RecordNotStored,
        "The record is not stored on this device.",
    )
}

/// Announce the download `id`.
///
/// # Errors
///
/// `invalid-params` when the window has a download with this id already.
pub(super) fn begin_download(
    state: &AppState,
    id: &str,
    purpose: DownloadPurpose,
) -> Result<Download, IpcError> {
    state.downloads().begin(id, purpose).ok_or_else(|| {
        IpcError::new(
            IpcErrorCode::InvalidParams,
            "A download with this id is already running.",
        )
    })
}

/// Find the item in the stored record with `resolve`, run `open` on it in the
/// download queue, and hold what it opened.
///
/// `locks` is how often the vault had been locked, as far as the window knew, when the user
/// asked for this, which is the unlock generation the open belongs to. The download is
/// announced before the two are compared: a lock moves the generation first and cancels the
/// announced downloads after, so it misses none. If the vault locks or the user cancels at any moment, the open stops at
/// its next step and what it had is dropped.
async fn open_item<R, F>(
    app: &AppHandle,
    state: &AppState,
    download_id: &str,
    locks: u32,
    address: ItemAddress,
    resolve: fn(&[u8], usize) -> Result<R, OpenError>,
    open: F,
) -> Result<OpenedItemDto, IpcError>
where
    R: Send + 'static,
    F: FnOnce(&AppState, &R, &OpenContext<'_>) -> Result<ReadyPreview, IpcError> + Send + 'static,
{
    let download = begin_download(state, download_id, DownloadPurpose::Open)?;
    let generation = u64::from(locks);
    if state.unlock_generation() != generation {
        return Err(IpcError::locked());
    }
    let cancel = download.cancel_token().clone();

    let (record_app, key) = (app.clone(), address.record.clone());
    let item_idx = address.item_idx as usize;
    let resolved = state
        .worker()
        .run(cancel.clone(), move |_| {
            let body = stored_bytes(&record_app.state::<AppState>(), &key)?;
            resolve(&body, item_idx).map_err(map_open_err)
        })
        .await
        .map_err(map_worker_err)??;

    let announce = announcer(app, download_id);
    let announce_wait = announce.clone();
    let job_app = app.clone();
    let outcome = state
        .downloads()
        .run(
            &download,
            &format!("{}/{}", address.record.tx_hash, address.item_idx),
            move || announce_wait(WAITING),
            move || {
                let st = job_app.state::<AppState>();
                let may_continue =
                    || !cancel.is_cancelled() && st.unlock_generation() == generation;
                let transport = crate::web::Transport::new();
                let context = OpenContext {
                    generation,
                    cache: st.cache(),
                    scratch: st.open_scratch(),
                    network: &ContentNetwork::public(&transport),
                    watch: &Watch::new(&may_continue, &announce),
                };
                open(&st, &resolved, &context)
            },
        )
        .await;
    if state.unlock_generation() != generation {
        return Err(IpcError::locked());
    }
    let ready = outcome.map_err(map_worker_err)??;
    let opened = hold(state, address, ready)?;
    // Whoever cancelled it in the meantime was told nothing of the token.
    if download.cancel_token().is_cancelled() {
        state.opened().close(&opened.token);
        return Err(map_worker_err(WorkerError::Cancelled));
    }
    Ok(opened)
}

/// Hold an opened item for the window and describe it.
///
/// # Errors
///
/// Returns [`IpcError::locked`] if the vault locked since the open began. The
/// content is then dropped.
fn hold(
    state: &AppState,
    address: ItemAddress,
    ready: ReadyPreview,
) -> Result<OpenedItemDto, IpcError> {
    let detected = &ready.detected;
    let mut opened = OpenedItemDto {
        token: String::new(),
        render: ready.render.into(),
        label: detected.label.into(),
        ext: detected.ext.clone(),
        mime: detected.mime.clone(),
        size_bytes: ready.source.len().to_string(),
        is_denylisted: detected.is_denylisted,
    };
    // Two files saved from one record never have the same name, and each leads back
    // to the record and the item it came from.
    let file_name = format!(
        "{}-{}{}",
        address.record.tx_hash, address.item_idx, detected.ext
    );
    opened.token = state
        .opened()
        .hold(OpenedItem {
            content: ready,
            file_name,
            is_public: address.is_public,
        })
        .ok_or_else(IpcError::locked)?;
    Ok(opened)
}

/// The step of a download that has not had its turn yet.
pub(super) const WAITING: Step = Step {
    phase: Phase::Waiting,
    done: 0,
    total: None,
};

/// A function that tells the window how far the download `id` is.
pub(super) fn announcer(app: &AppHandle, id: &str) -> impl Fn(Step) + Clone + Send + 'static {
    let (app, id) = (app.clone(), id.to_string());
    move |step| {
        let _ = DownloadProgressChanged {
            id: id.clone(),
            phase: match step.phase {
                Phase::Waiting => DownloadPhaseDto::Waiting,
                Phase::Downloading => DownloadPhaseDto::Downloading,
                Phase::Checking => DownloadPhaseDto::Checking,
            },
            done_bytes: step.done.to_string(),
            total_bytes: step.total.map(|total| total.to_string()),
        }
        .emit(&app);
    }
}

/// Cancel a running or waiting download by the id it was started with. Nothing
/// happens when it has ended already.
#[tauri::command]
pub fn cancel_download(state: State<'_, AppState>, download_id: String) -> Result<(), IpcError> {
    state.downloads().cancel(&download_id);
    Ok(())
}

/// Close an open item and drop its content. Nothing happens when it is closed
/// already, by a lock for example.
#[tauri::command]
pub async fn close_opened_item(app: AppHandle, token: String) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        state.opened().close(&token);
        Ok(())
    })
    .await
}

/// Save an open item to a file the user chooses.
///
/// `sensitive = true`: this is the only command that writes opened content to the
/// disk, and a native confirmation stands before it. The path comes solely from the
/// save dialog of the system. `requires_unlock = false`: a token of an item opened
/// with the vault's keys is dead once the vault locks, and the other items need no
/// key.
///
/// Neither dialog holds the content. It is taken again by its token when the path
/// is known, so an item that was closed by a lock in the meantime is not written.
#[tauri::command]
pub async fn save_opened_item(
    app: AppHandle,
    state: State<'_, AppState>,
    token: String,
) -> Result<SavedDto, IpcError> {
    let Some(place) = choose_destination(&app, &state, &token).await? else {
        return Ok(SavedDto::cancelled());
    };
    let job_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        write_opened(&job_app.state::<AppState>(), &token, &place)
    })
    .await
    .map_err(|_| IpcError::internal())?
}

/// Ask the user whether and where to save the open item `token`. `None` when they
/// closed the save dialog.
async fn choose_destination(
    app: &AppHandle,
    state: &AppState,
    token: &str,
) -> Result<Option<Destination>, IpcError> {
    let (is_public, is_denylisted, ext, file_name) = {
        let item = state.opened().get(token).ok_or_else(IpcError::locked)?;
        let detected = &item.content.detected;
        (
            item.is_public,
            detected.is_denylisted,
            detected.ext.trim_start_matches('.').to_string(),
            item.file_name.clone(),
        )
    };

    // A file of an unsafe type gets a warning of its own; a public one is not
    // called decrypted.
    let kind = if is_denylisted {
        SensitiveActionKind::SaveUnsafeFile
    } else if is_public {
        SensitiveActionKind::SavePublicFile
    } else {
        SensitiveActionKind::SaveFile
    };
    confirm_sensitive(app, kind).await?;
    if !state.opened().is_open(token) {
        return Err(IpcError::locked());
    }

    let filters = &crate::native_i18n::native_strings_for(state.settings()).file_filter;
    let label = if is_public {
        &filters.public_file
    } else {
        &filters.decrypted_file
    };
    let kind = (!ext.is_empty()).then(|| FileKind::new(label, ext));
    choose_path(app, file_name, kind).await
}

/// Write the open item `token` to `place`, unless the vault locks before it is done.
///
/// Whether it may be written is asked before the first byte, before every chunk of
/// content that is staged on the disk, and before the file takes its name: a lock
/// leaves no file. Closing the item does not stop a write that has begun.
fn write_opened(state: &AppState, token: &str, place: &Destination) -> Result<SavedDto, IpcError> {
    let item = state.opened().get(token).ok_or_else(IpcError::locked)?;
    let content = &item.content;
    let allowed = || state.unlock_generation() == content.generation;
    state
        .saves()
        .write(place, &allowed, |file| {
            let len = content.source.len();
            if let PreviewSource::Buffered(plaintext) = &content.source {
                return Ok(file.write_all(plaintext)?);
            }
            let mut offset = 0u64;
            while offset < len {
                if !allowed() {
                    return Err(SaveError::Revoked);
                }
                let end = (offset + SPILL_CHUNK_BYTES as u64 - 1).min(len - 1);
                let chunk = content
                    .source
                    .window(offset, end)
                    .ok_or_else(|| std::io::Error::other("the staged content is unreadable"))?;
                file.write_all(&chunk)?;
                offset = end + 1;
            }
            Ok(())
        })
        .map_err(IpcError::from)?;
    Ok(SavedDto {
        written: true,
        path_basename: Some(place.name()),
        bytes_written: Some(content.source.len().to_string()),
    })
}

/// Map the end of a download that gave no answer.
pub(super) fn map_worker_err(err: WorkerError) -> IpcError {
    match err {
        WorkerError::Cancelled => {
            IpcError::new(IpcErrorCode::Cancelled, "The operation was cancelled.")
        }
        WorkerError::JoinFailed => IpcError::internal(),
    }
}

/// Map an [`OpenError`] onto a stable [`IpcError`] code. No variant carries
/// plaintext or key material.
fn map_open_err(err: OpenError) -> IpcError {
    let (code, message) = match err {
        // The record itself is at fault, wherever its content is fetched from.
        OpenError::InvalidRecord => (IpcErrorCode::RecordInvalid, "The record failed validation."),
        OpenError::TamperedHeader => (
            IpcErrorCode::RecordInvalid,
            "The record's encryption header failed authentication.",
        ),
        OpenError::UnsupportedHashAlg => (
            IpcErrorCode::RecordInvalid,
            "The record commits to a hash algorithm this build cannot verify.",
        ),
        // Something was found where the record points, and it is not the file the
        // record describes.
        OpenError::WrongContent => (
            IpcErrorCode::ContentMismatch,
            "The content found does not match the record.",
        ),
        // The passphrase construction's single generic rejection: a wrong passphrase
        // cannot be told from damaged data, so the text claims neither.
        OpenError::PassphraseRejected => (
            IpcErrorCode::WrongPassphrase,
            "The item could not be decrypted: wrong passphrase or corrupted data.",
        ),
        OpenError::CiphertextUnavailable => (
            IpcErrorCode::ContentUnavailable,
            "The record's content could not be fetched from any source.",
        ),
        OpenError::ServiceIndependenceViolation => (
            IpcErrorCode::ContentUnavailable,
            "The content is stored at an address this app does not connect to.",
        ),
        OpenError::TooLarge => (
            IpcErrorCode::ContentTooLarge,
            "The file is too large to open.",
        ),
        OpenError::DiskFailed => (
            IpcErrorCode::DiskFailed,
            "The content could not be written to the disk.",
        ),
        OpenError::Cancelled => return map_worker_err(WorkerError::Cancelled),
        // The webview offers an open only for an item that has this kind of content
        // and an identity it is addressed to.
        OpenError::ItemOutOfRange
        | OpenError::NotSealed
        | OpenError::NotPublic
        | OpenError::NoContent
        | OpenError::WrongRecipientKey
        | OpenError::Internal => return IpcError::internal(),
    };
    IpcError::new(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open::detect::detect_file_type;
    use crate::state::testing::app_state;
    use zeroize::Zeroizing;

    /// Unlock `state` with a fresh passphrase vault.
    fn unlock(state: &AppState) {
        use crate::secret::SecretInput;
        use crate::vault::protection::UnlockMode;
        let pw = SecretInput::new("correct horse battery staple".to_string());
        let session = state
            .vault()
            .create(UnlockMode::Passphrase, Some(&pw))
            .unwrap();
        state.try_install_session(session, state.unlock_generation());
    }

    fn address() -> ItemAddress {
        ItemAddress {
            record: RecordKey {
                tx_hash: "ab".repeat(32),
                sha256: "cd".repeat(32),
            },
            item_idx: 3,
            is_public: false,
        }
    }

    /// `source`, opened at `generation` and detected as `plaintext` is.
    fn ready(plaintext: &[u8], source: PreviewSource, generation: u64) -> ReadyPreview {
        let detected = detect_file_type(plaintext);
        ReadyPreview {
            generation,
            source,
            render: detected.render,
            detected,
        }
    }

    fn in_memory(plaintext: &[u8]) -> PreviewSource {
        PreviewSource::Buffered(Zeroizing::new(plaintext.to_vec()))
    }

    #[test]
    fn an_opened_file_is_held_under_a_name_that_leads_back_to_its_record() {
        let (_dir, s) = app_state();
        unlock(&s);
        let generation = s.unlock_generation();
        // One the window shows and one it can only save.
        for plaintext in [b"plain text body\n".as_slice(), &[0xde, 0xad, 0xbe, 0xef]] {
            let ready = ready(plaintext, in_memory(plaintext), generation);
            let ext = ready.detected.ext.clone();
            let opened = hold(&s, address(), ready).expect("held");
            assert_eq!(opened.size_bytes, plaintext.len().to_string());
            let item = s.opened().get(&opened.token).expect("open");
            assert_eq!(item.file_name, format!("{}-3{ext}", "ab".repeat(32)));
        }
    }

    #[test]
    fn a_file_opened_across_a_lock_is_dropped_and_the_user_is_told_to_unlock() {
        let (_dir, s) = app_state();
        unlock(&s);
        let generation = s.unlock_generation();
        let ready = ready(b"secret", in_memory(b"secret"), generation);
        s.lock_session();
        let err = hold(&s, address(), ready).expect_err("the vault is locked");
        assert_eq!(err.code, IpcErrorCode::Locked);
        assert_eq!(s.opened().count(), 0);
    }

    /// The same content in memory, and in a file of several chunks.
    fn both_sources(plaintext: &[u8]) -> [PreviewSource; 2] {
        let mut spill = crate::open::spill::SpillWriter::create_in(crate::disk::Room::in_folder(
            &std::env::temp_dir(),
        ))
        .unwrap();
        spill.write_all(plaintext).unwrap();
        [
            PreviewSource::Buffered(Zeroizing::new(plaintext.to_vec())),
            PreviewSource::OnDisk(spill.finish().unwrap()),
        ]
    }

    #[test]
    fn a_save_writes_exactly_what_is_open_and_leaves_it_open() {
        let (_dir, s) = app_state();
        unlock(&s);
        let plaintext: Vec<u8> = (0..(SPILL_CHUNK_BYTES * 2 + 17))
            .map(|i| (i % 256) as u8)
            .collect();
        let out = tempfile::TempDir::new().unwrap();
        let path = out.path().join("opened.bin");
        for source in both_sources(&plaintext) {
            let ready = ready(&plaintext, source, s.unlock_generation());
            let token = hold(&s, address(), ready).unwrap().token;
            let place = Destination::chosen(path.clone());
            let saved = write_opened(&s, &token, &place).expect("saved while unlocked");
            assert_eq!(saved.path_basename.as_deref(), Some("opened.bin"));
            assert_eq!(saved.bytes_written, Some(plaintext.len().to_string()));
            assert_eq!(std::fs::read(&path).unwrap(), plaintext);
            assert!(s.opened().is_open(&token));
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn a_save_after_a_lock_writes_nothing() {
        // The lock lands while the save dialog is on the screen.
        let (_dir, s) = app_state();
        unlock(&s);
        let secret = b"secret decrypted content for save";
        let tokens = both_sources(secret).map(|source| {
            let ready = ready(secret, source, s.unlock_generation());
            hold(&s, address(), ready).unwrap().token
        });
        s.lock_session();

        let out = tempfile::TempDir::new().unwrap();
        for token in tokens {
            let place = Destination::chosen(out.path().join("opened.bin"));
            let err = write_opened(&s, &token, &place).expect_err("a save after a lock must fail");
            assert_eq!(err.code, IpcErrorCode::Locked);
            assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_save_that_cannot_be_written_says_so() {
        let (_dir, s) = app_state();
        unlock(&s);
        let ready = ready(b"text", in_memory(b"text"), s.unlock_generation());
        let token = hold(&s, address(), ready).unwrap().token;
        let out = tempfile::TempDir::new().unwrap();
        let place = Destination::chosen(out.path().join("gone").join("opened.txt"));
        let err = write_opened(&s, &token, &place).expect_err("the folder does not exist");
        assert_eq!(err.code, IpcErrorCode::SaveFailed);
    }
}
