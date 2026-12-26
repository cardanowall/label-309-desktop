//! The public IPC DTOs for the provider surface.
//!
//! Every type here is a public DTO marshaled to the webview: `Serialize +
//! Deserialize + specta::Type`, carrying no secret material. No DTO here can
//! hold a key, a keychain locator, or any other credential — the API key is
//! write-only and only ever crosses on the dedicated `set_provider_key`
//! command, which takes a [`crate::secret::SecretInput`] (not `Serialize`, so it
//! can only be a command INPUT). `AddProviderInput` deliberately carries NO key
//! field, so the add/update path can never be a second, ungated key-write door.

use serde::{Deserialize, Serialize};
use specta::Type;

/// The verdict of a single probe check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProbeVerdict {
    /// The check passed.
    Pass,
    /// The check is a non-fatal warning: a positive signal with a caveat.
    Warn,
    /// The check failed. A failure on a critical check flips `conforming` false.
    Fail,
    /// The check did not run (e.g. the key-validation check with no key set).
    Skipped,
}

/// One probe check: a stable machine id, a verdict, and a short non-secret
/// detail. The UI switches on `id`, never on `detail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProbeCheck {
    /// Stable machine id, e.g. `"health"`, `"openapi"`, `"records-read"`,
    /// `"balance-auth"`, `"url-scheme"`. The UI switches on this.
    pub id: String,
    /// The verdict for this check.
    pub verdict: ProbeVerdict,
    /// Short, non-secret human detail — never a host, path, or key.
    pub detail: String,
}

/// The capability/coverage badge a probe produces.
///
/// Capabilities are the endpoints the operator *declares* in its OpenAPI paths —
/// "declared by this operator", not cryptographically proven. The badge surfaces
/// the engine and contract versions distinctly (they are independent) and a weak,
/// operator-spoofable identity signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CapabilityBadge {
    /// Single-shot content upload (`/poe/uploads`).
    pub storage: bool,
    /// Resumable upload sessions (`/poe/uploads/sessions`).
    pub resumable_upload: bool,
    /// Batch publish (`/poe/publish-batch`).
    pub batch_publish: bool,
    /// Per-record SSE (`/poe/events/{poe_id}`).
    pub record_sse: bool,
    /// Balance SSE (`/account/balance/events`).
    pub balance_sse: bool,
    /// Record count (`/records/count`).
    pub record_count: bool,
    /// Webhooks (`/webhooks`).
    pub webhooks: bool,
    /// Weak, operator-spoofable identity signal: the OpenAPI `info.title` equals
    /// the reference gateway's title. Shown honestly, never as trust.
    pub looks_like_label309: bool,
    /// The engine build version from `/health` (`version`), when known.
    pub engine_version: Option<String>,
    /// The API-contract version from `/openapi.json` (`info.version`), when
    /// known. Independent of `engine_version`.
    pub contract_version: Option<String>,
    /// The overall verdict rolled up from the critical checks.
    pub overall: ProbeVerdict,
}

/// The full report of a conformance probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProbeReport {
    /// True iff no critical check failed — the "trusted" gate. A `false` here is
    /// the "flagged, not trusted" state for a non-conforming gateway.
    pub conforming: bool,
    /// True iff the key-validation (balance-auth) check got a 401 — the gateway
    /// rejected the API KEY. Orthogonal to `conforming`, which describes the
    /// GATEWAY's structural conformance: a rejected key does NOT make a conforming
    /// gateway non-conforming. The UI renders "API key rejected" distinctly from
    /// "gateway non-conforming".
    ///
    /// Defaults to `false` so a probe row cached before this field existed still
    /// decodes (rather than failing the whole-report deserialize and silently
    /// dropping the cached probe in `project`).
    #[serde(default)]
    pub key_rejected: bool,
    /// The capability/coverage badge.
    pub badge: CapabilityBadge,
    /// Every check that ran, in order.
    pub checks: Vec<ProbeCheck>,
    /// Unix seconds when this probe ran, as a decimal string (the IPC boundary
    /// never carries a 64-bit number, to avoid TypeScript precision loss).
    pub probed_at: String,
}

/// A health snapshot parsed from `{base}/health`.
///
/// The numeric fields cross the IPC boundary as decimal strings, never 64-bit
/// numbers — the same discipline the balance follows — so no value is silently
/// truncated to a JavaScript `number`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HealthSnapshot {
    /// `"ok"` | `"degraded"`.
    pub status: String,
    /// The engine build version, when reported.
    pub version: Option<String>,
    /// The Cardano network this gateway serves (`"mainnet"` | `"preprod"` |
    /// `"preview"`), when reported. Lets the UI show which network a connection is
    /// on and lets the verifier resolve records on the matching public explorer
    /// instead of always defaulting to mainnet. `None` for an older gateway that
    /// does not report it.
    pub network: Option<String>,
    /// The chain tip height, when reported, as a decimal string.
    pub cardano_tip_height: Option<String>,
    /// The chain tip age in seconds, when reported, as a decimal string.
    pub cardano_tip_age_seconds: Option<String>,
    /// Whether the gateway's DB check passed.
    pub db_ok: bool,
    /// Unix seconds when this snapshot was taken, as a decimal string.
    pub checked_at: String,
}

/// A saved gateway connection, projected for the webview.
///
/// `has_key` is the only signal that a key is stored — the key itself and its
/// keychain locator are NEVER returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProviderDto {
    /// UUID v4 primary key.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Gateway base URL, including the API version segment (e.g. `…/api/v1`).
    /// Resource suffixes are appended to it verbatim.
    pub base_url: String,
    /// True iff a key is stored in the keychain (`api_key_ref` is set). The key
    /// itself is NEVER returned.
    pub has_key: bool,
    /// Which account it leads to now. It is another one with another key or address.
    pub account: String,
    /// Whether this is the active provider.
    pub is_active: bool,
    /// Creation time (unix seconds), as a decimal string (the IPC boundary never
    /// carries a 64-bit number).
    pub created_at: String,
    /// The latest probe report, if one has run (decoded from `capabilities_json`).
    pub probe: Option<ProbeReport>,
    /// The latest health snapshot, if known (decoded from `health_json`).
    pub health: Option<HealthSnapshot>,
}

/// Input to add or update a provider.
///
/// Carries NO key: a provider is always created/edited key-less, and the key is
/// set or rotated only through the dedicated `set_provider_key` command (which is
/// sensitive + unlock-gated). Keeping the key off this input means add/update
/// cannot become a second, ungated key-write path.
#[derive(Debug, Deserialize, Type)]
pub struct AddProviderInput {
    /// Display label.
    pub label: String,
    /// Gateway base URL, including the API version segment (e.g. `…/api/v1`).
    pub base_url: String,
}

/// A one-shot balance read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BalanceSnapshot {
    /// The account it is of, as [`ProviderDto::account`] has it. The key can be another one
    /// by now.
    pub account: String,
    /// Raw gateway balance, USD micro-cents, decimal string. Never a float,
    /// never arrears-adjusted.
    pub balance_usd_micros: String,
    /// Unix seconds when this balance was fetched, as a decimal string.
    pub fetched_at: String,
}
