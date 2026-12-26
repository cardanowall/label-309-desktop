//! The menu of the app.
//!
//! It has what the app can do from the keyboard, so every shortcut of the app is defined
//! here and nowhere else: a chord does one thing, once. `CmdOrCtrl` is ⌘ on macOS and Ctrl
//! elsewhere.
//!
//! An item carries an id, and [`handle_menu_event`] does what it stands for. What happens
//! on a screen is up to the window, which is told of it with a [`MenuNavigate`]. The core
//! itself locks the vault, opens the pages of the Help menu in the browser, so that the
//! webview never goes to another site, and reloads the window in a development build.
//!
//! The items of the clipboard are those of the system, which knows what they do, and on
//! macOS so are those of the window and of the app. Elsewhere the system may have none that
//! work, so what they do is done here.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{
    AboutMetadata, Menu, MenuBuilder, MenuEvent, MenuItemBuilder, MenuItemKind, SubmenuBuilder,
};
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};
use tauri_specta::Event;

use crate::ipc::events::MenuNavigate;
use crate::native_i18n::{self, MenuStrings, NativeStrings};
use crate::settings::{resolve_system_locale, AppLocale};
use crate::state::AppState;

/// The Label 309 standard's public home, opened by Help → Standard / Spec.
const STANDARD_URL: &str = "https://label309.org";
/// The project's source home, opened by Help → GitHub.
const GITHUB_URL: &str = "https://github.com/cardanowall";

// The ids of the items.
const ID_APP_SETTINGS: &str = "app.settings";
const ID_APP_LOCK: &str = "app.lock";
const ID_APP_UPDATES: &str = "app.updates";
const ID_FILE_COMPOSE: &str = "file.compose";
const ID_FILE_SAVE: &str = "file.save";
const ID_FILE_CLOSE: &str = "file.close";
const ID_FILE_QUIT: &str = "file.quit";
const ID_EDIT_FIND: &str = "edit.find";
const ID_VIEW_PALETTE: &str = "view.palette";
const ID_VIEW_TOGGLE_THEME: &str = "view.toggle_theme";
const ID_VIEW_RELOAD: &str = "view.reload";
const ID_WINDOW_MINIMIZE: &str = "window.minimize";
const ID_WINDOW_MAXIMIZE: &str = "window.maximize";
const ID_WINDOW_CLOSE: &str = "window.close";
const ID_HELP_STANDARD: &str = "help.standard";
const ID_HELP_GITHUB: &str = "help.github";
/// Before the name of a screen.
const VIEW: &str = "view.";

/// The screens in the order of the sidebar, which ⌘1 to ⌘8 follow. The name of one is
/// also the target the window is told.
fn screens(m: &MenuStrings) -> [(&'static str, &str); 8] {
    [
        ("inbox", &m.inbox),
        ("sent", &m.sent),
        ("drafts", &m.drafts),
        ("explorer", &m.explorer),
        ("verify", &m.verify),
        ("identities", &m.identities),
        ("contacts", &m.contacts),
        ("settings", &m.settings),
    ]
}

/// Build the menu in the language of `strings`. What the items do does not depend on it.
///
/// # Errors
///
/// Propagates any error of the menu builders.
pub fn build_menu<R: Runtime>(
    handle: &AppHandle<R>,
    strings: &'static NativeStrings,
) -> tauri::Result<Menu<R>> {
    let m = &strings.menu;
    let is_mac = cfg!(target_os = "macos");
    let named = |text: &str| text.replace("{app}", &handle.package_info().name);
    let item = |id: &str, text: &str, accelerator: &str| {
        MenuItemBuilder::with_id(id, text)
            .accelerator(accelerator)
            .build(handle)
    };
    let plain = |id: &str, text: &str| MenuItemBuilder::with_id(id, text).build(handle);
    let lock = item(ID_APP_LOCK, &m.lock_now, "CmdOrCtrl+L")?;

    let compose = item(ID_FILE_COMPOSE, &m.compose, "CmdOrCtrl+N")?;
    // Of the file that was opened last.
    let save_file = plain(ID_FILE_SAVE, &m.save_file)?;
    let close_file = plain(ID_FILE_CLOSE, &m.close_file)?;
    for item in [&save_file, &close_file] {
        item.set_enabled(has_open_file(handle))?;
    }
    let mut file = SubmenuBuilder::new(handle, &m.file)
        .item(&compose)
        .separator()
        .item(&save_file)
        .item(&close_file);
    // What macOS has in the menu of the app.
    if !is_mac {
        let quit = item(ID_FILE_QUIT, &named(&m.quit), "CmdOrCtrl+Q")?;
        file = file.separator().item(&lock).separator().item(&quit);
    }
    let file = file.build()?;

    let find = item(ID_EDIT_FIND, &m.find, "CmdOrCtrl+F")?;
    let edit = SubmenuBuilder::new(handle, &m.edit)
        .undo_with_text(&m.undo)
        .redo_with_text(&m.redo)
        .separator()
        .cut_with_text(&m.cut)
        .copy_with_text(&m.copy)
        .paste_with_text(&m.paste)
        .select_all_with_text(&m.select_all)
        .separator()
        .item(&find)
        .build()?;

    let mut view = SubmenuBuilder::new(handle, &m.view);
    for (position, (screen, text)) in screens(m).into_iter().enumerate() {
        let accelerator = format!("CmdOrCtrl+{}", position + 1);
        view = view.item(&item(&format!("{VIEW}{screen}"), text, &accelerator)?);
    }
    let palette = item(ID_VIEW_PALETTE, &m.palette, "CmdOrCtrl+K")?;
    let toggle_theme = plain(ID_VIEW_TOGGLE_THEME, &m.toggle_theme)?;
    view = view.separator().item(&palette).item(&toggle_theme);
    if tauri::is_dev() {
        let reload = item(ID_VIEW_RELOAD, &m.reload, "CmdOrCtrl+R")?;
        view = view.separator().item(&reload);
    }
    let view = view.build()?;

    let window = SubmenuBuilder::new(handle, &m.window);
    let window = if is_mac {
        window
            .minimize_with_text(&m.minimize)
            .maximize_with_text(&m.zoom)
            .separator()
            .close_window_with_text(&m.close_window)
    } else {
        window
            .item(&plain(ID_WINDOW_MINIMIZE, &m.minimize)?)
            .item(&plain(ID_WINDOW_MAXIMIZE, &m.maximize)?)
            .separator()
            .item(&plain(ID_WINDOW_CLOSE, &m.close_window)?)
    };
    let window = window.build()?;

    let standard = plain(ID_HELP_STANDARD, &m.standard)?;
    let github = plain(ID_HELP_GITHUB, &m.github)?;
    let mut help = SubmenuBuilder::new(handle, &m.help)
        .item(&standard)
        .item(&github);
    let about = named(&m.about);
    let updates = plain(ID_APP_UPDATES, &m.check_for_updates)?;
    if !is_mac {
        help = help
            .separator()
            .item(&updates)
            .about_with_text(&about, Some(about_metadata(handle)));
    }
    let help = help.build()?;

    let mut menu = MenuBuilder::new(handle);
    if is_mac {
        let settings = item(ID_APP_SETTINGS, &m.settings_ellipsis, "CmdOrCtrl+,")?;
        let app = SubmenuBuilder::new(handle, &handle.package_info().name)
            .about_with_text(&about, Some(about_metadata(handle)))
            .item(&updates)
            .separator()
            .item(&settings)
            .separator()
            .services_with_text(&m.services)
            .separator()
            .hide_with_text(named(&m.hide))
            .hide_others_with_text(&m.hide_others)
            .show_all_with_text(&m.show_all)
            .separator()
            .item(&lock)
            .separator()
            .quit_with_text(named(&m.quit))
            .build()?;
        menu = menu.item(&app);
    }
    menu.items(&[&file, &edit, &view, &window, &help]).build()
}

/// Build the startup menu, used as the `.menu()` builder.
///
/// The `.menu()` builder runs during `App::build`, **before** the `PathResolver`
/// is managed, so it must not touch `app.path()` / the on-disk settings (doing so
/// panics with `state() called before manage()`). It labels the menu in the
/// operating system's locale, which needs no app state (`resolve_system_locale`
/// queries the OS directly) and is the right default. [`crate::run`]'s setup then
/// corrects the menu to the persisted locale preference once the config dir is
/// readable (before the window is shown), and `set_locale` rebuilds it on a live
/// change, both with [`relabel`].
pub fn build_menu_startup<R: Runtime>(handle: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    build_menu(handle, native_i18n::native_strings(resolve_system_locale()))
}

/// Have the menu speak `locale`. If it cannot be built, it stays as it is.
pub fn relabel<R: Runtime>(handle: &AppHandle<R>, locale: AppLocale) {
    if let Ok(menu) = build_menu(handle, native_i18n::native_strings(locale)) {
        let _ = handle.set_menu(menu);
        // The window may have told of a file while the menu was built.
        enable_file_items(handle);
    }
}

/// Whether the window shows an open file.
#[derive(Default)]
pub struct HasOpenFile(AtomicBool);

fn has_open_file<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<HasOpenFile>()
        .is_some_and(|has| has.0.load(Ordering::SeqCst))
}

/// The window shows an open file now, or none any more.
pub fn set_has_open_file<R: Runtime>(app: &AppHandle<R>, has: bool) {
    if let Some(known) = app.try_state::<HasOpenFile>() {
        known.0.store(has, Ordering::SeqCst);
    }
    enable_file_items(app);
}

/// Let the items for the open file be chosen only while there is one.
fn enable_file_items<R: Runtime>(app: &AppHandle<R>) {
    let Some(Ok(items)) = app.menu().map(|menu| menu.items()) else {
        return;
    };
    for submenu in items.iter().filter_map(MenuItemKind::as_submenu) {
        for id in [ID_FILE_SAVE, ID_FILE_CLOSE] {
            if let Some(MenuItemKind::MenuItem(item)) = submenu.get(id) {
                let _ = item.set_enabled(has_open_file(app));
            }
        }
    }
}

/// The About-dialog metadata (name + version + license), shown by the predefined
/// About item on every platform.
fn about_metadata<'a, R: Runtime>(handle: &AppHandle<R>) -> AboutMetadata<'a> {
    let app = handle.package_info();
    AboutMetadata {
        name: Some(app.name.clone()),
        version: Some(app.version.to_string()),
        license: Some("Apache-2.0".to_string()),
        ..Default::default()
    }
}

/// Do what the item that was chosen stands for.
pub fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    match event.id().as_ref() {
        ID_APP_SETTINGS => tell_window(app, "settings"),
        ID_FILE_COMPOSE => tell_window(app, "compose"),
        ID_FILE_SAVE => tell_window(app, "file.save"),
        ID_FILE_CLOSE => tell_window(app, "file.close"),
        ID_EDIT_FIND => tell_window(app, "search.focus"),
        ID_VIEW_PALETTE => tell_window(app, "palette"),
        ID_VIEW_TOGGLE_THEME => tell_window(app, "theme.toggle"),
        ID_APP_LOCK => lock_session(app),
        ID_APP_UPDATES => {
            tell_window(app, "updates");
            let app = app.clone();
            tauri::async_runtime::spawn(async move { crate::updates::check(&app).await });
        }
        ID_HELP_STANDARD => open_external(app, STANDARD_URL),
        ID_HELP_GITHUB => open_external(app, GITHUB_URL),
        ID_FILE_QUIT => app.exit(0),
        ID_WINDOW_MINIMIZE => with_window(app, WebviewWindow::minimize),
        ID_WINDOW_MAXIMIZE => with_window(app, |window| match window.is_maximized()? {
            true => window.unmaximize(),
            false => window.maximize(),
        }),
        ID_WINDOW_CLOSE => with_window(app, WebviewWindow::close),
        ID_VIEW_RELOAD => with_window(app, |window| window.eval("window.location.reload()")),
        id => {
            if let Some(screen) = id.strip_prefix(VIEW) {
                tell_window(app, screen);
            }
        }
    }
}

/// Tell the window what was chosen. There may be no window yet, and then it is dropped.
fn tell_window<R: Runtime>(app: &AppHandle<R>, target: &str) {
    let _ = MenuNavigate {
        target: target.to_string(),
    }
    .emit(app);
}

/// Lock the vault, as the `lock` command does. A menu acts on the window's thread, which
/// must not wait for whoever reads the session.
fn lock_session<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(state) = app.try_state::<AppState>() {
            state.lock_session();
            state.announce_lock_state(&app);
        }
    });
}

/// Open `url` in the user's default browser via the opener plugin. Core-side, so
/// the trusted webview is never navigated to a remote origin.
pub(crate) fn open_external<R: Runtime>(app: &AppHandle<R>, url: &'static str) {
    use tauri_plugin_opener::OpenerExt;
    let app = app.clone();
    // The system is waited for until it has the address, and the window must not wait.
    tauri::async_runtime::spawn_blocking(move || {
        // A failed open (no handler, sandbox refusal) is non-fatal: a Help link that
        // cannot launch a browser is a no-op, never a crash.
        let _ = app.opener().open_url(url, None::<&str>);
    });
}

/// Do something with the window, if there is one. If it cannot be done, nothing happens.
fn with_window<R: Runtime>(
    app: &AppHandle<R>,
    act: impl FnOnce(&WebviewWindow<R>) -> tauri::Result<()>,
) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = act(&window);
    }
}
