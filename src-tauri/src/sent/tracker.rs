//! The per-`poe_id` lifecycle tracker: a long-lived consumer of the SDK's
//! [`PoeEventStream`] (`GET {base}/poe/events/{poe_id}`) that drives one Sent
//! row's status forward.
//!
//! There is no firehose on the desktop, so each non-terminal publish gets its own
//! subscription (account bearer), governed by a fresh [`CancellationToken`] held
//! in the app-state registry and a dedicated thread off the worker pool, with
//! `stop()`/`Drop` cancellation — the same handle shape as the balance stream.
//! The SDK stream owns every wire concern: SSE framing with bounded line/event
//! memory caps, jittered reconnect backoff with `Last-Event-ID` resume, the
//! hardened streaming transport (bounded connect, bounded total connection
//! lifetime, TCP keep-alive, redirects disabled, protocol pre-flight), and
//! status normalization ([`PoeStatus::normalized`]). This module owns only the
//! desktop dispatch:
//!
//! - Consume the stream in bounded SLICES: each subscription carries a
//!   total-lifetime deadline ([`SLICE_TIMEOUT`]) and, when it elapses, the reader
//!   re-subscribes, injecting the resume cursor read back from the ending slice
//!   ([`PoeEventStream::last_event_id`] → [`PoeEventsOptions::last_event_id`]),
//!   so a rollover is lossless. The slice cap also bounds how long a cancelled
//!   reader can stay blocked in a silent read; the token is re-checked after
//!   every event and at every slice boundary.
//! - Fold each event onto the four lifecycle statuses
//!   `submitting | confirming | confirmed | failed` via the SDK normalization
//!   (`submitted` → `confirming`, `permanent_failure` → `failed`);
//!   `cardano_submission_failed` is a hard `failed`.
//! - Write **forward-only** to the `sent` row ([`follow`]): never regress a status, and
//!   take the transaction that was named last. Emit `sentLifecycleChanged` only on a
//!   real transition.
//! - On a terminal frame (`confirmed` / `failed`) stop the reader for that
//!   record. On a typed non-retryable rejection (an auth/ownership refusal or an
//!   egress-policy refusal) stop as well: retrying cannot resolve it, and the
//!   periodic reconcile + tx-hash poll fallback converge the row later.
//!
//! On app restart the `state` frame re-delivers the current snapshot, and the
//! forward-only write makes that idempotent — the resume cursor lives only for
//! the reader's lifetime; no SSE sequence is durably persisted.
//!
//! [`PoeEventStream`]: cardanowall::client::PoeEventStream
//! [`PoeEventStream::last_event_id`]: cardanowall::client::PoeEventStream::last_event_id
//! [`PoeEventsOptions::last_event_id`]: cardanowall::client::PoeEventsOptions
//! [`PoeStatus::normalized`]: cardanowall::client::PoeStatus::normalized

use std::time::Duration;

use cardanowall::client::{
    PoeEventsError, PoeEventsOptions, PoeStreamEvent, DEFAULT_EVENTS_BACKOFF,
};
use tauri::{AppHandle, Manager as _, Runtime};
use zeroize::Zeroizing;

use crate::clock::now_unix;
use crate::db::sent::{anchored, follow, News, TERMINAL_STATUSES};
use crate::db::Database;
use crate::provider::{client, egress};
use crate::state::AppState;
use crate::worker::CancellationToken;

/// The synthetic failure code recorded when a `cardano_submission_failed` frame
/// carries no explicit code — the wire event name itself is the diagnostic.
const CARDANO_SUBMISSION_FAILED_CODE: &str = "cardano-submission-failed";

/// The total-lifetime deadline of one stream subscription (a slice). The SDK
/// enforces it at frame and reconnect boundaries AND hands the remaining budget
/// to the transport as each connection's total-lifetime cap, so even a
/// connection that is open but silent returns control within this bound. That
/// makes it the ceiling on cancellation latency for a blocked reader — the same
/// bound the transport's own per-connection backstop provides — and the roll to
/// the next slice is lossless via the re-injected resume cursor.
const SLICE_TIMEOUT: Duration = Duration::from_secs(120);

/// The process-wide reader-identity counter: every tracker handle gets a unique
/// id, so a finished reader can prove it still owns its registry slot (see
/// [`SentTracker::reader_id`]).
static NEXT_READER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A live per-record lifecycle tracker. Dropping it cancels its reader (defence in
/// depth); the registry always also calls [`SentTracker::stop`] explicitly.
pub struct SentTracker {
    poe_id: String,
    reader_id: u64,
    cancel: CancellationToken,
}

impl SentTracker {
    /// The publish id this tracker follows.
    #[must_use]
    pub fn poe_id(&self) -> &str {
        &self.poe_id
    }

    /// The unique identity of this handle (and of the one reader spawned
    /// against it). The registry keys trackers by `poe_id`, so a teardown can
    /// remove a handle and a reconcile can install a NEW one under the same key
    /// while the old reader is still draining; the exiting reader passes this id
    /// to [`AppState::release_lifecycle_slot`], which frees the slot only when
    /// the installed handle is still this one — a stale reader can never evict
    /// its successor.
    ///
    /// [`AppState::release_lifecycle_slot`]: crate::state::AppState::release_lifecycle_slot
    #[must_use]
    pub fn reader_id(&self) -> u64 {
        self.reader_id
    }

    /// Stop the reader: cancel its token so the slice loop and any in-flight
    /// pull break out at the next boundary. The thread is abandoned to drain.
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// The handle's cancellation token (shared with the spawned reader).
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for SentTracker {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Build a tracker handle with a fresh token, spawning **no** reader. The caller
/// installs the handle in the registry first, then spawns the reader with the
/// handle's [`cancel_token`](SentTracker::cancel_token) — mirroring the balance
/// stream's install-then-spawn ordering.
#[must_use]
pub fn new_tracker(poe_id: String) -> SentTracker {
    SentTracker {
        poe_id,
        reader_id: NEXT_READER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        cancel: CancellationToken::new(),
    }
}

/// The non-secret inputs a spawned reader needs. The `api_key` is zeroizing — the
/// reader owns it for the stream's lifetime and it wipes on drop.
pub struct TrackerSpawn<R: Runtime> {
    /// The account-token-bearing gateway base URL.
    pub base_url: String,
    /// The account bearer for `poe:read`, zeroizing.
    pub api_key: Zeroizing<String>,
    /// The publish id to follow.
    pub poe_id: String,
    /// The identity of the installed handle this reader belongs to
    /// ([`SentTracker::reader_id`]), quoted back when the reader frees its slot.
    pub reader_id: u64,
    /// The local DB (the forward-only write target).
    pub db: Database,
    /// The app handle used to emit `sentLifecycleChanged`.
    pub app: AppHandle<R>,
}

/// Spawn the reader on a dedicated thread, governed by `cancel` (the token of an
/// already-installed [`SentTracker`]).
///
/// When the reader returns — for ANY reason (a terminal frame, the token being
/// cancelled, or a non-retryable gateway rejection) — it frees its own registry
/// slot via [`AppState::release_lifecycle_slot`], which removes the
/// (now-finished) handle and promotes the next queued `poe_id` into the freed
/// slot. Without this a terminal record would hold its slot forever and, once
/// [`MAX_LIFECYCLE_TRACKERS`] records reached a terminal state, new records
/// would queue and never start.
///
/// The release is identity-gated on `spawn.reader_id`: a teardown can remove
/// this reader's handle and a reconcile can install a NEW tracker under the same
/// `poe_id` while this reader is still draining, and the stale reader's release
/// must not evict that successor. This cannot deadlock: the reader holds no
/// registry lock when it calls `release_lifecycle_slot`, and a release whose
/// handle is already gone (or superseded) is a no-op.
///
/// [`MAX_LIFECYCLE_TRACKERS`]: crate::state::MAX_LIFECYCLE_TRACKERS
pub fn spawn_reader<R: Runtime>(cancel: CancellationToken, spawn: TrackerSpawn<R>) {
    std::thread::spawn(move || {
        let TrackerSpawn {
            base_url,
            api_key,
            poe_id,
            reader_id,
            db,
            app,
        } = spawn;
        // There is no state when the app has been torn down since.
        let mut on_change = |_: &str, _: Option<&str>| {
            if let Some(state) = app.try_state::<AppState>() {
                super::announce(&app, &state, &poe_id);
            }
        };
        run_reader(
            &cancel,
            &base_url,
            &api_key,
            &poe_id,
            &db,
            SLICE_TIMEOUT,
            &mut on_change,
        );
        // The reader has ended (terminal frame, cancellation, or a fatal
        // rejection): free this reader's registry slot and promote any queued
        // record into it. `try_state` rather than `state` so a reader that
        // outlives app teardown does not panic.
        if let Some(state) = app.try_state::<AppState>() {
            state.release_lifecycle_slot(&poe_id, reader_id, &app);
        }
    });
}

/// Why one subscription slice ended.
enum SliceEnd {
    /// The slice deadline elapsed: re-subscribe, resuming from the cursor.
    Rollover,
    /// A terminal frame was applied — the record needs no further tracking.
    Terminal,
    /// The token cancelled between events.
    Cancelled,
    /// A typed non-retryable rejection (auth/ownership or egress policy). The
    /// SDK retries every transient failure internally, so anything surfacing
    /// here cannot be resolved by reconnecting; the periodic reconcile restarts
    /// the tracker if the connection becomes usable again, and the tx-hash poll
    /// fallback still converges a row with a known hash.
    Fatal,
}

/// Drive the lifecycle stream to completion: subscribe in bounded slices,
/// dispatch each event through the forward-only write, and return when a
/// terminal frame is applied, the token cancels, or the gateway rejects the
/// subscription outright.
///
/// The resume cursor is injected into each slice's options and read back after
/// every pull, so a slice rollover never replays or drops a frame (in-slice
/// reconnects are resumed by the SDK itself). `slice_timeout` is
/// [`SLICE_TIMEOUT`] in production; tests pass a short slice to exercise the
/// rollover without waiting minutes.
fn run_reader(
    cancel: &CancellationToken,
    base_url: &str,
    api_key: &str,
    poe_id: &str,
    db: &Database,
    slice_timeout: Duration,
    on_change: &mut dyn FnMut(&str, Option<&str>),
) {
    // Re-apply the gateway-URL gate at this egress sink before connecting: the
    // base URL was gated at save time, but a stored row is re-checked at the
    // boundary, like every other outbound sink.
    if egress::gateway_url_guard(base_url).is_err() {
        return;
    }
    // The SDK client IS the hardened egress path for this stream: its streaming
    // transport bounds the connect and the total connection lifetime, applies
    // TCP keep-alive, never follows redirects, and re-runs the protocol
    // pre-flight per connection. No other network code exists on this path.
    let Ok(gateway) = client::build_client(base_url, Some(api_key.to_string())) else {
        return;
    };

    let mut cursor: Option<String> = None;
    while !cancel.is_cancelled() {
        let Ok(mut stream) = gateway.poe().events(
            poe_id,
            PoeEventsOptions {
                last_event_id: cursor.take(),
                backoff: DEFAULT_EVENTS_BACKOFF.to_vec(),
                timeout: Some(slice_timeout),
            },
        ) else {
            // Only a client built without a streaming transport lands here; the
            // production client always streams.
            return;
        };
        let end = loop {
            let pulled = stream.next_event();
            // Read the cursor back after every pull: it advances on every fully
            // received frame (keep-alive pings included), so the next slice
            // resumes from the exact wire position this one reached.
            cursor = stream.last_event_id().map(str::to_string);
            match pulled {
                Ok(event) => {
                    // Re-check the token before the event is applied, so a
                    // stopped reader never writes a frame after cancellation.
                    if cancel.is_cancelled() {
                        break SliceEnd::Cancelled;
                    }
                    if let Applied::Terminal = dispatch(&event, poe_id, db, on_change) {
                        break SliceEnd::Terminal;
                    }
                }
                Err(PoeEventsError::TimedOut) => break SliceEnd::Rollover,
                Err(_) => break SliceEnd::Fatal,
            }
        };
        match end {
            SliceEnd::Rollover => {}
            SliceEnd::Terminal | SliceEnd::Cancelled | SliceEnd::Fatal => return,
        }
    }
}

/// What one dispatched event means for the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Applied {
    /// Keep streaming.
    Continue,
    /// A terminal status was applied — stop the reader.
    Terminal,
}

/// How the record of an event stands.
pub(super) struct Standing<'a> {
    /// One of the statuses that are stored, or one this app does not know.
    pub status: String,
    /// The transaction it is in, if the event names one.
    pub tx_hash: Option<&'a str>,
    /// Why it has failed, if the event itself says that it has.
    pub failure_code: Option<&'static str>,
}

/// Read from an event how the record `poe_id` stands. `None` if it says nothing of that.
///
/// Snapshot statuses arrive already normalized by the SDK stream; the fold is
/// re-applied here ([`PoeStatus::normalized`] is idempotent) so the mapping
/// holds for any caller-constructed event too: the engine names collapse onto
/// the wire vocabulary (`submitted` → `confirming`, `permanent_failure` →
/// `failed`), and an unknown status passes through verbatim. A
/// `cardano_submission_failed` event is a hard `failed` regardless of the
/// snapshot's own (possibly lagging) status.
///
/// The subscription is per-record, so a snapshot that names a different id
/// belongs to another row (a crossed/proxied connection) and must never touch
/// ours. An absent id (the SDK default for a frame that omits it) is no mismatch.
pub(super) fn standing<'a>(event: &'a PoeStreamEvent, poe_id: &str) -> Option<Standing<'a>> {
    let snapshot = event.snapshot();
    if !snapshot.id.is_empty() && snapshot.id != poe_id {
        return None;
    }
    let has_failed = matches!(event, PoeStreamEvent::SubmissionFailed(_));
    let status = if has_failed {
        "failed".to_string()
    } else {
        snapshot.status.clone()?.normalized().as_str().to_string()
    };
    Some(Standing {
        status,
        tx_hash: snapshot.tx_hash.as_deref().filter(|it| !it.is_empty()),
        failure_code: has_failed.then_some(CARDANO_SUBMISSION_FAILED_CODE),
    })
}

/// Dispatch one stream event: apply what it says through the forward-only write, and
/// notify `on_change` when that was news.
///
/// The forward-only update ranks an unknown status below the known ones, so it can
/// neither advance nor regress a row. A `confirmed` frame advances the row to the
/// terminal `confirmed` state only once its anchoring tx_hash is known — otherwise the
/// row is held at `confirming` and tracking continues.
pub(super) fn dispatch(
    event: &PoeStreamEvent,
    poe_id: &str,
    db: &Database,
    on_change: &mut dyn FnMut(&str, Option<&str>),
) -> Applied {
    let Some(Standing {
        status,
        tx_hash,
        failure_code,
    }) = standing(event, poe_id)
    else {
        return Applied::Continue;
    };
    // Open one pooled connection for both the anchoring check and the write. A DB
    // error here must not crash the reader thread: skip the write and keep
    // streaming (the next frame, or a reconnect's `state` snapshot, re-applies the
    // snapshot idempotently); for a terminal frame the slot-free + reconcile
    // self-heal a write that ultimately failed.
    let conn = db.get().ok();

    // Which transaction it is in can have been said before.
    let known = match (tx_hash, conn.as_ref()) {
        (None, Some(conn)) if status == "confirmed" => crate::db::sent::get(conn, poe_id)
            .ok()
            .flatten()
            .and_then(|row| row.tx_hash),
        _ => None,
    };
    let status = anchored(&status, tx_hash.or(known.as_deref()));

    // A transient SQLITE_BUSY/locked is tried again: what is written twice is the same.
    let news = News {
        status,
        tx_hash,
        failure_code,
        at: now_unix(),
    };
    let changed = conn.as_ref().is_some_and(|conn| {
        crate::db::with_busy_retry(|| follow(conn, poe_id, None, &news)).unwrap_or(false)
    });

    // Whoever is told reads the row, for which it needs a connection of its own.
    drop(conn);
    if changed {
        on_change(status, tx_hash);
    }

    if TERMINAL_STATUSES.contains(&status) {
        Applied::Terminal
    } else {
        Applied::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sent::{self};
    use crate::db::Database;
    use cardanowall::client::{PoeStatus, PoeStatusSnapshot};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn db() -> (TempDir, Database) {
        let dir = TempDir::new().expect("temp dir");
        let db = Database::open(dir.path()).expect("open db");
        (dir, db)
    }

    fn seed(db: &Database, poe_id: &str, status: &str) {
        let conn = db.get().unwrap();
        sent::insert(&conn, &crate::fixtures::sent(poe_id, status)).unwrap();
    }

    fn snap(id: &str, status: Option<PoeStatus>, tx_hash: Option<&str>) -> PoeStatusSnapshot {
        PoeStatusSnapshot {
            id: id.to_string(),
            status,
            tx_hash: tx_hash.map(str::to_string),
            block_height: None,
            block_time: None,
            num_confirmations: 0,
            request_id: None,
        }
    }

    /// Dispatch into the DB with a capturing `on_change`, returning
    /// (changed-notifications, applied verdict).
    fn apply(db: &Database, poe_id: &str, event: &PoeStreamEvent) -> (Vec<String>, Applied) {
        let mut changes: Vec<String> = Vec::new();
        let applied = dispatch(event, poe_id, db, &mut |status, _tx| {
            changes.push(status.to_string());
        });
        (changes, applied)
    }

    #[test]
    fn frames_advance_forward_only_and_stop_on_terminal() {
        let (_d, db) = db();
        seed(&db, "p", "submitting");

        // A duplicate `submitting` snapshot does not change the row.
        let (changes, applied) = apply(
            &db,
            "p",
            &PoeStreamEvent::Snapshot(snap("p", Some(PoeStatus::Submitting), None)),
        );
        assert!(changes.is_empty());
        assert_eq!(applied, Applied::Continue);

        // A status change to `confirming` advances and carries the hash.
        let (changes, applied) = apply(
            &db,
            "p",
            &PoeStreamEvent::StatusChanged(snap("p", Some(PoeStatus::Confirming), Some("tx9"))),
        );
        assert_eq!(changes, vec!["confirming".to_string()]);
        assert_eq!(applied, Applied::Continue);
        let row = sent::get(&db.get().unwrap(), "p").unwrap().unwrap();
        assert_eq!(row.status, "confirming");
        assert_eq!(row.tx_hash.as_deref(), Some("tx9"));

        // A regressing `submitting` frame must not move it back.
        let (changes, _) = apply(
            &db,
            "p",
            &PoeStreamEvent::StatusChanged(snap("p", Some(PoeStatus::Submitting), None)),
        );
        assert!(changes.is_empty());
        assert_eq!(
            sent::get(&db.get().unwrap(), "p").unwrap().unwrap().status,
            "confirming"
        );

        // `confirmed` is terminal and stamps `confirmed_at`.
        let (changes, applied) = apply(
            &db,
            "p",
            &PoeStreamEvent::StatusChanged(snap("p", Some(PoeStatus::Confirmed), None)),
        );
        assert_eq!(changes, vec!["confirmed".to_string()]);
        assert_eq!(applied, Applied::Terminal);
        let row = sent::get(&db.get().unwrap(), "p").unwrap().unwrap();
        assert_eq!(row.status, "confirmed");
        assert!(row.confirmed_at.is_some());
    }

    #[test]
    fn cardano_submission_failed_sets_failed_with_code() {
        let (_d, db) = db();
        seed(&db, "p", "confirming");
        // The snapshot's own status lags the failure the event name signals; an
        // empty tx hash must be stored as NULL, not "".
        let (changes, applied) = apply(
            &db,
            "p",
            &PoeStreamEvent::SubmissionFailed(snap("p", Some(PoeStatus::Confirming), Some(""))),
        );
        assert_eq!(changes, vec!["failed".to_string()]);
        assert_eq!(applied, Applied::Terminal);
        let row = sent::get(&db.get().unwrap(), "p").unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.tx_hash, None);
        assert_eq!(
            row.failure_code.as_deref(),
            Some(CARDANO_SUBMISSION_FAILED_CODE)
        );
    }

    #[test]
    fn a_status_less_snapshot_is_not_actionable() {
        let (_d, db) = db();
        seed(&db, "p", "submitting");
        let (changes, applied) = apply(&db, "p", &PoeStreamEvent::Snapshot(snap("p", None, None)));
        assert!(changes.is_empty());
        assert_eq!(applied, Applied::Continue);
        assert_eq!(
            sent::get(&db.get().unwrap(), "p").unwrap().unwrap().status,
            "submitting"
        );
    }

    #[test]
    fn a_frame_naming_a_different_record_is_ignored() {
        let (_d, db) = db();
        seed(&db, "poe_a", "submitting");
        // The subscription is per-record, but a frame carrying another record's
        // (non-empty) id must never fold onto this row — no write, no notify,
        // keep streaming.
        let (changes, applied) = apply(
            &db,
            "poe_a",
            &PoeStreamEvent::StatusChanged(snap("poe_b", Some(PoeStatus::Confirmed), Some("txb"))),
        );
        assert!(changes.is_empty());
        assert_eq!(applied, Applied::Continue);
        let row = sent::get(&db.get().unwrap(), "poe_a").unwrap().unwrap();
        assert_eq!(row.status, "submitting");
        assert_eq!(row.tx_hash, None);
    }

    #[test]
    fn confirmed_without_a_tx_hash_keeps_tracking_until_a_hash_arrives() {
        let (_d, db) = db();
        seed(&db, "poe_x", "confirming");

        // A `confirmed` frame with no tx_hash, on a row that has none either, is
        // degraded: `confirmed` is terminal in the store (it stops the reader and
        // blocks a reconcile restart, and the poll fallback needs the hash), so
        // the reader must NOT enter it. The row holds at `confirming` — no status
        // change, no notification — and tracking continues.
        let (changes, applied) = apply(
            &db,
            "poe_x",
            &PoeStreamEvent::StatusChanged(snap("poe_x", Some(PoeStatus::Confirmed), None)),
        );
        assert!(changes.is_empty());
        assert_eq!(applied, Applied::Continue);
        let row = sent::get(&db.get().unwrap(), "poe_x").unwrap().unwrap();
        assert_eq!(row.status, "confirming");
        assert_eq!(row.tx_hash, None);

        // The follow-up frame supplies the hash: the record is now fully known,
        // so the row advances to a real `confirmed` and the reader stops.
        let (changes, applied) = apply(
            &db,
            "poe_x",
            &PoeStreamEvent::StatusChanged(snap("poe_x", Some(PoeStatus::Confirmed), Some("txZ"))),
        );
        assert_eq!(changes, vec!["confirmed".to_string()]);
        assert_eq!(applied, Applied::Terminal);
        let row = sent::get(&db.get().unwrap(), "poe_x").unwrap().unwrap();
        assert_eq!(row.status, "confirmed");
        assert_eq!(row.tx_hash.as_deref(), Some("txZ"));
        assert!(row.confirmed_at.is_some());
    }

    #[test]
    fn confirmed_without_a_tx_hash_is_terminal_when_the_row_already_has_one() {
        let (_d, db) = db();
        seed(&db, "poe_x", "confirming");
        // A prior frame anchored the row's tx_hash.
        let (_c, _a) = apply(
            &db,
            "poe_x",
            &PoeStreamEvent::StatusChanged(snap("poe_x", Some(PoeStatus::Confirming), Some("txK"))),
        );

        // A `confirmed` frame lacking its own tx_hash still terminalizes because
        // the row already carries the anchoring hash.
        let (changes, applied) = apply(
            &db,
            "poe_x",
            &PoeStreamEvent::StatusChanged(snap("poe_x", Some(PoeStatus::Confirmed), None)),
        );
        assert_eq!(changes, vec!["confirmed".to_string()]);
        assert_eq!(applied, Applied::Terminal);
        assert_eq!(
            sent::get(&db.get().unwrap(), "poe_x")
                .unwrap()
                .unwrap()
                .tx_hash
                .as_deref(),
            Some("txK")
        );
    }

    #[test]
    fn engine_statuses_fold_onto_the_stored_vocabulary() {
        let (_d, db) = db();

        // `submitted` folds to `confirming` — identical to the wire fold the
        // retired hand-rolled map applied.
        seed(&db, "p1", "submitting");
        let (changes, applied) = apply(
            &db,
            "p1",
            &PoeStreamEvent::StatusChanged(snap("p1", Some(PoeStatus::Submitted), None)),
        );
        assert_eq!(changes, vec!["confirming".to_string()]);
        assert_eq!(applied, Applied::Continue);

        // `permanent_failure` folds to a terminal `failed`. (The retired map
        // passed it through verbatim, where the forward-only ranking left the
        // row stuck; the SDK fold applies the engine vocabulary correctly.)
        seed(&db, "p2", "confirming");
        let (changes, applied) = apply(
            &db,
            "p2",
            &PoeStreamEvent::StatusChanged(snap("p2", Some(PoeStatus::PermanentFailure), None)),
        );
        assert_eq!(changes, vec!["failed".to_string()]);
        assert_eq!(applied, Applied::Terminal);
        assert_eq!(
            sent::get(&db.get().unwrap(), "p2").unwrap().unwrap().status,
            "failed"
        );

        // An unknown status passes through verbatim and can neither advance nor
        // regress a row — parity with the retired map's passthrough.
        seed(&db, "p3", "confirming");
        let (changes, applied) = apply(
            &db,
            "p3",
            &PoeStreamEvent::StatusChanged(snap(
                "p3",
                Some(PoeStatus::Other("brand_new_status".to_string())),
                None,
            )),
        );
        assert!(changes.is_empty());
        assert_eq!(applied, Applied::Continue);
        assert_eq!(
            sent::get(&db.get().unwrap(), "p3").unwrap().unwrap().status,
            "confirming"
        );
    }

    #[test]
    fn stop_cancels_the_token() {
        let t = new_tracker("p".to_string());
        assert_eq!(t.poe_id(), "p");
        assert!(!t.cancel_token().is_cancelled());
        t.stop();
        assert!(t.cancel.is_cancelled());
    }

    // --- the reader loop against a live localhost SSE server ----------------
    //
    // These exercise the real path: the SDK client built by
    // `provider::client::build_client` (the hardened egress), the SDK stream's
    // `Last-Event-ID` resume, and the desktop's slice loop + cancellation.

    /// Read one HTTP request's headers off the socket (through `\r\n\r\n`),
    /// lowercased for header matching.
    fn read_request(stream: &mut TcpStream) -> String {
        let mut buf: Vec<u8> = Vec::new();
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(0) | Err(_) => break,
                Ok(_) => buf.push(byte[0]),
            }
        }
        String::from_utf8_lossy(&buf).to_ascii_lowercase()
    }

    /// The `last-event-id` request-header value, if the client sent one.
    fn last_event_id_of(request: &str) -> Option<String> {
        request.lines().find_map(|line| {
            line.strip_prefix("last-event-id:")
                .map(|v| v.trim().to_string())
        })
    }

    /// Write the SSE response head plus `frames`, flushed.
    fn write_sse(stream: &mut TcpStream, frames: &str) {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(frames.as_bytes());
        let _ = stream.flush();
    }

    /// Block until the peer closes the connection (the client force-closes at
    /// its slice deadline / on teardown).
    fn wait_for_peer_close(stream: &mut TcpStream) {
        let mut sink = [0u8; 64];
        loop {
            match stream.read(&mut sink) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    }

    #[test]
    fn the_resume_cursor_is_injected_into_the_next_slice() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_srv = Arc::clone(&captured);

        let server = std::thread::spawn(move || {
            // Slice 1: deliver one non-terminal frame, then stay silent so the
            // client's slice deadline force-closes the connection.
            let (mut s1, _) = listener.accept().unwrap();
            let req1 = read_request(&mut s1);
            captured_srv.lock().unwrap().push(last_event_id_of(&req1));
            write_sse(
                &mut s1,
                "id: 41\nevent: poe_status_changed\ndata: {\"id\":\"poe_x\",\"status\":\"confirming\",\"tx_hash\":\"tx41\"}\n\n",
            );
            wait_for_peer_close(&mut s1);
            // Slice 2: must resume from id 41; deliver the terminal frame.
            let (mut s2, _) = listener.accept().unwrap();
            let req2 = read_request(&mut s2);
            captured_srv.lock().unwrap().push(last_event_id_of(&req2));
            write_sse(
                &mut s2,
                "id: 42\nevent: poe_status_changed\ndata: {\"id\":\"poe_x\",\"status\":\"confirmed\",\"tx_hash\":\"tx41\"}\n\n",
            );
        });

        let (_d, db) = db();
        seed(&db, "poe_x", "submitting");
        let cancel = CancellationToken::new();
        let mut changes: Vec<String> = Vec::new();
        run_reader(
            &cancel,
            &format!("http://{addr}"),
            "test-key",
            "poe_x",
            &db,
            Duration::from_millis(400),
            &mut |status, _tx| changes.push(status.to_string()),
        );
        server.join().unwrap();

        let captured = captured.lock().unwrap().clone();
        assert_eq!(
            captured,
            vec![None, Some("41".to_string())],
            "the first subscription starts fresh; the second must inject the \
             cursor persisted from the first slice"
        );
        assert_eq!(
            changes,
            vec!["confirming".to_string(), "confirmed".to_string()]
        );
        let row = sent::get(&db.get().unwrap(), "poe_x").unwrap().unwrap();
        assert_eq!(row.status, "confirmed");
        assert_eq!(row.tx_hash.as_deref(), Some("tx41"));
    }

    #[test]
    fn cancellation_tears_the_reader_down_without_applying_later_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let _ = read_request(&mut s1);
            write_sse(
                &mut s1,
                "id: 1\nevent: poe_status_changed\ndata: {\"id\":\"poe_x\",\"status\":\"confirming\"}\n\n",
            );
            // Hold the terminal frame until the test has cancelled the token.
            release_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("the test releases the terminal frame");
            let _ = s1.write_all(
                b"id: 2\nevent: poe_status_changed\ndata: {\"id\":\"poe_x\",\"status\":\"confirmed\"}\n\n",
            );
            let _ = s1.flush();
            wait_for_peer_close(&mut s1);
        });

        let (_d, db) = db();
        seed(&db, "poe_x", "submitting");
        let cancel = CancellationToken::new();
        let reader_cancel = cancel.clone();
        let changes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let changes_reader = Arc::clone(&changes);
        let db_reader = db.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            run_reader(
                &reader_cancel,
                &format!("http://{addr}"),
                "test-key",
                "poe_x",
                &db_reader,
                Duration::from_secs(10),
                &mut |status, _tx| changes_reader.lock().unwrap().push(status.to_string()),
            );
            let _ = done_tx.send(());
        });

        // Wait for the first frame to land, then cancel and release the
        // terminal frame: the reader receives it but must NOT apply it.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let status = sent::get(&db.get().unwrap(), "poe_x")
                .unwrap()
                .unwrap()
                .status;
            if status == "confirming" {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the first frame never landed (row still {status})"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        release_tx.send(()).unwrap();

        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("a cancelled reader returns promptly");
        server.join().unwrap();
        let row = sent::get(&db.get().unwrap(), "poe_x").unwrap().unwrap();
        assert_eq!(
            row.status, "confirming",
            "a frame received after cancellation must not be applied"
        );
        assert_eq!(*changes.lock().unwrap(), vec!["confirming".to_string()]);
    }

    #[test]
    fn a_pre_cancelled_reader_never_connects() {
        let (_d, db) = db();
        seed(&db, "poe_x", "submitting");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let start = std::time::Instant::now();
        let mut changes: Vec<String> = Vec::new();
        // An unroutable port: a stray connect would hang or error, not return
        // instantly.
        run_reader(
            &cancel,
            "http://127.0.0.1:1",
            "k",
            "poe_x",
            &db,
            Duration::from_secs(10),
            &mut |status, _tx| changes.push(status.to_string()),
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(changes.is_empty());
    }

    #[test]
    fn a_non_http_base_url_is_refused_at_the_sink() {
        let (_d, db) = db();
        seed(&db, "poe_x", "submitting");
        let cancel = CancellationToken::new();
        let mut changes: Vec<String> = Vec::new();
        run_reader(
            &cancel,
            "ftp://gw.example",
            "k",
            "poe_x",
            &db,
            Duration::from_secs(10),
            &mut |status, _tx| changes.push(status.to_string()),
        );
        assert!(changes.is_empty());
        assert_eq!(
            sent::get(&db.get().unwrap(), "poe_x")
                .unwrap()
                .unwrap()
                .status,
            "submitting"
        );
    }
}
