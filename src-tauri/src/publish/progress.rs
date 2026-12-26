//! How far a publication is, for the window.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::worker::CancellationToken;

/// The shortest time between two reports of the same stage. Nobody can see more changes.
const REPORT_INTERVAL: Duration = Duration::from_millis(100);

/// What is being done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// A file is being read.
    Reading,
    /// A file is being sealed.
    Sealing,
    /// A file is being stored.
    Storing,
    /// The record is being sent.
    Sending,
}

/// How far a publication is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    /// The record it is at, from 0, of how many.
    pub part: u32,
    pub parts: u32,
    /// The file of that record it is at, from 0, of how many.
    pub file: u32,
    pub files: u32,
    /// How much of the file is done.
    pub done_bytes: u64,
    pub total_bytes: u64,
    /// The gateway does not answer. It goes on when the gateway does.
    pub waiting: bool,
}

/// Tells how far a publication is: every new stage at once, and in between now and then.
///
/// A cancelled one tells nothing more. Whoever cancelled it was answered at once, while
/// the job can take minutes to stop.
#[derive(Clone)]
pub struct Reporter {
    tell: Arc<dyn Fn(Progress) + Send + Sync>,
    cancel: CancellationToken,
    last: Arc<Mutex<Option<(Progress, Instant)>>>,
}

impl Reporter {
    /// `tell` hears nothing more once `cancel` is tripped.
    #[must_use]
    pub fn new(tell: Arc<dyn Fn(Progress) + Send + Sync>, cancel: CancellationToken) -> Self {
        Self {
            tell,
            cancel,
            last: Arc::default(),
        }
    }

    pub(super) fn report(&self, progress: Progress) {
        if self.cancel.is_cancelled() {
            return;
        }
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let is_expected = last.is_some_and(|(last, at)| {
            let same_step = Progress {
                done_bytes: progress.done_bytes,
                ..last
            } == progress;
            same_step
                && at.elapsed() < REPORT_INTERVAL
                && progress.done_bytes < progress.total_bytes
        });
        if !is_expected {
            *last = Some((progress, Instant::now()));
            (self.tell)(progress);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Progress = Progress {
        stage: Stage::Storing,
        part: 0,
        parts: 1,
        file: 0,
        files: 2,
        done_bytes: 0,
        total_bytes: 1000,
        waiting: false,
    };

    #[test]
    fn every_change_but_that_of_the_bytes_is_told_at_once() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        let reporter = Reporter::new(
            Arc::new({
                let told = Arc::clone(&told);
                move |progress| told.lock().unwrap().push(progress)
            }),
            cancel.clone(),
        );
        for done_bytes in 0..=1000 {
            reporter.report(Progress { done_bytes, ..AT });
        }
        let waits = Progress {
            waiting: true,
            ..AT
        };
        let next = Progress { file: 1, ..AT };
        reporter.report(waits);
        reporter.report(next);
        cancel.cancel();
        reporter.report(AT);

        let told = told.lock().unwrap();
        assert_eq!(told[0], AT);
        assert!(told.contains(&Progress {
            done_bytes: 1000,
            ..AT
        }));
        assert_eq!(told[told.len() - 2..], [waits, next]);
        assert!(told.len() < 100, "{} reports", told.len());
    }
}
