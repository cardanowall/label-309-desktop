//! The sync engine handle and its background loop.
//!
//! The handle mirrors the proven balance-stream shape: `new` builds it with a
//! fresh cancellation token (spawning no loop), `spawn` starts the loop, `stop`
//! cancels, `trigger` wakes it for a manual refresh, and `Drop` cancels as
//! defence in depth. Unlike the balance stream it is **lock-independent**: it
//! holds no vault material, reads only the public feed, and keeps running while
//! the vault is locked.

use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event;

use crate::board::Writer;
use crate::db::{feeds, records};
use crate::ipc::events::SyncStatusChanged;
use crate::provider::NoNetwork;
use crate::state::AppState;
use crate::worker::CancellationToken;

use super::turn::{note_failure, run_turn, TurnOutcome, WorkerFeedSource};
use super::{
    SyncConnectivity, SyncStatusDto, DEGRADED_RETRY_INTERVAL, INTERVAL_JITTER, SYNC_INTERVAL,
};

/// Whose feed an engine reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncTarget {
    /// The provider.
    pub provider_id: String,
    /// The address of its gateway. At another one there is another feed, and what an
    /// engine knows of this one says nothing about it.
    pub base_url: String,
}

/// A live sync-engine handle. Dropping it cancels the loop (defence in depth);
/// the app state always also calls [`SyncEngine::stop`] explicitly.
pub struct SyncEngine {
    target: SyncTarget,
    cancel: CancellationToken,
    /// Wakes the loop for an immediate manual refresh, bypassing the interval.
    wake: Arc<tokio::sync::Notify>,
}

impl SyncEngine {
    /// Build an engine handle for `target` with a fresh cancellation token, spawning
    /// **no** loop. The caller installs the handle, then [`spawn`]s the loop.
    ///
    /// [`spawn`]: SyncEngine::spawn
    #[must_use]
    pub fn new(target: SyncTarget) -> Self {
        Self {
            target,
            cancel: CancellationToken::new(),
            wake: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Whose feed this engine reads.
    #[must_use]
    pub fn target(&self) -> &SyncTarget {
        &self.target
    }

    /// Stop the loop: cancel the token so the interval wait, the manual-wake
    /// select, and any in-flight blocking page abandon at the next boundary.
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// The handle's cancellation token, shared with the spawned loop.
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Wake the loop for an immediate manual refresh. Coalesced: a wake during a
    /// running turn is remembered and runs exactly one follow-up turn.
    pub fn trigger(&self) {
        self.wake.notify_one();
    }

    /// Start the background loop: it turns on the jittered interval (wake-able by
    /// [`trigger`]) until the token cancels, and writes what comes of it on the board.
    ///
    /// The whole turn (the blocking SDK paging plus the DB writes) runs as one
    /// worker-pool job per turn, off the async runtime; the engine awaits that
    /// job. A single in-flight turn at a time is guaranteed by the loop being a
    /// single task, so no extra turn guard is needed — the loop never starts a
    /// turn while awaiting one.
    ///
    /// [`trigger`]: SyncEngine::trigger
    ///
    /// Generic over the Tauri runtime so the lifecycle reconcile can be driven by
    /// a mock runtime in tests; production passes the real `AppHandle`.
    pub fn spawn<R: Runtime>(&self, app: AppHandle<R>, status: Writer<SyncStatusDto>) {
        let target = self.target.clone();
        let cancel = self.cancel.clone();
        let wake = Arc::clone(&self.wake);

        tauri::async_runtime::spawn(async move {
            run_loop(app, target, cancel, wake, status).await;
        });
    }
}

impl Drop for SyncEngine {
    fn drop(&mut self) {
        // A handle dropped without an explicit stop still cancels, so a loop can
        // never outlive its handle.
        self.cancel.cancel();
    }
}

/// The background loop: turn → publish status → wait → repeat, until cancelled.
///
/// The wait depends on the turn's connectivity verdict. Online, Offline, and a
/// local failure wait the jittered interval (Offline is a normal mode that
/// retries next tick). A `Degraded` verdict is a permanent/config condition (auth,
/// deny-host, validation) that no plain retry resolves, so the loop **backs off to
/// the long `DEGRADED_RETRY_INTERVAL`** rather than retrying every minute — but it
/// still retries (it never parks forever), so a fault the SDK could only classify
/// conservatively as degraded (a proxy 502/504 collapsing to an unrecognised HTTP
/// kind) self-heals on the next long-backoff tick. A provider-config edit
/// (`update_provider` for the active provider) or a manual `trigger_sync` wakes the
/// loop immediately, which then re-resolves the base URL fresh and tries at once.
///
/// The published `KeyRejected` banner requires corroboration: a SINGLE auth-rejected
/// turn is smoothed to `Degraded` (it could be a transient edge/proxy 401), and only
/// the second-or-later CONSECUTIVE auth rejection surfaces `KeyRejected`. The loop
/// owns the consecutive-auth-failure counter so both the published connectivity and
/// the backoff verdict come from the SAME smoothed value (they never disagree); any
/// non-auth turn resets the counter. The high-confidence per-key signal stays the
/// deliberate conformance probe's `key_rejected` flag — this only smooths the feed
/// connectivity.
async fn run_loop<R: Runtime>(
    app: AppHandle<R>,
    target: SyncTarget,
    cancel: CancellationToken,
    wake: Arc<tokio::sync::Notify>,
    status: Writer<SyncStatusDto>,
) {
    // The user may have removed a gateway, or changed its address, since an engine
    // last started. A failure costs only space, and the next engine tries again.
    let worker = app.state::<AppState>().worker().clone();
    let db = app.state::<AppState>().db().clone();
    let _ = worker
        .run(cancel.clone(), move |_| feeds::forget_unused(&db))
        .await;

    // The count of back-to-back auth-rejected turns, used to require corroboration
    // before the `KeyRejected` banner latches. Owned by the loop so it persists
    // across turns; reset by `run_one_turn` on any non-auth verdict.
    let mut consecutive_auth_failures: u32 = 0;

    loop {
        if cancel.is_cancelled() {
            return;
        }

        let verdict = run_one_turn(
            &app,
            &target,
            &cancel,
            &status,
            &mut consecutive_auth_failures,
        )
        .await;

        if cancel.is_cancelled() {
            return;
        }
        if verdict.is_some_and(|verdict| verdict.more_to_read) {
            continue;
        }

        // Decide and perform the wait before the next turn from the verdict.
        // Cancellation ends the loop; any other outcome loops to the next turn.
        let waited = wait_after(
            verdict.map(|verdict| verdict.connectivity),
            jittered_interval(),
            DEGRADED_RETRY_INTERVAL,
            &cancel,
            &wake,
        )
        .await;
        if matches!(waited, WaitOutcome::Cancelled) {
            return;
        }
    }
}

/// What a turn means for the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Verdict {
    /// The connectivity, as [`smooth_connectivity`] left it.
    connectivity: SyncConnectivity,
    /// Whether the next turn starts at once.
    more_to_read: bool,
}

/// How a [`wait_after`] ended: the loop ends on `Cancelled`, and runs another
/// turn on `Woken` (a manual trigger or an active-provider config edit) or
/// `IntervalElapsed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    /// The cancellation token fired: the loop must end.
    Cancelled,
    /// A manual/config wake fired: run the next turn now.
    Woken,
    /// The jittered interval elapsed: run the next turn.
    IntervalElapsed,
}

/// Wait between turns according to the last turn's connectivity verdict.
///
/// A `Degraded` verdict is a permanent/config condition (auth, deny-host,
/// validation) that no plain retry resolves, so this backs off to the long
/// `degraded_interval` instead of the regular cadence — a broken provider is not
/// hammered every minute. Crucially it still WAITS that interval (it does not park
/// forever): a fault at the gateway then self-heals on the next long-backoff tick, and a
/// provider-config edit (`update_provider` for the active provider) or a manual
/// `trigger_sync` fires the wake and resumes the loop at once. Every other verdict
/// (Online, Offline, a local failure, or the no-provider early return) waits the
/// regular `interval`; Offline is a normal mode that retries next tick. The wait is
/// biased so cancellation always wins, and a wake remembered by `Notify` during the
/// turn wins immediately (coalesced refresh). Both intervals are parameters so the
/// loop passes the production values while tests pass short ones to exercise the
/// elapse and wake/cancel paths deterministically.
async fn wait_after(
    verdict: Option<SyncConnectivity>,
    interval: Duration,
    degraded_interval: Duration,
    cancel: &CancellationToken,
    wake: &tokio::sync::Notify,
) -> WaitOutcome {
    // What the user has to see to is not hammered every minute; a keychain that is asked
    // may even ask the user. A config edit, an unlock or a manual trigger wakes the loop
    // at once.
    let wait = match verdict {
        None
        | Some(
            SyncConnectivity::Online | SyncConnectivity::Offline | SyncConnectivity::NotStored,
        ) => interval,
        Some(
            SyncConnectivity::Degraded
            | SyncConnectivity::KeyRejected
            | SyncConnectivity::NeedsUnlock
            | SyncConnectivity::KeyMissing
            | SyncConnectivity::KeyUnavailable,
        ) => degraded_interval,
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => WaitOutcome::Cancelled,
        () = wake.notified() => WaitOutcome::Woken,
        () = tokio::time::sleep(wait) => WaitOutcome::IntervalElapsed,
    }
}

/// Smooth a raw per-turn connectivity verdict into the verdict the loop publishes
/// and schedules on, requiring corroboration before the high-alarm `KeyRejected`
/// latches: a SINGLE auth-rejected turn stays `Degraded` (it could be a transient
/// edge/proxy 401), and only the SECOND-or-later CONSECUTIVE auth rejection surfaces
/// `KeyRejected` ("update your key"). `consecutive_auth_failures` is the count
/// INCLUDING the current turn (so it is ≥1 whenever `raw == KeyRejected`). Any
/// non-auth verdict resets the counter (handled by the caller). Returns the
/// effective verdict.
fn smooth_connectivity(raw: SyncConnectivity, consecutive_auth_failures: u32) -> SyncConnectivity {
    match raw {
        SyncConnectivity::KeyRejected if consecutive_auth_failures >= 2 => {
            SyncConnectivity::KeyRejected
        }
        // A first (uncorroborated) auth rejection reads as a generic permanent/config
        // problem, not "your key is rejected" — same long backoff, calmer signal.
        SyncConnectivity::KeyRejected => SyncConnectivity::Degraded,
        other => other,
    }
}

/// Run exactly one turn on the worker pool and publish its outcome, returning the
/// loop-relevant connectivity verdict (already smoothed).
///
/// Returns `None` for the no-provider early return and for a torn-down engine
/// (cancel fired during the turn); otherwise `Some(smoothed_connectivity)`. The raw
/// per-turn verdict is the turn outcome's connectivity, or `NotStored` for a local
/// DB / abandoned-pool failure; it is then smoothed by [`smooth_connectivity`] so a
/// single 401 stays `Degraded` and only a corroborated (≥2 consecutive) auth
/// rejection surfaces `KeyRejected`. The SAME smoothed verdict is both published and
/// used by the loop to schedule the next wait, so the banner severity and the backoff
/// never disagree.
///
/// `consecutive_auth_failures` is the running count of back-to-back auth-rejected
/// turns, owned by the loop and updated here: incremented when the raw verdict is
/// `KeyRejected`, reset to zero on any other raw verdict. The early-return paths (no
/// provider, torn-down engine) publish no connectivity and so leave the counter
/// untouched, letting the next real turn decide rather than flapping it.
async fn run_one_turn<R: Runtime>(
    app: &AppHandle<R>,
    target: &SyncTarget,
    cancel: &CancellationToken,
    status: &Writer<SyncStatusDto>,
    consecutive_auth_failures: &mut u32,
) -> Option<Verdict> {
    // Mark syncing before the turn so the UI shows the in-flight state.
    update_status(app, status, |s| {
        s.syncing = true;
        s.cycle_progress = "0".to_string();
    });

    // The whole turn is one job of the worker pool: it waits for the gateway, for the
    // database, and perhaps for the keychain, and none of them may hold up the runtime.
    let worker = app.state::<AppState>().worker().clone();
    let (turn_app, turn_target, turn_cancel) = (app.clone(), target.clone(), cancel.clone());
    let turned = worker
        .run(cancel.clone(), move |_ctx| {
            let state = turn_app.state::<AppState>();
            let turned = turn_of(&state, &turn_target, &turn_cancel);
            // Also when the engine is stopped meanwhile: what was read is here.
            if let Ok((turn, _)) = &turned {
                state.announce_records(&turn_app, turn.has_changed_records());
            }
            turned
        })
        .await
        // An abandoned job reads like a failure of the database: the next one tries.
        .unwrap_or(Err(NoTurn::Failed));

    // Stopped meanwhile: what the turn came to is of no interest any more.
    if cancel.is_cancelled() {
        return None;
    }

    let raw = match &turned {
        Err(NoTurn::NoProvider) => {
            // Nothing to sync. Leave the connectivity (and the auth counter) as it is
            // for the next turn.
            update_status(app, status, |s| s.syncing = false);
            return None;
        }
        Ok((turn, _)) => turn.connectivity,
        Err(NoTurn::NotAGateway) => SyncConnectivity::Degraded,
        Err(NoTurn::Unreachable) => SyncConnectivity::Offline,
        Err(NoTurn::Failed) => SyncConnectivity::NotStored,
    };
    let done = turned.ok();
    // Update the consecutive-auth-failure counter, then smooth: a single 401 stays
    // Degraded; only the second-or-later consecutive one surfaces KeyRejected. Any
    // non-auth verdict resets the corroboration count.
    if raw == SyncConnectivity::KeyRejected {
        *consecutive_auth_failures = consecutive_auth_failures.saturating_add(1);
    } else {
        *consecutive_auth_failures = 0;
    }
    let smoothed = smooth_connectivity(raw, *consecutive_auth_failures);

    // Publish the SMOOTHED connectivity (not the raw turn verdict).
    apply_outcome(app, status, done.as_ref(), smoothed);

    // New records may have mail among them. The Inbox engine finds it by its own
    // interval too; this only saves the wait. It does nothing while locked, when no
    // Inbox engine runs.
    if done.as_ref().is_some_and(|(turn, _)| turn.inserted > 0) {
        app.state::<AppState>().wake_inbox();
    }

    // The loop schedules its next wait on the SAME smoothed verdict it published, so
    // the backoff and the banner severity stay consistent.
    Some(Verdict {
        connectivity: smoothed,
        more_to_read: done.is_some_and(|(turn, _)| turn.more_to_read),
    })
}

/// What a turn came to, and how many records of the feed are here after it.
type Done = (TurnOutcome, Option<i64>);

/// Why a turn did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoTurn {
    /// There is no such provider any more, or it has another address.
    NoProvider,
    /// The gateway did not say which network it serves, being out of reach.
    Unreachable,
    /// What answers at the address does not answer like a gateway.
    NotAGateway,
    /// The database failed.
    Failed,
}

/// Run one turn for `target`. Blocks for as long as it takes.
///
/// The provider is read fresh for each turn, so that a change of it is picked up without
/// restarting the loop.
fn turn_of(
    state: &AppState,
    target: &SyncTarget,
    cancel: &CancellationToken,
) -> Result<Done, NoTurn> {
    let manager = state.provider_manager();
    let row = manager.get_row(&target.provider_id);
    let Some(row) = row.ok().filter(|row| row.base_url == target.base_url) else {
        return Err(NoTurn::NoProvider);
    };
    // At every turn: what it said before may have been said by another gateway, which this
    // one has taken the place of. Its records would then be stored among those of the other
    // chain, and nothing could tell them apart any more.
    let network = manager.ask_network(&row).map_err(|err| match err {
        NoNetwork::Unreachable => NoTurn::Unreachable,
        NoNetwork::NotAGateway => NoTurn::NotAGateway,
    })?;
    let base_url = row.base_url.clone();
    let source = WorkerFeedSource::new(base_url.clone(), || state.key_of_gateway(&row));
    let now = crate::db::now_secs();
    let turn = run_turn(state.db(), &base_url, network, &source, cancel, now).map_err(|err| {
        note_failure(state.db(), &err);
        NoTurn::Failed
    })?;
    let conn = state.db().get();
    let mirrored = conn.and_then(|conn| Ok(records::count(&conn, turn.feed.shown())?));
    Ok((turn, mirrored.ok()))
}

/// What is known about a provider before an engine says more: what the last one left in
/// the database. Nothing but zeros if there is no such provider or the database does not
/// answer.
pub(crate) fn status_from_db(state: &AppState, provider_id: &str) -> SyncStatusDto {
    let mut status = SyncStatusDto::idle(provider_id.to_string());
    let Ok(row) = state.provider_manager().get_row(provider_id) else {
        return status;
    };
    let Some(network) = crate::provider::network_of(&row) else {
        return status;
    };
    let Ok(conn) = state.db().get() else {
        return status;
    };
    if let Ok(Some(feed)) = feeds::get(&conn, &row.base_url, network) {
        status.mirrored_count = records::count(&conn, feed.shown()).unwrap_or(0).to_string();
        status.mark_feed(&feed);
    }
    status
}

/// Fold what a turn came to, with the number of records that are here after it, into
/// the published status.
///
/// The connectivity to publish is supplied by the caller, already SMOOTHED by
/// [`smooth_connectivity`], so a single 401 publishes `Degraded` and only a
/// corroborated auth rejection publishes `KeyRejected`. A turn that did not run leaves
/// everything else as it was.
fn apply_outcome<R: Runtime>(
    app: &AppHandle<R>,
    status: &Writer<SyncStatusDto>,
    done: Option<&Done>,
    connectivity: SyncConnectivity,
) {
    update_status(app, status, |s| {
        s.syncing = false;
        s.connectivity = Some(connectivity);
        if let Some((turn, mirrored)) = done {
            if let Some(mirrored) = mirrored {
                s.mirrored_count = mirrored.to_string();
            }
            s.cycle_progress = (turn.inserted + turn.moved).to_string();
            s.mark_feed(&turn.feed);
        }
    });
}

/// Change the status and tell the window. A frame that cannot be told must not stop the
/// loop.
fn update_status<R: Runtime>(
    app: &AppHandle<R>,
    status: &Writer<SyncStatusDto>,
    change: impl FnOnce(&mut SyncStatusDto),
) {
    status.write(change, |status| {
        let _ = SyncStatusChanged(status).emit(app);
    });
}

/// The interval to wait before the next turn, with full jitter on top so a fleet
/// does not sync in lockstep.
fn jittered_interval() -> Duration {
    SYNC_INTERVAL + full_jitter(INTERVAL_JITTER)
}

/// Full jitter over `[0, cap]`, from a cheap process-local source (no RNG
/// dependency). The exact distribution is unimportant; the point is only to break
/// lockstep turns.
fn full_jitter(cap: Duration) -> Duration {
    let cap_ms = cap.as_millis() as u64;
    if cap_ms == 0 {
        return Duration::ZERO;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::from(d.subsec_nanos()))
        .unwrap_or(0);
    Duration::from_millis(nanos % (cap_ms + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration as StdDuration;

    use crate::db::providers;
    use crate::fixtures::{provider, take_from, tx, Fixture};
    use crate::network::DeploymentNetwork;
    use crate::state::testing::app_state;

    fn target(provider_id: &str) -> SyncTarget {
        SyncTarget {
            provider_id: provider_id.to_string(),
            base_url: "https://gateway.example".to_string(),
        }
    }

    #[test]
    fn connectivity_latches_key_rejected_only_after_two_consecutive_auth_failures() {
        // A single (uncorroborated) auth rejection stays Degraded — it could be a
        // transient edge/proxy 401 — so the scary "API key rejected" banner does not
        // latch on one bad turn.
        assert_eq!(
            smooth_connectivity(SyncConnectivity::KeyRejected, 1),
            SyncConnectivity::Degraded,
            "a first auth failure stays degraded"
        );
        // The second-or-later consecutive auth rejection surfaces KeyRejected.
        assert_eq!(
            smooth_connectivity(SyncConnectivity::KeyRejected, 2),
            SyncConnectivity::KeyRejected,
            "a corroborated (2nd) auth failure latches key-rejected"
        );
        assert_eq!(
            smooth_connectivity(SyncConnectivity::KeyRejected, 3),
            SyncConnectivity::KeyRejected,
            "further consecutive auth failures stay key-rejected"
        );
        // Non-auth verdicts pass through untouched regardless of the counter (a
        // residual counter never reshapes a non-auth verdict).
        assert_eq!(
            smooth_connectivity(SyncConnectivity::Online, 0),
            SyncConnectivity::Online
        );
        assert_eq!(
            smooth_connectivity(SyncConnectivity::Offline, 0),
            SyncConnectivity::Offline
        );
        assert_eq!(
            smooth_connectivity(SyncConnectivity::Degraded, 1),
            SyncConnectivity::Degraded
        );
    }

    #[test]
    fn records_of_another_chain_do_not_get_among_those_of_the_first() {
        // The gateway at the address is replaced by one of a test network.
        let serves = Arc::new(std::sync::Mutex::new("mainnet"));
        let now_serves = Arc::clone(&serves);
        let address = crate::fixtures::answering_to(move |head| {
            let network = *now_serves.lock().unwrap();
            let body = if head[0].contains("/health") {
                serde_json::json!({ "status": "ok", "network": network, "db_ok": true })
            } else {
                let record = Fixture::open(network.as_bytes());
                let row = record.row(&tx(network.len() as u32), 1);
                let row = serde_json::json!({
                    "tx_hash": row.tx_hash, "id": row.id, "status": row.status,
                    "block_height": row.block_height, "block_time": row.block_time,
                    "num_confirmations": row.num_confirmations, "scheme": row.scheme,
                    "item_count": row.item_count, "signer_ed25519": row.signer_ed25519,
                    "metadata_cbor_base64": row.metadata_cbor_base64,
                    "conformance_profile": null,
                });
                serde_json::json!({
                    "object": "list", "data": [row], "has_more": false,
                    "next_cursor": null, "url": "/records", "tip_block_height": 1,
                })
            };
            (200, body.to_string())
        });
        let (_dir, state) = app_state();
        let added = state.provider_manager().add("A".into(), address).unwrap();
        let target = SyncTarget {
            provider_id: added.id.clone(),
            base_url: added.base_url,
        };
        let read = || {
            let turn = turn_of(&state, &target, &CancellationToken::new());
            assert!(turn.is_ok_and(|(turn, count)| turn.inserted == 1 && count == Some(1)));
            let conn = state.db().get().unwrap();
            crate::provider::shown(&conn).unwrap()
        };
        let main = read();
        assert_eq!(main.network, Some(DeploymentNetwork::Mainnet));
        *serves.lock().unwrap() = "preprod";
        let test = read();
        assert_eq!(test.network, Some(DeploymentNetwork::Preprod));
        let conn = state.db().get().unwrap();
        assert_eq!(records::count(&conn, main).unwrap(), 1);
    }

    #[test]
    fn full_jitter_stays_within_the_cap() {
        for _ in 0..50 {
            assert!(full_jitter(Duration::from_secs(5)) <= Duration::from_secs(5));
        }
        assert_eq!(full_jitter(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn jittered_interval_is_within_the_expected_band() {
        let d = jittered_interval();
        assert!(d >= SYNC_INTERVAL);
        assert!(d <= SYNC_INTERVAL + INTERVAL_JITTER);
    }

    #[test]
    fn stop_cancels_the_token() {
        let engine = SyncEngine::new(target("p"));
        assert!(!engine.cancel_token().is_cancelled());
        engine.stop();
        assert!(engine.cancel_token().is_cancelled());
    }

    #[test]
    fn drop_cancels_the_token() {
        let engine = SyncEngine::new(target("p"));
        let token = engine.cancel_token();
        drop(engine);
        assert!(token.is_cancelled(), "dropping the handle cancels its loop");
    }

    /// The manual-refresh wake coalesces: multiple `trigger` calls while no waiter
    /// is parked store at most one permit, so a running turn is followed by
    /// exactly one extra turn, never one-per-trigger. This pins the `Notify`
    /// semantics the loop relies on for single-flight, coalesced refresh.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn triggers_coalesce_into_a_single_pending_wake() {
        let engine = SyncEngine::new(target("p"));
        // Three triggers with no parked waiter store a single permit.
        engine.trigger();
        engine.trigger();
        engine.trigger();
        // The first wait returns immediately (the stored permit).
        let wake = std::sync::Arc::clone(&engine.wake);
        tokio::time::timeout(Duration::from_millis(200), wake.notified())
            .await
            .expect("a pending wake must be consumed at once");
        // A second wait has no permit left: it must time out, proving the three
        // triggers coalesced into exactly one wake rather than three.
        let wake2 = std::sync::Arc::clone(&engine.wake);
        let timed_out = tokio::time::timeout(Duration::from_millis(100), wake2.notified())
            .await
            .is_err();
        assert!(timed_out, "coalesced triggers leave no second pending wake");
    }

    // --- a Degraded verdict backs off long but still retries; a wake resumes --

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_degraded_verdict_backs_off_the_long_interval_rather_than_the_regular_one() {
        // A Degraded verdict waits the DEGRADED interval, not the regular one: with a
        // tiny regular interval and a long degraded interval the wait must NOT elapse
        // inside a window that the regular interval would have elapsed within —
        // proving the longer backoff was selected (a broken provider is not hammered
        // every minute), while the sleep arm is still present (it is not a park).
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        let elapsed_too_soon = tokio::time::timeout(
            StdDuration::from_millis(150),
            wait_after(
                Some(SyncConnectivity::Degraded),
                StdDuration::from_millis(10),
                StdDuration::from_secs(3600),
                &cancel,
                &wake,
            ),
        )
        .await;
        assert!(
            elapsed_too_soon.is_err(),
            "a Degraded wait backs off the long interval, not the regular cadence"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_degraded_verdict_still_elapses_and_retries_after_the_long_backoff() {
        // The degraded backoff is a long WAIT, never a forever-park: once the
        // (here short, for determinism) degraded interval elapses the wait returns
        // IntervalElapsed so the loop runs another turn — a conservatively
        // mis-classified transient fault self-heals on this retry.
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        let outcome = wait_after(
            Some(SyncConnectivity::Degraded),
            StdDuration::from_secs(3600),
            StdDuration::from_millis(20),
            &cancel,
            &wake,
        )
        .await;
        assert_eq!(
            outcome,
            WaitOutcome::IntervalElapsed,
            "a Degraded wait elapses on its backoff interval and retries"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wake_resumes_a_degraded_backoff_promptly() {
        // A manual trigger / active-provider config edit fires the wake; a degraded
        // loop mid-backoff must resume (return Woken) at once, not wait out the long
        // interval — a real config fix recovers immediately.
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        wake.notify_one();
        let outcome = wait_after(
            Some(SyncConnectivity::Degraded),
            StdDuration::from_secs(3600),
            StdDuration::from_secs(3600),
            &cancel,
            &wake,
        )
        .await;
        assert_eq!(
            outcome,
            WaitOutcome::Woken,
            "a wake ends the backoff at once"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancellation_ends_a_degraded_backoff_promptly() {
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        cancel.cancel();
        let outcome = wait_after(
            Some(SyncConnectivity::Degraded),
            StdDuration::from_secs(3600),
            StdDuration::from_secs(3600),
            &cancel,
            &wake,
        )
        .await;
        assert_eq!(
            outcome,
            WaitOutcome::Cancelled,
            "cancel ends the degraded backoff"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_non_degraded_verdict_waits_the_regular_interval() {
        // An Online/Offline verdict waits the regular interval (and elapses), proving
        // the two verdicts select different waits: the regular cadence here, the long
        // backoff above.
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        let outcome = wait_after(
            Some(SyncConnectivity::Offline),
            StdDuration::from_millis(20),
            StdDuration::from_secs(3600),
            &cancel,
            &wake,
        )
        .await;
        assert_eq!(
            outcome,
            WaitOutcome::IntervalElapsed,
            "a non-Degraded verdict elapses on the regular interval"
        );
    }

    #[test]
    fn the_status_from_the_last_run_is_that_of_the_gateway_and_its_chain() {
        let (_dir, state) = app_state();
        let gateway = provider("p1", true);
        let page = [Fixture::open(b"a").row(&tx(1), 9)];
        take_from(
            state.db(),
            &gateway.base_url,
            DeploymentNetwork::Mainnet,
            &page,
        );
        providers::insert(&state.db().get().unwrap(), &gateway).unwrap();
        let before = status_from_db(&state, "p1");
        assert_eq!(before.mirrored_count, "1");
        assert_eq!(before.last_synced_at, None);
        assert!(!before.backfill_complete);

        state
            .db()
            .with_tx(|tx| {
                let network = DeploymentNetwork::Mainnet;
                let before = feeds::get_or_create(tx, &gateway.base_url, network)?;
                let mut feed = before.clone();
                feed.synced_at = Some(5);
                feed.tip_height = Some(20);
                feed.read_to_height = Some(9);
                feeds::advance(tx, &before, &feed)
            })
            .unwrap();
        let after = status_from_db(&state, "p1");
        assert_eq!(after.last_synced_at.as_deref(), Some("5"));
        assert_eq!(after.tip_block_height.as_deref(), Some("20"));
        assert!(after.backfill_complete);

        let unknown = status_from_db(&state, "nobody");
        assert_eq!(unknown, SyncStatusDto::idle("nobody".to_string()));
    }

    #[test]
    fn nothing_is_read_for_a_gateway_whose_network_is_not_known() {
        let (_dir, state) = app_state();
        let cancel = CancellationToken::new();
        let mut gateway = provider("p1", true);
        gateway.health_json = None;
        gateway.base_url = "http://127.0.0.1:1".to_string();
        let at = |base_url: &str| SyncTarget {
            provider_id: "p1".to_string(),
            base_url: base_url.to_string(),
        };
        providers::insert(&state.db().get().unwrap(), &gateway).unwrap();
        let turned = turn_of(&state, &at("http://127.0.0.1:1"), &cancel);
        assert_eq!(turned.unwrap_err(), NoTurn::Unreachable);
        let feeds: i64 = state
            .db()
            .get()
            .unwrap()
            .query_row("SELECT count(*) FROM feed", [], |row| row.get(0))
            .unwrap();
        assert_eq!(feeds, 0);
        // The user has given the gateway another address since the engine began.
        let turned = turn_of(&state, &at("https://before.example"), &cancel);
        assert_eq!(turned.unwrap_err(), NoTurn::NoProvider);
    }
}
