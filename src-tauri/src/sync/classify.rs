//! Map an SDK [`ClientError`] to a [`SyncConnectivity`] verdict.
//!
//! The split is what keeps "offline" a normal mode rather than an error: a
//! transient transport or 5xx/429 failure is `Offline` (no surfaced error, retry
//! next interval), while a permanent validation/config failure — which a retry alone
//! will not fix — is `Degraded` so the UI can prompt the user. A `401`/Unauthorized
//! is split off `Degraded` into `KeyRejected`, so the UI can name the KEY as the fix
//! rather than offering a generic "sync problem". A `403`/Forbidden is NOT treated
//! as a rejected key — an edge/proxy policy can return it without the key being
//! bad — so it falls into the conservative `Degraded` bucket instead.

use cardanowall::client::ClientError;
use cardanowall::verifier::fetch::OutboundError;

use super::SyncConnectivity;

/// Classify a failed feed call.
///
/// - Transport (DNS/connect/TLS), service-unavailable, rate-limited, and
///   internal-server errors are **transient** → `Offline`.
/// - Auth, validation, malformed-body, deny-host, and over-cap-body errors are
///   **permanent/config** → `Degraded`.
/// - A decode failure or any unrecognised error is treated conservatively as
///   `Degraded` (it will not self-heal on a plain retry).
#[must_use]
pub fn classify(err: &ClientError) -> SyncConnectivity {
    match err {
        // Every outbound/egress failure that is a real network miss is transient;
        // a deny-host or over-cap-body is a configuration/hazard condition.
        ClientError::Outbound(outbound) => classify_outbound(outbound),
        ClientError::Http(http) => classify_status(http.http_status()),
        // An answer that is not what the call needs is a contract mismatch a
        // retry will not fix.
        ClientError::Malformed(_) | ClientError::PoeFailed(_) => SyncConnectivity::Degraded,
    }
}

/// Classify an outbound/egress failure: a transport miss or a call that ran out of
/// time is transient; an address that may not be called, a redirect or an over-cap
/// body is a permanent condition the caller must fix.
fn classify_outbound(err: &OutboundError) -> SyncConnectivity {
    match err {
        OutboundError::Transport { .. }
        | OutboundError::Timeout { .. }
        | OutboundError::Idle { .. }
        | OutboundError::RunLimit { .. }
        | OutboundError::Cancelled => SyncConnectivity::Offline,
        OutboundError::DenyHost { .. }
        | OutboundError::UnsupportedProtocol { .. }
        | OutboundError::RedirectRefused { .. }
        | OutboundError::BodyTooLarge { .. }
        | OutboundError::Configuration { .. } => SyncConnectivity::Degraded,
    }
}

/// Classify a refusal by its HTTP status. A proxy in front of the gateway answers with a
/// status alone, so the problem code of the gateway cannot be asked for.
fn classify_status(status: u16) -> SyncConnectivity {
    match status {
        // The other side has too much to do or is not there: retry next interval.
        408 | 429 | 500..=599 => SyncConnectivity::Offline,
        // The gateway rejects the API key (invalid / wrong plane). A retry will not fix
        // it, and the user must update the key, so it is its own verdict. A `403` is
        // deliberately NOT here: a proxy or edge policy can forbid the request without
        // the key being bad.
        401 => SyncConnectivity::KeyRejected,
        // Everything else is a permanent/config failure for a public read.
        _ => SyncConnectivity::Degraded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardanowall::client::errors::{Label309HttpError, ProblemDetails};
    use cardanowall::client::{HttpErrorKind, MalformedResponseError};

    fn http_error(kind: HttpErrorKind, status: u16) -> ClientError {
        let problem = ProblemDetails {
            r#type: "about:blank".to_string(),
            title: "x".to_string(),
            status,
            detail: String::new(),
            code: "x".to_string(),
            trace_id: String::new(),
            errors: None,
            instance: None,
            extensions: serde_json::Map::new(),
        };
        ClientError::Http(Box::new(Label309HttpError {
            problem,
            request_id: String::new(),
            retry_after_seconds: None,
            kind,
        }))
    }

    fn transport_error() -> ClientError {
        ClientError::Outbound(OutboundError::Transport {
            url: "https://example".to_string(),
            message: "connection refused".to_string(),
        })
    }

    #[test]
    fn transport_failures_are_offline() {
        assert_eq!(classify(&transport_error()), SyncConnectivity::Offline);
        let silent = ClientError::Outbound(OutboundError::Idle {
            url: "https://example".to_string(),
            timeout_ms: 30_000,
        });
        assert_eq!(classify(&silent), SyncConnectivity::Offline);
    }

    #[test]
    fn a_refusal_is_told_by_its_status_whoever_sent_it() {
        use SyncConnectivity::{Degraded, KeyRejected, Offline};
        for (status, kind, verdict) in [
            (503, HttpErrorKind::ServiceUnavailable, Offline),
            (429, HttpErrorKind::RateLimited, Offline),
            (500, HttpErrorKind::InternalServer, Offline),
            (400, HttpErrorKind::ValidationFailed, Degraded),
            (404, HttpErrorKind::NotFound, Degraded),
            // A policy on the way, which says nothing about the key.
            (403, HttpErrorKind::Forbidden, Degraded),
            (401, HttpErrorKind::Unauthorized, KeyRejected),
            // From a proxy, without the problem code of the gateway.
            (502, HttpErrorKind::Other, Offline),
            (504, HttpErrorKind::Other, Offline),
            (401, HttpErrorKind::Other, KeyRejected),
            (418, HttpErrorKind::Other, Degraded),
        ] {
            assert_eq!(classify(&http_error(kind, status)), verdict, "{status}");
        }
    }

    #[test]
    fn deny_host_and_decode_are_degraded() {
        let deny = ClientError::Outbound(OutboundError::DenyHost {
            host: "blocked".to_string(),
            url: "https://blocked".to_string(),
        });
        assert_eq!(classify(&deny), SyncConnectivity::Degraded);
        assert_eq!(
            classify(&ClientError::Malformed(MalformedResponseError {
                http_status: 200,
                endpoint: "/records".to_string(),
            })),
            SyncConnectivity::Degraded
        );
    }
}
