//! The non-secret application settings store.
//!
//! UI preferences (currently just the theme) persist as a small JSON file in the
//! per-app config directory. This store holds **only** non-secret preferences —
//! never seeds, keys, or anything the vault owns. Writes are atomic
//! ([`durable_file::replace`]) so a crash mid-write cannot truncate the file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::durable_file;

/// The renderer theme preference. A public DTO (it is a non-secret UI choice),
/// so unlike the secret types it is `Serialize`/`Deserialize`/`Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Always render the light palette.
    Light,
    /// Always render the dark palette.
    Dark,
    /// Follow the operating system's light/dark setting. The launch default.
    #[default]
    System,
}

/// Whether the system shows notifications of the app, and how much they say.
///
/// They are about records that came for one of the identities and about publishing that
/// stopped or failed. What they are about beyond that is said only in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum NotificationTier {
    /// None are shown.
    Off,
    /// They name nothing: no identity, sender or file.
    #[default]
    Generic,
    /// They name the identity that new records came for, while the vault is open.
    Detailed,
}

/// Which new versions of the app the user takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// The finished ones.
    #[default]
    Stable,
    /// Those that are tried out before they are finished as well.
    Beta,
}

/// The renderer locale preference. A public DTO (it is a non-secret UI choice),
/// so — like [`Theme`] — it is `Serialize`/`Deserialize`/`Type`. Mirrors the
/// theme tri-state: a `System` option that follows the OS plus one variant per
/// shipped catalog. This is the *stored* preference; the *resolved* concrete
/// locale the webview loads a catalog for is [`AppLocale`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum LocalePreference {
    /// Follow the operating system's preferred language. The launch default.
    #[default]
    System,
    /// English.
    En,
    /// German.
    De,
    /// Spanish.
    Es,
    /// French.
    Fr,
    /// Italian.
    It,
    /// Portuguese.
    Pt,
    /// Russian.
    Ru,
    /// Chinese.
    Zh,
    /// Japanese.
    Ja,
    /// Korean.
    Ko,
}

/// A concrete resolved locale — one of the ten catalogs the app ships, with no
/// `System` option. This is what the webview loads a message catalog for. A
/// [`LocalePreference`] resolves to exactly one of these (see
/// [`LocalePreference::resolve`] and [`resolve_system_locale`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AppLocale {
    /// English. The fallback for any unrecognized or unavailable OS locale.
    #[default]
    En,
    /// German.
    De,
    /// Spanish.
    Es,
    /// French.
    Fr,
    /// Italian.
    It,
    /// Portuguese.
    Pt,
    /// Russian.
    Ru,
    /// Chinese.
    Zh,
    /// Japanese.
    Ja,
    /// Korean.
    Ko,
}

impl LocalePreference {
    /// Resolve this preference to a concrete [`AppLocale`], given the locale the
    /// operating system reports (`system`).
    ///
    /// `System` becomes the OS locale; every pinned preference maps to its
    /// matching concrete locale. Taking the OS locale as a parameter keeps this a
    /// pure function: the single OS query lives in [`resolve_system_locale`], so
    /// this resolver is testable without touching the OS.
    #[must_use]
    pub fn resolve(self, system: AppLocale) -> AppLocale {
        match self {
            LocalePreference::System => system,
            LocalePreference::En => AppLocale::En,
            LocalePreference::De => AppLocale::De,
            LocalePreference::Es => AppLocale::Es,
            LocalePreference::Fr => AppLocale::Fr,
            LocalePreference::It => AppLocale::It,
            LocalePreference::Pt => AppLocale::Pt,
            LocalePreference::Ru => AppLocale::Ru,
            LocalePreference::Zh => AppLocale::Zh,
            LocalePreference::Ja => AppLocale::Ja,
            LocalePreference::Ko => AppLocale::Ko,
        }
    }
}

/// Resolve the operating system's preferred locale to one of the ten catalogs the
/// app ships, falling back to English when the OS locale is missing, unrecognized,
/// or the locale-less `C`/`POSIX` placeholder.
///
/// The OS reports a BCP-47 (or POSIX) tag such as `de-CH`, `pt_BR`, or `zh-Hant`;
/// only the primary subtag selects a catalog. `zh-Hant` (Traditional) therefore
/// maps to the single `zh` catalog — there is no separate Traditional variant
/// unless one is added. This is the one place that queries the OS.
#[must_use]
pub fn resolve_system_locale() -> AppLocale {
    resolve_locale_tag(sys_locale::get_locale().as_deref())
}

/// Map a raw OS locale tag (or its absence) to an [`AppLocale`].
///
/// Matching is deliberately defensive: lowercase the tag, split on both `-` and
/// `_`, take the primary subtag, and match it against the ten shipped languages.
/// The locale-less `C`/`POSIX` placeholders, an empty tag, `None`, and any
/// language we ship no catalog for all fall back to `En`. Split out from
/// [`resolve_system_locale`] as a pure function so the mapping table is
/// unit-testable without an OS query.
fn resolve_locale_tag(tag: Option<&str>) -> AppLocale {
    let Some(tag) = tag else {
        return AppLocale::En;
    };
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match primary.as_str() {
        "en" => AppLocale::En,
        "de" => AppLocale::De,
        "es" => AppLocale::Es,
        "fr" => AppLocale::Fr,
        "it" => AppLocale::It,
        "pt" => AppLocale::Pt,
        "ru" => AppLocale::Ru,
        "zh" => AppLocale::Zh,
        "ja" => AppLocale::Ja,
        "ko" => AppLocale::Ko,
        // `c`/`posix`, an empty tag, and every unshipped language land here.
        _ => AppLocale::En,
    }
}

/// Whether background record-mirror sync runs by default. The full mirror is the
/// default-on behaviour; the preference exists so a user can pause it.
pub const DEFAULT_SYNC_ENABLED: bool = true;

/// The settings as they are in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SettingsDoc {
    /// The version of the format.
    version: u32,
    theme: Theme,
    /// Whether the records are fetched in the background.
    sync_enabled: bool,
    locale: LocalePreference,
    notifications: NotificationTier,
    update_channel: UpdateChannel,
    /// Whether the app asks for new versions by itself.
    updates_automatically: bool,
}

impl Default for SettingsDoc {
    fn default() -> Self {
        Self {
            version: 1,
            theme: Theme::default(),
            sync_enabled: DEFAULT_SYNC_ENABLED,
            locale: LocalePreference::default(),
            notifications: NotificationTier::default(),
            update_channel: UpdateChannel::default(),
            updates_automatically: true,
        }
    }
}

impl SettingsDoc {
    /// The settings of a file that is there and cannot be read: as they are by default, but
    /// the app asks nobody for new versions by itself, for the user may have forbidden it.
    fn unreadable() -> Self {
        Self {
            updates_automatically: false,
            ..Self::default()
        }
    }

    /// Read every setting for itself. One that is missing, damaged, or has a value that
    /// only another version of the app knows is as it is by default, and takes no other
    /// setting with it.
    fn read(bytes: &[u8]) -> Self {
        type Fields = serde_json::Map<String, serde_json::Value>;
        fn field<T: DeserializeOwned>(fields: &mut Fields, name: &str) -> Option<T> {
            serde_json::from_value(fields.remove(name)?).ok()
        }
        let Ok(mut fields) = serde_json::from_slice::<Fields>(bytes) else {
            return Self::unreadable();
        };
        let default = Self::default();
        Self {
            version: default.version,
            theme: field(&mut fields, "theme").unwrap_or(default.theme),
            sync_enabled: field(&mut fields, "sync_enabled").unwrap_or(default.sync_enabled),
            locale: field(&mut fields, "locale").unwrap_or(default.locale),
            notifications: field(&mut fields, "notifications").unwrap_or(default.notifications),
            update_channel: field(&mut fields, "update_channel").unwrap_or(default.update_channel),
            updates_automatically: field(&mut fields, "updates_automatically")
                .unwrap_or(default.updates_automatically),
        }
    }
}

/// The settings that hold now.
#[derive(Debug)]
struct Current {
    doc: SettingsDoc,
    /// Whether they are those of the file. When it could not be read, nobody knows what else
    /// is in it, and it must not be replaced.
    is_of_file: bool,
}

/// The settings and the file they are kept in.
///
/// The file is read at the start, and once more when the app has the data folder for itself.
/// What it says from then on is what was written to it here, so a file that cannot be read
/// for a moment changes no setting. A setting changes only when the file has it: the file is
/// replaced whole, one change at a time, and never before it was read.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
    /// Shared by all clones. Held while the file is written, never across an `.await`.
    current: Arc<Mutex<Current>>,
}

impl SettingsStore {
    /// Read the settings in `config_dir`. Without a file everything is as it is by
    /// default; the first change writes one.
    #[must_use]
    pub fn new(config_dir: &Path) -> Self {
        let store = Self {
            path: config_dir.join("settings.json"),
            current: Arc::new(Mutex::new(Current {
                doc: SettingsDoc::unreadable(),
                is_of_file: false,
            })),
        };
        let _ = store.read_again();
        store
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn doc(&self) -> SettingsDoc {
        self.current().doc.clone()
    }

    /// Read the file again. Another copy of the app may have changed it, or it could not be
    /// read before.
    ///
    /// # Errors
    ///
    /// If it is there and cannot be read. The settings are then as they were.
    pub fn read_again(&self) -> std::io::Result<()> {
        self.read_into(&mut self.current())
    }

    fn read_into(&self, current: &mut Current) -> std::io::Result<()> {
        current.doc = match fs::read(&self.path) {
            Ok(bytes) => SettingsDoc::read(&bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => SettingsDoc::default(),
            Err(err) => return Err(err),
        };
        current.is_of_file = true;
        Ok(())
    }

    fn change(&self, edit: impl FnOnce(&mut SettingsDoc)) -> std::io::Result<()> {
        let mut current = self.current();
        if !current.is_of_file {
            self.read_into(&mut current)?;
        }
        let mut changed = current.doc.clone();
        edit(&mut changed);
        let mut bytes = serde_json::to_vec_pretty(&changed).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        durable_file::replace(&self.path, &bytes)?;
        current.doc = changed;
        Ok(())
    }

    /// The theme.
    #[must_use]
    pub fn theme(&self) -> Theme {
        self.doc().theme
    }

    /// Choose the theme.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_theme(&self, theme: Theme) -> std::io::Result<()> {
        self.change(|doc| doc.theme = theme)
    }

    /// The language that was chosen.
    #[must_use]
    pub fn locale(&self) -> LocalePreference {
        self.doc().locale
    }

    /// Choose the language.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_locale(&self, locale: LocalePreference) -> std::io::Result<()> {
        self.change(|doc| doc.locale = locale)
    }

    /// Whether the records are fetched in the background.
    #[must_use]
    pub fn sync_enabled(&self) -> bool {
        self.doc().sync_enabled
    }

    /// Choose whether the records are fetched in the background.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_sync_enabled(&self, enabled: bool) -> std::io::Result<()> {
        self.change(|doc| doc.sync_enabled = enabled)
    }

    /// Whether the system shows notifications of the app.
    #[must_use]
    pub fn notification_tier(&self) -> NotificationTier {
        self.doc().notifications
    }

    /// Choose whether the system shows notifications of the app.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_notification_tier(&self, tier: NotificationTier) -> std::io::Result<()> {
        self.change(|doc| doc.notifications = tier)
    }

    /// Which new versions of the app the user takes.
    #[must_use]
    pub fn update_channel(&self) -> UpdateChannel {
        self.doc().update_channel
    }

    /// Choose which new versions of the app the user takes.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_update_channel(&self, channel: UpdateChannel) -> std::io::Result<()> {
        self.change(|doc| doc.update_channel = channel)
    }

    /// Whether the app asks for new versions by itself.
    #[must_use]
    pub fn updates_automatically(&self) -> bool {
        self.doc().updates_automatically
    }

    /// Choose whether the app asks for new versions by itself.
    ///
    /// # Errors
    ///
    /// If the file cannot be written. The setting is then as it was.
    pub fn set_updates_automatically(&self, automatically: bool) -> std::io::Result<()> {
        self.change(|doc| doc.updates_automatically = automatically)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_dir() -> TempDir {
        TempDir::new().expect("temp dir")
    }

    #[test]
    fn defaults_to_system_theme_when_absent() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        assert_eq!(store.theme(), Theme::System);
    }

    #[test]
    fn set_theme_round_trips_through_disk() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        store.set_theme(Theme::Dark).expect("write theme");

        // A fresh handle over the same dir reads the persisted value, proving it
        // went to disk rather than living in memory.
        let reopened = SettingsStore::new(dir.path());
        assert_eq!(reopened.theme(), Theme::Dark);
    }

    #[test]
    fn corrupt_file_falls_back_to_default() {
        let dir = temp_dir();
        fs::write(dir.path().join("settings.json"), b"{ not valid json").unwrap();
        let store = SettingsStore::new(dir.path());
        assert_eq!(store.theme(), Theme::System);
        // And a subsequent write heals the file.
        store
            .set_theme(Theme::Light)
            .expect("overwrite corrupt file");
        assert_eq!(SettingsStore::new(dir.path()).theme(), Theme::Light);
    }

    #[test]
    fn theme_serializes_to_lowercase() {
        assert_eq!(serde_json::to_string(&Theme::System).unwrap(), "\"system\"");
        assert_eq!(serde_json::to_string(&Theme::Light).unwrap(), "\"light\"");
        assert_eq!(serde_json::to_string(&Theme::Dark).unwrap(), "\"dark\"");
    }

    #[test]
    fn defaults_to_system_locale_when_absent() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        assert_eq!(store.locale(), LocalePreference::System);
    }

    #[test]
    fn set_locale_round_trips_through_disk() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        store
            .set_locale(LocalePreference::De)
            .expect("write locale");

        // A fresh handle over the same dir reads the persisted value, proving it
        // went to disk rather than living in memory.
        let reopened = SettingsStore::new(dir.path());
        assert_eq!(reopened.locale(), LocalePreference::De);
    }

    #[test]
    fn locale_preference_serializes_to_lowercase() {
        assert_eq!(
            serde_json::to_string(&LocalePreference::System).unwrap(),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&LocalePreference::En).unwrap(),
            "\"en\""
        );
        assert_eq!(
            serde_json::to_string(&LocalePreference::Zh).unwrap(),
            "\"zh\""
        );
        // The concrete resolved locale serializes the same way.
        assert_eq!(serde_json::to_string(&AppLocale::Ko).unwrap(), "\"ko\"");
    }

    #[test]
    fn resolve_locale_tag_maps_primary_subtag() {
        // Region suffixes and both separators are stripped to the primary subtag.
        assert_eq!(resolve_locale_tag(Some("de-CH")), AppLocale::De);
        assert_eq!(resolve_locale_tag(Some("pt_BR")), AppLocale::Pt);
        // A script subtag (Traditional Chinese) still maps to the single zh catalog.
        assert_eq!(resolve_locale_tag(Some("zh-Hant")), AppLocale::Zh);
        assert_eq!(resolve_locale_tag(Some("en")), AppLocale::En);
        // The locale-less placeholders, an unknown language, an empty tag, and no
        // tag at all all fall back to English.
        assert_eq!(resolve_locale_tag(Some("C")), AppLocale::En);
        assert_eq!(resolve_locale_tag(Some("POSIX")), AppLocale::En);
        assert_eq!(resolve_locale_tag(Some("xx")), AppLocale::En);
        assert_eq!(resolve_locale_tag(Some("")), AppLocale::En);
        assert_eq!(resolve_locale_tag(None), AppLocale::En);
    }

    #[test]
    fn locale_preference_resolves_to_concrete_locale() {
        // A pinned preference ignores the OS locale.
        assert_eq!(LocalePreference::Fr.resolve(AppLocale::De), AppLocale::Fr);
        // `System` adopts whatever the OS resolved to.
        assert_eq!(
            LocalePreference::System.resolve(AppLocale::Ru),
            AppLocale::Ru
        );
    }

    /// A later version of the app may have written a value that this one does not know.
    #[test]
    fn a_setting_that_cannot_be_read_takes_no_other_with_it() {
        let dir = temp_dir();
        let written = [
            ("theme", r#""dark""#),
            ("sync_enabled", "false"),
            ("locale", r#""ja""#),
            ("notifications", r#""off""#),
            ("update_channel", r#""beta""#),
            ("updates_automatically", "false"),
        ];
        let read = |unknown: &str| {
            let fields = written.map(|(name, value)| {
                let value = if name == unknown { "[7]" } else { value };
                format!(r#""{name}":{value}"#)
            });
            let text = format!("{{{}}}", fields.join(","));
            fs::write(dir.path().join("settings.json"), text).unwrap();
            let store = SettingsStore::new(dir.path());
            [
                store.theme() == Theme::Dark,
                !store.sync_enabled(),
                store.locale() == LocalePreference::Ja,
                store.notification_tier() == NotificationTier::Off,
                store.update_channel() == UpdateChannel::Beta,
                !store.updates_automatically(),
            ]
        };
        assert_eq!(read("none"), [true; 6]);
        for (lost, (name, _)) in written.iter().enumerate() {
            let mut kept = [true; 6];
            kept[lost] = false;
            assert_eq!(read(name), kept, "{name}");
        }
    }

    /// Whoever has forbidden it is not to be asked about on the way to finding out.
    #[test]
    fn the_app_asks_nobody_by_itself_when_the_choice_cannot_be_read() {
        let dir = temp_dir();
        assert!(SettingsStore::new(dir.path()).updates_automatically());
        let file = dir.path().join("settings.json");
        fs::write(&file, b"{\"updates_automatically\": fal").unwrap();
        assert!(!SettingsStore::new(dir.path()).updates_automatically());
        // Nor when there is something there that is no file.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(!SettingsStore::new(dir.path()).updates_automatically());
    }

    #[test]
    fn a_file_that_could_not_be_read_is_not_replaced_by_what_nobody_chose() {
        let dir = temp_dir();
        let file = dir.path().join("settings.json");
        fs::create_dir(&file).unwrap();
        let store = SettingsStore::new(dir.path());
        assert!(store.set_theme(Theme::Dark).is_err());
        assert!(store.read_again().is_err());

        fs::remove_dir(&file).unwrap();
        fs::write(&file, b"{\"sync_enabled\": false}").unwrap();
        store.set_theme(Theme::Dark).unwrap();
        let read = SettingsStore::new(dir.path());
        assert_eq!((read.theme(), read.sync_enabled()), (Theme::Dark, false));
    }

    #[test]
    fn a_file_that_goes_missing_or_cannot_be_written_changes_no_setting() {
        let dir = temp_dir();
        let store = SettingsStore::new(&dir.path().join("config"));
        // There is no such folder.
        assert!(store.set_sync_enabled(false).is_err());
        assert!(store.sync_enabled());

        fs::create_dir(dir.path().join("config")).unwrap();
        store.set_sync_enabled(false).unwrap();
        fs::remove_file(dir.path().join("config/settings.json")).unwrap();
        assert!(!store.sync_enabled());
        store.set_theme(Theme::Dark).unwrap();
        assert!(!SettingsStore::new(&dir.path().join("config")).sync_enabled());
    }

    #[test]
    fn defaults_to_generic_notification_tier_when_absent() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        assert_eq!(store.notification_tier(), NotificationTier::Generic);
    }

    #[test]
    fn notification_tier_serializes_to_lowercase() {
        assert_eq!(
            serde_json::to_string(&NotificationTier::Off).unwrap(),
            "\"off\""
        );
        assert_eq!(
            serde_json::to_string(&NotificationTier::Generic).unwrap(),
            "\"generic\""
        );
        assert_eq!(
            serde_json::to_string(&NotificationTier::Detailed).unwrap(),
            "\"detailed\""
        );
    }

    #[test]
    fn set_notification_tier_round_trips_through_disk() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        store
            .set_notification_tier(NotificationTier::Detailed)
            .expect("write tier");

        // A fresh handle over the same dir reads the persisted value, proving it
        // went to disk rather than living in memory.
        let reopened = SettingsStore::new(dir.path());
        assert_eq!(reopened.notification_tier(), NotificationTier::Detailed);
    }

    #[test]
    fn writing_notification_tier_preserves_theme_sync_and_locale() {
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        // Establish non-default theme, sync, and locale, then change only the tier.
        store.set_theme(Theme::Dark).expect("write theme");
        store.set_sync_enabled(false).expect("write sync");
        store
            .set_locale(LocalePreference::Ru)
            .expect("write locale");
        store
            .set_notification_tier(NotificationTier::Off)
            .expect("write tier");

        let reopened = SettingsStore::new(dir.path());
        assert_eq!(reopened.notification_tier(), NotificationTier::Off);
        assert_eq!(reopened.theme(), Theme::Dark);
        assert!(!reopened.sync_enabled());
        assert_eq!(reopened.locale(), LocalePreference::Ru);
    }

    #[test]
    fn concurrent_theme_and_locale_writes_do_not_lose_each_other() {
        use std::thread;
        let dir = temp_dir();
        let store = SettingsStore::new(dir.path());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let theme_store = store.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..50 {
                    theme_store.set_theme(Theme::Dark).expect("write theme");
                }
            }));
            let locale_store = store.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..50 {
                    locale_store
                        .set_locale(LocalePreference::Ru)
                        .expect("write locale");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("thread joined");
        }
        // Neither setter's write clobbered the other's field.
        let reopened = SettingsStore::new(dir.path());
        assert_eq!(reopened.theme(), Theme::Dark);
        assert_eq!(reopened.locale(), LocalePreference::Ru);
    }
}
