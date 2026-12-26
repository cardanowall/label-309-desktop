//! Identity commands: list (locked-OK), generate, import, archive, and
//! saving a seed to a file.
//!
//! Every mutating command requires an unlocked session and native confirmation,
//! and re-wraps the vault atomically. A seed leaves the core in two ways: into a file
//! that the user picked through the native save dialog, and onto the screen for the user
//! to write it down (see [`RevealSeedDto`]).

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _};
use uuid::Uuid;

use cardanowall::hex;

use crate::dialogs::FileKind;
use crate::ipc::commands::saving::choose_path;
use crate::ipc::commands::{shown, with_state};
use crate::ipc::enforce::confirm_sensitive;
use crate::ipc::error::IpcError;
use crate::native_i18n::{native_strings_for, SeedFileStrings, SensitiveActionKind};
use crate::saves::Destination;
use crate::secret::SecretInput;
use crate::state::AppState;
use crate::vault::errors::VaultError;
use crate::vault::export::{seed_file_name, ExportResultDto, SavedIdentity, SeedFile};
use crate::vault::now_iso8601;
use crate::vault::projection::{CandidateProjection, IdentityProjection, PublicKeys};
use crate::vault::protection::Protection;
use crate::vault::session::UnlockedSession;

/// The public projection DTO returned by the identity commands. Public keys,
/// fingerprint, and recipients only — never a seed or a label.
pub type IdentityProjectionDto = IdentityProjection;

/// List the identity projections.
///
/// **Works while locked** — it then reads the public part of the vault file (keys only,
/// no label). When unlocked it serves the same public data from the session.
#[tauri::command]
pub async fn list_identities(app: AppHandle) -> Result<Vec<IdentityProjectionDto>, IpcError> {
    with_state(&app, move |_, state| {
        state.identity_projections().map_err(IpcError::from)
    })
    .await
}

/// One identity's id paired with its decrypted label, for the unlock-gated
/// labeled list. Public-but-unlock-gated: the label is vault-secret, so this DTO
/// is only ever produced while unlocked — never a seed or key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IdentityLabelDto {
    /// The identity's stable id (`identity_meta.id`, a UUID string).
    pub identity_id: String,
    /// The decrypted display label, read from the in-memory bundle.
    pub label: String,
}

/// The per-identity record counts the management detail surfaces. Counts are
/// decimal strings, matching the rest of the IPC surface (the bindings forbid
/// `i64`/`u64` to avoid JavaScript precision loss).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IdentityCountsDto {
    /// How many records this identity published or signed, wherever from, decimal
    /// string.
    pub authored: String,
    /// How many records have something for this identity in them, decimal string.
    pub received: String,
}

/// List `{identity_id, label}` for every loaded identity, reading the LABEL from
/// the in-memory unlocked bundle.
///
/// `requires_unlock = true`: the label is vault-secret, so a real label is available
/// only while unlocked. The pre-dispatch lock gate returns the locked error when
/// locked, so this body only runs unlocked. It reads no disk and exposes no seed —
/// only the id↔label pairing the management screen merges onto the public
/// projection. It is a read the UI fires once on unlock / identity change; it
/// needs no unlock-freshness semantics.
#[tauri::command]
pub async fn list_identities_labeled(app: AppHandle) -> Result<Vec<IdentityLabelDto>, IpcError> {
    with_state(&app, move |_, state| {
        state.with_session(|session| {
            Ok(session
                .labeled_identities()
                .into_iter()
                .map(|(identity_id, label)| IdentityLabelDto { identity_id, label })
                .collect())
        })
    })
    .await
}

/// How many records one identity authored and how many it received, on the network
/// of the gateway in use.
///
/// `requires_unlock = false`, not sensitive: both counts are public local
/// bookkeeping keyed by `identity_id`, with no secret material.
#[tauri::command]
pub async fn identity_record_counts(
    app: AppHandle,
    identity_id: String,
) -> Result<IdentityCountsDto, IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let shown = shown(&conn)?;
        let authored = crate::db::sent::count_by_identity(&conn, shown, &identity_id);
        let received = crate::db::inbox::count_for_identity(&conn, shown, &identity_id);
        Ok(IdentityCountsDto {
            authored: authored.map_err(|_| IpcError::internal())?.to_string(),
            received: received.map_err(|_| IpcError::internal())?.to_string(),
        })
    })
    .await
}

/// A candidate identity preview: the opaque candidate handle plus the public
/// projection (no seed) the create ceremony renders as the avatar + key preview.
///
/// The token is the handle the ceremony passes back to [`reveal_candidate_seed`]
/// (the backup step) and [`commit_candidate_identity`] (save). It addresses an
/// in-core candidate seed — itself never returned here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CandidatePreviewDto {
    /// The opaque candidate handle (256-bit hex token).
    pub candidate_token: String,
    /// The candidate's public projection — derived keys, recipients, fingerprint.
    pub projection: CandidateProjection,
}

/// Preview a candidate identity: CSPRNG a fresh seed in the in-core candidate
/// registry and return ONLY its public projection plus an opaque handle. The
/// seed never crosses to the webview here.
///
/// This is the create ceremony's first step. **Regenerate** is just calling this
/// again — it mints a new candidate (new token + projection); the renderer
/// discards the prior one. Requires unlock (the ceremony commits into the
/// unlocked vault); NOT sensitive — generating a preview spends nothing, writes
/// nothing, and persists nothing, exactly like the web's regenerate, so it shows
/// no native dialog.
#[tauri::command]
pub async fn preview_candidate_identity(app: AppHandle) -> Result<CandidatePreviewDto, IpcError> {
    with_state(&app, move |_, state| preview_candidate(state)).await
}

/// Make a candidate while the vault is open. A lock waits for that and then drops every
/// candidate, so none is left behind it.
fn preview_candidate(state: &AppState) -> Result<CandidatePreviewDto, IpcError> {
    state.with_session(|_| {
        let preview = state.candidate_registry().mint()?;
        Ok(CandidatePreviewDto {
            candidate_token: preview.token,
            projection: preview.projection,
        })
    })
}

/// Forget the seed of a candidate that is not to become an identity: the user has asked for
/// another one, or has left.
#[tauri::command]
pub async fn discard_candidate_identity(
    app: AppHandle,
    candidate_token: String,
) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        state.candidate_registry().discard(&candidate_token);
        Ok(())
    })
    .await
}

/// Reveal a candidate seed as its bech32 `L309-SEED-1…` string — the create
/// ceremony's backup step (copy / download), and the SECOND deliberate
/// seed-to-webview path (alongside [`reveal_seed`]).
///
/// Unlike [`reveal_seed`], this is **not** passphrase-gated: the candidate is a
/// brand-new identity the user is creating right now and has not yet committed to
/// the vault, so there is no vault secret to re-authenticate against — exactly as
/// the web shows a freshly generated seed during creation. It is scoped to the
/// active ceremony: the token addresses one in-core candidate, the seed is shown
/// only at the backup step, the renderer holds it solely in the reveal view's
/// local state and clears it on close/commit/cancel, and a lock or TTL sweep
/// revokes the candidate so the token stops resolving.
///
/// Returns the bech32 string for a live candidate, or the `no-vault` code when
/// the token is unknown/expired (the candidate was revoked, swept, or already
/// committed). Requires unlock; NOT sensitive (no native confirm — the user is
/// actively driving their own create ceremony).
#[tauri::command]
pub async fn reveal_candidate_seed(
    app: AppHandle,
    candidate_token: String,
) -> Result<RevealSeedDto, IpcError> {
    with_state(&app, move |_, state| {
        state.with_session(|_| {
            let seed = state.candidate_registry().reveal(&candidate_token)?;
            let seed = seed.ok_or_else(no_such_candidate)?;
            Ok(RevealSeedDto { seed })
        })
    })
    .await
}

/// Commit a previewed candidate into the vault under `label`: look the candidate
/// up by token, insert its seed, atomically re-wrap, and clear the candidate
/// from the registry. This REPLACES the old inline generate-and-save — the seed
/// was generated (and backed up) during the ceremony, not here.
///
/// Sensitive + unlock-required: this is the actual identity creation (the same
/// native confirm the old `generate_identity` carried). A token that no longer
/// resolves (revoked on lock, swept at TTL, or already committed) returns the
/// `no-vault` code; the renderer restarts the ceremony.
#[tauri::command]
pub async fn commit_candidate_identity(
    app: AppHandle,
    candidate_token: String,
    label: String,
) -> Result<IdentityProjectionDto, IpcError> {
    validate_label(&label)?;
    confirm_sensitive(&app, SensitiveActionKind::CreateIdentity).await?;

    with_state(&app, move |app, state| {
        let committed = commit_candidate(state, &candidate_token, label)?;
        // It has tried none of the records yet; the Inbox engine starts at once.
        state.wake_inbox();
        state.announce_lock_state(app);
        Ok(committed)
    })
    .await
}

/// Add the candidate to the vault, and let go of it only when the vault has it: a denied
/// confirmation or a failed write leaves it for another attempt, and the user has just
/// made a backup of this very seed.
fn commit_candidate(
    state: &AppState,
    token: &str,
    label: String,
) -> Result<IdentityProjectionDto, IpcError> {
    let candidates = state.candidate_registry();
    state.change_vault(|vault, session| {
        let seed = candidates.seed(token).ok_or_else(no_such_candidate)?;
        let committed = vault.add_identity(session, &seed, label)?;
        candidates.discard(token);
        Ok::<_, IpcError>(committed)
    })
}

/// The error for a candidate command naming a token that no longer resolves — it
/// was revoked on lock, swept at its TTL, or already committed. The renderer
/// restarts the ceremony (a fresh `preview_candidate_identity`).
fn no_such_candidate() -> IpcError {
    IpcError::new(
        crate::ipc::error::IpcErrorCode::NoVault,
        "This identity preview expired. Start again to create an identity.",
    )
}

/// Import an identity from seed text (bech32 `L309-SEED-1…` or 64-hex). The seed
/// is parsed in-core and never returned. Sensitive + unlock-required.
#[tauri::command]
pub async fn import_identity(
    app: AppHandle,
    label: String,
    seed_text: SecretInput,
) -> Result<IdentityProjectionDto, IpcError> {
    validate_label(&label)?;
    confirm_sensitive(&app, SensitiveActionKind::ImportIdentity).await?;

    with_state(&app, move |app, state| {
        let imported = state
            .change_vault(|vault, session| vault.import_identity(session, label, &seed_text))?;
        // Its old messages are among the records that are already here; the Inbox engine
        // looks for them at once.
        state.wake_inbox();
        state.announce_lock_state(app);
        Ok(imported)
    })
    .await
}

/// Flip an identity's archived flag. Sensitive + unlock-required.
#[tauri::command]
pub async fn archive_identity(
    app: AppHandle,
    identity_id: String,
    archived: bool,
) -> Result<IdentityProjectionDto, IpcError> {
    let id = parse_id(&identity_id)?;
    // Archive and un-archive are distinct disclosures, so each is its own kind.
    let kind = if archived {
        SensitiveActionKind::ArchiveIdentity
    } else {
        SensitiveActionKind::RestoreIdentity
    };
    confirm_sensitive(&app, kind).await?;

    with_state(&app, move |app, state| {
        let changed =
            state.change_vault(|vault, session| vault.archive_identity(session, id, archived))?;
        state.announce_lock_state(app);
        Ok(changed)
    })
    .await
}

/// Set an identity's display label. The label is vault-secret, so the renamed
/// label is not reflected in the returned public projection — the renderer
/// re-reads the unlock-gated labeled list to surface it. Sensitive +
/// unlock-required.
///
/// No `wake_inbox`: the rename touches only the label, not the identity's keys
/// or recipients, so it cannot change what the inbox scan would match.
#[tauri::command]
pub async fn rename_identity(
    app: AppHandle,
    identity_id: String,
    new_label: String,
) -> Result<IdentityProjectionDto, IpcError> {
    let id = parse_id(&identity_id)?;
    validate_label(&new_label)?;
    confirm_sensitive(&app, SensitiveActionKind::RenameIdentity).await?;

    with_state(&app, move |app, state| {
        let changed =
            state.change_vault(|vault, session| vault.rename_identity(session, id, new_label))?;
        state.announce_lock_state(app);
        Ok(changed)
    })
    .await
}

/// Export an identity's seed to a file the user picks through the **native save
/// dialog** (path chosen core-side, never from the renderer).
///
/// Seed egress re-authenticates to whatever locks the vault: a passphrase-backed
/// vault (Passphrase or Both) proves the passphrase against the unlocked session
/// ([`UnlockedSession::protection`](crate::vault::session::UnlockedSession::protection))
/// BEFORE the seed is ever touched, so a bystander at an already-unlocked app
/// cannot export a seed. A keychain-only vault has no passphrase to prove — its
/// keychain unlock is silent, so there is no second interactive factor — and the
/// native confirmation above is its gate; the `passphrase` argument is then
/// absent and ignored. The passphrase (when present) is a [`SecretInput`] (never
/// logged, stored, or returned).
///
/// Returns only a `written` flag and the file basename — never the seed bytes,
/// never the full path. Sensitive + unlock-required.
#[tauri::command]
pub async fn export_seed_to_file(
    app: AppHandle,
    identity_id: String,
    passphrase: Option<SecretInput>,
) -> Result<ExportResultDto, IpcError> {
    let id = parse_id(&identity_id)?;

    confirm_sensitive(&app, SensitiveActionKind::ExportSeed).await?;

    // Authorize BEFORE touching the seed, against the unlocked SESSION (never a
    // re-readable disk file): a passphrase-backed vault MUST prove the passphrase
    // on the blocking pool (Argon2id is memory-hard); a keychain-only vault has
    // none, so the native confirm above stands alone. What was authorized is looked at
    // again at the write below, so a lock or a new passphrase during the (interactive,
    // slow) save dialog aborts rather than exporting an unauthorized session's seed.
    let access = authorize_seed_access(&app, passphrase).await?;

    let identity = with_state(&app, move |_, state| {
        state.with_session(|session| session.projection(id).map_err(IpcError::from))
    })
    .await?;
    let Some(place) = choose_seed_file(&app, &identity.ed25519_pub).await? else {
        return Ok(ExportResultDto::cancelled());
    };

    // The seed never crosses back to the renderer.
    let name = place.name();
    with_state(&app, move |_, state| {
        let file = state.with_session(|session| {
            access.check(state, session)?;
            let label = session.label(id)?;
            session
                .with_seed(id, |seed| {
                    let saved = SavedIdentity {
                        seed: seed.expose(),
                        label,
                        created_at: &identity.created_at,
                    };
                    SeedFile::of(&saved, words(state))
                })?
                .map_err(IpcError::from)
        })?;
        Ok(file.save(state.saves(), &place, &|| access.holds(state))?)
    })
    .await?;

    Ok(ExportResultDto {
        written: true,
        path_basename: name,
    })
}

/// Save the seed of a candidate to a file the user picks through the save dialog of the
/// system, before the candidate becomes an identity: the same file as
/// [`export_seed_to_file`] writes, with the name it is about to get.
///
/// Like [`reveal_candidate_seed`] it takes no passphrase and no confirmation: the seed is
/// on the screen, and nothing is written where the user does not say. A candidate that is
/// gone is the `no-vault` error, also when it went while the dialog was open.
#[tauri::command]
pub async fn export_candidate_seed_to_file(
    app: AppHandle,
    candidate_token: String,
    label: String,
) -> Result<ExportResultDto, IpcError> {
    validate_label(&label)?;
    let token = candidate_token.clone();
    let (key, generation) = with_state(&app, move |_, state| {
        state.with_session(|_| {
            let seed = state.candidate_registry().seed(&token);
            let seed = seed.ok_or_else(no_such_candidate)?;
            let keys = PublicKeys::of_seed(&seed)?;
            Ok((hex::encode(&keys.ed25519), state.unlock_generation()))
        })
    })
    .await?;
    let Some(place) = choose_seed_file(&app, &key).await? else {
        return Ok(ExportResultDto::cancelled());
    };

    let name = place.name();
    with_state(&app, move |_, state| {
        let file = state.with_session(|_| {
            let seed = state.candidate_registry().seed(&candidate_token);
            let seed = seed.ok_or_else(no_such_candidate)?;
            let saved = SavedIdentity {
                seed: &seed,
                label: &label,
                created_at: &now_iso8601(),
            };
            Ok(SeedFile::of(&saved, words(state))?)
        })?;
        let allowed = || state.unlock_generation() == generation;
        Ok(file.save(state.saves(), &place, &allowed)?)
    })
    .await?;

    Ok(ExportResultDto {
        written: true,
        path_basename: name,
    })
}

/// Let the user choose where the seed of the identity with this signing key goes.
async fn choose_seed_file(app: &AppHandle, key: &str) -> Result<Option<Destination>, IpcError> {
    let strings = native_strings_for(app.state::<AppState>().settings());
    let kind = Some(FileKind::new(&strings.file_filter.seed_backup, "txt"));
    choose_path(app, seed_file_name(key), kind).await
}

/// What a seed file says, in the language of the app.
fn words(state: &AppState) -> &'static SeedFileStrings {
    &native_strings_for(state.settings()).seed_file
}

/// The result of an on-screen seed reveal: the identity's bech32 seed string for
/// the webview's transient reveal view.
///
/// This is the ONE type that takes a seed to the webview, and only the two commands that
/// show one return it: for an identity of the vault, after the passphrase where there is
/// one, and for one that is being created. Every OTHER secret type is non-`Serialize` so
/// it cannot be returned. The seed is shown in a transient view the user copies down. The webview holds it only in the
/// reveal view's local state, never persists it, and clears it on close — the same
/// posture the web app uses to show a seed.
#[derive(Serialize, Type)]
pub struct RevealSeedDto {
    /// The identity's seed as its bech32 `L309-SEED-1…` string.
    pub seed: String,
}

/// Reveal an identity's seed on screen, gated by a passphrase re-authentication.
///
/// Like [`export_seed_to_file`], seed egress re-authenticates to the vault's lock:
/// a passphrase-backed vault proves the passphrase BEFORE the seed is encoded, so
/// a bystander at an unlocked app cannot reveal a seed; a keychain-only vault is
/// gated by the native confirmation above (its keychain unlock is silent, so there
/// is no second interactive factor). The returned bech32 string is the single
/// deliberate seed-to-webview path (see [`RevealSeedDto`]); it goes only to the
/// transient reveal view. Sensitive + unlock-required.
#[tauri::command]
pub async fn reveal_seed(
    app: AppHandle,
    identity_id: String,
    passphrase: Option<SecretInput>,
) -> Result<RevealSeedDto, IpcError> {
    let id = parse_id(&identity_id)?;

    confirm_sensitive(&app, SensitiveActionKind::RevealSeed).await?;

    // Authorize BEFORE encoding the seed, against the unlocked SESSION (never a
    // re-readable disk file): a passphrase-backed vault proves the passphrase on
    // the blocking pool; a keychain-only vault has none and stands on the native
    // confirm above.
    let access = authorize_seed_access(&app, passphrase).await?;

    // Encode the seed to its bech32 string under the session read guard, so the
    // seed BYTES never leave the core — only the (equally secret) bech32 string is
    // handed to the transient reveal view, deliberately and after re-auth.
    let seed = with_state(&app, move |_, state| {
        state.with_session(|session| {
            access.check(state, session)?;
            session
                .with_seed(id, |seed| {
                    cardanowall::seed_encoding::encode_identity_seed(seed.expose())
                        .map_err(|_| IpcError::internal())
                })
                .map_err(IpcError::from)?
        })
    })
    .await?;
    Ok(RevealSeedDto { seed })
}

/// What a seed was authorized to be shown or written for: the session at that time, and
/// what protected it. Nothing in it is secret, for it is kept as long as a save dialog is
/// open.
pub(super) struct SeedAccess {
    generation: u64,
    protection: Protection,
}

impl SeedAccess {
    /// Whether it still holds for the live session `now`, right before the seed is taken
    /// from it. A lock ends it, even one followed by a silent unlock with the keychain,
    /// and so does a change of what protects the vault: the passphrase that was proved is
    /// not the one that counts then.
    pub(super) fn check(&self, state: &AppState, now: &UnlockedSession) -> Result<(), IpcError> {
        if self.holds(state) && *now.protection() == self.protection {
            Ok(())
        } else {
            Err(IpcError::locked())
        }
    }

    /// Whether the vault has stayed open since.
    pub(super) fn holds(&self, state: &AppState) -> bool {
        state.unlock_generation() == self.generation
    }
}

/// Authorize a seed reveal or export against the unlocked session, for both gates alike.
/// The caller takes the seed under `with_session`, after [`SeedAccess::check`].
///
/// The passphrase is checked against what protects the session in memory and never
/// against the file, so a file put in its place cannot bring a passphrase of its own.
///
/// - A vault with a passphrase must have it proved here. A missing one is refused as
///   `passphrase-required`, a wrong one as `wrong-passphrase`.
/// - A vault that only the keychain opens has none to prove, and the keychain takes
///   nothing from the user. The native confirmation the caller already ran is its gate.
/// - Locked is the `locked` error, and never taken for a vault without a passphrase.
pub(super) async fn authorize_seed_access(
    app: &AppHandle,
    passphrase: Option<SecretInput>,
) -> Result<SeedAccess, IpcError> {
    with_state(app, move |_, state| authorize(state, passphrase.as_ref())).await
}

fn authorize(state: &AppState, passphrase: Option<&SecretInput>) -> Result<SeedAccess, IpcError> {
    let (session, generation) = state.session()?;
    let protection = session.protection().clone();
    // To check a passphrase takes long, and a lock drops the seeds at once.
    drop(session);
    if protection.mode().has_passphrase() {
        protection.open_with_passphrase(passphrase.ok_or(VaultError::PassphraseRequired)?)?;
    }
    Ok(SeedAccess {
        generation,
        protection,
    })
}

/// See that the vault can keep the label, before anything is asked of the user or done.
fn validate_label(label: &str) -> Result<(), IpcError> {
    Ok(crate::vault::bundle::check_label(label)?)
}

/// Parse a string id into a UUID, mapping a bad id to the generic seed-parse
/// code (the renderer passed a malformed identifier).
fn parse_id(id: &str) -> Result<Uuid, IpcError> {
    Uuid::parse_str(id).map_err(|_| {
        IpcError::new(
            crate::ipc::error::IpcErrorCode::SeedParse,
            "The identity id is not valid.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::error::IpcErrorCode;
    use crate::state::testing::app_state;
    use crate::vault::protection::UnlockMode;

    /// Create a passphrase vault and install its session.
    fn create_and_unlock(state: &AppState) {
        let pw = SecretInput::new("correct horse battery staple".to_string());
        let session = state
            .vault()
            .create(UnlockMode::Passphrase, Some(&pw))
            .unwrap();
        let (_, installed) = state.try_install_session(session, state.unlock_generation());
        assert!(installed, "the first install must succeed");
    }

    /// Generate an identity the way the command does, reconciling its public
    /// projection.
    fn generate(state: &AppState, label: &str) -> IdentityProjection {
        state
            .change_vault(|vault, session| vault.generate_identity(session, label.to_string()))
            .unwrap()
    }

    #[test]
    fn a_candidate_that_failed_to_commit_can_be_committed_again_but_only_once() {
        let (dir, s) = app_state();
        create_and_unlock(&s);
        let preview = s.candidate_registry().mint().unwrap();
        let commit = || commit_candidate(&s, &preview.token, "mine".to_string());

        // The vault cannot be read, so the change is refused.
        let vault = crate::vault::format::vault_path(dir.path());
        let away = vault.with_extension("away");
        std::fs::rename(&vault, &away).unwrap();
        std::fs::create_dir(&vault).unwrap();
        assert_eq!(commit().unwrap_err().code, IpcErrorCode::Internal);
        std::fs::remove_dir(&vault).unwrap();
        std::fs::rename(&away, &vault).unwrap();

        let committed = commit().expect("the same candidate again");
        assert_eq!(committed.ed25519_pub, preview.projection.ed25519_pub);
        assert_eq!(commit().unwrap_err().code, IpcErrorCode::NoVault);
        let count = s.with_session(|session| Ok(session.identities().len()));
        assert_eq!(count.unwrap(), 1);
    }

    #[test]
    fn a_seed_that_was_authorized_is_refused_after_a_lock_or_a_new_passphrase() {
        let (_dir, s) = app_state();
        create_and_unlock(&s);
        let id = Uuid::parse_str(&generate(&s, "a").identity_id).unwrap();
        let current = SecretInput::new("correct horse battery staple".to_string());
        let checked = |access: &SeedAccess| {
            s.with_session(|session| access.check(&s, session))
                .map_err(|err| err.code)
        };
        let access = authorize(&s, Some(&current)).unwrap();
        s.change_vault(|vault, session| vault.rename_identity(session, id, "b".to_string()))
            .unwrap();
        assert_eq!(checked(&access), Ok(()));

        let new = SecretInput::new("another one, and long".to_string());
        s.change_vault(|vault, session| {
            let locks = vault.new_locks(UnlockMode::Passphrase)?;
            vault
                .change_protection(session, &locks, Some(&current), Some(&new))
                .map(|session| (session, ()))
        })
        .unwrap();
        assert_eq!(checked(&access), Err(IpcErrorCode::Locked));

        let access = authorize(&s, Some(&new)).unwrap();
        s.lock_session();
        let opened = s.go_live(s.unlock_generation(), |vault| vault.unlock_passphrase(&new));
        assert_eq!(opened, Ok(true));
        assert_eq!(checked(&access), Err(IpcErrorCode::Locked));
    }

    #[test]
    fn labeled_identities_returns_the_label_while_unlocked() {
        // The command's data source is `session.labeled_identities()` — when
        // unlocked it must surface the real decrypted label, paired with the id.
        let (_dir, s) = app_state();
        create_and_unlock(&s);
        let projection = generate(&s, "Work identity");

        let labeled = s
            .with_session(|session| Ok(session.labeled_identities()))
            .expect("unlocked");
        let hit = labeled
            .iter()
            .find(|(id, _)| id == &projection.identity_id)
            .expect("the generated identity is listed");
        assert_eq!(hit.1, "Work identity", "the real label is surfaced");
    }

    #[test]
    fn labeled_identities_is_locked_gated() {
        // While locked the command's `with_session` returns the locked error rather
        // than any label — defense in depth behind the pre-dispatch unlock gate.
        let (_dir, s) = app_state();
        create_and_unlock(&s);
        generate(&s, "Secret label");
        s.lock_session();

        let err = s
            .with_session(|session| Ok(session.labeled_identities()))
            .expect_err("a locked session must not yield labels");
        assert_eq!(err.code, IpcErrorCode::Locked);
    }
}
