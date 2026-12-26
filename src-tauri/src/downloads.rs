//! The queue of content downloads.
//!
//! Content may be gigabytes, so downloading it does not share the worker pool with
//! the short calls: a balance, a price, or the sync never waits for a film. Here
//!
//! - a few downloads run at a time and the others wait their turn;
//! - one file is downloaded once: a second request for it waits for the first and
//!   then finds it in the cache;
//! - every download has an id, chosen by the window before it asks, by which it is
//!   cancelled.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use tokio::sync::Mutex as Turn;

use crate::worker::{CancellationToken, WorkerError, WorkerPool};

/// How many downloads run at a time.
pub const MAX_RUNNING: usize = 3;

/// How many cancellations are remembered that came before the download itself.
const MAX_EARLY_CANCELS: usize = 32;

/// What a download is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPurpose {
    /// To open an item. It ends when the vault locks: nothing may be opened then.
    Open,
    /// To check a record against its public content. It touches no secret, so a
    /// lock does not concern it.
    Verify,
}

/// The queue.
#[derive(Debug)]
pub struct Downloads {
    pool: WorkerPool,
    wanted: Wanted,
    /// Whose turn it is to download a file. An entry lives while somebody holds or
    /// awaits it.
    turns: Mutex<HashMap<String, Weak<Turn<()>>>>,
}

type Wanted = Arc<Mutex<Register>>;

/// What the window said about its downloads.
#[derive(Debug, Default)]
struct Register {
    /// The downloads somebody still wants, by id.
    live: HashMap<String, (DownloadPurpose, CancellationToken)>,
    /// Cancelled ids that were not live. The window sends a request and its
    /// cancellation one after the other, and they can arrive in the other order. An id
    /// of a download that had just ended gets here too, so only the latest are kept.
    early: VecDeque<String>,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            pool: WorkerPool::new(MAX_RUNNING),
            wanted: Arc::default(),
            turns: Mutex::default(),
        }
    }
}

impl Downloads {
    /// Announce the download `id`, which can be cancelled from now until the
    /// returned value drops. `None` when a download with this id is still wanted: two
    /// of them could not be told apart.
    #[must_use]
    pub fn begin(&self, id: &str, purpose: DownloadPurpose) -> Option<Download> {
        let cancel = CancellationToken::new();
        let mut register = lock(&self.wanted);
        if register.live.contains_key(id) {
            return None;
        }
        if let Some(at) = register.early.iter().position(|early| early == id) {
            register.early.remove(at);
            cancel.cancel();
        }
        register
            .live
            .insert(id.to_string(), (purpose, cancel.clone()));
        Some(Download {
            id: id.to_string(),
            cancel,
            wanted: Arc::clone(&self.wanted),
        })
    }

    /// Run `job`, which downloads the content at `file`, when its turn comes.
    ///
    /// `on_wait` is called if that is not now. A cancelled download returns at
    /// once, whether it waited or ran; a running job notices at its next step.
    ///
    /// # Errors
    ///
    /// [`WorkerError::Cancelled`] when the download was cancelled, and
    /// [`WorkerError::JoinFailed`] when the job panicked.
    pub async fn run<T, F>(
        &self,
        download: &Download,
        file: &str,
        on_wait: impl Fn(),
        job: F,
    ) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let turn = self.turn(file);
        let _turn = match turn.try_lock() {
            Ok(turn) => turn,
            Err(_) => {
                on_wait();
                tokio::select! {
                    biased;
                    () = download.cancel.cancelled() => return Err(WorkerError::Cancelled),
                    turn = turn.lock() => turn,
                }
            }
        };
        if self.pool.available_permits() == 0 {
            on_wait();
        }
        self.pool.run(download.cancel.clone(), move |_| job()).await
    }

    /// Cancel the download `id`, whether it is on or is just about to begin.
    pub fn cancel(&self, id: &str) {
        let mut register = lock(&self.wanted);
        if let Some((_, cancel)) = register.live.get(id) {
            cancel.cancel();
            return;
        }
        if register.early.len() == MAX_EARLY_CANCELS {
            register.early.pop_front();
        }
        register.early.push_back(id.to_string());
    }

    /// Cancel every download that was to open an item.
    pub fn cancel_opens(&self) {
        for (purpose, cancel) in lock(&self.wanted).live.values() {
            if *purpose == DownloadPurpose::Open {
                cancel.cancel();
            }
        }
    }

    /// Cancel every download.
    pub fn cancel_all(&self) {
        for (_, cancel) in lock(&self.wanted).live.values() {
            cancel.cancel();
        }
    }

    fn turn(&self, file: &str) -> Arc<Turn<()>> {
        let mut turns = lock(&self.turns);
        turns.retain(|_, turn| turn.strong_count() > 0);
        if let Some(turn) = turns.get(file).and_then(Weak::upgrade) {
            return turn;
        }
        let turn = Arc::new(Turn::new(()));
        turns.insert(file.to_string(), Arc::downgrade(&turn));
        turn
    }
}

/// One announced download.
#[derive(Debug)]
pub struct Download {
    id: String,
    cancel: CancellationToken,
    wanted: Wanted,
}

impl Download {
    /// The token that says whether the download was cancelled.
    #[must_use]
    pub fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        lock(&self.wanted).live.remove(&self.id);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("downloads Mutex poisoned")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(20);

    /// Start `count` downloads that run until the returned sender is dropped.
    fn occupy(
        downloads: &Arc<Downloads>,
        count: usize,
    ) -> (Vec<mpsc::Sender<()>>, Vec<tokio::task::JoinHandle<()>>) {
        let mut ends = Vec::new();
        let mut tasks = Vec::new();
        for n in 0..count {
            let (end, ended) = mpsc::channel::<()>();
            let downloads = Arc::clone(downloads);
            tasks.push(tokio::spawn(async move {
                let download = downloads
                    .begin(&format!("busy-{n}"), DownloadPurpose::Open)
                    .unwrap();
                let _ = downloads
                    .run(
                        &download,
                        &format!("file-{n}"),
                        || {},
                        move || {
                            let _ = ended.recv();
                        },
                    )
                    .await;
            }));
            ends.push(end);
        }
        (ends, tasks)
    }

    async fn until(condition: impl Fn() -> bool) {
        tokio::time::timeout(LONG, async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the condition is met");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_file_is_downloaded_by_one_at_a_time() {
        let downloads = Arc::new(Downloads::default());
        let (running, most, waited) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        let mut tasks = Vec::new();
        for n in 0..5 {
            let (downloads, running, most, waited) = (
                Arc::clone(&downloads),
                Arc::clone(&running),
                Arc::clone(&most),
                Arc::clone(&waited),
            );
            tasks.push(tokio::spawn(async move {
                let download = downloads
                    .begin(&n.to_string(), DownloadPurpose::Open)
                    .unwrap();
                let on_wait = || {
                    waited.fetch_add(1, Ordering::SeqCst);
                };
                downloads
                    .run(&download, "the same file", on_wait, move || {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(15));
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
                    .unwrap();
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1);
        assert!(waited.load(Ordering::SeqCst) > 0);
        assert!(lock(&downloads.wanted).live.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cancelled_download_returns_while_it_waits_and_while_it_runs() {
        let downloads = Arc::new(Downloads::default());
        let (ends, tasks) = occupy(&downloads, MAX_RUNNING);
        until(|| downloads.pool.available_permits() == 0).await;

        // It waits for a place in the queue, and never runs.
        let queued = Arc::clone(&downloads);
        let waiting = tokio::spawn(async move {
            let download = queued.begin("waiting", DownloadPurpose::Open).unwrap();
            queued
                .run(
                    &download,
                    "another file",
                    || {},
                    || panic!("it was cancelled"),
                )
                .await
        });
        until(|| lock(&downloads.wanted).live.contains_key("waiting")).await;
        downloads.cancel("waiting");
        let result: Result<(), _> = tokio::time::timeout(LONG, waiting).await.unwrap().unwrap();
        assert_eq!(result, Err(WorkerError::Cancelled));

        // The running ones have not noticed anything yet and are let go all the same.
        downloads.cancel_all();
        for task in tasks {
            tokio::time::timeout(LONG, task).await.unwrap().unwrap();
        }
        drop(ends);
    }

    #[test]
    fn a_cancellation_counts_though_it_came_before_the_download() {
        let downloads = Downloads::default();
        downloads.cancel("early");
        let early = downloads.begin("early", DownloadPurpose::Open).unwrap();
        assert!(early.cancel_token().is_cancelled());
        let other = downloads.begin("other", DownloadPurpose::Open).unwrap();
        assert!(!other.cancel_token().is_cancelled());

        // It was about that one download, and is not kept for ever.
        drop(early);
        let again = downloads.begin("early", DownloadPurpose::Open).unwrap();
        assert!(!again.cancel_token().is_cancelled());
        for n in 0..=MAX_EARLY_CANCELS {
            downloads.cancel(&format!("late-{n}"));
        }
        assert_eq!(lock(&downloads.wanted).early.len(), MAX_EARLY_CANCELS);
    }

    #[test]
    fn an_id_stands_for_one_download_at_a_time() {
        let downloads = Downloads::default();
        let first = downloads.begin("id", DownloadPurpose::Open).unwrap();
        assert!(downloads.begin("id", DownloadPurpose::Open).is_none());
        downloads.cancel("id");
        assert!(first.cancel_token().is_cancelled());
        drop(first);
        assert!(downloads.begin("id", DownloadPurpose::Open).is_some());
    }

    #[test]
    fn a_lock_ends_the_opens_and_not_a_verification() {
        let downloads = Downloads::default();
        let open = downloads.begin("open", DownloadPurpose::Open).unwrap();
        let verify = downloads.begin("verify", DownloadPurpose::Verify).unwrap();
        downloads.cancel_opens();
        assert!(open.cancel_token().is_cancelled());
        assert!(!verify.cancel_token().is_cancelled());

        // The window went away: nobody waits for either.
        downloads.cancel_all();
        assert!(verify.cancel_token().is_cancelled());
    }
}
