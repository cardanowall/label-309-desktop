//! Settings commands: read and write non-secret UI preferences.
//!
//! These touch only the non-secret settings store, so they require no unlock and
//! are not sensitive operations. They are the model for how a UI preference
//! flows through the typed surface.

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager, State};

use crate::ipc::commands::{off_main, with_state};
use crate::ipc::error::IpcError;
use crate::settings::{
    resolve_system_locale, AppLocale, LocalePreference, NotificationTier, SettingsStore, Theme,
};

/// Read the persisted theme preference.
///
/// Non-secret; requires no unlock. Falls back to the default theme if no
/// preference has been saved.
#[tauri::command]
pub fn get_theme(settings: State<'_, SettingsStore>) -> Result<Theme, IpcError> {
    Ok(settings.theme())
}

/// Persist a new theme preference.
///
/// Non-secret; requires no unlock. Surfaces a write failure as a generic
/// internal error rather than leaking the underlying IO detail (which could name
/// a filesystem path) to the webview.
#[tauri::command]
pub async fn set_theme(app: AppHandle, theme: Theme) -> Result<(), IpcError> {
    off_main(&app, move |app| {
        let settings = app.state::<SettingsStore>();
        // The real cause (path, errno) is dropped here; the webview gets a generic
        // code only, never the underlying IO detail. Redacted core-side logging is a
        // later, dedicated concern — what matters now is that nothing sensitive
        // crosses the boundary.
        settings.set_theme(theme).map_err(|_| IpcError::internal())
    })
    .await
}

/// The locale state the webview needs in a single round-trip.
///
/// `preference` is the stored tri-state choice (drives the Settings selector);
/// `resolved` is the concrete locale the renderer loads a catalog for. When
/// `preference` is `System`, `resolved` is the operating system's locale mapped
/// onto the ten shipped catalogs; otherwise it is the pinned locale. The renderer
/// cannot query the OS locale itself, so the core computes `resolved` and returns
/// both together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct LocaleSettings {
    /// The stored preference, including the `System` tri-state option.
    pub preference: LocalePreference,
    /// The concrete locale the renderer loads a message catalog for.
    pub resolved: AppLocale,
}

/// Read the persisted locale preference together with its resolved concrete
/// locale.
///
/// Non-secret; requires no unlock. Returns the stored preference (for the
/// selector) and the concrete locale it resolves to (for the catalog), so the
/// renderer needs a single round-trip. Falls back to `System` (resolving to the
/// OS locale, else English) if no preference has been saved.
#[tauri::command]
pub fn get_locale(settings: State<'_, SettingsStore>) -> Result<LocaleSettings, IpcError> {
    let preference = settings.locale();
    let resolved = preference.resolve(resolve_system_locale());
    Ok(LocaleSettings {
        preference,
        resolved,
    })
}

/// Persist a new locale preference and return the freshly-resolved locale state.
///
/// Non-secret; requires no unlock. Persisting first and then returning the
/// resolved `LocaleSettings` lets the renderer load the catalog for `resolved`
/// without a second round-trip — which is what makes selecting `System` work
/// live, since the webview cannot resolve the OS locale itself. Surfaces a write
/// failure as a generic internal error rather than leaking the underlying IO
/// detail (which could name a filesystem path) to the webview, exactly as
/// `set_theme` does.
///
/// The native menu bar's app-authored labels are drawn from the native catalogue
/// for the resolved locale, so this also rebuilds the menu when the resolved
/// locale changes — the menu is otherwise built once at startup and never
/// refreshed. `AppHandle` and `State` are injected, not part of the command's
/// serialized signature, so adding the handle leaves the generated bindings
/// unchanged.
#[tauri::command]
pub async fn set_locale(
    app: AppHandle,
    preference: LocalePreference,
) -> Result<LocaleSettings, IpcError> {
    off_main(&app, move |app| {
        let settings = app.state::<SettingsStore>();
        let previous = settings.locale().resolve(resolve_system_locale());
        // Persist first; the real cause (path, errno) is dropped here so the webview
        // gets a generic code only, never the underlying IO detail.
        settings
            .set_locale(preference)
            .map_err(|_| IpcError::internal())?;
        let resolved = preference.resolve(resolve_system_locale());
        // Rebuild the native menu only on an actual change to the resolved locale (a
        // no-op re-selection, or a `System` pick that resolves to the same OS locale,
        // must not churn the menu).
        if resolved != previous {
            crate::menu::relabel(app, resolved);
        }
        Ok(LocaleSettings {
            preference,
            resolved,
        })
    })
    .await
}

/// How much the notifications of the system may say.
#[tauri::command]
pub fn get_notification_tier(
    settings: State<'_, SettingsStore>,
) -> Result<NotificationTier, IpcError> {
    Ok(settings.notification_tier())
}

/// Choose how much the notifications of the system may say.
#[tauri::command]
pub async fn set_notification_tier(app: AppHandle, tier: NotificationTier) -> Result<(), IpcError> {
    off_main(&app, move |app| {
        let settings = app.state::<SettingsStore>();
        settings
            .set_notification_tier(tier)
            .map_err(|_| IpcError::internal())
    })
    .await
}

/// How many bytes of downloaded files are kept, as a decimal STRING: the copies that
/// opened, and what downloads that broke off left to go on from.
///
/// Non-secret; requires no unlock. The size crosses the boundary as a decimal
/// string (the JS-safe-int convention the rest of the surface uses for 64-bit
/// values). The webview renders it as locale-aware human units. An IO failure
/// walking the cache is surfaced as a generic internal error, never a path.
#[tauri::command]
pub async fn get_cache_size(app: AppHandle) -> Result<String, IpcError> {
    with_state(&app, move |_, state| {
        let kept = state
            .cache()
            .total_size()
            .map_err(|_| IpcError::internal())?;
        let bytes = kept.saturating_add(state.open_scratch().unfinished_size());
        Ok(bytes.to_string())
    })
    .await
}

/// Clear the whole ciphertext cache.
///
/// Non-secret and NOT unlock-gated: it holds only public ciphertext that can be
/// downloaded again. What the window has open is not in it and is not touched.
#[tauri::command]
pub async fn clear_cache(app: AppHandle) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        let scratch = state.open_scratch();
        scratch.forget_unfinished();
        let swept = scratch.sweep();
        let cleared = state.cache().clear_all();
        swept.and(cleared).map_err(|_| IpcError::internal())
    })
    .await
}
