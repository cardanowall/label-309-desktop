//! The per-identity trial-decrypt inbox engine.
//!
//! A background task, sibling to the global-mirror sync engine, that
//! trial-decrypts the sealed subset of the local mirror against each unlocked
//! identity's recipient keys and records the matches. It is the inverse of the
//! mirror engine's lock-independence: it **needs** an unlocked session (it holds
//! recipient keys for the duration of a batch), so it runs only while the vault
//! is unlocked and is stopped on every lock path.
//!
//! ## Why a separate engine, not a step of the sync
//!
//! How far a gateway's feed has been read needs no key and moves while the vault is
//! locked; how far an identity has tried the records needs the vault open. "New
//! here" is not "new to an identity": one that is imported when every record is here
//! already must still find its old messages. Decrypting in the sync would drag the
//! unlocked session into work that needs none. So the two are sibling engines that
//! share their shape (cancel token + wake + status + interval) and nothing else.

pub mod engine;
pub mod scan;

#[cfg(test)]
mod tests;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;

pub use engine::InboxEngine;

/// The base interval between scan cycles. The correctness fallback: the engine is
/// also woken on unlock, on a new identity, and after a sync that stored something,
/// so this only bounds how stale a quiescent inbox can get.
pub const INBOX_SCAN_INTERVAL: Duration = Duration::from_secs(60);

/// Full-jitter span added on top of each interval wait so a fleet does not scan
/// in lockstep.
pub const INBOX_SCAN_JITTER: Duration = Duration::from_secs(5);

/// The short delay between cycles when a cycle exhausted its work budget with more
/// to scan. It self-wakes quickly to keep a large or flooded backfill fast (still
/// "seconds" for a normal mirror) without busy-spinning the worker — the wait is
/// cancellable and wake-aware, so a lock or a manual refresh still preempts it.
pub const INBOX_BUDGET_RESUME_DELAY: Duration = Duration::from_millis(50);

/// Full-jitter span on the budget-resume delay (so the effective resume delay is
/// ~50–150ms), again to break lockstep across a fleet.
pub const INBOX_BUDGET_RESUME_JITTER: Duration = Duration::from_millis(100);

/// Sealed records trial-decrypted per write-transaction batch. Small enough to
/// keep lock latency (a lock waits at most one batch) and progress granularity
/// snappy, large enough to amortise the per-batch transaction overhead.
pub const INBOX_SCAN_BATCH: usize = 64;

/// A per-cycle work budget, measured in trial-decrypt SLOTS — not records.
///
/// Real scan work is records × sealed-items × lagging-identities × slots, so a
/// flooded or near-cap feed (many recipients per envelope, many lagging
/// identities) multiplies far beyond the record count; budgeting on records would
/// let such a feed monopolise the worker pool for one giant pass. When a cycle
/// attempts this many slots with work still pending, it commits its progress
/// (watermarks persist per fully-scanned batch) and the engine self-wakes after a
/// short, cancellable delay to continue — time-slicing a large or flooded backfill
/// into bounded, cancellable, battery-respectful units. The default lets a normal
/// mirror complete in one or a few cycles.
pub const MAX_DECRYPT_SLOTS_PER_CYCLE: u64 = 50_000;

/// This build's crypto profile: the set of KEMs it can trial-decrypt — X25519 and
/// X-Wing (ML-KEM-768 + X25519). Bumping this when a new KEM is added resets every
/// identity's watermark so mail that was opaque under the prior profile is
/// re-examined automatically.
pub const CRYPTO_PROFILE: i64 = 1;

/// How old a message's block may be (in seconds) for the user to be told about it:
/// one hour.
///
/// A record reaches the app some minutes after its block, and an hour covers that
/// with room to spare. What waited longer while the app was closed is not announced
/// all at once: the unread badge has it.
pub(crate) const NOTIFY_RECENCY_WINDOW_SECS: i64 = 3600;

/// A message to tell the user about: for an identity that had caught up before, from
/// a recent block, neither read, nor dismissed, nor from a blocked sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxArrival {
    /// The identity that can open it.
    pub identity_id: String,
    /// The transaction of the record.
    pub tx_hash: String,
}

/// The public, non-secret inbox-scan status the UI renders. No secret material;
/// 64-bit sequence values cross the boundary as decimal strings, matching the
/// sync-status convention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InboxScanStatusDto {
    /// Whether a scan cycle is currently running.
    pub scanning: bool,
    /// Per-identity backfill progress, one entry per unlocked identity. Empty
    /// while locked (no identities to scan).
    pub identities: Vec<InboxIdentityScanDto>,
}

impl InboxScanStatusDto {
    /// The status while the vault is locked.
    #[must_use]
    pub fn idle() -> Self {
        Self {
            scanning: false,
            identities: Vec::new(),
        }
    }
}

/// One identity's scan progress for the "scanning history" banner. While
/// `backfilled` is false the UI shows a progress hint from `scanned_seq` /
/// `target_seq`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InboxIdentityScanDto {
    /// The identity this progress belongs to (`identity_meta.id`).
    pub identity_id: String,
    /// Whether the one-time historical backfill has completed for this identity.
    pub backfilled: bool,
    /// The highest `mirror_seq` this identity has scanned, as a decimal string.
    pub scanned_seq: String,
    /// The current mirror tip (`MAX(mirror_seq)`), as a decimal string — the
    /// backfill target.
    pub target_seq: String,
}
