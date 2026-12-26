//! What the system tells the user of the app while they are not looking at its window: a
//! record came for one of their identities, a record they sent was not published, a
//! publication stopped and waits for them.
//!
//! The core posts these itself, so that the webview has no say in them but the choice of
//! the [`NotificationTier`]. They say as little as the user chose: a notification can be
//! read on a locked screen. A click on one brings the window to the front, and the window
//! shows what it was about.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_notification::Notification;
use tauri_specta::Event as _;

use crate::inbox::InboxArrival;
use crate::ipc::events::NotificationOpened;
use crate::native_i18n::{native_strings_for, NotificationStrings};
use crate::settings::NotificationTier;
use crate::state::AppState;

/// Under this a notification carries its subject.
const SUBJECT: &str = "subject";

/// What a notification is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Subject {
    /// Records that came to the Inbox, or, with a `tx_hash`, that one.
    Inbox { tx_hash: Option<String> },
    /// A record in Sent.
    Sent { poe_id: String },
    /// A publication that is not finished.
    Publication { id: String },
}

/// A notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) body: String,
    pub(crate) subject: Subject,
}

/// Show what a click on a notification asks for. This has to be called before one is
/// posted: a click on an earlier one is not told.
pub fn follow_clicks<R: Runtime>(app: &AppHandle<R>) {
    let Some(notifications) = app.try_state::<Notification<R>>() else {
        return;
    };
    let app = app.clone();
    let _ = notifications.on_action(move |performed| {
        let subject = performed
            .notification()
            .and_then(|notification| notification.extra().get(SUBJECT))
            .and_then(|subject| serde_json::from_value(subject.clone()).ok());
        if let (Some(subject), "tap") = (subject, performed.action_id()) {
            crate::raise_main_window(&app);
            let _ = NotificationOpened(subject).emit(&app);
        }
    });
}

/// Tell of the messages that came. `generation` is the unlock generation they were found
/// in: when the vault was locked since, no identity is named.
pub fn messages_came<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    generation: u64,
    arrivals: &[InboxArrival],
) {
    if is_wanted(app, state) {
        if let Some(notice) = of_messages(state, generation, arrivals) {
            post(app, &notice);
        }
    }
}

/// Tell that a record of Sent will not be published.
pub fn record_failed<R: Runtime>(app: &AppHandle<R>, state: &AppState, poe_id: &str) {
    if is_wanted(app, state) {
        let subject = Subject::Sent {
            poe_id: poe_id.to_string(),
        };
        let body = strings(state).not_published.clone();
        post(app, &Notice { body, subject });
    }
}

/// Tell that a publication goes no further without the user.
pub fn publication_stopped<R: Runtime>(app: &AppHandle<R>, state: &AppState, id: &str) {
    if is_wanted(app, state) {
        let subject = Subject::Publication { id: id.to_string() };
        let body = strings(state).publication_stopped.clone();
        post(app, &Notice { body, subject });
    }
}

/// Whether there is anybody to notify. Who has the window in front of them sees there
/// what happened.
fn is_wanted<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> bool {
    state.settings().notification_tier() != NotificationTier::Off
        && !app
            .get_webview_window("main")
            .is_some_and(|window| window.is_focused().unwrap_or(false))
}

#[cfg(feature = "e2e")]
use crate::remote::post;

/// Post `notice`. A system that shows no notifications of the app is no error.
#[cfg(not(feature = "e2e"))]
fn post<R: Runtime>(app: &AppHandle<R>, notice: &Notice) {
    /// The name of the app, which is not translated.
    const TITLE: &str = "CardanoWall";
    static PERMISSION: std::sync::Once = std::sync::Once::new();
    let Some(notifications) = app.try_state::<Notification<R>>() else {
        return;
    };
    PERMISSION.call_once(|| {
        let _ = notifications.request_permission();
    });
    let _ = notifications
        .builder()
        .title(TITLE)
        .body(&notice.body)
        .extra(SUBJECT, &notice.subject)
        .show();
}

/// One notification of all `arrivals`, or none of none.
pub(crate) fn of_messages(
    state: &AppState,
    generation: u64,
    arrivals: &[InboxArrival],
) -> Option<Notice> {
    // One record can be for several identities.
    let records: HashSet<&str> = arrivals.iter().map(|one| &*one.tx_hash).collect();
    let identities: HashSet<&str> = arrivals.iter().map(|one| &*one.identity_id).collect();
    let tx_hash = match records.len() {
        0 => return None,
        1 => records.into_iter().next().map(str::to_string),
        _ => None,
    };
    let name = match (state.settings().notification_tier(), identities.len()) {
        (NotificationTier::Detailed, 1) => name_of(state, generation, &arrivals[0].identity_id),
        _ => None,
    };
    let strings = strings(state);
    let is_one = tx_hash.is_some();
    Some(Notice {
        body: match name {
            Some(name) if is_one => strings.record_for.replace("{label}", &name),
            Some(name) => strings.records_for.replace("{label}", &name),
            None if is_one => strings.record.clone(),
            None => strings.records.clone(),
        },
        subject: Subject::Inbox { tx_hash },
    })
}

fn strings(state: &AppState) -> &'static NotificationStrings {
    &native_strings_for(state.settings()).notification
}

/// The name of an identity, which is in the vault, so there is none once the vault has
/// been locked after `generation`.
///
/// A lock that comes between this and the system showing the notification is too late: a
/// notification that was posted cannot be taken back. It has the name the user chose to
/// see there.
fn name_of(state: &AppState, generation: u64, identity_id: &str) -> Option<String> {
    state
        .with_session(|session| {
            if state.unlock_generation() != generation {
                return Ok(None);
            }
            let names = session.labeled_identities();
            let named = names.into_iter().find(|(id, _)| id == identity_id);
            Ok(named.map(|(_, name)| name))
        })
        .ok()
        .flatten()
}
