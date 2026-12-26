//! How long the quotes are good that a record was sent under.
//!
//! Something on the way can hold a request back, and the gateway publishes the record when
//! it gets there, as long as it takes the quote. So that it does not have the record is the
//! last word only once the quote is over.
//!
//! That is not read from the clock of the device, which can be set to anything: a quote
//! counts from the moment this run of the app first saw it, for as long as it was good when
//! it was asked for.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::price::Quote;

/// A quote is taken to be good for no less than this. Gateways keep one for 15 minutes, and
/// what one says of itself is wrong when the clock of the device is.
const AT_LEAST: Duration = Duration::from_secs(16 * 60);

/// Nor for longer than this, for the same reason.
const AT_MOST: Duration = Duration::from_secs(24 * 60 * 60);

/// The quotes that records were sent under, and when each of them is over.
pub struct SeenQuotes {
    until: Mutex<HashMap<String, Duration>>,
    /// How long the app has been running.
    uptime: fn() -> Duration,
}

impl Default for SeenQuotes {
    fn default() -> Self {
        static START: OnceLock<Instant> = OnceLock::new();
        Self::new(|| START.get_or_init(Instant::now).elapsed())
    }
}

impl SeenQuotes {
    #[must_use]
    pub fn new(uptime: fn() -> Duration) -> Self {
        Self {
            until: Mutex::default(),
            uptime,
        }
    }

    /// The quotes that were seen so far are over.
    #[cfg(test)]
    pub(super) fn end_all(&self) {
        for until in self.until.lock().unwrap().values_mut() {
            *until = Duration::ZERO;
        }
    }

    /// Whether no gateway takes this quote any more. One that is seen for the first time
    /// may still be taken, however old it is.
    #[must_use]
    pub fn is_over(&self, quote: &Quote) -> bool {
        let now = (self.uptime)();
        let lasts = quote.lasts().unwrap_or(AT_MOST).clamp(AT_LEAST, AT_MOST);
        let mut seen = self.until.lock().unwrap_or_else(PoisonError::into_inner);
        now >= *seen.entry(quote.id.clone()).or_insert(now + lasts)
    }
}
