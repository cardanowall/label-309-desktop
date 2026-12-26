//! The SAFE conformance probe.
//!
//! The probe runs only idempotent `GET`s: it never debits the balance, never
//! publishes, never uploads, and never issues a quote (issuing a quote persists a
//! `publish_quote` DB row, so even that read-shaped call is excluded). It cannot
//! spend, by construction — there is no spend method in the fetcher it drives.
//!
//! The logic is pure over an injected [`ProbeFetcher`] so tests drive a stub
//! gateway without any real I/O; the production fetcher ([`HttpProbeFetcher`])
//! routes through the hardened SDK client and raw GET helpers.

use crate::provider::client::{self, is_amount, OpenApiSnapshot, RawGetOutcome};
use crate::provider::dto::{
    CapabilityBadge, HealthSnapshot, ProbeCheck, ProbeReport, ProbeVerdict,
};
use crate::provider::egress;

use cardanowall::client::Label309Client;

/// The reference gateway's OpenAPI `info.title`. A match is a weak,
/// operator-spoofable "looks like a Label 309 gateway" signal — never trust.
const REFERENCE_TITLE: &str = "Label 309 Gateway API";

/// The OpenAPI path keys the capability badge is derived from. The gateway
/// declares its paths as bare resource suffixes (the version segment is the
/// spec's `servers` base, not a path prefix), so these match the bare keys.
const PATH_STORAGE: &str = "/poe/uploads";
const PATH_RESUMABLE: &str = "/poe/uploads/sessions";
const PATH_BATCH: &str = "/poe/publish-batch";
const PATH_RECORD_SSE: &str = "/poe/events/{poe_id}";
const PATH_BALANCE_SSE: &str = "/account/balance/events";
const PATH_RECORD_COUNT: &str = "/records/count";
const PATH_WEBHOOKS: &str = "/webhooks";

/// Stable check ids the UI switches on.
pub const CHECK_URL_SCHEME: &str = "url-scheme";
pub const CHECK_HEALTH: &str = "health";
pub const CHECK_OPENAPI: &str = "openapi";
pub const CHECK_RECORDS_READ: &str = "records-read";
pub const CHECK_BALANCE_AUTH: &str = "balance-auth";

/// The reachability/parse outcome of the records-read check, abstracted so the
/// stub can drive each branch without a live SDK envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordsReadOutcome {
    /// A valid `{object:"list",…}` envelope decoded.
    ValidEnvelope,
    /// A 2xx response whose body was not a valid list envelope — the drift
    /// signal that flags a non-conforming gateway.
    MalformedEnvelope,
    /// A non-2xx response — the read surface was gated unexpectedly.
    NonOk { status: Option<u16> },
    /// The host could not be reached.
    Unreachable,
}

/// The auth outcome of the balance check (only relevant when a key is set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BalanceAuthOutcome {
    /// A 2xx response whose `balance_usd_micros` parsed as a non-negative decimal.
    Valid,
    /// A 2xx response whose body was not a usable balance — the drift signal that
    /// flags a non-conforming gateway, symmetric with [`RecordsReadOutcome::MalformedEnvelope`].
    Malformed,
    /// `401` — the key is invalid / wrong plane (also the structural rejection of an
    /// operator/root key on the data plane). A `403` is NOT here: an edge/proxy
    /// policy can forbid the request without the key being bad, so it is reported as
    /// a generic [`Other`](Self::Other) Warn instead.
    Unauthorized,
    /// Some other non-2xx response (including a `403`/Forbidden).
    Other { status: Option<u16> },
    /// The host could not be reached.
    Unreachable,
    /// There is no key to ask with, or no more: the vault was locked meanwhile.
    NoKey,
}

/// The injected fetcher the probe drives. Only SAFE GETs — there is no spend,
/// publish, upload, or quote method to call.
pub trait ProbeFetcher {
    /// `GET {base}/health`.
    fn health(&self, checked_at: i64) -> RawGetOutcome<HealthSnapshot>;
    /// `GET {base}/openapi.json`.
    fn openapi(&self) -> RawGetOutcome<OpenApiSnapshot>;
    /// `GET {base}/records?limit=1` (anonymous-capable).
    fn records_read(&self) -> RecordsReadOutcome;
    /// `GET {base}/account/balance` — only called when a key is set.
    fn balance_auth(&self) -> BalanceAuthOutcome;
}

/// A client with the key of the user. A lock of the vault takes the key away, also from a
/// probe that is under way, so whether it may be used is asked before every request.
pub struct KeyedClient<'a> {
    /// The client.
    pub client: &'a Label309Client,
    /// Whether it may still be used.
    pub is_allowed: &'a dyn Fn() -> bool,
}

/// The production fetcher: the hardened SDK client (for records/balance) plus the
/// raw GET helpers (for health/openapi).
pub struct HttpProbeFetcher<'a> {
    base_url: &'a str,
    keyless: &'a Label309Client,
    keyed: Option<KeyedClient<'a>>,
}

impl<'a> HttpProbeFetcher<'a> {
    /// Build the production fetcher over a base URL, a client without a key, and one with the
    /// key of the user where there is one.
    #[must_use]
    pub fn new(
        base_url: &'a str,
        keyless: &'a Label309Client,
        keyed: Option<KeyedClient<'a>>,
    ) -> Self {
        Self {
            base_url,
            keyless,
            keyed,
        }
    }

    /// The client with the key, as long as it may be used.
    fn keyed(&self) -> Option<&'a Label309Client> {
        let keyed = self.keyed.as_ref()?;
        (keyed.is_allowed)().then_some(keyed.client)
    }
}

impl ProbeFetcher for HttpProbeFetcher<'_> {
    fn health(&self, checked_at: i64) -> RawGetOutcome<HealthSnapshot> {
        client::raw_get_health(self.base_url, checked_at)
    }

    fn openapi(&self) -> RawGetOutcome<OpenApiSnapshot> {
        client::raw_get_openapi(self.base_url)
    }

    fn records_read(&self) -> RecordsReadOutcome {
        match client::list_one_raw(self.keyed().unwrap_or(self.keyless)) {
            Ok(page) if page.object == "list" => RecordsReadOutcome::ValidEnvelope,
            // A 2xx that decoded into the response type but is not the list
            // envelope is the drift signal.
            Ok(_) => RecordsReadOutcome::MalformedEnvelope,
            // Branch on the failure class: a non-2xx is a gated read (Warn, not a
            // hard fail — the gateway is reachable); a malformed 2xx body is the
            // conforming-flipping drift signal (Fail); a transport miss is
            // unreachable (Fail).
            Err(err) => match client::classify_client_error(&err) {
                client::ClientErrorKind::Http(status) => RecordsReadOutcome::NonOk {
                    status: Some(status),
                },
                client::ClientErrorKind::Decode => RecordsReadOutcome::MalformedEnvelope,
                client::ClientErrorKind::Transport => RecordsReadOutcome::Unreachable,
            },
        }
    }

    fn balance_auth(&self) -> BalanceAuthOutcome {
        let Some(client) = self.keyed() else {
            return BalanceAuthOutcome::NoKey;
        };
        match client::balance_raw(client) {
            Ok(balance) if is_amount(&balance.balance_usd_micros) => BalanceAuthOutcome::Valid,
            // A 2xx whose balance is not a clean non-negative decimal is an
            // unusable body — the drift signal, symmetric with records.
            Ok(_) => BalanceAuthOutcome::Malformed,
            // Branch on the failure class: a `401` is a rejected/wrong-plane key
            // (the case this check exists to surface — it sets `key_rejected`); any
            // OTHER HTTP status, INCLUDING a `403` (which a proxy/edge policy can
            // return without the key being bad), is reported with its status (Warn —
            // a transient/unexpected response, not proof the key is bad); a transport
            // miss is unreachable (Fail); a 2xx body that did not decode is malformed
            // (Fail — a fake gateway serving 200 + garbage must not evade the flag,
            // the same way a malformed records envelope does not).
            Err(err) => match client::classify_client_error(&err) {
                client::ClientErrorKind::Http(401) => BalanceAuthOutcome::Unauthorized,
                client::ClientErrorKind::Http(status) => BalanceAuthOutcome::Other {
                    status: Some(status),
                },
                client::ClientErrorKind::Transport => BalanceAuthOutcome::Unreachable,
                client::ClientErrorKind::Decode => BalanceAuthOutcome::Malformed,
            },
        }
    }
}

/// Run the SAFE conformance probe and roll the checks up into a [`ProbeReport`].
///
/// `base_url` is validated by the gateway-URL gate first; a violation (a
/// non-`http(s)` scheme or a malformed URL) short circuits to a `Fail` report
/// (the URL is rejected at save time too).
/// `has_key` gates the balance check (skipped, recorded as `Skipped`, when
/// absent). `probed_at` and any health `checked_at` come from the caller's wall
/// clock so the function stays pure over the fetcher.
///
/// Also returns the parsed [`HealthSnapshot`] when `/health` reached and parsed,
/// so the caller can persist it to `health_json` alongside the report.
pub fn run_probe(
    fetcher: &dyn ProbeFetcher,
    base_url: &str,
    has_key: bool,
    probed_at: i64,
) -> (ProbeReport, Option<HealthSnapshot>) {
    // The IPC boundary carries the timestamp as a decimal string, never a 64-bit
    // number.
    let probed_at_str = probed_at.to_string();
    // The URL sub-gate runs before any network call: the transport scheme first,
    // then — when a key is set — the credential-safety gate, so the key-gated
    // balance read never rides cleartext http to a host off the machine. Either
    // violation is a whole-probe Fail and the base URL cannot be saved.
    let url_reason: Option<&str> = if egress::gateway_url_guard(base_url).is_err() {
        Some("Gateway URL must be an http:// or https:// URL.")
    } else if has_key && egress::credentialed_url_guard(base_url).is_err() {
        Some("A gateway with an API key over http must not use a public IP address; use https:// or a private/local host.")
    } else {
        None
    };
    if let Some(detail) = url_reason {
        let checks = vec![ProbeCheck {
            id: CHECK_URL_SCHEME.to_string(),
            verdict: ProbeVerdict::Fail,
            detail: detail.to_string(),
        }];
        let badge = CapabilityBadge {
            storage: false,
            resumable_upload: false,
            batch_publish: false,
            record_sse: false,
            balance_sse: false,
            record_count: false,
            webhooks: false,
            looks_like_label309: false,
            engine_version: None,
            contract_version: None,
            overall: ProbeVerdict::Fail,
        };
        return (
            ProbeReport {
                conforming: false,
                key_rejected: false,
                badge,
                checks,
                probed_at: probed_at_str,
            },
            None,
        );
    }

    let mut checks: Vec<ProbeCheck> = Vec::new();

    // P1 — health.
    let health_outcome = fetcher.health(probed_at);
    let (health_check, health_snapshot, engine_version) = classify_health(&health_outcome);
    checks.push(health_check);

    // P2 — openapi + capability enumeration.
    let openapi_outcome = fetcher.openapi();
    let (openapi_check, caps, contract_version, looks_like) = classify_openapi(&openapi_outcome);
    checks.push(openapi_check);

    // P3 — anonymous index read.
    checks.push(classify_records(fetcher.records_read()));

    // P4 — key validation (conditional).
    let balance_outcome = if has_key {
        fetcher.balance_auth()
    } else {
        BalanceAuthOutcome::NoKey
    };
    let (balance_check, key_rejected) = classify_balance(balance_outcome);
    checks.push(balance_check);

    // Roll-up: `conforming` is false iff any critical check failed. The URL gate
    // already passed (we are past the early return) — the transport scheme, plus
    // https-or-loopback when a key is set — so the critical set is health, openapi,
    // records-read, and (when a key is set) balance-auth. An auth rejection is now a
    // Warn (carried by `key_rejected`), not a Fail, so a rejected key never flips
    // `conforming`; `overall` still surfaces that Warn so it is not a clean Pass
    // while the key is rejected.
    let conforming = !checks.iter().any(|c| c.verdict == ProbeVerdict::Fail);
    let overall = roll_up(&checks);

    let badge = CapabilityBadge {
        storage: caps.storage,
        resumable_upload: caps.resumable_upload,
        batch_publish: caps.batch_publish,
        record_sse: caps.record_sse,
        balance_sse: caps.balance_sse,
        record_count: caps.record_count,
        webhooks: caps.webhooks,
        looks_like_label309: looks_like,
        engine_version,
        contract_version,
        overall,
    };

    (
        ProbeReport {
            conforming,
            key_rejected,
            badge,
            checks,
            probed_at: probed_at_str,
        },
        health_snapshot,
    )
}

/// The detected capabilities, before they are folded into the badge.
struct DetectedCaps {
    storage: bool,
    resumable_upload: bool,
    batch_publish: bool,
    record_sse: bool,
    balance_sse: bool,
    record_count: bool,
    webhooks: bool,
}

/// Classify the health outcome into a check, the parsed snapshot (when reached +
/// parsed), and the engine version (when known).
fn classify_health(
    outcome: &RawGetOutcome<HealthSnapshot>,
) -> (ProbeCheck, Option<HealthSnapshot>, Option<String>) {
    match outcome {
        RawGetOutcome::Ok(snapshot) => {
            let verdict = match snapshot.status.as_str() {
                "ok" => ProbeVerdict::Pass,
                // Reachable-but-unhealthy is still a positive "this is a gateway"
                // signal — degraded, not offline.
                "degraded" => ProbeVerdict::Warn,
                // Any other status string parsed but is not a recognised health
                // state: treat as a warning, not a hard fail (the gateway is
                // clearly responding on the health route).
                _ => ProbeVerdict::Warn,
            };
            let detail = match verdict {
                ProbeVerdict::Pass => "Gateway is healthy.".to_string(),
                _ => "Gateway is reachable but reports a degraded state.".to_string(),
            };
            (
                ProbeCheck {
                    id: CHECK_HEALTH.to_string(),
                    verdict,
                    detail,
                },
                Some(snapshot.clone()),
                snapshot.version.clone(),
            )
        }
        RawGetOutcome::Reached { .. } => (
            ProbeCheck {
                id: CHECK_HEALTH.to_string(),
                verdict: ProbeVerdict::Fail,
                detail: "Gateway health response was not understood.".to_string(),
            },
            None,
            None,
        ),
        RawGetOutcome::Unreachable => (
            ProbeCheck {
                id: CHECK_HEALTH.to_string(),
                verdict: ProbeVerdict::Fail,
                detail: "Gateway could not be reached.".to_string(),
            },
            None,
            None,
        ),
    }
}

/// Classify the openapi outcome into a check, the detected capabilities, the
/// contract version, and the identity signal.
fn classify_openapi(
    outcome: &RawGetOutcome<OpenApiSnapshot>,
) -> (ProbeCheck, DetectedCaps, Option<String>, bool) {
    let empty_caps = DetectedCaps {
        storage: false,
        resumable_upload: false,
        batch_publish: false,
        record_sse: false,
        balance_sse: false,
        record_count: false,
        webhooks: false,
    };
    match outcome {
        RawGetOutcome::Ok(snapshot) => {
            let has = |p: &str| snapshot.paths.iter().any(|k| k == p);
            let caps = DetectedCaps {
                storage: has(PATH_STORAGE),
                resumable_upload: has(PATH_RESUMABLE),
                batch_publish: has(PATH_BATCH),
                record_sse: has(PATH_RECORD_SSE),
                balance_sse: has(PATH_BALANCE_SSE),
                record_count: has(PATH_RECORD_COUNT),
                webhooks: has(PATH_WEBHOOKS),
            };
            let looks_like = snapshot.info_title.as_deref() == Some(REFERENCE_TITLE);
            // 3.1.0 exactly ⇒ Pass; any other 3.1.x or unexpected ⇒ Warn.
            let verdict = if snapshot.openapi == "3.1.0" {
                ProbeVerdict::Pass
            } else {
                ProbeVerdict::Warn
            };
            let detail = match verdict {
                ProbeVerdict::Pass => "OpenAPI 3.1.0 contract present.".to_string(),
                _ => "OpenAPI contract present but the version is unexpected.".to_string(),
            };
            (
                ProbeCheck {
                    id: CHECK_OPENAPI.to_string(),
                    verdict,
                    detail,
                },
                caps,
                snapshot.info_version.clone(),
                looks_like,
            )
        }
        RawGetOutcome::Reached { .. } | RawGetOutcome::Unreachable => (
            ProbeCheck {
                id: CHECK_OPENAPI.to_string(),
                verdict: ProbeVerdict::Fail,
                detail: "OpenAPI contract could not be read.".to_string(),
            },
            empty_caps,
            None,
            false,
        ),
    }
}

/// Classify the records-read outcome.
fn classify_records(outcome: RecordsReadOutcome) -> ProbeCheck {
    let (verdict, detail) = match outcome {
        RecordsReadOutcome::ValidEnvelope => (
            ProbeVerdict::Pass,
            "Public index read succeeded.".to_string(),
        ),
        RecordsReadOutcome::MalformedEnvelope => (
            ProbeVerdict::Fail,
            "Public index returned an unexpected response shape.".to_string(),
        ),
        RecordsReadOutcome::NonOk { .. } => (
            ProbeVerdict::Warn,
            "Public index read was gated unexpectedly.".to_string(),
        ),
        RecordsReadOutcome::Unreachable => (
            ProbeVerdict::Fail,
            "Public index could not be reached.".to_string(),
        ),
    };
    ProbeCheck {
        id: CHECK_RECORDS_READ.to_string(),
        verdict,
        detail,
    }
}

/// Classify the balance-auth outcome (only built when a key is set), returning the
/// check plus whether the outcome was an auth rejection (`key_rejected`).
///
/// `key_rejected` is orthogonal to the check verdict and to `conforming`: an auth
/// rejection (a `401`) is a problem with the KEY, not with the gateway's structural
/// conformance, so it is surfaced via the returned flag and warns on the check
/// rather than failing it — see [`BalanceAuthOutcome::Unauthorized`] below.
fn classify_balance(outcome: BalanceAuthOutcome) -> (ProbeCheck, bool) {
    let (verdict, detail, key_rejected) = match outcome {
        BalanceAuthOutcome::Valid => (
            ProbeVerdict::Pass,
            "Key validated; balance read.".to_string(),
            false,
        ),
        BalanceAuthOutcome::Malformed => (
            ProbeVerdict::Fail,
            "Balance response was not a valid balance.".to_string(),
            false,
        ),
        // An auth rejection is a KEY problem surfaced via `key_rejected`, not a
        // GATEWAY-conformance failure, so it must not flip `conforming` — it warns
        // on the check and sets the orthogonal flag.
        BalanceAuthOutcome::Unauthorized => (
            ProbeVerdict::Warn,
            "The key was rejected by the gateway.".to_string(),
            true,
        ),
        BalanceAuthOutcome::Other { .. } => (
            ProbeVerdict::Warn,
            "Balance read returned an unexpected status.".to_string(),
            false,
        ),
        BalanceAuthOutcome::Unreachable => (
            ProbeVerdict::Fail,
            "The gateway could not be reached for the balance read.".to_string(),
            false,
        ),
        BalanceAuthOutcome::NoKey => (
            ProbeVerdict::Skipped,
            "No key to use; balance and key validation skipped.".to_string(),
            false,
        ),
    };
    (
        ProbeCheck {
            id: CHECK_BALANCE_AUTH.to_string(),
            verdict,
            detail,
        },
        key_rejected,
    )
}

/// Roll the checks up into a single overall verdict: `Fail` if any check failed,
/// else `Warn` if any warned, else `Pass`. A `Skipped` check does not affect the
/// roll-up.
fn roll_up(checks: &[ProbeCheck]) -> ProbeVerdict {
    if checks.iter().any(|c| c.verdict == ProbeVerdict::Fail) {
        ProbeVerdict::Fail
    } else if checks.iter().any(|c| c.verdict == ProbeVerdict::Warn) {
        ProbeVerdict::Warn
    } else {
        ProbeVerdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configurable stub fetcher that drives every probe branch without I/O.
    struct StubFetcher {
        health: RawGetOutcome<HealthSnapshot>,
        openapi: RawGetOutcome<OpenApiSnapshot>,
        records: RecordsReadOutcome,
        balance: BalanceAuthOutcome,
    }

    impl ProbeFetcher for StubFetcher {
        fn health(&self, _checked_at: i64) -> RawGetOutcome<HealthSnapshot> {
            self.health.clone()
        }
        fn openapi(&self) -> RawGetOutcome<OpenApiSnapshot> {
            self.openapi.clone()
        }
        fn records_read(&self) -> RecordsReadOutcome {
            self.records
        }
        fn balance_auth(&self) -> BalanceAuthOutcome {
            self.balance
        }
    }

    fn healthy_snapshot() -> HealthSnapshot {
        HealthSnapshot {
            status: "ok".to_string(),
            version: Some("0.1.0".to_string()),
            network: Some("preprod".to_string()),
            cardano_tip_height: Some("123".to_string()),
            cardano_tip_age_seconds: Some("5".to_string()),
            db_ok: true,
            checked_at: "0".to_string(),
        }
    }

    fn full_openapi() -> OpenApiSnapshot {
        OpenApiSnapshot {
            openapi: "3.1.0".to_string(),
            info_title: Some(REFERENCE_TITLE.to_string()),
            info_version: Some("0.3.0".to_string()),
            paths: vec![
                PATH_STORAGE,
                PATH_RESUMABLE,
                PATH_BATCH,
                PATH_RECORD_SSE,
                PATH_BALANCE_SSE,
                PATH_RECORD_COUNT,
                PATH_WEBHOOKS,
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
        }
    }

    fn conforming_stub() -> StubFetcher {
        StubFetcher {
            health: RawGetOutcome::Ok(healthy_snapshot()),
            openapi: RawGetOutcome::Ok(full_openapi()),
            records: RecordsReadOutcome::ValidEnvelope,
            balance: BalanceAuthOutcome::Valid,
        }
    }

    fn verdict_of<'a>(report: &'a ProbeReport, id: &str) -> &'a ProbeVerdict {
        &report
            .checks
            .iter()
            .find(|c| c.id == id)
            .expect("check present")
            .verdict
    }

    #[test]
    fn conforming_gateway_passes_with_full_capabilities() {
        let stub = conforming_stub();
        let (report, health) = run_probe(&stub, "https://gw.example", true, 1000);
        assert!(report.conforming);
        assert_eq!(report.badge.overall, ProbeVerdict::Pass);
        assert_eq!(*verdict_of(&report, CHECK_HEALTH), ProbeVerdict::Pass);
        assert_eq!(*verdict_of(&report, CHECK_OPENAPI), ProbeVerdict::Pass);
        assert_eq!(*verdict_of(&report, CHECK_RECORDS_READ), ProbeVerdict::Pass);
        assert_eq!(*verdict_of(&report, CHECK_BALANCE_AUTH), ProbeVerdict::Pass);
        // Every declared capability is detected.
        assert!(report.badge.storage);
        assert!(report.badge.resumable_upload);
        assert!(report.badge.batch_publish);
        assert!(report.badge.record_sse);
        assert!(report.badge.balance_sse);
        assert!(report.badge.record_count);
        assert!(report.badge.webhooks);
        assert!(report.badge.looks_like_label309);
        assert_eq!(report.badge.engine_version.as_deref(), Some("0.1.0"));
        assert_eq!(report.badge.contract_version.as_deref(), Some("0.3.0"));
        // The health snapshot is returned for persistence.
        assert!(health.is_some());
    }

    #[test]
    fn non_http_scheme_fails_the_whole_probe() {
        let stub = conforming_stub();
        // A scheme the transport cannot speak short circuits the whole probe.
        // Plain http (even to a remote host) is NOT a violation any more.
        let (report, health) = run_probe(&stub, "ftp://example.com", true, 1);
        assert!(!report.conforming);
        assert_eq!(report.badge.overall, ProbeVerdict::Fail);
        assert_eq!(*verdict_of(&report, CHECK_URL_SCHEME), ProbeVerdict::Fail);
        assert!(health.is_none());
        // No network checks ran: the gate short circuited.
        assert_eq!(report.checks.len(), 1);
    }

    #[test]
    fn keyed_http_to_a_public_ip_literal_fails_the_url_gate() {
        // The one hard-blocked credential case: a KEYED provider on plain http to a
        // PUBLIC IP LITERAL is refused before any network call — the balance read
        // would send the bearer in cleartext to a routable address off any network
        // the user controls. The whole probe fails on the url-scheme check.
        let stub = conforming_stub();
        let (report, health) = run_probe(&stub, "http://203.0.113.5", true, 1);
        assert!(!report.conforming);
        assert_eq!(report.badge.overall, ProbeVerdict::Fail);
        assert_eq!(*verdict_of(&report, CHECK_URL_SCHEME), ProbeVerdict::Fail);
        assert!(health.is_none());
        assert_eq!(report.checks.len(), 1);
    }

    #[test]
    fn keyed_http_to_a_non_loopback_hostname_still_probes() {
        // A KEYED provider on plain http to a non-loopback HOSTNAME is NOT blocked:
        // DNS cannot be resolved synchronously to prove the host public, so the
        // credential gate lets it through (the UI shows a non-blocking warning) and
        // the probe proceeds. Only a public IP LITERAL is hard-blocked above.
        let stub = conforming_stub();
        let (report, health) = run_probe(&stub, "http://gw.example", true, 1);
        assert!(report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_HEALTH), ProbeVerdict::Pass);
        assert!(health.is_some());
    }

    #[test]
    fn keyless_http_to_a_non_loopback_host_still_probes() {
        // Without a key there is no credential to leak, so an anonymous remote-http
        // gateway passes the URL gate and the probe proceeds (health/openapi/records
        // are anonymous GETs). This locks in that the credential gate is key-gated,
        // not a blanket https-only rule.
        let stub = conforming_stub();
        let (report, health) = run_probe(&stub, "http://gw.example", false, 1);
        assert!(report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_HEALTH), ProbeVerdict::Pass);
        assert!(health.is_some());
    }

    #[test]
    fn malformed_records_envelope_flags_not_conforming() {
        let stub = StubFetcher {
            records: RecordsReadOutcome::MalformedEnvelope,
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(!report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_RECORDS_READ), ProbeVerdict::Fail);
        assert_eq!(report.badge.overall, ProbeVerdict::Fail);
    }

    #[test]
    fn unreachable_health_fails() {
        let stub = StubFetcher {
            health: RawGetOutcome::Unreachable,
            ..conforming_stub()
        };
        let (report, health) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(!report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_HEALTH), ProbeVerdict::Fail);
        assert!(health.is_none());
    }

    #[test]
    fn unparseable_openapi_fails() {
        let stub = StubFetcher {
            openapi: RawGetOutcome::Reached { status: Some(200) },
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(!report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_OPENAPI), ProbeVerdict::Fail);
        // No capabilities are claimed when the contract did not parse.
        assert!(!report.badge.storage);
        assert!(!report.badge.looks_like_label309);
    }

    #[test]
    fn balance_401_sets_key_rejected_not_unconforming() {
        // An auth rejection (a 401) is a KEY problem, orthogonal to the gateway's
        // structural conformance: balance-auth Warns (not Fails), the gateway stays
        // conforming, and the rejection is carried by the `key_rejected` flag.
        let stub = StubFetcher {
            balance: BalanceAuthOutcome::Unauthorized,
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(
            report.conforming,
            "a rejected key must not make a conforming gateway non-conforming"
        );
        assert!(report.key_rejected, "the rejected key sets key_rejected");
        assert_eq!(*verdict_of(&report, CHECK_BALANCE_AUTH), ProbeVerdict::Warn);
    }

    #[test]
    fn no_key_skips_balance_and_stays_conforming() {
        let stub = StubFetcher {
            // The balance branch must not even be consulted; set it to a value
            // that would fail to prove it is skipped.
            balance: BalanceAuthOutcome::Unauthorized,
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", false, 1);
        assert!(report.conforming);
        assert_eq!(
            *verdict_of(&report, CHECK_BALANCE_AUTH),
            ProbeVerdict::Skipped
        );
        // A skipped check does not pull the overall verdict down.
        assert_eq!(report.badge.overall, ProbeVerdict::Pass);
    }

    #[test]
    fn degraded_health_warns_but_stays_conforming() {
        let mut snapshot = healthy_snapshot();
        snapshot.status = "degraded".to_string();
        let stub = StubFetcher {
            health: RawGetOutcome::Ok(snapshot),
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(report.conforming);
        assert_eq!(*verdict_of(&report, CHECK_HEALTH), ProbeVerdict::Warn);
        assert_eq!(report.badge.overall, ProbeVerdict::Warn);
    }

    #[test]
    fn records_non_ok_is_a_warn_not_a_fail() {
        // A gated/transient non-2xx on the public index is reachable: Warn, not
        // the Fail that would flag a responding gateway as non-conforming.
        let stub = StubFetcher {
            records: RecordsReadOutcome::NonOk { status: Some(503) },
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert_eq!(*verdict_of(&report, CHECK_RECORDS_READ), ProbeVerdict::Warn);
        assert!(report.conforming);
    }

    #[test]
    fn balance_other_status_is_a_warn_not_an_auth_fail() {
        // A non-401/403 balance status is a transient/unexpected response, not a
        // rejected key: Warn, distinct from the Unauthorized Fail.
        let stub = StubFetcher {
            balance: BalanceAuthOutcome::Other { status: Some(500) },
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert_eq!(*verdict_of(&report, CHECK_BALANCE_AUTH), ProbeVerdict::Warn);
        assert!(report.conforming);
    }

    #[test]
    fn balance_malformed_2xx_is_a_fail() {
        // A 2xx balance response whose body is not a usable balance is the drift
        // signal: Fail, symmetric with a malformed records envelope. A fake
        // gateway serving 200 + garbage must not evade the flag.
        let stub = StubFetcher {
            balance: BalanceAuthOutcome::Malformed,
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert_eq!(*verdict_of(&report, CHECK_BALANCE_AUTH), ProbeVerdict::Fail);
        assert!(!report.conforming);
        assert_eq!(report.badge.overall, ProbeVerdict::Fail);
    }

    #[test]
    fn records_unreachable_is_a_fail() {
        let stub = StubFetcher {
            records: RecordsReadOutcome::Unreachable,
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert_eq!(*verdict_of(&report, CHECK_RECORDS_READ), ProbeVerdict::Fail);
        assert!(!report.conforming);
    }

    #[test]
    fn partial_capabilities_are_reported_accurately() {
        let openapi = OpenApiSnapshot {
            openapi: "3.1.0".to_string(),
            info_title: Some("Some Other Gateway".to_string()),
            info_version: Some("1.0.0".to_string()),
            paths: vec![PATH_STORAGE.to_string(), PATH_RECORD_COUNT.to_string()],
        };
        let stub = StubFetcher {
            openapi: RawGetOutcome::Ok(openapi),
            ..conforming_stub()
        };
        let (report, _) = run_probe(&stub, "https://gw.example", true, 1);
        assert!(report.badge.storage);
        assert!(report.badge.record_count);
        assert!(!report.badge.resumable_upload);
        assert!(!report.badge.webhooks);
        // A non-matching title is an honest "does not look like the reference".
        assert!(!report.badge.looks_like_label309);
    }
}
