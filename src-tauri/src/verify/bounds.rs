//! How much an online check may take.
//!
//! The person sees how much has arrived and can give the check up, so its time has no
//! limit, and a file of many gigabytes is compared like a small one: its bytes are
//! hashed as they pass. A list is held in memory whole while it is folded to its root,
//! so it gets a lower ceiling. The verifier has one ceiling for both. The second one is
//! put into the transport here.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use cardanowall::verifier::fetch::{
    FetchTransport, Limit, OutboundError, TransportAnswer, TransportRequest, VerifyLimits,
};
use cardanowall::verifier::{ProgressClaim, VerifyProgress};

use crate::open::{MAX_FILE_BYTES, MAX_IN_MEMORY_BYTES};

/// The largest list a check holds. The longest one this app publishes takes about half
/// of it.
const MAX_LIST_BYTES: u64 = MAX_IN_MEMORY_BYTES as u64;

/// The transport of one check, which breaks off a list that is too large.
pub(super) struct Bounds<'a> {
    transport: &'a dyn FetchTransport,
    /// Whether the body that is being read is such a list.
    is_over: Arc<AtomicBool>,
    lists_cut: Mutex<BTreeSet<usize>>,
}

impl<'a> Bounds<'a> {
    /// The bounds of a check whose requests go through `transport`.
    pub(super) fn new(transport: &'a dyn FetchTransport) -> Self {
        Self {
            transport,
            is_over: Arc::default(),
            lists_cut: Mutex::default(),
        }
    }

    /// What the verifier itself is to keep to: only the size of one file, so that a file
    /// it left because of a limit is always one that is too large.
    pub(super) fn limits() -> VerifyLimits {
        VerifyLimits {
            max_fetch_bytes: Some(MAX_FILE_BYTES),
            run_timeout_ms: Limit::Unlimited,
            max_total_fetch_bytes: Limit::Unlimited,
            max_fetch_attempts: Limit::Unlimited,
            ..VerifyLimits::default()
        }
    }

    /// Look at how much of a claim has arrived. If it is a list that is or announces to
    /// be too large, the next read of it fails.
    pub(super) fn weigh(&self, progress: &VerifyProgress<'_>) {
        let size = progress.total.unwrap_or(0).max(progress.received);
        if progress.claim == ProgressClaim::Merkle && size > MAX_LIST_BYTES {
            self.cut().insert(progress.index);
            self.is_over.store(true, Ordering::Relaxed);
        }
    }

    /// The positions of the lists that were broken off.
    pub(super) fn lists_cut(&self) -> BTreeSet<usize> {
        self.cut().clone()
    }

    fn cut(&self) -> MutexGuard<'_, BTreeSet<usize>> {
        self.lists_cut.lock().expect("lists Mutex poisoned")
    }
}

impl FetchTransport for Bounds<'_> {
    fn fetch(
        &self,
        url: &str,
        request: &TransportRequest<'_>,
    ) -> Result<TransportAnswer, OutboundError> {
        // A check has one request at a time, and this is the next one.
        self.is_over.store(false, Ordering::Relaxed);
        let answer = self.transport.fetch(url, request)?;
        Ok(TransportAnswer {
            body: Box::new(Bounded {
                body: answer.body,
                is_over: Arc::clone(&self.is_over),
            }),
            ..answer
        })
    }
}

struct Bounded {
    body: Box<dyn Read + Send>,
    is_over: Arc<AtomicBool>,
}

impl Read for Bounded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.is_over.load(Ordering::Relaxed) {
            return Err(io::Error::other(
                "the list is larger than this app holds in memory",
            ));
        }
        self.body.read(buf)
    }
}
