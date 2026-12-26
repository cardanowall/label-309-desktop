//! What a failure of a publication means to the user: the code the window says it by.

use cardanowall::client::{ClientError, HttpErrorKind, Label309HttpError};
use cardanowall::verifier::fetch::OutboundError;

use crate::ipc::error::{IpcError, IpcErrorCode};

pub(crate) fn cancelled() -> IpcError {
    IpcError::new(IpcErrorCode::Cancelled, "The publish was cancelled.")
}

pub(super) fn file_unavailable() -> IpcError {
    IpcError::new(
        IpcErrorCode::FileUnavailable,
        "A selected file is no longer available; re-attach it to publish.",
    )
}

pub(crate) fn file_changed() -> IpcError {
    IpcError::new(
        IpcErrorCode::FileChanged,
        "A selected file changed while it was being published.",
    )
}

pub(super) fn seal_failed() -> IpcError {
    IpcError::new(IpcErrorCode::Internal, "The content could not be sealed.")
}

pub(super) fn disk_failed() -> IpcError {
    IpcError::new(
        IpcErrorCode::DiskFailed,
        "The app could not write to the disk.",
    )
}

pub(super) fn key_rejected() -> IpcError {
    IpcError::new(
        IpcErrorCode::KeyRejected,
        "The gateway rejected the API key; set a new key.",
    )
}

/// The record was sent and there is no usable answer yet. The same bytes are sent again
/// until there is one.
pub(super) fn publish_unconfirmed() -> IpcError {
    IpcError::new(
        IpcErrorCode::PublishUnconfirmed,
        "The gateway has not confirmed the record yet; the app keeps asking.",
    )
}

/// The insufficient-funds error. The desktop has no top-up affordance of its
/// own; the renderer surfaces that the user must add funds with their gateway
/// operator.
pub(super) fn insufficient_funds() -> IpcError {
    IpcError::new(
        IpcErrorCode::InsufficientFunds,
        "The account balance is too low for this publish; top up to continue.",
    )
}

/// The account-in-arrears error: the gateway refuses every publish until the
/// balance owed is cleared, so neither a re-quote nor a smaller record helps. As
/// with a shortfall, the remedy is adding funds with the gateway operator.
pub(super) fn account_in_arrears() -> IpcError {
    IpcError::new(
        IpcErrorCode::AccountInArrears,
        "The account owes a balance and may not publish until it is cleared; top up to continue.",
    )
}

/// Whether the gateway cannot store more for this account although the account may have
/// a balance: its operator has not given it storage, or has none left. Topping up does
/// not help the user.
pub(super) fn storage_not_funded(code: &str) -> bool {
    matches!(code, "no-funding-grant" | "insufficient-storage-credit")
}

pub(super) fn storage_unavailable() -> IpcError {
    IpcError::new(
        IpcErrorCode::StorageUnavailable,
        "The gateway has no storage for this account right now; its operator has to provide it.",
    )
}

/// Whether the gateway may have done what a request asked for although the request failed:
/// the request left this device, and there is no answer that can be read.
pub(super) fn may_have_been_done(error: &ClientError) -> bool {
    match error {
        ClientError::Http(_) => error.is_transient(),
        ClientError::Outbound(error) => !matches!(
            error,
            OutboundError::DenyHost { .. }
                | OutboundError::UnsupportedProtocol { .. }
                | OutboundError::RunLimit { .. }
                | OutboundError::Configuration { .. }
                | OutboundError::Cancelled
        ),
        ClientError::Malformed(_) | ClientError::PoeFailed(_) => true,
    }
}

/// The reason of a refusal that is about the account or its key. Any request can meet
/// one of these.
pub(super) fn account_refusal(error: &Label309HttpError) -> Option<IpcError> {
    match error.kind() {
        HttpErrorKind::InsufficientFunds { .. } if storage_not_funded(error.code()) => {
            Some(storage_unavailable())
        }
        HttpErrorKind::InsufficientFunds { .. } => Some(insufficient_funds()),
        HttpErrorKind::AccountInArrears { .. } => Some(account_in_arrears()),
        // It does not know the key, or the key or its account may not do this.
        _ if matches!(error.http_status(), 401 | 403) => Some(key_rejected()),
        _ => None,
    }
}

/// Map a quote (`/poe/quote`) error: a `503` / `fx-stale` is the retryable "pricing
/// unavailable" (never a fabricated price); every other failure is a rejection.
///
/// The price the user asks for and the one a publication renews by itself have one
/// policy.
pub(crate) fn map_quote_error(err: ClientError) -> IpcError {
    match err {
        ClientError::Http(http) => account_refusal(&http).unwrap_or_else(|| match http.kind() {
            HttpErrorKind::ServiceUnavailable => IpcError::new(
                IpcErrorCode::QuoteUnavailable,
                "Pricing is temporarily unavailable; try again shortly.",
            ),
            HttpErrorKind::RateLimited => {
                IpcError::new(IpcErrorCode::RateLimited, "Rate limited; retry shortly.")
            }
            _ => IpcError::new(IpcErrorCode::QuoteRejected, "The quote was rejected."),
        }),
        ClientError::Outbound(_) => IpcError::new(
            IpcErrorCode::ProviderUnreachable,
            "The gateway could not be reached.",
        ),
        ClientError::Malformed(_) | ClientError::PoeFailed(_) => IpcError::internal(),
    }
}

/// Whether a price could not be learnt only for now: it is worth asking again by itself.
pub(super) fn is_no_price_for_now(error: &IpcError) -> bool {
    matches!(
        error.code,
        IpcErrorCode::ProviderUnreachable
            | IpcErrorCode::QuoteUnavailable
            | IpcErrorCode::RateLimited
    )
}

/// What the user agreed to is less than what it would cost now.
pub(super) fn price_changed() -> IpcError {
    IpcError::new(
        IpcErrorCode::PriceChanged,
        "The price is higher now than the one that was agreed to.",
    )
}

/// The sealed copy of a file is gone after it was sent and before the gateway said that it
/// has it. Sealed anew it is another file, which is paid for on its own, so the user
/// decides.
pub(super) fn sealed_copy_lost() -> IpcError {
    IpcError::new(
        IpcErrorCode::SealedCopyLost,
        "The sealed copy of a file that was sent is gone; the file has to be stored anew.",
    )
}

/// The record that was sent cannot be read back from the disk, so nobody can ask for it
/// any more.
pub(super) fn record_damaged() -> IpcError {
    IpcError::new(
        IpcErrorCode::RecordDamaged,
        "The copy of the record that was sent is damaged on this device.",
    )
}

/// Another publication that is not finished yet publishes the same.
pub(super) fn already_under_way() -> IpcError {
    IpcError::new(
        IpcErrorCode::AlreadyUnderWay,
        "The same is being published already.",
    )
}

/// No key can be made from this passphrase.
pub(super) fn passphrase_unusable() -> IpcError {
    IpcError::new(
        IpcErrorCode::PassphraseUnusable,
        "This passphrase cannot be used; choose another one.",
    )
}

/// The next file is to be sealed with the passphrase of the publication.
pub(super) fn passphrase_required() -> IpcError {
    IpcError::new(
        IpcErrorCode::PassphraseRequired,
        "The passphrase is needed to seal the rest of the files.",
    )
}

/// Another passphrase than the one the first files were sealed with.
pub(super) fn wrong_passphrase() -> IpcError {
    IpcError::new(
        IpcErrorCode::WrongPassphrase,
        "This is not the passphrase the first files were sealed with.",
    )
}

pub(super) fn quote_rejected() -> IpcError {
    IpcError::new(
        IpcErrorCode::QuoteRejected,
        "The gateway does not take its own quotes for this record.",
    )
}

/// Without a key a gateway neither prices nor publishes anything.
pub(super) fn no_key() -> IpcError {
    IpcError::new(
        IpcErrorCode::NoActiveProvider,
        "The gateway has no key; publishing needs one.",
    )
}

pub(super) fn account_changed() -> IpcError {
    IpcError::new(
        IpcErrorCode::AccountChanged,
        "The gateway has another key or address than when this was confirmed.",
    )
}

pub(super) fn network_changed() -> IpcError {
    IpcError::new(
        IpcErrorCode::NetworkChanged,
        "The gateway serves another network than when this was confirmed.",
    )
}

/// The gateway named a record that is in Sent already, and is another one.
pub(super) fn id_of_another_record() -> IpcError {
    IpcError::new(
        IpcErrorCode::PublishRejected,
        "The gateway answered with the id of another record.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_left_the_device_may_have_been_carried_out() {
        let url = "https://gateway.test/api/v1/poe/publish".to_string();
        let left = [
            OutboundError::BodyTooLarge {
                url: url.clone(),
                limit_bytes: 1,
            },
            OutboundError::RedirectRefused {
                url,
                message: String::new(),
            },
        ];
        for error in left {
            assert!(may_have_been_done(&ClientError::Outbound(error)));
        }
        let kept = ClientError::Outbound(OutboundError::Cancelled);
        assert!(!may_have_been_done(&kept));
    }
}
