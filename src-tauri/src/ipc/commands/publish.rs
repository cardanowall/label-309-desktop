//! Publishing: the price, the confirmation, and what can be done with a publication that
//! is not finished.
//!
//! The window is shown a price, and confirms it by its number: what is published is what
//! was priced. From then on the publication belongs to the core
//! ([`publish`](crate::publish)), and the window only hears how it goes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _};
use tauri_specta::Event as _;

use super::compose::{compose, ComposeParamsDto};
use super::with_state;
use crate::db::models::SentRow;
use crate::db::publications::{self, HowPublished, Publication, Wish};
use crate::db::{identities, providers};
use crate::files::FileId;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::PublicationsChanged;
use crate::provider::{account_of, provider_fingerprint};
use crate::publish::control::{self, Agreed};
use crate::publish::offers::OfferedPart;
use crate::publish::overview::{self, NeedsPassphrase, Overview};
use crate::publish::running::RunningPublish;
use crate::secret::SecretInput;
use crate::state::AppState;
use crate::worker::{CancellationToken, WorkerError};

/// What a gateway says a price is made of, in USD micro-cents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuoteBreakdownDto {
    /// The fee of the network.
    pub network_usd_micros: String,
    /// Storing the files.
    pub storage_usd_micros: String,
    /// The share of the operator.
    pub service_usd_micros: String,
}

/// The price of one record. The numbers are decimal: a large one is not exact in
/// JavaScript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuoteDto {
    pub price_usd_micros: String,
    /// The most the record can take, in bytes.
    pub record_bytes: String,
    pub recipient_count: String,
    /// What it stores, in bytes.
    pub file_bytes_total: String,
    /// Not every gateway tells.
    pub breakdown: Option<QuoteBreakdownDto>,
}

/// What the publication would cost, for the user to confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OfferDto {
    /// What `publish_submit` takes it up by.
    pub id: String,
    /// For how many seconds it is good.
    pub lasts_secs: u32,
    /// What the user calls the gateway that publishes it.
    pub gateway: String,
    /// The network it is published on: `mainnet`, or the name of a test network.
    pub network: String,
    /// The price of every record, in the order they were asked for.
    pub records: Vec<QuoteDto>,
    /// What they cost together, in USD micro-cents.
    pub price_usd_micros: String,
    /// The most they may cost without the user being asked again: the price can change
    /// while files are being stored.
    pub at_most_usd_micros: String,
    /// The same was published before, or may have been, all of it or a part. It is paid for
    /// again.
    pub published_before: Option<PublishedBeforeDto>,
}

/// What published before what is about to be published again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PublishedBeforeDto {
    /// Unix seconds, as a decimal number.
    pub created_at: String,
    /// How sure it is.
    pub how: HowPublished,
}

/// A record of a publication that the gateway has taken. It is in Sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PublishedDto {
    pub poe_id: String,
    /// Where it is, as Sent has it: `failed` is not published.
    pub status: String,
    /// The transaction (hex), if there is one already.
    pub tx_hash: Option<String>,
    /// What it cost in all, in USD micro-cents, if that is known.
    pub cost_usd_micros: Option<String>,
}

impl From<&SentRow> for PublishedDto {
    fn from(row: &SentRow) -> Self {
        Self {
            poe_id: row.poe_id.clone(),
            status: row.status.clone(),
            tx_hash: row.tx_hash.clone(),
            cost_usd_micros: row.cost_usd_micros.map(|cost| cost.to_string()),
        }
    }
}

/// What a publication is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum PublicationStateDto {
    /// It is being published.
    Running,
    /// A record was sent and there is no answer. The app keeps asking.
    Asking,
    /// It waits for the user.
    Stopped,
}

/// What the user wants with what the gateway does not have yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum WishDto {
    Publish,
    /// They cancelled it.
    Cancel,
    /// The publication comes from a copy of the app's data, and may have been finished or
    /// given up after the copy was made.
    Unknown,
}

/// Whether the user has to give a passphrase to continue a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum PassphraseNeedDto {
    No,
    /// Any passphrase will do: no file was sealed yet.
    New,
    /// The one the first files were sealed with.
    Same,
}

/// What is known of a publication that is not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PublicationOverviewDto {
    /// How many records it has, how many of them are in Sent, and how many of those failed
    /// and are not published.
    pub records: u32,
    pub records_done: u32,
    pub records_failed: u32,
    /// The names of its files.
    pub files: Vec<String>,
    /// The names of those that are still needed, though nobody has said where they are on this
    /// device: the publication was begun on another one. The user chooses them, for
    /// `publication_place_files`.
    pub missing_files: Vec<String>,
    /// How many leaves its Merkle batches have.
    pub leaf_count: String,
    pub is_sealed: bool,
    /// A record was sent, and nobody knows whether it was published. To give the
    /// publication up now can lose what was paid for it.
    pub is_unanswered: bool,
    /// What the records that are not in Sent cost in all, in USD micro-cents.
    pub price_usd_micros: String,
    /// How much of that is known to be paid for storing files. It is lost if the
    /// publication is given up.
    pub paid_usd_micros: String,
    /// The most they may cost without the user being asked again, if it is continued.
    pub at_most_usd_micros: String,
    /// More than that may be paid: the gateway did not say what became of a file, or what
    /// it charged for one.
    pub may_have_paid_more: bool,
    /// It costs more than the user agreed to.
    pub is_dearer: bool,
    pub needs_passphrase: PassphraseNeedDto,
}

impl From<Overview> for PublicationOverviewDto {
    fn from(overview: Overview) -> Self {
        Self {
            records: overview.parts,
            records_done: overview.parts_done,
            records_failed: overview.parts_failed,
            files: overview.files,
            missing_files: overview.missing_files,
            leaf_count: overview.leaf_count.to_string(),
            is_sealed: overview.is_sealed,
            is_unanswered: overview.is_unanswered,
            price_usd_micros: overview.price_usd_micros.to_string(),
            paid_usd_micros: overview.paid_usd_micros.to_string(),
            at_most_usd_micros: overview.at_most_usd_micros.to_string(),
            may_have_paid_more: overview.may_have_paid_more,
            is_dearer: overview.is_dearer,
            needs_passphrase: match overview.needs_passphrase {
                NeedsPassphrase::No => PassphraseNeedDto::No,
                NeedsPassphrase::New => PassphraseNeedDto::New,
                NeedsPassphrase::Same => PassphraseNeedDto::Same,
            },
        }
    }
}

/// A publication that is not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PublicationDto {
    pub id: String,
    /// Unix seconds, as a decimal number.
    pub created_at: String,
    /// The draft it was composed from. It goes when the publication is finished.
    pub draft_id: Option<String>,
    /// The identity it is published as, if that is here.
    pub identity_id: Option<String>,
    /// What the user calls the gateway it is published at.
    pub gateway: String,
    /// The gateway has another key or address than when the user confirmed it. To
    /// continue it means to publish it on that account.
    pub is_on_another_account: bool,
    /// The account of the gateway now, for `publication_continue`.
    pub account: String,
    pub state: PublicationStateDto,
    pub wish: WishDto,
    /// What has to be put in order before it can go on, if anything stopped it but the user
    /// or the end of the app.
    pub reason: Option<IpcErrorCode>,
    /// None, when what is written down of it is damaged. It can only be given up then.
    pub overview: Option<PublicationOverviewDto>,
}

/// Ask the active gateway what `records` cost, published as `identity_id`. `account` is
/// that of the gateway the user is shown.
///
/// Neither spends anything nor needs the vault.
///
/// # Errors
///
/// - [`IpcErrorCode::InvalidParams`], [`IpcErrorCode::MixedKem`],
///   [`IpcErrorCode::FileUnavailable`], [`IpcErrorCode::RecordTooLarge`]: such a record
///   cannot be published;
/// - [`IpcErrorCode::NoActiveProvider`]: there is no gateway, or no key for it;
/// - [`IpcErrorCode::AccountChanged`]: the active gateway is another one;
/// - [`IpcErrorCode::QuoteUnavailable`]: the gateway has no price now;
/// - whatever else the gateway refuses it for.
#[tauri::command]
pub async fn quote_request(
    app: AppHandle,
    identity_id: String,
    account: String,
    records: Vec<ComposeParamsDto>,
) -> Result<OfferDto, IpcError> {
    let job_app = app.clone();
    app.state::<AppState>()
        .worker()
        .run(CancellationToken::new(), move |_| {
            let state = job_app.state::<AppState>();
            let (author, records) = {
                let conn = state.db().get().map_err(|_| IpcError::internal())?;
                let author = identities::get(&conn, &identity_id)
                    .map_err(|_| IpcError::internal())?
                    .ok_or_else(|| {
                        IpcError::new(IpcErrorCode::NoVault, "No such identity is loaded.")
                    })?;
                let records = records
                    .iter()
                    .map(|record| compose(state.files(), &author, record))
                    .collect::<Result<Vec<_>, IpcError>>()?;
                (author.ed25519_pub, records)
            };
            let offer = control::offer(&state, author, &account, records)?;
            Ok(OfferDto {
                lasts_secs: offer.lasts_secs(),
                gateway: offer.provider_label.clone(),
                network: offer.network.as_str().to_string(),
                records: offer
                    .parts
                    .iter()
                    .map(quote_of)
                    .collect::<Result<_, IpcError>>()?,
                price_usd_micros: offer.price_usd_micros()?.to_string(),
                at_most_usd_micros: offer.at_most_usd_micros()?.to_string(),
                published_before: offer.published_before.as_ref().map(|before| {
                    PublishedBeforeDto {
                        created_at: before.created_at.to_string(),
                        how: before.how,
                    }
                }),
                id: state.offers().keep(offer),
            })
        })
        .await
        .map_err(|_| IpcError::internal())?
}

fn quote_of(part: &OfferedPart) -> Result<QuoteDto, IpcError> {
    let shape = &part.price.shape;
    let price = part.price.total(&part.price.nothing_stored())?;
    Ok(QuoteDto {
        price_usd_micros: price.to_string(),
        record_bytes: shape.record_bytes.to_string(),
        recipient_count: shape.recipient_count.to_string(),
        file_bytes_total: shape.file_sizes.iter().sum::<u64>().to_string(),
        breakdown: part
            .price
            .quote
            .parts
            .as_ref()
            .map(|parts| QuoteBreakdownDto {
                network_usd_micros: parts.network.clone(),
                storage_usd_micros: parts.storage.clone(),
                service_usd_micros: parts.service.clone(),
            }),
    })
}

/// Publish what the user confirmed, and answer when it is done, which can take hours.
///
/// The window gives the publication its `id`, a UUID, so that it can cancel it from the
/// first moment. `offer_id` is the price the user was shown. The draft is removed when
/// everything is published.
///
/// The user confirms it in the window, as a wallet asks for a transaction. The core sees
/// to it that the vault is open, and that no more is paid than was shown.
///
/// # Errors
///
/// - [`IpcErrorCode::QuoteRejected`]: it takes a new price, and nothing has begun;
/// - [`IpcErrorCode::AlreadyUnderWay`]: a publication of the same is not finished;
/// - [`IpcErrorCode::Cancelled`]: the user cancelled it;
/// - whatever stopped it. What was paid for by then is not lost: the publication waits
///   among those `publications_list` returns.
#[tauri::command]
pub async fn publish_submit(
    app: AppHandle,
    id: String,
    offer_id: String,
    draft_id: Option<String>,
    passphrase: Option<SecretInput>,
) -> Result<Vec<PublishedDto>, IpcError> {
    let id = uuid::Uuid::parse_str(&id)
        .map_err(|_| {
            IpcError::new(
                IpcErrorCode::InvalidParams,
                "That is not the id of a publication.",
            )
        })?
        .to_string();
    let has_passphrase = passphrase.is_some();
    let running = with_state(&app, move |_, state| {
        control::begin(state, &id, &offer_id, draft_id, has_passphrase)
    })
    .await?;
    publish(&app, running, passphrase, true).await
}

/// The publications that are not finished, the newest first.
#[tauri::command]
pub async fn publications_list(app: AppHandle) -> Result<Vec<PublicationDto>, IpcError> {
    with_state(&app, |_, state| {
        let internal = |_| IpcError::internal();
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let gateways: HashMap<String, _> = providers::list(&conn)
            .map_err(internal)?
            .into_iter()
            .map(|gateway| (gateway.id.clone(), gateway))
            .collect();
        let identities: HashMap<String, String> = identities::list(&conn)
            .map_err(internal)?
            .into_iter()
            .map(|identity| (identity.ed25519_pub, identity.id))
            .collect();
        let asking = publications::asking(&conn).map_err(internal)?;
        let to_dto = |publication: Publication| {
            let gateway = gateways.get(&publication.provider_id);
            PublicationDto {
                created_at: publication.created_at.to_string(),
                gateway: gateway
                    .map(|gateway| gateway.label.clone())
                    .unwrap_or_default(),
                is_on_another_account: gateway.is_none_or(|gateway| {
                    provider_fingerprint(gateway) != publication.provider_fingerprint
                }),
                account: gateway.map(account_of).unwrap_or_default(),
                state: if asking.contains(&publication.id) {
                    PublicationStateDto::Asking
                } else {
                    PublicationStateDto::Stopped
                },
                wish: match publication.wish {
                    Wish::Publish => WishDto::Publish,
                    Wish::Cancel | Wish::GiveUp => WishDto::Cancel,
                    Wish::Unknown => WishDto::Unknown,
                },
                reason: publication
                    .stopped_by
                    .as_deref()
                    .map(|reason| IpcErrorCode::parse(reason).unwrap_or(IpcErrorCode::Internal)),
                overview: overview::of(&conn, &publication).ok().map(Into::into),
                draft_id: publication.draft_id,
                identity_id: identities.get(&publication.author).cloned(),
                id: publication.id,
            }
        };
        let listed = publications::list(&conn).map_err(internal)?;
        let mut listed: Vec<PublicationDto> = listed.into_iter().map(to_dto).collect();
        // Whoever has the jobs may wait for a connection.
        drop(conn);
        for publication in &mut listed {
            if state.publishes().is_running(&publication.id) {
                publication.state = PublicationStateDto::Running;
            }
        }
        Ok(listed)
    })
    .await
}

/// How a publication ended: its records in Sent, in its order. An empty list means that
/// nothing of it was published, and `null` that it has not ended.
///
/// # Errors
///
/// An internal error when that cannot be read. Nobody knows then whether it has ended, and
/// what was composed must not be published a second time.
#[tauri::command]
pub async fn publication_outcome(
    app: AppHandle,
    id: String,
) -> Result<Option<Vec<PublishedDto>>, IpcError> {
    with_state(&app, move |_, state| {
        let records = control::outcome(state, &id)?;
        Ok(records.map(|records| records.iter().map(PublishedDto::from).collect()))
    })
    .await
}

/// What the user was shown of a publication that waits, and agrees to by continuing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgreedDto {
    pub price_usd_micros: String,
    pub account: String,
    pub reason: Option<IpcErrorCode>,
}

/// Continue a publication that waits, and answer when it is done.
///
/// What was published or stored before is not paid for again.
///
/// # Errors
///
/// - [`IpcErrorCode::PriceChanged`]: it costs something else by now;
/// - [`IpcErrorCode::AccountChanged`]: its gateway has another key or address by now;
/// - [`IpcErrorCode::SealedCopyLost`]: a file has to be stored and paid for anew by now;
/// - [`IpcErrorCode::AlreadyUnderWay`]: it goes on already;
/// - [`IpcErrorCode::PassphraseRequired`], [`IpcErrorCode::WrongPassphrase`]: files are
///   still to be sealed;
/// - whatever stopped it, as for `publish_submit`.
#[tauri::command]
pub async fn publication_continue(
    app: AppHandle,
    id: String,
    agreed: AgreedDto,
    passphrase: Option<SecretInput>,
) -> Result<Vec<PublishedDto>, IpcError> {
    let price = agreed.price_usd_micros.parse();
    let agreed = Agreed {
        price_usd_micros: price
            .map_err(|_| IpcError::new(IpcErrorCode::InvalidParams, "That is not a price."))?,
        account: agreed.account,
        reason: agreed.reason,
    };
    let running = with_state(&app, move |_, state| {
        state.keychain().ask_again();
        control::go_on(state, &id, &agreed)
    })
    .await?;
    publish(&app, running, passphrase, false).await
}

/// Do the work of a publication. No more than a few are worked on at a time.
async fn publish(
    app: &AppHandle,
    running: RunningPublish,
    passphrase: Option<SecretInput>,
    is_new: bool,
) -> Result<Vec<PublishedDto>, IpcError> {
    // The list has it from now on.
    let _ = PublicationsChanged {}.emit(app);
    let id = running.id().to_string();
    let job_app = app.clone();
    let done = app
        .state::<AppState>()
        .uploads()
        .run(running.cancel_token(), move |_| {
            let state = job_app.state::<AppState>();
            control::publish(&job_app, &state, running, passphrase.as_ref(), is_new)
        })
        .await;
    match done {
        Ok(records) => Ok(records?.iter().map(PublishedDto::from).collect()),
        // The job may still be on its way out, and then puts everything in order itself.
        Err(WorkerError::Cancelled) => {
            with_state(app, move |app, state| {
                control::end_cancelled(state, &id);
                let _ = PublicationsChanged {}.emit(app);
                Err(control::cancelled())
            })
            .await
        }
        Err(WorkerError::JoinFailed) => {
            let _ = PublicationsChanged {}.emit(app);
            Err(IpcError::internal())
        }
    }
}

/// Cancel a publication that is running. `true` means that no more of it will be sent.
/// `false`, that it is not running, or that its last record is being sent now.
///
/// The core answers at once; the publication itself may take a while to stop.
#[tauri::command]
pub async fn publication_cancel(app: AppHandle, id: String) -> Result<bool, IpcError> {
    with_state(&app, move |_, state| control::cancel(state, &id)).await
}

/// Take on where files of a publication that waits are on this device: among `files`, which
/// the user has chosen and the core has read. Each is known by what is in it, whatever it is
/// called now. Returns how many files of the publication were found among them.
///
/// # Errors
///
/// - [`IpcErrorCode::AlreadyUnderWay`]: it is running;
/// - [`IpcErrorCode::Cancelled`]: it is not there any more.
#[tauri::command]
pub async fn publication_place_files(
    app: AppHandle,
    id: String,
    files: Vec<FileId>,
) -> Result<u32, IpcError> {
    with_state(&app, move |app, state| {
        let chosen = files.into_iter().filter_map(|file| state.files().get(file));
        let chosen: Vec<_> = chosen
            .filter_map(|file| Some((file.path, file.content?)))
            .collect();
        let placed = control::place_files(state, &id, &chosen)?;
        let _ = PublicationsChanged {}.emit(app);
        Ok(placed)
    })
    .await
}

/// Give up a publication that is not finished. What was paid for it is lost. If a record
/// of it turns out to be published all the same, it comes to Sent. `false` means that
/// there was nothing left to give up: it has ended by itself, and is in Sent.
///
/// # Errors
///
/// [`IpcErrorCode::AlreadyUnderWay`]: it is running, and has to be cancelled first.
#[tauri::command]
pub async fn publication_give_up(app: AppHandle, id: String) -> Result<bool, IpcError> {
    with_state(&app, move |app, state| {
        let is_given_up = control::give_up(state, &id)?;
        let _ = PublicationsChanged {}.emit(app);
        Ok(is_given_up)
    })
    .await
}
