//! The Sent lifecycle subsystem: per-record SSE trackers plus the bounded
//! tx-hash poll fallback.
//!
//! A publish records its `sent` row inside the worker job (the durable result),
//! then the main path starts a [`tracker::SentTracker`] to follow the record to a
//! terminal state. The trackers are owned by [`crate::state::AppState`] (a bounded
//! registry); this module owns the per-record SSE dispatch ([`tracker`]) and the
//! offline-tolerant poll fallback used for rows whose `tx_hash` is already known. All of
//! that is what the gateway says. Whether the chain agrees is found out by [`compare`].

pub mod compare;
pub mod tracker;

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use cardanowall::client::{PoeEventsOptions, PoeStreamEvent};
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use crate::clock::now_unix;
use crate::db::sent::{follow, follow_confirmed, News};
use crate::db::with_busy_retry;
use crate::ipc::error::IpcError;
use crate::ipc::events::SentLifecycleChanged;
use crate::provider::{client, egress};
use crate::state::AppState;
use crate::worker::CancellationToken;

/// The records the user was told will not be published. Held from reading what is stored of
/// one until the window has been told.
static ANNOUNCING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Tell the window how far a publication of this device has got, by what is stored of
/// it. Whoever has written to it calls this: what a gateway has said last is not always
/// what is kept.
///
/// Several write to one publication (its tracker, the poll, the job that publishes it).
/// One at a time reads and tells, so what the window hears last is never older than what
/// it heard before, and that a record has failed is news only once.
pub fn announce<R: Runtime>(app: &AppHandle<R>, state: &AppState, poe_id: &str) {
    let mut told_failed = ANNOUNCING.lock().unwrap_or_else(PoisonError::into_inner);
    let conn = state.db().get().ok();
    let row = conn.and_then(|conn| crate::db::sent::get(&conn, poe_id).ok().flatten());
    let Some(row) = row else {
        return;
    };
    let has_just_failed = row.status == "failed" && told_failed.insert(row.poe_id.clone());
    let _ = SentLifecycleChanged {
        poe_id: row.poe_id,
        status: row.status,
        tx_hash: row.tx_hash,
        has_just_failed,
    }
    .emit(app);
    drop(told_failed);
    if has_just_failed {
        crate::notify::record_failed(app, state, poe_id);
    }
}

/// One bounded `records().get(tx_hash)` poll for a row whose tx hash is known.
///
/// SSE is the primary lifecycle signal, but a row that already has a `tx_hash`
/// (the record is on chain) can also be confirmed from the record resource alone —
/// so a freed tracker slot, or an SSE endpoint that is unavailable, does not strand
/// it. This performs ONE blocking `records().get` and folds the result into the row
/// through the same forward-only write the SSE path uses; it is meant to run on the
/// worker pool. It is best-effort: a transport miss or a not-yet-anchored record
/// simply leaves the row untouched for the next poll.
///
/// Returns whether the row has changed. A network miss is not an error: the poll is a
/// best-effort backstop.
///
/// # Errors
///
/// Returns [`crate::ipc::error::IpcError::internal`] only on a local DB failure.
pub fn poll_tx_once(
    base_url: &str,
    api_key: Option<String>,
    db: &crate::db::Database,
    poe_id: &str,
    tx_hash: &str,
    cancel: &CancellationToken,
) -> Result<bool, IpcError> {
    if cancel.is_cancelled() {
        return Ok(false);
    }
    let Ok(client) = client::build_client(base_url, api_key) else {
        return Ok(false);
    };
    // A network miss / not-found is not an error here: the poll is a backstop, so a
    // failed fetch just means "nothing learned this time".
    let Ok(resource) = client.records().get(tx_hash) else {
        return Ok(false);
    };
    if cancel.is_cancelled() {
        return Ok(false);
    }
    // Apply the resource only when it is the record we asked for: a gateway that
    // returns a different row (a proxy/cache mixup, or a hash collision at the
    // index) must never fold a foreign status onto this row.
    if resource.tx_hash.as_deref() != Some(tx_hash) {
        return Ok(false);
    }
    let Some(wire_status) = resource.status else {
        return Ok(false);
    };
    let status = match wire_status.as_str() {
        "submitted" => "confirming",
        other => other,
    };
    let news = News {
        status,
        tx_hash: None,
        failure_code: None,
        at: now_unix(),
    };
    let conn = db.get().map_err(|_| IpcError::internal())?;
    with_busy_retry(|| follow(&conn, poe_id, Some(tx_hash), &news))
        .map_err(|_| IpcError::internal())
}

/// How long the gateway has to say how a record stands.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);

/// Ask the gateway once how a record stands, by the stream of it, which begins with that.
/// `None` if there is no answer.
fn ask_once(
    base_url: &str,
    api_key: Option<String>,
    poe_id: &str,
    cancel: &CancellationToken,
) -> Option<PoeStreamEvent> {
    if cancel.is_cancelled() || egress::gateway_url_guard(base_url).is_err() {
        return None;
    }
    let client = client::build_client(base_url, api_key).ok()?;
    let options = PoeEventsOptions {
        timeout: Some(ANSWER_TIMEOUT),
        ..PoeEventsOptions::default()
    };
    let event = client.poe().events(poe_id, options).ok()?.next_event().ok();
    event.filter(|_| !cancel.is_cancelled())
}

/// Ask the gateway once how far a record is that has no transaction yet and no stream of its
/// own. Meant for the worker pool.
///
/// Returns whether the row has changed. If it has not, it is asked again later.
pub fn ask_about_waiting(
    base_url: &str,
    api_key: Option<String>,
    db: &crate::db::Database,
    poe_id: &str,
    cancel: &CancellationToken,
) -> bool {
    let mut has_changed = false;
    if let Some(event) = ask_once(base_url, api_key, poe_id, cancel) {
        tracker::dispatch(&event, poe_id, db, &mut |_, _| has_changed = true);
    }
    has_changed
}

/// Ask the gateway once how a record stands that it has confirmed in the transaction `had`.
/// The chain can drop the blocks it added last, and the gateway then takes the confirmation
/// back, or confirms the record in another transaction. Meant for the worker pool.
///
/// The stream of the record is asked, for it begins with how the record stands and which
/// transaction it is in now. Whoever asks about a transaction hears nothing of another one.
///
/// Returns whether the row has changed. No answer is no error: it is asked again later.
///
/// # Errors
///
/// Returns [`IpcError::internal`] only on a local DB failure.
pub fn ask_about_confirmed(
    base_url: &str,
    api_key: Option<String>,
    db: &crate::db::Database,
    poe_id: &str,
    had: &str,
    cancel: &CancellationToken,
) -> Result<bool, IpcError> {
    let Some(event) = ask_once(base_url, api_key, poe_id, cancel) else {
        return Ok(false);
    };
    let Some(standing) = tracker::standing(&event, poe_id) else {
        return Ok(false);
    };
    let news = News {
        status: &standing.status,
        tx_hash: standing.tx_hash,
        failure_code: standing.failure_code,
        at: now_unix(),
    };
    let conn = db.get().map_err(|_| IpcError::internal())?;
    with_busy_retry(|| follow_confirmed(&conn, poe_id, had, &news))
        .map_err(|_| IpcError::internal())
}
