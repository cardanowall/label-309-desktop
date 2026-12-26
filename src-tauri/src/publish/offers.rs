//! What a publication would cost, as the user was shown it, until they confirm it.
//!
//! The window is shown the price and gets a number for it. What the user confirms is
//! therefore what was priced, down to the files and the readers: the window has no way to
//! say anything else with the number.

use std::sync::{Mutex, PoisonError};

use super::plan::PartPlan;
use super::price::{at_most, Price};
use crate::db::publications::PublishedBefore;
use crate::ipc::error::IpcError;
use crate::network::DeploymentNetwork;

/// How long an offer can be taken up, in seconds. The window asks for a new one before
/// that; see [`Offer::lasts_secs`].
const LASTS_SECS: i64 = 16 * 60;

/// How long the window shows an offer at most, in seconds. Gateways keep a quote for 15
/// minutes.
const SHOWN_SECS: u64 = 15 * 60;

/// A quote that seems to last for less than this, in seconds, was read by a clock that is
/// wrong.
const LEAST_SECS: u64 = 60;

/// How many offers are kept. The user sees one at a time, and an answer that was asked for
/// earlier may still come in after it.
const KEPT: usize = 4;

/// What the user was shown a price for.
pub struct Offer {
    /// The signing key (hex) of the identity that would publish it.
    pub author: String,
    pub provider_id: String,
    /// What the user calls the gateway.
    pub provider_label: String,
    pub provider_fingerprint: String,
    pub network: DeploymentNetwork,
    /// How often the vault had been locked or opened when the price was asked for.
    pub unlock_generation: u64,
    /// Unix seconds.
    pub offered_at: i64,
    pub parts: Vec<OfferedPart>,
    /// What published some of it before, or may have. It is paid for again.
    pub published_before: Option<PublishedBefore>,
}

impl Offer {
    /// What everything costs, in USD micro-cents.
    ///
    /// # Errors
    ///
    /// As [`Price::total`].
    pub fn price_usd_micros(&self) -> Result<u64, IpcError> {
        self.parts.iter().try_fold(0_u64, |sum, part| {
            Ok(sum.saturating_add(part.price.total(&part.price.nothing_stored())?))
        })
    }

    /// How long the window is to show it, in seconds: until the first of its quotes ends.
    /// The app replaces one that ended earlier than it seemed, if it costs no more than the
    /// user agreed to.
    #[must_use]
    pub fn lasts_secs(&self) -> u32 {
        let quotes = self
            .parts
            .iter()
            .filter_map(|part| part.price.quote.lasts());
        shown_secs(quotes.map(|lasts| lasts.as_secs()))
    }

    /// The most everything may cost, if the user agrees to that price.
    ///
    /// # Errors
    ///
    /// As [`Price::total`].
    pub fn at_most_usd_micros(&self) -> Result<u64, IpcError> {
        self.price_usd_micros().map(at_most)
    }
}

/// For how long an offer is shown whose quotes last for so many seconds.
fn shown_secs(quotes: impl Iterator<Item = u64>) -> u32 {
    let shortest = quotes
        .filter(|secs| *secs >= LEAST_SECS)
        .fold(SHOWN_SECS, u64::min);
    u32::try_from(shortest).unwrap_or(u32::MAX)
}

/// One record of an offer.
pub struct OfferedPart {
    pub plan: PartPlan,
    pub price: Price,
    /// What it publishes, as [`PartPlan::what`] says it.
    pub what: String,
    /// The leaves of its Merkle batch.
    pub leaves: Vec<[u8; 32]>,
}

/// The offers that can be taken up.
#[derive(Default)]
pub struct Offers(Mutex<Vec<(String, Offer)>>);

impl Offers {
    /// Keep an offer, and return the id it can be taken up by.
    pub fn keep(&self, offer: Offer) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let mut offers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if offers.len() == KEPT {
            offers.remove(0);
        }
        offers.push((id.clone(), offer));
        id
    }

    /// Take an offer up. It is gone then: what the user confirms once is published once.
    #[must_use]
    pub fn take(&self, id: &str, now: i64) -> Option<Offer> {
        let mut offers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = offers.iter().position(|(known, _)| known == id)?;
        let (_, offer) = offers.remove(index);
        (0..LASTS_SECS)
            .contains(&now.saturating_sub(offer.offered_at))
            .then_some(offer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(offered_at: i64) -> Offer {
        Offer {
            author: String::new(),
            provider_id: String::new(),
            provider_label: String::new(),
            provider_fingerprint: String::new(),
            network: DeploymentNetwork::Mainnet,
            unlock_generation: 0,
            offered_at,
            parts: Vec::new(),
            published_before: None,
        }
    }

    #[test]
    fn an_offer_is_taken_up_once_and_in_time() {
        let offers = Offers::default();
        let id = offers.keep(offer(1_000));
        assert!(offers.take("another", 1_000).is_none());
        assert_eq!(offers.take(&id, 1_000).unwrap().offered_at, 1_000);
        assert!(offers.take(&id, 1_000).is_none());
        for (now, is_good) in [(999, false), (1_959, true), (1_960, false)] {
            let id = offers.keep(offer(1_000));
            assert_eq!(offers.take(&id, now).is_some(), is_good, "{now}");
        }
    }

    #[test]
    fn an_offer_is_shown_until_its_first_quote_ends() {
        for (last, shown) in [
            (&[][..], 900),
            (&[600, 300, 700], 300),
            (&[3_600], 900),
            // By a clock that is wrong they have ended, or are about to.
            (&[0, 20], 900),
        ] {
            assert_eq!(shown_secs(last.iter().copied()), shown, "{last:?}");
        }
    }

    #[test]
    fn the_newest_offers_are_kept_however_many_there_are() {
        let offers = Offers::default();
        let ids: Vec<String> = (0..10).map(|at| offers.keep(offer(at))).collect();
        assert!(offers.take(&ids[5], 10).is_none());
        assert!(offers.take(&ids[6], 10).is_some());
        assert!(offers.take(&ids[9], 10).is_some());
    }
}
