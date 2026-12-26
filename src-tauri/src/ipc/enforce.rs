//! The gate every command passes, and the confirmation of what is sensitive.
//!
//! ## One gate before any command runs
//!
//! No command is trusted to check for itself who calls it and when.
//! [`guarded_invoke_handler`] wraps the `tauri-specta` invoke handler and refuses
//!
//! - every command that does not come from a page of the app (see [`crate::origin`]);
//! - with [`IpcError::not_ready`], every command that needs the app's data while the
//!   data is not open (see [`crate::startup`]);
//! - with [`IpcError::locked`], every command that the [`catalogue`](super::catalogue)
//!   declares as `requires_unlock` while the vault is locked. No command can ship
//!   without an entry there, which a test sees to.
//!
//! It refuses early and holds nothing: the vault may be locked while a command runs. A
//! command that works with what is in the vault gets it from the
//! [`AppState`] and looks at the unlock generation before its outcome is put to use.
//!
//! ## Sensitive operations — a native, unforgeable confirmation
//!
//! A sensitive operation (publish, sign, export a seed, save plaintext, delete)
//! must be confirmed by the user through a **native OS dialog**, not a button the
//! renderer draws — a compromised webview can fake its own UI but cannot fake the
//! OS confirmation. [`confirm_sensitive`] shows that dialog ([`dialogs::confirm`])
//! and maps the outcome to a result the command honours. The
//! command body names the action with a core-internal [`SensitiveActionKind`];
//! the disclosure title/message is then resolved from the embedded native
//! catalogue for the user's active locale, so the wording is core-authored and a
//! compromised webview can neither forge nor weaken it. The confirmation is
//! invoked in the command body (where the typed arguments and the action kind
//! live) rather than in the pre-dispatch check; the catalogue's `sensitive` flag
//! records which commands must do so.

use tauri::ipc::Invoke;
use tauri::{AppHandle, Manager as _, Runtime};

use crate::dialogs;
use crate::ipc::error::IpcError;
use crate::native_i18n::{native_strings_for, SensitiveActionKind};
use crate::origin;
use crate::settings::SettingsStore;
use crate::state::AppState;

/// Require native confirmation for a sensitive operation.
///
/// Shows an OS-native Yes/No dialog and returns `Ok(())` only if the user confirms; anything else maps to
/// [`IpcError::confirmation_denied`]. The renderer cannot satisfy this by drawing
/// its own button — the dialog is owned by the OS.
///
/// The command body passes a [`SensitiveActionKind`], never the wording: the
/// disclosure title/message is resolved here from the embedded native catalogue
/// for the user's active locale (read from the managed settings store), so the
/// text is core-authored and cannot be forged or weakened by a compromised
/// webview.
///
/// # Errors
///
/// Returns [`IpcError::confirmation_denied`] if the user declines or the dialog
/// could not be completed.
pub async fn confirm_sensitive<R: Runtime>(
    app: &AppHandle<R>,
    kind: SensitiveActionKind,
) -> Result<(), IpcError> {
    // Resolve the disclosure text from the embedded catalogue for the active
    // locale. `native_strings*` return `'static`, so the resolved reference does
    // not borrow the transient `State` guard.
    let strings = native_strings_for(&app.state::<SettingsStore>());
    if dialogs::confirm(app, kind.confirm_text(strings)).await {
        Ok(())
    } else {
        Err(IpcError::confirmation_denied())
    }
}

/// What the gate needs to know about the core when a command arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoreState {
    /// The app's data is not open, so there is no [`AppState`].
    NotReady,
    /// The data is open and the vault is locked.
    Locked,
    /// The data is open and the vault is unlocked.
    Unlocked,
}

/// Decide whether an invoked command may be dispatched.
///
/// Pure and catalogue-driven, so it is unit-testable without a running webview:
/// the wrapper below feeds it the live command name and core state. A command
/// that is not in the catalogue (Tauri core/plugin) is none of the gate's
/// business.
///
/// # Errors
///
/// [`IpcError::not_ready`] while the data is not open, for every command that
/// needs it, and [`IpcError::locked`] for a `requires_unlock` command while the
/// vault is locked.
fn check_gate(command: &str, core: CoreState) -> Result<(), IpcError> {
    let Some(spec) = super::catalogue().iter().find(|spec| spec.name == command) else {
        return Ok(());
    };
    match core {
        CoreState::NotReady if !super::works_before_start(command) => Err(IpcError::not_ready()),
        CoreState::Locked if spec.requires_unlock => Err(IpcError::locked()),
        _ => Ok(()),
    }
}

/// Wrap the `tauri-specta` invoke handler with the gate described above. A command that
/// may run falls through to the inner handler.
pub fn guarded_invoke_handler<R, F>(inner: F) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static
where
    R: Runtime,
    F: Fn(Invoke<R>) -> bool + Send + Sync + 'static,
{
    move |invoke| {
        if origin::of_app(invoke.message.headers()).is_none() {
            invoke.resolver.reject(IpcError::internal());
            return true;
        }
        let command = invoke.message.command().to_string();
        let core = match invoke.message.webview_ref().try_state::<AppState>() {
            None => CoreState::NotReady,
            Some(state) if state.is_unlocked() => CoreState::Unlocked,
            Some(_) => CoreState::Locked,
        };

        if let Err(err) = check_gate(&command, core) {
            invoke.resolver.reject(err);
            return true; // handled (rejected); do not dispatch.
        }

        inner(invoke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::error::IpcErrorCode;

    // The gate's decision is the security-critical part and is pure, so it is
    // tested directly against the real catalogue. The dialog-backed
    // `confirm_sensitive` needs a running app for its OS dialog and is exercised
    // through the integration build; its decline→error mapping is the only
    // branch and is trivially correct.

    fn refusal(command: &str, core: CoreState) -> Option<IpcErrorCode> {
        check_gate(command, core).err().map(|err| err.code)
    }

    #[test]
    fn a_locked_vault_refuses_exactly_the_commands_that_need_it_open() {
        for spec in crate::ipc::catalogue() {
            let expected = spec.requires_unlock.then_some(IpcErrorCode::Locked);
            assert_eq!(
                refusal(spec.name, CoreState::Locked),
                expected,
                "{}",
                spec.name
            );
            assert_eq!(
                refusal(spec.name, CoreState::Unlocked),
                None,
                "{}",
                spec.name
            );
        }
        assert_eq!(
            refusal("export_seed_to_file", CoreState::Locked),
            Some(IpcErrorCode::Locked)
        );
    }

    #[test]
    fn before_the_data_is_open_there_is_only_the_recovery_screen_and_new_versions() {
        let allowed: Vec<&str> = crate::ipc::catalogue()
            .iter()
            .map(|spec| spec.name)
            .filter(|name| refusal(name, CoreState::NotReady).is_none())
            .collect();
        assert_eq!(
            allowed,
            [
                "startup_status",
                "startup_retry",
                "startup_use_copy",
                "startup_use_new_database",
                "startup_show_data_folder",
                "update_status",
                "update_check",
                "update_download",
                "update_install",
                "set_update_channel",
                "set_updates_automatically",
                "open_releases_page",
                "app_version",
                "get_locale",
            ]
        );
        assert_eq!(
            refusal("list_identities", CoreState::NotReady),
            Some(IpcErrorCode::NotReady)
        );
    }

    #[test]
    fn a_command_is_answered_only_when_a_page_of_the_app_sends_it() {
        use tauri::ipc::{CallbackFn, InvokeBody};
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
        use tauri::webview::InvokeRequest;

        #[tauri::command]
        fn ask() -> &'static str {
            "answered"
        }

        // Like in the app, opened content has a protocol of its own.
        let app = mock_builder()
            .register_uri_scheme_protocol("stream", |_, _| crate::stream::not_found())
            .invoke_handler(guarded_invoke_handler(tauri::generate_handler![ask]))
            .build(mock_context(noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        // Tauri judges by the address, and lets everything through that the app serves; the
        // header is all that a command gets of it.
        let sent_from = |origin: Option<&str>| {
            let mut headers = tauri::http::HeaderMap::new();
            if let Some(origin) = origin {
                headers.insert(tauri::http::header::ORIGIN, origin.parse().unwrap());
            }
            let request = InvokeRequest {
                cmd: "ask".to_string(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: origin::APP_ORIGIN.parse().unwrap(),
                body: InvokeBody::default(),
                headers,
                invoke_key: INVOKE_KEY.to_string(),
            };
            get_ipc_response(&window, request)
        };
        let answer = sent_from(Some(origin::APP_ORIGIN)).unwrap();
        assert_eq!(answer.deserialize::<String>().unwrap(), "answered");
        for other in [Some("stream://localhost"), Some("null"), None] {
            let refused = sent_from(other).unwrap_err();
            assert_eq!(refused["code"], "internal", "{other:?}");
        }
    }

    #[test]
    fn of_tauri_itself_the_window_may_only_ask_for_events_and_to_be_moved() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/main.json")).unwrap();
        assert_eq!(
            capability["permissions"],
            serde_json::json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "core:window:allow-start-dragging",
                "core:window:allow-internal-toggle-maximize"
            ])
        );
        assert!(capability.get("remote").is_none());
        let files = std::fs::read_dir("capabilities").unwrap();
        let capabilities = files.filter(|file| {
            let path = file.as_ref().unwrap().path();
            path.extension().is_some_and(|ext| ext == "json")
        });
        assert_eq!(capabilities.count(), 1);
    }

    #[test]
    fn a_command_outside_the_catalogue_is_not_gated() {
        for core in [CoreState::NotReady, CoreState::Locked, CoreState::Unlocked] {
            assert_eq!(refusal("plugin:event|listen", core), None);
        }
    }

    /// A sensitive action's disclosure text is resolved from the core-authored
    /// catalogue, keyed by the action KIND — never supplied by a caller. This
    /// pins that resolution to the shipped English wording for a representative
    /// variant, so a command shows a faithful, specific prompt. The kind is a
    /// core-internal enum, so a compromised webview cannot pick or forge the text.
    #[test]
    fn sensitive_action_kind_resolves_core_authored_text() {
        use crate::native_i18n::native_strings;
        use crate::settings::AppLocale;

        let text = SensitiveActionKind::ExportSeed.confirm_text(native_strings(AppLocale::En));
        assert_eq!(text.title, "Export seed backup");
        assert_eq!(
            text.message,
            "Save this identity's secret seed to a file? Anyone with the file can use the identity."
        );
    }
}
