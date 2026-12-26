//! What a record costs, and how much more than the price they saw the user is ready to pay.
//!
//! Storage is charged when a file arrives at the gateway, at the price of that moment;
//! the publish charges the rest under its quote. Between the two an upload can take
//! hours. So the price a user agreed to is a promise the app keeps by itself: before
//! every step that costs something, what the whole publication would cost now is held
//! against its budget.

use std::time::Duration;

use cardanowall::client::{
    price_after_storing, Label309Client, QuoteBreakdown, QuoteInput, QuoteResponse,
    StoredForPublish,
};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Iso8601;
use time::OffsetDateTime;

use super::errors::map_quote_error;
use crate::ipc::error::{IpcError, IpcErrorCode};

/// A quote older than this is asked for again before anything is paid for. The gateway
/// keeps one for 15 minutes.
const FRESH_SECS: i64 = 5 * 60;

/// Whether something may be paid for at `now` on the strength of a price that was asked for
/// at `asked_at`.
pub(super) fn is_fresh(asked_at: i64, now: i64) -> bool {
    (0..FRESH_SECS).contains(&now.saturating_sub(asked_at))
}

/// The window shows an amount to a hundredth of a cent. A limit is no more exact than that,
/// so that the user sees the very one that holds, also when the price itself had to be
/// rounded.
const SHOWN_USD_MICROS: u64 = 100;

/// The most that may be paid for what the user saw a `price` of. A twentieth more is still
/// that price: the rate of the coin moves all the time, and storing the files can take a
/// while.
#[must_use]
pub fn at_most(price_usd_micros: u64) -> u64 {
    let limit = price_usd_micros.saturating_add(price_usd_micros / 20);
    limit
        .checked_next_multiple_of(SHOWN_USD_MICROS)
        .unwrap_or(limit)
}

/// What a price is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricedShape {
    /// The size of the record.
    pub record_bytes: u64,
    /// How many recipients a sealed record has.
    pub recipient_count: u64,
    /// The size of every file the record stores, as stored: a sealed one by its
    /// ciphertext. Storage is charged per file, so a total alone would price many
    /// small files as one large one.
    pub file_sizes: Vec<u64>,
}

impl PricedShape {
    /// The question to the gateway.
    fn quote_input(&self) -> QuoteInput {
        QuoteInput {
            record_bytes: self.record_bytes,
            recipient_count: self.recipient_count,
            file_sizes: self.file_sizes.clone(),
        }
    }
}

/// How far a file of a record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storing {
    /// It is still to be stored.
    Ahead,
    /// It is stored for this much, in USD micro-cents, if the gateway said.
    Done(Option<u64>),
}

/// The answer of a gateway, as it is kept with a publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub id: String,
    amount: String,
    currency: String,
    /// ISO 8601.
    pub expires_at: String,
    usd_micros: Option<String>,
    /// What the price is made of, if the gateway told.
    pub parts: Option<QuoteParts>,
    /// The account it was asked for with, as
    /// [`provider_fingerprint`](crate::provider::provider_fingerprint) has it. On another one
    /// it says nothing.
    account: String,
    /// Unix seconds, by the clock of this device.
    asked_at: i64,
}

/// The parts of a price, in USD micro-cents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteParts {
    pub network: String,
    pub storage: String,
    pub service: String,
}

impl Quote {
    /// Ask the gateway for a price.
    fn ask(
        client: &Label309Client,
        input: &QuoteInput,
        account: &str,
        now: i64,
    ) -> Result<Self, IpcError> {
        let answer = client.poe().quote(input).map_err(map_quote_error)?;
        Ok(Self::new(&answer, account, now))
    }

    /// The answer to a question asked at `asked_at`.
    fn new(answer: &QuoteResponse, account: &str, asked_at: i64) -> Self {
        Self {
            id: answer.quote_id.clone(),
            amount: answer.amount.clone(),
            currency: answer.currency.clone(),
            expires_at: answer.expires_at.clone(),
            usd_micros: answer.usd_micros.clone(),
            parts: answer.breakdown.as_ref().map(|parts| QuoteParts {
                network: parts.network_usd_micros.clone(),
                storage: parts.storage_usd_micros.clone(),
                service: parts.service_usd_micros.clone(),
            }),
            account: account.to_string(),
            asked_at,
        }
    }

    /// How long it was good for when it was asked for, by the clocks of the gateway and of
    /// this device. `None` if the gateway does not say so in a way that can be read.
    pub(super) fn lasts(&self) -> Option<Duration> {
        let ends = OffsetDateTime::parse(&self.expires_at, &Iso8601::PARSING).ok()?;
        let secs = ends.unix_timestamp().saturating_sub(self.asked_at);
        Some(Duration::from_secs(u64::try_from(secs).unwrap_or(0)))
    }

    /// The whole of it, in USD micro-cents.
    fn total(&self) -> Result<u64, IpcError> {
        let answer = QuoteResponse {
            quote_id: self.id.clone(),
            amount: self.amount.clone(),
            currency: self.currency.clone(),
            expires_at: self.expires_at.clone(),
            usd_micros: self.usd_micros.clone(),
            breakdown: self.parts.as_ref().map(|parts| QuoteBreakdown {
                network_usd_micros: parts.network.clone(),
                storage_usd_micros: parts.storage.clone(),
                service_usd_micros: parts.service.clone(),
            }),
            margin_pct: None,
            margin_source: None,
            fx_age_seconds: None,
        };
        price_after_storing(&StoredForPublish {
            uploaded_under: &answer,
            to_consume: &answer,
            charges: &[None],
        })
        .ok()
        .and_then(|total| u64::try_from(total).ok())
        .ok_or_else(unreadable)
    }

    /// What of it is for storing the files, in USD micro-cents, if the gateway told.
    fn storage(&self) -> Option<u64> {
        let parts = self.parts.as_ref()?;
        let read = |part: &String| part.parse::<u64>().ok();
        // One that cannot be read says nothing about the others either.
        read(&parts.network)
            .and(read(&parts.service))
            .and(read(&parts.storage))
    }
}

fn unreadable() -> IpcError {
    IpcError::new(
        IpcErrorCode::QuoteRejected,
        "The gateway answered with a price that cannot be read.",
    )
}

/// The price of one record.
///
/// What is stored is paid for, and a new quote is one for the rest. So the price is what was
/// spent before the last quote was asked for, and that quote, in which a file that was
/// stored since counts with what was charged for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub shape: PricedShape,
    /// The quote the publish consumes.
    pub quote: Quote,
    /// The files that were still to be stored when it was asked for, by their place in the
    /// shape. It has the price of storing them.
    quoted_files: Vec<usize>,
    /// What storing the others cost, in USD micro-cents. One the gateway did not name a
    /// charge for counts with what it was quoted at.
    spent_usd_micros: u64,
}

impl Price {
    /// Ask the gateway for the price of a record of this shape. `account` is the one it is
    /// asked for with.
    ///
    /// # Errors
    ///
    /// Returns whatever the gateway refuses it for, or an error for an amount that cannot
    /// be counted with.
    pub fn ask(
        client: &Label309Client,
        shape: PricedShape,
        account: &str,
        now: i64,
    ) -> Result<Self, IpcError> {
        let price = Self {
            quote: Quote::ask(client, &shape.quote_input(), account, now)?,
            quoted_files: (0..shape.file_sizes.len()).collect(),
            spent_usd_micros: 0,
            shape,
        };
        price.total(&price.nothing_stored())?;
        Ok(price)
    }

    /// The files of a record none of which is stored.
    #[must_use]
    pub fn nothing_stored(&self) -> Vec<Storing> {
        vec![Storing::Ahead; self.shape.file_sizes.len()]
    }

    /// # Errors
    ///
    /// An internal error: every price is written by [`to_json`](Self::to_json).
    pub fn from_json(json: &str) -> Result<Self, IpcError> {
        serde_json::from_str(json).map_err(|_| IpcError::internal())
    }

    /// # Errors
    ///
    /// An internal error, which does not happen with these types.
    pub fn to_json(&self) -> Result<String, IpcError> {
        serde_json::to_string(self).map_err(|_| IpcError::internal())
    }

    /// Whether something may be paid for at `now` with `account` on the strength of the
    /// quote.
    #[must_use]
    pub fn is_fresh(&self, account: &str, now: i64) -> bool {
        self.quote.account == account && is_fresh(self.quote.asked_at, now)
    }

    /// When the gateway was asked, in Unix seconds.
    pub(super) fn asked_at(&self) -> i64 {
        self.quote.asked_at
    }

    /// The record is of `bytes`. Returns whether that is more than its price was asked for,
    /// and the price has to be [renewed](Self::renew).
    pub(super) fn is_outgrown(&mut self, bytes: u64) -> bool {
        let is_outgrown = bytes > self.shape.record_bytes;
        self.shape.record_bytes = self.shape.record_bytes.max(bytes);
        is_outgrown
    }

    /// Ask the gateway again, for the price of what is still to be paid of the same record.
    /// `files` is how far each of its files is.
    ///
    /// # Errors
    ///
    /// Returns whatever the gateway refuses it for.
    pub fn renew(
        &mut self,
        client: &Label309Client,
        files: &[Storing],
        account: &str,
        now: i64,
    ) -> Result<(), IpcError> {
        let ahead: Vec<usize> = (0..files.len())
            .filter(|index| files[*index] == Storing::Ahead)
            .collect();
        let sizes = |index: &usize| self.shape.file_sizes.get(*index).copied();
        let input = QuoteInput {
            file_sizes: ahead.iter().filter_map(sizes).collect(),
            ..self.shape.quote_input()
        };
        let quote = Quote::ask(client, &input, account, now)?;
        self.spent_usd_micros = self
            .stored_since(files)?
            .saturating_add(self.spent_usd_micros);
        self.quoted_files = ahead;
        self.quote = quote;
        Ok(())
    }

    /// What the files cost that were stored since the last quote was asked for.
    fn stored_since(&self, files: &[Storing]) -> Result<u64, IpcError> {
        let quoted = self.quoted_for_each_file()?;
        Ok(self
            .quoted_files
            .iter()
            .zip(quoted)
            .fold(0_u64, |sum, (index, quoted)| match files.get(*index) {
                Some(Storing::Done(charged)) => sum.saturating_add(charged.unwrap_or(quoted)),
                _ => sum,
            }))
    }

    /// The storage of the quote, divided among its files by their sizes. A gateway that does
    /// not tell what its price is made of is taken to ask all of it for storage: that is
    /// never too little.
    fn quoted_for_each_file(&self) -> Result<Vec<u64>, IpcError> {
        let storage = match self.quote.storage() {
            Some(storage) => storage,
            None => self.quote.total()?,
        };
        let sizes = || {
            let sizes = self.quoted_files.iter();
            sizes.map(|index| {
                let size = self.shape.file_sizes.get(*index);
                u128::from(size.copied().unwrap_or_default().max(1))
            })
        };
        let all: u128 = sizes().sum();
        let up_to = |size: u128| u64::try_from(u128::from(storage) * size / all).unwrap_or(storage);
        let mut before = 0;
        Ok(sizes()
            .map(|size| {
                let share = up_to(before + size) - up_to(before);
                before += size;
                share
            })
            .collect())
    }

    /// What the record costs in all, in USD micro-cents. `files` is how far each of its
    /// files is.
    ///
    /// # Errors
    ///
    /// Returns an error for a quote whose amount cannot be counted with.
    pub fn total(&self, files: &[Storing]) -> Result<u64, IpcError> {
        let quoted = self.quote.total()?;
        let since = self.stored_since(files)?;
        let rest = if self.quote.storage().is_some() {
            // What they were quoted at gives way to what they cost.
            let their_quotes: Vec<Storing> = files
                .iter()
                .map(|file| match file {
                    Storing::Done(_) => Storing::Done(None),
                    Storing::Ahead => Storing::Ahead,
                })
                .collect();
            quoted
                .saturating_sub(self.stored_since(&their_quotes)?)
                .saturating_add(since)
        } else {
            quoted.max(since)
        };
        Ok(rest.saturating_add(self.spent_usd_micros))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quote of `network + storage + service`.
    fn quote(network: u64, storage: u64, service: u64) -> Quote {
        Quote::new(
            &QuoteResponse {
                quote_id: "q".into(),
                amount: (network + storage + service).to_string(),
                currency: "USD".into(),
                expires_at: "2026-01-01T00:00:00Z".into(),
                usd_micros: Some((network + storage + service).to_string()),
                breakdown: Some(QuoteBreakdown {
                    network_usd_micros: network.to_string(),
                    storage_usd_micros: storage.to_string(),
                    service_usd_micros: service.to_string(),
                }),
                margin_pct: None,
                margin_source: None,
                fx_age_seconds: None,
            },
            "mine",
            1_000,
        )
    }

    /// The price of a record with files of these sizes, none of which is stored.
    fn price(quote: Quote, file_sizes: &[u64]) -> Price {
        Price {
            shape: PricedShape {
                record_bytes: 200,
                recipient_count: 0,
                file_sizes: file_sizes.to_vec(),
            },
            quote,
            quoted_files: (0..file_sizes.len()).collect(),
            spent_usd_micros: 0,
        }
    }

    use Storing::{Ahead, Done};

    #[test]
    fn a_quote_says_how_long_it_lasts() {
        for (expires_at, lasts) in [
            ("1970-01-01T00:31:40Z", Some(900)),
            ("1970-01-01T00:31:40.123456+00:00", Some(900)),
            ("1970-01-01T02:31:40+02:00", Some(900)),
            ("1970-01-01T00:00:00Z", Some(0)),
            ("soon", None),
        ] {
            let quote = Quote {
                expires_at: expires_at.to_string(),
                ..quote(100, 1_000, 20)
            };
            let lasts = lasts.map(Duration::from_secs);
            assert_eq!(quote.lasts(), lasts, "{expires_at}");
        }
    }

    #[test]
    fn a_price_is_read_back_as_it_was_written() {
        let price = Price {
            spent_usd_micros: 7,
            ..price(quote(100, 1_000, 20), &[10])
        };
        assert_eq!(Price::from_json(&price.to_json().unwrap()).unwrap(), price);
    }

    #[test]
    fn a_twentieth_more_is_still_the_price_as_far_as_the_user_can_see_it() {
        for (price, limit) in [
            (0, 0),
            (1, 100),
            (100, 200),
            (149, 200),
            (1_999, 2_100),
            (10_000, 10_500),
            (11_234, 11_800),
            (u64::MAX, u64::MAX),
        ] {
            assert_eq!(at_most(price), limit, "{price}");
        }
    }

    #[test]
    fn what_was_paid_for_a_file_counts_and_not_what_it_was_quoted_at() {
        let price = price(quote(100, 1_000, 20), &[10, 30]);
        for (files, total) in [
            ([Ahead, Ahead], 1_120),
            ([Done(Some(200)), Ahead], 120 + 200 + 750),
            ([Done(Some(200)), Done(Some(700))], 120 + 900),
            // Without a word about the charge, the quote stands in.
            ([Done(None), Ahead], 1_120),
            ([Done(Some(200)), Done(None)], 120 + 200 + 750),
            // What the gateway had before was free.
            ([Done(Some(0)), Ahead], 120 + 750),
        ] {
            assert_eq!(price.total(&files).unwrap(), total, "{files:?}");
        }
    }

    #[test]
    fn the_shares_of_the_files_are_the_whole_storage() {
        for sizes in [&[1, 1, 1][..], &[0, 0], &[5, 7, 11, 13]] {
            let shares = price(quote(1, 100, 1), sizes)
                .quoted_for_each_file()
                .unwrap();
            assert_eq!(shares.iter().sum::<u64>(), 100, "{sizes:?}");
        }
    }

    #[test]
    fn a_gateway_that_names_no_parts_is_never_taken_to_cost_less_than_was_paid() {
        let without_parts = Quote {
            parts: None,
            ..quote(100, 1_000, 20)
        };
        let price = price(without_parts, &[10, 10]);
        assert_eq!(price.total(&[Ahead, Ahead]).unwrap(), 1_120);
        assert_eq!(price.total(&[Done(Some(500)), Ahead]).unwrap(), 1_120);
        assert_eq!(price.total(&[Done(Some(5_000)), Ahead]).unwrap(), 5_000);
    }

    #[test]
    fn a_quote_is_good_for_a_while_and_for_the_account_it_was_asked_for_with() {
        let price = price(quote(1, 0, 0), &[]);
        for (now, account, is_fresh) in [
            (1_000, "mine", true),
            (1_299, "mine", true),
            (1_300, "mine", false),
            (1_000, "another", false),
            // By a clock that was set back.
            (999, "mine", false),
        ] {
            assert_eq!(price.is_fresh(account, now), is_fresh, "{now} {account}");
        }
    }
}
