//! The inbox-engine handle and its background loop.
//!
//! Mirrors the sync engine's proven shape — `new` builds it with a fresh
//! cancellation token (spawning no loop), `spawn` starts the loop, `stop`
//! cancels, `trigger` wakes it for an immediate scan, `Drop` cancels as defence
//! in depth — but unlike the sync engine it is **lock-dependent**: each cycle
//! needs an unlocked session for recipient keys, so a locked cycle is a no-op and
//! the engine is stopped on every lock path (centralised in
//! [`AppState::lock_session`](crate::state::AppState::lock_session)).

use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event;

use crate::board::Writer;
use crate::ipc::events::{InboxChanged, InboxScanChanged};
use crate::state::AppState;
use crate::worker::CancellationToken;

use super::scan::{run_pass, PassEnd};
use super::{
    InboxIdentityScanDto, InboxScanStatusDto, INBOX_BUDGET_RESUME_DELAY,
    INBOX_BUDGET_RESUME_JITTER, INBOX_SCAN_INTERVAL, INBOX_SCAN_JITTER,
    MAX_DECRYPT_SLOTS_PER_CYCLE,
};

/// A live inbox-engine handle. Dropping it cancels the loop (defence in depth);
/// the app state always also calls [`InboxEngine::stop`] explicitly on lock.
pub struct InboxEngine {
    cancel: CancellationToken,
    /// Wakes the loop for an immediate scan, bypassing the interval (manual
    /// refresh, a new identity, or a sync that stored something).
    wake: Arc<tokio::sync::Notify>,
}

impl Default for InboxEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl InboxEngine {
    /// Build an engine handle with a fresh cancellation token, spawning **no**
    /// loop. The caller installs the handle, then [`spawn`](InboxEngine::spawn)s
    /// the loop.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancel: CancellationToken::new(),
            wake: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Stop the loop: cancel the token so the interval wait, the manual-wake
    /// select, and any in-flight batch abandon at the next boundary.
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// The handle's cancellation token, shared with the spawned loop.
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Wake the loop for an immediate scan. Coalesced: a wake during a running
    /// cycle is remembered and runs exactly one follow-up cycle.
    pub fn trigger(&self) {
        self.wake.notify_one();
    }

    /// Start the background loop: it cycles on the jittered interval (wake-able by
    /// [`trigger`](InboxEngine::trigger)) until the token cancels, and writes what comes
    /// of it on the board.
    ///
    /// Generic over the Tauri runtime so a mock runtime can drive the loop in
    /// tests; production passes the real `AppHandle`.
    pub fn spawn<R: Runtime>(&self, app: AppHandle<R>, status: Writer<InboxScanStatusDto>) {
        let cancel = self.cancel.clone();
        let wake = Arc::clone(&self.wake);

        tauri::async_runtime::spawn(async move {
            run_loop(app, cancel, wake, status).await;
        });
    }
}

impl Drop for InboxEngine {
    fn drop(&mut self) {
        // A handle dropped without an explicit stop still cancels, so a loop can
        // never outlive its handle.
        self.cancel.cancel();
    }
}

/// The background loop: cycle → publish → wait → repeat, until cancelled.
async fn run_loop<R: Runtime>(
    app: AppHandle<R>,
    cancel: CancellationToken,
    wake: Arc<tokio::sync::Notify>,
    status: Writer<InboxScanStatusDto>,
) {
    loop {
        if cancel.is_cancelled() {
            return;
        }

        let end = run_one_cycle(&app, &cancel, &status).await;

        if cancel.is_cancelled() {
            return;
        }

        // A budget-exhausted cycle has work pending: self-wake after a SHORT,
        // cancellable delay to continue promptly rather than waiting a full
        // interval — fast for a large backfill, but not a busy-spin (it honours
        // cancel and battery). Every other outcome waits the jittered interval.
        let wait = match end {
            Some(PassEnd::OutOfBudget | PassEnd::Overtaken) => budget_resume_delay(),
            _ => jittered_interval(),
        };
        if matches!(
            wait_after(wait, &cancel, &wake).await,
            WaitOutcome::Cancelled
        ) {
            return;
        }
    }
}

/// How a [`wait_after`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    /// The cancellation token fired: end the loop.
    Cancelled,
    /// A manual/auto wake fired: run the next cycle now.
    Woken,
    /// The interval elapsed: run the next cycle.
    IntervalElapsed,
}

/// Wait between cycles, biased so cancellation always wins and a remembered wake
/// resumes immediately. A sleep arm is always present, so the loop can never park
/// forever even with a zero-jitter interval.
async fn wait_after(
    interval: Duration,
    cancel: &CancellationToken,
    wake: &tokio::sync::Notify,
) -> WaitOutcome {
    tokio::select! {
        biased;
        () = cancel.cancelled() => WaitOutcome::Cancelled,
        () = wake.notified() => WaitOutcome::Woken,
        () = tokio::time::sleep(interval) => WaitOutcome::IntervalElapsed,
    }
}

/// Run exactly one scan pass on the worker pool and publish its outcome.
///
/// Returns how the pass ended, or `None` when there was none: the vault was locked,
/// the pool job failed, or the engine was cancelled meanwhile (no stale frame is
/// published in that case).
async fn run_one_cycle<R: Runtime>(
    app: &AppHandle<R>,
    cancel: &CancellationToken,
    status: &Writer<InboxScanStatusDto>,
) -> Option<PassEnd> {
    let state = app.state::<AppState>();

    // Capture the unlock generation; the pass abandons if it changes (a re-lock /
    // re-unlock between cycle start and a batch). A locked vault yields no
    // generation-bearing session, but the pass itself returns the locked error,
    // which we map to idle below.
    let generation = state.unlock_generation();
    if !state.is_unlocked() {
        // Locked: nothing to scan, and the engine is about to be stopped.
        return None;
    }

    publish(app, status, true).await;

    let worker = state.worker().clone();
    let pass_app = app.clone();
    let pass_cancel = cancel.clone();
    // The whole pass (blocking SDK trial-decrypt + rusqlite) runs as one pool job,
    // off the async runtime. `should_continue` folds cancel AND a stale unlock
    // generation, so a re-lock or re-unlock bails the pass within one record.
    let outcome = worker
        .run(cancel.clone(), move |_ctx| {
            let state = pass_app.state::<AppState>();
            let should_continue =
                || !pass_cancel.is_cancelled() && state.unlock_generation() == generation;
            let pass = run_pass(&state, MAX_DECRYPT_SLOTS_PER_CYCLE, &should_continue);
            // Also when the engine is stopped meanwhile: what was found is stored.
            if pass.matched > 0 {
                let _ = InboxChanged {}.emit(&pass_app);
            }
            pass
        })
        .await;

    if cancel.is_cancelled() {
        return None;
    }
    // Before anything else is waited for: meanwhile the user may read the messages. With the
    // generation of the start of the cycle, so if the vault was locked since, the
    // notification names nobody.
    if let Some(pass) = outcome
        .as_ref()
        .ok()
        .filter(|pass| !pass.arrivals.is_empty())
    {
        crate::notify::messages_came(app, &state, generation, &pass.arrivals);
    }
    publish(app, status, false).await;
    Some(outcome.ok()?.end)
}

/// Write on the board whether records are being searched, and how far each identity is.
/// A frame that cannot be told must not stop the loop.
async fn publish<R: Runtime>(
    app: &AppHandle<R>,
    status: &Writer<InboxScanStatusDto>,
    scanning: bool,
) {
    let reader = app.clone();
    let identities = tauri::async_runtime::spawn_blocking(move || read_identity_progress(&reader))
        .await
        .unwrap_or_default();
    status.write(
        |status| {
            *status = InboxScanStatusDto {
                scanning,
                identities,
            };
        },
        |status| {
            let _ = InboxScanChanged(status).emit(app);
        },
    );
}

/// Read each unlocked identity's backfill progress from the DB: its watermark and
/// backfilled flag against the current mirror tip. Empty while locked (no
/// identities to scan) or on a DB error.
pub(crate) fn read_identity_progress<R: Runtime>(app: &AppHandle<R>) -> Vec<InboxIdentityScanDto> {
    let state = app.state::<AppState>();
    // The identity set is the unlocked session's; locked ⇒ no identities. Only the
    // ids are needed here, so derive no recipient secrets.
    let identity_ids = match state.with_session(|session| Ok(session.identity_ids())) {
        Ok(ids) => ids,
        Err(_) => return Vec::new(),
    };
    let Ok(conn) = state.db().get() else {
        return Vec::new();
    };
    let target = crate::db::records::max_mirror_seq(&conn)
        .ok()
        .flatten()
        .unwrap_or(0);
    identity_ids
        .into_iter()
        .map(|id| {
            let scan = crate::db::scans::get(&conn, &id).unwrap_or_default();
            InboxIdentityScanDto {
                identity_id: id,
                backfilled: scan.backfilled,
                scanned_seq: scan.watermark.to_string(),
                target_seq: target.to_string(),
            }
        })
        .collect()
}

/// The interval to wait before the next cycle, with full jitter on top so a fleet
/// does not scan in lockstep.
fn jittered_interval() -> Duration {
    INBOX_SCAN_INTERVAL + full_jitter(INBOX_SCAN_JITTER)
}

/// The short, cancellable delay before a budget-exhausted cycle self-continues,
/// with full jitter so a fleet's resume cycles do not align.
fn budget_resume_delay() -> Duration {
    INBOX_BUDGET_RESUME_DELAY + full_jitter(INBOX_BUDGET_RESUME_JITTER)
}

/// Full jitter over `[0, cap]` from a cheap process-local source (no RNG
/// dependency). The distribution is unimportant; the point is only to break
/// lockstep cycles.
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

    #[test]
    fn stop_cancels_the_token() {
        let engine = InboxEngine::new();
        assert!(!engine.cancel_token().is_cancelled());
        engine.stop();
        assert!(engine.cancel_token().is_cancelled());
    }

    #[test]
    fn drop_cancels_the_token() {
        let engine = InboxEngine::new();
        let token = engine.cancel_token();
        drop(engine);
        assert!(token.is_cancelled(), "dropping the handle cancels its loop");
    }

    /// The manual wake coalesces: multiple `trigger` calls with no parked waiter
    /// store at most one permit, so a running cycle is followed by exactly one
    /// extra cycle.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn triggers_coalesce_into_a_single_pending_wake() {
        let engine = InboxEngine::new();
        engine.trigger();
        engine.trigger();
        engine.trigger();
        let wake = std::sync::Arc::clone(&engine.wake);
        tokio::time::timeout(StdDuration::from_millis(200), wake.notified())
            .await
            .expect("a pending wake must be consumed at once");
        let wake2 = std::sync::Arc::clone(&engine.wake);
        let timed_out = tokio::time::timeout(StdDuration::from_millis(100), wake2.notified())
            .await
            .is_err();
        assert!(timed_out, "coalesced triggers leave no second pending wake");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_after_cancels_promptly() {
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        cancel.cancel();
        let outcome = wait_after(StdDuration::from_secs(3600), &cancel, &wake).await;
        assert_eq!(outcome, WaitOutcome::Cancelled);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_after_wakes_promptly() {
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        wake.notify_one();
        let outcome = wait_after(StdDuration::from_secs(3600), &cancel, &wake).await;
        assert_eq!(outcome, WaitOutcome::Woken);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_after_elapses_on_the_interval() {
        let cancel = CancellationToken::new();
        let wake = tokio::sync::Notify::new();
        let outcome = wait_after(StdDuration::from_millis(10), &cancel, &wake).await;
        assert_eq!(outcome, WaitOutcome::IntervalElapsed);
    }

    #[test]
    fn full_jitter_stays_within_the_cap() {
        for _ in 0..50 {
            assert!(full_jitter(StdDuration::from_secs(5)) <= StdDuration::from_secs(5));
        }
        assert_eq!(full_jitter(StdDuration::ZERO), StdDuration::ZERO);
    }

    #[test]
    fn jittered_interval_is_within_the_expected_band() {
        let d = jittered_interval();
        assert!(d >= INBOX_SCAN_INTERVAL);
        assert!(d <= INBOX_SCAN_INTERVAL + INBOX_SCAN_JITTER);
    }
}
