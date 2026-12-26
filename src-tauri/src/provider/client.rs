//! The gateway-client wrapper: SDK construction, the SDK-backed blocking calls,
//! and the two raw GET helpers the SDK has no method for.
//!
//! Every function here is synchronous/blocking — the SDK is `reqwest::blocking`
//! with a hard 10 s timeout — and is invoked inside a worker-pool job, never on
//! the UI thread. The raw GETs apply the same hardened egress posture as the SDK
//! transport via [`super::egress`].
//!
//! Paths are appended to the configured provider `base_url` verbatim. That base
//! carries the gateway's version segment (e.g. `…/api/v1`), so every path here is
//! the bare resource suffix (`/health`, `/openapi.json`) — the `/api/` and version
//! literals live only in the stored base URL, never in this code.

use serde::Deserialize;

use cardanowall::client::{
    AccountBalance, ClientError, Label309Client, Label309ClientConfig, RecordsListInput,
    RecordsListResponse,
};

use crate::ipc::error::IpcError;
use crate::provider::dto::HealthSnapshot;
use crate::provider::egress;

/// Build a data-plane client for a saved provider.
///
/// `base_url` is the DB row's base URL; `api_key` is resolved from the OS
/// keychain (`None` ⇒ anonymous). An empty key is treated as absent.
///
/// The SDK client speaks only the data plane: it appends data-plane resource
/// suffixes to the configured base URL and has no control-plane surface at all,
/// so this construction can never reach a control-plane route.
///
/// # Errors
///
/// Returns [`IpcError::internal`] when the config cannot be resolved (only on an
/// empty base URL — which the add path rejects earlier).
pub fn build_client(base_url: &str, api_key: Option<String>) -> Result<Label309Client, IpcError> {
    Label309Client::new(Label309ClientConfig {
        api_key: api_key.filter(|s| !s.is_empty()),
        base_url: Some(base_url.to_string()),
        ..Label309ClientConfig::default()
    })
    .map_err(|_| IpcError::internal())
}

/// Read the account balance via the SDK (`GET {base}/account/balance`).
///
/// # Errors
///
/// Maps any [`ClientError`] through [`IpcError::from`]. What is no amount is refused like
/// any other answer that breaks the contract.
pub fn fetch_balance(client: &Label309Client) -> Result<AccountBalance, IpcError> {
    let balance = client.account().balance().map_err(IpcError::from)?;
    if is_amount(&balance.balance_usd_micros) {
        Ok(balance)
    } else {
        Err(IpcError::internal())
    }
}

/// Whether `text` is what a gateway may write an amount of money as: a whole number of
/// micro-dollars, in decimal digits. Whatever else it says would be shown as if this app
/// had said it.
pub fn is_amount(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u64>().is_ok()
}

/// List one record via the SDK (`GET {base}/records?limit=1`), anonymous-capable.
///
/// The probe uses this to confirm the index read surface and the list-envelope
/// shape. A successful decode proves the `{object:"list",…}` envelope; a decode
/// failure (malformed envelope) is the probe's "non-conforming" signal.
///
/// # Errors
///
/// Maps any [`ClientError`] through [`IpcError::from`].
pub fn list_one_record(client: &Label309Client) -> Result<RecordsListResponse, IpcError> {
    list_one_raw(client).map_err(IpcError::from)
}

/// List one record via the SDK, returning the RAW SDK result so the probe can
/// classify the failure (HTTP status vs transport vs decode) rather than collapse
/// it to a single error code. The command layer uses [`list_one_record`].
///
/// # Errors
///
/// Returns the underlying [`ClientError`] unchanged.
pub fn list_one_raw(client: &Label309Client) -> Result<RecordsListResponse, ClientError> {
    client.records().list(Some(&RecordsListInput {
        limit: Some(1),
        ..RecordsListInput::default()
    }))
}

/// Read the account balance via the SDK, returning the RAW SDK result so the
/// probe can classify the failure (e.g. distinguish a `401` rejected key from a
/// transport miss or a transient `5xx`). The command layer uses
/// [`fetch_balance`].
///
/// # Errors
///
/// Returns the underlying [`ClientError`] unchanged.
pub fn balance_raw(client: &Label309Client) -> Result<AccountBalance, ClientError> {
    client.account().balance()
}

/// The classification of an SDK [`ClientError`] the probe branches on: the HTTP
/// status of a typed RFC 7807 error, a transport/egress failure, or a body that
/// did not decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientErrorKind {
    /// A non-2xx response carrying the HTTP status.
    Http(u16),
    /// An outbound/egress/transport failure (the host could not be reached).
    Transport,
    /// A 2xx body that did not parse into the expected response type.
    Decode,
}

/// Classify an SDK [`ClientError`] so the probe can distinguish a degraded
/// gateway (a non-2xx status it can reason about) from an unreachable host or a
/// malformed body — instead of collapsing every failure to one verdict.
#[must_use]
pub fn classify_client_error(err: &ClientError) -> ClientErrorKind {
    match err {
        ClientError::Http(http) => ClientErrorKind::Http(http.http_status()),
        ClientError::Outbound(_) => ClientErrorKind::Transport,
        ClientError::Malformed(_) | ClientError::PoeFailed(_) => ClientErrorKind::Decode,
    }
}

/// The body of `GET {base}/health`.
#[derive(Debug, Clone, Deserialize)]
struct HealthBody {
    status: String,
    version: Option<String>,
    /// The deployment's Cardano network, when reported (older gateways omit it).
    network: Option<String>,
    cardano_tip_height: Option<i64>,
    cardano_tip_age_seconds: Option<i64>,
    #[serde(default)]
    db_ok: bool,
}

/// The parsed `GET {base}/openapi.json` surface the probe needs: the spec
/// version, the `info` block, and the set of declared path keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenApiSnapshot {
    /// The `openapi` version string (e.g. `"3.1.0"`).
    pub openapi: String,
    /// The `info.title`, when present.
    pub info_title: Option<String>,
    /// The `info.version` (the contract version), when present.
    pub info_version: Option<String>,
    /// The declared path keys (the `paths` object's keys).
    pub paths: Vec<String>,
}

/// The raw JSON shape of the `openapi.json` fields the probe reads.
#[derive(Debug, Clone, Deserialize)]
struct OpenApiBody {
    openapi: String,
    info: Option<OpenApiInfo>,
    paths: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenApiInfo {
    title: Option<String>,
    version: Option<String>,
}

/// The outcome of a one-shot raw GET: the parsed value, an unreachable host, or
/// a reached-but-unusable response (a non-2xx status, or a body that did not
/// parse).
///
/// The probe classifies each variant into a verdict — it never collapses a
/// reached-but-degraded gateway into "unreachable".
#[derive(Debug, Clone)]
pub enum RawGetOutcome<T> {
    /// The GET succeeded (2xx) and the body parsed.
    Ok(T),
    /// The GET reached the gateway but the response was unusable: a non-2xx
    /// status (carried), or a body that did not parse (`None`).
    Reached { status: Option<u16> },
    /// The host could not be reached (connect/DNS/TLS error). Distinct from a
    /// reached-but-unhealthy gateway.
    Unreachable,
}

/// Perform a hardened raw GET and read the capped body, classifying the outcome.
///
/// `accept` decides which HTTP statuses carry a body worth parsing. A `/health`
/// probe accepts `503` so a degraded-but-reachable gateway's body still parses
/// (degraded ≠ untrusted); a strict `2xx`-only path passes a `2xx` predicate.
/// A status the predicate rejects becomes `Reached { status }` without reading
/// the body.
fn raw_get_json<T, F, A>(base_url: &str, path: &str, accept: A, parse: F) -> RawGetOutcome<T>
where
    F: FnOnce(&[u8]) -> Option<T>,
    A: Fn(u16) -> bool,
{
    // Defense in depth at the egress sink: re-apply the gateway-URL gate before
    // sending. A guard failure must never silently proceed to send, so it reads
    // as an unreachable host (the probe also runs the gate as its first sub-check,
    // so this can only ever agree with that earlier Fail).
    if egress::gateway_url_guard(base_url).is_err() {
        return RawGetOutcome::Unreachable;
    }
    let client = match egress::build_raw_get_client(base_url) {
        Ok(c) => c,
        Err(_) => return RawGetOutcome::Unreachable,
    };
    let url = format!("{base_url}{path}");
    let response = match client.get(&url).send() {
        Ok(r) => r,
        // A send failure is a transport-level miss (connect/DNS/TLS/timeout):
        // the host could not be reached.
        Err(_) => return RawGetOutcome::Unreachable,
    };
    let status = response.status().as_u16();
    if !accept(status) {
        return RawGetOutcome::Reached {
            status: Some(status),
        };
    }
    let body = match read_capped(response) {
        Some(b) => b,
        // A body read that overran the cap or failed mid-stream: reached but
        // unusable.
        None => {
            return RawGetOutcome::Reached {
                status: Some(status),
            }
        }
    };
    match parse(&body) {
        Some(value) => RawGetOutcome::Ok(value),
        None => RawGetOutcome::Reached {
            status: Some(status),
        },
    }
}

/// Stream a response body up to the raw-GET cap, returning `None` if it overran
/// or a read failed.
fn read_capped(mut response: reqwest::blocking::Response) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out: Vec<u8> = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = response.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        if out.len() as u64 + n as u64 > egress::RAW_GET_MAX_BYTES {
            return None;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Some(out)
}

/// Raw GET of `{base}/health`, parsed into a [`HealthSnapshot`].
///
/// Returns the classified outcome so the probe can distinguish a healthy `ok`, a
/// reached-but-`degraded` (or non-2xx) gateway, and an unreachable host. The
/// `checked_at` stamp is supplied by the caller so the snapshot's time is the
/// probe's wall clock, not buried here. Numeric fields are carried out as decimal
/// strings (the IPC boundary never carries a 64-bit number).
pub fn raw_get_health(base_url: &str, checked_at: i64) -> RawGetOutcome<HealthSnapshot> {
    // A degraded gateway is reachable, not untrusted: it reports `503` with a
    // `{"status":"degraded",…}` body. Accept `200` and `503` so that body parses
    // and `classify_health` can map degraded → Warn rather than the probe flagging
    // a reachable gateway as if it failed to respond.
    raw_get_json(
        base_url,
        "/health",
        |s| s == 200 || s == 503,
        |body| {
            let parsed: HealthBody = serde_json::from_slice(body).ok()?;
            Some(HealthSnapshot {
                status: parsed.status,
                version: parsed.version,
                network: parsed.network,
                cardano_tip_height: parsed.cardano_tip_height.map(|n| n.to_string()),
                cardano_tip_age_seconds: parsed.cardano_tip_age_seconds.map(|n| n.to_string()),
                db_ok: parsed.db_ok,
                checked_at: checked_at.to_string(),
            })
        },
    )
}

/// Raw GET of `{base}/openapi.json`, parsed into an [`OpenApiSnapshot`].
pub fn raw_get_openapi(base_url: &str) -> RawGetOutcome<OpenApiSnapshot> {
    raw_get_json(
        base_url,
        "/openapi.json",
        |s| (200..300).contains(&s),
        |body| {
            let parsed: OpenApiBody = serde_json::from_slice(body).ok()?;
            let (info_title, info_version) = parsed
                .info
                .map(|i| (i.title, i.version))
                .unwrap_or((None, None));
            let paths = parsed
                .paths
                .map(|m| m.keys().map(String::clone).collect())
                .unwrap_or_default();
            Some(OpenApiSnapshot {
                openapi: parsed.openapi,
                info_title,
                info_version,
                paths,
            })
        },
    )
}

impl From<ClientError> for IpcError {
    /// Map an SDK client error to a public IPC error, collapsing every variant to
    /// a code that carries no host/path/key detail.
    ///
    /// `401` ⇒ [`IpcErrorCode::KeyRejected`](crate::ipc::error::IpcErrorCode::KeyRejected)
    /// (the rejected-key signal — the gateway refused this authenticated call's
    /// key); `429` ⇒ [`IpcErrorCode::RateLimited`](crate::ipc::error::IpcErrorCode::RateLimited);
    /// every OTHER HTTP status (including `403`, which an edge/proxy policy can
    /// return without the key being bad) plus every transport/decode failure ⇒
    /// [`IpcError::internal`]. A probe-time unreachable host is mapped separately by
    /// the probe, not here.
    fn from(err: ClientError) -> Self {
        match err {
            ClientError::Http(http) if http.http_status() == 401 => IpcError::new(
                crate::ipc::error::IpcErrorCode::KeyRejected,
                "The gateway rejected this API key.",
            ),
            ClientError::Http(http) if http.http_status() == 429 => {
                IpcError::new(crate::ipc::error::IpcErrorCode::RateLimited, "rate limited")
            }
            ClientError::Http(_)
            | ClientError::Outbound(_)
            | ClientError::Malformed(_)
            | ClientError::PoeFailed(_) => IpcError::internal(),
        }
    }
}
