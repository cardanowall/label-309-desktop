//! Sending a record to the gateway, and what its answer means.
//!
//! The gateway recognises a record by its bytes and its account before it looks at the
//! quote or the balance, so sending the same bytes again charges nothing. What matters
//! is therefore only one thing: whether an answer says that the gateway does not have
//! the record. Everything else leaves that open, and the same bytes are sent again.
//!
//! This is also how to learn whether the gateway has a record without having it published
//! ([`find`]): sent without a quote, a record it does not have is refused.

use cardanowall::client::{
    ClientError, HttpErrorKind, Label309Client, Label309HttpError, PoeStatus, PublishInput,
};

use super::errors::{account_refusal, may_have_been_done, publish_unconfirmed};
use crate::db::sent::anchored;
use crate::ipc::error::{IpcError, IpcErrorCode};

/// The id of no quote.
const NO_QUOTE: &str = "00000000-0000-0000-0000-000000000000";

/// What the gateway has made of a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Accepted {
    pub(super) poe_id: String,
    /// One of the statuses of Sent.
    pub(super) status: &'static str,
    pub(super) tx_hash: Option<String>,
    /// Not told for a record that failed before.
    pub(super) balance_after: Option<i64>,
    /// The gateway had these very bytes already. Nothing was charged this time.
    pub(super) known: bool,
}

/// An answer that is not an acceptance.
#[derive(Debug)]
pub(super) enum NotAccepted {
    /// The gateway does not have the record, and the quote was all that was wrong.
    Quote {
        /// It ran out or is not known, so nothing is published under it any more. One that
        /// was used may have been used for this very record a moment ago.
        is_over: bool,
    },
    /// The gateway does not have the record, and will not take it like this.
    Refused(IpcError),
    /// Nobody can say. `reason` is why, when the user can do something about it.
    Unknown(IpcError),
}

/// Send the bytes of a record. `sent_before` is whether an earlier try of these bytes was
/// left without an answer.
pub(super) fn send(
    client: &Label309Client,
    record_cbor: &[u8],
    quote_id: &str,
    sent_before: bool,
) -> Result<Accepted, NotAccepted> {
    let answer = client.poe().publish(&PublishInput {
        record: record_cbor.to_vec(),
        quote_id: quote_id.to_string(),
        idempotency_key: None,
    });
    match answer {
        Ok(published) => Ok(Accepted {
            poe_id: published.id,
            status: anchored(
                status_in_sent(published.status.as_str()),
                published.tx_hash.as_deref(),
            ),
            tx_hash: published.tx_hash,
            balance_after: published.balance_after_usd_micros.parse().ok(),
            known: published.dedup_hit,
        }),
        // It gives this answer every time these bytes are sent, so it is the end of them.
        Err(ClientError::PoeFailed(earlier)) => Ok(Accepted {
            poe_id: earlier.id,
            status: PoeStatus::Failed.as_str(),
            tx_hash: earlier.tx_hash,
            balance_after: None,
            known: true,
        }),
        Err(ClientError::Http(refused)) => Err(refusal(&refused, sent_before)),
        Err(error) if !may_have_been_done(&error) && !sent_before => {
            Err(NotAccepted::Refused(IpcError::new(
                IpcErrorCode::ProviderUnreachable,
                "The gateway could not be reached.",
            )))
        }
        Err(_) => Err(NotAccepted::Unknown(publish_unconfirmed())),
    }
}

/// Whether the gateway has a record that was sent to it, or `None` if it does not. It
/// may still get it: something on the way can hold back what was sent.
///
/// # Errors
///
/// Returns why nobody can say.
pub(super) fn find(
    client: &Label309Client,
    record_cbor: &[u8],
) -> Result<Option<Accepted>, IpcError> {
    match send(client, record_cbor, NO_QUOTE, true) {
        Ok(accepted) => Ok(Some(accepted)),
        Err(NotAccepted::Quote { .. } | NotAccepted::Refused(_)) => Ok(None),
        Err(NotAccepted::Unknown(reason)) => Err(reason),
    }
}

fn refusal(refused: &Label309HttpError, sent_before: bool) -> NotAccepted {
    match refused.kind() {
        HttpErrorKind::QuoteExpired { .. } | HttpErrorKind::QuoteNotFound { .. } => {
            return NotAccepted::Quote { is_over: true };
        }
        HttpErrorKind::QuoteAlreadyConsumed { .. } => {
            return NotAccepted::Quote { is_over: false };
        }
        _ => {}
    }
    let status = refused.http_status();
    // These are about the record itself, or are said once the gateway has looked for it.
    // The others come before that, from the gateway or from something on the way to it, and
    // tell only that it did not take the record this time.
    let is_about_the_record = matches!(
        refused.code(),
        "insufficient-funds" | "validation-failed" | "not-found"
    );
    let is_refusal = (400..500).contains(&status) && !matches!(status, 408 | 425 | 429);
    let reason = account_refusal(refused);
    if is_refusal && (is_about_the_record || !sent_before) {
        return NotAccepted::Refused(reason.unwrap_or_else(|| {
            IpcError::new(
                IpcErrorCode::PublishRejected,
                "The gateway rejected the publish.",
            )
        }));
    }
    NotAccepted::Unknown(reason.unwrap_or_else(publish_unconfirmed))
}

/// The status in Sent of what the gateway calls `status`. One that is not known here is
/// the earliest: whoever follows the record moves it on.
fn status_in_sent(status: &str) -> &'static str {
    match status {
        "submitted" | "confirming" => "confirming",
        "confirmed" => "confirmed",
        "failed" => "failed",
        _ => "submitting",
    }
}
