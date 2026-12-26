//! Reading the public records from the active gateway.
//!
//! A long-lived background task brings the gateway's `/records` feed into the local
//! database and reports whether the gateway answers. It reads and writes public
//! data only, so it runs **while the vault is locked**.
//!
//! ## The order of reading
//!
//! The feed runs from the newest block down, 15 blocks behind the tip, where a
//! record no longer changes its place. The task reads it from the top down to what
//! it has read before; the first time, to the end. A read that is cut short goes on
//! from the same page, and makes way now and then for what is new on top.
//!
//! A gateway may also add a record far below the top, when its own scan missed one
//! and goes back. For that the whole feed is read once more, a page at a time and
//! slowly, again and again.
//!
//! ## Nothing is deleted
//!
//! What was read stays, whatever a gateway says later: another gateway at the same
//! address, or a tip that went down, is no evidence that a transaction is gone. A
//! record that turns up in another block moves there.

pub mod classify;
pub mod engine;
pub mod turn;

#[cfg(test)]
mod tests;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::db::feeds::Feed;

pub use classify::classify;
pub use engine::{SyncEngine, SyncTarget};
pub use turn::{run_turn, FeedError, FeedSource, TurnOutcome, WorkerFeedSource};

/// The page size requested from the feed. The gateway clamps to its own ceiling
/// (100); we honour whatever it returns.
pub const SYNC_PAGE_LIMIT: u64 = 100;

/// How many pages one turn reads at most, beside that of the recheck. Between turns
/// the status is published and the Inbox is told about new records, so a long first
/// reading holds up neither.
pub const PAGES_PER_TURN: u32 = 20;

/// How often a long walk down makes way for what is new on top, in seconds.
pub const TOP_INTERVAL: i64 = 60;

/// How many rows of one block a gateway is believed to have. A block holds some
/// hundreds of transactions; pages that stay in one block for longer than this are
/// the same ones over and over.
pub const MAX_ROWS_OF_ONE_BLOCK: i64 = 10_000;

/// How often the recheck of the whole feed reads a page, in seconds. It is there for
/// what is rare, and a page is some 200 KB.
pub const RECHECK_PAGE_INTERVAL: i64 = 10 * 60;

/// How often the recheck starts over, in seconds.
pub const RECHECK_ROUND_INTERVAL: i64 = 24 * 60 * 60;

/// The base interval between turn starts. A desktop mirror need not poll tighter
/// than this; the records feed has no push channel.
pub const SYNC_INTERVAL: Duration = Duration::from_secs(60);

/// The full-jitter span added on top of each interval wait, so a fleet of clients
/// does not sync in lockstep.
pub const INTERVAL_JITTER: Duration = Duration::from_secs(5);

/// The retry interval after a `Degraded` turn. A degraded verdict is a
/// permanent/config condition (auth, validation) that a plain retry will not fix,
/// so the loop backs off hard — much longer than [`SYNC_INTERVAL`] — rather than
/// hammering a broken provider every minute. It still retries (it does not park
/// forever), for what the gateway is wrong about can end without anybody doing
/// something here, and a real config fix wakes the loop immediately through the
/// existing wake paths.
pub const DEGRADED_RETRY_INTERVAL: Duration = Duration::from_secs(600);

/// The connectivity verdict the engine reports for a turn.
///
/// `Offline` is a normal mode, never an error: a transient transport/5xx failure
/// leaves the mirror untouched and the next interval retries. `Degraded` is a
/// permanent/config condition (validation, decode, deny-host) that a plain retry
/// will not resolve — the user must fix the provider — so the loop backs off to the
/// long [`DEGRADED_RETRY_INTERVAL`] rather than retrying every minute, while a config
/// fix still wakes it immediately. `KeyRejected` is the auth-specific permanent
/// failure (HTTP 401): split out from `Degraded` so the UI can name the KEY as the
/// fix; it shares the same long backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncConnectivity {
    /// At least one page synced successfully this turn.
    Online,
    /// The turn ended on a transient failure before any success; retry next tick.
    Offline,
    /// The turn ended on a permanent/config failure (validation, decode, deny-host,
    /// or a `403`/Forbidden that an edge/proxy policy can return without the key
    /// being bad).
    Degraded,
    /// The turn's authenticated read was rejected by the gateway with HTTP 401: the
    /// API key is invalid or for the wrong plane. Distinct from `Degraded` (other
    /// permanent/config failures, including a `403`/Forbidden) so the UI can name the
    /// KEY as the fix. A retry alone will not clear it — the user must update the key.
    KeyRejected,
    /// The gateway lets nobody read without a key, and the vault is locked, while which
    /// no key is used. An unlock is all it takes.
    NeedsUnlock,
    /// The gateway lets nobody read without a key, and there is none for it here.
    KeyMissing,
    /// The gateway lets nobody read without a key, and the system's keychain, which has
    /// it, cannot be read now.
    KeyUnavailable,
    /// What the gateway sent could not be stored on this device, or what is known of its
    /// feed could not be read. That is nothing about the gateway.
    NotStored,
}

/// The public, non-secret sync-status projection the UI renders.
///
/// Every chain/DB integer crosses the boundary as a decimal `String` (matching
/// the balance event), so a 64-bit value never narrows to a JavaScript number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncStatusDto {
    /// The provider this is about: the active one, or empty if there is none.
    pub provider_id: String,
    /// The connectivity verdict of the last completed turn. `None` before there is one,
    /// also where there is none to come: no provider, or the reading is switched off.
    pub connectivity: Option<SyncConnectivity>,
    /// Whether a turn is currently running.
    pub syncing: bool,
    /// Last successful sync wall-clock, unix seconds as a decimal string, or
    /// `None` if never synced.
    pub last_synced_at: Option<String>,
    /// Last observed chain tip height as a decimal string, or `None`.
    pub tip_block_height: Option<String>,
    /// How many records of the gateway's chain are here, as a decimal string.
    pub mirrored_count: String,
    /// How many records the last turn brought or moved, as a decimal string. `0` while
    /// a turn is running.
    pub cycle_progress: String,
    /// Whether the feed has been read to its end once.
    pub backfill_complete: bool,
}

impl SyncStatusDto {
    /// The status before anything is known.
    #[must_use]
    pub fn idle(provider_id: String) -> Self {
        Self {
            provider_id,
            connectivity: None,
            syncing: false,
            last_synced_at: None,
            tip_block_height: None,
            mirrored_count: "0".to_string(),
            cycle_progress: "0".to_string(),
            backfill_complete: false,
        }
    }

    /// Say how far `feed` has been read.
    fn mark_feed(&mut self, feed: &Feed) {
        self.backfill_complete = feed.read_to_height.is_some();
        self.last_synced_at = feed.synced_at.map(|v| v.to_string());
        self.tip_block_height = feed.tip_height.map(|v| v.to_string());
    }
}
