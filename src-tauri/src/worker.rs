//! The worker pool: where the app does what takes time.
//!
//! The Label 309 SDK blocks while it waits for a server or reads a file, and so does the
//! database. On the thread of the window, or on one that answers its commands, that
//! would stop the app. So such work runs on a pool:
//!
//! - no more than a few jobs run at once, and the others wait for their turn;
//! - a job gets the token it can be cancelled by, and looks at it between two steps: a
//!   thread that is blocked cannot be stopped from outside. Whoever waits for the job is
//!   answered as soon as it is cancelled, however long the job itself still takes.
//!
//! The queue has no limit of its own. One person starts a handful of jobs, not
//! thousands, and what could be thousands (looking through all records for a new
//! identity) is one job.

use std::sync::Arc;

use tokio::sync::Semaphore;
// Whoever cancels a job takes the token from here.
pub use tokio_util::sync::CancellationToken;

/// Why a job has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerError {
    /// It was cancelled, before it started or while it was running.
    Cancelled,
    /// It panicked.
    JoinFailed,
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerError::Cancelled => f.write_str("operation cancelled"),
            WorkerError::JoinFailed => f.write_str("worker task failed to complete"),
        }
    }
}

impl std::error::Error for WorkerError {}

/// A pool that runs a few blocking jobs at a time.
#[derive(Debug, Clone)]
pub struct WorkerPool {
    permits: Arc<Semaphore>,
}

impl WorkerPool {
    /// A pool that runs at most `max_concurrency` jobs at once, and at least one.
    #[must_use]
    pub fn new(max_concurrency: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(max_concurrency.max(1))),
        }
    }

    /// How many jobs could start now without waiting.
    #[must_use]
    pub fn available_permits(&self) -> usize {
        self.permits.available_permits()
    }

    /// Run `job` when it is its turn, and return what it returns. It is given `cancel`,
    /// to look at while it works.
    ///
    /// # Errors
    ///
    /// - [`WorkerError::Cancelled`] as soon as `cancel` is tripped. A job that has not
    ///   started by then never does, but for one whose turn has just come. One that is
    ///   running keeps its place in the pool until it has ended.
    /// - [`WorkerError::JoinFailed`] if the job panicked.
    pub async fn run<T, F>(&self, cancel: CancellationToken, job: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&CancellationToken) -> T + Send + 'static,
    {
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(WorkerError::Cancelled),
            permit = Arc::clone(&self.permits).acquire_owned() => {
                permit.map_err(|_| WorkerError::JoinFailed)?
            }
        };
        let its_token = cancel.clone();
        let mut running = tokio::task::spawn_blocking(move || {
            let out = job(&its_token);
            drop(permit);
            out
        });
        // What a cancelled job still returns is not wanted, so the cancel is looked at
        // first.
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(WorkerError::Cancelled),
            out = &mut running => out.map_err(|_| WorkerError::JoinFailed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn run_returns_the_job_value() {
        let pool = WorkerPool::new(4);
        let out = pool
            .run(CancellationToken::new(), |_ctx| 2 + 3)
            .await
            .expect("job should succeed");
        assert_eq!(out, 5);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pre_cancelled_job_does_not_run() {
        let pool = WorkerPool::new(4);
        let ran = Arc::new(AtomicUsize::new(0));
        let ran2 = Arc::clone(&ran);
        let token = CancellationToken::new();
        token.cancel();

        let result = pool
            .run(token, move |_ctx| {
                ran2.fetch_add(1, Ordering::SeqCst);
            })
            .await;

        assert_eq!(result, Err(WorkerError::Cancelled));
        assert_eq!(ran.load(Ordering::SeqCst), 0, "job body must not have run");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancellation_stops_a_running_job_promptly() {
        let pool = WorkerPool::new(4);
        let token = CancellationToken::new();

        // A long job that cooperatively polls the token, as real SDK work will.
        let iterations = Arc::new(AtomicUsize::new(0));
        let iterations2 = Arc::clone(&iterations);
        let job_token = token.clone();
        let handle = tokio::spawn(async move {
            pool.run(job_token, move |ctx| {
                for _ in 0..100_000 {
                    if ctx.is_cancelled() {
                        return "stopped";
                    }
                    iterations2.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(1));
                }
                "completed"
            })
            .await
        });

        // Let it spin a little, then cancel.
        tokio::time::sleep(Duration::from_millis(30)).await;
        token.cancel();

        let result = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("job must finish promptly after cancellation")
            .expect("spawn join");

        // Cancellation is terminal: `run` resolves `Cancelled`, discarding the
        // job's own return value — the caller asked to cancel, so it uniformly
        // gets `Cancelled` rather than a partial result it would have to
        // second-guess (the same outcome whether the token tripped before, while
        // queued, or mid-run).
        assert_eq!(result, Err(WorkerError::Cancelled));
        // Cooperation still matters: the job polled the token and stopped its loop
        // promptly instead of running all 100k iterations, so its background
        // thread frees its permit quickly rather than grinding to completion.
        assert!(
            iterations.load(Ordering::SeqCst) < 100_000,
            "the cooperative job must short-circuit its loop on cancellation"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrency_is_bounded_by_the_permit_count() {
        const LIMIT: usize = 3;
        const JOBS: usize = 12;
        let pool = WorkerPool::new(LIMIT);

        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..JOBS {
            let pool = pool.clone();
            let in_flight = Arc::clone(&in_flight);
            let max_seen = Arc::clone(&max_seen);
            handles.push(tokio::spawn(async move {
                pool.run(CancellationToken::new(), move |_ctx| {
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    // Record the high-water mark of concurrent jobs.
                    max_seen.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                })
                .await
            }));
        }

        for h in handles {
            h.await.expect("spawn join").expect("job ok");
        }

        let peak = max_seen.load(Ordering::SeqCst);
        assert!(peak >= 1, "jobs must have actually run");
        assert!(
            peak <= LIMIT,
            "at most {LIMIT} jobs may run at once, observed {peak}"
        );
        // After everything drains, all permits are back.
        assert_eq!(pool.available_permits(), LIMIT);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancellation_while_queued_for_a_permit_returns_promptly() {
        // A single-permit pool with one long job holding the permit. A second job
        // queued behind it, then cancelled, must return Cancelled without ever
        // running its body and without waiting for the long job to release.
        let pool = WorkerPool::new(1);

        let release = CancellationToken::new();
        let release_for_blocker = release.clone();
        let pool_for_blocker = pool.clone();
        let blocker = tokio::spawn(async move {
            pool_for_blocker
                .run(CancellationToken::new(), move |ctx| {
                    // Hold the only permit until told to release.
                    while !release_for_blocker.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    ctx.is_cancelled()
                })
                .await
        });

        // Give the blocker time to take the permit.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(pool.available_permits(), 0);

        let queued_token = CancellationToken::new();
        let ran = Arc::new(AtomicUsize::new(0));
        let ran2 = Arc::clone(&ran);
        let pool_for_queued = pool.clone();
        let queued_tok = queued_token.clone();
        let queued = tokio::spawn(async move {
            pool_for_queued
                .run(queued_tok, move |_ctx| {
                    ran2.fetch_add(1, Ordering::SeqCst);
                })
                .await
        });

        // Cancel the queued job while it waits for the (still-held) permit.
        tokio::time::sleep(Duration::from_millis(20)).await;
        queued_token.cancel();

        let queued_result = tokio::time::timeout(Duration::from_secs(1), queued)
            .await
            .expect("queued job must return promptly on cancel while blocked on a permit")
            .expect("spawn join");
        assert_eq!(queued_result, Err(WorkerError::Cancelled));
        assert_eq!(
            ran.load(Ordering::SeqCst),
            0,
            "queued job body must not run"
        );

        // Clean up the blocker.
        release.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(1), blocker)
            .await
            .expect("blocker must finish")
            .expect("spawn join");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancellation_frees_the_caller_even_if_the_job_ignores_the_token() {
        // A job that NEVER polls the token, standing in for a non-cooperative or
        // wedged blocking call. Cancelling it must still free the caller promptly
        // via the abandon path — the background thread runs to completion, but the
        // caller does not wait for it.
        let pool = WorkerPool::new(4);
        let token = CancellationToken::new();
        let job_token = token.clone();
        let handle = tokio::spawn(async move {
            pool.run(job_token, move |_ctx| {
                // Ignores the token entirely and runs well past the cancel point.
                std::thread::sleep(Duration::from_millis(300));
            })
            .await
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        token.cancel();

        let result = tokio::time::timeout(Duration::from_millis(150), handle)
            .await
            .expect("caller must be freed on cancel, not wait for the ignoring job")
            .expect("spawn join");
        assert_eq!(result, Err(WorkerError::Cancelled));
    }
}
