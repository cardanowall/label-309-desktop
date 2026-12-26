//! Sent: everything the user has published, and whether the chain has it as it was published.
//!
//! All of it is public metadata, so it needs no unlocked vault. What a gateway says of a
//! record is its status. Whether the chain has the bytes that were published from here is
//! found out without any gateway, by [`verify_sent_chain`].

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};

use crate::chain::FINAL_DEPTH;
use crate::db::records::kind;
use crate::db::sent::scheme;
use crate::db::sent::{LocalSent, SentCursor, SentEntry, SentSought, SignedElsewhere, FOUND};
use crate::db::sought::Sought;
use crate::downloads::DownloadPurpose;
use crate::ipc::commands::open::{begin_download, map_worker_err};
use crate::ipc::commands::{shown, with_state};
use crate::ipc::error::IpcError;
use crate::ipc::paging::{page_of, read_number, OpenPageDto};
use crate::network::DeploymentNetwork;
use crate::sent::compare::compare;
use crate::state::AppState;

/// Where an entry of Sent comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SentSource {
    /// It was published from this device, which keeps what it published and follows
    /// it on the gateway.
    Local,
    /// It was found among the public records, signed by one of the user's
    /// identities. All there is to say about it is what the gateway says.
    Derived,
}

/// Who can read what a record in Sent stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum SentAudience {
    /// Everyone, or there is nothing stored.
    Everyone,
    /// Those it was sealed to, and the author if they kept a copy.
    Recipients,
    /// Only the author.
    Author,
    /// Who has the passphrase.
    Passphrase,
    /// Somebody: of a record that was found nobody can tell whom it is sealed to.
    Unknown,
}

/// One entry of Sent.
///
/// The record's bytes stay in the core: they are what the chain is compared with,
/// not something to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SentDto {
    /// The entry's own id: the publish id, or `chain:<tx_hash>` for one that was
    /// found.
    pub row_id: String,
    /// Its place in the list.
    pub place: SentCursorDto,
    /// Where it comes from.
    pub source: SentSource,
    /// The gateway's publish id, for one published from this device.
    pub poe_id: Option<String>,
    /// The transaction hash, once there is one.
    pub tx_hash: Option<String>,
    /// The network it is on. Without a gateway there are entries of several.
    pub network: DeploymentNetwork,
    /// The identity it was published as, or whose signature it has. `None` once a
    /// publication's identity is gone.
    pub identity_id: Option<String>,
    /// How far it is. One that was found is `confirming` or `confirmed`, by the depth
    /// of its block.
    pub status: String,
    /// Who can read what it stores.
    pub audience: SentAudience,
    /// Whether it is signed.
    pub signed: bool,
    /// How many files it has. A batch of leaves is none.
    pub item_count: u32,
    /// How many recipients it was sealed to besides the author, as far as is known.
    pub recipient_count: u32,
    /// The names of the contacts among them.
    pub contacts: Vec<String>,
    /// The time the list is ordered by (unix seconds, decimal string): when the user
    /// published it, or when the block of one that was found was made.
    pub sent_at: String,
    /// When its block was made (unix seconds, decimal string), once its record has
    /// been read from a gateway.
    pub block_time: Option<String>,
    /// When it was confirmed (unix seconds, decimal string).
    pub confirmed_at: Option<String>,
    /// The code of the failure, for one that failed.
    pub failure_code: Option<String>,
    /// The transaction whose record it replaces.
    pub supersedes_tx: Option<String>,
    /// The SHA-256 of the record's bytes (hex): of what was published, or of what was found.
    pub record_sha256: String,
    /// The key it is signed with (hex), for one that was found.
    pub verified_signer_ed25519: Option<String>,
    /// Whether the chain has the bytes that were published. `None` until that was
    /// checked, and always for one that was found: there is nothing to compare with.
    pub chain_verified: Option<bool>,
    /// When that was checked (unix seconds, decimal string).
    pub chain_verified_at: Option<String>,
    /// Why it does not have them, if so: a code for technical details.
    pub chain_mismatch: Option<String>,
}

impl From<LocalSent> for SentDto {
    fn from(local: LocalSent) -> Self {
        let r = local.row;
        Self {
            row_id: r.poe_id.clone(),
            place: SentCursorDto::Local {
                sent_at: r.created_at.to_string(),
                poe_id: r.poe_id.clone(),
            },
            source: SentSource::Local,
            poe_id: Some(r.poe_id),
            tx_hash: r.tx_hash,
            network: r.network,
            identity_id: r.identity_id,
            status: r.status,
            audience: match (r.scheme, recipient_count(r.recipients_json.as_deref())) {
                (scheme::OPEN, _) => SentAudience::Everyone,
                (scheme::PASSPHRASE, _) => SentAudience::Passphrase,
                (_, 0) => SentAudience::Author,
                _ => SentAudience::Recipients,
            },
            signed: r.signed,
            item_count: u32::try_from(r.item_count).unwrap_or(u32::MAX),
            recipient_count: recipient_count(r.recipients_json.as_deref()),
            contacts: local.contacts,
            sent_at: r.created_at.to_string(),
            block_time: local.block_time.map(|v| v.to_string()),
            confirmed_at: r.confirmed_at.map(|v| v.to_string()),
            failure_code: r.failure_code,
            supersedes_tx: r.supersedes_tx,
            record_sha256: r.record_sha256,
            verified_signer_ed25519: None,
            chain_verified: r.chain_verified,
            chain_verified_at: r.chain_verified_at.map(|v| v.to_string()),
            chain_mismatch: r.chain_mismatch,
        }
    }
}

impl From<SignedElsewhere> for SentDto {
    fn from(found: SignedElsewhere) -> Self {
        let record = found.record;
        // The depth is the word of the gateway, so this is no more than what the gateway says of
        // one that was published from here.
        let is_final =
            u64::try_from(record.num_confirmations).is_ok_and(|depth| depth >= FINAL_DEPTH);
        let status = if is_final { "confirmed" } else { "confirming" };
        Self {
            row_id: format!("{FOUND}{}", record.tx_hash),
            place: SentCursorDto::Derived {
                sent_at: record.block_time.to_string(),
                mirror_seq: record.mirror_seq.to_string(),
            },
            source: SentSource::Derived,
            poe_id: None,
            tx_hash: Some(record.tx_hash),
            network: record.network,
            identity_id: Some(found.identity_id),
            status: status.to_string(),
            audience: match record.kinds & !kind::PUBLIC {
                0 => SentAudience::Everyone,
                kind::PASSPHRASE => SentAudience::Passphrase,
                _ => SentAudience::Unknown,
            },
            signed: true,
            item_count: u32::try_from(record.item_count).unwrap_or(u32::MAX),
            recipient_count: 0,
            contacts: Vec::new(),
            sent_at: record.block_time.to_string(),
            block_time: Some(record.block_time.to_string()),
            confirmed_at: None,
            failure_code: None,
            supersedes_tx: record.supersedes_tx,
            record_sha256: record.sha256,
            verified_signer_ed25519: Some(found.ed25519_pub),
            chain_verified: None,
            chain_verified_at: None,
            chain_mismatch: None,
        }
    }
}

impl From<SentEntry> for SentDto {
    fn from(entry: SentEntry) -> Self {
        match entry {
            SentEntry::Local(local) => (*local).into(),
            SentEntry::Elsewhere(found) => (*found).into(),
        }
    }
}

/// The place of an entry in Sent. The next page starts below it. Of those in one second,
/// the ones published from this device come first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", tag = "source")]
pub enum SentCursorDto {
    /// Of one published from this device.
    Local {
        /// `sent_at` of the row (decimal string).
        sent_at: String,
        /// The publish id.
        poe_id: String,
    },
    /// Of one that was found.
    Derived {
        /// `sent_at` of the row (decimal string).
        sent_at: String,
        /// The order of arrival of its record (decimal string).
        mirror_seq: String,
    },
}

impl From<SentCursor> for SentCursorDto {
    fn from(place: SentCursor) -> Self {
        match place {
            SentCursor::Local(sent_at, poe_id) => Self::Local {
                sent_at: sent_at.to_string(),
                poe_id,
            },
            SentCursor::Elsewhere((sent_at, mirror_seq)) => Self::Derived {
                sent_at: sent_at.to_string(),
                mirror_seq: mirror_seq.to_string(),
            },
        }
    }
}

impl SentCursorDto {
    fn read(self) -> Result<SentCursor, IpcError> {
        Ok(match self {
            Self::Local { sent_at, poe_id } => SentCursor::Local(read_number(&sent_at)?, poe_id),
            Self::Derived {
                sent_at,
                mirror_seq,
            } => SentCursor::Elsewhere((read_number(&sent_at)?, read_number(&mirror_seq)?)),
        })
    }
}

/// What a page of Sent is narrowed to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Type)]
pub struct SentFilterDto {
    /// Only what is found by this: a part of the name of a contact it was sealed to, or
    /// the beginning of its transaction hash. Everything if it is empty.
    pub search: String,
    /// With a search, also what these identities published: those whose names it found.
    pub identity_ids: Vec<String>,
}

/// A page of what the user has published, from this device or elsewhere, the newest
/// first. `open` is the `row_id` of the entry that is open in the window, and the page says
/// where that is. It is public data, so it needs no unlocked vault.
#[tauri::command]
pub async fn list_sent(
    app: AppHandle,
    filter: SentFilterDto,
    open: Option<String>,
    after: Option<SentCursorDto>,
    limit: u32,
) -> Result<OpenPageDto<SentDto, SentCursorDto>, IpcError> {
    with_state(&app, move |_, state| {
        let after = after.map(SentCursorDto::read).transpose()?;
        state
            .db()
            .with_snapshot(|conn| {
                let shown = crate::provider::shown(conn)?;
                let sought = Sought::read(conn, &filter.search)?;
                let identities = serde_json::to_string(&filter.identity_ids).unwrap_or_default();
                let sought = sought.as_ref().map(|sought| SentSought {
                    sought,
                    identities: &identities,
                });
                let page = page_of(limit, |limit| {
                    crate::db::sent::page(conn, shown, sought, after.as_ref(), limit)
                })?;
                let open_place = open
                    .as_deref()
                    .map(|open| crate::db::sent::open_place(conn, shown, sought, open))
                    .transpose()?
                    .flatten();
                rusqlite::Result::Ok(page.with_open(open_place.map(SentCursorDto::from)))
            })
            .map_err(|_| IpcError::internal())
    })
    .await
}

/// Hold a record that was published from this device against the chain: whether its
/// transaction, as a public explorer gives it, has the bytes that were published. Returns the
/// entry as it is then.
///
/// It runs on the worker pool, and `cancel_download` with `download_id` ends it: it waits for
/// the explorer, and the place it takes in the pool is wanted by others.
///
/// # Errors
///
/// Those of [`compare`]. None of them says anything about the record.
#[tauri::command]
pub async fn verify_sent_chain(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    poe_id: String,
) -> Result<SentDto, IpcError> {
    let download = begin_download(&state, &download_id, DownloadPurpose::Verify)?;
    let job_app = app.clone();
    state
        .worker()
        .run(download.cancel_token().clone(), move |cancel| {
            let state = job_app.state::<AppState>();
            let transport = crate::web::Transport::new();
            compare(state.db(), &transport, &poe_id, &|| cancel.is_cancelled())?;
            let conn = state.db().get().map_err(|_| IpcError::internal())?;
            let row = crate::db::sent::get_local(&conn, shown(&conn)?, &poe_id)
                .map_err(|_| IpcError::internal())?;
            row.map(SentDto::from).ok_or_else(IpcError::internal)
        })
        .await
        .map_err(map_worker_err)?
}

/// Count the recipients in the stored display-string JSON array, defaulting to 0
/// for absence or a malformed value (a public publish has none; a malformed
/// projection must not fail the read). Clamped to a `u32` for the wire DTO.
fn recipient_count(recipients_json: Option<&str>) -> u32 {
    match recipients_json {
        Some(json) => serde_json::from_str::<Vec<serde_json::Value>>(json)
            .map(|v| u32::try_from(v.len()).unwrap_or(u32::MAX))
            .unwrap_or(0),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipient_count_parses_and_defaults_safely() {
        assert_eq!(recipient_count(None), 0, "no recipients → 0");
        assert_eq!(recipient_count(Some("[]")), 0, "empty list → 0");
        assert_eq!(
            recipient_count(Some("[\"age1a\",\"age1b\"]")),
            2,
            "a two-element list → 2"
        );
        assert_eq!(
            recipient_count(Some("not json")),
            0,
            "a malformed list defaults to 0, never an error"
        );
    }
}
