//! What the user, and the app by itself, can do with publications.
//!
//! A gateway that a publication is running on, or is being asked about, stays as it is:
//! its settings are changed under the same lock that a publication begins under
//! ([`AppState::while_gateways_stay`]).

use std::path::PathBuf;
use std::sync::Arc;

use cardanowall::merkle::merkle_root;
use rusqlite::TransactionBehavior;
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

pub(crate) use super::errors::cancelled;
use super::errors::{
    account_changed, already_under_way, network_changed, no_key, passphrase_required,
    price_changed, quote_rejected, sealed_copy_lost,
};
use super::gate::GatedClient;
use super::offers::{Offer, OfferedPart};
use super::overview;
use super::plan::{Content, PartPlan};
use super::price::{Price, PricedShape};
use super::progress::Reporter;
use super::run::{self, Job};
use super::running::RunningPublish;
use super::work::Work;
use crate::clock::now_unix;
use crate::db::models::{Provider, SentRow};
use crate::db::publications::{self, Inserted, NewPart, Publication, Wish};
use crate::db::sent;
use crate::files::FileHashes;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::{PublicationAnswered, PublicationsChanged, PublishProgressChanged};
use crate::provider::{account_of, is_at_address_of, network_of, provider_fingerprint};
use crate::secret::SecretInput;
use crate::state::AppState;

/// A record the user would like to publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRecord {
    pub plan: PartPlan,
    /// What its price is asked for.
    pub shape: PricedShape,
    /// The leaves of its Merkle batch.
    pub leaves: Vec<[u8; 32]>,
}

/// Ask the active gateway what `records` cost, published by the identity with the signing key
/// `author` (hex). `account` is that of the gateway the user is shown, as [`account_of`] says
/// it.
///
/// # Errors
///
/// - [`NoActiveProvider`](IpcErrorCode::NoActiveProvider): there is no gateway, or no key
///   for it;
/// - [`AccountChanged`](IpcErrorCode::AccountChanged): the active gateway is another one;
/// - [`InvalidParams`](IpcErrorCode::InvalidParams): there is no record;
/// - whatever the gateway refuses it for, or why it did not answer.
pub fn offer(
    state: &AppState,
    author: String,
    account: &str,
    records: Vec<NewRecord>,
) -> Result<Offer, IpcError> {
    if records.is_empty() {
        return Err(IpcError::new(
            IpcErrorCode::InvalidParams,
            "There is nothing to publish.",
        ));
    }
    // Before anything else: whatever changes from here on makes the offer void.
    let unlock_generation = state.unlock_generation();
    let manager = state.provider_manager();
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    let gateway = crate::db::providers::active(&conn)
        .map_err(|_| IpcError::internal())?
        .ok_or_else(|| {
            IpcError::new(
                IpcErrorCode::NoActiveProvider,
                "No active provider is configured.",
            )
        })?;
    // Not kept while the gateway is waited for.
    drop(conn);
    if account_of(&gateway) != account {
        return Err(account_changed());
    }
    let (client, has_key) = state.keyed_client(unlock_generation, &gateway)?;
    if !has_key {
        return Err(no_key());
    }
    let network = manager.learn_network(&gateway)?;
    let offered_at = now_unix();
    let account = provider_fingerprint(&gateway);
    let parts = records
        .into_iter()
        .map(|record| {
            Ok(OfferedPart {
                what: record.plan.what(network, root_of(&record.leaves)?),
                plan: record.plan,
                price: Price::ask(&client, record.shape, &account, now_unix())?,
                leaves: record.leaves,
            })
        })
        .collect::<Result<Vec<_>, IpcError>>()?;
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    let whats = parts.iter().map(|part| part.what.as_str());
    let published_before =
        publications::published_before(&conn, whats).map_err(|_| IpcError::internal())?;
    Ok(Offer {
        author,
        provider_fingerprint: account,
        provider_id: gateway.id,
        provider_label: gateway.label,
        network,
        unlock_generation,
        offered_at,
        parts,
        published_before,
    })
}

/// The root of a Merkle batch, if there is one.
fn root_of(leaves: &[[u8; 32]]) -> Result<Option<[u8; 32]>, IpcError> {
    (!leaves.is_empty())
        .then(|| merkle_root(leaves).map_err(|_| IpcError::internal()))
        .transpose()
}

/// Take up an offer the user has confirmed: write the publication down under `id`, and
/// have it running.
///
/// # Errors
///
/// - [`QuoteRejected`](IpcErrorCode::QuoteRejected): the offer is gone, or the gateway,
///   its key or the vault are other ones by now, or the same was published since, so that
///   it takes a new offer;
/// - [`PassphraseRequired`](IpcErrorCode::PassphraseRequired) and
///   [`InvalidParams`](IpcErrorCode::InvalidParams): the passphrase and what is to be
///   sealed do not go together;
/// - [`AlreadyUnderWay`](IpcErrorCode::AlreadyUnderWay): the same is being published;
/// - [`BeingReplaced`](IpcErrorCode::BeingReplaced): the app is, by a newer version.
pub fn begin(
    state: &AppState,
    id: &str,
    offer_id: &str,
    draft_id: Option<String>,
    has_passphrase: bool,
) -> Result<RunningPublish, IpcError> {
    let offer = state
        .offers()
        .take(offer_id, now_unix())
        .ok_or_else(quote_rejected)?;
    let takes_passphrase = offer
        .parts
        .iter()
        .any(|part| part.plan.content == Content::Passphrase);
    match (takes_passphrase, has_passphrase) {
        (true, false) => return Err(passphrase_required()),
        (false, true) => {
            return Err(IpcError::new(
                IpcErrorCode::InvalidParams,
                "Nothing of this is sealed with a passphrase.",
            ));
        }
        _ => {}
    }
    let parts = new_parts(&offer)?;
    let publication = Publication {
        id: id.to_string(),
        draft_id,
        author: offer.author.clone(),
        provider_id: offer.provider_id.clone(),
        provider_fingerprint: offer.provider_fingerprint.clone(),
        network: offer.network,
        budget_usd_micros: offer.at_most_usd_micros()?,
        wish: Wish::Publish,
        stopped_by: None,
        created_at: now_unix(),
    };
    state.while_gateways_stay(|| {
        state.refuse_if_quiet()?;
        let mut conn = state.db().get().map_err(|_| IpcError::internal())?;
        let gateway = crate::db::providers::active(&conn).map_err(|_| IpcError::internal())?;
        // Taken before a lock and an unlock, or on another account: the user has to see
        // what it costs now.
        if !gateway.is_some_and(|gateway| is_good_for(&offer, &gateway))
            || state.unlock_generation() != offer.unlock_generation
        {
            return Err(quote_rejected());
        }
        let running = state.publishes().begin(id, || {
            let known = offer.published_before.as_ref();
            let known = known.map(|before| before.id.as_str());
            let inserted = publications::insert(&mut conn, &publication, &parts, known);
            match inserted.map_err(|_| IpcError::internal())? {
                Inserted::Yes => Ok(()),
                Inserted::UnderWay => Err(already_under_way()),
                Inserted::PublishedBefore => Err(quote_rejected()),
            }
        })?;
        running.ok_or_else(already_under_way)
    })
}

/// The parts of an offer as they are written down.
fn new_parts(offer: &Offer) -> Result<Vec<NewPart>, IpcError> {
    offer
        .parts
        .iter()
        .map(
            |OfferedPart {
                 plan,
                 price,
                 what,
                 leaves,
             }| {
                Ok(NewPart {
                    what: what.clone(),
                    plan_json: plan.to_json()?,
                    price_json: price.to_json()?,
                    merkle_leaves: (!leaves.is_empty()).then(|| leaves.concat()),
                    files: u32::try_from(plan.file_count()).map_err(|_| IpcError::internal())?,
                })
            },
        )
        .collect()
}

/// Whether `gateway` is still what the offer was made by.
fn is_good_for(offer: &Offer, gateway: &Provider) -> bool {
    gateway.id == offer.provider_id
        && provider_fingerprint(gateway) == offer.provider_fingerprint
        && network_of(gateway) == Some(offer.network)
}

/// What the user was shown of a publication that waits, and agrees to by continuing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreed {
    pub price_usd_micros: u64,
    /// As [`account_of`] says it.
    pub account: String,
    /// What the publication waits for.
    pub reason: Option<IpcErrorCode>,
}

/// Continue a publication that waits.
///
/// # Errors
///
/// - [`AlreadyUnderWay`](IpcErrorCode::AlreadyUnderWay): it is running, or the gateway is
///   being asked about it;
/// - [`Cancelled`](IpcErrorCode::Cancelled): it is not there any more;
/// - [`AccountChanged`](IpcErrorCode::AccountChanged): its gateway has another key or
///   address by now;
/// - [`SealedCopyLost`](IpcErrorCode::SealedCopyLost): a file has to be stored anew, and
///   the user was not told that;
/// - [`PriceChanged`](IpcErrorCode::PriceChanged): it does not cost that;
/// - [`BeingReplaced`](IpcErrorCode::BeingReplaced): the app is, by a newer version.
pub fn go_on(state: &AppState, id: &str, agreed: &Agreed) -> Result<RunningPublish, IpcError> {
    state.while_gateways_stay(|| {
        state.refuse_if_quiet()?;
        let internal = |_| IpcError::internal();
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let running = state.publishes().begin(id, || {
            let publication = publications::get(&conn, id)
                .map_err(internal)?
                .filter(|publication| publication.wish != Wish::GiveUp)
                .ok_or_else(cancelled)?;
            let gateway = crate::db::providers::get(&conn, &publication.provider_id)
                .map_err(internal)?
                .filter(|gateway| account_of(gateway) == agreed.account)
                .ok_or_else(account_changed)?;
            // What was sent of that file may be paid for, and is paid for again.
            let is_copy_lost = |reason: &str| reason == IpcErrorCode::SealedCopyLost.as_str();
            if publication.stopped_by.as_deref().is_some_and(is_copy_lost)
                && agreed.reason != Some(IpcErrorCode::SealedCopyLost)
            {
                return Err(sealed_copy_lost());
            }
            let overview = overview::of(&conn, &publication)?;
            if overview.price_usd_micros != agreed.price_usd_micros {
                return Err(price_changed());
            }
            let fingerprint = provider_fingerprint(&gateway);
            publications::go_on(&conn, id, &fingerprint, overview.budget_usd_micros())
                .map_err(internal)?;
            Ok(())
        })?;
        running.ok_or_else(already_under_way)
    })
}

/// Publish everything of a publication that is not published yet, and return its records.
/// This can take hours. `is_new` is whether the user has confirmed it just now.
///
/// # Errors
///
/// Returns why it went no further.
pub fn publish<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    running: RunningPublish,
    passphrase: Option<&SecretInput>,
    is_new: bool,
) -> Result<Vec<SentRow>, IpcError> {
    let unlock_generation = state.unlock_generation();
    let work = |job: &Job<'_>| job.run(passphrase, is_new);
    let done = with_job(app, state, &running, unlock_generation, work).unwrap_or_else(|error| {
        leave(state, running.id(), &error, is_new);
        Err(error)
    });
    let id = running.id().to_string();
    // Whoever hears of the change finds it no longer running.
    drop(running);
    let _ = PublicationsChanged {}.emit(app);
    let is_cancelled = matches!(&done, Err(error) if error.code == IpcErrorCode::Cancelled);
    // It can have run for hours. One that is not there any more has failed before anything
    // of it was sent.
    if done.is_err() && !is_cancelled && !matches!(wait_of(state, &id), Some(Wait::ForGateway)) {
        crate::notify::publication_stopped(app, state, &id);
    }
    done.and_then(|()| records(state, &id))
}

/// Take on where files of a publication that waits are on this device, among those that the
/// user has chosen. A file is known by what is in it, whatever it is called now. Returns how
/// many of the publication were found.
///
/// # Errors
///
/// - [`AlreadyUnderWay`](IpcErrorCode::AlreadyUnderWay): it is running;
/// - [`Cancelled`](IpcErrorCode::Cancelled): it is not there any more.
pub fn place_files(
    state: &AppState,
    id: &str,
    chosen: &[(PathBuf, FileHashes)],
) -> Result<u32, IpcError> {
    let internal = |_| IpcError::internal();
    let mut conn = state.db().get().map_err(|_| IpcError::internal())?;
    let place = || {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate);
        let tx = tx.map_err(internal)?;
        let publication = publications::get(&tx, id)
            .map_err(internal)?
            .filter(|publication| publication.wish != Wish::GiveUp)
            .ok_or_else(cancelled)?;
        let mut placed = 0;
        for mut work in Work::load(&tx, id)? {
            for file in &mut work.plan.files {
                if let Some((path, _)) = chosen.iter().find(|(_, content)| file.is(content)) {
                    file.path.clone_from(path);
                    placed += 1;
                }
            }
            let plan_json = work.plan.to_json()?;
            publications::set_plan(&tx, id, work.part.position, &plan_json).map_err(internal)?;
        }
        // Whether that was all of them is seen when it goes on.
        let waits_for_files = |reason: &str| {
            [IpcErrorCode::FileUnavailable, IpcErrorCode::FileChanged]
                .iter()
                .any(|code| code.as_str() == reason)
        };
        if placed > 0
            && publication
                .stopped_by
                .as_deref()
                .is_some_and(waits_for_files)
        {
            publications::stop(&tx, id, None).map_err(internal)?;
        }
        tx.commit().map_err(internal)?;
        Ok(placed)
    };
    let placed = state.publishes().unless_running(id, place);
    placed.ok_or_else(already_under_way)?
}

/// What a publication that does not run waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    /// The answer of its gateway, which the app asks for by itself.
    ForGateway,
    ForUser,
}

/// `None` when it is not there any more, or cannot be read.
fn wait_of(state: &AppState, id: &str) -> Option<Wait> {
    let conn = state.db().get().ok()?;
    publications::get(&conn, id).ok()??;
    let asking = publications::asking(&conn).ok()?;
    Some(if asking.iter().any(|one| one == id) {
        Wait::ForGateway
    } else {
        Wait::ForUser
    })
}

/// The records of a publication that are in Sent, in its order.
fn records(state: &AppState, id: &str) -> Result<Vec<SentRow>, IpcError> {
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    sent::of_publication(&conn, id).map_err(|_| IpcError::internal())
}

/// How a publication ended: its records in Sent, in its order, or `None` while it has not
/// ended.
///
/// # Errors
///
/// An internal error when that cannot be read. Nobody knows then whether it has ended.
pub fn outcome(state: &AppState, id: &str) -> Result<Option<Vec<SentRow>>, IpcError> {
    let mut conn = state.db().get().map_err(|_| IpcError::internal())?;
    let mut read = || {
        // Both at one moment: the last record comes to Sent as the publication goes.
        let tx = conn.transaction()?;
        match publications::get(&tx, id)? {
            Some(_) => Ok(None),
            None => sent::of_publication(&tx, id).map(Some),
        }
    };
    read().map_err(|_: rusqlite::Error| IpcError::internal())
}

/// Leave a publication as it is to be found after `error`, when its gateway could not be
/// spoken to. The gateway forgets the uploads by itself.
fn leave(state: &AppState, id: &str, error: &IpcError, is_new: bool) {
    if let Ok(conn) = state.db().get() {
        run::settle(&conn, state.quarantine(), id, error, is_new);
    }
}

/// Do `work` with the publication, or return why its gateway cannot be spoken to. That is
/// also when the vault was locked after `unlock_generation`: the key of the gateway is not
/// taken out for somebody who has left.
fn with_job<R: Runtime, T>(
    app: &AppHandle<R>,
    state: &AppState,
    running: &RunningPublish,
    unlock_generation: u64,
    work: impl FnOnce(&Job<'_>) -> T,
) -> Result<T, IpcError> {
    let publication = {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        publications::get(&conn, running.id())
            .map_err(|_| IpcError::internal())?
            .ok_or_else(cancelled)?
    };
    let manager = state.provider_manager();
    let gateway = manager.get_row(&publication.provider_id)?;
    let is_on_its_account = provider_fingerprint(&gateway) == publication.provider_fingerprint;
    // On another account, what was sent before would be published and paid for again. What
    // was given up is only looked for: the new key may well be one of the same account.
    let is_only_looked_for = publication.wish == Wish::GiveUp
        && is_at_address_of(&gateway, &publication.provider_fingerprint);
    if !is_on_its_account && !is_only_looked_for {
        return Err(account_changed());
    }
    let (client, has_key) = state
        .while_open_since(unlock_generation, || {
            manager.client_by(&gateway, GatedClient::new)
        })
        .ok_or_else(IpcError::locked)??;
    if !has_key {
        return Err(no_key());
    }
    // An address can lead to a gateway of another chain by now.
    let check_network = || {
        if manager.ask_network(&gateway)? == publication.network {
            Ok(())
        } else {
            Err(network_changed())
        }
    };
    check_network()?;
    let id = running.id().to_string();
    let to_window = app.clone();
    let reporter = Reporter::new(
        Arc::new(move |progress| {
            let _ = PublishProgressChanged::new(&id, progress).emit(&to_window);
        }),
        running.cancel_token(),
    );
    Ok(work(&Job {
        db: state.db(),
        quarantine: state.quarantine(),
        signer: state,
        client: &client,
        running,
        quotes: state.seen_quotes(),
        is_on_its_account,
        check_network: &check_network,
        reporter,
        published: &|poe_id| {
            // The window hears of the record before a tracker can have got further.
            crate::sent::announce(app, state, poe_id);
            let _ = PublicationsChanged {}.emit(app);
            state.ensure_lifecycle_tracker(poe_id, app);
        },
        now: now_unix,
    }))
}

/// Ask the gateways what became of the records that were sent and not answered.
///
/// A publication goes on being asked about until there is an answer, or something the
/// user has to put in order first. For one they gave up nobody does that, so it is still
/// asked about, but only `with_stopped`: that is for now and then.
pub fn ask_about_all<R: Runtime>(app: &AppHandle<R>, state: &AppState, with_stopped: bool) {
    let unlock_generation = state.unlock_generation();
    let asking = state
        .db()
        .get()
        .ok()
        .and_then(|conn| publications::asking(&conn).ok())
        .unwrap_or_default();
    for id in asking {
        let Ok(Some(publication)) = get(state, &id) else {
            continue;
        };
        let is_given_up = publication.wish == Wish::GiveUp;
        if is_given_up && publication.stopped_by.is_some() && !with_stopped {
            continue;
        }
        let Some(running) = state.publishes().begin_asking(&id) else {
            continue;
        };
        let _ = PublicationsChanged {}.emit(app);
        let asked = with_job(app, state, &running, unlock_generation, |job| job.ask());
        if let Err(error) = asked {
            if matches!(
                error.code,
                IpcErrorCode::AccountChanged
                    | IpcErrorCode::NetworkChanged
                    | IpcErrorCode::NoActiveProvider
            ) {
                leave(state, &id, &error, false);
            }
        }
        drop(running);
        // Whoever hears of the end wants to hear of it.
        if !is_given_up {
            if let Ok(Some(records)) = outcome(state, &id) {
                let records = records.iter().map(Into::into).collect();
                let _ = PublicationAnswered { records, id }.emit(app);
            } else if wait_of(state, &id) == Some(Wait::ForUser) {
                crate::notify::publication_stopped(app, state, &id);
            }
        }
        let _ = PublicationsChanged {}.emit(app);
    }
}

fn get(state: &AppState, id: &str) -> Result<Option<Publication>, IpcError> {
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    publications::get(&conn, id).map_err(|_| IpcError::internal())
}

/// Cancel a publication. `true` means that no more of it will be sent, whatever happens
/// to the app from here on; `false` that it is not running, or that its last record is
/// being sent.
///
/// # Errors
///
/// An internal error when that could not be written down. The publication then goes on.
pub fn cancel(state: &AppState, id: &str) -> Result<bool, IpcError> {
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    state.publishes().cancel(id, || {
        crate::db::with_busy_retry(|| publications::cancel(&conn, id))
            .map_err(|_| IpcError::internal())
    })
}

/// End a publication that was cancelled before its turn came. One that has a job is ended
/// by that.
pub fn end_cancelled(state: &AppState, id: &str) {
    if let Ok(conn) = state.db().get() {
        state.publishes().unless_running(id, || {
            run::settle(&conn, state.quarantine(), id, &cancelled(), false)
        });
    }
}

/// Give a publication up, whatever was paid for it.
///
/// An answer that is still being asked for is written to Sent when it comes, for the
/// record is published and paid for then. Returns `false` when it is not there any more:
/// the answer may have come in the meantime.
///
/// # Errors
///
/// - [`AlreadyUnderWay`](IpcErrorCode::AlreadyUnderWay): it is running, and has to be
///   cancelled first;
/// - an internal error when the disk does not take it.
pub fn give_up(state: &AppState, id: &str) -> Result<bool, IpcError> {
    let unlock_generation = state.unlock_generation();
    let conn = state.db().get().map_err(|_| IpcError::internal())?;
    let gateway = publications::get(&conn, id)
        .ok()
        .flatten()
        .and_then(|publication| {
            crate::db::providers::get(&conn, &publication.provider_id)
                .ok()
                .flatten()
        });
    let given_up = state
        .publishes()
        .unless_running(id, || run::give_up(&conn, state.quarantine(), id))
        .ok_or_else(already_under_way)??;
    // Not kept while the gateway is waited for.
    drop(conn);
    let Some(sessions) = given_up else {
        return Ok(false);
    };
    // The gateway forgets them by itself, only later.
    if let Some(gateway) = gateway.filter(|_| !sessions.is_empty()) {
        if let Ok((client, true)) = state.keyed_client(unlock_generation, &gateway) {
            run::give_back(&client, &sessions);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;
    use tauri::Manager as _;
    use tempfile::TempDir;

    use super::super::plan::PlannedFile;
    use super::*;
    use crate::db::publications::HowPublished;
    use crate::fixtures;
    use crate::state::testing::{app_state, app_with, unlock};

    const SEED: [u8; 32] = [5; 32];
    const PRICE: u64 = 250_000;

    /// A gateway behind a real connection that takes every record.
    struct Gateway {
        address: String,
        network: Arc<Mutex<&'static str>>,
        /// Whether it takes a record for the price it named before.
        keeps_quotes: Arc<Mutex<bool>>,
        /// The requests it got, but for the ones about its health, and the ones by which the
        /// app follows a record that was taken, whenever it comes to that.
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Gateway {
        fn new() -> Self {
            let network = Arc::new(Mutex::new("mainnet"));
            let requests = Arc::new(Mutex::new(Vec::new()));
            let keeps_quotes = Arc::new(Mutex::new(true));
            let (serves, seen) = (Arc::clone(&network), Arc::clone(&requests));
            let is_quote_good = Arc::clone(&keeps_quotes);
            let address = fixtures::answering_to(move |head| {
                if head[0].starts_with("GET /health") {
                    let health = json!({ "status": "ok", "network": *serves.lock().unwrap(), "db_ok": true });
                    return (200, health.to_string());
                }
                let path = head[0].split(' ').nth(1).unwrap().to_string();
                let (status, answer) = if path == "/poe/quote" {
                    let quote = json!({
                        "quote_id": "q", "amount": PRICE.to_string(), "currency": "USD",
                        "usd_micros": PRICE.to_string(), "expires_at": "2099-01-01T00:00:00Z",
                    });
                    (200, quote)
                } else if !*is_quote_good.lock().unwrap() {
                    let refusal = json!({
                        "type": "about:blank", "title": "Not found", "status": 404,
                        "code": "quote-not-found",
                    });
                    (404, refusal)
                } else {
                    let record = json!({ "id": "poe_1", "tx_hash": null, "status": "submitting" });
                    (202, record)
                };
                if !path.starts_with("/poe/events/") {
                    seen.lock().unwrap().push(path);
                }
                (status, answer.to_string())
            });
            Self {
                address,
                network,
                keeps_quotes,
                requests,
            }
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    type App = tauri::App<tauri::test::MockRuntime>;

    /// The app with an identity and `gateway`, which it has a key for.
    fn app(gateway: &Gateway) -> (TempDir, App) {
        let (dir, state) = app_state();
        {
            let conn = state.db().get().unwrap();
            let gateway = Provider {
                base_url: gateway.address.clone(),
                ..fixtures::provider("g", true)
            };
            crate::db::providers::insert(&conn, &gateway).unwrap();
            crate::db::identities::reconcile(&conn, &[fixtures::identity(SEED)]).unwrap();
        }
        unlock(&state);
        state.set_provider_key("g", b"key").unwrap();
        std::fs::write(dir.path().join("file"), b"content").unwrap();
        (dir, app_with(state))
    }

    /// The hash of the file in `dir`.
    fn record(dir: &TempDir) -> NewRecord {
        let path = dir.path().join("file");
        let hashes = crate::files::hash(&path, |_| true).unwrap();
        NewRecord {
            plan: PartPlan {
                files: vec![PlannedFile::new(path, &hashes)],
                content: Content::HashOnly,
                store_leaves: false,
                signed_by: None,
                supersedes_tx: None,
            },
            shape: PricedShape {
                record_bytes: 200,
                recipient_count: 0,
                file_sizes: Vec::new(),
            },
            leaves: Vec::new(),
        }
    }

    /// Show the user a price for it, and return what they confirm that by.
    fn offered(state: &AppState, dir: &TempDir) -> String {
        let author = fixtures::identity(SEED).ed25519_pub;
        let offer = offer(state, author, &account(state), vec![record(dir)]).unwrap();
        state.offers().keep(offer)
    }

    /// What was begun on another device, and waits there for a file that cannot be read.
    #[test]
    fn a_file_is_known_by_what_is_in_it_wherever_it_is() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let mut plan = PartPlan {
            content: Content::Public,
            ..record(&dir).plan
        };
        let (here, content) = (
            dir.path().join("file"),
            crate::files::hash(&dir.path().join("file"), |_| true).unwrap(),
        );
        plan.files[0].path = "its name there".into();
        let shape = PricedShape {
            record_bytes: 200,
            recipient_count: 0,
            file_sizes: vec![7],
        };
        let gateway = state.provider_manager().get_row("g").unwrap();
        let (client, _) = state
            .keyed_client(state.unlock_generation(), &gateway)
            .unwrap();
        let price = Price::ask(&client, shape, &provider_fingerprint(&gateway), 1).unwrap();
        let part = NewPart {
            plan_json: plan.to_json().unwrap(),
            price_json: price.to_json().unwrap(),
            ..fixtures::part(1)
        };
        let mut conn = state.db().get().unwrap();
        let publication = Publication {
            stopped_by: Some(IpcErrorCode::FileUnavailable.as_str().to_string()),
            ..fixtures::publication("p", "g")
        };
        publications::insert(&mut conn, &publication, &[part], None).unwrap();
        let waits_for = || {
            let publication = publications::get(&conn, "p").unwrap().unwrap();
            let missing = overview::of(&conn, &publication).unwrap().missing_files;
            (missing, publication.stopped_by)
        };
        assert_eq!(waits_for().0, ["its name there"]);

        let other = FileHashes { size: 8, ..content };
        let place = |content| place_files(&state, "p", &[(here.clone(), content)]);
        assert_eq!(place(other).unwrap(), 0);
        assert_eq!(waits_for().0, ["its name there"]);
        assert_eq!(place(content).unwrap(), 1);
        assert_eq!(waits_for(), (Vec::new(), None));
        assert_eq!(Work::load(&conn, "p").unwrap()[0].plan.files[0].path, here);

        // Not under the hands of whoever reads them.
        let running = state.publishes().begin("p", || Ok::<_, ()>(())).unwrap();
        let refused = place(content).unwrap_err();
        assert_eq!(refused.code, IpcErrorCode::AlreadyUnderWay);
        drop(running);
    }

    /// The account the window shows for the gateway.
    fn account(state: &AppState) -> String {
        account_of(&state.provider_manager().get_row("g").unwrap())
    }

    /// What the user agrees to with a publication that waits for nothing.
    fn agreed(state: &AppState, price_usd_micros: u64) -> Agreed {
        Agreed {
            price_usd_micros,
            account: account(state),
            reason: None,
        }
    }

    fn left(state: &AppState) -> Vec<Publication> {
        publications::list(&state.db().get().unwrap()).unwrap()
    }

    #[test]
    fn what_the_user_confirmed_is_published_once() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offer = offered(&state, &dir);
        let running = begin(&state, "p", &offer, None, false).unwrap();
        assert_eq!(left(&state).len(), 1);
        // The same press again, while the first one is still at work or after it.
        let again = begin(&state, "p", &offer, None, false).err().unwrap();
        assert_eq!(again.code, IpcErrorCode::QuoteRejected);

        let published = publish(app.handle(), &state, running, None, true).unwrap();
        assert_eq!(published[0].poe_id, "poe_1");
        assert_eq!(gateway.requests(), ["/poe/quote", "/poe/publish"]);
        assert_eq!(left(&state), []);
        assert!(!state.publishes().is_running("p"));
        let sent = crate::db::sent::list_all(&state.db().get().unwrap()).unwrap();
        assert_eq!(sent[0].cost_usd_micros, i64::try_from(PRICE).ok());
    }

    #[test]
    fn a_price_is_good_only_for_the_gateway_the_key_and_the_unlock_it_was_shown_for() {
        type Change = fn(&AppState);
        let changes: [Change; 4] = [
            |state| {
                state.lock_session();
            },
            |state| drop(state.set_provider_key("g", b"another").unwrap()),
            |state| drop(state.clear_provider_key("g").unwrap()),
            |state| {
                let conn = state.db().get().unwrap();
                crate::db::providers::insert(&conn, &fixtures::provider("h", false)).unwrap();
                crate::db::providers::set_active(&conn, "h").unwrap();
            },
        ];
        let gateway = Gateway::new();
        for (number, change) in changes.iter().enumerate() {
            let (dir, app) = app(&gateway);
            let state = app.state::<AppState>();
            let offer = offered(&state, &dir);
            change(&state);
            let refused = begin(&state, "p", &offer, None, false).err();
            let code = refused.map(|error| error.code);
            assert_eq!(code, Some(IpcErrorCode::QuoteRejected), "change {number}");
            assert_eq!(left(&state), [], "change {number}");
            assert!(!state.publishes().is_running("p"), "change {number}");
        }
    }

    #[test]
    fn a_passphrase_is_neither_missing_nor_left_unused() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        for (content, has_passphrase, expected) in [
            (Content::Passphrase, false, IpcErrorCode::PassphraseRequired),
            (Content::Public, true, IpcErrorCode::InvalidParams),
        ] {
            let mut record = record(&dir);
            record.plan.content = content;
            let offer = offer(
                &state,
                "identity".to_string(),
                &account(&state),
                vec![record],
            )
            .unwrap();
            let id = state.offers().keep(offer);
            let refused = begin(&state, "p", &id, None, has_passphrase).err().unwrap();
            assert_eq!(refused.code, expected);
            assert_eq!(left(&state), []);
        }
    }

    #[test]
    fn nothing_is_sent_to_a_gateway_that_serves_another_network_by_now() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offer = offered(&state, &dir);
        let running = begin(&state, "p", &offer, None, false).unwrap();
        *gateway.network.lock().unwrap() = "preprod";
        let refused = publish(app.handle(), &state, running, None, true).unwrap_err();
        assert_eq!(refused.code, IpcErrorCode::NetworkChanged);
        assert_eq!(gateway.requests(), ["/poe/quote"]);
        // The form is still filled in, and nothing was lost.
        assert_eq!(left(&state), []);
    }

    /// Publish the file in `dir` and get no answer to the record.
    fn sent_without_an_answer(state: &AppState, dir: &TempDir) {
        let offer = offered(state, dir);
        drop(begin(state, "p", &offer, None, false).unwrap());
        let record = [0xa1, 0x61, 0x76, 0x01];
        let conn = state.db().get().unwrap();
        let sha256 = crate::publish::record::hex_sha256(&record);
        publications::set_record(&conn, "p", 0, &record, &sha256).unwrap();
        publications::set_may_be_published(&conn, "p", 0, true).unwrap();
    }

    /// The ids of the records in every [`PublicationAnswered`] from now on.
    fn answers(app: &App) -> Arc<Mutex<Vec<Vec<String>>>> {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let hears = Arc::clone(&heard);
        PublicationAnswered::listen(app, move |event| {
            assert_eq!(event.payload.id, "p");
            let records = event.payload.records.into_iter();
            hears
                .lock()
                .unwrap()
                .push(records.map(|record| record.poe_id).collect());
        });
        heard
    }

    #[test]
    fn a_record_that_was_sent_is_asked_about_until_the_gateway_is_another_one() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let answers = answers(&app);
        sent_without_an_answer(&state, &dir);
        // Its answers no longer mean this record.
        *gateway.network.lock().unwrap() = "preprod";
        assert_eq!(wait_of(&state, "p"), Some(Wait::ForGateway));
        ask_about_all(app.handle(), &state, false);
        assert_eq!(wait_of(&state, "p"), Some(Wait::ForUser));
        assert_eq!(gateway.requests(), ["/poe/quote"]);
        assert_eq!(
            left(&state)[0].stopped_by.as_deref(),
            Some("network-changed")
        );
        assert!(answers.lock().unwrap().is_empty());

        *gateway.network.lock().unwrap() = "mainnet";
        let shown = overview::of(&state.db().get().unwrap(), &left(&state)[0]).unwrap();
        drop(go_on(&state, "p", &agreed(&state, shown.price_usd_micros)).unwrap());
        ask_about_all(app.handle(), &state, false);
        assert_eq!(gateway.requests(), ["/poe/quote", "/poe/publish"]);
        assert_eq!(left(&state), []);
        assert_eq!(wait_of(&state, "p"), None);
        // It is published, and the user who gives it up just now is told so.
        assert!(!give_up(&state, "p").unwrap());
        assert_eq!(*answers.lock().unwrap(), [["poe_1"]]);
    }

    #[test]
    fn the_user_learns_that_what_they_cancelled_was_not_published() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let answers = answers(&app);
        sent_without_an_answer(&state, &dir);
        {
            let conn = state.db().get().unwrap();
            publications::cancel(&conn, "p").unwrap();
        }
        // The gateway never got it.
        *gateway.keeps_quotes.lock().unwrap() = false;
        let asked = || {
            ask_about_all(app.handle(), &state, false);
            let sent = gateway.requests();
            sent.iter().filter(|path| *path == "/poe/publish").count()
        };
        // It could still get it, as long as it takes the quote.
        assert_eq!(asked(), 1);
        assert_eq!(left(&state).len(), 1);
        assert!(answers.lock().unwrap().is_empty());
        state.seen_quotes().end_all();
        assert_eq!(asked(), 2);
        assert_eq!(left(&state), []);
        assert_eq!(*answers.lock().unwrap(), [[] as [&str; 0]]);
    }

    #[test]
    fn a_publication_goes_on_only_for_the_price_and_on_the_account_that_were_shown() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offer = offered(&state, &dir);
        drop(begin(&state, "p", &offer, None, false).unwrap());
        let before = agreed(&state, PRICE);
        assert!(
            !before.account.contains("http"),
            "it says nothing about the gateway"
        );
        let refusal = |agreed: &Agreed| go_on(&state, "p", agreed).err().unwrap().code;
        state.set_provider_key("g", b"another").unwrap();
        assert_eq!(refusal(&before), IpcErrorCode::AccountChanged);
        let less = agreed(&state, PRICE - 1);
        assert_eq!(refusal(&less), IpcErrorCode::PriceChanged);
        let agreed = agreed(&state, PRICE);
        // While they looked at it, more became known of it.
        let conn = state.db().get().unwrap();
        publications::stop(&conn, "p", Some("sealed-copy-lost")).unwrap();
        assert_eq!(refusal(&agreed), IpcErrorCode::SealedCopyLost);
        let agreed = Agreed {
            reason: Some(IpcErrorCode::SealedCopyLost),
            ..agreed
        };
        let running = go_on(&state, "p", &agreed).unwrap();
        assert!(left(&state)[0].budget_usd_micros > PRICE);
        assert_eq!(refusal(&agreed), IpcErrorCode::AlreadyUnderWay);
        drop(running);
        assert!(give_up(&state, "p").unwrap());
        assert_eq!(refusal(&agreed), IpcErrorCode::Cancelled);
    }

    #[test]
    fn a_price_is_not_asked_of_another_gateway_than_the_user_is_shown() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let shown = account(&state);
        state.set_provider_key("g", b"another").unwrap();
        let refused = offer(&state, "identity".to_string(), &shown, vec![record(&dir)]);
        assert_eq!(refused.err().unwrap().code, IpcErrorCode::AccountChanged);
        assert!(gateway.requests().is_empty());
    }

    #[test]
    fn what_may_have_been_published_is_published_again_only_with_that_in_view() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let shown_before = offered(&state, &dir);
        sent_without_an_answer(&state, &dir);
        assert!(give_up(&state, "p").unwrap());
        let refused = begin(&state, "q", &shown_before, None, false)
            .err()
            .unwrap();
        assert_eq!(refused.code, IpcErrorCode::QuoteRejected);

        let author = fixtures::identity(SEED).ed25519_pub;
        let again = offer(&state, author, &account(&state), vec![record(&dir)]).unwrap();
        let before = again.published_before.as_ref().unwrap();
        assert_eq!(before.how, HowPublished::GivenUp);
        let again = state.offers().keep(again);
        assert!(begin(&state, "q", &again, None, false).is_ok());
    }

    #[test]
    fn what_was_published_before_is_published_again_only_with_that_in_view() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offers = [offered(&state, &dir), offered(&state, &dir)];
        let running = begin(&state, "p", &offers[0], None, false).unwrap();
        publish(app.handle(), &state, running, None, true).unwrap();
        // This price was shown before the first one was published.
        let refused = begin(&state, "q", &offers[1], None, false).err().unwrap();
        assert_eq!(refused.code, IpcErrorCode::QuoteRejected);

        let author = fixtures::identity(SEED).ed25519_pub;
        let again = offer(&state, author, &account(&state), vec![record(&dir)]).unwrap();
        assert_eq!(again.published_before.as_ref().unwrap().id, "poe_1");
        let again = state.offers().keep(again);
        assert!(begin(&state, "q", &again, None, false).is_ok());
    }

    #[test]
    fn a_key_is_not_taken_out_after_the_vault_is_locked() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        sent_without_an_answer(&state, &dir);
        state.lock_session();
        ask_about_all(app.handle(), &state, true);
        assert_eq!(gateway.requests(), ["/poe/quote"]);
        // It is asked about again when the vault is open.
        assert_eq!(left(&state)[0].stopped_by, None);
        let running = state.publishes().begin("p", || Ok::<_, IpcError>(()));
        let running = running.unwrap().unwrap();
        let refused = publish(app.handle(), &state, running, None, false).unwrap_err();
        assert_eq!(refused.code, IpcErrorCode::Locked);
        assert_eq!(gateway.requests(), ["/poe/quote"]);
    }

    #[test]
    fn what_was_given_up_is_looked_for_with_another_key_too() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        sent_without_an_answer(&state, &dir);
        assert!(give_up(&state, "p").unwrap());
        state.set_provider_key("g", b"another").unwrap();
        ask_about_all(app.handle(), &state, false);
        assert_eq!(records(&state, "p").unwrap().len(), 1);
        assert_eq!(get(&state, "p").unwrap(), None);
    }

    #[test]
    fn a_cancel_before_its_turn_came_leaves_nothing_behind() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offer = offered(&state, &dir);
        let running = begin(&state, "p", &offer, None, false).unwrap();
        assert!(cancel(&state, "p").unwrap());
        // A job is on its way out, and does it by itself.
        end_cancelled(&state, "p");
        assert_eq!(left(&state)[0].wish, Wish::Cancel);
        drop(running);
        end_cancelled(&state, "p");
        assert_eq!(left(&state), []);
        assert!(!cancel(&state, "p").unwrap());
    }

    #[test]
    fn a_publication_is_given_up_even_when_it_cannot_be_read() {
        let gateway = Gateway::new();
        let (_dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        {
            let mut conn = state.db().get().unwrap();
            let publication = fixtures::publication("p", "g");
            publications::insert(&mut conn, &publication, &[fixtures::part(1)], None).unwrap();
        }
        let unreadable = left(&state).remove(0);
        assert!(overview::of(&state.db().get().unwrap(), &unreadable).is_err());
        let running = state.publishes().begin("p", || Ok::<_, IpcError>(()));
        let running = running.unwrap().unwrap();
        assert_eq!(
            give_up(&state, "p").unwrap_err().code,
            IpcErrorCode::AlreadyUnderWay
        );
        drop(running);
        assert!(give_up(&state, "p").unwrap());
        assert_eq!(left(&state), []);
    }

    #[test]
    fn a_second_publication_of_the_same_does_not_begin() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let offers = [offered(&state, &dir), offered(&state, &dir)];
        drop(begin(&state, "p", &offers[0], None, false).unwrap());
        let refused = begin(&state, "q", &offers[1], None, false).err().unwrap();
        assert_eq!(refused.code, IpcErrorCode::AlreadyUnderWay);
        assert_eq!(left(&state).len(), 1);
        assert!(!state.publishes().has_job("q"));
    }

    #[test]
    fn what_was_given_up_ends_without_a_word() {
        let gateway = Gateway::new();
        let (dir, app) = app(&gateway);
        let state = app.state::<AppState>();
        let answers = answers(&app);
        sent_without_an_answer(&state, &dir);
        assert!(give_up(&state, "p").unwrap());
        assert_eq!(left(&state), []);
        ask_about_all(app.handle(), &state, false);
        assert_eq!(records(&state, "p").unwrap().len(), 1);
        assert!(answers.lock().unwrap().is_empty());
        assert_eq!(get(&state, "p").unwrap(), None);
    }
}
