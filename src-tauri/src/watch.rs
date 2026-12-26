//! What a download in progress asks of the one who started it, and tells them.
//! Content is downloaded to open a file and to check a record.

use std::cell::Cell;
use std::io::{self, Read};
use std::time::{Duration, Instant};

/// The shortest time between two reports of the same phase. A gigabyte arrives in
/// thousands of pieces, and nobody can see that many changes.
const REPORT_INTERVAL: Duration = Duration::from_millis(100);

/// What it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Other downloads go first.
    Waiting,
    /// The content is being downloaded.
    Downloading,
    /// The content is being decrypted and compared with the record.
    Checking,
}

/// How far it has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// What it is doing.
    pub phase: Phase,
    /// How many bytes of the phase are done.
    pub done: u64,
    /// How many there are, when that is known.
    pub total: Option<u64>,
}

/// The two ends of a download in progress: whether it may go on, and how far it is.
pub struct Watch<'a> {
    may_continue: &'a dyn Fn() -> bool,
    on_step: &'a dyn Fn(Step),
    last: Cell<Option<(Phase, Instant)>>,
}

impl<'a> Watch<'a> {
    /// Ask `may_continue` between any two pieces of work, and tell `on_step` each
    /// new phase and, now and then, how far it is.
    #[must_use]
    pub fn new(may_continue: &'a dyn Fn() -> bool, on_step: &'a dyn Fn(Step)) -> Self {
        Self {
            may_continue,
            on_step,
            last: Cell::new(None),
        }
    }

    /// Whether it may go on. It may not once the person cancelled it, or the vault
    /// locked while a file was being opened.
    #[must_use]
    pub fn may_continue(&self) -> bool {
        (self.may_continue)()
    }

    /// Report how far `phase` is.
    pub fn report(&self, phase: Phase, done: u64, total: Option<u64>) {
        let recent = self.last.get().is_some_and(|(last, at)| {
            last == phase && at.elapsed() < REPORT_INTERVAL && total != Some(done)
        });
        if recent {
            return;
        }
        self.last.set(Some((phase, Instant::now())));
        (self.on_step)(Step { phase, done, total });
    }
}

/// A reader that reports how much of it was read as [`Phase::Checking`].
pub struct WatchedReader<'a, R> {
    inner: R,
    watch: &'a Watch<'a>,
    done: u64,
    total: u64,
}

impl<'a, R: Read> WatchedReader<'a, R> {
    /// Read `inner`, which holds `total` bytes.
    pub fn new(inner: R, watch: &'a Watch<'a>, total: u64) -> Self {
        Self {
            inner,
            watch,
            done: 0,
            total,
        }
    }
}

impl<R: Read> Read for WatchedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.done += read as u64;
        self.watch
            .report(Phase::Checking, self.done, Some(self.total));
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_phase_is_told_at_its_start_and_at_its_end_and_seldom_between() {
        let steps = RefCell::new(Vec::new());
        let on_step = |step: Step| steps.borrow_mut().push(step);
        let watch = Watch::new(&|| true, &on_step);
        for done in 0..=1000 {
            watch.report(Phase::Downloading, done, Some(1000));
        }
        let content = [0u8; 10];
        let mut reader = WatchedReader::new(&content[..], &watch, 10);
        io::copy(&mut reader, &mut io::sink()).unwrap();

        let steps = steps.into_inner();
        assert_eq!(steps.first().unwrap().done, 0);
        assert!(steps.contains(&Step {
            phase: Phase::Downloading,
            done: 1000,
            total: Some(1000),
        }));
        assert!(steps.contains(&Step {
            phase: Phase::Checking,
            done: 10,
            total: Some(10),
        }));
        assert!(steps.len() < 100, "{} reports", steps.len());
    }
}
