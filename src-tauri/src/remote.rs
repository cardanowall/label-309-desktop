//! The app as a test drives it: with its own window, pages and core, and a test in the
//! place of the user, the system and the public servers.
//!
//! The test starts the app with [`FOLDER`] and [`PUBLIC_SERVERS`] in its environment and
//! writes orders to its standard input, one JSON object a line ([`Order`]). The app answers
//! those that have an answer on its standard output, and ends when the input does, so that
//! it does not outlive the test. Several of them can run side by side.
//!
//! All of this is behind the `e2e` feature, which no release can have.

use std::collections::VecDeque;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use cardanowall::verifier::fetch::{
    FetchTransport, OutboundError, ReqwestTransport, TransportAnswer, TransportRequest,
};
use serde::{Deserialize, Serialize};
use tauri::http::{header::CONTENT_SECURITY_POLICY, Response};
use tauri::webview::PageLoadEvent;
use tauri::{App, AppHandle, Manager, Runtime, WebviewWindow, WebviewWindowBuilder};

use crate::dialogs::FileKind;
use crate::native_i18n::ConfirmText;
use crate::notify::{Notice, Subject};
use crate::paths::AppPaths;

#[cfg(not(debug_assertions))]
compile_error!("the `e2e` feature lets another program drive the app, so no release has it");

/// Names the folder the app keeps everything in.
const FOLDER: &str = "CW_E2E_FOLDER";
/// Names the address that stands for every public server: what is asked of
/// `https://host/path` is asked of `<address>/host/path`.
const PUBLIC_SERVERS: &str = "CW_E2E_PUBLIC_SERVERS";
/// The file in [`FOLDER`] where every start of the app leaves its version and the number of
/// its process, on a line of their own. An app that was replaced is started again by the
/// system, and not by the test.
const STARTS: &str = "starts";
/// Set to show the window, which otherwise stays hidden.
const SHOW: &str = "CW_E2E_SHOW";

/// What a test asks of the app.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
enum Order {
    /// Run a script in the window, and answer with what it comes to.
    Run { id: u64, script: String },
    /// Give this to the next dialog that asks for files or a place. None is as if the user
    /// closed it.
    Choose { paths: Vec<PathBuf> },
    /// Give this to the next dialog that asks to confirm something.
    Confirm { answer: bool },
    /// Whether opened documents are served with the policy that keeps them in. Without it a
    /// test shows that it would notice.
    Policy { is_kept: bool },
    /// Answer with what the user was told so far outside of the window.
    Told { id: u64 },
    /// Answer with the text of the document that the window was given last.
    Document { id: u64 },
}

#[derive(Serialize)]
struct Answer {
    id: u64,
    value: serde_json::Value,
}

/// What the test has said the dialogs are answered with, and what the user is shown.
struct User {
    choices: VecDeque<Vec<PathBuf>>,
    confirmations: VecDeque<bool>,
    told: Told,
    document: Vec<u8>,
    is_policy_dropped: bool,
}

/// What the user is told outside of the window.
#[derive(Clone, Serialize)]
struct Told {
    /// What each notification was about.
    notifications: Vec<Subject>,
    /// The number on the icon of the app.
    badge: u32,
}

fn user() -> MutexGuard<'static, User> {
    static USER: Mutex<User> = Mutex::new(User {
        choices: VecDeque::new(),
        confirmations: VecDeque::new(),
        told: Told {
            notifications: Vec::new(),
            badge: 0,
        },
        document: Vec::new(),
        is_policy_dropped: false,
    });
    USER.lock().unwrap_or_else(PoisonError::into_inner)
}

// The dialogs of the system (see `dialogs`). One the test did not expect is closed: nobody
// else is there to do it.

pub(crate) async fn confirm<R: Runtime>(_: &AppHandle<R>, _: &ConfirmText) -> bool {
    user().confirmations.pop_front().unwrap_or(false)
}

pub(crate) fn choose_files<R: Runtime>(_: &AppHandle<R>) -> Vec<PathBuf> {
    user().choices.pop_front().unwrap_or_default()
}

pub(crate) fn choose_file<R: Runtime>(app: &AppHandle<R>, _: &FileKind) -> Option<PathBuf> {
    choose_files(app).into_iter().next()
}

pub(crate) fn choose_place<R: Runtime>(
    app: &AppHandle<R>,
    _: String,
    _: Option<&FileKind>,
) -> Option<PathBuf> {
    choose_files(app).into_iter().next()
}

/// Notify the user (see `notify`).
pub(crate) fn post<R: Runtime>(_: &AppHandle<R>, notice: &Notice) {
    user().told.notifications.push(notice.subject.clone());
}

/// Put the number on the icon (see `badge`).
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn put_badge<R: Runtime>(_: &WebviewWindow<R>, count: u32) -> tauri::Result<()> {
    user().told.badge = count;
    Ok(())
}

/// An opened document as the test wants it served.
pub(crate) fn served(mut document: Response<Vec<u8>>) -> Response<Vec<u8>> {
    let mut user = user();
    user.document.clone_from(document.body());
    if user.is_policy_dropped {
        document.headers_mut().remove(CONTENT_SECURITY_POLICY);
    }
    document
}

fn folder() -> PathBuf {
    std::env::var_os(FOLDER)
        .expect("a test names the folder of the app")
        .into()
}

fn note_the_start<R: Runtime>(app: &App<R>) {
    let starts = folder().join(STARTS);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(starts);
    let version = &app.package_info().version;
    // In one write, or it could be read when only a part of it is there.
    let start = format!("{version} {}\n", std::process::id());
    let noted = file
        .expect("a file for the starts")
        .write_all(start.as_bytes());
    noted.expect("the start is noted");
}

/// Where the app keeps its files (see `paths`).
pub(crate) fn folders() -> AppPaths {
    let folder = folder();
    AppPaths::new(folder.join("data"), folder.join("cache"))
}

/// The window as a test has it: out of the way, unless somebody wants to watch, never in
/// the place of the one the user of this computer works in, and with nothing kept by the
/// system from one time to the next. What the system keeps meanwhile is in the folder of the
/// app: on macOS it follows `HOME`, and elsewhere what is said here.
pub(crate) fn window<'a, R: Runtime, M: Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    let is_shown = std::env::var_os(SHOW).is_some();
    let window = window
        .visible(is_shown)
        .focused(false)
        .incognito(true)
        .data_directory(folders().cache().join("webview"));
    window.on_page_load(|_, page| {
        if page.event() == PageLoadEvent::Finished {
            PAGE.set(()).unwrap_or_default();
        }
    })
}

/// Set once the page is there. A script that is run before that is never answered.
static PAGE: OnceLock<()> = OnceLock::new();

/// Sends what is asked of a public server to the stand-in of the test.
pub(crate) struct Detour {
    to: String,
    way: ReqwestTransport,
}

impl Detour {
    pub(crate) fn new() -> Self {
        Self {
            to: std::env::var(PUBLIC_SERVERS).expect("a test names its public servers"),
            way: ReqwestTransport::new(),
        }
    }
}

impl FetchTransport for Detour {
    fn fetch(
        &self,
        url: &str,
        request: &TransportRequest<'_>,
    ) -> Result<TransportAnswer, OutboundError> {
        let (_, asked) = url.split_once("://").unwrap_or(("", url));
        self.way.fetch(&format!("{}/{asked}", self.to), request)
    }
}

/// Take the orders of the test from now on.
pub(crate) fn follow_orders<R: Runtime>(app: &mut App<R>) {
    // No icon in the Dock, and the user's own window stays in front.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    note_the_start(app);
    let (hand_on, orders) = std::sync::mpsc::channel();
    let ending = app.handle().clone();
    // Apart from what follows them, so that the end is heard of also when there never is a
    // page.
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let _ = hand_on.send(serde_json::from_str(&line).expect("an order"));
        }
        ending.exit(0);
    });
    let app = app.handle().clone();
    std::thread::spawn(move || {
        PAGE.wait();
        for order in orders {
            follow(&app, order);
        }
    });
}

fn follow<R: Runtime>(app: &AppHandle<R>, order: Order) {
    match order {
        Order::Run { id, script } => {
            let window = app.get_webview_window("main").expect("the window");
            let answered = window.eval_with_callback(script, move |value| {
                answer(id, serde_json::from_str(&value).unwrap_or_default());
            });
            answered.expect("the window runs scripts");
        }
        Order::Choose { paths } => user().choices.push_back(paths),
        Order::Confirm { answer } => user().confirmations.push_back(answer),
        Order::Policy { is_kept } => user().is_policy_dropped = !is_kept,
        Order::Told { id } => answer(id, serde_json::to_value(&user().told).expect("JSON")),
        Order::Document { id } => {
            answer(id, String::from_utf8_lossy(&user().document).into());
        }
    }
}

fn answer(id: u64, value: serde_json::Value) {
    let answer = Answer { id, value };
    println!("{}", serde_json::to_string(&answer).expect("JSON"));
}
