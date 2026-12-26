//! The embedded native-chrome string catalog.
//!
//! The application's OS-level chrome — the native menu bar, the native
//! confirmation dialogs, and the native file-dialog filter labels — is drawn by
//! the operating system from strings the Rust core supplies, so those strings
//! live here rather than in the webview message catalog. Two reasons keep them
//! core-side:
//!
//! - The confirmation-dialog text is a **security disclosure**: it is what the
//!   user reads before authorizing a seed export or a plaintext save. A
//!   compromised webview must never be able to author or weaken it, so the text
//!   is embedded in the binary and selected by a core-internal
//!   [`SensitiveActionKind`] that never crosses the IPC boundary.
//! - The menu and file-dialog labels are rendered by the OS from Rust, never by
//!   the renderer, so shipping them to the webview would be dead weight.
//!
//! Each of the ten shipped locales has a JSON catalog embedded with
//! [`include_str!`]; [`native_strings`] parses one on first use and caches it for
//! the process. The typed [`NativeStrings`] schema (with
//! `#[serde(deny_unknown_fields)]` throughout) is the parse-time guarantee that a
//! catalog is complete and carries no stray keys; the tests add exact key-set
//! parity against English and a non-empty check for every string.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::settings::{resolve_system_locale, AppLocale, SettingsStore};

/// The complete set of native-chrome strings for one locale.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeStrings {
    /// The app-authored native menu-bar labels.
    pub menu: MenuStrings,
    /// The confirmation-dialog title/message pairs, one per sensitive action.
    pub confirm: ConfirmStrings,
    /// The native file-dialog filter labels.
    pub file_filter: FileFilterStrings,
    /// What the notifications say.
    pub notification: NotificationStrings,
    /// What the file that a seed is saved in says.
    pub seed_file: SeedFileStrings,
}

/// What the file that a seed is saved in says around the keys and the seed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedFileStrings {
    /// The first line.
    pub title: String,
    /// What the file is, and that it is to be kept to oneself.
    pub intro: String,
    /// Before the name of the identity.
    pub label: String,
    /// Before the beginning of its signing key.
    pub fingerprint: String,
    /// Before the day it was created.
    pub created: String,
    /// Over what anyone may have.
    pub public_header: String,
    /// What that is for.
    pub public_intro: String,
    /// Over the hybrid post-quantum address.
    pub post_quantum_address: String,
    /// Over the classical address.
    pub classical_address: String,
    /// Over the signing key.
    pub signing_key: String,
    /// Over what nobody else may have.
    pub secret_header: String,
    /// Why nobody may.
    pub secret_warning: String,
    /// Over the seed.
    pub seed: String,
}

/// What the notifications say. Their title is the name of the app, which is not
/// translated. `{label}` stands for the name of an identity.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationStrings {
    /// A record came.
    pub record: String,
    /// Several records came.
    pub records: String,
    /// A record came for the identity `{label}`.
    pub record_for: String,
    /// Several records came for the identity `{label}`.
    pub records_for: String,
    /// A record that was sent will not be published.
    pub not_published: String,
    /// A publication goes no further without the user.
    pub publication_stopped: String,
}

/// The labels of the native menu bar. `{app}` stands for the name of the app.
///
/// The items that every app has are here too: the system knows what they do, but calls
/// them what it is told.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuStrings {
    /// The macOS App-menu "Settings…" item.
    pub settings_ellipsis: String,
    /// The item that asks for a new version of the app.
    pub check_for_updates: String,
    /// The item that locks the vault.
    pub lock_now: String,
    /// The File submenu title.
    pub file: String,
    /// The File → Compose item.
    pub compose: String,
    /// The File → Save File… item.
    pub save_file: String,
    /// The File → Close File item.
    pub close_file: String,
    /// The Edit submenu title.
    pub edit: String,
    /// The Edit → Find / Search item.
    pub find: String,
    /// The View submenu title.
    pub view: String,
    /// The View → Inbox item.
    pub inbox: String,
    /// The View → Sent item.
    pub sent: String,
    /// The View → Explorer item.
    pub explorer: String,
    /// The View → Identities item.
    pub identities: String,
    /// The View → Settings item.
    pub settings: String,
    /// The View → Drafts item.
    pub drafts: String,
    /// The View → Contacts item.
    pub contacts: String,
    /// The View → Verify item.
    pub verify: String,
    /// The View → Command Palette… item.
    pub palette: String,
    /// The View → Toggle Theme item.
    pub toggle_theme: String,
    /// The View → Reload item (dev builds only).
    pub reload: String,
    /// The Window submenu title.
    pub window: String,
    /// The Help submenu title.
    pub help: String,
    /// The Help → Label 309 Standard item.
    pub standard: String,
    /// The Help → GitHub item.
    pub github: String,
    /// The Edit → Undo item.
    pub undo: String,
    /// The Edit → Redo item.
    pub redo: String,
    /// The Edit → Cut item.
    pub cut: String,
    /// The Edit → Copy item.
    pub copy: String,
    /// The Edit → Paste item.
    pub paste: String,
    /// The Edit → Select All item.
    pub select_all: String,
    /// The item that says what `{app}` is.
    pub about: String,
    /// The submenu that macOS fills.
    pub services: String,
    /// The item that hides `{app}` on macOS.
    pub hide: String,
    /// The item that hides the other apps on macOS.
    pub hide_others: String,
    /// The item that shows all apps on macOS.
    pub show_all: String,
    /// The item that ends `{app}`.
    pub quit: String,
    /// The Window → Minimize item.
    pub minimize: String,
    /// The Window → Maximize item.
    pub maximize: String,
    /// What macOS calls Maximize.
    pub zoom: String,
    /// The Window → Close Window item.
    pub close_window: String,
}

/// A native confirmation dialog's title and body text.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmText {
    /// The dialog title (short).
    pub title: String,
    /// The dialog body: a plain-language disclosure of what will happen.
    pub message: String,
}

/// The title/message pair for every sensitive action, selected by
/// [`SensitiveActionKind`]. Each field corresponds to exactly one enum variant,
/// so the compiler keeps the two in lockstep.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmStrings {
    /// Remove a gateway provider connection + its saved key.
    pub remove_provider: ConfirmText,
    /// Remove one that has not said yet what became of a record.
    pub remove_unanswered_provider: ConfirmText,
    /// Save (or rotate) a gateway API key in the OS keychain.
    pub save_gateway_key: ConfirmText,
    /// Remove a gateway API key from the OS keychain.
    pub remove_gateway_key: ConfirmText,
    /// Create a new identity in the vault.
    pub create_identity: ConfirmText,
    /// Import an identity from a seed.
    pub import_identity: ConfirmText,
    /// Archive an identity.
    pub archive_identity: ConfirmText,
    /// Restore an identity from the archive.
    pub restore_identity: ConfirmText,
    /// Rename an identity.
    pub rename_identity: ConfirmText,
    /// Export an identity's secret seed to a file.
    pub export_seed: ConfirmText,
    /// Reveal an identity's secret seed on screen.
    pub reveal_seed: ConfirmText,
    /// Change the vault's protector mode (re-encrypts every seed).
    pub change_vault_protection: ConfirmText,
    pub accept_older_vault: ConfirmText,
    pub accept_unknown_vault: ConfirmText,
    pub set_vault_aside: ConfirmText,
    /// Save a decrypted file to disk.
    pub save_file: ConfirmText,
    /// Save a decrypted file whose type may be unsafe to disk.
    pub save_unsafe_file: ConfirmText,
    /// Save a public (never-encrypted) file to disk.
    pub save_public_file: ConfirmText,
    /// Save an archive with identities or API keys in it.
    pub save_archive: ConfirmText,
    /// Take the identities or API keys of an archive over.
    pub import_archive: ConfirmText,
}

/// The native file-dialog filter labels (the human-readable name beside the
/// extension in the OS save/open dialog).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileFilterStrings {
    /// The seed-backup save filter (`.txt`).
    pub seed_backup: String,
    /// The decrypted-file save filter (the detected extension).
    pub decrypted_file: String,
    /// The public (never-encrypted) file save filter (the detected extension).
    pub public_file: String,
    /// The inclusion-certificate save/open filter (`.json`).
    pub inclusion_certificate: String,
    /// The record-CBOR export filter (`.cbor`).
    pub label309_record: String,
    /// The Merkle leaves-list manifest save filter (`.cbor`).
    pub merkle_manifest: String,
    /// The filter for archives of the user's data.
    pub archive: String,
}

/// Which sensitive action a native confirmation is gating.
///
/// This is a **core-internal** selector: it is constructed only at the sensitive
/// command call sites and is deliberately NOT `Deserialize` and not part of any
/// IPC DTO, so a compromised webview cannot pick or forge the disclosure text —
/// it only ever names an action whose exact wording the core owns in the embedded
/// catalog. Adding a variant here is paired with a field on [`ConfirmStrings`],
/// so the compiler forces both halves to stay in lockstep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitiveActionKind {
    /// Remove a gateway provider connection + its saved key.
    RemoveProvider,
    /// Remove one that has not said yet what became of a record that was sent to it.
    RemoveUnansweredProvider,
    /// Save (or rotate) a gateway API key in the OS keychain.
    SaveGatewayKey,
    /// Remove a gateway API key from the OS keychain.
    RemoveGatewayKey,
    /// Create a new identity in the vault.
    CreateIdentity,
    /// Import an identity from a seed.
    ImportIdentity,
    /// Archive an identity.
    ArchiveIdentity,
    /// Restore an identity from the archive.
    RestoreIdentity,
    /// Rename an identity.
    RenameIdentity,
    /// Export an identity's secret seed to a file.
    ExportSeed,
    /// Reveal an identity's secret seed on screen.
    RevealSeed,
    /// Change what opens the vault.
    ChangeVaultProtection,
    /// Open a vault that is older than the one last used here.
    AcceptOlderVault,
    /// Open a vault of which it cannot be told whether it is the one last used here.
    AcceptUnknownVault,
    /// Move a vault that does not open aside.
    SetVaultAside,
    /// Save a decrypted file to disk.
    SaveFile,
    /// Save a decrypted file whose type may be unsafe to disk.
    SaveUnsafeFile,
    /// Save a public (never-encrypted) file to disk.
    SavePublicFile,
    /// Save an archive with identities or API keys in it.
    SaveArchive,
    /// Take the identities or API keys of an archive over.
    ImportArchive,
}

impl SensitiveActionKind {
    /// Every variant, for exhaustive iteration in tests.
    #[cfg(test)]
    pub const ALL: [SensitiveActionKind; 20] = [
        Self::RemoveProvider,
        Self::RemoveUnansweredProvider,
        Self::SaveGatewayKey,
        Self::RemoveGatewayKey,
        Self::CreateIdentity,
        Self::ImportIdentity,
        Self::ArchiveIdentity,
        Self::RestoreIdentity,
        Self::RenameIdentity,
        Self::ExportSeed,
        Self::RevealSeed,
        Self::ChangeVaultProtection,
        Self::AcceptOlderVault,
        Self::AcceptUnknownVault,
        Self::SetVaultAside,
        Self::SaveFile,
        Self::SaveUnsafeFile,
        Self::SavePublicFile,
        Self::SaveArchive,
        Self::ImportArchive,
    ];

    /// Resolve this action's confirmation title/message from a locale's catalog.
    #[must_use]
    pub fn confirm_text(self, strings: &'static NativeStrings) -> &'static ConfirmText {
        let c = &strings.confirm;
        match self {
            Self::RemoveProvider => &c.remove_provider,
            Self::RemoveUnansweredProvider => &c.remove_unanswered_provider,
            Self::SaveGatewayKey => &c.save_gateway_key,
            Self::RemoveGatewayKey => &c.remove_gateway_key,
            Self::CreateIdentity => &c.create_identity,
            Self::ImportIdentity => &c.import_identity,
            Self::ArchiveIdentity => &c.archive_identity,
            Self::RestoreIdentity => &c.restore_identity,
            Self::RenameIdentity => &c.rename_identity,
            Self::ExportSeed => &c.export_seed,
            Self::RevealSeed => &c.reveal_seed,
            Self::ChangeVaultProtection => &c.change_vault_protection,
            Self::AcceptOlderVault => &c.accept_older_vault,
            Self::AcceptUnknownVault => &c.accept_unknown_vault,
            Self::SetVaultAside => &c.set_vault_aside,
            Self::SaveFile => &c.save_file,
            Self::SaveUnsafeFile => &c.save_unsafe_file,
            Self::SavePublicFile => &c.save_public_file,
            Self::SaveArchive => &c.save_archive,
            Self::ImportArchive => &c.import_archive,
        }
    }
}

/// The embedded JSON catalog for a locale.
fn raw_catalog(locale: AppLocale) -> &'static str {
    match locale {
        AppLocale::En => include_str!("../i18n/en.json"),
        AppLocale::De => include_str!("../i18n/de.json"),
        AppLocale::Es => include_str!("../i18n/es.json"),
        AppLocale::Fr => include_str!("../i18n/fr.json"),
        AppLocale::It => include_str!("../i18n/it.json"),
        AppLocale::Pt => include_str!("../i18n/pt.json"),
        AppLocale::Ru => include_str!("../i18n/ru.json"),
        AppLocale::Zh => include_str!("../i18n/zh.json"),
        AppLocale::Ja => include_str!("../i18n/ja.json"),
        AppLocale::Ko => include_str!("../i18n/ko.json"),
    }
}

/// The stable cache slot for a locale.
fn locale_index(locale: AppLocale) -> usize {
    match locale {
        AppLocale::En => 0,
        AppLocale::De => 1,
        AppLocale::Es => 2,
        AppLocale::Fr => 3,
        AppLocale::It => 4,
        AppLocale::Pt => 5,
        AppLocale::Ru => 6,
        AppLocale::Zh => 7,
        AppLocale::Ja => 8,
        AppLocale::Ko => 9,
    }
}

/// The native-chrome strings for a resolved locale, parsed once and cached.
///
/// The embedded catalogs are validated by the tests (they deserialize, carry no
/// stray keys, and are non-empty), so a parse failure here is a build-time bug,
/// not a runtime condition — hence the `expect`.
#[must_use]
pub fn native_strings(locale: AppLocale) -> &'static NativeStrings {
    static CACHE: [OnceLock<NativeStrings>; 10] = [const { OnceLock::new() }; 10];
    CACHE[locale_index(locale)].get_or_init(|| {
        serde_json::from_str(raw_catalog(locale))
            .expect("embedded native i18n catalog must deserialize")
    })
}

/// The native-chrome strings for the locale the settings store resolves to.
///
/// Reads the persisted locale preference and resolves it against the OS locale —
/// the single resolution the rest of the app uses.
#[must_use]
pub fn native_strings_for(settings: &SettingsStore) -> &'static NativeStrings {
    native_strings(settings.locale().resolve(resolve_system_locale()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_LOCALES: [AppLocale; 10] = [
        AppLocale::En,
        AppLocale::De,
        AppLocale::Es,
        AppLocale::Fr,
        AppLocale::It,
        AppLocale::Pt,
        AppLocale::Ru,
        AppLocale::Zh,
        AppLocale::Ja,
        AppLocale::Ko,
    ];

    /// The sorted set of dotted leaf paths of a JSON value.
    fn leaf_paths(value: &serde_json::Value) -> Vec<String> {
        fn walk(prefix: &str, value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (k, v) in map {
                        let next = if prefix.is_empty() {
                            k.clone()
                        } else {
                            format!("{prefix}.{k}")
                        };
                        walk(&next, v, out);
                    }
                }
                _ => out.push(prefix.to_string()),
            }
        }
        let mut out = Vec::new();
        walk("", value, &mut out);
        out.sort();
        out
    }

    /// Every (dotted-path, string-value) leaf of a JSON value; a non-string leaf
    /// yields an empty string so the non-empty check flags a wrong-typed value.
    fn leaf_strings(value: &serde_json::Value) -> Vec<(String, String)> {
        fn walk(prefix: &str, value: &serde_json::Value, out: &mut Vec<(String, String)>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (k, v) in map {
                        let next = if prefix.is_empty() {
                            k.clone()
                        } else {
                            format!("{prefix}.{k}")
                        };
                        walk(&next, v, out);
                    }
                }
                serde_json::Value::String(s) => out.push((prefix.to_string(), s.clone())),
                _ => out.push((prefix.to_string(), String::new())),
            }
        }
        let mut out = Vec::new();
        walk("", value, &mut out);
        out
    }

    fn raw_value(locale: AppLocale) -> serde_json::Value {
        serde_json::from_str(raw_catalog(locale))
            .unwrap_or_else(|e| panic!("{locale:?} catalog must be valid JSON: {e}"))
    }

    /// macOS shows its own panels only in the languages that the app names.
    #[test]
    fn the_macos_app_names_every_language() {
        let list = include_str!("../Info.plist");
        for locale in ALL_LOCALES {
            let tag = serde_json::to_value(locale).unwrap();
            // Some have the region or the script after the language.
            let begins = format!("<string>{}", tag.as_str().unwrap());
            assert!(list.contains(&begins), "{locale:?} is not named");
        }
    }

    /// (a) Every locale's embedded catalog deserializes into the typed schema.
    #[test]
    fn every_catalog_deserializes_into_native_strings() {
        for locale in ALL_LOCALES {
            let parsed: Result<NativeStrings, _> = serde_json::from_str(raw_catalog(locale));
            assert!(
                parsed.is_ok(),
                "{locale:?} catalog must deserialize into NativeStrings: {:?}",
                parsed.err()
            );
        }
    }

    /// (b) Belt-and-suspenders beyond serde: each locale's flattened key set is
    /// exactly English's — no missing keys (serde would catch that) and, with
    /// `deny_unknown_fields`, no stray keys either.
    #[test]
    fn every_catalog_has_the_english_key_set() {
        let english = leaf_paths(&raw_value(AppLocale::En));
        for locale in ALL_LOCALES {
            let keys = leaf_paths(&raw_value(locale));
            assert_eq!(
                keys, english,
                "{locale:?} catalog key set must exactly match English"
            );
        }
    }

    /// (c) Every string in every locale is non-empty (after trimming), and every
    /// leaf is actually a string.
    #[test]
    fn every_string_is_non_empty_in_every_locale() {
        for locale in ALL_LOCALES {
            for (path, value) in leaf_strings(&raw_value(locale)) {
                assert!(
                    !value.trim().is_empty(),
                    "{locale:?} string at `{path}` must be a non-empty string"
                );
            }
        }
    }

    /// (d) Every `SensitiveActionKind` variant resolves to a non-empty title and
    /// message in every locale.
    #[test]
    fn every_sensitive_action_resolves_non_empty_in_every_locale() {
        for locale in ALL_LOCALES {
            let strings = native_strings(locale);
            for kind in SensitiveActionKind::ALL {
                let text = kind.confirm_text(strings);
                assert!(
                    !text.title.trim().is_empty(),
                    "{locale:?} {kind:?} confirm title must be non-empty"
                );
                assert!(
                    !text.message.trim().is_empty(),
                    "{locale:?} {kind:?} confirm message must be non-empty"
                );
            }
        }
    }

    #[test]
    fn a_notification_for_an_identity_has_a_place_for_its_name() {
        for locale in ALL_LOCALES {
            let of = &native_strings(locale).notification;
            for named in [&of.record_for, &of.records_for] {
                assert_eq!(named.matches("{label}").count(), 1, "{locale:?}: {named}");
            }
            for plain in [
                &of.record,
                &of.records,
                &of.not_published,
                &of.publication_stopped,
            ] {
                assert!(!plain.contains('{'), "{locale:?}: {plain}");
            }
        }
    }

    #[test]
    fn an_item_about_the_app_has_a_place_for_its_name() {
        for locale in ALL_LOCALES {
            let menu = &native_strings(locale).menu;
            for named in [&menu.about, &menu.hide, &menu.quit] {
                assert_eq!(named.matches("{app}").count(), 1, "{locale:?}: {named}");
            }
        }
    }
}
