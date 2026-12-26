//! The archive of the user's data: saving one, opening one, and taking it over.
//!
//! What is secret in an archive goes from the vault and the keychain into the file and back
//! in the core. The window gives the passphrase, and is told what there is and how much.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _};
use tauri_specta::Event as _;

use super::contacts::ContactDto;
use super::files::unavailable;
use super::identity::authorize_seed_access;
use super::saving::choose_path;
use super::with_state;
use crate::archive;
use crate::db::archive::{ArchivedGateway, Merged};
use crate::dialogs::{self, FileKind};
use crate::files::{open_regular, ChosenFileDto, FileId};
use crate::ipc::enforce::confirm_sensitive;
use crate::ipc::error::IpcError;
use crate::ipc::events::{ArchiveTaken, InboxChanged, PublicationsChanged, RecordsChanged};
use crate::native_i18n::{native_strings_for, SensitiveActionKind};
use crate::secret::SecretInput;
use crate::state::{AppState, Comparison, GatewayName, Keys, Taken, Wanted};
use crate::vault::crypto::check_new_passphrase;
use crate::vault::now_iso8601;

/// How much of something is in an archive, and how much of that is not here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchivedCountDto {
    pub total: u32,
    pub new: u32,
}

impl From<(u32, u32)> for ArchivedCountDto {
    fn from((total, new): (u32, u32)) -> Self {
        Self { total, new }
    }
}

/// The API keys in an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchivedKeysDto {
    pub total: u32,
    /// Those for gateways that have none here.
    pub new: u32,
    /// Those for gateways that have another one here, and keep it.
    pub others_here: u32,
}

impl From<Keys> for ArchivedKeysDto {
    fn from(keys: Keys) -> Self {
        Self {
            total: keys.total,
            new: keys.new,
            others_here: keys.others_here,
        }
    }
}

/// A gateway whose key is missing. Two can have the same name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GatewayNameDto {
    pub label: String,
    pub base_url: String,
}

impl From<GatewayName> for GatewayNameDto {
    fn from(gateway: GatewayName) -> Self {
        Self {
            label: gateway.label,
            base_url: gateway.base_url,
        }
    }
}

/// A gateway of an archive, and what it is here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchivedGatewayDto {
    /// The name it has here, or in the archive if it is new.
    pub label: String,
    pub base_url: String,
    pub is_new: bool,
}

impl From<ArchivedGateway> for ArchivedGatewayDto {
    fn from(gateway: ArchivedGateway) -> Self {
        Self {
            label: gateway.label,
            base_url: gateway.base_url,
            is_new: gateway.is_new,
        }
    }
}

/// What an archive has that is not here, or what came in with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchivedDataDto {
    pub contacts: u32,
    /// Contacts who are now as they are in the archive.
    pub contacts_replaced: u32,
    pub blocked_senders: u32,
    /// Messages that were marked as read or removed later in the archive than here.
    pub marks: u32,
    pub sent: u32,
    /// Records in Sent that got further on the other device.
    pub sent_updated: u32,
    /// Publications that are not finished.
    pub publications: u32,
    /// Publications under way here that got further on the other device.
    pub publications_updated: u32,
    /// Publications under way here that were finished on the other device.
    pub publications_ended: u32,
    pub drafts: u32,
    /// Drafts that were changed on both sides, so that both versions are here.
    pub drafts_in_both: u32,
    pub gateways: Vec<ArchivedGatewayDto>,
}

impl From<Merged> for ArchivedDataDto {
    fn from(merged: Merged) -> Self {
        Self {
            contacts: merged.contacts,
            contacts_replaced: merged.contacts_replaced,
            blocked_senders: merged.blocked_senders,
            marks: merged.marks,
            sent: merged.sent,
            sent_updated: merged.sent_updated,
            publications: merged.publications,
            publications_updated: merged.publications_updated,
            publications_ended: merged.publications_ended,
            drafts: merged.drafts,
            drafts_in_both: merged.drafts_in_both,
            gateways: merged.gateways.into_iter().map(Into::into).collect(),
        }
    }
}

/// A contact who is in the address book here and in an archive, with something else said
/// about them in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ContactConflictDto {
    pub here: ContactDto,
    pub archived: ContactDto,
}

/// What is in an archive that was opened. Of what is secret in it, only how much there is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ArchivePreviewDto {
    /// When it was made (unix seconds, decimal).
    pub created_at: String,
    /// The identities. `None` if it was saved without them.
    pub identities: Option<ArchivedCountDto>,
    /// The API keys. `None` if it was saved without them.
    pub keys: Option<ArchivedKeysDto>,
    /// What would come in of the rest.
    pub data: ArchivedDataDto,
    /// The contacts who stay as they are here unless the user wants those of the archive.
    pub conflicts: Vec<ContactConflictDto>,
}

impl From<Comparison> for ArchivePreviewDto {
    fn from(comparison: Comparison) -> Self {
        let conflict = |conflict: crate::db::archive::ContactConflict| ContactConflictDto {
            here: conflict.here.into(),
            archived: conflict.archived.into(),
        };
        Self {
            created_at: comparison.created_at.to_string(),
            identities: comparison.identities.map(Into::into),
            keys: comparison.keys.map(Into::into),
            data: comparison.merged.into(),
            conflicts: comparison.conflicts.into_iter().map(conflict).collect(),
        }
    }
}

/// What came of taking an archive over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchiveTakenDto {
    /// How many identities are new.
    pub identities: u32,
    /// How many gateways have a key now that had none.
    pub keys: u32,
    /// The gateways whose key could not be saved.
    pub without_key: Vec<GatewayNameDto>,
    pub data: ArchivedDataDto,
}

impl From<Taken> for ArchiveTakenDto {
    fn from(taken: Taken) -> Self {
        Self {
            identities: taken.identities,
            keys: taken.keys,
            without_key: taken.without_key.into_iter().map(Into::into).collect(),
            data: taken.merged.into(),
        }
    }
}

/// What came of saving an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchiveSavedDto {
    /// The name of the file. `None` if the user closed the dialog, and nothing was saved.
    pub file_name: Option<String>,
    /// The gateways whose key is gone from the keychain, and so is not in it.
    pub without_key: Vec<GatewayNameDto>,
}

/// Save an archive of what is here where the user says, encrypted with `passphrase`: with
/// the identities and with the API keys of the gateways only if they are asked for.
///
/// Without either it can be saved while the vault is locked. With one of them it takes what
/// it takes to save a seed: the confirmation of the user, and the passphrase of the vault
/// if it has one.
///
/// Returns the name of the file, never its path.
#[tauri::command]
pub async fn save_archive(
    app: AppHandle,
    with_identities: bool,
    with_keys: bool,
    passphrase: SecretInput,
    vault_passphrase: Option<SecretInput>,
) -> Result<ArchiveSavedDto, IpcError> {
    // Before anything is asked: the user corrects it in the window.
    check_new_passphrase(&passphrase)?;
    let access = if with_identities || with_keys {
        if !app.state::<AppState>().is_unlocked() {
            return Err(IpcError::locked());
        }
        confirm_sensitive(&app, SensitiveActionKind::SaveArchive).await?;
        Some(authorize_seed_access(&app, vault_passphrase).await?)
    } else {
        None
    };

    let strings = native_strings_for(app.state::<AppState>().settings());
    let kind = FileKind::new(&strings.file_filter.archive, archive::ENDING);
    let today = now_iso8601().chars().take(10).collect::<String>();
    let file_name = format!("cardanowall-{today}.{}", archive::ENDING);
    let Some(place) = choose_path(&app, file_name, Some(kind)).await? else {
        return Ok(ArchiveSavedDto {
            file_name: None,
            without_key: Vec::new(),
        });
    };

    with_state(&app, move |_, state| {
        let entries = || match &access {
            None => Ok(None),
            Some(access) => state.with_session(|session| {
                access.check(state, session)?;
                Ok(with_identities.then(|| session.entries()))
            }),
        };
        if with_keys {
            state.keychain().ask_again();
        }
        let (contents, without_key) = state.archive_contents(entries, with_keys)?;
        let allowed = || access.as_ref().is_none_or(|access| access.holds(state));
        archive::save(state.saves(), &place, &allowed, contents, &passphrase)?;
        Ok(ArchiveSavedDto {
            file_name: Some(place.name()),
            without_key: without_key.into_iter().map(Into::into).collect(),
        })
    })
    .await
}

/// Let the user choose an archive in the dialog of the system. `None` if they close it.
///
/// Public: it answers with a name and a number.
///
/// # Errors
///
/// `file-unavailable` for a file whose name the app cannot write down.
#[tauri::command]
pub async fn choose_archive(app: AppHandle) -> Result<Option<ChosenFileDto>, IpcError> {
    with_state(&app, |app, state| {
        let strings = native_strings_for(state.settings());
        let kind = FileKind::new(&strings.file_filter.archive, archive::ENDING);
        let Some(path) = dialogs::choose_file(app, &kind) else {
            return Ok(None);
        };
        let chosen = state.files().admit(&path);
        chosen.map(Some).ok_or_else(unavailable)
    })
    .await
}

/// Open the archive in a file the user chose, and say what is in it. The window gives it an
/// id, a new one each time, to name it by from now on. It stays open until it is taken over
/// or closed, another one is opened, or the vault is locked.
///
/// The vault may be locked: what is secret in the archive stays in the core.
///
/// # Errors
///
/// `wrong-passphrase`, `archive-damaged` (also for a file that is none),
/// `archive-newer-format`, `file-unavailable`, and `cancelled` if it was closed before it
/// was open.
#[tauri::command]
pub async fn open_archive(
    app: AppHandle,
    archive: String,
    file: FileId,
    passphrase: SecretInput,
) -> Result<ArchivePreviewDto, IpcError> {
    app.state::<AppState>().begin_archive(archive.clone());
    with_state(&app, move |_, state| {
        let chosen = state.files().get(file).ok_or_else(unavailable)?;
        let mut file = open_regular(&chosen.path).map_err(|_| unavailable())?;
        let contents = crate::archive::open(&mut file, &passphrase)?;
        state.hold_archive(&archive, contents).map(Into::into)
    })
    .await
}

/// Say anew what is in the open archive with this id: a part of it may have come in before
/// an error, and the open vault has the last word about what is in it.
///
/// # Errors
///
/// `cancelled` if this archive is not open any more.
#[tauri::command]
pub async fn compare_archive(
    app: AppHandle,
    archive: String,
) -> Result<ArchivePreviewDto, IpcError> {
    with_state(&app, move |_, state| {
        state.compare_archive(&archive).map(Into::into)
    })
    .await
}

/// Take over the open archive with this id: the identities and the API keys if they are
/// wanted, and of `contacts` (signing keys) what the archive says about them.
///
/// The user confirms it if anything goes into the vault or the keychain, and the vault has
/// to be open for that.
///
/// # Errors
///
/// `cancelled` if this archive is not open any more, `locked`, `vault-full`, and what
/// writing the vault and the database gives. What was taken over before the error stays, and
/// the archive can be taken over again.
#[tauri::command]
pub async fn import_archive(
    app: AppHandle,
    archive: String,
    with_identities: bool,
    with_keys: bool,
    contacts: Vec<String>,
) -> Result<ArchiveTakenDto, IpcError> {
    if with_identities || with_keys {
        if !app.state::<AppState>().is_unlocked() {
            return Err(IpcError::locked());
        }
        confirm_sensitive(&app, SensitiveActionKind::ImportArchive).await?;
    }
    let wanted = Wanted {
        identities: with_identities,
        keys: with_keys,
        contacts,
    };
    let taken = with_state(&app, move |_, state| {
        if wanted.keys {
            state.keychain().ask_again();
        }
        state.take_archive(&archive, &wanted)
    })
    .await;
    // Also after an error: a part of it may be here.
    tauri::async_runtime::spawn_blocking(move || follow(&app));
    taken.map(Into::into)
}

/// Bring everything up to what came in.
fn follow(app: &AppHandle) {
    let state = app.state::<AppState>();
    let _ = RecordsChanged {
        another_feed: false,
    }
    .emit(app);
    let _ = InboxChanged {}.emit(app);
    let _ = PublicationsChanged {}.emit(app);
    let _ = ArchiveTaken {}.emit(app);
    // The first gateway of the app may have come with it.
    state.reconcile_sync(app);
    super::vault::set_going(&state, app, state.is_unlocked());
    if let Ok(gateways) = state.provider_manager().list() {
        for gateway in gateways
            .into_iter()
            .filter(|gateway| gateway.probe.is_none())
        {
            super::provider::spawn_reprobe(app, gateway.id);
        }
    }
}

/// Close the archive with this id without taking it over, or stop opening it. Another one
/// that is open by now stays open.
#[tauri::command]
pub async fn close_archive(app: AppHandle, archive: String) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        state.close_archive(&archive);
        Ok(())
    })
    .await
}
