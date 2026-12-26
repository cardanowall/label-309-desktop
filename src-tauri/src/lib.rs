#![forbid(unsafe_code)]

//! CardanoWall Desktop — Rust core.
//!
//! The core owns everything sensitive (keys, crypto, persistence, network
//! egress); the webview is a renderer that reaches the core only through the
//! typed command surface in [`ipc`]. This file wires that surface — commands,
//! events, the lock-state gate, and the managed state — into the Tauri runtime,
//! and exposes the single builder that both the running app and the
//! bindings-export test share, so the generated TypeScript can never drift from
//! the Rust definitions.
//!
//! ## Telemetry-off posture
//!
//! This binary ships with **no** telemetry: it has no crash reporter, no error
//! DSN, no analytics beacon, and no `sentry`/GlitchTip dependency. Nothing about a
//! user's activity, identities, or content ever leaves the device by way of an
//! observability channel. The outbound HTTP is the explicit gateway/storage
//! traffic the user's own actions drive through the SDK, and the question for a new
//! version ([`updates`]), which names neither this one nor its user and which the
//! user can turn off. The single local
//! diagnostic surface is stderr, and the panic hook installed in [`run`] scrubs
//! secret-shaped material from any panic output before it is printed
//! ([`format_panic_line`] → [`crate::secret::redact_log`]). This posture is
//! asserted by a hygiene test rather than left as a comment.

// The modules are `pub` for the binary entry point and for the integration tests, which
// use this crate from outside.
pub mod archive;
pub mod badge;
pub mod board;
pub mod cache;
pub mod chain;
pub mod clipboard;
pub mod clock;
pub mod data_folder;
pub mod db;
pub mod dialogs;
pub mod disk;
pub mod downloads;
pub mod durable_file;
pub mod files;
#[cfg(test)]
pub(crate) mod fixtures;
pub mod inbox;
pub mod ipc;
pub mod menu;
pub mod native_i18n;
pub mod network;
pub mod notify;
pub mod open;
pub mod origin;
pub mod paths;
pub mod provider;
pub mod publish;
pub mod record_view;
#[cfg(feature = "e2e")]
mod remote;
pub mod replacement;
pub mod saves;
pub mod secret;
pub mod sent;
pub mod settings;
pub mod startup;
pub mod state;
pub mod stream;
pub mod supersede;
pub mod sync;
pub mod updates;
pub mod vault;
pub mod verify;
pub mod watch;
pub mod web;
pub mod worker;

use tauri::{Manager, WebviewWindowBuilder};
use tauri_specta::{collect_commands, collect_events, Builder, ErrorHandlingMode};

use crate::ipc::commands::{
    archive as archive_commands, certificate as certificate_commands,
    clipboard as clipboard_commands, contacts as contacts_commands, drafts as drafts_commands,
    explorer as explorer_commands, export as export_commands, files as files_commands, identity,
    inbox as inbox_commands, lifecycle, menu as menu_commands, open as open_commands,
    provider as provider_commands, publish as publish_commands,
    record_detail as record_detail_commands, sent as sent_commands, settings as settings_commands,
    startup as startup_commands, sync as sync_commands, updates as updates_commands,
    vault as vault_commands, verify as verify_commands,
};

use crate::settings::{resolve_system_locale, SettingsStore};
use crate::startup::Startup;
use crate::state::AppState;

/// The single source of truth for the typed IPC surface (commands + events).
///
/// Both [`run`] (which mounts it into the live app) and the bindings-export test
/// consume this one builder, so the committed `src/bindings.ts` is always
/// generated from exactly the commands and events the app actually serves. Every
/// command registered here also has a [`ipc::CommandSpec`] entry, enforced by the
/// catalogue-completeness test.
pub(crate) fn specta_builder() -> Builder<tauri::Wry> {
    with_events(Builder::<tauri::Wry>::new())
        // Every command returns `Result<T, IpcError>`, and the renderer branches
        // on the typed error (its `code` drives recovery UI). The status-tagged
        // result keeps that error in the binding's type; the throwing default
        // would erase it into an untyped promise rejection.
        .error_handling(ErrorHandlingMode::Result)
        .constant("MAX_CERTIFICATE_BYTES", verify::MAX_CERTIFICATE_BYTES)
        .commands(collect_commands![
            startup_commands::startup_status,
            startup_commands::startup_retry,
            startup_commands::startup_use_copy,
            startup_commands::startup_use_new_database,
            startup_commands::startup_show_data_folder,
            updates_commands::update_status,
            updates_commands::update_check,
            updates_commands::update_download,
            updates_commands::update_install,
            updates_commands::set_update_channel,
            updates_commands::set_updates_automatically,
            updates_commands::open_releases_page,
            menu_commands::set_has_open_file,
            lifecycle::app_version,
            lifecycle::lock_status,
            lifecycle::lock,
            settings_commands::get_theme,
            settings_commands::set_theme,
            settings_commands::get_locale,
            settings_commands::set_locale,
            settings_commands::get_notification_tier,
            settings_commands::set_notification_tier,
            settings_commands::get_cache_size,
            settings_commands::clear_cache,
            vault_commands::vault_status,
            vault_commands::create_vault,
            vault_commands::unlock_passphrase,
            vault_commands::unlock_keychain,
            vault_commands::auto_unlock,
            vault_commands::keys_withheld,
            vault_commands::ask_keychain_again,
            vault_commands::change_vault_protection,
            vault_commands::settle_vault,
            vault_commands::accept_refused_vault,
            vault_commands::set_vault_aside,
            identity::list_identities,
            identity::list_identities_labeled,
            identity::identity_record_counts,
            identity::preview_candidate_identity,
            identity::discard_candidate_identity,
            identity::reveal_candidate_seed,
            clipboard_commands::copy_seed,
            identity::export_candidate_seed_to_file,
            identity::commit_candidate_identity,
            identity::import_identity,
            identity::archive_identity,
            identity::rename_identity,
            identity::export_seed_to_file,
            identity::reveal_seed,
            provider_commands::list_providers,
            provider_commands::add_provider,
            provider_commands::update_provider,
            provider_commands::delete_provider,
            provider_commands::set_active_provider,
            provider_commands::set_provider_key,
            provider_commands::clear_provider_key,
            provider_commands::probe_provider,
            provider_commands::get_balance,
            sync_commands::sync_status,
            sync_commands::trigger_sync,
            sync_commands::set_sync_enabled,
            inbox_commands::list_inbox,
            inbox_commands::inbox_status,
            inbox_commands::trigger_inbox_scan,
            inbox_commands::set_inbox_read,
            inbox_commands::set_inbox_dismissed,
            inbox_commands::set_sender_blocked,
            inbox_commands::list_blocked_senders,
            inbox_commands::inbox_unread_count,
            open_commands::open_inbox_item,
            open_commands::open_passphrase_item,
            open_commands::open_public_item,
            open_commands::save_opened_item,
            open_commands::close_opened_item,
            open_commands::cancel_download,
            verify_commands::verify_record,
            verify_commands::check_certificate,
            verify_commands::open_in_explorer,
            files_commands::pick_files,
            files_commands::hash_file,
            drafts_commands::draft_list,
            drafts_commands::draft_load,
            drafts_commands::draft_save,
            drafts_commands::draft_put_back,
            drafts_commands::draft_delete,
            drafts_commands::composition_keep,
            drafts_commands::composition_kept,
            archive_commands::save_archive,
            archive_commands::choose_archive,
            archive_commands::open_archive,
            archive_commands::compare_archive,
            archive_commands::import_archive,
            archive_commands::close_archive,
            publish_commands::quote_request,
            publish_commands::publish_submit,
            publish_commands::publications_list,
            publish_commands::publication_outcome,
            publish_commands::publication_continue,
            publish_commands::publication_cancel,
            publish_commands::publication_place_files,
            publish_commands::publication_give_up,
            explorer_commands::explorer_browse,
            explorer_commands::explorer_record,
            record_detail_commands::record_detail,
            explorer_commands::content_hash_search,
            explorer_commands::records_of_file,
            contacts_commands::list_contacts,
            contacts_commands::add_contact,
            contacts_commands::change_contact,
            contacts_commands::delete_contact,
            sent_commands::list_sent,
            sent_commands::verify_sent_chain,
            certificate_commands::export_certificate,
            export_commands::export_record_cbor,
            export_commands::save_merkle_manifest,
        ])
}

/// Add the events the core emits. An event that is not mounted cannot be emitted, so the
/// tests that listen to one mount the same.
pub(crate) fn with_events<R: tauri::Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.events(collect_events![
        ipc::events::LockStateChanged,
        ipc::events::ProviderBalanceChanged,
        ipc::events::ProviderProbeChanged,
        ipc::events::KeysWithheldChanged,
        ipc::events::SyncStatusChanged,
        ipc::events::RecordsChanged,
        ipc::events::InboxScanChanged,
        ipc::events::InboxChanged,
        ipc::events::SentLifecycleChanged,
        ipc::events::PublicationsChanged,
        ipc::events::ArchiveTaken,
        ipc::events::PublicationAnswered,
        ipc::events::PublishProgressChanged,
        ipc::events::FilesDropped,
        ipc::events::FilesNotTaken,
        ipc::events::DownloadProgressChanged,
        ipc::events::MenuNavigate,
        ipc::events::NotificationOpened,
        ipc::events::UpdateStatusChanged,
    ])
}

/// Format a scrubbed panic line: `panic at <location>: <redacted>`.
///
/// Factored out of the panic hook so the redaction wiring is directly testable:
/// the hook emits exactly this string, and running the raw payload through
/// [`crate::secret::redact_log`] is what keeps a secret-shaped value (a seed, a
/// wrapped key, a recipient) out of the printed output.
pub(crate) fn format_panic_line(location: &str, payload: &str) -> String {
    format!(
        "panic at {location}: {}",
        crate::secret::redact_log(payload)
    )
}

/// Install a panic hook that **replaces** the default payload-output path — it
/// does not chain the default hook first, which would print the raw payload
/// before the scrubbed one. It extracts the payload string, runs it through
/// [`crate::secret::redact_log`], and prints only the scrubbed
/// [`format_panic_line`]. No crash uploader exists (telemetry-off), so the hook
/// only sanitizes local stderr output; it does not alter unwind behaviour.
fn install_redacting_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let location = info
            .location()
            .map(|l| l.to_string())
            .unwrap_or_else(|| "<unknown location>".to_string());
        eprintln!("{}", format_panic_line(&location, &payload));
    }));
}

/// Boot the desktop application.
pub fn run() {
    // Install the secret-scrubbing panic hook before anything can panic, so a
    // panic payload can never spill a seed / key / recipient to stderr.
    install_redacting_panic_hook();

    let builder = specta_builder();

    let app = tauri::Builder::default();
    // The two plugins that reach beyond the folder of the app. A test has several apps side
    // by side, and none of them is the user's.
    #[cfg(not(feature = "e2e"))]
    let app = app
        // A second launch raises the window of the first and ends. It must be the
        // first plugin, so that the second process stops before it does anything
        // else. This is a convenience, not the guard: what keeps two processes
        // from writing the same files is the claim on the data folder.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            raise_main_window(app);
        }))
        // Persist the main window's size + position across launches. Registered
        // BEFORE the window is created (below, in `setup`) so its window-created
        // hook restores the saved geometry as the window comes up; it saves via
        // Rust-side window event hooks on move/resize/exit. The renderer never
        // invokes a plugin command (no `restore_state`/`save_window_state` from
        // JS), so the main-window capability grants it no permission. The window's
        // configured `minWidth`/`minHeight` still clamp any restored geometry.
        .plugin(tauri_plugin_window_state::Builder::default().build());

    app
        // The dialog plugin backs the native, unforgeable confirmation a
        // sensitive operation requires (a real OS dialog the renderer cannot
        // fake) and the core-side seed-export save dialog.
        .plugin(tauri_plugin_dialog::init())
        // The opener plugin opens external Help links (the Label 309 standard,
        // GitHub) in the system browser. It is invoked ONLY core-side, from the
        // menu event handler — never exposed to the webview — so the trusted UI is
        // never navigated to a remote origin.
        .plugin(tauri_plugin_opener::init())
        // The notifications (see `notify`). The core posts them itself: the webview is
        // given no permission to.
        .plugin(tauri_plugin_notification::init())
        // New versions (see `updates`). The webview is given no permission to it.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(menu::HasOpenFile::default())
        .menu(menu::build_menu_startup)
        .on_menu_event(menu::handle_menu_event)
        .invoke_system(include_str!("ipc/bridge.js"))
        // Every command passes one gate before it runs: it has to come from a page of
        // the app, and one that needs the vault open is refused while it is locked.
        .invoke_handler(ipc::enforce::guarded_invoke_handler(
            builder.invoke_handler(),
        ))
        // The `stream://` custom protocol: how verified plaintext reaches the
        // webview. No command returns plaintext bytes; an open item is held in the
        // core, and the webview points an element at `stream://localhost/<token>`.
        // A token that opens nothing (closed, or from before a lock) gets a 404.
        // The answer may have to be read from the disk, so it is put together away
        // from the main thread, which draws the window.
        .register_asynchronous_uri_scheme_protocol("stream", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let answer = match app.try_state::<AppState>() {
                    Some(state) => stream::serve_request(state.opened(), &request),
                    // The app's data is not open, so no item can be.
                    None => stream::not_found(),
                };
                #[cfg(feature = "e2e")]
                let answer = remote::served(answer);
                responder.respond(answer);
            });
        })
        // The window hears from the system where something is dragged over it. Which files
        // are dropped, it hears from the core.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position }) =
                event
            {
                files_commands::dropped(window.app_handle(), paths, *position);
            }
        })
        // A page that loads knows nothing of what the one before it had open.
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Started {
                if let Some(state) = webview.try_state::<AppState>() {
                    state.forget_page();
                }
            }
        })
        .setup(move |app| {
            // A mount failure (an invalid plugin name, two events sharing one wire
            // name) leaves no typed event registered, so it aborts startup rather
            // than running an app whose core can no longer emit to the renderer.
            builder.mount_events(app)?;

            // The settings come first and on their own: the window, the menu, and
            // the recovery screen need the theme and the language even when the
            // rest of the data does not open.
            #[cfg(not(feature = "e2e"))]
            let paths = paths::AppPaths::of_app(app.handle())?;
            #[cfg(feature = "e2e")]
            let paths = remote::folders();
            let settings = SettingsStore::new(paths.data());
            // The startup menu was labeled in the OS locale because the
            // `PathResolver` was not yet managed when `.menu()` ran. Now that the
            // settings are readable, correct the menu to the persisted locale
            // preference when it resolves to a different language, before the window
            // is shown (so there is no visible relabel).
            let resolved_locale = settings.locale().resolve(resolve_system_locale());
            if resolved_locale != resolve_system_locale() {
                menu::relabel(app.handle(), resolved_locale);
            }
            app.manage(settings.clone());
            notify::follow_clicks(app.handle());

            // They need none of the data: an app that cannot open it can still be replaced
            // by one that can.
            app.manage(updates::Updates::new(app.handle()));
            updates::begin(app.handle());

            // The data itself opens when the webview first asks about it, with the
            // window already there to show the progress or the reason it failed.
            app.manage(Startup::new(paths, settings));

            // The only lock triggers are the explicit Lock button (the `lock`
            // command) and app exit — there is no idle auto-lock and no OS
            // sleep/suspend hook. Everyday use is silent: the vault auto-unlocks
            // from the OS keychain at startup and stays unlocked until the user
            // locks it. Each lock funnels through the one zeroizing path
            // (`AppState::lock_session`), which drops the session and bumps the
            // unlock generation.

            // Build the main window from its config, attaching the navigation
            // guards. The window is declared with `"create": false` in
            // `tauri.conf.json` so we own its creation here and can deny remote
            // navigation and `window.open` — guarantees the static config cannot
            // express.
            let window_config = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .cloned()
                .expect("main window must be declared in tauri.conf.json");

            let window = WebviewWindowBuilder::from_config(app, &window_config)?;
            #[cfg(feature = "e2e")]
            let window = remote::window(window);
            window
                .on_navigation(origin::may_show)
                // Deny every webview-initiated new window: the app is a single
                // trusted surface and never opens popups. External links are
                // opened in the system browser through a dedicated command later,
                // never by handing the webview a new window.
                .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny)
                .build()?;

            #[cfg(feature = "e2e")]
            remote::follow_orders(app);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building CardanoWall Desktop")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, .. } if updates::keeps_open(app) => {
                api.prevent_exit();
            }
            tauri::RunEvent::Exit => leave(app),
            _ => {}
        });
}

/// Close everything before the process ends.
pub(crate) fn leave<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    startup::close(app);
    // Release the OS credential store (the default store is a process-global static; not
    // releasing it leaks the backend handle).
    vault::keychain::release_native_store();
}

/// Bring the main window to the front, whatever state it is in.
fn raise_main_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::{format_panic_line, specta_builder};

    /// A planted secret must never survive to a log line or a panic output. Both
    /// the audited log sites and the panic hook route their text through
    /// [`crate::secret::redact_log`]; the panic hook emits exactly
    /// [`format_panic_line`]. This plants canaries shaped like the material a stray
    /// log or panic payload could spill — a seed backup and a long
    /// wrapped-key/ciphertext-derived blob standing in for a leaked plaintext value
    /// — and asserts neither reaches the scrubbed output.
    ///
    /// A plaintext filename with ordinary separators (`.`, spaces) is a different
    /// class: it is kept out of logs by the log-site convention that never formats
    /// it (audited in C1), not by this shape-based backstop. So the filename canary
    /// here is deliberately an undelimited token, the shape the backstop is
    /// responsible for.
    #[test]
    fn a_planted_secret_never_reaches_log_or_panic_output() {
        let seed_canary = "L309-SEED-1QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7LCANARYSEED";
        // An undelimited long token standing in for a plaintext-derived value (a
        // wrapped key, a content digest, a filename with no separators).
        let plaintext_canary = "CANARYPLAINTEXTfilename4a1f9c8e7d6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f10";

        // The shape of a careless log line that interpolates both directly.
        let careless =
            format!("open failed: seed={seed_canary} value={plaintext_canary} (aborting)");

        // Every risky log site scrubs its text through redact_log before emission.
        let scrubbed = crate::secret::redact_log(&careless);
        assert!(
            !scrubbed.contains("CANARY"),
            "redact_log left a canary in the log line: {scrubbed}"
        );

        // The panic hook emits exactly this line; prove it, too, carries no canary,
        // and that it replaces (not chains) the payload — the format is fixed.
        let panic_line = format_panic_line("src/example.rs:42:7", &careless);
        assert!(
            !panic_line.contains("CANARY"),
            "the panic line leaked a canary: {panic_line}"
        );
        assert!(
            panic_line.starts_with("panic at src/example.rs:42:7: "),
            "the panic line keeps its fixed prefix: {panic_line}"
        );

        // Boundary pin: redact_log is a shape-based backstop for secret-SHAPED
        // tokens only. It deliberately does NOT mask an ordinary, separator-bearing
        // filename or sentence (no shape distinguishes those from normal prose) --
        // decrypted names are kept out of logs by the log-site convention (C1: no
        // site formats decrypted content), not by this backstop. Assert the
        // boundary so no reader mistakes redact_log for a filename scrubber and so
        // it never over-masks ordinary text.
        let ordinary_filename = "tax return 2026.pdf";
        assert_eq!(
            crate::secret::redact_log(ordinary_filename),
            ordinary_filename,
            "redact_log must leave ordinary text untouched; filenames are kept out by the log-site audit, not this backstop"
        );
    }

    /// The committed `src/bindings.ts` must match what the current Rust command
    /// surface generates, so the TypeScript types can never silently drift from
    /// the commands and events the app actually serves. This regenerates the
    /// bindings into a temporary file and compares them against the committed
    /// copy, failing on any difference. Run `REGENERATE_BINDINGS=1 cargo test` to
    /// rewrite the committed file after changing a command, then commit it.
    #[test]
    fn ipc_bindings_are_current() {
        let out_dir = std::env::temp_dir().join("cardanowall-desktop-bindings");
        std::fs::create_dir_all(&out_dir).expect("create bindings temp dir");
        let generated_path = out_dir.join("bindings.ts");
        specta_builder()
            .export(specta_typescript::Typescript::default(), &generated_path)
            .expect("failed to export TypeScript bindings");
        let generated = std::fs::read_to_string(&generated_path).expect("read generated bindings");

        if std::env::var_os("REGENERATE_BINDINGS").is_some() {
            std::fs::write("../src/bindings.ts", &generated).expect("write committed bindings");
            return;
        }

        let committed = include_str!("../../src/bindings.ts");
        assert_eq!(
            generated, committed,
            "IPC bindings are out of date; run `REGENERATE_BINDINGS=1 cargo test` and commit \
             src/bindings.ts"
        );
    }
}
