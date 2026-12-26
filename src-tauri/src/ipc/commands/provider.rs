//! Provider commands: list / select, key management (write-only), the
//! conformance probe, and the balance read + SSE stream.
//!
//! Every blocking gateway call (the balance read, the probe HTTP) runs on the
//! worker pool, never the UI thread. The API key is write-only: `set_provider_key`
//! / `clear_provider_key` exist, but NO command returns key bytes — the only
//! key signal in a `ProviderDto` is the boolean `has_key`. The balance SSE reader
//! is a dedicated long-lived task (not a pool permit), torn down on lock / switch
//! / clear / delete.

use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::clock::now_unix;
use crate::ipc::commands::with_state;
use crate::ipc::enforce::confirm_sensitive;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::{ProviderProbeChanged, PublicationsChanged};
use crate::native_i18n::SensitiveActionKind;
use crate::provider::dto::{AddProviderInput, BalanceSnapshot, ProbeReport, ProviderDto};
use crate::provider::probe::{self, HttpProbeFetcher, KeyedClient};
use crate::secret::SecretInput;
use crate::state::AppState;
use crate::worker::CancellationToken;

/// List every provider, newest first.
#[tauri::command]
pub async fn list_providers(app: AppHandle) -> Result<Vec<ProviderDto>, IpcError> {
    with_state(&app, move |_, state| state.provider_manager().list()).await
}

/// Add a provider (always key-less); auto-activates the first provider. The key
/// is set separately via `set_provider_key` (native-confirmation-gated) — add
/// carries no key, so it can never be a second key-write path that skips that
/// confirmation.
#[tauri::command]
pub async fn add_provider(
    app: AppHandle,
    input: AddProviderInput,
) -> Result<ProviderDto, IpcError> {
    with_state(&app, move |app, state| {
        let dto = state.provider_manager().add(input.label, input.base_url)?;
        // Adding the FIRST provider auto-activates it; with background sync default-on
        // that makes it the authoritative sync target, but `add` is otherwise the only
        // active-provider transition that did not converge the engine — so a fresh
        // install would not sync until the next lifecycle action or a restart.
        // Reconcile reads the authoritative state: it starts the engine on a
        // first-add-while-enabled and no-ops on every later add (a non-activating 2nd
        // provider changes nothing), so it needs no `is_active` branch here.
        state.reconcile_sync(app);
        // Whether there is a gateway at that address is better known at once.
        spawn_reprobe(app, dto.id.clone());
        Ok(dto)
    })
    .await
}

/// Update a provider's label and base URL. The key is set or rotated only via
/// `set_provider_key`, never here. At another origin the stored key is removed (see
/// [`ProviderManager::update`](crate::provider::ProviderManager::update)), and the user
/// enters one for the new gateway from the row.
///
/// A new base URL also starts a conformance probe in the background, since the last
/// report is about the old gateway.
#[tauri::command]
pub async fn update_provider(
    app: AppHandle,
    id: String,
    input: AddProviderInput,
) -> Result<ProviderDto, IpcError> {
    with_state(&app, move |app, state| {
        let updated = state.update_provider(&id, input.label, input.base_url)?;
        let dto = updated.provider;
        if updated.address_changed {
            state.reconcile_sync(app);
            // The balance stream and the trackers keep the address and the key they
            // began with.
            if dto.is_active {
                state.reconcile_balance_stream(app);
                state.kick_balance_read(app);
            }
            state.stop_lifecycle_trackers_for_provider(&id);
            state.reconcile_lifecycle_trackers(app);
            spawn_reprobe(app, id);
        }
        announce_publications(app);
        Ok(dto)
    })
    .await
}

/// What the user is told of a publication that waits for them says which gateway and which
/// account it goes on with.
fn announce_publications(app: &AppHandle) {
    let _ = PublicationsChanged {}.emit(app);
}

/// Delete a provider: its keychain key and the row (cascading its sync cursor and
/// nulling Sent rows). Tears down the balance stream if it belonged to this
/// provider. Native-confirmation-gated (destroys saved config + key) but NOT
/// vault-gated: the gateway key is independent of the identity seeds, so this
/// proceeds after the native confirm regardless of lock state.
#[tauri::command]
pub async fn delete_provider(app: AppHandle, id: String) -> Result<(), IpcError> {
    let gateway = id.clone();
    let owes_an_answer =
        with_state(&app, move |_, state| state.gateway_owes_an_answer(&gateway)).await?;
    let action = if owes_an_answer {
        SensitiveActionKind::RemoveUnansweredProvider
    } else {
        SensitiveActionKind::RemoveProvider
    };
    confirm_sensitive(&app, action).await?;

    with_state(&app, move |app, state| {
        // Apply the confirmed delete: the fallible keychain+row delete first, then the
        // per-provider runtime convergence (engine + balance stream). A failed delete
        // short-circuits and leaves the engine and stream running for the still-present
        // provider.
        state.apply_provider_delete(app, &id)?;
        announce_publications(app);
        Ok(())
    })
    .await
}

/// Make a provider the sole active one. Converges the balance stream onto the newly
/// active provider (or tears the old one down if the new provider is key-less / the
/// session is locked).
#[tauri::command]
pub async fn set_active_provider(app: AppHandle, id: String) -> Result<ProviderDto, IpcError> {
    with_state(&app, move |app, state| {
        let dto = state.provider_manager().set_active(&id)?;
        state.reconcile_balance_stream(app);
        // The sync engine rebinds to the new active provider (the global mirror is
        // shared, so no data is wiped). Reconcile reads the authoritative active
        // provider and converges the engine; it runs while locked, so this is
        // independent of the unlock state.
        state.reconcile_sync(app);
        Ok(dto)
    })
    .await
}

/// Store (set or rotate) a provider's API key in the OS keychain.
///
/// Native-confirmation-gated, but NOT vault-gated: the gateway API key is a
/// lower-sensitivity credential stored raw in the OS keychain, independent of the
/// identity seeds, so writing it does not require an unlocked vault — the native
/// confirmation is the guard. The key arrives as a [`SecretInput`] and is never
/// returned. On success it also fires a background conformance re-probe (the key
/// change can flip the balance-auth verdict), so the persisted report stays current
/// without a manual "Check".
#[tauri::command]
pub async fn set_provider_key(
    app: AppHandle,
    id: String,
    key: SecretInput,
) -> Result<ProviderDto, IpcError> {
    confirm_sensitive(&app, SensitiveActionKind::SaveGatewayKey).await?;

    with_state(&app, move |app, state| {
        // Routed through AppState so the key rotation is REFUSED while a publication
        // needs the account as it is (another one would not recognise its record and
        // would charge for it again), and none begins meanwhile.
        state.keychain().ask_again();
        let dto = state.set_provider_key(&id, key.expose().as_bytes())?;
        // If this is the active provider and the session is unlocked, converge the
        // balance stream now that a key exists (converge reads the active provider and
        // (re)starts its stream).
        if dto.is_active {
            state.reconcile_balance_stream(app);
            // Wake the sync engine so the next cycle picks up the new auth context
            // (anonymous → authenticated). The engine resolves the key fresh each
            // cycle, so no restart is needed — only a nudge to refresh now.
            state.trigger_sync();
        }
        // Stop this provider's LIVE trackers FIRST: a running tracker holds a copy of
        // the OLD key, so a rotation must tear them down before the reconcile restarts
        // them with the freshly resolved key — no tracker may keep authenticating with
        // a superseded key. The reconcile below then (re)starts the still-non-terminal
        // rows on the new key.
        state.stop_lifecycle_trackers_for_provider(&id);
        // A lifecycle tracker for a row on THIS provider could not start while the
        // provider had no key (the SSE stream needs the account bearer). Now that a key
        // exists (or was rotated), reconcile so any pending non-terminal row on this
        // provider starts its tracker (and the tx-hash poll re-fires). Keyed off each
        // row's own `provider_id`, so this is correct whether or not the keyed provider
        // is the active one; idempotent for rows that already have a tracker.
        state.reconcile_lifecycle_trackers(app);
        // A key change can flip the balance-auth verdict (rejected → valid or vice
        // versa), so re-run the conformance probe so the persisted `ProbeReport` (and the
        // `key_rejected` flag) reflect the new key without a manual "Check" click; the
        // `ProviderProbeChanged` event drives the store refresh.
        spawn_reprobe(app, id.clone());
        announce_publications(app);
        Ok(dto)
    })
    .await
}

/// Clear a provider's stored key (removing the keychain entry and nulling the
/// reference). Native-confirmation-gated, but NOT vault-gated: the gateway key is
/// independent of the identity seeds, so removal proceeds after the native confirm
/// regardless of lock state. Tears down the balance stream if it belonged to this
/// provider (no key ⇒ no balance).
#[tauri::command]
pub async fn clear_provider_key(app: AppHandle, id: String) -> Result<ProviderDto, IpcError> {
    confirm_sensitive(&app, SensitiveActionKind::RemoveGatewayKey).await?;

    with_state(&app, move |app, state| {
        // Refused while a publication needs the gateway as it is.
        let result = state.clear_provider_key(&id);
        // On a SUCCESSFUL clear, stop this provider's live trackers: each holds a copy
        // of the now-removed key, and the provider can no longer authenticate, so they
        // must be torn down rather than left reading with a stale bearer. (A refused /
        // failed clear leaves the key in place, so the trackers stay.) The reconcile is
        // not run here — a key-less provider's `spawn_tracker_for` resolves no key, so
        // there is nothing to restart until a key is set again.
        if result.is_ok() {
            state.stop_lifecycle_trackers_for_provider(&id);
            // What was found out with the key is forgotten; look again without it.
            spawn_reprobe(app, id.clone());
            announce_publications(app);
        }
        // Without a key the balance of the active gateway is not followed any more.
        state.reconcile_balance_stream(app);
        // Wake the sync engine so the next cycle pages anonymously now that the key is
        // gone (the engine resolves the key fresh each cycle; no restart needed).
        if state
            .sync_engine_target()
            .is_some_and(|target| target.provider_id == id)
        {
            state.trigger_sync();
        }
        result
    })
    .await
}

/// Run the SAFE conformance probe against a provider, persist the result, and
/// emit a [`ProviderProbeChanged`] event. Runs the blocking HTTP on the worker
/// pool.
#[tauri::command]
pub async fn probe_provider(app: AppHandle, id: String) -> Result<ProbeReport, IpcError> {
    with_state(&app, |_, state| {
        state.keychain().ask_again();
        Ok(())
    })
    .await?;
    probe_provider_inner(app, id).await
}

/// The reusable probe core both the `probe_provider` command and the auto-reprobe
/// (`spawn_reprobe`, fired on a key/base-URL change) drive through ONE path: run the
/// blocking probe on the worker pool, persist the result, and emit
/// [`ProviderProbeChanged`] so the UI's badge updates live.
async fn probe_provider_inner(app: AppHandle, id: String) -> Result<ProbeReport, IpcError> {
    let probe_app = app.clone();
    let provider_id = id.clone();
    let unlock_generation = app.state::<AppState>().unlock_generation();

    // The whole probe (client build + key resolve + the GETs) is blocking; run it
    // on the worker pool. The closure captures the `'static` AppHandle and reaches
    // the managed state through it (the same pattern the vault commands use), so it
    // never borrows the request-scoped `State`. It returns the report, the parsed
    // health snapshot for persistence, and the account fingerprint it probed.
    let worker = app.state::<AppState>().worker().clone();
    let (report, health, probed_fingerprint) = worker
        .run(CancellationToken::new(), move |_ctx| {
            let state = probe_app.state::<AppState>();
            run_probe_blocking(&state, unlock_generation, &provider_id)
        })
        .await
        .map_err(|_| IpcError::internal())??;

    // Persist ONLY if the live row still targets
    // the account this probe ran against — so two quick reprobes that finish out of
    // order (the slower one having probed the OLDER account) cannot persist a stale
    // report over a fresher one. A dropped stale save also skips the
    // `ProviderProbeChanged` emit (it would push a stale badge); the command still
    // returns the report it computed to its direct caller (the manual "Check" path).
    let (probed_id, probed) = (id.clone(), report.clone());
    let saved = with_state(&app, move |app, state| {
        let saved = state.provider_manager().save_probe_if_current(
            &probed_id,
            &probed_fingerprint,
            &probed,
            health.as_ref(),
        )?;
        // The gateway may have said for the first time which chain it serves, and with
        // that which records are shown.
        state.announce_records(app, false);
        Ok(saved)
    })
    .await?;
    if saved {
        let _ = ProviderProbeChanged {
            provider_id: id,
            report: report.clone(),
        }
        .emit(&app);
    }
    Ok(report)
}

/// Fire a background conformance re-probe for `id` after a change that can flip a
/// probe verdict (a key set, or a base-URL edit). Spawned so it never blocks the
/// triggering command; the persisted report + the `ProviderProbeChanged` event then
/// refresh the UI without a manual "Check" click. Overlapping reprobes are safe even
/// when they finish out of order: each save is gated on the probed account still
/// matching the live row (`save_probe_if_current`), so a slower reprobe that probed a
/// now-superseded account is dropped rather than clobbering the fresher result.
pub(super) fn spawn_reprobe(app: &AppHandle, id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = probe_provider_inner(app, id).await;
    });
}

/// Read a provider's balance once. Unlock-required (the read uses the keychain
/// key). Runs the blocking SDK call on the worker pool.
#[tauri::command]
pub async fn get_balance(app: AppHandle, id: String) -> Result<BalanceSnapshot, IpcError> {
    let read_app = app.clone();
    let unlock_generation = app.state::<AppState>().unlock_generation();

    let worker = app.state::<AppState>().worker().clone();
    let (account, balance) = worker
        .run(CancellationToken::new(), move |_ctx| {
            let state = read_app.state::<AppState>();
            let row = state.provider_manager().get_row(&id)?;
            let (client, has_key) = state.keyed_client(unlock_generation, &row)?;
            if !has_key {
                return Err(IpcError::new(
                    IpcErrorCode::NoActiveProvider,
                    "This provider has no key; a balance read needs one.",
                ));
            }
            // An answer that comes after a lock is told to nobody.
            let answer = state.while_open_since(unlock_generation, || {
                crate::provider::client::fetch_balance(&client)
            });
            let balance = answer.ok_or_else(IpcError::locked)??;
            Ok((crate::provider::account_of(&row), balance))
        })
        .await
        .map_err(|_| IpcError::internal())??;

    Ok(BalanceSnapshot {
        account,
        balance_usd_micros: balance.balance_usd_micros,
        fetched_at: now_unix().to_string(),
    })
}

// --- helpers ---------------------------------------------------------------

/// Run the conformance probe synchronously (inside a pool job): build the client,
/// resolve the key presence, drive the SAFE GETs, and roll up the report. Returns
/// the report, the parsed health snapshot (when `/health` reached and parsed), and
/// the account fingerprint of the row it actually probed, so the caller persists the
/// report to `capabilities_json` and the health to `health_json` ONLY if that
/// fingerprint still matches the live row (dropping an out-of-order reprobe that
/// probed a now-superseded account).
///
/// While the vault is locked nothing takes the key, so the gateway is looked at as somebody
/// without one sees it.
fn run_probe_blocking(
    state: &AppState,
    unlock_generation: u64,
    provider_id: &str,
) -> Result<
    (
        ProbeReport,
        Option<crate::provider::dto::HealthSnapshot>,
        String,
    ),
    IpcError,
> {
    let row = state.provider_manager().get_row(provider_id)?;
    let base_url = row.base_url.clone();
    // The fingerprint of the account this probe runs against, snapshotted from the
    // SAME row the client is built from, so a slower reprobe cannot clobber a fresher
    // one persisted after a key rotation / base-URL change.
    let probed_fingerprint = crate::provider::provider_fingerprint(&row);
    let keyed = match state.keyed_client(unlock_generation, &row) {
        Ok((client, has_key)) => has_key.then_some(client),
        Err(refused) if refused.code == IpcErrorCode::Locked => None,
        Err(err) => return Err(err),
    };
    let has_key = keyed.is_some();
    let keyless = crate::provider::client::build_client(&base_url, None)?;
    let is_allowed = || state.is_open_since(unlock_generation);
    let keyed = keyed.as_ref().map(|client| KeyedClient {
        client,
        is_allowed: &is_allowed,
    });
    let fetcher = HttpProbeFetcher::new(&base_url, &keyless, keyed);
    let probed_at = now_unix();
    let (report, health) = probe::run_probe(&fetcher, &base_url, has_key, probed_at);
    Ok((report, health, probed_fingerprint))
}
