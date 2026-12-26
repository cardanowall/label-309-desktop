//! Provider management: keychain-backed key storage, the gateway client, the
//! conformance probe, and the balance stream.
//!
//! The [`ProviderManager`] owns the OS keychain handle and composes the existing
//! `db::providers` repository: it mints per-provider key locators, stores keys in
//! the keychain (never the DB or the webview), resolves them for a blocking call,
//! and rolls a [`crate::provider::dto::ProviderDto`] up from a row plus its
//! decoded probe/health JSON. The API key is write-only across the boundary —
//! there is no read path that returns it.

pub mod balance_stream;
pub mod client;
pub mod dto;
pub mod egress;
pub mod probe;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rand::rngs::SysRng;
use rand::TryRng;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use cardanowall::client::Label309Client;

use crate::clock::now_unix;
use crate::db::feeds::Shown;
use crate::db::models::Provider;
use crate::db::providers::KeyInUse;
use crate::db::{feeds, providers, sent, Database};
use crate::ipc::error::IpcError;
use crate::network::DeploymentNetwork;
use crate::vault::keychain::KeychainStore;

use dto::{HealthSnapshot, ProbeReport, ProviderDto};

/// The keychain service the provider keys live under — a sibling to the vault's
/// `com.cardanowall.desktop.vault`.
pub const KC_SERVICE_PROVIDER: &str = "com.cardanowall.desktop.provider";

/// The locator prefix every provider-key entry carries (`provider-key-<hex>`),
/// minted fresh on each set so a key rotation writes the new key at a new
/// locator before the old one is removed.
const KC_USER_PREFIX: &str = "provider-key-";

/// What [`ProviderManager::update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatedProvider {
    /// The provider as it is now.
    pub provider: ProviderDto,
    /// Whether it has another base URL than before.
    pub address_changed: bool,
}

/// Whether two base URLs have the same scheme, host and port. One that does not parse
/// has nothing in common with any other.
fn same_origin(one: &str, other: &str) -> bool {
    match (url::Url::parse(one), url::Url::parse(other)) {
        (Ok(one), Ok(other)) => one.origin() == other.origin(),
        _ => false,
    }
}

/// Owns the keychain handle and composes the provider repository.
pub struct ProviderManager {
    db: Database,
    keychain: Arc<dyn KeychainStore>,
    /// An in-memory cache of resolved provider keys, keyed by the opaque keychain
    /// locator (`provider-key-<hex>`). The keychain is read at most ONCE per
    /// locator per process; every later `resolve_key` for the same locator is
    /// served from here, so the sync/balance/probe/publish paths that re-resolve
    /// the key each cycle do not re-hit the OS keychain (which on macOS could
    /// otherwise prompt repeatedly).
    ///
    /// Invalidation is by locator, and it is *correct by construction* on a
    /// rotation: `set_key` mints a FRESH locator and the row
    /// swings to it, so the new locator is a cache miss the next read populates,
    /// and the stale old-locator entry can never be served (no row references it).
    /// `set_key`/`clear_key`/`delete` additionally purge the OLD locator's entry
    /// so the cache does not retain a key whose keychain entry was removed.
    key_cache: Mutex<KeyCache>,
    /// Whether the keychain lets the app have them.
    withheld: Withheld,
    /// Held while an entry of the keychain is made, replaced or removed. The name of one
    /// that is being made is among the unused until a provider refers to it.
    key_changes: Mutex<()>,
}

/// The keys that were read, by the name of their entry in the keychain.
#[derive(Default)]
struct KeyCache {
    keys: HashMap<String, Zeroizing<String>>,
    /// How many times something was to be forgotten. Whoever has read a key before that and
    /// comes with it later does not put it here again.
    times_forgotten: u64,
}

/// Whether the system's keychain keeps the keys of the gateways from the app, by what became
/// of the last use of one.
#[derive(Default)]
struct Withheld {
    are_they: Mutex<bool>,
    /// Who is told when that changes.
    tell: OnceLock<Box<dyn Fn(bool) + Send + Sync>>,
}

impl Withheld {
    fn are_they(&self) -> bool {
        *self.are_they.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, are_they: bool) {
        let mut known = self.are_they.lock().unwrap_or_else(PoisonError::into_inner);
        if std::mem::replace(&mut *known, are_they) != are_they {
            if let Some(tell) = self.tell.get() {
                tell(are_they);
            }
        }
    }
}

/// The network a gateway serves, by its last word about its health. `None` while it
/// has not named one that is known here: what is stored or published must not be put on
/// a guessed chain.
pub(crate) fn network_of(gateway: &Provider) -> Option<DeploymentNetwork> {
    let health = serde_json::from_str(gateway.health_json.as_deref()?).ok()?;
    network_in(&health)
}

/// The network a health report names, if it is one that is known here.
fn network_in(health: &HealthSnapshot) -> Option<DeploymentNetwork> {
    DeploymentNetwork::from_health(health.network.as_deref()?)
}

/// Why there is no key to show a gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoKey {
    /// The vault is locked, and keys are used only while it is open.
    Locked,
    /// None was given, or the keychain of this device does not have it.
    Missing,
    /// The keychain cannot be read now.
    Unavailable,
}

/// A gateway did not say which chain it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoNetwork {
    /// It could not be reached.
    Unreachable,
    /// It answered, but not like a gateway of a chain that is known here.
    NotAGateway,
}

impl From<NoNetwork> for IpcError {
    fn from(_: NoNetwork) -> Self {
        Self::new(
            crate::ipc::error::IpcErrorCode::ProviderUnreachable,
            "The gateway did not say which network it serves.",
        )
    }
}

/// What the lists show: the feed of the active gateway, on the chain it serves.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(crate) fn shown(conn: &rusqlite::Connection) -> rusqlite::Result<Shown> {
    let active = providers::active(conn)?;
    // Of a gateway that has not said anything yet there is nothing to show.
    let Some((gateway, network)) =
        active.and_then(|gateway| network_of(&gateway).map(|network| (gateway, network)))
    else {
        return Ok(Shown::default());
    };
    let feed = feeds::get(conn, &gateway.base_url, network)?;
    Ok(Shown {
        network: Some(network),
        feed_id: feed.map(|feed| feed.id),
    })
}

impl ProviderManager {
    /// Construct a manager over the local DB and a keychain store. The keychain
    /// handle is built the same way the vault's is (`OsKeychain` in prod, a mock
    /// in tests).
    #[must_use]
    pub fn new(db: Database, keychain: Arc<dyn KeychainStore>) -> Self {
        Self {
            db,
            keychain,
            key_cache: Mutex::default(),
            withheld: Withheld::default(),
            key_changes: Mutex::new(()),
        }
    }

    /// Drop a locator's cached key (best-effort). Called when a key is rotated,
    /// cleared, or its provider deleted, so the cache never serves a key whose
    /// keychain entry has been removed.
    ///
    /// A poisoned cache mutex is RECOVERED rather than panicked on: the key cache is
    /// a pure performance optimisation over the keychain, so a poisoned guard must
    /// degrade to a (possibly stale) cache the next read re-validates — never crash
    /// the app.
    fn invalidate_key_cache(&self, locator: &str) {
        let mut cache = self.cached_keys();
        cache.times_forgotten += 1;
        cache.keys.remove(locator);
    }

    fn cached_keys(&self) -> std::sync::MutexGuard<'_, KeyCache> {
        self.key_cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forget the keys that were read, and whether they could be. The next use of one asks
    /// the keychain again.
    pub fn forget_keys(&self) {
        let mut cache = self.cached_keys();
        cache.times_forgotten += 1;
        cache.keys.clear();
        self.withheld.note(false);
    }

    /// Whether a key was needed and the keychain did not let the app have it. That is not
    /// for the gateway to answer for, and not for a missing key: only the user, or their
    /// system, can let the app in.
    #[must_use]
    pub fn keys_are_withheld(&self) -> bool {
        self.withheld.are_they()
    }

    /// Have `tell` told whenever [`keys_are_withheld`](Self::keys_are_withheld) changes. Only
    /// the first one is.
    pub fn tell_when_keys_are_withheld(&self, tell: impl Fn(bool) + Send + Sync + 'static) {
        let _ = self.withheld.tell.set(Box::new(tell));
    }

    /// List every provider, newest first, projected for the webview.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::internal`] on a DB failure.
    pub fn list(&self) -> Result<Vec<ProviderDto>, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        let rows = providers::list(&conn).map_err(|_| IpcError::internal())?;
        Ok(rows.iter().map(project).collect())
    }

    /// The active provider, projected for the webview, if one is set.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::internal`] on a DB failure.
    pub fn active(&self) -> Result<Option<ProviderDto>, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        let row = providers::active(&conn).map_err(|_| IpcError::internal())?;
        Ok(row.as_ref().map(project))
    }

    /// The Cardano network the ACTIVE provider serves, from its last persisted
    /// health snapshot. Drives the network-correct public explorer the standalone
    /// verifier resolves transactions on.
    ///
    /// Defaults to [`DeploymentNetwork::Mainnet`] (the production network, the
    /// app's only production target) whenever there is no active provider, no
    /// stored health snapshot, no reported network, or an unrecognised one — never
    /// failing, since a verification must still be attempted on some network and
    /// mainnet is the safe default for a mainnet-only product. The health snapshot
    /// is persisted, so this survives a restart without a fresh probe.
    #[must_use]
    pub fn active_network(&self) -> DeploymentNetwork {
        let Ok(conn) = self.db.get() else {
            return DeploymentNetwork::Mainnet;
        };
        let row = providers::active(&conn).ok().flatten();
        row.as_ref().and_then(network_of).unwrap_or_default()
    }

    /// The network that `gateway` serves. Asks the gateway if it has not said it yet,
    /// which blocks, and keeps the answer.
    ///
    /// # Errors
    ///
    /// Returns [`NoNetwork`] if it does not answer.
    pub fn learn_network(&self, gateway: &Provider) -> Result<DeploymentNetwork, NoNetwork> {
        match network_of(gateway) {
            Some(network) => Ok(network),
            None => self.ask_network(gateway),
        }
    }

    /// The network that `gateway` serves now, which another one may have taken the place
    /// of since it was last asked. Asks it, which blocks, and keeps the answer.
    ///
    /// # Errors
    ///
    /// Returns [`NoNetwork`] if it does not answer.
    pub fn ask_network(&self, gateway: &Provider) -> Result<DeploymentNetwork, NoNetwork> {
        let health = match client::raw_get_health(&gateway.base_url, now_unix()) {
            client::RawGetOutcome::Ok(health) => health,
            client::RawGetOutcome::Reached { .. } => return Err(NoNetwork::NotAGateway),
            client::RawGetOutcome::Unreachable => return Err(NoNetwork::Unreachable),
        };
        let network = network_in(&health).ok_or(NoNetwork::NotAGateway)?;
        // Not kept, it is only asked for once more.
        if let (Ok(conn), Ok(json)) = (self.db.get(), serde_json::to_string(&health)) {
            let _ = providers::save_health(&conn, &gateway.id, &gateway.base_url, &json);
        }
        Ok(network)
    }

    /// Fetch a provider row by id, mapping a missing row to a not-found-style
    /// error the caller surfaces.
    fn require_row(&self, id: &str) -> Result<Provider, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        providers::get(&conn, id)
            .map_err(|_| IpcError::internal())?
            .ok_or_else(|| {
                IpcError::new(
                    crate::ipc::error::IpcErrorCode::NoActiveProvider,
                    "No such provider.",
                )
            })
    }

    /// Add a provider, always key-less, then insert the row; auto-activates it if
    /// it is the first provider. A key is set afterward through the dedicated
    /// `set_key` path (sensitive + unlock-gated) — `add` is never a key-write
    /// door.
    ///
    /// The base URL is normalized (trimmed, trailing slashes stripped) and then
    /// validated by the gateway-URL gate before anything is written, so a URL the
    /// transport could never reach (a non-`http(s)` scheme, a malformed value) is
    /// refused with no DB change and a stored URL never carries a trailing slash
    /// that would break `{base_url}{path}` request building.
    ///
    /// # Errors
    ///
    /// Those of [`egress::gateway_url_guard`]; [`IpcError::internal`] on a DB failure.
    pub fn add(&self, label: String, base_url: String) -> Result<ProviderDto, IpcError> {
        let base_url = egress::normalize_base_url(&base_url);
        egress::gateway_url_guard(&base_url)?;

        let mut row = Provider {
            id: Uuid::new_v4().to_string(),
            label,
            base_url,
            // Always key-less at add time; the key is set via `set_key`.
            api_key_ref: None,
            account: None,
            capabilities_json: None,
            health_json: None,
            is_active: false,
            created_at: now_unix(),
        };

        // The first provider is active from the start: with none active the app does
        // nothing.
        self.db
            .with_tx(|tx| {
                row.is_active = providers::list(tx)?.is_empty();
                providers::insert(tx, &row)
            })
            .map_err(|_| IpcError::internal())?;
        Ok(project(&row))
    }

    /// Update a provider's label and base URL. A new address also forgets what the
    /// gateway at the old one said about itself.
    ///
    /// A key belongs to the origin (scheme, host and port) it was issued for. At
    /// another origin the provider has none, so it is never sent there; the user enters
    /// one for the new gateway. A new key is never set here (see [`Self::set_key`]).
    /// The base URL is normalized and checked before anything else, so a mistyped one
    /// costs nothing.
    ///
    /// # Errors
    ///
    /// See [`Self::add`]; also [`IpcErrorCode::NoActiveProvider`] for an unknown id.
    /// Nothing is changed then.
    pub fn update(
        &self,
        id: &str,
        label: String,
        base_url: String,
    ) -> Result<UpdatedProvider, IpcError> {
        let base_url = egress::normalize_base_url(&base_url);
        egress::gateway_url_guard(&base_url)?;
        let _changing = self.changing_keys();
        let known = self.require_row(id)?;
        let keeps_key = same_origin(&known.base_url, &base_url);
        self.change(|tx| {
            if !keeps_key && !providers::set_key(tx, &known, None)? {
                return Ok(false);
            }
            let known = Provider {
                api_key_ref: known.api_key_ref.clone().filter(|_| keeps_key),
                ..known.clone()
            };
            // Another origin is another gateway, which knows nothing of what was sent before.
            if keeps_key {
                sent::move_with_gateway(tx, id, &known.base_url, &base_url)?;
            }
            providers::set_address(tx, &known, &label, &base_url)
        })?;
        self.remove_unused();
        Ok(UpdatedProvider {
            provider: project(&self.require_row(id)?),
            address_changed: known.base_url != base_url,
        })
    }

    /// Whether `base_url` is the address that the provider has already.
    ///
    /// # Errors
    ///
    /// See [`Self::get_row`].
    pub fn is_at(&self, id: &str, base_url: &str) -> Result<bool, IpcError> {
        Ok(self.require_row(id)?.base_url == egress::normalize_base_url(base_url))
    }

    /// Make a provider the sole active one.
    ///
    /// Validates the id exists first (an unknown id would otherwise leave zero
    /// active), then routes through `set_active`'s clear-then-set transaction.
    ///
    /// # Errors
    ///
    /// - [`IpcErrorCode::NoActiveProvider`](crate::ipc::error::IpcErrorCode::NoActiveProvider)
    ///   for an unknown id.
    /// - [`IpcError::internal`] on a DB failure.
    pub fn set_active(&self, id: &str) -> Result<ProviderDto, IpcError> {
        // Validate existence so an unknown id is a clear error, not a silent
        // zero-active state.
        self.require_row(id)?;
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        providers::set_active(&conn, id).map_err(|_| IpcError::internal())?;
        let stored = providers::get(&conn, id)
            .map_err(|_| IpcError::internal())?
            .ok_or_else(IpcError::internal)?;
        Ok(project(&stored))
    }

    /// Store (or rotate) a provider's key in the keychain and point the row at the
    /// new locator. The entry of the previous one is removed then, or later if the
    /// keychain refuses (see [`Self::remove_unused_keys`]).
    ///
    /// The row's base URL must first pass [`egress::credentialed_url_guard`], so no key is
    /// ever kept for an address it would go to unencrypted over the public internet. The
    /// balance stream, the sync and the tracker rely on that: they take their key straight
    /// from the row and do not look at the address again.
    ///
    /// # Errors
    ///
    /// - Those of [`egress::credentialed_url_guard`], and
    ///   [`IpcErrorCode::InvalidParams`](crate::ipc::error::IpcErrorCode::InvalidParams) for
    ///   what cannot be sent as a key; nothing is written then.
    /// - [`IpcErrorCode::KeychainUnavailable`](crate::ipc::error::IpcErrorCode::KeychainUnavailable)
    ///   if the keychain is unavailable.
    /// - [`IpcError::internal`] / [`IpcErrorCode::NoActiveProvider`] on a DB / unknown-id failure.
    pub fn set_key(&self, id: &str, key: &[u8]) -> Result<ProviderDto, IpcError> {
        self.set_key_while(id, key, || true)
    }

    /// Like [`set_key`](Self::set_key), unless `is_wanted` says once the key is in the keychain,
    /// which may have waited for the user, that nobody wants it any more. The provider is then
    /// as it was, and the key is removed.
    ///
    /// # Errors
    ///
    /// Those of [`set_key`](Self::set_key), and [`IpcError::locked`] for a key that is not
    /// wanted any more.
    pub fn set_key_while(
        &self,
        id: &str,
        key: &[u8],
        is_wanted: impl Fn() -> bool,
    ) -> Result<ProviderDto, IpcError> {
        let existing = self.require_row(id)?;
        egress::credentialed_url_guard(&existing.base_url)?;
        if !can_be_a_key(key) {
            return Err(IpcError::new(
                crate::ipc::error::IpcErrorCode::InvalidParams,
                "An API key has no spaces in it, and only the characters of ASCII.",
            ));
        }
        let _changing = self.changing_keys();
        let locator = fresh_locator()?;
        // The name is written down before there is anything under it, so that whatever
        // fails from here on, the entry is found again and removed.
        self.change(|tx| providers::note_unused_key(tx, &locator).map(|()| true))?;
        let is_set = self
            .keychain
            .set_secret(KC_SERVICE_PROVIDER, &locator, key)
            .map_err(IpcError::from)
            .and_then(|()| {
                if !is_wanted() {
                    return Err(IpcError::locked());
                }
                let key = KeyInUse {
                    name: &locator,
                    account: &account_with(&existing.base_url, key),
                };
                self.change(|tx| providers::set_key(tx, &existing, Some(key)))
            });
        self.remove_unused();
        is_set?;
        let stored = self.require_row(id)?;
        Ok(project(&stored))
    }

    /// Remove the entries of the keychain that no provider refers to. There are some
    /// only if the keychain refused to remove them earlier, or the app was closed
    /// meanwhile; then it is tried again with the next call.
    pub fn remove_unused_keys(&self) {
        let _changing = self.changing_keys();
        self.remove_unused();
    }

    fn remove_unused(&self) {
        let Ok(conn) = self.db.get() else { return };
        for locator in providers::unused_keys(&conn).unwrap_or_default() {
            self.invalidate_key_cache(&locator);
            let removed = self
                .keychain
                .delete_credential(KC_SERVICE_PROVIDER, &locator);
            if removed.is_ok() {
                let _ = providers::forget_unused_key(&conn, &locator);
            }
        }
    }

    fn changing_keys(&self) -> std::sync::MutexGuard<'_, ()> {
        self.key_changes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Clear a provider's key. The row lets go of it first, and writes down that nobody
    /// uses it, so that a key the row still has is always there: a failure in between
    /// leaves an entry in the keychain that is found and removed later (see
    /// [`Self::remove_unused_keys`]).
    ///
    /// # Errors
    ///
    /// [`IpcError::internal`] / [`IpcErrorCode::NoActiveProvider`] on a DB / unknown-id
    /// failure. The key is as it was then.
    pub fn clear_key(&self, id: &str) -> Result<ProviderDto, IpcError> {
        let _changing = self.changing_keys();
        let existing = self.require_row(id)?;
        self.change(|tx| providers::set_key(tx, &existing, None))?;
        self.remove_unused();
        let stored = self.require_row(id)?;
        Ok(project(&stored))
    }

    /// Change a provider that may have been edited since it was read, and is then left
    /// as it is.
    fn change(
        &self,
        change: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<bool>,
    ) -> Result<(), IpcError> {
        match self.db.with_tx(change) {
            Ok(true) => Ok(()),
            _ => Err(IpcError::internal()),
        }
    }

    /// Delete a provider: the row (the FK cascade drops its `provider_sync` cursor and
    /// nulls Sent rows), and then its key, as in [`Self::clear_key`].
    ///
    /// # Errors
    ///
    /// [`IpcError::internal`] / [`IpcErrorCode::NoActiveProvider`] on a DB / unknown-id
    /// failure. Nothing is removed then.
    pub fn delete(&self, id: &str) -> Result<(), IpcError> {
        let _changing = self.changing_keys();
        let existing = self.require_row(id)?;
        self.change(|tx| {
            if let Some(key) = &existing.api_key_ref {
                providers::note_unused_key(tx, key)?;
            }
            providers::delete(tx, id).map(|()| true)
        })?;
        self.remove_unused();
        Ok(())
    }

    /// Persist a fresh probe report ONLY if the live row's account fingerprint still
    /// equals `probed_fingerprint` — the account (base URL + key locator) the report
    /// was actually computed against. Returns `Ok(true)` if it persisted, `Ok(false)`
    /// if it was dropped as stale.
    ///
    /// This drops an out-of-order reprobe whose probed account no longer matches the
    /// live row: two quick reprobes (e.g. a key set twice) can finish out of order,
    /// and the slower one probed the OLDER account, so persisting it would clobber the
    /// fresher result with a report for a superseded account. Comparing the probed
    /// fingerprint against the current row's makes the save last-correct-writer-wins
    /// rather than last-writer-wins. On a match it leaves every other field —
    /// crucially `is_active` and the key reference — untouched.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::internal`] / [`IpcErrorCode::NoActiveProvider`] on a DB
    /// / unknown-id failure.
    pub fn save_probe_if_current(
        &self,
        id: &str,
        probed_fingerprint: &str,
        report: &ProbeReport,
        health: Option<&HealthSnapshot>,
    ) -> Result<bool, IpcError> {
        let existing = self.require_row(id)?;
        // The live row's account: if it has changed since the probe ran (a key
        // rotation mints a new locator, a base-URL edit changes the URL), this probe
        // is stale — drop it. A newer reprobe for the current account will/has run.
        if provider_fingerprint(&existing) != probed_fingerprint {
            return Ok(false);
        }
        let capabilities_json = serde_json::to_string(report).map_err(|_| IpcError::internal())?;
        let health_json = health
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| IpcError::internal())?;
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        // It may also change between the look at it above and this.
        providers::save_probe(&conn, &existing, &capabilities_json, health_json.as_deref())
            .map_err(|_| IpcError::internal())
    }

    /// Build a data-plane client for a provider. See [`client_by`](Self::client_by).
    ///
    /// # Errors
    ///
    /// Those of [`client_by`](Self::client_by).
    pub fn build_client(&self, row: &Provider) -> Result<(Label309Client, bool), IpcError> {
        self.client_by(row, client::build_client)
    }

    /// Have `build` make a client out of the address of a provider and its key, which is
    /// taken from the keychain. The returned bool reports whether a key was resolved (so the
    /// probe can gate its balance check and the balance stream can skip key-less
    /// providers).
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::internal`] on a base URL that fails the gateway-URL gate
    /// (or, for a KEYED row, the credential-safety gate), or
    /// [`IpcErrorCode::KeychainUnavailable`](crate::ipc::error::IpcErrorCode::KeychainUnavailable)
    /// on a keychain read failure.
    pub fn client_by<C>(
        &self,
        row: &Provider,
        build: impl FnOnce(&str, Option<String>) -> Result<C, IpcError>,
    ) -> Result<(C, bool), IpcError> {
        // Re-apply the gateway-URL gate at this egress sink. The base URL was gated
        // at save time, but a stored row must still be re-checked before it reaches
        // the SDK transport (which likewise permits http+https) — defense at the
        // egress boundary, not only at write time.
        egress::gateway_url_guard(&row.base_url)?;
        // A KEYED row builds an AUTHENTICATED client, so it must also clear the
        // credential-safety gate: a bearer must never ride cleartext http to a
        // non-loopback host. Gate on the key REFERENCE (not the resolved bytes) so
        // this fails closed even if the keychain entry is momentarily missing.
        if row.api_key_ref.is_some() {
            egress::credentialed_url_guard(&row.base_url)?;
        }
        let key = self.resolve_key(row)?;
        let has_key = key.is_some();
        // The SDK config holds the bearer as a plain `Option<String>` (the SDK is
        // not ours to change), so the key is un-zeroized once inside the client;
        // we keep it zeroized everywhere up to that single boundary.
        let client = build(&row.base_url, key.map(|k| k.to_string()))?;
        Ok((client, has_key))
    }

    /// Whether the key of a gateway is gone from the keychain, as after the app was moved to
    /// another device. The key itself is dropped at once. If the keychain does not answer,
    /// nothing is known to be gone.
    pub fn has_lost_key(&self, row: &Provider) -> bool {
        let Some(locator) = &row.api_key_ref else {
            return false;
        };
        matches!(
            self.keychain.get_secret(KC_SERVICE_PROVIDER, locator),
            Ok(None)
        )
    }

    /// Find out from the keychain itself whether it lets the app have the keys of all these
    /// gateways, also of those whose key is known already.
    pub fn look_for_keys(&self, gateways: &[Provider]) {
        let times_forgotten = self.cached_keys().times_forgotten;
        let mut keys = gateways.iter().filter_map(|one| one.api_key_ref.as_ref());
        let is_withheld =
            |key: &String| self.keychain.get_secret(KC_SERVICE_PROVIDER, key).is_err();
        self.note_withheld(keys.any(is_withheld), times_forgotten);
    }

    /// Note whether the keychain withholds the keys, unless they were forgotten since: what was
    /// found out before that is not known any more.
    fn note_withheld(&self, are_they: bool, times_forgotten: u64) {
        let cache = self.cached_keys();
        if cache.times_forgotten == times_forgotten {
            self.withheld.note(are_they);
        }
    }

    /// Resolve a provider's key bytes from the keychain into a zeroizing `String`,
    /// or `None` when no key is set / the keychain has no entry.
    ///
    /// The first resolve for a given key locator reads the keychain and caches the
    /// `Zeroizing<String>` in [`key_cache`](Self::key_cache), keyed by that opaque
    /// locator; every later resolve for the SAME locator clones from that cache
    /// rather than re-hitting the OS keychain. The cached copy is dropped (and zeroized)
    /// when the key is rotated or cleared, its provider deleted, or the vault locked
    /// ([`forget_keys`](Self::forget_keys)). Each returned clone is itself `Zeroizing`, so a
    /// caller's copy is wiped when it drops even while the cache retains its own.
    ///
    /// # Errors
    ///
    /// Returns [`IpcErrorCode::KeychainUnavailable`](crate::ipc::error::IpcErrorCode::KeychainUnavailable)
    /// if the keychain is unavailable, or [`IpcError::internal`] if the stored
    /// bytes are not valid UTF-8 (the key is an opaque ASCII bearer).
    pub fn resolve_key(&self, row: &Provider) -> Result<Option<Zeroizing<String>>, IpcError> {
        let Some(locator) = &row.api_key_ref else {
            return Ok(None);
        };
        // Serve from the in-memory cache when this locator has been read before:
        // the keychain is hit at most once per locator per process. A poisoned cache
        // is recovered (degrade to a miss/keychain read), never a panic.
        let times_forgotten = {
            let cache = self.cached_keys();
            if let Some(cached) = cache.keys.get(locator) {
                return Ok(Some(cached.clone()));
            }
            cache.times_forgotten
        };
        let found = self.keychain.get_secret(KC_SERVICE_PROVIDER, locator);
        self.note_withheld(found.is_err(), times_forgotten);
        match found {
            Ok(Some(bytes)) => {
                let key = Zeroizing::new(
                    String::from_utf8(bytes.to_vec()).map_err(|_| IpcError::internal())?,
                );
                // Populate the cache so subsequent resolves of the SAME locator do
                // not re-hit the keychain. A rotation mints a new locator (a fresh
                // miss), so a cached entry can never be served for a superseded key.
                // What was to be forgotten while the keychain was read stays forgotten.
                let mut cache = self.cached_keys();
                if cache.times_forgotten == times_forgotten {
                    cache.keys.insert(locator.clone(), key.clone());
                }
                Ok(Some(key))
            }
            // The row references a locator but the keychain has no entry (a second
            // machine, or a cleared entry): treat as key-less rather than an error.
            // Do NOT cache the absence — a key set later under this same row mints a
            // new locator, so there is nothing to invalidate here.
            Ok(None) => Ok(None),
            // A real keychain failure is surfaced as KeychainUnavailable so the
            // caller fails closed rather than silently treating it as key-less.
            Err(e) => Err(IpcError::from(e)),
        }
    }

    /// Fetch a provider row by id (for the command layer to drive a probe /
    /// balance read off the worker pool).
    ///
    /// # Errors
    ///
    /// Returns [`IpcErrorCode::NoActiveProvider`] for an unknown id, or
    /// [`IpcError::internal`] on a DB failure.
    pub fn get_row(&self, id: &str) -> Result<Provider, IpcError> {
        self.require_row(id)
    }
}

/// Which account `key` leads to at the gateway at `base_url`: the same on every device that
/// has this key for it, and another one for every other key and every other origin. The key
/// cannot be had from it.
#[must_use]
pub fn account_with(base_url: &str, key: &[u8]) -> String {
    let origin = url::Url::parse(base_url).map(|url| url.origin().ascii_serialization());
    let mut digest = Sha256::new();
    digest.update(b"cardanowall-desktop account of a gateway\0");
    digest.update(origin.as_deref().unwrap_or(base_url));
    digest.update(b"\0");
    digest.update(key);
    cardanowall::hex::encode(&digest.finalize())
}

/// The account that a provider row resolves to: the address of the gateway, and which
/// account the key in force leads to there. Without a key it is the address alone.
///
/// A record that was sent is sent again until the gateway answers, and the gateway
/// recognises it only for the same account: another one would publish it once more and
/// charge for it. So a publication keeps this of the account it was started on, and what
/// was sent is not sent again when that is no longer the account.
///
/// It is the same on every device that has the same key, and says nothing of the key.
#[must_use]
pub fn provider_fingerprint(row: &Provider) -> String {
    let account = row.api_key_ref.as_ref().and(row.account.as_deref());
    format!("v1:{}|{}", row.base_url, account.unwrap_or(""))
}

/// Which account a gateway leads to, in a form that says nothing else: the window tells by
/// it whether a balance, or what the user agreed to, is of the account it is about.
#[must_use]
pub fn account_of(row: &Provider) -> String {
    let fingerprint = provider_fingerprint(row);
    cardanowall::hex::encode(&cardanowall::hash::sha256(fingerprint.as_bytes()))
}

/// Whether `fingerprint` is of an account at the address `row` has now, whatever its key.
#[must_use]
pub fn is_at_address_of(row: &Provider, fingerprint: &str) -> bool {
    let of_address = fingerprint.rsplit_once('|').map(|(address, _)| address);
    of_address == Some(&format!("v1:{}", row.base_url))
}

/// Project a DB row into the public DTO, decoding the probe/health JSON. A
/// decode failure on either column degrades to `None` rather than failing the
/// whole list — a corrupt cached probe should not hide a provider.
fn project(row: &Provider) -> ProviderDto {
    let probe = row
        .capabilities_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<ProbeReport>(s).ok());
    let health = row
        .health_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<HealthSnapshot>(s).ok());
    ProviderDto {
        id: row.id.clone(),
        label: row.label.clone(),
        base_url: row.base_url.clone(),
        has_key: row.api_key_ref.is_some(),
        account: account_of(row),
        is_active: row.is_active,
        created_at: row.created_at.to_string(),
        probe,
        health,
    }
}

/// Whether a gateway can be shown `key`: it goes into a header, and one with anything else in
/// it than visible ASCII is never sent.
fn can_be_a_key(key: &[u8]) -> bool {
    !key.is_empty() && key.iter().all(u8::is_ascii_graphic)
}

/// A fresh, unique keychain locator (`provider-key-<32-hex>`). The 16 random
/// bytes make a collision with any prior locator negligible, so a key rotation
/// can store the new key at this locator and only later delete the old one.
fn fresh_locator() -> Result<String, IpcError> {
    let mut suffix = Zeroizing::new([0u8; 16]);
    SysRng
        .try_fill_bytes(suffix.as_mut_slice())
        .map_err(|_| IpcError::internal())?;
    Ok(format!(
        "{KC_USER_PREFIX}{}",
        cardanowall::hex::encode(&*suffix)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::errors::VaultError;
    use crate::vault::keychain::MockKeychain;
    use std::sync::atomic::Ordering;
    use tempfile::TempDir;

    fn temp_db() -> (TempDir, Database) {
        let dir = TempDir::new().expect("temp dir");
        let db = Database::open(dir.path()).unwrap();
        (dir, db)
    }

    fn manager_with(keychain: MockKeychain) -> (TempDir, ProviderManager, Database) {
        let (dir, db) = temp_db();
        (
            dir,
            ProviderManager::new(db.clone(), Arc::new(keychain)),
            db,
        )
    }

    fn count_active(db: &Database) -> i64 {
        let conn = db.get().unwrap();
        conn.query_row(
            "SELECT count(*) FROM provider WHERE is_active = 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn add_lists_newest_first_and_auto_activates_the_first() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let a = mgr.add("A".into(), "https://a.example".into()).unwrap();
        // The first provider auto-activates.
        assert!(a.is_active);
        assert_eq!(count_active(&db), 1);

        let b = mgr.add("B".into(), "https://b.example".into()).unwrap();
        // The second does not auto-activate (one is already active).
        assert!(!b.is_active);
        assert_eq!(count_active(&db), 1);

        let list = mgr.list().unwrap();
        // Both are listed; exactly one (the first added) is active. The repo
        // orders by `created_at DESC, id`; two adds in the same wall-clock second
        // tie on `created_at`, so insertion order is not asserted here (that is the
        // repo's ordering contract, not this test's concern).
        assert_eq!(list.len(), 2);
        let ids: std::collections::BTreeSet<_> = list.iter().map(|p| p.id.clone()).collect();
        assert!(ids.contains(&a.id) && ids.contains(&b.id));
        let active: Vec<_> = list.iter().filter(|p| p.is_active).collect();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, a.id);
    }

    #[test]
    fn set_active_keeps_exactly_one_active() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let a = mgr.add("A".into(), "https://a.example".into()).unwrap();
        let b = mgr.add("B".into(), "https://b.example".into()).unwrap();
        mgr.set_active(&a.id).unwrap();
        mgr.set_active(&b.id).unwrap();
        assert_eq!(count_active(&db), 1);
        let active = mgr.active().unwrap().unwrap();
        assert_eq!(active.id, b.id);
    }

    #[test]
    fn the_unique_index_rejects_a_second_active_row() {
        // Prove the DB guard, not just the code path: a direct second is_active=1
        // insert must violate the partial-unique index.
        let (_dir, _mgr, db) = manager_with(MockKeychain::new());
        let conn = db.get().unwrap();
        let one = Provider {
            id: Uuid::new_v4().to_string(),
            label: "A".into(),
            base_url: "https://a.example".into(),
            api_key_ref: None,
            account: None,
            capabilities_json: None,
            health_json: None,
            is_active: true,
            created_at: 1,
        };
        providers::insert(&conn, &one).unwrap();
        let two = Provider {
            id: Uuid::new_v4().to_string(),
            is_active: true,
            created_at: 2,
            ..one.clone()
        };
        let err = providers::insert(&conn, &two);
        assert!(err.is_err(), "a second active row must violate the index");
    }

    #[test]
    fn set_key_stores_in_keychain_and_flags_has_key() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        assert!(!p.has_key);

        let updated = mgr.set_key(&p.id, b"opaque-bearer-key").unwrap();
        assert!(updated.has_key);

        // The exact bytes are in the keychain under a provider-key locator.
        let row = mgr.get_row(&p.id).unwrap();
        let locator = row.api_key_ref.clone().unwrap();
        assert!(locator.starts_with(KC_USER_PREFIX));
        let resolved = mgr.resolve_key(&row).unwrap();
        assert_eq!(
            resolved.as_ref().map(|k| k.as_str()),
            Some("opaque-bearer-key")
        );
    }

    #[test]
    fn clear_key_removes_the_entry_and_flag() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k").unwrap();
        let p = mgr.get_row(&p.id).unwrap();
        assert!(p.api_key_ref.is_some());
        let locator = p.api_key_ref.clone().unwrap();

        let cleared = mgr.clear_key(&p.id).unwrap();
        assert!(!cleared.has_key);
        // The keychain entry is gone.
        let kc_row = mgr.get_row(&p.id).unwrap();
        assert!(kc_row.api_key_ref.is_none());
        // Resolving against the (now absent) locator yields nothing.
        assert!(mgr
            .keychain
            .get_secret(KC_SERVICE_PROVIDER, &locator)
            .unwrap()
            .is_none());
    }

    #[test]
    fn delete_removes_the_keychain_entry() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k").unwrap();
        let locator = mgr.get_row(&p.id).unwrap().api_key_ref.unwrap();
        mgr.delete(&p.id).unwrap();
        assert!(mgr.list().unwrap().is_empty());
        assert!(mgr
            .keychain
            .get_secret(KC_SERVICE_PROVIDER, &locator)
            .unwrap()
            .is_none());
    }

    /// Let the gateway at the provider's address have said that it serves `network`.
    fn set_health_network(mgr: &ProviderManager, id: &str, network: &str) {
        let health = HealthSnapshot {
            network: Some(network.into()),
            ..crate::fixtures::health(DeploymentNetwork::Mainnet)
        };
        let row = mgr.get_row(id).unwrap();
        let json = serde_json::to_string(&health).unwrap();
        providers::save_health(&mgr.db.get().unwrap(), id, &row.base_url, &json).unwrap();
    }

    #[test]
    fn a_gateway_is_asked_once_which_network_it_serves() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let health = r#"{"status":"ok","network":"preprod","db_ok":true}"#;
        let address = crate::fixtures::answering(200, health.to_string());
        let id = mgr.add("A".into(), address).unwrap().id;
        let row = mgr.get_row(&id).unwrap();
        assert_eq!(network_of(&row), None, "it has not said anything yet");
        assert_eq!(mgr.learn_network(&row), Ok(DeploymentNetwork::Preprod));
        // The answer is kept.
        let row = mgr.get_row(&id).unwrap();
        assert_eq!(network_of(&row), Some(DeploymentNetwork::Preprod));
        assert_eq!(mgr.active_network(), DeploymentNetwork::Preprod);
    }

    #[test]
    fn nothing_is_shown_of_a_gateway_whose_network_is_not_known() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        // It was read before, and then edited to another address and back.
        crate::fixtures::take_from(
            &db,
            "https://a.example",
            DeploymentNetwork::Mainnet,
            &[crate::fixtures::Fixture::open(b"a").row(&crate::fixtures::tx(1), 1)],
        );
        let feed = || shown(&db.get().unwrap()).unwrap().feed_id;
        assert_eq!(feed(), None);
        set_health_network(&mgr, &id, "mainnet");
        assert!(feed().is_some());
    }

    #[test]
    fn a_gateway_that_does_not_say_its_network_is_not_taken_for_the_production_one() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let nobody = mgr.add("A".into(), "http://127.0.0.1:1".into()).unwrap();
        let row = mgr.get_row(&nobody.id).unwrap();
        assert_eq!(mgr.learn_network(&row), Err(NoNetwork::Unreachable));
        let page = crate::fixtures::answering(200, "<html>".to_string());
        let page = mgr.add("B".into(), page).unwrap();
        let row = mgr.get_row(&page.id).unwrap();
        assert_eq!(mgr.learn_network(&row), Err(NoNetwork::NotAGateway));
        assert_eq!(network_of(&mgr.get_row(&page.id).unwrap()), None);

        // Nor is one that names none, or one that this app does not know.
        for health in [
            r#"{"status":"ok"}"#,
            r#"{"status":"ok","network":"devnet"}"#,
        ] {
            let address = crate::fixtures::answering(200, health.to_string());
            let id = mgr.add("C".into(), address).unwrap().id;
            let row = mgr.get_row(&id).unwrap();
            assert_eq!(mgr.learn_network(&row), Err(NoNetwork::NotAGateway));
        }
        let unknown = shown(&mgr.db.get().unwrap()).unwrap();
        assert_eq!(unknown, Shown::default());
        assert_eq!(unknown.network, None);
    }

    #[test]
    fn a_key_stays_at_the_origin_it_was_issued_for() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        mgr.set_key(&id, b"k").unwrap();
        let locator = mgr.get_row(&id).unwrap().api_key_ref.unwrap();
        let has_key_at = |base_url: &str| {
            mgr.update(&id, "A".into(), base_url.into())
                .map(|updated| updated.provider.has_key)
        };
        assert!(has_key_at("https://a.example/api/v2").unwrap());
        // A mistyped address changes nothing.
        assert!(has_key_at("https//b.example").is_err());
        assert!(has_key_at("https://a.example").unwrap());

        assert!(!has_key_at("https://a.example:8443").unwrap());
        assert_eq!(mgr.get_row(&id).unwrap().api_key_ref, None);
        let kept = mgr.keychain.get_secret(KC_SERVICE_PROVIDER, &locator);
        assert!(kept.unwrap().is_none());
    }

    #[test]
    fn what_a_gateway_said_of_itself_goes_with_its_address() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        set_health_network(&mgr, &id, "preprod");
        mgr.update(&id, "B".into(), "https://a.example/".into())
            .unwrap();
        let row = mgr.get_row(&id).unwrap();
        assert_eq!(network_of(&row), Some(DeploymentNetwork::Preprod));
        mgr.update(&id, "B".into(), "https://b.example".into())
            .unwrap();
        assert_eq!(network_of(&mgr.get_row(&id).unwrap()), None);
        // An answer that was on its way from the old address comes too late.
        let conn = mgr.db.get().unwrap();
        let late = row.health_json.unwrap();
        providers::save_health(&conn, &id, "https://a.example", &late).unwrap();
        assert_eq!(network_of(&mgr.get_row(&id).unwrap()), None);
    }

    #[test]
    fn active_network_reads_the_active_providers_health_else_defaults_to_mainnet() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        // No provider yet → the safe mainnet default.
        assert_eq!(mgr.active_network(), DeploymentNetwork::Mainnet);

        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        // A provider with no health snapshot → still mainnet (nothing reported).
        assert_eq!(mgr.active_network(), DeploymentNetwork::Mainnet);

        // A persisted preprod snapshot drives the active network.
        set_health_network(&mgr, &p.id, "preprod");
        assert_eq!(mgr.active_network(), DeploymentNetwork::Preprod);

        // An unrecognised network folds back to the mainnet default, never errors.
        set_health_network(&mgr, &p.id, "bogusnet");
        assert_eq!(mgr.active_network(), DeploymentNetwork::Mainnet);
    }

    #[test]
    fn set_key_with_unavailable_keychain_fails_closed() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        // Swap in an unavailable keychain by building a fresh manager over the
        // same DB.
        let unavailable =
            ProviderManager::new(mgr.db.clone(), Arc::new(MockKeychain::unavailable()));
        let err = unavailable.set_key(&p.id, b"k").unwrap_err();
        assert_eq!(
            err.code,
            crate::ipc::error::IpcErrorCode::KeychainUnavailable
        );
    }

    /// A keychain that refuses keeps the entry, whose name is not forgotten.
    #[test]
    fn a_key_that_the_keychain_keeps_is_removed_later() {
        let keychain = MockKeychain::new();
        let (_dir, mgr, _db) = manager_with(keychain.clone());
        for remove in [
            |mgr: &ProviderManager, id: &str| mgr.clear_key(id).map(|_| ()),
            |mgr: &ProviderManager, id: &str| mgr.delete(id),
        ] {
            let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
            mgr.set_key(&p.id, b"k").unwrap();
            keychain.set_available(false);
            remove(&mgr, &p.id).unwrap();
            let left = mgr.get_row(&p.id).ok();
            assert!(left.is_none_or(|row| row.api_key_ref.is_none()));
            keychain.set_available(true);
            assert_eq!(keychain.count(), 1);
            mgr.remove_unused_keys();
            assert_eq!(keychain.count(), 0);
        }
    }

    #[test]
    fn a_key_goes_only_when_the_gateway_has_let_go_of_it() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k").unwrap();
        // As when the disk is full.
        let refuse = "CREATE TRIGGER no_change BEFORE UPDATE ON provider \
             BEGIN SELECT RAISE(ABORT, 'full'); END; \
             CREATE TRIGGER no_removal BEFORE DELETE ON provider \
             BEGIN SELECT RAISE(ABORT, 'full'); END;";
        db.get().unwrap().execute_batch(refuse).unwrap();
        assert!(mgr.clear_key(&p.id).is_err());
        assert!(mgr.delete(&p.id).is_err());
        mgr.forget_keys();
        let row = mgr.get_row(&p.id).unwrap();
        assert_eq!(mgr.resolve_key(&row).unwrap().unwrap().as_str(), "k");
    }

    #[test]
    fn a_key_that_nobody_wants_by_now_does_not_replace_one() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k").unwrap();
        let refused = mgr.set_key_while(&p.id, b"other", || false).unwrap_err();
        assert_eq!(refused.code, crate::ipc::error::IpcErrorCode::Locked);
        let row = mgr.get_row(&p.id).unwrap();
        assert_eq!(mgr.resolve_key(&row).unwrap().unwrap().as_str(), "k");
        assert!(providers::unused_keys(&mgr.db.get().unwrap())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn what_cannot_be_sent_as_a_key_does_not_replace_one() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k").unwrap();
        for unusable in ["", "two words", "k\n", "кей"] {
            let refused = mgr.set_key(&p.id, unusable.as_bytes()).unwrap_err();
            assert_eq!(refused.code, crate::ipc::error::IpcErrorCode::InvalidParams);
        }
        let row = mgr.get_row(&p.id).unwrap();
        assert_eq!(mgr.resolve_key(&row).unwrap().unwrap().as_str(), "k");
    }

    #[test]
    fn add_accepts_plain_http_to_a_remote_host() {
        // Plain http to a remote host is allowed (the UI warns about the key; the
        // gate does not block). The row is written and auto-activated.
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let dto = mgr
            .add("Remote".into(), "http://example.com".into())
            .unwrap();
        assert_eq!(dto.base_url, "http://example.com");
        assert_eq!(mgr.list().unwrap().len(), 1);
    }

    #[test]
    fn set_key_refuses_a_public_ip_literal_over_http() {
        // The one hard-blocked case: a key-less public-IP http gateway can be ADDED
        // (the transport gate permits it), but a key must never be bound to it — that
        // bearer would ride cleartext http to a routable address off any network the
        // user controls. The credential-safety gate refuses the write.
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr
            .add("Remote".into(), "http://203.0.113.5".into())
            .unwrap();
        assert!(!p.has_key);
        let err = mgr.set_key(&p.id, b"bearer").unwrap_err();
        assert_eq!(
            err.code,
            crate::ipc::error::IpcErrorCode::GatewayNotEncrypted
        );
        // No key was stored — the row is still key-less.
        assert!(mgr.get_row(&p.id).unwrap().api_key_ref.is_none());
    }

    #[test]
    fn set_key_allows_loopback_private_and_hostname_http_gateways() {
        // A key over http is allowed to any host the user controls (the traffic never
        // crosses the public internet), and to a hostname the gate cannot resolve
        // (the UI warns). Loopback, an RFC1918 LAN IP, and a plain hostname all
        // accept a key; only a PUBLIC IP LITERAL is refused (asserted above).
        for base_url in [
            "http://127.0.0.1:3000/api/v1",
            "http://192.168.1.10:3000/api/v1",
            "http://gateway.example/api/v1",
        ] {
            let (_dir, mgr, _db) = manager_with(MockKeychain::new());
            let p = mgr.add("GW".into(), base_url.into()).unwrap();
            let keyed = mgr.set_key(&p.id, b"bearer").unwrap();
            assert!(keyed.has_key, "a key must bind to {base_url}");
        }
    }

    #[test]
    fn add_rejects_a_non_http_scheme_before_writing_anything() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let err = mgr
            .add("Bad".into(), "ftp://example.com".into())
            .unwrap_err();
        assert_eq!(
            err.code,
            crate::ipc::error::IpcErrorCode::GatewayAddressInvalid
        );
        // Nothing was inserted.
        assert!(mgr.list().unwrap().is_empty());
    }

    #[test]
    fn delete_active_leaves_zero_active() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let a = mgr.add("A".into(), "https://a.example".into()).unwrap();
        assert!(a.is_active);
        mgr.delete(&a.id).unwrap();
        assert_eq!(count_active(&db), 0);
    }

    /// A minimal probe report with the given `probed_at`, for the save tests.
    fn sample_report(probed_at: &str) -> ProbeReport {
        ProbeReport {
            conforming: true,
            key_rejected: false,
            badge: dto::CapabilityBadge {
                storage: true,
                resumable_upload: false,
                batch_publish: false,
                record_sse: false,
                balance_sse: true,
                record_count: true,
                webhooks: false,
                looks_like_label309: true,
                engine_version: Some("0.1.0".into()),
                contract_version: Some("0.3.0".into()),
                overall: dto::ProbeVerdict::Pass,
            },
            checks: Vec::new(),
            probed_at: probed_at.to_string(),
        }
    }

    #[test]
    fn save_probe_if_current_preserves_active_and_key() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        let p = mgr.set_key(&p.id, b"k").unwrap();
        assert!(p.is_active && p.has_key);

        // Persist against the CURRENT fingerprint: it saves and touches nothing else.
        let current = provider_fingerprint(&mgr.get_row(&p.id).unwrap());
        let saved = mgr
            .save_probe_if_current(&p.id, &current, &sample_report("42"), None)
            .unwrap();
        assert!(saved, "a save against the current account persists");

        let reloaded = mgr.active().unwrap().unwrap();
        assert_eq!(reloaded.id, p.id);
        assert!(reloaded.is_active, "the save must not touch is_active");
        assert!(reloaded.has_key, "the save must not touch the key");
        assert_eq!(reloaded.probe.unwrap().probed_at, "42");
        assert_eq!(count_active(&db), 1);
    }

    #[test]
    fn what_was_found_with_one_key_is_not_said_of_another() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        mgr.set_key(&id, b"old").unwrap();
        let account = provider_fingerprint(&mgr.get_row(&id).unwrap());
        mgr.save_probe_if_current(&id, &account, &sample_report("1"), None)
            .unwrap();
        assert!(mgr.active().unwrap().unwrap().probe.is_some());
        assert!(mgr.set_key(&id, b"new").unwrap().probe.is_none());
    }

    #[test]
    fn a_replaced_key_that_the_keychain_keeps_is_removed_later() {
        let keychain = RefusingToDelete::default();
        let (_dir, db) = temp_db();
        let mgr = ProviderManager::new(db, Arc::new(keychain.clone()));
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        mgr.set_key(&id, b"one").unwrap();
        keychain.refuse(true);
        // Replaced, and then left behind at another gateway.
        mgr.set_key(&id, b"two").unwrap();
        mgr.update(&id, "A".into(), "https://b.example".into())
            .unwrap();
        assert!(!mgr.active().unwrap().unwrap().has_key);
        mgr.remove_unused_keys();
        assert_eq!(keychain.items.count(), 2);

        keychain.refuse(false);
        mgr.set_key(&id, b"three").unwrap();
        assert_eq!(keychain.items.count(), 1);
        let key = mgr.resolve_key(&mgr.get_row(&id).unwrap()).unwrap();
        assert_eq!(&*key.unwrap(), "three");
    }

    #[test]
    fn a_key_that_no_provider_could_be_given_is_removed() {
        let keychain = MockKeychain::new();
        let (_dir, mgr, db) = manager_with(keychain.clone());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        let conn = db.get().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER stuck BEFORE UPDATE ON provider
             BEGIN SELECT RAISE(ABORT, 'stuck'); END",
        )
        .unwrap();
        assert!(mgr.set_key(&id, b"key").is_err());
        assert_eq!(keychain.count(), 0);
    }

    /// A keychain that can be told not to delete anything.
    #[derive(Clone, Default)]
    struct RefusingToDelete {
        items: MockKeychain,
        refuses: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl RefusingToDelete {
        fn refuse(&self, refuses: bool) {
            self.refuses.store(refuses, Ordering::SeqCst);
        }
    }

    impl KeychainStore for RefusingToDelete {
        fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
            self.items.set_secret(service, user, secret)
        }

        fn get_secret(
            &self,
            service: &str,
            user: &str,
        ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
            self.items.get_secret(service, user)
        }

        fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
            if self.refuses.load(Ordering::SeqCst) {
                return Err(VaultError::KeychainUnavailable);
            }
            self.items.delete_credential(service, user)
        }
    }

    #[test]
    fn save_probe_if_current_drops_a_stale_probe() {
        // Two reprobes finishing out of order: the slower one probed the OLD account
        // (fingerprint F1). After a key rotation the row's account is F2, so the F1
        // save must be DROPPED (no probe persisted), while a save against the current
        // F2 persists.
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"k1").unwrap();
        // F1 — the account the slower reprobe ran against.
        let f1 = provider_fingerprint(&mgr.get_row(&p.id).unwrap());

        // The key rotates: a new locator ⇒ a new account fingerprint F2.
        mgr.set_key(&p.id, b"k2").unwrap();
        let f2 = provider_fingerprint(&mgr.get_row(&p.id).unwrap());
        assert_ne!(f1, f2, "a key rotation changes the account fingerprint");

        // The slower (stale) save against F1 is dropped — nothing is persisted.
        let saved_stale = mgr
            .save_probe_if_current(&p.id, &f1, &sample_report("1"), None)
            .unwrap();
        assert!(
            !saved_stale,
            "a save against a superseded account is dropped"
        );
        assert!(
            mgr.get_row(&p.id).unwrap().capabilities_json.is_none(),
            "the dropped stale save persisted no probe"
        );

        // A save against the current F2 persists.
        let saved_current = mgr
            .save_probe_if_current(&p.id, &f2, &sample_report("2"), None)
            .unwrap();
        assert!(saved_current, "a save against the current account persists");
        assert_eq!(
            mgr.get_row(&p.id)
                .unwrap()
                .capabilities_json
                .and_then(|s| serde_json::from_str::<ProbeReport>(&s).ok())
                .map(|r| r.probed_at),
            Some("2".to_string()),
            "the current save's probe is the one persisted"
        );
    }

    #[test]
    fn a_change_of_a_provider_that_was_edited_meanwhile_undoes_nothing() {
        let (_dir, mgr, db) = manager_with(MockKeychain::new());
        let id = mgr.add("A".into(), "https://a.example".into()).unwrap().id;
        let known = mgr.get_row(&id).unwrap();
        mgr.update(&id, "B".into(), "https://b.example".into())
            .unwrap();
        let edited = mgr.get_row(&id).unwrap();

        let conn = db.get().unwrap();
        assert!(!providers::save_probe(&conn, &known, "{}", Some("{}")).unwrap());
        assert!(!db
            .with_tx(|tx| {
                let key = KeyInUse {
                    name: "key",
                    account: "account",
                };
                providers::set_key(tx, &known, Some(key))
            })
            .unwrap());
        assert!(providers::unused_keys(&conn).unwrap().is_empty());
        assert!(!providers::set_address(&conn, &known, "C", "https://c.example").unwrap());
        assert_eq!(mgr.get_row(&id).unwrap(), edited);
    }

    #[test]
    fn unknown_id_is_a_clear_error() {
        let (_dir, mgr, _db) = manager_with(MockKeychain::new());
        let err = mgr.set_active("not-a-real-id").unwrap_err();
        assert_eq!(err.code, crate::ipc::error::IpcErrorCode::NoActiveProvider);
    }

    /// A `KeychainStore` forwarding to a shared `Arc<MockKeychain>`, so a test can
    /// hand the store to the manager AND independently inspect/clear it — used to
    /// prove the key cache serves from memory after the first keychain read.
    struct SharedMock(std::sync::Arc<MockKeychain>);

    impl KeychainStore for SharedMock {
        fn set_secret(
            &self,
            service: &str,
            user: &str,
            secret: &[u8],
        ) -> Result<(), crate::vault::errors::VaultError> {
            self.0.set_secret(service, user, secret)
        }
        fn get_secret(
            &self,
            service: &str,
            user: &str,
        ) -> Result<Option<Zeroizing<Vec<u8>>>, crate::vault::errors::VaultError> {
            self.0.get_secret(service, user)
        }
        fn delete_credential(
            &self,
            service: &str,
            user: &str,
        ) -> Result<(), crate::vault::errors::VaultError> {
            self.0.delete_credential(service, user)
        }
    }

    #[test]
    fn resolve_key_caches_after_the_first_keychain_read() {
        // After the first resolve populates the in-memory cache, clearing the
        // keychain entry out-of-band must NOT change what resolve_key returns —
        // proving the second read is served from memory, not the keychain.
        let (_dir, db) = temp_db();
        let kc = std::sync::Arc::new(MockKeychain::new());
        let mgr = ProviderManager::new(db, Arc::new(SharedMock(std::sync::Arc::clone(&kc))));
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"bearer-1").unwrap();
        let row = mgr.get_row(&p.id).unwrap();
        let locator = row.api_key_ref.clone().unwrap();

        // First resolve reads the keychain and caches.
        assert_eq!(
            mgr.resolve_key(&row)
                .unwrap()
                .as_ref()
                .map(|k| k.to_string()),
            Some("bearer-1".to_string())
        );
        // Out-of-band, wipe the keychain entry. A non-caching resolve would now
        // return None; the cache still serves the key.
        kc.delete_credential(KC_SERVICE_PROVIDER, &locator).unwrap();
        assert_eq!(
            mgr.resolve_key(&row)
                .unwrap()
                .as_ref()
                .map(|k| k.to_string()),
            Some("bearer-1".to_string()),
            "the second resolve is served from the in-memory cache"
        );
    }

    #[test]
    fn rotating_the_key_invalidates_the_old_cache_entry_and_serves_the_new_key() {
        // A rotation mints a NEW locator (so the new row is a cache miss the next
        // read populates) and purges the OLD locator's cached entry. The cache can
        // never serve a superseded key.
        let (_dir, db) = temp_db();
        let kc = std::sync::Arc::new(MockKeychain::new());
        let mgr = ProviderManager::new(db, Arc::new(SharedMock(std::sync::Arc::clone(&kc))));
        let p = mgr.add("A".into(), "https://a.example".into()).unwrap();
        mgr.set_key(&p.id, b"bearer-1").unwrap();
        let row1 = mgr.get_row(&p.id).unwrap();
        let old_locator = row1.api_key_ref.clone().unwrap();
        // Cache the first key.
        assert_eq!(
            mgr.resolve_key(&row1)
                .unwrap()
                .as_ref()
                .map(|k| k.to_string()),
            Some("bearer-1".to_string())
        );

        // Rotate: a new locator, a new key.
        mgr.set_key(&p.id, b"bearer-2").unwrap();
        let row2 = mgr.get_row(&p.id).unwrap();
        assert_ne!(
            row2.api_key_ref.as_deref(),
            Some(old_locator.as_str()),
            "a rotation mints a fresh locator"
        );
        // The new row resolves the new key (a fresh miss → keychain → cache).
        assert_eq!(
            mgr.resolve_key(&row2)
                .unwrap()
                .as_ref()
                .map(|k| k.to_string()),
            Some("bearer-2".to_string())
        );
        // The OLD locator's cache entry was purged on rotation: a stale row that
        // still names the old locator now resolves to None (the keychain deleted it
        // and the cache no longer holds it), never the superseded "bearer-1".
        assert!(
            mgr.resolve_key(&row1).unwrap().is_none(),
            "the old locator must not still resolve a cached superseded key"
        );
    }
}
